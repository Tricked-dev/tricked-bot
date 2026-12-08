//! Occasionally replaces a channel's topic with a message from it.

use anyhow::Result;
use rand::random_ratio;
use twilight_model::channel::Message;

use super::Response;
use crate::bot::Bot;

/// Odds that a message in a rename channel becomes its topic.
const ODDS: u32 = 10;

/// Renames the topic, or objects to furry speak. `None` when the message isn't picked.
pub async fn maybe_rename(bot: &Bot, msg: &Message, lower: &str) -> Result<Option<Response>> {
    // One cooldown covers every channel. Hitting it claims the cooldown before the request, so a concurrent message
    // can't change a topic too.
    if !bot.config.rename_channels.contains(&msg.channel_id.get())
        || !random_ratio(1, ODDS)
        || bot.topic_limit.hit(0).is_some()
    {
        return Ok(None);
    }
    if lower.contains("uwu") || lower.contains("owo") {
        return Ok(Some(Response::text("No furry shit!!!!!")));
    }
    bot.http.update_channel(msg.channel_id).topic(&msg.content).await?;
    tracing::info!("Channel topic changed");
    Ok(Some(Response::Nothing))
}
