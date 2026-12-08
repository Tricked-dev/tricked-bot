//! Tests of the background check: memory writes, reply gating and interjection cooldowns.

use super::*;

fn live_config() -> Config {
    Config {
        decider_reply_mode: ReplyMode::Live,
        decider_reply_threshold: 0.9,
        decider_followup_threshold: crate::config::DEFAULT_FOLLOWUP_THRESHOLD,
        decider_reply_cooldown: 15,
        decider_wrong_claim_threshold: 0.9,
        decider_argument_threshold: 0.85,
        decider_poll_threshold: 0.85,
        decider_note_cooldown_secs: 1800,
        decider_ruling_cooldown_secs: 3600,
        ..Config::default()
    }
}

#[test]
fn logged_followup_bypasses_cooldown_without_resetting_it() {
    let cfg = live_config();
    let mut gate = ReplyGate::default();
    gate.count(1);
    assert!(decide_reply(&cfg, &mut gate, 1, Some(0.95), None, true, false).fire);
    for _ in 0..14 {
        gate.count(1);
    }
    // Actual scores for "Your cooking sucks" after the bot's meal joke.
    let decision = decide_reply(&cfg, &mut gate, 1, Some(0.2464), Some(0.614), true, false);
    assert!(decision.responding && decision.fire);
    assert!(!decide_reply(&cfg, &mut gate, 1, Some(0.95), None, true, false).fire);
    gate.count(1);
    assert!(decide_reply(&cfg, &mut gate, 1, Some(0.95), None, true, false).fire);
}

#[test]
fn unrelated_message_and_disabled_mode_stay_quiet() {
    let mut cfg = live_config();
    let mut gate = ReplyGate::default();
    gate.count(1);
    assert!(!decide_reply(&cfg, &mut gate, 1, Some(0.2237), Some(0.2496), true, false).fire);
    cfg.decider_reply_mode = ReplyMode::Off;
    assert!(!decide_reply(&cfg, &mut gate, 1, Some(1.0), Some(1.0), true, false).fire);
}

#[test]
fn classifier_cannot_follow_up_when_the_bot_has_not_spoken() {
    let cfg = live_config();
    let mut gate = ReplyGate::default();
    let decision = decide_reply(&cfg, &mut gate, 1, None, Some(1.0), false, false);
    assert!(!decision.responding && !decision.fire);
}

#[test]
fn an_interjection_suppresses_the_reply_without_claiming_the_gate() {
    let cfg = live_config();
    let mut gate = ReplyGate::default();
    gate.count(1);
    let decision = decide_reply(&cfg, &mut gate, 1, Some(0.95), Some(1.0), true, true);
    assert!(decision.wants && decision.responding && !decision.fire);
    assert!(decide_reply(&cfg, &mut gate, 1, Some(0.95), None, false, false).fire);
}

fn interjection(
    cfg: &Config,
    (notes, rulings): (&mut Cooldown, &mut Cooldown),
    now: Instant,
    wrong_claim: Option<f32>,
    argument: Option<f32>,
) -> Option<Interjection> {
    decide_interjection(cfg, notes, rulings, 1, now, InterjectionScores { wrong_claim, argument, poll: None })
}

#[test]
fn notes_beat_rulings_and_each_waits_out_its_cooldown() {
    let cfg = live_config();
    let (mut notes, mut rulings) = (Cooldown::default(), Cooldown::default());
    let start = Instant::now();
    let mut at = |secs, wrong_claim, argument| {
        let now = start + Duration::from_secs(secs);
        let result = interjection(&cfg, (&mut notes, &mut rulings), now, wrong_claim, argument);
        match result {
            Some(Interjection::Note) => notes.finish(1, now, true, now),
            Some(Interjection::Ruling | Interjection::Poll) => rulings.finish(1, now, true, now),
            None => {}
        }
        result
    };
    assert_eq!(at(0, Some(0.89), Some(0.84)), None, "below both thresholds");
    assert_eq!(at(0, Some(0.95), Some(0.95)), Some(Interjection::Note));
    assert_eq!(at(1, Some(0.95), Some(0.95)), Some(Interjection::Ruling), "the note is cooling down");
    assert_eq!(at(2, Some(0.95), Some(0.95)), None, "both are cooling down");
    assert_eq!(at(1800, Some(0.95), Some(0.95)), Some(Interjection::Note));
    assert_eq!(at(3600, None, Some(0.95)), None, "the ruling cooldown started at 1s");
    assert_eq!(at(3601, None, Some(0.95)), Some(Interjection::Ruling));
}

#[test]
fn interjections_stay_off_outside_live_mode_and_without_scores() {
    let mut cfg = live_config();
    let (mut notes, mut rulings) = (Cooldown::default(), Cooldown::default());
    assert_eq!(interjection(&cfg, (&mut notes, &mut rulings), Instant::now(), None, None), None);
    cfg.decider_reply_mode = ReplyMode::Off;
    assert_eq!(interjection(&cfg, (&mut notes, &mut rulings), Instant::now(), Some(1.0), Some(1.0)), None);
    assert!(notes.is_open(1, Duration::MAX, Instant::now()), "nothing was claimed");
}

#[test]
fn arguments_need_another_human_speaker() {
    let mut req = crate::ai::tests::request("no you're wrong");
    req.conversation = vec!["alice: tabs".into(), format!("{PERSONA}: spaces obviously")];
    assert!(!several_speakers(&req));
    req.conversation.push("bob: spaces".into());
    assert!(several_speakers(&req));
}
#[tokio::test]
async fn declined_or_failed_drafts_do_not_spend_the_channel_cooldown() {
    use axum::{Json, Router, routing::post};
    use serde_json::json;

    let app = Router::new().route(
        "/chat/completions",
        post(|| async { Json(json!({"choices": [{"message": {"content": "{\"note\":null,\"action\":\"none\"}"}}]})) }),
    );
    let address = crate::testing::serve(app).await;
    for model_available in [true, false] {
        for kind in [Interjection::Note, Interjection::Ruling, Interjection::Poll] {
            let mut bot = crate::testing::test_bot();
            bot.config = live_config();
            bot.config.openrouter_base_url = format!("http://{address}");
            bot.config.openrouter_api_key = model_available.then(|| "test-key".into());
            bot.ai = crate::ai::openrouter::OpenRouter::from_config(bot.web.clone(), &bot.config);
            let bot = Arc::new(bot);
            let req = crate::ai::tests::request("a candidate the drafting model declines");
            let channel = req.channel_id.get();
            let now = Instant::now();
            let selected = decide_interjection(
                &bot.config,
                &mut lock(&bot.note_cooldown),
                &mut lock(&bot.ruling_cooldown),
                channel,
                now,
                InterjectionScores {
                    wrong_claim: (kind == Interjection::Note).then_some(1.0),
                    argument: (kind == Interjection::Ruling).then_some(1.0),
                    poll: (kind == Interjection::Poll).then_some(1.0),
                },
            );
            assert_eq!(selected, Some(kind));
            deliver_interjection(&bot, &req, kind, now).await;
            let open = match kind {
                Interjection::Note => {
                    lock(&bot.note_cooldown).is_open(channel, note_period(&bot.config, channel), Instant::now())
                }
                Interjection::Ruling | Interjection::Poll => {
                    lock(&bot.ruling_cooldown).is_open(channel, ruling_period(&bot.config, channel), Instant::now())
                }
            };
            assert!(open, "{kind:?} must remain eligible after no post; model_available={model_available}");
        }
    }
}
#[tokio::test]
async fn delivered_interjections_spend_the_channel_cooldown() {
    use axum::{
        Json, Router,
        routing::{any, post},
    };
    use serde_json::json;

    let app = Router::new()
        .route("/chat/completions", post(|| async {
            Json(json!({"choices": [{"message": {"content": "{\"note\":\"bats can see\",\"action\":\"poll\",\"question\":\"who wins?\",\"answers\":[\"alice\",\"bob\"]}"}}]}))
        }))
        .fallback(any(|| async { Json(crate::testing::message(42, 3, "bot", "posted")) }));
    let address = crate::testing::serve(app).await;
    for kind in [Interjection::Note, Interjection::Ruling, Interjection::Poll] {
        let mut bot = crate::testing::test_bot();
        bot.config = live_config();
        bot.config.openrouter_base_url = format!("http://{address}");
        bot.config.openrouter_api_key = Some("test-key".into());
        bot.ai = crate::ai::openrouter::OpenRouter::from_config(bot.web.clone(), &bot.config);
        bot.http = twilight_http::Client::builder()
            .token("test-token".into())
            .proxy(address.to_string(), true)
            .ratelimiter(None)
            .build()
            .into();
        let bot = Arc::new(bot);
        let source = crate::testing::message(10, 2, "alice", "miku or teto?");
        bot.cache.update(&twilight_gateway::Event::MessageCreate(Box::new(
            twilight_model::gateway::payload::incoming::MessageCreate(source.clone()),
        )));
        let req = bot.snapshot(&source);
        let channel = req.channel_id.get();
        let now = Instant::now();
        assert_eq!(
            decide_interjection(
                &bot.config,
                &mut lock(&bot.note_cooldown),
                &mut lock(&bot.ruling_cooldown),
                channel,
                now,
                InterjectionScores {
                    wrong_claim: (kind == Interjection::Note).then_some(1.0),
                    argument: (kind == Interjection::Ruling).then_some(1.0),
                    poll: (kind == Interjection::Poll).then_some(1.0),
                },
            ),
            Some(kind)
        );
        deliver_interjection(&bot, &req, kind, now).await;
        let cooldown = match kind {
            Interjection::Note => &bot.note_cooldown,
            Interjection::Ruling | Interjection::Poll => &bot.ruling_cooldown,
        };
        assert!(!lock(cooldown).is_open(channel, Duration::from_secs(1), Instant::now()));
    }
}

#[test]
fn abandoned_interjection_releases_its_reservation() {
    let cooldown = std::sync::Mutex::new(Cooldown::default());
    let now = Instant::now();
    assert!(lock(&cooldown).try_claim(1, Duration::from_secs(3600), now));
    drop(InterjectionClaim { cooldown: &cooldown, channel: 1, claimed_at: now, posted: false });
    assert!(lock(&cooldown).is_open(1, Duration::from_secs(3600), now));
}
#[test]
fn open_choices_use_channel_thresholds_and_share_the_ruling_cooldown() {
    let mut cfg = live_config();
    cfg.decider_channel_overrides = r#"{"2":{"poll_threshold":0.7,"ruling_cooldown_secs":60}}"#.parse().unwrap();
    let (mut notes, mut rulings) = (Cooldown::default(), Cooldown::default());
    let now = Instant::now();
    let scores = InterjectionScores { poll: Some(0.8), ..Default::default() };
    assert_eq!(decide_interjection(&cfg, &mut notes, &mut rulings, 1, now, scores), None);
    assert_eq!(decide_interjection(&cfg, &mut notes, &mut rulings, 2, now, scores), Some(Interjection::Poll));
    rulings.finish(2, now, true, now);
    let argument = InterjectionScores { argument: Some(1.0), ..Default::default() };
    assert_eq!(decide_interjection(&cfg, &mut notes, &mut rulings, 2, now, argument), None);
    assert_eq!(
        decide_interjection(&cfg, &mut notes, &mut rulings, 2, now + Duration::from_secs(60), argument),
        Some(Interjection::Ruling)
    );
}

#[tokio::test]
async fn ordinary_open_choice_reaches_the_poll_delivery_pipeline_without_an_argument() {
    use axum::{
        Json, Router,
        routing::{any, post},
    };
    use serde_json::{Value, json};

    let (sent, mut received) = tokio::sync::mpsc::unbounded_channel();
    let app = Router::new()
        .route(
            "/judge",
            post(|Json(body): Json<Value>| async move {
                let questions = body["questions"].as_object().unwrap();
                assert!(questions.contains_key("poll"), "a lone open question is eligible");
                assert!(!questions.contains_key("argument"), "no second human is needed for a poll");
                let answers: serde_json::Map<String, Value> = questions
                    .keys()
                    .map(|id| (id.clone(), json!({"noul": if id == "poll" { 1.0 } else { 0.0 }})))
                    .collect();
                Json(json!({"answers":answers}))
            }),
        )
        .route(
            "/chat/completions",
            post(|| async {
                Json(json!({"choices":[{"message":{"content":
                "{\"action\":\"poll\",\"question\":\"best vocaloid?\",\"answers\":[\"miku\",\"teto\"]}"}}]}))
            }),
        )
        .fallback(any(move |Json(body): Json<Value>| {
            sent.send(body).unwrap();
            async { Json(crate::testing::message(42, 3, "bot", "")) }
        }));
    let address = crate::testing::serve(app).await;
    let mut bot = crate::testing::test_bot();
    bot.config = live_config();
    bot.config.decider_check_timeout_ms = 2000;
    bot.config.openrouter_base_url = format!("http://{address}");
    bot.config.openrouter_api_key = Some("test-key".into());
    bot.ai = crate::ai::openrouter::OpenRouter::from_config(bot.web.clone(), &bot.config);
    bot.decider = Some(
        crate::decider::Decider::new(bot.web.clone(), format!("http://{address}/judge"), "test-key".into()).unwrap(),
    );
    bot.http = twilight_http::Client::builder()
        .token("test-token".into())
        .proxy(address.to_string(), true)
        .ratelimiter(None)
        .build()
        .into();
    let source = crate::testing::message(10, 2, "alice", "miku or teto, who is better?");
    bot.cache.update(&twilight_gateway::Event::MessageCreate(Box::new(
        twilight_model::gateway::payload::incoming::MessageCreate(source.clone()),
    )));
    let req = bot.snapshot(&source);
    spawn(Arc::new(bot), req, true);
    let posted = tokio::time::timeout(Duration::from_secs(2), received.recv()).await.unwrap().unwrap();
    assert_eq!(posted["poll"]["question"]["text"], "best vocaloid?");
    assert_eq!(posted["poll"]["answers"].as_array().unwrap().len(), 2);
    assert_eq!(posted["message_reference"]["message_id"], "10");
}
