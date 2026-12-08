//! What the bot sends back to a guild message, and sending it.

use anyhow::Result;
use twilight_http::request::channel::reaction::RequestReactionType;
use twilight_model::{
    channel::{Message, message::AllowedMentions},
    http::attachment::Attachment,
};

use crate::{ai, bot::Bot};

/// What to send back in response to a message.
#[derive(Debug, Default, PartialEq)]
pub enum Response {
    #[default]
    Nothing,
    React(&'static str),
    Message(Outgoing),
}

/// A message to send.
#[derive(Debug, Default, PartialEq)]
pub struct Outgoing {
    pub text: String,
    pub attachments: Vec<Attachment>,
    /// Send as a Discord reply to the message.
    pub reply: bool,
    /// Allow the author to be pinged by mentions in the text.
    pub mention_author: bool,
}

impl Response {
    /// A plain message.
    pub fn text(text: impl Into<String>) -> Self {
        Self::Message(Outgoing { text: text.into(), ..Outgoing::default() })
    }

    fn map_outgoing(mut self, update: impl FnOnce(&mut Outgoing)) -> Self {
        if let Self::Message(outgoing) = &mut self {
            update(outgoing);
        }
        self
    }

    /// The same, as a Discord reply.
    #[must_use]
    pub fn reply(self) -> Self {
        self.map_outgoing(|outgoing| outgoing.reply = true)
    }

    /// The same, allowed to ping the author.
    #[must_use]
    pub fn mention_author(self) -> Self {
        self.map_outgoing(|outgoing| outgoing.mention_author = true)
    }

    /// The same, with `attachments`.
    #[must_use]
    pub fn attachments(self, attachments: Vec<Attachment>) -> Self {
        self.map_outgoing(|outgoing| outgoing.attachments = attachments)
    }

    /// Sends the response to `msg`.
    pub async fn send(self, bot: &Bot, msg: &Message) -> Result<()> {
        match self {
            Self::Nothing => {}
            Self::React(emoji) => {
                let emoji = RequestReactionType::Unicode { name: emoji };
                bot.http.create_reaction(msg.channel_id, msg.id, &emoji).await?;
            }
            Self::Message(outgoing) => {
                let mentions = AllowedMentions { users: vec![msg.author.id], ..AllowedMentions::default() };
                let mut request =
                    bot.http.create_message(msg.channel_id).content(&outgoing.text).attachments(&outgoing.attachments);
                if outgoing.reply && ai::replyable(msg) {
                    request = request.reply(msg.id);
                }
                if outgoing.mention_author {
                    request = request.allowed_mentions(Some(&mentions));
                }
                request.await?;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builders_only_touch_messages() {
        assert_eq!(Response::Nothing.reply(), Response::Nothing);
        let Response::Message(outgoing) = Response::text("hi").reply().mention_author() else { panic!() };
        assert!(outgoing.reply && outgoing.mention_author);
    }
}
