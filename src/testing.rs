//! Shared test scaffolding: a bot that never touches the network, messages, and local HTTP servers.

use std::{net::SocketAddr, sync::Arc};

use deadpool_postgres::Pool;
use twilight_gateway::Event;
use twilight_http::Client as HttpClient;
use twilight_model::{channel::Message, gateway::payload::incoming::MessageCreate, id::Id};

use crate::{bot::Bot, config::Config};

/// A bot whose pool connects lazily and whose HTTP client is never called. Needs a Tokio runtime for the HTTP
/// client's ratelimiter task.
pub fn test_bot() -> Bot {
    let manager = deadpool_postgres::Manager::new(tokio_postgres::Config::new(), tokio_postgres::NoTls);
    bot_with(Pool::builder(manager).build().unwrap())
}

/// The same, storing in `pool`.
pub fn bot_with(pool: Pool) -> Bot {
    Bot::new(Config::default(), HttpClient::builder().ratelimiter(None).build(), Id::new(3), Id::new(3), pool).unwrap()
}

/// An HTTP client for Discord's API that talks to a local server at `address` instead.
pub fn discord_at(address: SocketAddr) -> Arc<HttpClient> {
    Arc::new(
        HttpClient::builder().token("test-token".into()).proxy(address.to_string(), true).ratelimiter(None).build(),
    )
}

/// A message in channel 1.
pub fn message(id: u64, author: u64, name: &str, text: &str) -> Message {
    serde_json::from_value(serde_json::json!({
        "id": id.to_string(), "channel_id": "1", "content": text, "timestamp": "2026-10-08T00:00:00+00:00",
        "author": {"id": author.to_string(), "username": name, "discriminator": "0001", "avatar": null},
        "tts": false, "mention_everyone": false, "mentions": [], "mention_roles": [], "attachments": [],
        "embeds": [], "pinned": false, "type": 0
    }))
    .unwrap()
}

/// Shows `message` to the bot's cache as if the gateway had sent it.
pub fn cache(bot: &Bot, message: Message) {
    bot.cache.update(&Event::MessageCreate(Box::new(MessageCreate(message))));
}

/// Serves `app` on a free local port for the rest of the test.
pub async fn serve(app: axum::Router) -> SocketAddr {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    address
}
