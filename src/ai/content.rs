//! Messages as the models read them: one transcript line each, with polls, poll results and embeds as text.

use super::prompt;
use twilight_model::{channel::message::Embed, poll::Poll};

/// Upper bound on characters taken from any single message.
pub(super) const MESSAGE_CHARS: usize = 2400;
/// How many earlier channel messages are included as conversation context.
pub(super) const CONTEXT_MESSAGES: usize = 25;

pub fn transcript_line(name: &str, content: &str) -> String {
    let content: String = content.chars().take(MESSAGE_CHARS).collect();
    format!("{name}: {}", content.replace('\n', " "))
}

pub(super) fn push_line(text: &mut String, line: &str) {
    if !text.is_empty() {
        text.push('\n');
    }
    text.push_str(line);
}

/// A poll as one line with its vote counts, like `[poll: game tonight? | minecraft 3, terraria 1 | 40m left]`.
pub(super) fn poll_text(poll: &Poll, now_ms: i64) -> String {
    let answers: Vec<_> = poll
        .answers
        .iter()
        .map(|answer| {
            let text = answer.poll_media.text.as_deref().unwrap_or_default();
            // Discord leaves results out until someone votes.
            let count = poll.results.iter().flat_map(|results| &results.answer_counts);
            let count = count.filter(|count| count.id == answer.answer_id).map(|count| count.count).sum::<u64>();
            format!("{text} {count}")
        })
        .collect();
    let finalized = poll.results.as_ref().is_some_and(|results| results.is_finalized);
    let left_ms = poll.expiry.map(|expiry| expiry.as_micros() / 1000 - now_ms);
    let state = match left_ms {
        _ if finalized => " | closed".to_owned(),
        Some(left) if left <= 0 => " | closed".to_owned(),
        Some(left) => format!(" | {} left", prompt::short_age(u64::try_from(left / 60_000).unwrap_or_default())),
        None => String::new(),
    };
    format!("[poll: {} | {}{state}]", poll.question.text.as_deref().unwrap_or_default(), answers.join(", "))
}

/// Discord's poll result embed as one line, like `[poll ended: game tonight? | winner minecraft, 3 of 4 votes]`.
pub(super) fn poll_result_text(embed: &Embed) -> Option<String> {
    if embed.kind != "poll_result" {
        return None;
    }
    let field = |name: &str| embed.fields.iter().find(|field| field.name == name).map(|field| field.value.as_str());
    let question = field("poll_question_text").unwrap_or_default();
    let total = field("total_votes").unwrap_or("0");
    Some(match (field("victor_answer_text"), field("victor_answer_votes")) {
        (Some(winner), Some(votes)) => format!("[poll ended: {question} | winner {winner}, {votes} of {total} votes]"),
        _ => format!("[poll ended: {question} | no single winner, {total} votes]"),
    })
}
