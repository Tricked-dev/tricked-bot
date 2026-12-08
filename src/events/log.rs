//! A log line for every message and edit.

use std::fmt::Write as _;

use twilight_gateway::Event;
use twilight_model::channel::{Attachment, message::Embed};

/// Logs a created or edited message with its attachments and embed links.
pub fn message(event: &Event) {
    match event {
        Event::MessageCreate(msg) => {
            tracing::info!(target: "messages", channel = %msg.channel_id, msg_id = %msg.id,
                author = %msg.author.name, bot = msg.author.bot,
                "Message received {}", content(&msg.content, &msg.attachments, &msg.embeds));
        }
        Event::MessageUpdate(msg) => {
            tracing::info!(target: "messages", channel = %msg.channel_id, msg_id = %msg.id,
                "Message edited {}", content(&msg.content, &msg.attachments, &msg.embeds));
        }
        _ => {}
    }
}

/// The message on one line, with its attachments and embed links after it.
fn content(text: &str, attachments: &[Attachment], embeds: &[Embed]) -> String {
    let mut line = text.replace('\n', "\\ ");
    for attachment in attachments {
        let _ = write!(line, " [attachment: {} {}]", attachment.filename.replace('\n', " "), attachment.url);
    }
    for url in embeds.iter().filter_map(|embed| embed.url.as_deref()) {
        let _ = write!(line, " [embed: {url}]");
    }
    line
}

#[cfg(test)]
mod tests {
    #[test]
    fn newlines_are_escaped() {
        assert_eq!(super::content("a\nb", &[], &[]), "a\\ b");
    }
}
