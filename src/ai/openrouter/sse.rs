//! Server-sent events of a streamed completion.

use super::Completion;
use anyhow::{Result, bail};

pub(super) enum Event {
    Delta(String),
    Done,
    Skip,
}

/// Parses one SSE line. Comments (`OpenRouter`'s keep-alives), blank lines and empty deltas are skipped.
pub(super) fn parse_event(line: &[u8]) -> Result<Event> {
    let line = std::str::from_utf8(line)?.trim_end();
    let Some(data) = line.strip_prefix("data:").map(str::trim_start) else {
        return Ok(Event::Skip);
    };
    if data == "[DONE]" {
        return Ok(Event::Done);
    }
    let chunk: Completion = serde_json::from_str(data)?;
    if let Some(error) = chunk.error {
        bail!("OpenRouter stream error: {error}");
    }
    Ok(match chunk.choices.into_iter().next().and_then(|choice| choice.message.content) {
        Some(text) if !text.is_empty() => Event::Delta(text),
        _ => Event::Skip,
    })
}
