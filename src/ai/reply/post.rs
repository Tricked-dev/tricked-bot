//! Posting a reply's messages so that a cancelled reply never leaves one behind.

use std::sync::{Arc, Mutex};

use twilight_http::Client as HttpClient;
use twilight_model::id::{
    Id,
    marker::{ChannelMarker, MessageMarker},
};

use crate::ai::voice;
use crate::sync::lock;

#[derive(Debug, Default)]
pub(super) struct PostedState {
    pub(super) ids: Vec<Id<MessageMarker>>,
    pub(super) cancelled: bool,
}

pub(super) type PostedSlot = Mutex<PostedState>;

/// What a reply posts: text, or a native voice message.
pub(super) enum Payload {
    Text(String),
    Voice(voice::VoiceClip),
}

/// Finish a Discord POST even if its caller is aborted. Register the ID and cancellation under one lock, deleting
/// a late result when cancellation won the race. Covers text, GIFs, voice messages and error messages.
pub(super) async fn post(
    http: &Arc<HttpClient>,
    channel_id: Id<ChannelMarker>,
    reply_to: Option<Id<MessageMarker>>,
    payload: Payload,
    slot: &Arc<PostedSlot>,
) -> Option<Id<MessageMarker>> {
    let (http, slot) = (Arc::clone(http), Arc::clone(slot));
    tokio::spawn(async move {
        if lock(&slot).cancelled {
            return None;
        }
        let response = match &payload {
            Payload::Voice(clip) => {
                let request = voice::upload_request(channel_id.get(), reply_to.map(Id::get), clip)
                    .inspect_err(|error| tracing::warn!(%error, "Building voice message failed"))
                    .ok()?;
                http.request::<twilight_model::channel::Message>(request).await
            }
            Payload::Text(text) => {
                let request = http.create_message(channel_id).content(text);
                match reply_to {
                    Some(reply_to) => request.reply(reply_to).await,
                    None => request.await,
                }
            }
        }
        .inspect_err(|error| tracing::warn!("AI initial message failed: {error}"))
        .ok()?;
        let message = response
            .model()
            .await
            .inspect_err(|error| tracing::warn!("AI posted message decode failed: {error}"))
            .ok()?;
        let cancelled = {
            let mut state = lock(&slot);
            if !state.cancelled {
                state.ids.push(message.id);
            }
            state.cancelled
        };
        if !cancelled {
            return Some(message.id);
        }
        if let Err(error) = http.delete_message(channel_id, message.id).await {
            tracing::warn!(%error, msg_id = %message.id, "Deleting cancelled late reply failed");
        }
        None
    })
    .await
    .ok()
    .flatten()
}
