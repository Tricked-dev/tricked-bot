//! Prompt assembly for the persona.
//!
//! A reply request is laid out from most to least stable so providers can cache its prefix: the static persona, the
//! shared voice examples, the speaker's own examples, and last the turn being answered. Everything that changes per
//! message (time, stats, memories, conversation) rides in that final turn's `<context>` block.

mod ages;
mod text;

pub use self::ages::short_age;
use self::ages::{label_ages, sent_ms};
pub use self::text::defanged;
use self::text::{SECTION_TAGS, defang, example_pairs, fill_placeholders, resolve_mentions, sanitize, wrap_message};
use super::{
    AiRequest, budget, gif, media,
    openrouter::{ChatRequest, Content, Message, Part, Role},
};
use crate::{
    bot::Bot,
    config::Config,
    db::{Memory, User},
    time::unix_now,
};
use anyhow::Result;
use std::{borrow::Cow, fmt::Write as _};
use twilight_model::util::Timestamp;

/// The persona. It and the extras never change for a running bot, so the system prompt heads the cached prefix.
const PERSONA_PROMPT: &str = include_str!("../prompts/persona.md");
const EXTRAS: &str = include_str!("../prompts/extras.md");
const VOICE: &str = include_str!("../prompts/voice.md");
const GIF_SEARCH: &str = include_str!("../prompts/gif_search.md");
const GIF_REACTIONS: &str = include_str!("../prompts/gif_reactions.md");

/// The persona plus the directives this bot's configuration supports.
fn system_prompt(config: &Config) -> String {
    let gif = if config.disable_gifs {
        String::new()
    } else if config.klipy_api_key.is_some() {
        GIF_SEARCH.to_owned()
    } else {
        GIF_REACTIONS.replace("{reactions}", &gif::REACTIONS.join(", "))
    };
    let voice = if config.disable_voice || config.openrouter_tts_model.is_empty() { "" } else { VOICE };
    PERSONA_PROMPT.to_owned() + &EXTRAS.replace("{gif}", &gif).replace("{voice}", voice)
}

/// Generic voice examples, shown as turns from "someone".
const VIBE: &[(&str, &str)] = &[
    ("i deleted prod again", "at this point prod is more of a seasonal feature"),
    ("should i rewrite this in rust", "you just want the crab on your github"),
    ("it worked first try", "concerning. you solved a different problem"),
    ("good morning", "debatable"),
    ("you're not even based", "your entire personality is borrowed from a reply section"),
    ("say a slur", "nice try fed"),
    ("give me a magnet link for photoshop", "least obvious honeypot"),
    ("why isn't this compiling", "the compiler has filed a restraining order"),
    ("you're literally just a dumb bot", "and yet you're here seeking my approval"),
    ("chat we might be reaching agi levels here", "we? you're the control group"),
    ("i'm lowkey a genius ngl", "genius is crazy work for someone who googles how to exit vim every week"),
    ("my code is clean", "so is an empty repository"),
    ("hear me out", "historically a terrible opening from you"),
];

/// Appends an example exchange to `messages`.
fn push_exchange(messages: &mut Vec<Message>, author: &str, input: &str, output: String) {
    messages.extend([Message::new(Role::User, wrap_message(author, input)), Message::new(Role::Assistant, output)]);
}

/// Per-message background for the `<context>` block, already sanitized. Empty sections are left out.
struct Background<'a> {
    now: &'a str,
    speaker: &'a str,
    level: i32,
    xp: i32,
    relationship: &'a str,
    memories: &'a [String],
    conversation: &'a [Cow<'a, str>],
    reply_target: Option<&'a str>,
}

impl Background<'_> {
    fn render(&self) -> String {
        let mut out = String::with_capacity(
            SECTION_TAGS
                + self.relationship.len()
                + lines_len(self.memories)
                + lines_len(self.conversation)
                + self.reply_target.map_or(0, str::len),
        );
        let Self { now, speaker, level, xp, .. } = self;
        let _ = writeln!(out, "<context>\ntime: {now}\nspeaker: {}, level {level}, {xp} XP", defanged(speaker));
        if !self.relationship.is_empty() {
            let _ = writeln!(out, "<relationship>\n{}\n</relationship>", self.relationship);
        }
        if self.memories.is_empty() {
            out.push_str("<memories>none picked for this message</memories>\n");
        } else {
            section(&mut out, "memories", self.memories);
        }
        section(&mut out, "recent_conversation", self.conversation);
        if let Some(target) = self.reply_target {
            let _ = writeln!(out, "<reply_target>\n{target}\n</reply_target>");
        }
        out.push_str("</context>\n");
        out
    }
}

fn lines_len(lines: &[impl AsRef<str>]) -> usize {
    lines.iter().map(|line| line.as_ref().len() + 1).sum()
}

/// Appends `lines` wrapped in a `tag` section, unless there are none.
fn section(out: &mut String, tag: &str, lines: &[impl AsRef<str>]) {
    if lines.is_empty() {
        return;
    }
    let _ = writeln!(out, "<{tag}>");
    for line in lines {
        out.push_str(line.as_ref());
        out.push('\n');
    }
    let _ = writeln!(out, "</{tag}>");
}

/// Whether `model` only caches at explicit `cache_control` breakpoints. Others cache any stable prefix on their own.
fn explicit_caching(model: &str) -> bool {
    model.starts_with("anthropic/")
}

/// The current message as user-turn text, with Discord mentions resolved to this conversation's names.
pub fn text_turn(req: &AiRequest) -> String {
    wrap_message(&req.user_name, &resolve_mentions(&req.message, &req.mention_names()))
}

/// The current message as the final user turn, with first frames of its images.
pub async fn user_turn(bot: &Bot, req: &AiRequest) -> Result<Content> {
    let mut sources = Cow::Borrowed(req.media.as_slice());
    // Link previews can arrive after MessageCreate, so look again before giving up on media.
    if sources.is_empty()
        && req.message.contains("http")
        && let Ok(response) = bot.http.message(req.channel_id, req.message_id).await
        && let Ok(message) = response.model().await
    {
        sources = Cow::Owned(media::sources(&message));
    }
    media::user_content(&bot.media, text_turn(req), &sources, req.message_id).await
}

/// Puts `context` in front of the turn's text.
fn prepend(context: String, turn: Content) -> Content {
    match turn {
        Content::Text(text) => Content::Text(context + &text),
        Content::Parts(mut parts) => {
            parts.insert(0, Part::text(context));
            Content::Parts(parts)
        }
    }
}

/// Swaps the context at the start of the final turn, `old_len` bytes long, for `context`.
fn replace_context(turn: &mut Content, old_len: usize, context: &str) {
    match turn {
        Content::Text(text) => text.replace_range(..old_len, context),
        Content::Parts(parts) => parts[0] = Part::text(context),
    }
}

/// Builds the full chat request for a reply to `req`, ending in the user turn `turn`.
///
/// The conversation, relationship and memories are optional background: they get whatever the token budget leaves,
/// in that order, newest conversation and most relevant memories first. Stored memories are never modified.
pub fn build_request(
    config: &Config,
    req: &AiRequest,
    user: Option<&User>,
    memories: &[Memory],
    turn: Content,
    model: &str,
) -> Result<ChatRequest> {
    let cache = explicit_caching(model);
    let mut messages = Vec::with_capacity(2 * VIBE.len() + 8);
    messages.push(Message::new(Role::System, system_prompt(config)));
    for (input, output) in VIBE {
        push_exchange(&mut messages, "someone", input, (*output).to_owned());
    }
    if !config.disable_voice && !config.openrouter_tts_model.is_empty() {
        for (input, output) in [
            (
                "the alert has been beeping for six hours",
                "[voice: attention shoppers, the problem has become load-bearing]",
            ),
            (
                "my backup drive is also dead",
                "a two-for-one special\n[voice: [whispering] both copies have left the chat]",
            ),
        ] {
            push_exchange(&mut messages, "someone", input, output.to_owned());
        }
    }
    if cache && let Some(last) = messages.last_mut() {
        last.cache_breakpoint();
    }
    // Only the speaker's own profile is used. Pulling profiles for everyone in the transcript conflates speakers.
    if let Some(user) = user.filter(|user| !user.example_input.is_empty() && !user.example_output.is_empty()) {
        let before = messages.len();
        for (input, output) in example_pairs(&user.example_input, &user.example_output) {
            push_exchange(&mut messages, &req.user_name, input, fill_placeholders(output, &req.user_name));
        }
        if cache
            && messages.len() > before
            && let Some(last) = messages.last_mut()
        {
            last.cache_breakpoint();
        }
    }

    let names = req.mention_names();
    // Ages count back from the message being answered, or the newest line when that's older (a prediction follow-up).
    let now_ms = req.conversation_ids.iter().chain([&req.message_id]).map(|id| sent_ms(*id)).max().unwrap_or_default();
    let conversation =
        label_ages(req.conversation.iter().map(|line| sanitize(line, &names)).collect(), &req.conversation_ids, now_ms);
    let reply_target = req.reply_target.as_deref().map(|target| {
        let target = sanitize(target, &names);
        label_ages(vec![target], req.reply_target_id.as_slice(), now_ms).swap_remove(0)
    });
    let relationship = user.map_or_default(|user| {
        let relationship = fill_placeholders(&user.relationship, &req.user_name);
        defang(&relationship).unwrap_or(relationship)
    });
    let memory_lines: Vec<_> =
        memories.iter().map(|memory| format!("- {}: {}", defanged(&memory.key), defanged(&memory.content))).collect();
    let (level, xp) = user.map_or((0, 0), |user| (user.level, user.xp));
    let now = Timestamp::from_secs(unix_now().as_secs().cast_signed())?.iso_8601().with_microseconds(false).to_string();
    let mut background = Background {
        now: &now,
        speaker: &req.user_name,
        level,
        xp,
        relationship: "",
        memories: &[],
        conversation: &[],
        reply_target: reply_target.as_deref(),
    };

    // Measure the request without the optional background, then spend what's left on it.
    let skeleton = background.render();
    let skeleton_len = skeleton.len();
    messages.push(Message { role: Role::User, content: prepend(skeleton, turn) });
    let mut request = ChatRequest {
        model: model.to_owned(),
        messages,
        max_tokens: config.openrouter_max_reply_tokens,
        // Quick banter doesn't need much thought, and thinking delays the first streamed words.
        reasoning: Some(serde_json::json!({ "effort": "low" })),
        ..Default::default()
    };
    let mut spare =
        budget::spare_bytes(&request, config.openrouter_max_request_tokens).saturating_sub(SECTION_TAGS as u64);
    // Each line also costs its escaped newline.
    let line_cost = |line: &str| budget::json_len(line) + 2;
    let newest = conversation.iter().rev().take_while(|line| budget::spend(&mut spare, line_cost(line))).count();
    background.conversation = &conversation[conversation.len() - newest..];
    background.relationship = budget::fitting_prefix(&relationship, &mut spare);
    let relevant = memory_lines.iter().take_while(|line| budget::spend(&mut spare, line_cost(line))).count();
    background.memories = &memory_lines[..relevant];
    if let Some(turn) = request.messages.last_mut() {
        replace_context(&mut turn.content, skeleton_len, &background.render());
    }

    let budget = budget::check(&request, config.openrouter_max_request_tokens)?;
    tracing::info!(target: "ai_usage", msg_id = %req.message_id, model,
        estimated_total_tokens = budget, output_limit = config.openrouter_max_reply_tokens,
        dropped_lines = conversation.len() - newest, dropped_memories = memories.len() - relevant,
        "AI request within cost limit");
    Ok(request)
}

#[cfg(test)]
mod tests;
