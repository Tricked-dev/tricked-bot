//! What a command answers with.

use twilight_model::{
    channel::message::{AllowedMentions, MessageFlags},
    http::interaction::{InteractionResponse, InteractionResponseData, InteractionResponseType},
};

/// A message answering a command, seen by everyone unless it is private. It never pings anyone.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reply {
    /// The text of the message.
    pub content: String,
    /// Whether only the command's user sees it.
    pub private: bool,
}

impl Reply {
    /// A message everyone sees.
    #[must_use]
    pub fn new(content: impl Into<String>) -> Self {
        Self { content: content.into(), private: false }
    }

    /// The same, seen only by the command's user.
    #[must_use]
    pub fn private(self) -> Self {
        Self { private: true, ..self }
    }

    /// The interaction response that sends it.
    #[must_use]
    pub fn into_response(self) -> InteractionResponse {
        InteractionResponse {
            kind: InteractionResponseType::ChannelMessageWithSource,
            data: Some(InteractionResponseData {
                content: Some(self.content),
                flags: self.private.then_some(MessageFlags::EPHEMERAL),
                allowed_mentions: Some(AllowedMentions::default()),
                ..InteractionResponseData::default()
            }),
        }
    }
}

impl From<String> for Reply {
    fn from(content: String) -> Self {
        Self::new(content)
    }
}

impl From<&str> for Reply {
    fn from(content: &str) -> Self {
        Self::new(content)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replies_never_ping() {
        let response = Reply::new("@everyone").into_response();
        let mentions = response.data.unwrap().allowed_mentions.unwrap();
        assert!(mentions.parse.is_empty() && mentions.users.is_empty() && mentions.roles.is_empty());
    }
}
