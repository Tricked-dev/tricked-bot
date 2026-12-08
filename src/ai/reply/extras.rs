//! What a reply sends after its text: a reaction GIF and a voice message.

use std::sync::Arc;

use super::post::{PostedSlot, post, post_gif, post_inner};
use crate::{
    ai::{AiRequest, gif, output, timing, voice},
    bot::Bot,
    db,
    sync::lock,
};

/// Sends the GIF as a separate message containing only its URL, leaving the text reply untouched.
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
    post_gif(&bot.http, req.channel_id, req.reply_ref(), text_posted, url, slot).await;
}

pub(super) async fn attach_voice(bot: &Bot, req: &AiRequest, text: &str, slot: &Arc<PostedSlot>) {
    if bot.config.disable_voice || bot.config.openrouter_tts_model.is_empty() {
        return;
    }
    let clip = match timing::measure(req.message_id, "tts", voice::synthesize(bot, text)).await {
        Ok(clip) => clip,
        Err(error) => {
            tracing::warn!(target: "voice", msg_id = %req.message_id, %error, "Voice synthesis failed");
            if lock(slot).ids.is_empty() {
                post(&bot.http, req.channel_id, req.reply_ref(), Some(output::discord_text(text)), slot).await;
            }
            return;
        }
    };
    let spoken = clip.text.clone();
    let reply_to = req.reply_ref().filter(|_| lock(slot).ids.is_empty());
    if let Some(id) = post_inner(&bot.http, req.channel_id, reply_to, None, Some(clip), slot).await {
        bot.voice.remember(id.get(), spoken.clone());
        if let Err(error) =
            db::voice::save_spoken(&bot.db, id.get(), req.channel_id.get(), &spoken, &bot.config.openrouter_tts_model)
                .await
        {
            tracing::warn!(target: "voice", msg_id = %id, %error, "Saving generated speech text failed");
        }
    } else {
        let empty = lock(slot).ids.is_empty();
        if empty {
            post(&bot.http, req.channel_id, req.reply_ref(), Some(output::discord_text(text)), slot).await;
        }
    }
}
