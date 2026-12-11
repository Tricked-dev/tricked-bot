//! The connection to Discord's gateway: what the bot listens to and the loop that hands events out.

use std::sync::Arc;

use anyhow::Result;
use twilight_gateway::{Config as GatewayConfig, ConfigBuilder, EventTypeFlags, Intents, Shard, StreamExt as _};
use twilight_model::gateway::{
    payload::outgoing::update_presence::UpdatePresencePayload,
    presence::{ActivityType, MinimalActivity, Status},
};

use crate::{bot::Bot, config::Config, events};

const INTENTS: Intents = Intents::GUILDS
    .union(Intents::GUILD_MEMBERS)
    .union(Intents::GUILD_MESSAGES)
    .union(Intents::GUILD_MESSAGE_TYPING)
    .union(Intents::GUILD_MESSAGE_POLLS)
    .union(Intents::DIRECT_MESSAGES)
    .union(Intents::MESSAGE_CONTENT);

/// Events the bot handles or the cache needs. Everything else is skipped before it is deserialized.
const EVENTS: EventTypeFlags = EventTypeFlags::READY
    .union(EventTypeFlags::GUILD_CREATE)
    .union(EventTypeFlags::GUILD_DELETE)
    .union(EventTypeFlags::INTERACTION_CREATE)
    .union(EventTypeFlags::MEMBER_ADD)
    .union(EventTypeFlags::MEMBER_CHUNK)
    .union(EventTypeFlags::MEMBER_REMOVE)
    .union(EventTypeFlags::MEMBER_UPDATE)
    .union(EventTypeFlags::MESSAGE_CREATE)
    .union(EventTypeFlags::MESSAGE_DELETE)
    .union(EventTypeFlags::MESSAGE_DELETE_BULK)
    .union(EventTypeFlags::MESSAGE_UPDATE)
    .union(EventTypeFlags::MESSAGE_POLLS)
    .union(EventTypeFlags::TYPING_START);

/// The shards' configuration: the bot's token, intents and an idle "Competing in" presence.
pub fn config(config: &Config) -> Result<GatewayConfig> {
    let activity = MinimalActivity { kind: ActivityType::Competing, name: config.status.clone(), url: None };
    let presence = UpdatePresencePayload::new(vec![activity.into()], false, None, Status::Idle)?;
    Ok(ConfigBuilder::new(config.token.clone(), INTENTS).presence(presence).build())
}

/// As many shards as Discord recommends.
pub async fn shards(bot: &Bot, config: GatewayConfig) -> Result<Vec<Shard>> {
    Ok(twilight_gateway::create_recommended(&bot.http, config, |_, builder| builder.build()).await?.collect())
}

/// Runs every shard until the gateway closes.
pub async fn run(bot: Arc<Bot>, shards: Vec<Shard>) -> Result<()> {
    let runners: Vec<_> = shards.into_iter().map(|shard| tokio::spawn(run_shard(Arc::clone(&bot), shard))).collect();
    for runner in runners {
        runner.await?;
    }
    Ok(())
}

/// Updates the cache in gateway order, then handles each event on its own task so slow handlers never stall the
/// gateway or each other.
async fn run_shard(bot: Arc<Bot>, mut shard: Shard) {
    while let Some(event) = shard.next_event(EVENTS).await {
        match event {
            Ok(event) => {
                bot.cache.update(&event);
                tokio::spawn(events::handle(Arc::clone(&bot), event));
            }
            Err(error) => tracing::warn!(shard = %shard.id(), "Error receiving event: {error}"),
        }
    }
}
