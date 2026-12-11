//! The JSON `OpenRouter` speaks: chat requests, completions and embeddings.

use anyhow::{Result, anyhow};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::Value;

#[derive(Serialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    System,
    User,
    Assistant,
}

#[derive(Serialize, Clone, Debug, PartialEq)]
#[serde(untagged)]
pub enum Content {
    Text(String),
    Parts(Vec<Part>),
}

#[derive(Serialize, Clone, Debug, PartialEq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Part {
    Text {
        text: String,
        /// Ends a cacheable prompt prefix, for providers that only cache at explicit breakpoints.
        #[serde(skip_serializing_if = "Option::is_none")]
        cache_control: Option<CacheControl>,
    },
    ImageUrl {
        image_url: ImageUrl,
    },
}

impl Part {
    pub fn text(text: impl Into<String>) -> Self {
        Self::Text { text: text.into(), cache_control: None }
    }
}

/// Anthropic's prompt cache marker, which `OpenRouter` passes through. Entries live for five minutes after last use.
#[derive(Serialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum CacheControl {
    Ephemeral,
}

#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct ImageUrl {
    pub url: String,
}

#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct Message {
    pub role: Role,
    pub content: Content,
}

impl Message {
    pub fn new(role: Role, text: impl Into<String>) -> Self {
        Self { role, content: Content::Text(text.into()) }
    }

    /// Marks the end of this message as a prompt cache breakpoint.
    pub fn cache_breakpoint(&mut self) {
        // Only content parts can carry the marker.
        if let Content::Text(text) = &mut self.content {
            let text = std::mem::take(text);
            self.content = Content::Parts(vec![Part::text(text)]);
        }
        let Content::Parts(parts) = &mut self.content else { return };
        if let Some(Part::Text { cache_control, .. }) = parts.iter_mut().rfind(|part| matches!(part, Part::Text { .. }))
        {
            *cache_control = Some(CacheControl::Ephemeral);
        }
    }
}

#[derive(Serialize, Clone, Debug, Default)]
pub struct ChatRequest {
    pub model: String,
    pub messages: Vec<Message>,
    pub max_tokens: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub temperature: Option<f32>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub stream: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub response_format: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reasoning: Option<Value>,
}

impl ChatRequest {
    /// A request to `model` with a system prompt and one user turn.
    pub fn new(model: &str, system: impl Into<String>, user: impl Into<String>, max_tokens: u32) -> Self {
        let messages = vec![Message::new(Role::System, system), Message::new(Role::User, user)];
        Self { model: model.to_owned(), messages, max_tokens, ..Self::default() }
    }

    /// Samples at `temperature`, except on Claude 4.7 and later, which reject sampling parameters.
    #[must_use]
    pub fn with_temperature(mut self, temperature: f32) -> Self {
        self.temperature = (!is_claude_4_7_or_later(&self.model)).then_some(temperature);
        self
    }

    #[must_use]
    pub fn with_reasoning(mut self, reasoning: Value) -> Self {
        self.reasoning = Some(reasoning);
        self
    }
}

/// Whether `model` is one of Anthropic's Claude models, which all cache only at explicit `cache_control` breakpoints.
pub fn is_claude(model: &str) -> bool {
    model.starts_with("anthropic/")
}

/// Whether `model` is Claude Opus 4.7 or a later Claude: Opus 4.8 and 5.x, Sonnet 5.x, Haiku 5.5, Fable and Mythos.
/// These reject sampling parameters, count text with the tokenizer introduced with Opus 4.7, and take images of up to
/// 4784 visual tokens. Opus 4.6, Sonnet 4.6, Haiku 4.5 and older do none of this. A Claude ID without a version, such
/// as a future model's, counts as new.
pub fn is_claude_4_7_or_later(model: &str) -> bool {
    let Some(name) = model.strip_prefix("anthropic/") else { return false };
    let name = name.split(':').next().unwrap_or(name);
    name.split('-')
        .find_map(|part| {
            let (major, minor) = part.split_once('.').unwrap_or((part, "0"));
            Some((major.parse::<u32>().ok()?, minor.parse::<u32>().ok()?))
        })
        .is_none_or(|version| version >= (4, 7))
}

/// Parses the outermost JSON object of a model's text, tolerating code fences or prose around it.
pub fn parse_json<T: DeserializeOwned>(text: &str) -> Result<T> {
    let start = text.find('{').ok_or_else(|| anyhow!("Response contains no JSON object"))?;
    let end = text
        .rfind('}')
        .filter(|end| *end >= start)
        .ok_or_else(|| anyhow!("Response contains no complete JSON object"))?;
    serde_json::from_str(&text[start..=end]).map_err(|e| anyhow!("Failed to parse response JSON: {e}"))
}

/// Turns thinking off for short, simple completions, where it would only eat the output budget.
pub fn no_reasoning() -> Value {
    serde_json::json!({ "enabled": false })
}

#[derive(Deserialize)]
pub(super) struct Completion {
    #[serde(default)]
    pub(super) choices: Vec<Choice>,
    /// Set instead of `choices` when a stream fails partway.
    pub(super) error: Option<Value>,
}

#[derive(Deserialize)]
pub(super) struct Choice {
    #[serde(alias = "delta")]
    pub(super) message: Delta,
}

#[derive(Deserialize)]
pub(super) struct Delta {
    pub(super) content: Option<String>,
}

#[derive(Serialize)]
pub(super) struct EmbeddingRequest<'a> {
    pub(super) model: &'a str,
    pub(super) input: &'a [String],
    pub(super) dimensions: u32,
}

#[derive(Deserialize)]
pub(super) struct Embeddings {
    #[serde(default)]
    pub(super) data: Vec<Embedding>,
    pub(super) error: Option<Value>,
}

#[derive(Deserialize)]
pub(super) struct Embedding {
    pub(super) embedding: Vec<f32>,
    pub(super) index: usize,
}
