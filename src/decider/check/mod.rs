//! Background check on ordinary messages: should a memory be written, and should the bot chime in unprompted?

use super::{cooldown::Cooldown, questions, reply_gate::ReplyGate};
use crate::sync::lock;
use crate::{
    ai::{AiRequest, PERSONA, interject},
    bot::Bot,
    config::{Config, ReplyMode},
};
use std::{
    collections::HashMap,
    sync::Arc,
    time::{Duration, Instant},
};

#[derive(Debug)]
struct ReplyDecision {
    wants: bool,
    responding: bool,
    fire: bool,
}

/// `interjecting` suppresses the reply without claiming the reply gate.
fn decide_reply(
    cfg: &Config,
    gate: &mut ReplyGate,
    channel: u64,
    reply: Option<f32>,
    followup: Option<f32>,
    bot_in_context: bool,
    interjecting: bool,
) -> ReplyDecision {
    let wants = reply.is_some_and(|p| p >= cfg.decider_reply_threshold);
    let responding = bot_in_context && followup.is_some_and(|p| p >= cfg.decider_followup_threshold);
    let fire = !interjecting
        && cfg.decider_reply_mode == ReplyMode::Live
        && (responding || (wants && gate.try_claim(channel, cfg.decider_reply_cooldown)));
    ReplyDecision { wants, responding, fire }
}

/// An unprompted post that takes the place of a reply.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Interjection {
    Note,
    Ruling,
    Poll,
}

fn note_period(cfg: &Config, channel: u64) -> Duration {
    Duration::from_secs(cfg.interjections(channel).note_cooldown_secs)
}

fn ruling_period(cfg: &Config, channel: u64) -> Duration {
    Duration::from_secs(cfg.interjections(channel).ruling_cooldown_secs)
}

#[derive(Clone, Copy, Default)]
struct InterjectionScores {
    wrong_claim: Option<f32>,
    argument: Option<f32>,
    poll: Option<f32>,
}

/// A Community Note beats a ruling: the claim is about this message, the argument can wait for the next one.
fn decide_interjection(
    cfg: &Config,
    notes: &mut Cooldown,
    rulings: &mut Cooldown,
    channel: u64,
    now: Instant,
    scores: InterjectionScores,
) -> Option<Interjection> {
    if cfg.decider_reply_mode != ReplyMode::Live {
        return None;
    }
    let policy = cfg.interjections(channel);
    if scores.wrong_claim.is_some_and(|p| p >= policy.wrong_claim_threshold)
        && notes.try_claim(channel, note_period(cfg, channel), now)
    {
        return Some(Interjection::Note);
    }
    let kind = if scores.argument.is_some_and(|p| p >= policy.argument_threshold) {
        Interjection::Ruling
    } else if scores.poll.is_some_and(|p| p >= policy.poll_threshold) {
        Interjection::Poll
    } else {
        return None;
    };
    rulings.try_claim(channel, ruling_period(cfg, channel), now).then_some(kind)
}

/// Whether at least two people other than the bot speak in the recent conversation, counting the message itself.
fn several_speakers(req: &AiRequest) -> bool {
    questions::recent(req)
        .iter()
        .filter(|line| !line.starts_with(PERSONA))
        // Usernames have no spaces, so this drops reply tags like `alice #1→#2`.
        .filter_map(|line| line.split_once(": ").and_then(|(name, _)| name.split([' ', '→']).next()))
        .any(|name| name != req.user_name)
}

/// Asks whether the message is worth remembering, and with `ask_reply` whether the bot should answer it unprompted:
/// with a reply, a Community Note, or a ruling on an argument. Notes and rulings are only asked about while their
/// channel cooldown is over.
pub fn spawn(bot: Arc<Bot>, req: AiRequest, ask_reply: bool) {
    tokio::spawn(async move {
        let Some(decider) = &bot.decider else { return };
        let cfg = &bot.config;
        let channel = req.channel_id.get();
        let mut qs = HashMap::from([("durable".to_owned(), questions::durable(&req.user_name))]);
        if ask_reply {
            qs.insert("reply".into(), questions::reply());
            qs.insert("followup".into(), questions::followup());
            let now = Instant::now();
            if !req.message.trim().is_empty()
                && lock(&bot.note_cooldown).is_open(channel, note_period(cfg, channel), now)
            {
                qs.insert("wrong_claim".into(), questions::wrong_claim());
            }
            if lock(&bot.ruling_cooldown).is_open(channel, ruling_period(cfg, channel), now) {
                if several_speakers(&req) {
                    qs.insert("argument".into(), questions::argument());
                }
                if !req.message.trim().is_empty() {
                    qs.insert("poll".into(), questions::poll());
                }
            }
        }
        let started = std::time::Instant::now();
        let state = questions::state(&req);
        let timeout = Duration::from_millis(cfg.decider_check_timeout_ms);
        let scores = match decider.noul(&state, qs, timeout).await {
            Ok(scores) => scores,
            Err(error) => {
                tracing::warn!(target: "decider", kind = "check", channel = %req.channel_id, msg_id = %req.message_id, "skipped: {error}");
                return;
            }
        };
        let durable = scores["durable"];
        if !crate::ai::reply::is_current(&bot, &req) {
            tracing::info!(target: "decider", kind = "check", msg_id = %req.message_id, "Discarding stale check");
            return;
        }
        let reply = scores.get("reply").copied();
        let followup = scores.get("followup").copied();
        let wrong_claim = scores.get("wrong_claim").copied();
        let argument = scores.get("argument").copied();
        let claimed_at = Instant::now();
        let interjection = decide_interjection(
            cfg,
            &mut lock(&bot.note_cooldown),
            &mut lock(&bot.ruling_cooldown),
            channel,
            claimed_at,
            InterjectionScores { wrong_claim, argument, poll: scores.get("poll").copied() },
        );
        let speaker = format!("{PERSONA}: ");
        let bot_in_context =
            questions::recent(&req).iter().chain(&req.reply_target).any(|line| line.starts_with(&speaker));
        let ReplyDecision { wants, responding, fire } = decide_reply(
            cfg,
            &mut lock(&bot.reply_gate),
            channel,
            reply,
            followup,
            bot_in_context,
            interjection.is_some(),
        );
        tracing::info!(target: "decider", kind = "check", channel = %req.channel_id, msg_id = %req.message_id,
            user = %req.user_id, durable, reply = reply.unwrap_or(-1.0), followup = followup.unwrap_or(-1.0),
            wrong_claim = wrong_claim.unwrap_or(-1.0), argument = argument.unwrap_or(-1.0),
            poll = scores.get("poll").copied().unwrap_or(-1.0), ?interjection,
            wants, responding, fire, bot_in_context, mode = ?cfg.decider_reply_mode,
            latency_ms = started.elapsed().as_millis());
        if fire {
            crate::ai::reply::submit(&bot, &req, true);
        }
        let interjecting = async {
            if let Some(kind) = interjection {
                let posted = deliver_interjection(&bot, &req, kind, claimed_at).await;
                if !posted && crate::ai::reply::is_current(&bot, &req) {
                    let fallback =
                        decide_reply(cfg, &mut lock(&bot.reply_gate), channel, reply, followup, bot_in_context, false);
                    tracing::info!(target: "decider", kind = "interjection_fallback", channel,
                        msg_id = %req.message_id, fire = fallback.fire);
                    if fallback.fire {
                        crate::ai::reply::submit(&bot, &req, true);
                    }
                }
            }
        };
        let remembering = async {
            if durable >= cfg.decider_durable_threshold {
                crate::ai::memory::write_for_author(Arc::clone(&bot), req.clone()).await;
            }
        };
        tokio::join!(interjecting, remembering);
    });
}

/// Releases the reservation even if drafting is cancelled. No lock is held across model or Discord work.
struct InterjectionClaim<'a> {
    cooldown: &'a std::sync::Mutex<Cooldown>,
    channel: u64,
    claimed_at: Instant,
    posted: bool,
}

impl Drop for InterjectionClaim<'_> {
    fn drop(&mut self) {
        lock(self.cooldown).finish(self.channel, self.claimed_at, self.posted, Instant::now());
    }
}

/// Draft and deliver the selected interjection, spending the cooldown only when a message is posted.
async fn deliver_interjection(bot: &Arc<Bot>, req: &AiRequest, kind: Interjection, claimed_at: Instant) -> bool {
    let cooldown = match kind {
        Interjection::Note => &bot.note_cooldown,
        Interjection::Ruling | Interjection::Poll => &bot.ruling_cooldown,
    };
    let mut claim = InterjectionClaim { cooldown, channel: req.channel_id.get(), claimed_at, posted: false };
    claim.posted = match kind {
        Interjection::Note => interject::note(bot, req).await,
        Interjection::Ruling => interject::ruling(bot, req).await,
        Interjection::Poll => interject::start_poll(bot, req).await,
    };
    claim.posted
}

#[cfg(test)]
mod tests;
