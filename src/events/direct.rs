//! Direct messages: always answered by the AI, within a per-user hourly limit.

use std::sync::Arc;

use anyhow::Result;
use twilight_model::channel::Message;

use crate::{ai, bot::Bot, decider::check};

/// Answers a DM, or says how long until the author may send more.
pub async fn message(bot: &Arc<Bot>, msg: &Message) -> Result<()> {
    if let Some(wait) = bot.dm_limit.hit(msg.author.id.get()) {
        tracing::info!(user = %msg.author.id, "DM rate limit reached, {} seconds remaining", wait.as_secs());
        let notice = format!(
            "You've reached the DM rate limit. Please wait {} seconds before sending more messages.",
            wait.as_secs()
        );
        bot.http.create_message(msg.channel_id).content(&notice).reply(msg.id).await?;
        return Ok(());
    }
    let req = ai::voice::prepare(bot, msg).await?;
    if bot.ai.is_some() {
        ai::reply::submit(bot, &req, true);
    }
    check::spawn(Arc::clone(bot), req, false);
    Ok(())
}
