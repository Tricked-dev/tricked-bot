//! Surprise quizzes: an AI-written mental math question or a "guess this colour" swatch, one per channel.

mod color;
mod math;

use std::time::{Duration, Instant};

use rand::random_ratio;
use twilight_model::{
    channel::Message,
    http::attachment::Attachment,
    id::{
        Id,
        marker::{ChannelMarker, GuildMarker, UserMarker},
    },
    util::Timestamp,
};

use self::color::Rgb;
use crate::{bot::Bot, db, gags::Response, sync::lock, time::unix_now};

/// Each message has a 1 in this many chance of starting each kind of quiz.
const ODDS: u32 = 500;
const MATH_TIME: Duration = Duration::from_secs(30);
const COLOR_TIME: Duration = Duration::from_mins(1);
/// How long an unanswered math quiz times its starter out for.
const TIMEOUT_SECS: i64 = 60;
/// Math answers may be off by this much.
const MATH_TOLERANCE: f64 = 0.1 + 1e-9;

/// A question waiting for its answer.
#[derive(Debug, Clone, PartialEq)]
pub enum Quiz {
    Math { question: String, answer: f64 },
    Color(Rgb),
}

impl Quiz {
    const fn time_limit(&self) -> Duration {
        match self {
            Self::Math { .. } => MATH_TIME,
            Self::Color(_) => COLOR_TIME,
        }
    }

    fn is_correct(&self, guess: &str) -> bool {
        match self {
            Self::Math { answer, .. } => {
                guess.trim().parse::<f64>().is_ok_and(|guess| (answer - guess).abs() <= MATH_TOLERANCE)
            }
            Self::Color(rgb) => rgb.is_close(guess),
        }
    }
}

/// A quiz waiting for an answer in a channel.
#[derive(Debug)]
pub struct PendingQuiz {
    quiz: Quiz,
    user_id: Id<UserMarker>,
    started_at: Instant,
}

/// How a pending quiz ended.
enum Outcome {
    Expired(PendingQuiz),
    Solved(PendingQuiz),
}

/// Checks the message against the channel's pending quiz. Either outcome ends the quiz.
pub async fn answer(bot: &Bot, msg: &Message) -> Option<Response> {
    let outcome = {
        let mut quizzes = lock(&bot.quizzes);
        let pending = quizzes.get(&msg.channel_id)?;
        if pending.started_at.elapsed() > pending.quiz.time_limit() {
            Outcome::Expired(quizzes.remove(&msg.channel_id)?)
        } else if pending.quiz.is_correct(&msg.content) {
            Outcome::Solved(quizzes.remove(&msg.channel_id)?)
        } else {
            return None;
        }
    };
    match outcome {
        Outcome::Expired(PendingQuiz { quiz: Quiz::Math { answer, .. }, user_id, .. }) => {
            if let Some(guild) = msg.guild_id {
                time_out(bot, guild, user_id).await;
            }
            Some(Response::text(format!(
                "<@{user_id}> Time's up! The answer was `{answer:.1}`. You've been timed out for 1 minute."
            )))
        }
        Outcome::Expired(PendingQuiz { quiz: Quiz::Color(rgb), user_id, .. }) => {
            Some(Response::text(format!("<@{user_id}> Time's up! The color was {rgb}.")))
        }
        Outcome::Solved(pending) => solved(bot, msg, pending).await,
    }
}

/// Drops the channel's pending quiz without a word, as when quizzes were switched off while it ran, so switching them
/// back on doesn't time out its starter for a quiz nobody could answer.
pub fn cancel(bot: &Bot, channel: Id<ChannelMarker>) {
    lock(&bot.quizzes).remove(&channel);
}

/// Awards the solver and congratulates them.
async fn solved(bot: &Bot, msg: &Message, pending: PendingQuiz) -> Option<Response> {
    let bonus = rand::random_range(250..1000);
    let level = db::users::award_xp(&bot.db, msg.author.id.get(), &msg.author.name, bonus, true)
        .await
        .inspect_err(|error| tracing::error!("Failed to award quiz XP: {error:?}"))
        .ok()?;
    let earned = match level {
        Some(level) => format!("You earned {bonus} XP and leveled up to level {level}!"),
        None => format!("You earned {bonus} XP!"),
    };
    let author = msg.author.id;
    let text = match pending.quiz {
        Quiz::Math { .. } => format!(
            "<@{author}> Correct! Well done. {earned} (Solved in {:.3}s)",
            pending.started_at.elapsed().as_secs_f64()
        ),
        Quiz::Color(rgb) => format!("<@{author}> Correct! The color was {rgb}. {earned}"),
    };
    Some(Response::text(text).reply())
}

async fn time_out(bot: &Bot, guild: Id<GuildMarker>, user: Id<UserMarker>) {
    let Ok(until) = Timestamp::from_secs(unix_now().as_secs().cast_signed() + TIMEOUT_SECS) else {
        return;
    };
    if let Err(error) = bot.http.update_guild_member(guild, user).communication_disabled_until(Some(until)).await {
        tracing::error!("Failed to time out user: {error:?}");
    }
}

/// Occasionally starts a quiz in the message's channel when none is running.
pub async fn maybe_start(bot: &Bot, msg: &Message) -> Option<Response> {
    let busy = || lock(&bot.quizzes).contains_key(&msg.channel_id);
    let quiz = if bot.ai.is_some() && random_ratio(1, ODDS) && !busy() {
        let (question, answer) = math::question(bot)
            .await
            .inspect_err(|error| tracing::error!("Failed to generate math test: {error:?}"))
            .ok()?;
        Quiz::Math { question, answer }
    } else if random_ratio(1, ODDS) && !busy() {
        Quiz::Color(Rgb::random())
    } else {
        return None;
    };
    let response = announce(&quiz, msg.author.id)?;
    // Another message may have started a quiz while the question was being generated.
    let mut quizzes = lock(&bot.quizzes);
    if quizzes.contains_key(&msg.channel_id) {
        return None;
    }
    quizzes.insert(msg.channel_id, PendingQuiz { quiz, user_id: msg.author.id, started_at: Instant::now() });
    Some(response)
}

/// The message that starts `quiz`.
fn announce(quiz: &Quiz, author: Id<UserMarker>) -> Option<Response> {
    Some(match quiz {
        Quiz::Math { question, .. } => Response::text(format!(
            "<@{author}> **MATH TEST TIME!** Solve this in 30 seconds:\n`{question}`\n(Answer to 1 decimal place)"
        )),
        Quiz::Color(rgb) => {
            let swatch = rgb
                .swatch()
                .inspect_err(|error| tracing::error!("Failed to generate color quiz image: {error:?}"))
                .ok()?;
            Response::text("**COLOR QUIZ TIME!** Guess this color in 60 seconds!\nFormat: `#RRGGBB`")
                .attachments(vec![Attachment::from_bytes("color.png".into(), swatch, 1)])
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn math_answers_allow_one_decimal_of_slack() {
        let quiz = Quiz::Math { question: "10 / 4".into(), answer: 2.5 };
        assert!(quiz.is_correct("2.5"));
        assert!(quiz.is_correct("2.6"));
        assert!(!quiz.is_correct("2.7"));
        assert!(!quiz.is_correct("two"));
        assert!(Quiz::Color(Rgb(0, 0, 0)).is_correct("#000000"));
    }

    #[test]
    fn announcements_carry_the_question_or_the_swatch() {
        let math = announce(&Quiz::Math { question: "2 + 2".into(), answer: 4.0 }, Id::new(5)).unwrap();
        let Response::Message(math) = math else { panic!() };
        assert!(math.text.starts_with("<@5> **MATH TEST TIME!**") && math.text.contains("`2 + 2`"));
        let Response::Message(color) = announce(&Quiz::Color(Rgb(1, 2, 3)), Id::new(5)).unwrap() else { panic!() };
        assert_eq!(color.attachments.len(), 1);
    }
}
