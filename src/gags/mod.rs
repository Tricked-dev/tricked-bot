//! What the bot does with an ordinary guild message, short of the AI deciding to reply on its own.

mod dad_joke;
mod nickname;
mod ratewaifu;
mod responders;
mod response;
mod topic;
mod zalgo;

use std::{sync::Arc, time::Duration};

use anyhow::Result;
use rand::{random_range, random_ratio, seq::SliceRandom};
use twilight_model::channel::Message;

pub use response::Response;

use crate::{
    ai::{self, AiRequest},
    bot::Bot,
    db, quiz,
    services::qalc,
};

/// Odds of echoing a message in zalgo.
const ZALGO_ODDS: u32 = 75;
/// Odds of renaming the author after someone else.
const NICKNAME_ODDS: u32 = 500;
/// Odds of shuffling the words of a message.
const SHUFFLE_ODDS: u32 = 55;

/// Runs the first of the bot's gags that applies to `msg`. A `direct` message gets an AI reply if no canned one fits.
pub async fn handle(bot: &Arc<Bot>, msg: &Message, req: &AiRequest, direct: bool) -> Result<Response> {
    if let Some(response) = responders::answer(&msg.content) {
        return Ok(response);
    }
    if let Some(response) = quiz::answer(bot, msg).await {
        return Ok(response);
    }
    if let Some(response) = quiz::maybe_start(bot, msg).await {
        return Ok(response);
    }
    if let Some(level) = award_xp(bot, msg).await? {
        tokio::time::sleep(Duration::from_millis(random_range(3000..8000))).await;
        let congrats = format!("Congrats <@{}>! You are now level {level}!", msg.author.id);
        return Ok(Response::text(congrats).reply().mention_author());
    }
    if let Some(candidate) = ratewaifu::parse_command(&msg.content) {
        return Ok(ratewaifu::rate(bot, candidate).await.reply());
    }
    let lower = msg.content.to_lowercase();
    if let Some(response) = topic::maybe_rename(bot, msg, &lower).await? {
        return Ok(response);
    }
    if let Some(response) = dad_joke::answer(&lower, &msg.content) {
        return Ok(response);
    }
    if direct && bot.ai.is_some() {
        ai::reply::submit(bot, req, true);
        return Ok(Response::Nothing);
    }
    if random_ratio(1, ZALGO_ODDS) {
        return Ok(Response::text(zalgo::zalgify(&msg.content)).reply());
    }
    if random_ratio(1, NICKNAME_ODDS) {
        nickname::steal(bot, msg).await?;
        return Ok(Response::Nothing);
    }
    if random_ratio(1, SHUFFLE_ODDS) {
        return Ok(Response::text(shuffle(&msg.content)).reply());
    }
    if let Some(expression) = lower.strip_prefix("qalc ").or_else(|| lower.strip_prefix("calc ")) {
        return Ok(Response::text(qalc::answer(expression).await).reply());
    }
    Ok(Response::Nothing)
}

/// Some XP for every message, and some extra for every attachment. Returns the new level on a level-up.
async fn award_xp(bot: &Bot, msg: &Message) -> Result<Option<i32>> {
    let xp = random_range(5..20) + (0..msg.attachments.len()).map(|_| random_range(2..7)).sum::<i32>();
    db::users::award_xp(&bot.db, msg.author.id.get(), &msg.author.name, xp, false).await
}

/// The words of `content` in a random order.
fn shuffle(content: &str) -> String {
    let mut words: Vec<_> = content.split(' ').collect();
    words.shuffle(&mut rand::rng());
    words.join(" ")
}

#[cfg(test)]
mod tests {
    #[test]
    fn shuffling_keeps_every_word() {
        let mut words: Vec<_> = super::shuffle("a b c d").split(' ').map(str::to_owned).collect();
        words.sort_unstable();
        assert_eq!(words, ["a", "b", "c", "d"]);
    }
}
