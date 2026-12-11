//! Messages in a server.

use std::{sync::Arc, time::Duration};

use anyhow::Result;
use twilight_model::{channel::Message, id::Id};

use crate::{
    ai,
    bot::Bot,
    config::ReplyMode,
    decider::check,
    gags::{self, Response},
    settings::Settings,
    sync::lock,
};

/// Waiting out a user rate limit is preferred over dropping the message when it is about to lift.
const MAX_RATE_LIMIT_WAIT: Duration = Duration::from_secs(5);

/// Runs the gags, the AI and the background check on a server message.
pub async fn message(bot: &Arc<Bot>, msg: &Message) -> Result<()> {
    if bot.config.today_i_channel == Some(msg.channel_id.get()) && !msg.content.to_lowercase().starts_with("today i") {
        bot.http.delete_message(msg.channel_id, msg.id).await?;
        return Ok(());
    }
    let settings = bot.settings.get(msg.guild_id);
    if !within_limits(bot, msg, &settings).await {
        return Ok(());
    }
    let ai_allowed = settings.ai_allowed(msg.channel_id);
    let direct = ai::is_direct(msg, bot.id);
    if !direct {
        lock(&bot.reply_gate).count(msg.channel_id.get());
        tracing::info!(target: "decider", kind = "count", channel = %msg.channel_id, msg_id = %msg.id);
    }
    // Where the AI is off, voice messages aren't transcribed and nothing is remembered.
    let req = if ai_allowed { ai::voice::prepare(bot, msg).await? } else { bot.snapshot(msg) };
    // A newer message from someone still waiting on a reply restarts it, whether or not it pings the bot.
    let restarted = ai_allowed && ai::reply::submit(bot, &req, false);
    let response =
        ai::timing::measure(msg.id, "responders", gags::handle(bot, msg, &req, &settings, direct && ai_allowed)).await;
    // Dispatch before sending a gag's response, so even failed sends keep the durable check.
    let answered = restarted || direct || !matches!(response, Ok(Response::Nothing));
    let ask_reply = ai_allowed && !answered && bot.ai.is_some() && bot.config.decider_reply_mode != ReplyMode::Off;
    if ai_allowed {
        check::spawn(Arc::clone(bot), req, ask_reply);
    }
    response?.send(bot, msg).await
}

/// Applies the server's channel and member limits, waiting out the latter when it lifts soon.
async fn within_limits(bot: &Bot, msg: &Message, settings: &Settings) -> bool {
    let (channel, user) = (settings.channel_limit, settings.user_limit);
    if let Some(wait) = bot.channel_limit.hit_within(msg.channel_id.get(), channel.window(), channel.count) {
        tracing::info!(channel = %msg.channel_id, "Channel limit reached, {} seconds remaining", wait.as_secs());
        return false;
    }
    // A message that waited competes for the next window like any other, so a queued burst can't all slip through.
    let member = (msg.guild_id.map_or(0, Id::get), msg.author.id.get());
    while let Some(wait) = bot.user_limit.hit_within(member, user.window(), user.count) {
        tracing::info!(user = %msg.author.id, "User limit reached, {} seconds remaining", wait.as_secs());
        if wait > MAX_RATE_LIMIT_WAIT {
            return false;
        }
        tokio::time::sleep(wait).await;
    }
    true
}
