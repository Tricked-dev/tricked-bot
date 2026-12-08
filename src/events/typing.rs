//! The "<name> is typing" gag.

use std::collections::HashMap;

use anyhow::Result;
use twilight_model::{
    gateway::payload::incoming::TypingStart,
    id::{
        Id,
        marker::{ChannelMarker, MessageMarker, UserMarker},
    },
};

use crate::{bot::Bot, sync::lock};

/// Odds that someone starting to type gets announced.
const ODDS: u32 = 100;

/// The last indicator posted per channel, and who it was about.
#[derive(Debug, Default)]
pub struct TypingIndicator {
    last_typer: Option<Id<UserMarker>>,
    posted: HashMap<Id<ChannelMarker>, Id<MessageMarker>>,
}

/// Occasionally announces that someone is typing, replacing the channel's previous announcement.
pub async fn started(bot: &Bot, event: &TypingStart) -> Result<()> {
    let Some(member) = &event.member else { return Ok(()) };
    if !rand::random_ratio(1, ODDS) {
        return Ok(());
    }
    // Claim the announcement before awaiting, so concurrent typing events can't both post one.
    let previous = {
        let mut typing = lock(&bot.typing);
        if typing.last_typer == Some(event.user_id) {
            return Ok(());
        }
        typing.last_typer = Some(event.user_id);
        typing.posted.remove(&event.channel_id)
    };
    let announce = format!("{} is typing", member.user.name);
    let (posted, ()) = tokio::join!(bot.http.create_message(event.channel_id).content(&announce), async {
        if let Some(previous) = previous {
            let _ = bot.http.delete_message(event.channel_id, previous).await;
        }
    });
    let posted = posted?.model().await?;
    lock(&bot.typing).posted.insert(event.channel_id, posted.id);
    Ok(())
}
