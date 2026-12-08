//! Gateway events: each is handled on its own task once the cache has seen it.

mod changes;
mod direct;
mod guild;
mod log;
mod polls;
pub mod typing;

use std::sync::Arc;

use twilight_gateway::Event;
use twilight_model::channel::Message;

use crate::{ai, bot::Bot, commands};

/// Handles one event, logging any failure.
pub async fn handle(bot: Arc<Bot>, event: Event) {
    log::message(&event);
    let result = match event {
        Event::InteractionCreate(interaction) => commands::handle(&bot, &interaction).await,
        // Poll results are posted as the poll's author, which may be a bot or the bot itself.
        Event::MessageCreate(msg) if msg.guild_id.is_some() && ai::is_poll_result(&msg) => {
            polls::ended(&bot, &msg).await
        }
        Event::MessageCreate(msg) if !msg.author.bot => match msg.guild_id {
            Some(_) => guild::message(&bot, &msg).await,
            None => direct::message(&bot, &msg).await,
        },
        Event::MessageCreate(msg) if allowed_bot(&bot, &msg) => guild::message(&bot, &msg).await,
        Event::MessageUpdate(msg) if !msg.author.bot => changes::edited(&bot, &msg).await,
        Event::MessageDelete(deleted) => changes::deleted(&bot, deleted.channel_id, &[deleted.id]).await,
        Event::MessageDeleteBulk(deleted) => changes::deleted(&bot, deleted.channel_id, &deleted.ids).await,
        Event::TypingStart(typing) => typing::started(&bot, &typing).await,
        Event::MessagePollVoteAdd(vote) => {
            polls::vote(&bot, vote.message_id, vote.answer_id, true);
            Ok(())
        }
        Event::MessagePollVoteRemove(vote) => {
            polls::vote(&bot, vote.message_id, vote.answer_id, false);
            Ok(())
        }
        Event::Ready(_) => {
            tracing::info!("Connected");
            Ok(())
        }
        _ => Ok(()),
    };
    if let Err(error) = result {
        tracing::error!("Error handling event: {error:?}");
    }
}

/// Whether a message from another bot is handled: a server message from an allowed bot, within its rate limit.
fn allowed_bot(bot: &Bot, msg: &Message) -> bool {
    let author = msg.author.id;
    if author == bot.id || msg.guild_id.is_none() || !bot.config.allowed_bots.contains(&author.get()) {
        return false;
    }
    let wait = bot.allowed_bot_limit.hit(author.get());
    if let Some(wait) = wait {
        tracing::info!(user = %author, "Allowed bot limit reached, {} seconds remaining", wait.as_secs());
    }
    wait.is_none()
}

#[cfg(test)]
mod tests {
    use twilight_model::id::Id;

    use super::*;
    use crate::{
        limits::BOT_LIMIT,
        testing::{message, test_bot},
    };

    #[tokio::test]
    async fn only_allowed_bots_in_servers_are_handled_up_to_their_limit() {
        let mut bot = test_bot();
        bot.config.allowed_bots = vec![7, 3];
        let from = |author: u64| {
            let mut msg = message(1, author, "other_bot", "hi");
            msg.author.bot = true;
            msg.guild_id = Some(Id::new(1));
            msg
        };
        assert!(!allowed_bot(&bot, &from(8)), "not on the list");
        assert!(!allowed_bot(&bot, &from(3)), "never itself");
        let mut dm = from(7);
        dm.guild_id = None;
        assert!(!allowed_bot(&bot, &dm), "no DMs");
        for _ in 0..BOT_LIMIT.1 {
            assert!(allowed_bot(&bot, &from(7)));
        }
        assert!(!allowed_bot(&bot, &from(7)), "over the limit");
    }
}
