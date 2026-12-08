//! Edits and deletions of messages the bot may be answering.

use std::sync::Arc;

use anyhow::Result;
use twilight_model::{
    channel::Message,
    id::{
        Id,
        marker::{ChannelMarker, MessageMarker},
    },
};

use crate::{ai, bot::Bot};

/// Editing the text of a message that is still being answered restarts the reply. Finished replies stay as they are.
pub async fn edited(bot: &Arc<Bot>, msg: &Message) -> Result<()> {
    if msg.guild_id.is_some() && !bot.settings.get(msg.guild_id).ai_allowed(msg.channel_id) {
        return Ok(());
    }
    let req = ai::voice::prepare(bot, msg).await?;
    ai::reply::submit(bot, &req, false);
    Ok(())
}

/// Deleting a message takes the bot's replies to it along: an unfinished one is cancelled and finished ones deleted.
pub async fn deleted(bot: &Arc<Bot>, channel: Id<ChannelMarker>, deleted: &[Id<MessageMarker>]) -> Result<()> {
    let cancelled = ai::reply::cancel_answering(bot, channel, deleted);
    for reply in replies_to(bot, channel, deleted).into_iter().filter(|reply| !cancelled.contains(reply)) {
        if let Err(error) = bot.http.delete_message(channel, reply).await {
            tracing::warn!(channel = %channel, msg_id = %reply, "Deleting a reply to a deleted message failed: {error}");
        }
    }
    Ok(())
}

/// The bot's cached messages in `channel` that reply to one of `targets`.
fn replies_to(bot: &Bot, channel: Id<ChannelMarker>, targets: &[Id<MessageMarker>]) -> Vec<Id<MessageMarker>> {
    let (Some(ids), Some(oldest)) = (bot.cache.channel_messages(channel), targets.iter().min()) else {
        return Vec::new();
    };
    // Snowflakes are chronological, so only messages newer than a target can reply to it.
    ids.iter()
        .copied()
        .filter(|id| id > oldest)
        .filter(|id| {
            bot.cache.message(*id).is_some_and(|message| {
                message.author() == bot.id
                    && message
                        .reference()
                        .and_then(|reference| reference.message_id)
                        .is_some_and(|target| targets.contains(&target))
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use twilight_model::channel::message::{MessageReference, MessageReferenceType};

    use super::*;
    use crate::testing::{cache, message, test_bot};

    fn reply(id: u64, author: u64, to: u64) -> Message {
        let mut reply = message(id, author, "someone", "reply");
        reply.reference = Some(MessageReference {
            channel_id: Some(Id::new(1)),
            guild_id: None,
            kind: MessageReferenceType::Default,
            message_id: Some(Id::new(to)),
            fail_if_not_exists: None,
        });
        reply
    }

    #[tokio::test]
    async fn only_the_bots_replies_to_a_deleted_message_are_found() {
        let bot = test_bot();
        cache(&bot, message(10, 2, "alice", "question"));
        cache(&bot, message(12, 3, "bot", "unrelated"));
        for (id, author, to) in [(11, 3, 10), (13, 2, 10), (14, 3, 12), (15, 3, 10)] {
            cache(&bot, reply(id, author, to));
        }
        let mut found = replies_to(&bot, Id::new(1), &[Id::new(10)]);
        found.sort_unstable();
        assert_eq!(found, [Id::new(11), Id::new(15)]);
        assert!(replies_to(&bot, Id::new(2), &[Id::new(10)]).is_empty(), "other channels are not searched");
    }
}
