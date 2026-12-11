//! Tests of the `OpenRouter` client against a local server.

use super::*;
use axum::{Router, routing::post};
use serde_json::json;

async fn serve(body: &'static str) -> OpenRouter {
    client(Router::new().route("/chat/completions", post(move || async move { body }))).await
}

async fn client(app: Router) -> OpenRouter {
    let base = format!("http://{}", crate::testing::serve(app).await);
    let config = Config { openrouter_api_key: Some("key".into()), openrouter_base_url: base, ..Config::default() };
    OpenRouter::from_config(Client::new(), &config).unwrap()
}

#[tokio::test]
async fn speech_apis_use_exact_models_and_bounded_audio_contracts() {
    let app = Router::new()
        .route(
            "/audio/speech",
            post(|axum::Json(body): axum::Json<Value>| async move {
                assert_eq!(body["model"], "fish-audio/s1-20260729");
                assert_eq!(body["response_format"], "mp3");
                assert!(body.get("voice").is_none());
                b"fake-mp3".to_vec()
            }),
        )
        .route(
            "/audio/transcriptions",
            post(|axum::Json(body): axum::Json<Value>| async move {
                assert_eq!(body["model"], "mistralai/voxtral-small-transcribe-3-0");
                assert_eq!(body["input_audio"]["format"], "wav");
                assert_eq!(body["input_audio"]["data"], "d2F2");
                axum::Json(json!({"text":"hello from the clip"}))
            }),
        );
    let client = client(app).await;
    assert_eq!(client.speech("fish-audio/s1-20260729", None, "hello").await.unwrap(), b"fake-mp3");
    assert_eq!(
        client.transcribe("mistralai/voxtral-small-transcribe-3-0", b"wav").await.unwrap(),
        "hello from the clip"
    );
}

#[test]
fn request_serializes_to_the_openai_wire_format() {
    let request = ChatRequest {
        model: "m".into(),
        messages: vec![
            Message::new(Role::System, "persona"),
            Message {
                role: Role::User,
                content: Content::Parts(vec![
                    Part::text("look"),
                    Part::ImageUrl { image_url: ImageUrl { url: "data:x".into() } },
                ]),
            },
        ],
        max_tokens: 10,
        ..Default::default()
    };
    assert_eq!(
        serde_json::to_value(&request).unwrap(),
        json!({"model": "m", "max_tokens": 10, "messages": [
            {"role": "system", "content": "persona"},
            {"role": "user", "content": [
                {"type": "text", "text": "look"},
                {"type": "image_url", "image_url": {"url": "data:x"}}
            ]}
        ]})
    );
}

#[test]
fn cache_breakpoints_mark_the_last_text_part() {
    let mut message = Message::new(Role::Assistant, "kek");
    message.cache_breakpoint();
    assert_eq!(
        serde_json::to_value(&message).unwrap(),
        json!({"role": "assistant", "content": [{"type": "text", "text": "kek", "cache_control": {"type": "ephemeral"}}]})
    );
}

#[tokio::test]
async fn stream_joins_split_chunks_and_skips_keepalives() {
    let client = serve(concat!(
        ": OPENROUTER PROCESSING\n\n",
        "data: {\"choices\":[{\"delta\":{\"content\":\"Hel\"}}]}\n\n",
        "data: {\"choices\":[{\"delta\":{\"role\":\"assistant\"}}]}\n\n",
        "data: {\"choices\":[{\"delta\":{\"content\":\"lo\"}}]}\n\n",
        "data: [DONE]\n\n",
        "data: {\"choices\":[{\"delta\":{\"content\":\"ignored\"}}]}\n\n",
    ))
    .await;
    let deltas: Vec<_> = client
        .stream(&ChatRequest::default(), Duration::from_secs(5))
        .await
        .unwrap()
        .map(Result::unwrap)
        .collect()
        .await;
    assert_eq!(deltas, ["Hel", "lo"]);
}

#[tokio::test]
async fn stream_surfaces_mid_stream_errors() {
    let client = serve("data: {\"error\":{\"message\":\"overloaded\"}}\n\n").await;
    let mut stream = std::pin::pin!(client.stream(&ChatRequest::default(), Duration::from_secs(5)).await.unwrap());
    assert!(stream.next().await.unwrap().is_err());
}

#[tokio::test]
async fn complete_returns_trimmed_content() {
    let client = serve(r#"{"choices":[{"message":{"content":"  hi there \n"}}]}"#).await;
    assert_eq!(client.complete(&ChatRequest::default(), Duration::from_secs(5)).await.unwrap(), "hi there");
}

#[tokio::test]
async fn embed_orders_vectors_by_index() {
    let app = Router::new().route(
        "/embeddings",
        post(|axum::Json(body): axum::Json<Value>| async move {
            assert_eq!(body, json!({"model": "e", "input": ["a", "b"], "dimensions": 2}));
            axum::Json(json!({"data": [
                {"object": "embedding", "embedding": [0.0, 1.0], "index": 1},
                {"object": "embedding", "embedding": [1.0, 0.0], "index": 0}
            ]}))
        }),
    );
    let input = ["a".to_owned(), "b".to_owned()];
    let vectors = client(app).await.embed("e", &input, 2, Duration::from_secs(5)).await.unwrap();
    assert_eq!(vectors, [[1.0, 0.0], [0.0, 1.0]]);
}

#[tokio::test]
async fn embed_rejects_errors_and_missing_vectors() {
    let app = Router::new()
        .route("/embeddings", post(|| async { axum::Json(json!({"data": [{"embedding": [1.0], "index": 0}]})) }));
    let input = ["a".to_owned(), "b".to_owned()];
    assert!(client(app).await.embed("e", &input, 1, Duration::from_secs(5)).await.is_err());
    let app = Router::new()
        .route("/embeddings", post(|| async { axum::Json(json!({"error": {"message": "no such model"}})) }));
    assert!(client(app).await.embed("e", &input, 1, Duration::from_secs(5)).await.is_err());
}

#[test]
fn only_claude_4_7_and_later_drop_the_temperature() {
    for model in [
        "anthropic/claude-haiku-5.5",
        "anthropic/claude-sonnet-5.5",
        "anthropic/claude-opus-4.7",
        "anthropic/claude-opus-4.8:thinking",
        "anthropic/claude-fable-5.2",
        "anthropic/claude-fable",
    ] {
        assert!(is_claude_4_7_or_later(model), "{model}");
        assert_eq!(ChatRequest::new(model, "s", "u", 10).with_temperature(0.5).temperature, None, "{model}");
    }
    for model in [
        "anthropic/claude-opus-4.6",
        "anthropic/claude-sonnet-4.6",
        "anthropic/claude-haiku-4.5",
        "anthropic/claude-sonnet-4",
        "anthropic/claude-3.5-sonnet",
        "openai/gpt-5.5",
    ] {
        assert!(!is_claude_4_7_or_later(model), "{model}");
        assert_eq!(ChatRequest::new(model, "s", "u", 10).with_temperature(0.5).temperature, Some(0.5), "{model}");
    }
    assert!(is_claude("anthropic/claude-haiku-4.5") && !is_claude("openai/gpt-5.5"), "every Claude caches explicitly");
}
