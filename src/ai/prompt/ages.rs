//! How long ago each transcript line was sent, for the model's sense of time.

use std::borrow::Cow;
use twilight_model::id::{Id, marker::MessageMarker};

/// Discord's epoch in Unix milliseconds. A snowflake's bits above 22 count milliseconds since it.
pub(super) const DISCORD_EPOCH_MS: u64 = 1_420_070_400_000;
/// Lines closer together than this read as one stretch of conversation, so only the gaps between stretches get a time.
pub(super) const GAP_MINUTES: u64 = 10;

/// When the message `id` was sent, in Unix milliseconds.
pub(crate) fn sent_ms(id: Id<MessageMarker>) -> u64 {
    (id.get() >> 22) + DISCORD_EPOCH_MS
}

/// Whole minutes between when the message `id` was sent and `now_ms`.
pub(super) fn minutes_ago(id: Id<MessageMarker>, now_ms: u64) -> u64 {
    now_ms.saturating_sub(sent_ms(id)) / 60_000
}

/// A compact age: `25m`, `3h` or `2d`.
pub fn short_age(minutes: u64) -> String {
    match minutes {
        ..60 => format!("{minutes}m"),
        60..1440 => format!("{}h", minutes / 60),
        _ => format!("{}d", minutes / 1440),
    }
}

/// Prefixes transcript lines with their age, as `(3h) alice: text`, where a stretch of conversation starts after a
/// gap, and on the last line, so the time since it shows. Recent, continuous chat stays unlabeled to save tokens.
pub(super) fn label_ages<'a>(lines: Vec<Cow<'a, str>>, ids: &[Id<MessageMarker>], now_ms: u64) -> Vec<Cow<'a, str>> {
    let last = lines.len().saturating_sub(1);
    let mut previous = None;
    lines
        .into_iter()
        .enumerate()
        .map(|(i, line)| {
            let Some(minutes) = ids.get(i).map(|id| minutes_ago(*id, now_ms)) else { return line };
            let after_gap = previous.is_none_or(|before: u64| before.saturating_sub(minutes) >= GAP_MINUTES);
            previous = Some(minutes);
            if minutes >= GAP_MINUTES && (after_gap || i == last) {
                Cow::Owned(format!("({}) {line}", short_age(minutes)))
            } else {
                line
            }
        })
        .collect()
}
