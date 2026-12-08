//! Unprompted interjections: a Community Note on a confidently wrong claim, and a ruling or poll on an argument.

mod format;

use self::format::{Settlement, TIMEOUT, note_embed, note_text, parse_response, poll_body, settlement};
use super::{
    AiRequest,
    content::transcript_line,
    openrouter::{self, ChatRequest, Message, Role},
    prompt::defanged,
};
use crate::{bot::Bot, decider::questions};
use anyhow::{Result, anyhow};
use serde::de::DeserializeOwned;
use serde_json::json;
use std::{fmt::Write as _, sync::Arc};
use twilight_http::{request::Request, response::marker::EmptyBody, routing::Route};
use twilight_model::channel::message::AllowedMentions;

/// Instructions for drafting a Community Note. Static, so providers can cache them.
const NOTE_SYSTEM: &str = include_str!("../prompts/community_note.md");
/// Instructions for settling an argument. Static, so providers can cache them.
const RULING_SYSTEM: &str = include_str!("../prompts/ruling.md");
const POLL_SYSTEM: &str = include_str!("../prompts/poll.md");

/// The data the model works on: the conversation, the message being replied to and the message itself.
fn input(conversation: &[String], req: &AiRequest) -> String {
    let mut input = String::new();
    if !conversation.is_empty() {
        input.push_str("<chat_log>\n");
        for line in conversation {
            let _ = writeln!(input, "{}", defanged(line));
        }
        input.push_str("</chat_log>\n");
    }
    if let Some(target) = &req.reply_target {
        let _ = writeln!(input, "<replied_to>\n{}\n</replied_to>", defanged(target));
    }
    let latest = transcript_line(&req.user_name, &req.message);
    let _ = write!(input, "<latest>\n{}\n</latest>", defanged(&latest));
    input
}

fn request(bot: &Bot, system: &str, input: String, max_tokens: u32, effort: &str) -> ChatRequest {
    let model = bot.config.openrouter_model.clone();
    ChatRequest {
        temperature: openrouter::temperature(&model, 0.4),
        model,
        messages: vec![Message::new(Role::System, system), Message::new(Role::User, input)],
        max_tokens,
        response_format: Some(json!({ "type": "json_object" })),
        reasoning: Some(json!({ "effort": effort })),
        ..Default::default()
    }
}

async fn ask<T: DeserializeOwned>(bot: &Bot, request: &ChatRequest) -> Result<T> {
    let ai = bot.ai.as_ref().ok_or_else(|| anyhow!("OpenRouter API key not configured"))?;
    parse_response(&ai.complete(request, TIMEOUT).await?)
}

/// Replies to `req` with a Community Note, unless the model decides the claim isn't actually wrong.
pub async fn note(bot: &Bot, req: &AiRequest) -> bool {
    match post_note(bot, req).await {
        Ok(posted) => {
            tracing::info!(target: "decider", kind = "note", channel = %req.channel_id,
                msg_id = %req.message_id, posted);
            posted
        }
        Err(error) => {
            tracing::warn!(target: "decider", kind = "note", channel = %req.channel_id,
                msg_id = %req.message_id, "failed: {error}");
            false
        }
    }
}

/// Returns whether a note was posted.
async fn post_note(bot: &Bot, req: &AiRequest) -> Result<bool> {
    // Accuracy matters most here, so the model gets to think and the room to do it.
    let request = request(bot, NOTE_SYSTEM, input(questions::recent(req), req), 4096, "medium");
    let Some(text) = note_text(&ask(bot, &request).await?) else { return Ok(false) };
    if !super::reply::is_current(bot, req) {
        return Ok(false);
    }
    let embeds = [note_embed(text)];
    let mentions = AllowedMentions::default();
    let mut message = bot.http.create_message(req.channel_id).embeds(&embeds).allowed_mentions(Some(&mentions));
    if let Some(reply_to) = req.reply_ref() {
        message = message.reply(reply_to);
    }
    message.await?;
    Ok(true)
}

/// Settles the argument `req` is part of with a ruling or a poll, unless the model sees no argument to settle.
pub async fn ruling(bot: &Arc<Bot>, req: &AiRequest) -> bool {
    match post_settlement(bot, req, false).await {
        Ok(action) => {
            tracing::info!(target: "decider", kind = "ruling", channel = %req.channel_id,
                msg_id = %req.message_id, action);
            action != "none"
        }
        Err(error) => {
            tracing::warn!(target: "decider", kind = "ruling", channel = %req.channel_id,
                msg_id = %req.message_id, "failed: {error}");
            false
        }
    }
}

/// Puts an open choice to the room without requiring an argument.
pub async fn start_poll(bot: &Arc<Bot>, req: &AiRequest) -> bool {
    match post_settlement(bot, req, true).await {
        Ok(action) => {
            tracing::info!(target: "decider", kind = "poll", channel = %req.channel_id,
                msg_id = %req.message_id, action);
            action == "poll"
        }
        Err(error) => {
            tracing::warn!(target: "decider", kind = "poll", channel = %req.channel_id,
                msg_id = %req.message_id, "failed: {error}");
            false
        }
    }
}

/// Returns what was posted: `ruling`, `poll` or `none`.
async fn post_settlement(bot: &Arc<Bot>, req: &AiRequest, only_poll: bool) -> Result<&'static str> {
    let system = if only_poll { POLL_SYSTEM } else { RULING_SYSTEM };
    let request = request(bot, system, input(&req.conversation, req), 2048, "low");
    let Some(settlement) = settlement(ask(bot, &request).await?) else { return Ok("none") };
    if only_poll && !matches!(settlement, Settlement::Poll(..)) {
        return Ok("none");
    }
    if !super::reply::is_current(bot, req) {
        return Ok("none");
    }
    let posted = match settlement {
        Settlement::Ruling(text) => {
            let mentions = AllowedMentions::default();
            let mut message = bot.http.create_message(req.channel_id).content(&text).allowed_mentions(Some(&mentions));
            if let Some(reply_to) = req.reply_ref() {
                message = message.reply(reply_to);
            }
            message.await?;
            "ruling"
        }
        Settlement::Poll(poll, hours) => {
            let route = Route::CreateMessage { channel_id: req.channel_id.get() };
            let request = Request::builder(&route).json(&poll_body(&poll, hours, req.reply_ref())).build()?;
            bot.http.request::<EmptyBody>(request).await?;
            "poll"
        }
    };
    Ok(posted)
}

#[cfg(test)]
mod tests;
