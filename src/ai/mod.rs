//! Everything behind the bot's AI persona: prompting, streaming replies, memories and media.

pub mod content;
mod request;

pub mod budget;
pub mod cleanup;
pub mod embeddings;
pub mod gif;
pub mod interject;
pub mod media;
pub mod memory;
pub mod openrouter;
pub mod output;
pub mod predictions;
pub mod prompt;
pub mod recall;
pub mod refusal;
pub mod reply;
pub mod timing;
pub mod voice;
pub use self::request::AiRequest;
use twilight_model::{
    channel::{Message, message::MessageType},
    id::{Id, marker::UserMarker},
};

/// The name the persona uses for itself in transcripts and prompts.
pub const PERSONA: &str = "The Trickster";

/// Whether the message pings or replies to the bot.
pub fn is_direct(msg: &Message, bot: Id<UserMarker>) -> bool {
    msg.mentions.iter().any(|user| user.id == bot)
        || msg.content.contains(&format!("<@{bot}>"))
        || msg.content.contains(&format!("<@!{bot}>"))
        || msg.referenced_message.as_ref().is_some_and(|reply| reply.author.id == bot)
}

/// Whether Discord allows replying to `msg`, which it refuses for system messages.
pub fn replyable(msg: &Message) -> bool {
    matches!(
        msg.kind,
        MessageType::Regular | MessageType::Reply | MessageType::ChatInputCommand | MessageType::ContextMenuCommand
    )
}

/// Runs `work` on a copy of `state` every `period` in the background, skipping ticks missed while it was busy.
pub fn spawn_every<S, F, Fut>(period: std::time::Duration, state: S, work: F)
where
    S: Clone + Send + 'static,
    F: Fn(S) -> Fut + Send + 'static,
    Fut: Future<Output = ()> + Send,
{
    tokio::spawn(async move {
        let mut interval = tokio::time::interval(period);
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            interval.tick().await;
            work(state.clone()).await;
        }
    });
}

/// Whether `msg` is Discord's announcement that a poll ended.
pub fn is_poll_result(msg: &Message) -> bool {
    msg.embeds.iter().any(|embed| embed.kind == "poll_result")
}

#[cfg(test)]
pub mod tests;
