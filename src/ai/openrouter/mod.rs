//! Minimal `OpenRouter` chat-completions and embeddings client sharing the bot's connection pool.

mod sse;
mod wire;

use self::sse::{Event, parse_event};
pub use self::wire::{ChatRequest, Content, ImageUrl, Message, Part, Role, no_reasoning, temperature};
use self::wire::{Completion, EmbeddingRequest, Embeddings};
use crate::config::Config;
use anyhow::{Result, anyhow, bail};
use futures_util::{Stream, StreamExt, stream};
use reqwest::{Client, RequestBuilder, StatusCode};
use serde::Serialize;
use serde_json::Value;
use std::time::Duration;

#[derive(Clone, Debug)]
pub struct OpenRouter {
    http: Client,
    endpoint: String,
    embeddings_endpoint: String,
    speech_endpoint: String,
    transcription_endpoint: String,
    api_key: String,
    site_url: Option<String>,
    site_name: Option<String>,
}

/// Bounded downloads also cover chunked responses with no Content-Length.
pub(super) async fn audio_bytes(mut response: reqwest::Response) -> Result<Vec<u8>> {
    const LIMIT: usize = 8 * 1024 * 1024;
    if response.content_length().is_some_and(|size| size > LIMIT as u64) {
        bail!("Audio exceeds 8 MiB limit");
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await? {
        if bytes.len() + chunk.len() > LIMIT {
            bail!("Audio exceeds 8 MiB limit");
        }
        bytes.extend_from_slice(&chunk);
    }
    if bytes.is_empty() {
        bail!("Empty audio response");
    }
    Ok(bytes)
}

const ATTEMPTS: u32 = 3;

impl OpenRouter {
    pub fn from_config(http: Client, config: &Config) -> Option<Self> {
        let base_url = config.openrouter_base_url.trim_end_matches('/');
        Some(Self {
            http,
            endpoint: format!("{base_url}/chat/completions"),
            embeddings_endpoint: format!("{base_url}/embeddings"),
            speech_endpoint: format!("{base_url}/audio/speech"),
            transcription_endpoint: format!("{base_url}/audio/transcriptions"),
            api_key: config.openrouter_api_key.clone()?,
            site_url: config.openrouter_site_url.clone(),
            site_name: config.openrouter_site_name.clone(),
        })
    }

    fn post(&self, url: &str, request: &impl Serialize, timeout: Duration) -> RequestBuilder {
        let mut builder = self.http.post(url).bearer_auth(&self.api_key).timeout(timeout).json(request);
        if let Some(url) = &self.site_url {
            builder = builder.header("HTTP-Referer", url);
        }
        if let Some(name) = &self.site_name {
            builder = builder.header("X-Title", name);
        }
        builder
    }

    /// Sends the request, retrying connection failures, rate limits and server errors with linear backoff.
    async fn send(&self, url: &str, request: &(impl Serialize + Sync), timeout: Duration) -> Result<reqwest::Response> {
        let mut attempt = 1;
        loop {
            let result = self.post(url, request, timeout).send().await;
            let retryable = match &result {
                Ok(response) => {
                    response.status() == StatusCode::TOO_MANY_REQUESTS || response.status().is_server_error()
                }
                Err(error) => error.is_connect() || error.is_timeout(),
            };
            if !retryable || attempt == ATTEMPTS {
                let response = result?;
                let status = response.status();
                if !status.is_success() {
                    let body = response.text().await.unwrap_or_default();
                    bail!("OpenRouter returned HTTP {status}: {}", body.chars().take(300).collect::<String>());
                }
                return Ok(response);
            }
            tokio::time::sleep(Duration::from_millis(500) * attempt).await;
            attempt += 1;
        }
    }

    /// Speech calls are single attempts: a timeout must not silently rebill an accepted audio request.
    pub async fn speech(&self, model: &str, voice: Option<&str>, text: &str) -> Result<Vec<u8>> {
        let mut body = serde_json::json!({"model": model, "input": text, "response_format": "mp3"});
        if let Some(voice) = voice.filter(|v| !v.is_empty()) {
            body["voice"] = voice.into();
        }
        let response =
            self.post(&self.speech_endpoint, &body, Duration::from_secs(90)).send().await?.error_for_status()?;
        audio_bytes(response).await
    }

    pub async fn transcribe(&self, model: &str, wav: &[u8]) -> Result<String> {
        use base64::Engine;
        let body = serde_json::json!({"model": model,
            "input_audio": {"data": base64::engine::general_purpose::STANDARD.encode(wav), "format": "wav"},
            "response_format": "json"});
        let result: Value = self
            .post(&self.transcription_endpoint, &body, Duration::from_secs(90))
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;
        let text = result["text"]
            .as_str()
            .filter(|text| !text.trim().is_empty())
            .ok_or_else(|| anyhow!("Speech transcription returned no text"))?;
        Ok(text.trim().chars().take(12000).collect())
    }

    /// Returns the trimmed text of the first choice.
    pub async fn complete(&self, request: &ChatRequest, timeout: Duration) -> Result<String> {
        let completion: Completion = self.send(&self.endpoint, request, timeout).await?.json().await?;
        let text = completion
            .choices
            .into_iter()
            .next()
            .and_then(|choice| choice.message.content)
            .ok_or_else(|| anyhow!("OpenRouter returned no content"))?;
        match text.trim() {
            "" => bail!("OpenRouter returned empty content"),
            text => Ok(text.to_owned()),
        }
    }

    /// Streams content deltas as they arrive from the server-sent event stream.
    pub async fn stream(
        &self,
        request: &ChatRequest,
        timeout: Duration,
    ) -> Result<impl Stream<Item = Result<String>> + Send + use<>> {
        let request = ChatRequest { stream: true, ..request.clone() };
        let body = self.send(&self.endpoint, &request, timeout).await?.bytes_stream();
        Ok(stream::try_unfold((body, Vec::new()), |(mut body, mut buffer)| async move {
            loop {
                if let Some(end) = buffer.iter().position(|&byte| byte == b'\n') {
                    let event = parse_event(&buffer[..end]);
                    buffer.drain(..=end);
                    match event? {
                        Event::Delta(text) => return Ok(Some((text, (body, buffer)))),
                        Event::Done => return Ok(None),
                        Event::Skip => continue,
                    }
                }
                match body.next().await.transpose()? {
                    Some(chunk) => buffer.extend_from_slice(&chunk),
                    None => return Ok(None),
                }
            }
        }))
    }

    /// Embeds every input with `dimensions` components, returning the vectors in input order.
    pub async fn embed(
        &self,
        model: &str,
        input: &[String],
        dimensions: u32,
        timeout: Duration,
    ) -> Result<Vec<Vec<f32>>> {
        let request = EmbeddingRequest { model, input, dimensions };
        let mut response: Embeddings = self.send(&self.embeddings_endpoint, &request, timeout).await?.json().await?;
        if let Some(error) = response.error {
            bail!("OpenRouter embeddings error: {error}");
        }
        response.data.sort_by_key(|embedding| embedding.index);
        if !response.data.iter().map(|embedding| embedding.index).eq(0..input.len()) {
            bail!("OpenRouter returned {} embeddings for {} inputs", response.data.len(), input.len());
        }
        Ok(response.data.into_iter().map(|embedding| embedding.embedding).collect())
    }
}

#[cfg(test)]
mod tests;
