//! Running AI replies: one in-flight reply per author and channel, streamed into a Discord message.

use crate::sync::lock;
use std::{
    collections::{BTreeMap, HashMap, hash_map::Entry},
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

use anyhow::{Result, anyhow};
use tokio::task::AbortHandle;
use twilight_model::id::{
    Id,
    marker::{ChannelMarker, MessageMarker, UserMarker},
};

mod extras;
mod post;
mod stream;

use self::{
    extras::{attach_gif, attach_voice},
    post::{PostedSlot, post},
    stream::{Streamed, stream_to_discord},
};
use super::{AiRequest, output, predictions, prompt, recall, refusal, timing};
use crate::{bot::Bot, db};

/// A newer message from the same person replaces their unfinished reply, at most this many times per chain.
/// An edit to the text being answered also counts as a restart.
const MAX_RESTARTS: u8 = 2;
/// How long the model may take to finish a reply.
pub const REPLY_TIMEOUT: Duration = Duration::from_secs(120);
/// Prefix of the messages that stand in for a reply that failed.
pub(super) const AI_ERROR: &str = "AI Error";

type ReplyKey = (Id<ChannelMarker>, Id<UserMarker>);

#[derive(Debug)]
struct InFlight {
    message_id: Id<MessageMarker>,
    /// The text being answered, so an edit that only resolves link previews leaves the reply alone.
    message: String,
    generation: u64,
    restarts: u8,
    abort: AbortHandle,
    posted: Arc<PostedSlot>,
}

/// Unfinished replies, keyed by channel and author.
#[derive(Debug, Default)]
pub struct ReplyTasks {
    tasks: Mutex<Tasks>,
    generation: AtomicU64,
}

#[derive(Debug, Default)]
struct Tasks {
    in_flight: HashMap<ReplyKey, InFlight>,
    /// Finished text with ancillary work still running. New messages leave it alone; source deletion cancels it.
    finishing: HashMap<u64, (ReplyKey, InFlight)>,
    /// Recently finished multi-message replies, whose plain GIF has no Discord reply reference.
    completed: BTreeMap<Id<MessageMarker>, CompletedReply>,
}

#[derive(Debug)]
struct CompletedReply {
    channel: Id<ChannelMarker>,
    ids: Vec<Id<MessageMarker>>,
}

impl InFlight {
    /// Whether `req` replaces this reply: it answers a newer message, or this message after its text was edited.
    fn replaced_by(&self, req: &AiRequest) -> bool {
        let edited = self.message_id == req.message_id && self.message != req.message;
        (self.message_id < req.message_id || edited) && self.restarts < MAX_RESTARTS
    }
}

impl ReplyTasks {
    fn complete(&self, key: ReplyKey, generation: u64) {
        let mut tasks = lock(&self.tasks);
        if tasks.in_flight.get(&key).is_some_and(|entry| entry.generation == generation)
            && let Some(entry) = tasks.in_flight.remove(&key)
        {
            tasks.finishing.insert(generation, (key, entry));
        }
    }

    fn finish(&self, key: ReplyKey, generation: u64) {
        let mut tasks = lock(&self.tasks);
        let entry = if tasks.in_flight.get(&key).is_some_and(|entry| entry.generation == generation) {
            tasks.in_flight.remove(&key)
        } else {
            tasks.finishing.remove(&generation).map(|(_, entry)| entry)
        };
        if let Some(entry) = entry {
            let ids = lock(&entry.posted).ids.clone();
            if ids.len() > 1 {
                tasks.completed.insert(entry.message_id, CompletedReply { channel: key.0, ids });
                // Bound bookkeeping for completed GIFs, like Discord's finite message cache.
                while tasks.completed.len() > 1000 {
                    tasks.completed.pop_first();
                }
            }
        }
    }
}

/// Aborts an unfinished reply and deletes whatever part of it was already posted, returning their IDs.
fn cancel(bot: &Arc<Bot>, entry: &InFlight, channel: Id<ChannelMarker>) -> Vec<Id<MessageMarker>> {
    let posted = {
        let mut state = lock(&entry.posted);
        state.cancelled = true;
        std::mem::take(&mut state.ids)
    };
    entry.abort.abort();
    delete_posts(bot, channel, &posted);
    posted
}

fn delete_posts(bot: &Arc<Bot>, channel: Id<ChannelMarker>, ids: &[Id<MessageMarker>]) {
    for id in ids {
        let (bot, id) = (Arc::clone(bot), *id);
        tokio::spawn(async move {
            let _ = bot.http.delete_message(channel, id).await;
        });
    }
}

/// Cancels the unfinished replies to any of the `deleted` messages in `channel`. Returns the partial replies that are
/// being deleted along with them.
pub fn cancel_answering(
    bot: &Arc<Bot>,
    channel: Id<ChannelMarker>,
    deleted: &[Id<MessageMarker>],
) -> Vec<Id<MessageMarker>> {
    let mut tasks = lock(&bot.replies.tasks);
    let mut posted = Vec::new();
    let mut keep = |&(entry_channel, _): &ReplyKey, entry: &InFlight| {
        if entry_channel != channel || !deleted.contains(&entry.message_id) {
            return true;
        }
        posted.extend(cancel(bot, entry, channel));
        tracing::info!(target: "decider", kind = "cancel", deleted = %entry.message_id);
        false
    };
    tasks.in_flight.retain(|key, entry| keep(key, entry));
    tasks.finishing.retain(|_, (key, entry)| keep(key, entry));
    for source in deleted {
        if tasks.completed.get(source).is_some_and(|entry| entry.channel == channel)
            && let Some(CompletedReply { ids, .. }) = tasks.completed.remove(source)
        {
            delete_posts(bot, channel, &ids);
            posted.extend(ids);
        }
    }
    posted
}

/// Answers `req`, replacing the author's unfinished reply to an older message, or to the same message before its text
/// was edited. Without an unfinished reply, one only starts when `start_new` is set. Returns whether a reply to `req`
/// started.
///
/// Events are handled concurrently, so an older message can arrive here after a newer one. Snowflakes are
/// chronological, which makes "newer" a plain ID comparison.
pub fn submit(bot: &Arc<Bot>, req: &AiRequest, start_new: bool) -> bool {
    let key = (req.channel_id, req.user_id);
    let mut tasks = lock(&bot.replies.tasks);
    let in_flight = &mut tasks.in_flight;
    // The gateway updates the cache in order, before dispatching concurrent handlers. Validate while holding the
    // reply lock so an edit/delete handler either prevents this start or cancels the newly registered task.
    if !is_current(bot, req) {
        return false;
    }
    let restarts = match in_flight.entry(key) {
        Entry::Vacant(_) if start_new => 0,
        Entry::Occupied(entry) if entry.get().replaced_by(req) => {
            let superseded = entry.remove();
            cancel(bot, &superseded, req.channel_id);
            let restarts = superseded.restarts + 1;
            tracing::info!(target: "decider", kind = "restart", superseded = %superseded.message_id, restarts);
            restarts
        }
        _ => return false,
    };
    let generation = bot.replies.generation.fetch_add(1, Ordering::Relaxed);
    let posted = Arc::default();
    let abort = tokio::spawn(run(Arc::clone(bot), req.clone(), Arc::clone(&posted), generation)).abort_handle();
    let entry =
        InFlight { message_id: req.message_id, message: req.message.clone(), generation, restarts, abort, posted };
    in_flight.insert(key, entry);
    true
}

async fn run(bot: Arc<Bot>, req: AiRequest, posted: Arc<PostedSlot>, generation: u64) {
    let key = (req.channel_id, req.user_id);
    let started = Instant::now();
    let result = Box::pin(reply(&bot, &req, &posted, generation)).await;
    timing::record(req.message_id, "reply_total", started);
    if let Err(error) = result {
        tracing::error!(target: "decider", kind = "reply", msg_id = %req.message_id, "AI reply failed: {error}");
        post(
            &bot.http,
            req.channel_id,
            req.reply_ref(),
            Some(format!("{AI_ERROR}: reply or memory recall unavailable.")),
            &posted,
        )
        .await;
    }
    bot.replies.finish(key, generation);
}

/// A missing or edited cached source must never trigger work from an old decision snapshot.
pub fn is_current(bot: &Bot, req: &AiRequest) -> bool {
    bot.cache.message(req.message_id).is_some_and(|message| message.content() == req.source_text)
}

async fn reply(bot: &Bot, req: &AiRequest, posted_slot: &Arc<PostedSlot>, generation: u64) -> Result<()> {
    let ai = bot.ai.as_ref().ok_or_else(|| anyhow!("OpenRouter API key not configured"))?;
    // Memory recall waits on the decider, so the profile lookup and image downloads run alongside it.
    let user = async {
        db::users::ensure(&bot.db, req.user_id.get(), &req.user_name).await?;
        db::users::get(&bot.db, req.user_id.get()).await
    };
    let (memories, user, turn) = tokio::try_join!(
        timing::measure(req.message_id, "recall", recall::select(bot, req)),
        timing::measure(req.message_id, "profile", user),
        timing::measure(req.message_id, "media", prompt::user_turn(bot, req)),
    )?;
    let request =
        prompt::build_request(&bot.config, req, user.as_ref(), &memories, turn, &bot.config.openrouter_model)?;
    let deltas = timing::measure(req.message_id, "stream_headers", ai.stream(&request, REPLY_TIMEOUT)).await?;
    let streamed =
        stream_to_discord(&bot.http, deltas, req.channel_id, req.message_id, req.reply_ref(), posted_slot).await;
    // New messages leave completed text alone, but deleting its source still cancels GIF lookup and side effects.
    bot.replies.complete((req.channel_id, req.user_id), generation);
    let Some(Streamed { posted, raw }) = streamed else {
        return Ok(());
    };
    let directives = output::directives(&raw);
    let gif = async {
        if let Some(query) = &directives.gif {
            attach_gif(bot, req, query, posted.is_some(), posted_slot).await;
        }
    };
    let prediction = async {
        if let Some(prediction) = &directives.prediction {
            predictions::store(bot, req, prediction).await;
        }
    };
    // Post extras in order: the text owns the reply header, otherwise only the first extra does.
    gif.await;
    let audio = async {
        if let Some(text) = &directives.voice {
            attach_voice(bot, req, text, posted_slot).await;
        }
    };
    tokio::join!(audio, prediction);
    if let Some(posted) = posted {
        refusal::check_and_replace(bot, req, user.as_ref(), &memories, posted).await;
    }
    Ok(())
}

#[cfg(test)]
mod tests;
