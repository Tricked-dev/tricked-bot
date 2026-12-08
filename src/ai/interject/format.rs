//! What the drafting model answers for an interjection, and the Discord embed or poll it becomes.

use crate::ai::output;
use anyhow::{Result, anyhow};
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::json;
use std::{fmt::Write as _, time::Duration};
use twilight_model::{
    channel::message::{Embed, embed::EmbedFooter},
    id::{Id, marker::MessageMarker},
    poll::{Poll, PollAnswer, PollLayoutType, PollMedia},
};

pub(super) const NOTE_TITLE: &str = "Readers added context they thought people might want to know";
pub(super) const NOTE_FOOTER: &str = "Do you find this helpful?";
/// The blue of X's Community Notes.
pub(super) const NOTE_COLOR: u32 = 0x1d_9b_f0;
/// Upper bounds on the note and its source, well below Discord's embed limits.
pub(super) const NOTE_CHARS: usize = 1000;
pub(super) const SOURCE_CHARS: usize = 200;
/// Discord's poll limits.
pub(super) const POLL_QUESTION_CHARS: usize = 300;
pub(super) const POLL_ANSWER_CHARS: usize = 55;
pub(super) const POLL_ANSWERS: usize = 10;
/// How many hours a poll may stay open, from Discord's minimum up to a week.
pub(super) const POLL_HOURS: std::ops::RangeInclusive<u32> = 1..=168;
/// How long the model may take to draft an interjection.
pub(super) const TIMEOUT: Duration = Duration::from_secs(90);

#[derive(Debug, Deserialize)]
pub(super) struct NoteResponse {
    pub(super) note: Option<String>,
    #[serde(default)]
    pub(super) source: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "action", rename_all = "lowercase")]
pub(super) enum Verdict {
    #[serde(rename = "none")]
    Pass,
    Ruling {
        ruling: String,
    },
    Poll {
        question: String,
        answers: Vec<String>,
        #[serde(default)]
        hours: Option<u32>,
    },
}

/// What the bot posts to settle an argument.
#[derive(Debug, PartialEq)]
pub(super) enum Settlement {
    Ruling(String),
    Poll(Poll, u32),
}

/// Parses the outermost JSON object, tolerating code fences or prose around it.
pub(super) fn parse_response<T: DeserializeOwned>(text: &str) -> Result<T> {
    let start = text.find('{').ok_or_else(|| anyhow!("Response contains no JSON object"))?;
    let end = text
        .rfind('}')
        .filter(|end| *end >= start)
        .ok_or_else(|| anyhow!("Response contains no complete JSON object"))?;
    serde_json::from_str(&text[start..=end]).map_err(|e| anyhow!("Failed to parse response JSON: {e}"))
}

pub(super) fn clip(text: &str, chars: usize) -> String {
    text.trim().chars().take(chars).collect()
}

/// A model string that is present, non-blank and not a spelled-out null.
pub(super) fn given(text: Option<&str>) -> Option<&str> {
    text.map(str::trim).filter(|text| !text.is_empty() && !text.eq_ignore_ascii_case("null"))
}

/// The note's text with its source line, or `None` when the model backed out.
pub(super) fn note_text(response: &NoteResponse) -> Option<String> {
    let mut text = clip(&output::presentable(given(response.note.as_deref())?)?, NOTE_CHARS);
    if text.is_empty() {
        return None;
    }
    if let Some(source) = given(response.source.as_deref()) {
        let _ = write!(text, "\n\nsource: {}", clip(source, SOURCE_CHARS));
    }
    Some(text)
}

pub(super) fn note_embed(text: String) -> Embed {
    Embed {
        author: None,
        color: Some(NOTE_COLOR),
        description: Some(text),
        fields: Vec::new(),
        footer: Some(EmbedFooter { icon_url: None, proxy_icon_url: None, text: NOTE_FOOTER.to_owned() }),
        image: None,
        kind: "rich".to_owned(),
        provider: None,
        thumbnail: None,
        timestamp: None,
        title: Some(NOTE_TITLE.to_owned()),
        url: None,
        video: None,
    }
}

pub(super) fn poll_media(text: String) -> PollMedia {
    PollMedia { emoji: None, text: Some(text) }
}

/// A single-choice poll within Discord's limits, or `None` without a question and two distinct answers.
pub(super) fn poll(question: &str, answers: &[String]) -> Option<Poll> {
    let question = clip(&output::presentable(question.trim())?, POLL_QUESTION_CHARS);
    let mut distinct: Vec<String> = Vec::new();
    for answer in answers.iter().map(|answer| clip(answer, POLL_ANSWER_CHARS)) {
        if !answer.is_empty() && !distinct.contains(&answer) && distinct.len() < POLL_ANSWERS {
            distinct.push(answer);
        }
    }
    if question.is_empty() || distinct.len() < 2 {
        return None;
    }
    let answers =
        (1..).zip(distinct).map(|(answer_id, text)| PollAnswer { answer_id, poll_media: poll_media(text) }).collect();
    Some(Poll {
        answers,
        allow_multiselect: false,
        expiry: None,
        layout_type: PollLayoutType::Default,
        question: poll_media(question),
        results: None,
    })
}

/// What to post for the model's verdict, or `None` when it passed or gave nothing usable.
pub(super) fn settlement(verdict: Verdict) -> Option<Settlement> {
    match verdict {
        Verdict::Pass => None,
        Verdict::Ruling { ruling } => {
            output::presentable(ruling.trim()).filter(|text| !text.trim().is_empty()).map(Settlement::Ruling)
        }
        Verdict::Poll { question, answers, hours } => {
            let hours = hours.unwrap_or(*POLL_HOURS.start()).clamp(*POLL_HOURS.start(), *POLL_HOURS.end());
            poll(&question, &answers).map(|poll| Settlement::Poll(poll, hours))
        }
    }
}

/// A create-message body for `poll`, replying to `reply_to`. Twilight's [`Poll`] can't carry the duration.
pub(super) fn poll_body(poll: &Poll, hours: u32, reply_to: Option<Id<MessageMarker>>) -> serde_json::Value {
    let mut poll = serde_json::to_value(poll).unwrap_or_default();
    if let Some(poll) = poll.as_object_mut() {
        poll.retain(|key, _| ["question", "answers", "allow_multiselect", "layout_type"].contains(&key.as_str()));
        poll.insert("duration".to_owned(), hours.into());
    }
    json!({
        "poll": poll,
        "message_reference": reply_to.map(|id| json!({"message_id": id, "fail_if_not_exists": false})),
        "allowed_mentions": {"parse": []},
    })
}
