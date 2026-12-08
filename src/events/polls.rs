//! Polls: votes are counted on the cached poll, and every ended poll gets a reaction.

use std::sync::Arc;

use anyhow::Result;
use twilight_model::{
    channel::Message,
    id::{Id, marker::MessageMarker},
};

use crate::{ai, bot::Bot};

/// Counts a vote added to, or removed from, `answer` of the poll in `message`.
pub fn vote(bot: &Bot, message: Id<MessageMarker>, answer: u8, added: bool) {
    let cached = bot.cache.message(message).inspect(|cached| cached.vote(answer, added)).is_some();
    tracing::info!(msg_id = %message, answer, added, cached, "Poll vote");
}

/// Reacts to Discord's announcement that a poll ended.
pub async fn ended(bot: &Arc<Bot>, msg: &Message) -> Result<()> {
    if bot.ai.is_none() || bot.channel_limit.hit(msg.channel_id.get()).is_some() {
        return Ok(());
    }
    let req = ai::voice::prepare(bot, msg).await?;
    ai::reply::submit(bot, &req, true);
    Ok(())
}
