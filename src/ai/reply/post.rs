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

/// Only a GIF-only response gets a reply header; a GIF accompanying text is a plain follow-on message.
pub(super) async fn post_gif(
    http: &Arc<HttpClient>,
    channel: Id<ChannelMarker>,
    reply_to: Option<Id<MessageMarker>>,
    text_posted: bool,
    url: String,
    slot: &Arc<PostedSlot>,
) -> Option<Id<MessageMarker>> {
    post(http, channel, reply_to.filter(|_| !text_posted), Some(url), slot).await
}

/// Finish a Discord POST even if its caller is aborted. Register the ID and cancellation under one lock, deleting
/// a late result when cancellation won the race. Covers text, GIF-only replies and error messages.
pub(super) async fn post(
    http: &Arc<HttpClient>,
    channel_id: Id<ChannelMarker>,
    reply_to: Option<Id<MessageMarker>>,
    text: Option<String>,
    slot: &Arc<PostedSlot>,
) -> Option<Id<MessageMarker>> {
    post_inner(http, channel_id, reply_to, text, None, slot).await
}

pub(super) async fn post_inner(
    http: &Arc<HttpClient>,
    channel_id: Id<ChannelMarker>,
    reply_to: Option<Id<MessageMarker>>,
    text: Option<String>,
    voice: Option<voice::VoiceClip>,
    slot: &Arc<PostedSlot>,
) -> Option<Id<MessageMarker>> {
    let (http, slot) = (Arc::clone(http), Arc::clone(slot));
    tokio::spawn(async move {
        if lock(&slot).cancelled {
            return None;
        }
        let response = if let Some(clip) = &voice {
            let request = voice::upload_request(channel_id.get(), reply_to.map(Id::get), clip)
                .inspect_err(|error| tracing::warn!(%error, "Building voice message failed"))
                .ok()?;
            http.request::<twilight_model::channel::Message>(request).await
        } else {
            let mut request = http.create_message(channel_id);
            if let Some(reply_to) = reply_to {
                request = request.reply(reply_to);
            }
            if let Some(text) = &text {
                request = request.content(text);
            }
            request.await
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
            if state.cancelled {
                true
            } else {
                state.ids.push(message.id);
                false
            }
        };
        if cancelled {
            if let Err(error) = http.delete_message(channel_id, message.id).await {
                tracing::warn!(%error, msg_id = %message.id, "Deleting cancelled late reply failed");
            }
            None
        } else {
            Some(message.id)
        }
    })
    .await
    .ok()
    .flatten()
}
