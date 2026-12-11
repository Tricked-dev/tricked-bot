//! Unprompted interjections: a Community Note on a confidently wrong claim, and a ruling or poll on an argument.

mod format;

use self::format::{Settlement, TIMEOUT, note_embed, note_text, poll_body, settlement};
use super::{AiRequest, content::transcript_line, openrouter::ChatRequest, prompt::defanged};
use crate::{bot::Bot, decider::questions};
use anyhow::Result;
use serde::de::DeserializeOwned;
use serde_json::json;
use std::fmt::Write as _;
use twilight_http::{
    request::{Request, channel::message::CreateMessage},
    response::marker::EmptyBody,
    routing::Route,
};

/// Instructions for drafting a Community Note. Static, so providers can cache them.
const NOTE_SYSTEM: &str = include_str!("../prompts/community_note.md");
/// Instructions for settling an argument. Static, so providers can cache them.
const RULING_SYSTEM: &str = include_str!("../prompts/ruling.md");
const POLL_SYSTEM: &str = include_str!("../prompts/poll.md");

/// An unprompted post that takes the place of a reply.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Interjection {
    Note,
    Ruling,
    Poll,
}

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

async fn ask<T: DeserializeOwned>(bot: &Bot, system: &str, input: String, max_tokens: u32, effort: &str) -> Result<T> {
    let request = ChatRequest::new(&bot.config.openrouter_model, system, input, max_tokens)
        .with_temperature(0.4)
        .with_reasoning(json!({ "effort": effort }));
    bot.ai()?.complete_json(request, TIMEOUT).await
}

/// A message to the channel of `req`, replying to it when Discord allows.
fn message<'a>(bot: &'a Bot, req: &AiRequest) -> CreateMessage<'a> {
    let message = bot.http.create_message(req.channel_id);
    match req.reply_ref() {
        Some(reply_to) => message.reply(reply_to),
        None => message,
    }
}

/// Posts `kind` in reply to `req`, unless the model backs out. Returns whether anything was posted.
pub async fn interject(bot: &Bot, req: &AiRequest, kind: Interjection) -> bool {
    let result = match kind {
        Interjection::Note => post_note(bot, req).await,
        Interjection::Ruling | Interjection::Poll => post_settlement(bot, req, kind == Interjection::Poll).await,
    };
    match result {
        Ok(action) => {
            tracing::info!(target: "decider", ?kind, channel = %req.channel_id, msg_id = %req.message_id, action);
            action != "none"
        }
        Err(error) => {
            tracing::warn!(target: "decider", ?kind, channel = %req.channel_id, msg_id = %req.message_id,
                "failed: {error}");
            false
        }
    }
}

/// Returns `note`, or `none` when the model decides the claim isn't actually wrong.
async fn post_note(bot: &Bot, req: &AiRequest) -> Result<&'static str> {
    // Accuracy matters most here, so the model gets to think and the room to do it.
    let response = ask(bot, NOTE_SYSTEM, input(questions::recent(req), req), 4096, "medium").await?;
    let Some(text) = note_text(&response) else { return Ok("none") };
    if !super::reply::is_current(bot, req) {
        return Ok("none");
    }
    message(bot, req).embeds(&[note_embed(text)]).await?;
    Ok("note")
}

/// Returns what was posted: `ruling`, `poll` or `none`. With `only_poll`, an open choice is put to the room without
/// requiring an argument.
async fn post_settlement(bot: &Bot, req: &AiRequest, only_poll: bool) -> Result<&'static str> {
    let system = if only_poll { POLL_SYSTEM } else { RULING_SYSTEM };
    let Some(settlement) = settlement(ask(bot, system, input(&req.conversation, req), 2048, "low").await?) else {
        return Ok("none");
    };
    if (only_poll && !matches!(settlement, Settlement::Poll(..))) || !super::reply::is_current(bot, req) {
        return Ok("none");
    }
    match settlement {
        Settlement::Ruling(text) => {
            message(bot, req).content(&text).await?;
            Ok("ruling")
        }
        Settlement::Poll(poll, hours) => {
            let route = Route::CreateMessage { channel_id: req.channel_id.get() };
            let request = Request::builder(&route).json(&poll_body(&poll, hours, req.reply_ref())).build()?;
            bot.http.request::<EmptyBody>(request).await?;
            Ok("poll")
        }
    }
}

#[cfg(test)]
mod tests;
