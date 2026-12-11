//! What a reply sends after its text: a reaction GIF and a voice message.

use std::sync::Arc;

use super::post::{Payload, PostedSlot, post};
use crate::{
    ai::{AiRequest, gif, output, timing, voice},
    bot::Bot,
    db,
    sync::lock,
};

/// Sends the GIF as a separate message containing only its URL, leaving the text reply untouched. Only a GIF-only
/// response gets a reply header; a GIF accompanying text is a plain follow-on message.
pub(super) async fn attach_gif(bot: &Bot, req: &AiRequest, query: &str, text_posted: bool, slot: &Arc<PostedSlot>) {
    if bot.config.disable_gifs {
        return;
    }
    let url = match gif::find(&bot.web, bot.config.klipy_api_key.as_deref(), query).await {
        Ok(Some(url)) => url,
        Ok(None) => {
            tracing::info!(target: "gifs", msg_id = %req.message_id, query, "No GIF found");
            return;
        }
        Err(error) => {
            tracing::warn!(target: "gifs", msg_id = %req.message_id, query, "GIF search failed: {error}");
            return;
        }
    };
    let reply_to = req.reply_ref().filter(|_| !text_posted);
    post(&bot.http, req.channel_id, reply_to, Payload::Text(url), slot).await;
}

/// Sends `text` as a voice message, or as text when synthesis or posting fails and nothing else was posted.
pub(super) async fn attach_voice(bot: &Bot, req: &AiRequest, text: &str, slot: &Arc<PostedSlot>) {
    if bot.config.disable_voice || bot.config.openrouter_tts_model.is_empty() {
        return;
    }
    match timing::measure(req.message_id, "tts", voice::synthesize(bot, text)).await {
        Ok(clip) => {
            let spoken = clip.text.clone();
            let reply_to = req.reply_ref().filter(|_| lock(slot).ids.is_empty());
            if let Some(id) = post(&bot.http, req.channel_id, reply_to, Payload::Voice(clip), slot).await {
                bot.voice.remember(id.get(), spoken.clone());
                let model = &bot.config.openrouter_tts_model;
                if let Err(error) =
                    db::voice::save_spoken(&bot.db, id.get(), req.channel_id.get(), &spoken, model).await
                {
                    tracing::warn!(target: "voice", msg_id = %id, %error, "Saving generated speech text failed");
                }
                return;
            }
        }
        Err(error) => tracing::warn!(target: "voice", msg_id = %req.message_id, %error, "Voice synthesis failed"),
    }
    if lock(slot).ids.is_empty() {
        post(&bot.http, req.channel_id, req.reply_ref(), Payload::Text(output::discord_text(text)), slot).await;
    }
}
