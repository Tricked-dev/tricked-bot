//! Making user text safe to quote in a prompt: defanged tags, resolved mentions and example pairs.

use crate::ai::PERSONA;
use std::{borrow::Cow, collections::HashMap};
use twilight_model::id::{Id, marker::UserMarker};

/// Upper bound on the JSON bytes the optional sections' tags add to the context block.
pub(super) const SECTION_TAGS: usize = 256;

/// Tags the prompt itself uses. Untrusted text can't open or close them.
/// Covers the memory extractor's and interjections' input too.
pub(super) const TAGS: &[&str] = &[
    "context",
    "relationship",
    "memories",
    "recent_conversation",
    "reply_target",
    "current_message",
    "author",
    "message",
    "conversation",
    "existing_memories",
    "chat_log",
    "replied_to",
    "latest",
];

/// `text` with the prompt's own tags turned harmless so a message can't fake or escape its section, or `None` when it
/// has none.
pub(super) fn defang(text: &str) -> Option<String> {
    let is_tag = |at: usize| {
        let rest = &text[at + 1..];
        let rest = rest.strip_prefix('/').unwrap_or(rest);
        TAGS.iter().any(|tag| rest.starts_with(tag))
    };
    let mut tags = text.match_indices('<').map(|(at, _)| at).filter(|at| is_tag(*at)).peekable();
    tags.peek()?;
    let mut out = String::with_capacity(text.len() + 8);
    let mut last = 0;
    for at in tags {
        out.push_str(&text[last..at]);
        out.push('‹');
        last = at + 1;
    }
    out.push_str(&text[last..]);
    Some(out)
}

pub fn defanged(text: &str) -> Cow<'_, str> {
    defang(text).map_or(Cow::Borrowed(text), Cow::Owned)
}

/// Untrusted transcript text as it goes into the prompt: mentions resolved, tags defanged.
pub(super) fn sanitize<'a>(text: &'a str, names: &HashMap<Id<UserMarker>, &str>) -> Cow<'a, str> {
    let resolved = resolve_mentions(text, names);
    defang(&resolved).map_or(resolved, Cow::Owned)
}

/// `text` with `<@id>` and `<@!id>` mentions replaced by the names in `names`, in one pass.
///
/// Only real mentions are rewritten: replacing bare names in prose with stale names would conflate people.
pub(super) fn resolve_mentions<'a>(text: &'a str, names: &HashMap<Id<UserMarker>, &str>) -> Cow<'a, str> {
    if !text.contains("<@") {
        return Cow::Borrowed(text);
    }
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find("<@") {
        out.push_str(&rest[..start]);
        let tail = &rest[start + 2..];
        let digits = tail.strip_prefix('!').unwrap_or(tail);
        let len = digits.bytes().take_while(u8::is_ascii_digit).count();
        let name = digits[len..]
            .starts_with('>')
            .then(|| digits[..len].parse().ok().and_then(Id::new_checked))
            .flatten()
            .and_then(|id| names.get(&id));
        if let Some(name) = name {
            out.push_str(name);
            rest = &digits[len + 1..];
        } else {
            out.push_str("<@");
            rest = tail;
        }
    }
    out.push_str(rest);
    Cow::Owned(out)
}

/// A user turn as the model sees it. The example turns share this shape so they read like real messages.
pub(super) fn wrap_message(author: &str, text: &str) -> String {
    format!("<current_message author={author:?}>\n{}\n</current_message>", defanged(text))
}

/// Line N of the input pairs with line N of the output, so one profile can hold several examples.
pub(super) fn example_pairs<'a>(input: &'a str, output: &'a str) -> impl Iterator<Item = (&'a str, &'a str)> {
    let lines = |text: &'a str| text.lines().map(str::trim).filter(|line| !line.is_empty());
    lines(input).zip(lines(output))
}

/// Replaces the `{{char}}` and `{{user}}` placeholders that profiles may contain.
pub(super) fn fill_placeholders(text: &str, user_name: &str) -> String {
    text.replace("{{char}}", PERSONA).replace("{{user}}", user_name)
}
