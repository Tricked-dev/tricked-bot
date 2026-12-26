//! Streaming a reply into a Discord message that grows as the model writes.

use std::{pin::pin, sync::Arc, time::Instant};

use anyhow::Result;
use futures_util::{Stream, StreamExt};
use twilight_http::Client as HttpClient;
use twilight_model::id::{
    Id,
    marker::{ChannelMarker, MessageMarker},
};

use super::{
    AI_ERROR,
    post::{Payload, PostedSlot, post},
};
use crate::ai::{output, timing};

/// How often a streaming reply is edited with newly generated text.
const EDIT_INTERVAL: std::time::Duration = std::time::Duration::from_millis(1500);

/// A reply stream that ran to the end.
pub(super) struct Streamed {
    /// Whether a message was posted; not when nothing presentable came.
    pub posted: bool,
    /// Everything the model sent, directives included.
    pub raw: String,
}

/// Posts the reply as soon as it has presentable text, then edits it at most every [`EDIT_INTERVAL`] and once more at
/// the end. A stream error replaces the text with the error.
///
/// Returns `None` when the stream failed or the reply couldn't be posted.
pub(super) async fn stream_to_discord(
    http: &Arc<HttpClient>,
    deltas: impl Stream<Item = Result<String>>,
    channel_id: Id<ChannelMarker>,
    source: Id<MessageMarker>,
    reply_to: Option<Id<MessageMarker>>,
    posted_slot: &Arc<PostedSlot>,
) -> Option<Streamed> {
    let mut deltas = pin!(deltas);
    let started = Instant::now();
    let mut first_delta = true;
    let mut raw = String::new();
    let mut failure = None;
    let mut changed = false;
    let mut message_id = None;
    let mut last_sent = String::new();
    let mut tick = tokio::time::interval(EDIT_INTERVAL);
    loop {
        let (finished, edit_due) = tokio::select! {
            next = deltas.next() => match next {
                Some(Ok(delta)) => {
                    if first_delta && !delta.is_empty() {
                        timing::record(source, "first_delta", started);
                        first_delta = false;
                    }
                    raw.push_str(&delta);
                    changed = true;
                    (false, false)
                }
                Some(Err(error)) => {
                    tracing::error!("AI stream failed: {error}");
                    failure = Some(output::discord_text(&format!("{AI_ERROR}: {error}")));
                    changed = true;
                    (true, false)
                }
                None => (true, false),
            },
            _ = tick.tick() => (false, true),
        };
        // Cleaning up the text is linear in its length, so it only happens when the result is about to be sent.
        if changed && (finished || edit_due || message_id.is_none()) {
            changed = false;
            let text = failure.clone().or_else(|| output::presentable(&raw)).unwrap_or_default();
            if !text.trim().is_empty() && text != last_sent {
                if let Some(id) = message_id {
                    match http.update_message(channel_id, id).content(Some(&text)).await {
                        Ok(_) => last_sent = text,
                        Err(error) => {
                            tracing::warn!("AI message update failed: {error}");
                            if finished {
                                // There is no later flush, so the final edit gets its one retry now.
                                if let Err(error) = http.update_message(channel_id, id).content(Some(&text)).await {
                                    tracing::warn!("AI message update retry failed: {error}");
                                }
                            } else {
                                // Retry on the next tick or the final flush, even if no more text arrives.
                                changed = true;
                            }
                        }
                    }
                } else if finished || text.split_whitespace().count() >= 2 || text.ends_with(char::is_whitespace) {
                    let id = post(http, channel_id, reply_to, Payload::Text(text.clone()), posted_slot).await?;
                    timing::record(source, "first_post", started);
                    message_id = Some(id);
                    last_sent = text;
                } else {
                    // Keep a partial first word pending so completion flushes a one-word reply too.
                    changed = true;
                }
            }
        }
        if finished {
            timing::record(source, "stream_total", started);
            return failure.is_none().then(|| Streamed { posted: message_id.is_some(), raw });
        }
    }
}
