//! The JSON `OpenRouter` speaks: chat requests, completions and embeddings.

use serde::{Deserialize, Serialize};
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

/// `temperature` for `model`, or `None` for Claude models, which reject sampling parameters since Claude Haiku 5.5.
pub fn temperature(model: &str, temperature: f32) -> Option<f32> {
    (!model.starts_with("anthropic/")).then_some(temperature)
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
