//! Tests of replies: bookkeeping, streaming and posting against a local fake of Discord.

use super::{post::*, *};
use crate::ai::voice;
use crate::testing::{message, test_bot};
use axum::{Json, Router, extract::State, http::Method, http::StatusCode, routing::any};
use futures_util::stream;
use serde_json::{Value, json};

#[tokio::test]
async fn stale_edited_and_deleted_requests_never_start_a_reply() {
    use twilight_gateway::Event;
    use twilight_model::gateway::payload::incoming::{MessageCreate, MessageDelete};
    let bot = Arc::new(test_bot());
    let original = message(10, 2, "alice", "old text");
    bot.cache.update(&Event::MessageCreate(Box::new(MessageCreate(original.clone()))));
    let req = bot.snapshot(&original);
    let edited = message(10, 2, "alice", "edited text");
    bot.cache.update(&Event::MessageCreate(Box::new(MessageCreate(edited))));
    assert!(!submit(&bot, &req, true), "a delayed check must not answer the old text");
    bot.cache.update(&Event::MessageDelete(MessageDelete { channel_id: Id::new(1), guild_id: None, id: Id::new(10) }));
    assert!(!submit(&bot, &req, true), "a delayed check must not answer a deleted message");
}

#[tokio::test]
async fn cancelling_while_discord_accepts_a_post_deletes_the_late_message() {
    let accepted = Arc::new(tokio::sync::Notify::new());
    let release = Arc::new(tokio::sync::Notify::new());
    let deleted = Arc::new(tokio::sync::Notify::new());
    let (a, r, d) = (Arc::clone(&accepted), Arc::clone(&release), Arc::clone(&deleted));
    let app = Router::new().fallback(any(move |method: Method| {
        let (a, r, d) = (Arc::clone(&a), Arc::clone(&r), Arc::clone(&d));
        async move {
            if method == Method::DELETE {
                d.notify_one();
                return (StatusCode::NO_CONTENT, Json(json!(null)));
            }
            a.notify_one();
            r.notified().await;
            (StatusCode::OK, Json(serde_json::to_value(message(42, 3, "bot", "hi")).unwrap()))
        }
    }));
    let address = crate::testing::serve(app).await;
    let mut bot = test_bot();
    bot.http = crate::testing::discord_at(address);
    let bot = Arc::new(bot);
    let posted = Arc::default();
    let (task_bot, task_posted) = (Arc::clone(&bot), Arc::clone(&posted));
    let task = tokio::spawn(async move {
        stream_to_discord(
            &task_bot.http,
            stream::iter(deltas(&["hi"])),
            Id::new(1),
            Id::new(10),
            Some(Id::new(10)),
            &task_posted,
        )
        .await;
    });
    tokio::time::timeout(Duration::from_secs(2), accepted.notified()).await.unwrap();
    let entry = InFlight { abort: task.abort_handle(), posted, ..in_flight(10, "hello", 0) };
    cancel(&bot, &entry, Id::new(1));
    release.notify_one();
    tokio::time::timeout(Duration::from_secs(2), deleted.notified())
        .await
        .expect("a POST that finishes after cancellation must be deleted");
}

#[tokio::test]
async fn text_and_gif_are_separate_posts_and_both_are_tracked() {
    let seen = Arc::new(tokio::sync::Mutex::new(Vec::<Value>::new()));
    let captured = Arc::clone(&seen);
    let app = Router::new().fallback(any(move |method: Method, Json(body): Json<Value>| {
        let seen = Arc::clone(&captured);
        async move {
            assert_eq!(method, Method::POST);
            assert!(body.get("embeds").is_none());
            let content = body["content"].as_str().unwrap().to_owned();
            let mut seen = seen.lock().await;
            seen.push(body);
            Json(serde_json::to_value(message(40 + seen.len() as u64, 3, "bot", &content)).unwrap())
        }
    }));
    let address = crate::testing::serve(app).await;
    let http = crate::testing::discord_at(address);
    let slot = Arc::default();
    post(&http, Id::new(1), Some(Id::new(10)), Some("skill issue".into()), &slot).await.unwrap();
    post_gif(&http, Id::new(1), Some(Id::new(10)), true, "https://example.com/reaction.gif".into(), &slot)
        .await
        .unwrap();
    let requests = seen.lock().await;
    assert_eq!(requests[0]["content"], "skill issue");
    assert_eq!(requests[1]["content"], "https://example.com/reaction.gif");
    assert_eq!(requests[0]["message_reference"]["message_id"], "10");
    assert!(requests[1].get("message_reference").is_none(), "the accompanying GIF must not repeat the reply header");
    assert_eq!(lock(&slot).ids, [Id::new(41), Id::new(42)]);
    drop(requests);
    let mut bot = test_bot();
    bot.http = Arc::clone(&http);
    let bot = Arc::new(bot);
    let key = (Id::new(1), Id::new(2));
    let entry = InFlight { posted: slot, ..in_flight(10, "hello", 0) };
    lock(&bot.replies.tasks).in_flight.insert(key, entry);
    bot.replies.finish(key, 0);
    assert_eq!(cancel_answering(&bot, Id::new(9), &[Id::new(10)]), Vec::<Id<MessageMarker>>::new());
    assert_eq!(cancel_answering(&bot, Id::new(1), &[Id::new(10)]), [Id::new(41), Id::new(42)]);
    assert!(lock(&bot.replies.tasks).completed.is_empty());
    post_gif(&http, Id::new(1), Some(Id::new(20)), false, "https://example.com/solo.gif".into(), &Arc::default())
        .await
        .unwrap();
    let seen = seen.lock().await;
    assert_eq!(seen[2]["message_reference"]["message_id"], "20");
}

#[tokio::test]
async fn native_voice_post_keeps_mime_metadata_and_tracking_through_the_http_client() {
    let app = Router::new().fallback(any(|headers: axum::http::HeaderMap, body: axum::body::Bytes| async move {
        assert!(headers["content-type"].to_str().unwrap().starts_with("multipart/form-data; boundary="));
        let body = String::from_utf8(body.to_vec()).unwrap();
        assert!(body.contains("Content-Type: audio/ogg"));
        assert!(body.contains("\"flags\":8192"));
        assert!(body.contains("\"duration_secs\":1.0"));
        assert!(!body.contains("message_reference"));
        Json(serde_json::to_value(message(42, 3, "bot", "")).unwrap())
    }));
    let address = crate::testing::serve(app).await;
    let http = crate::testing::discord_at(address);
    let slot = Arc::default();
    let clip = voice::VoiceClip {
        bytes: b"OggS-fixture".to_vec(),
        duration: 1.0,
        waveform: "AA==".into(),
        text: "hello".into(),
    };
    assert_eq!(post_inner(&http, Id::new(1), None, None, Some(clip), &slot).await, Some(Id::new(42)));
    assert_eq!(lock(&slot).ids, [Id::new(42)]);
}

type Seen = Arc<tokio::sync::Mutex<Vec<String>>>;

async fn mock_discord(State(seen): State<Seen>, method: Method, Json(body): Json<Value>) -> (StatusCode, Json<Value>) {
    let content = body["content"].as_str().unwrap().to_owned();
    seen.lock().await.push(content.clone());
    if method == Method::PATCH && content.ends_with("failure") {
        return (StatusCode::BAD_REQUEST, Json(json!({"code": 50035, "message": "invalid"})));
    }
    (
        StatusCode::OK,
        Json(json!({
            "id": "42", "channel_id": "1", "content": content, "timestamp": "2026-09-26T00:00:00.000000+00:00",
            "author": {"id": "3", "username": "bot", "discriminator": "0001", "avatar": null},
            "tts": false, "mention_everyone": false, "mentions": [], "mention_roles": [], "attachments": [],
            "embeds": [], "pinned": false, "type": 0
        })),
    )
}

async fn run_stream(deltas: Vec<Result<String>>) -> (Option<Streamed>, Vec<String>) {
    let seen = Seen::default();
    let app = Router::new().fallback(any(mock_discord)).with_state(Arc::clone(&seen));
    let address = crate::testing::serve(app).await;
    let http = crate::testing::discord_at(address);
    let result =
        stream_to_discord(&http, stream::iter(deltas), Id::new(1), Id::new(2), Some(Id::new(2)), &Arc::default()).await;
    let requests = seen.lock().await.clone();
    (result, requests)
}

fn deltas(texts: &[&str]) -> Vec<Result<String>> {
    texts.iter().map(|text| Ok((*text).to_owned())).collect()
}

fn in_flight(message_id: u64, message: &str, restarts: u8) -> InFlight {
    InFlight {
        message_id: Id::new(message_id),
        message: message.to_owned(),
        generation: 0,
        restarts,
        abort: tokio::spawn(async {}).abort_handle(),
        posted: Arc::default(),
    }
}

#[tokio::test]
async fn completed_text_allows_new_replies_but_source_deletion_cancels_ancillary_work() {
    use twilight_gateway::Event;
    use twilight_model::gateway::payload::incoming::MessageCreate;
    let bot = Arc::new(test_bot());
    let key = (Id::new(1), Id::new(2));
    let entry = InFlight { generation: 9, ..in_flight(10, "old", 0) };
    let slot = Arc::clone(&entry.posted);
    lock(&bot.replies.tasks).in_flight.insert(key, entry);
    bot.replies.complete(key, 9);
    assert!(lock(&bot.replies.tasks).in_flight.is_empty());
    let newer = message(20, 2, "alice", "new");
    bot.cache.update(&Event::MessageCreate(Box::new(MessageCreate(newer.clone()))));
    assert!(submit(&bot, &bot.snapshot(&newer), true), "completed text must allow an independent reply");
    cancel_answering(&bot, Id::new(1), &[Id::new(10)]);
    assert!(lock(&slot).cancelled, "source deletion cancels the old GIF/fallback work");
    bot.replies.finish(key, 9);
    assert_eq!(lock(&bot.replies.tasks).in_flight[&key].message_id, Id::new(20));
    cancel_answering(&bot, Id::new(1), &[Id::new(20)]);
}

#[tokio::test]
async fn newer_messages_and_text_edits_replace_a_reply() {
    let bot = test_bot();
    let entry = in_flight(10, "hello", 0);
    assert!(entry.replaced_by(&bot.snapshot(&message(11, 2, "alice", "more"))));
    assert!(entry.replaced_by(&bot.snapshot(&message(10, 2, "alice", "hello there"))));
    assert!(!entry.replaced_by(&bot.snapshot(&message(10, 2, "alice", "hello"))), "only a link preview resolved");
    assert!(!entry.replaced_by(&bot.snapshot(&message(9, 2, "alice", "older"))));
    assert!(!in_flight(10, "hello", MAX_RESTARTS).replaced_by(&bot.snapshot(&message(10, 2, "alice", "edited"))));
}

#[tokio::test]
async fn completed_short_stream_is_posted_presentably() {
    let (result, requests) = run_stream(deltas(&["The Trickster: Hi."])).await;
    assert_eq!(result.unwrap().posted.unwrap().1, "hi");
    assert_eq!(requests, ["hi"]);
}

#[tokio::test]
async fn first_post_waits_for_a_word_boundary_instead_of_a_letter() {
    let (_, requests) = run_stream(deltas(&["h", "e", "llo ", "there"])).await;
    assert_eq!(requests, ["hello ", "hello there"]);
    let (_, requests) = run_stream(deltas(&["h", "i"])).await;
    assert_eq!(requests, ["hi"], "a finished one-word reply must still be sent");
}

#[tokio::test]
async fn completed_stream_flushes_final_text() {
    let (result, requests) = run_stream(deltas(&["Hi", " there"])).await;
    assert_eq!(result.unwrap().posted.unwrap().1, "hi there");
    assert_eq!(requests, ["hi there"]);
}

#[tokio::test]
async fn failed_final_edit_returns_last_successfully_posted_text() {
    let (result, _) = run_stream(deltas(&["Hi ", "final failure"])).await;
    assert_eq!(result.unwrap().posted.unwrap().1.trim(), "hi");
}

#[tokio::test]
async fn stream_error_replaces_the_reply_and_reports_no_reply() {
    let mut stream = deltas(&["Hi "]);
    stream.push(Err(anyhow!("overloaded")));
    let (result, requests) = run_stream(stream).await;
    assert!(result.is_none());
    assert_eq!(requests, ["hi ", "AI Error: overloaded"]);
}
