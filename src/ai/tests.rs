//! Tests of how messages read to the models.

use std::collections::HashMap;

use twilight_model::{
    channel::message::{Embed, MessageType},
    id::Id,
    poll::Poll,
};

use super::{
    content::{MESSAGE_CHARS, poll_text},
    *,
};
use crate::testing::{message, test_bot};
use twilight_model::gateway::{event::Event, payload::incoming::MessageCreate};

/// A request from alice with no conversation around it.
pub fn request(message: &str) -> AiRequest {
    AiRequest {
        user_id: Id::new(2),
        user_name: "alice".into(),
        channel_id: Id::new(1),
        message_id: Id::new(3),
        message: message.into(),
        source_text: message.into(),
        media: Vec::new(),
        conversation: Vec::new(),
        conversation_ids: Vec::new(),
        reply_target: None,
        reply_target_id: None,
        replyable: true,
        user_mentions: HashMap::new(),
    }
}

#[tokio::test]
async fn embeds_are_read_in_current_referenced_and_cached_messages() {
    let bot = test_bot();
    let embed: Embed = serde_json::from_value(serde_json::json!({
        "type": "rich", "author": {"name": "News author"},
        "title": "Link title", "url": "https://example.com/story",
        "description": "Story summary", "fields": [{"name": "Score", "value": "42"}],
        "footer": {"text": "Source footer"}
    }))
    .unwrap();
    let mut previous = message(40, 2, "alice", "");
    previous.embeds.push(embed.clone());
    bot.cache.update(&Event::MessageCreate(Box::new(MessageCreate(previous.clone()))));
    let mut current = message(42, 2, "alice", "Thoughts?");
    current.embeds.push(embed);
    current.referenced_message = Some(Box::new(previous));
    let req = bot.snapshot(&current);
    for text in [req.message.as_str(), req.reply_target.as_deref().unwrap(), &req.conversation[0]] {
        for expected in [
            "[embed]",
            "News author",
            "Link title",
            "https://example.com/story",
            "Story summary",
            "Score",
            "42",
            "Source footer",
        ] {
            assert!(text.contains(expected), "missing {expected:?} in {text:?}");
        }
    }
    assert_eq!(req.source_text, "Thoughts?");
}

#[tokio::test]
async fn embed_text_keeps_voice_transcripts_and_character_limits() {
    let bot = test_bot();
    let mut current = message(42, 2, "alice", "caption");
    bot.voice.remember(current.id.get(), "spoken words".into());
    let plain = bot.snapshot(&current).message;
    current.embeds.push(serde_json::from_value(serde_json::json!({"type": "image"})).unwrap());
    assert_eq!(bot.snapshot(&current).message, plain, "empty metadata adds no marker");
    current.embeds.push(
        serde_json::from_value(serde_json::json!({
            "type": "rich", "description": "🦊".repeat(MESSAGE_CHARS)
        }))
        .unwrap(),
    );
    let text = bot.snapshot(&current).message;
    assert!(text.starts_with("caption\n[voice transcript] spoken words\n[embed]\n"));
    assert_eq!(text.chars().count(), MESSAGE_CHARS);
}

#[tokio::test]
async fn explicit_reply_target_is_kept_when_channel_history_exists() {
    let bot = test_bot();
    bot.cache.update(&Event::MessageCreate(Box::new(MessageCreate(message(40, 2, "alice", "old bird topic")))));
    let mut current = message(42, 2, "alice", "Thoughts?");
    current.referenced_message = Some(Box::new(message(20, 3, "bot_account", "Level: 37, position: 12")));
    let req = bot.snapshot(&current);
    assert_eq!(req.reply_target.as_deref(), Some("The Trickster: Level: 37, position: 12"));
    assert_eq!(req.conversation, ["alice: old bird topic"]);
    assert_eq!(req.conversation_ids, [Id::new(40)]);
    assert_eq!(req.reply_target_id, Some(Id::new(20)));
}

#[tokio::test]
async fn polls_and_poll_results_read_as_text() {
    let bot = test_bot();
    let poll: Poll = serde_json::from_value(serde_json::json!({
        "question": {"text": "game tonight?"},
        "answers": [
            {"answer_id": 1, "poll_media": {"text": "minecraft"}},
            {"answer_id": 2, "poll_media": {"text": "terraria"}},
        ],
        "expiry": null, "allow_multiselect": false, "layout_type": 1,
        "results": {"answer_counts": [{"id": 2, "count": 3, "me_voted": false}], "is_finalized": true},
    }))
    .unwrap();
    let mut asked = message(40, 3, "bot", "");
    asked.poll = Some(poll.clone());
    assert_eq!(bot.snapshot(&asked).message, "[poll: game tonight? | minecraft 0, terraria 3 | closed]");
    asked.poll.as_mut().unwrap().results = None;
    assert_eq!(bot.snapshot(&asked).message, "[poll: game tonight? | minecraft 0, terraria 0]");
    let mut open = poll.clone();
    open.results = None;
    open.expiry = Some(twilight_model::util::Timestamp::from_secs(1_800_000_000).unwrap());
    let now_ms = 1_800_000_000_000 - 40 * 60_000;
    assert_eq!(poll_text(&open, now_ms), "[poll: game tonight? | minecraft 0, terraria 0 | 40m left]");
    assert_eq!(poll_text(&open, 1_800_000_000_001), "[poll: game tonight? | minecraft 0, terraria 0 | closed]");

    let mut ended = message(42, 3, "bot", "");
    let fields = |extra: &[(&str, &str)]| -> Embed {
        let mut fields = vec![("poll_question_text", "game tonight?"), ("total_votes", "4")];
        fields.extend_from_slice(extra);
        let fields: Vec<_> =
            fields.iter().map(|(name, value)| serde_json::json!({"name": name, "value": value})).collect();
        serde_json::from_value(serde_json::json!({"type": "poll_result", "fields": fields})).unwrap()
    };
    ended.embeds.push(fields(&[("victor_answer_votes", "3"), ("victor_answer_text", "terraria")]));
    asked.poll = Some(poll);
    ended.referenced_message = Some(Box::new(asked));
    assert!(is_poll_result(&ended));
    ended.kind = MessageType::Unknown(46);
    assert!(!bot.snapshot(&ended).replyable);
    assert!(bot.snapshot(&message(46, 2, "alice", "hi")).replyable);
    let req = bot.snapshot(&ended);
    assert_eq!(req.message, "[poll ended: game tonight? | winner terraria, 3 of 4 votes]");
    assert_eq!(
        req.reply_target.as_deref(),
        Some("The Trickster: [poll: game tonight? | minecraft 0, terraria 3 | closed]")
    );
    ended.embeds = vec![fields(&[("victor_answer_votes", "2")])];
    assert_eq!(bot.snapshot(&ended).message, "[poll ended: game tonight? | no single winner, 4 votes]");
    assert!(!is_poll_result(&message(43, 2, "alice", "hi")));

    // A reply to a cached poll reads the votes counted on the cache, not Discord's empty copy.
    let mut cached = message(44, 3, "bot", "");
    cached.poll = ended.referenced_message.as_ref().unwrap().poll.clone();
    cached.poll.as_mut().unwrap().results = None;
    bot.cache.update(&Event::MessageCreate(Box::new(MessageCreate(cached.clone()))));
    bot.cache.message(cached.id).unwrap().vote(1, true);
    let mut reply = message(45, 2, "alice", "who's winning?");
    cached.poll.as_mut().unwrap().results =
        Some(twilight_model::poll::PollResults { answer_counts: Vec::new(), is_finalized: false });
    reply.referenced_message = Some(Box::new(cached));
    assert_eq!(
        bot.snapshot(&reply).reply_target.as_deref(),
        Some("The Trickster: [poll: game tonight? | minecraft 1, terraria 0]")
    );
}

#[tokio::test]
async fn replies_in_the_transcript_point_at_short_tags() {
    let bot = test_bot();
    let add = |id: u64, author: u64, name: &str, target: Option<u64>| {
        let mut msg = message(id, author, name, "x");
        if let Some(target) = target {
            msg.kind = MessageType::Reply;
            msg.reference =
                Some(serde_json::from_value(serde_json::json!({"message_id": target.to_string()})).unwrap());
        }
        bot.cache.update(&Event::MessageCreate(Box::new(MessageCreate(msg))));
    };
    add(1, 4, "bob", None);
    for id in 2..=20 {
        add(id, 5, "carol", None);
    }
    add(40, 4, "bob", None);
    add(41, 2, "alice", None);
    add(42, 2, "alice", Some(40));
    add(43, 4, "bob", Some(41));
    add(44, 4, "bob", Some(40));
    add(45, 2, "alice", Some(1));
    add(46, 2, "alice", Some(9_999));
    let req = bot.snapshot(&message(47, 2, "alice", "now"));
    let tail: Vec<_> = req.conversation.iter().rev().take(7).rev().map(|line| line.trim_end_matches(": x")).collect();
    assert_eq!(tail, ["bob #1", "alice #2", "alice→#1", "bob→#2", "bob→#1", "alice→bob", "alice"]);
}

#[test]
fn direct_means_mention_or_reply_to_the_bot() {
    let bot = Id::new(3);
    assert!(is_direct(&message(1, 2, "alice", "hey <@3>"), bot));
    assert!(is_direct(&message(1, 2, "alice", "hey <@!3>"), bot));
    assert!(!is_direct(&message(1, 2, "alice", "hey <@33>"), bot));
    let mut reply = message(1, 2, "alice", "huh");
    reply.referenced_message = Some(Box::new(message(10, 3, "bot", "hi")));
    assert!(is_direct(&reply, bot));
}
