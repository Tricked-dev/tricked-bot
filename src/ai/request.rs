//! What a reply needs about one message, detached from the gateway cache: its text, media and the conversation around it.

use super::{
    PERSONA,
    content::{CONTEXT_MESSAGES, MESSAGE_CHARS, poll_result_text, poll_text, push_line, transcript_line},
    media, replyable,
};
use crate::bot::Bot;
use std::{collections::HashMap, fmt::Write as _};
use twilight_model::{
    channel::{Message, message::Embed},
    id::{
        Id,
        marker::{ChannelMarker, MessageMarker, UserMarker},
    },
    poll::Poll,
};

/// Everything a reply needs about one message, detached from the gateway cache.
#[derive(Clone, Debug)]
pub struct AiRequest {
    pub user_id: Id<UserMarker>,
    pub user_name: String,
    pub channel_id: Id<ChannelMarker>,
    pub message_id: Id<MessageMarker>,
    pub message: String,
    /// Original gateway content, independent of the transcript used by the models.
    pub source_text: String,
    pub media: Vec<media::MediaSource>,
    /// Earlier channel messages as `name: text` lines, oldest first.
    pub conversation: Vec<String>,
    /// The ID of each `conversation` line, for when it was sent. Lines past its end have no known time.
    pub conversation_ids: Vec<Id<MessageMarker>>,
    /// The message this one replies to, as a `name: text` line.
    pub reply_target: Option<String>,
    pub reply_target_id: Option<Id<MessageMarker>>,
    /// Whether Discord allows replying to the message; system messages like poll results can't be replied to.
    pub replyable: bool,
    /// Display names for Discord mentions in this conversation.
    pub user_mentions: HashMap<String, Id<UserMarker>>,
}

impl AiRequest {
    /// The message to reply to, or `None` when Discord doesn't allow it.
    pub fn reply_ref(&self) -> Option<Id<MessageMarker>> {
        self.replyable.then_some(self.message_id)
    }

    /// Who each mentioned ID is, for resolving `<@id>` mentions.
    pub fn mention_names(&self) -> HashMap<Id<UserMarker>, &str> {
        self.user_mentions.iter().map(|(name, id)| (*id, name.as_str())).collect()
    }
}

impl Bot {
    /// Text visible to the models, including voice transcripts, polls and Discord embed metadata.
    fn message_content(&self, id: Id<MessageMarker>, content: &str, embeds: &[Embed], poll: Option<&Poll>) -> String {
        let mut text = self.voice.content(id.get(), content);
        if let Some(poll) = poll {
            let now_ms = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |now| i64::try_from(now.as_millis()).unwrap_or(i64::MAX));
            push_line(&mut text, &poll_text(poll, now_ms));
        }
        for embed in embeds {
            if let Some(result) = poll_result_text(embed) {
                push_line(&mut text, &result);
                continue;
            }
            let mut parts = Vec::new();
            parts.extend(embed.author.as_ref().map(|author| author.name.as_str()));
            parts.extend(embed.title.as_deref());
            parts.extend(embed.url.as_deref());
            parts.extend(embed.description.as_deref());
            for field in &embed.fields {
                parts.push(&field.name);
                parts.push(&field.value);
            }
            parts.extend(embed.footer.as_ref().map(|footer| footer.text.as_str()));
            parts.retain(|part| !part.trim().is_empty());
            if !parts.is_empty() {
                let _ = write!(text, "\n[embed]\n{}", parts.join("\n"));
            }
        }
        text.chars().take(MESSAGE_CHARS).collect()
    }

    /// The last [`CONTEXT_MESSAGES`] cached messages in `channel` before `before`, as their IDs and transcript lines,
    /// recording the names of their authors in `mentions`.
    pub fn transcript(
        &self,
        channel: Id<ChannelMarker>,
        before: Id<MessageMarker>,
        mentions: &mut HashMap<String, Id<UserMarker>>,
    ) -> (Vec<Id<MessageMarker>>, Vec<String>) {
        let Some(ids) = self.cache.channel_messages(channel) else {
            return (Vec::new(), Vec::new());
        };
        let mut earlier: Vec<_> = ids.iter().copied().filter(|id| *id < before).collect();
        earlier.sort_unstable();
        let recent = &earlier[earlier.len().saturating_sub(CONTEXT_MESSAGES)..];
        let replied_to = |id: &Id<MessageMarker>| {
            self.cache.message(*id).and_then(|message| message.reference().and_then(|reference| reference.message_id))
        };
        // Replied-to lines in the window get a short tag, in order of appearance, for their replies to point at.
        let mut tags: Vec<_> = recent.iter().filter_map(replied_to).filter(|id| recent.contains(id)).collect();
        tags.sort_unstable();
        tags.dedup();
        let tag = |id: Id<MessageMarker>| tags.iter().position(|tagged| *tagged == id).map(|index| index + 1);
        recent
            .iter()
            .filter_map(|id| self.cache.message(*id))
            .map(|message| {
                let mut name = self.author_name(message.author(), mentions);
                if let Some(tag) = tag(message.id()) {
                    let _ = write!(name, " #{tag}");
                }
                if let Some(target) = replied_to(&message.id()) {
                    if let Some(tag) = tag(target) {
                        let _ = write!(name, "→#{tag}");
                    } else if let Some(author) = self.cache.message(target).map(|target| target.author()) {
                        let _ = write!(name, "→{}", self.author_name(author, mentions));
                    }
                }
                let content =
                    self.message_content(message.id(), message.content(), message.embeds(), message.poll().as_ref());
                (message.id(), transcript_line(&name, &content))
            })
            .unzip()
    }

    /// How `author` is named in transcripts, recording their name in `mentions`.
    fn author_name(&self, author: Id<UserMarker>, mentions: &mut HashMap<String, Id<UserMarker>>) -> String {
        if author == self.id {
            PERSONA.to_owned()
        } else if let Some(user) = self.cache.user(author) {
            mentions.insert(user.name.clone(), author);
            user.name.clone()
        } else {
            author.to_string()
        }
    }

    pub fn snapshot(&self, msg: &Message) -> AiRequest {
        let mut user_mentions = HashMap::from([(msg.author.name.clone(), msg.author.id)]);
        let (conversation_ids, conversation) = self.transcript(msg.channel_id, msg.id, &mut user_mentions);
        // A reply can target an older message outside the cached transcript. Keep
        // its identity and content explicit even when newer channel messages exist.
        let reply_target = msg.referenced_message.as_ref().map(|reference| {
            let name = if reference.author.id == self.id {
                PERSONA
            } else {
                user_mentions.insert(reference.author.name.clone(), reference.author.id);
                &reference.author.name
            };
            // Discord sends a replied-to poll without its votes; the cached copy has them counted.
            let poll =
                self.cache.message(reference.id).and_then(|cached| cached.poll()).or_else(|| reference.poll.clone());
            transcript_line(
                name,
                &self.message_content(reference.id, &reference.content, &reference.embeds, poll.as_ref()),
            )
        });
        AiRequest {
            user_id: msg.author.id,
            user_name: msg.author.name.clone(),
            channel_id: msg.channel_id,
            message_id: msg.id,
            message: self.message_content(msg.id, &msg.content, &msg.embeds, msg.poll.as_ref()),
            source_text: msg.content.clone(),
            media: media::sources(msg),
            conversation,
            conversation_ids,
            reply_target,
            reply_target_id: msg.referenced_message.as_ref().map(|reference| reference.id),
            replyable: replyable(msg),
            user_mentions,
        }
    }
}
