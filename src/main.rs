//! Tricked-bot: a Discord bot with an AI regular, levels, quizzes and a handful of gags.

#![feature(deref_patterns)]
#![feature(gen_blocks)]
#![feature(iter_intersperse)]

mod ai;
mod bot;
mod cache;
mod commands;
mod config;
mod db;
mod decider;
mod events;
mod gags;
mod gateway;
mod levels;
mod limits;
mod quiz;
mod services;
mod settings;
mod sync;
#[cfg(test)]
mod testing;
mod time;
mod web;

use std::sync::Arc;

use anyhow::Result;
use clap::Parser as _;
use twilight_http::Client as HttpClient;
use twilight_model::channel::message::AllowedMentions;

use tricked_bot::{choice, command, framework};

use crate::{bot::Bot, config::Config};

const DEFAULT_LOG_FILTER: &str = "debug,h2::codec=info,twilight_gateway::shard=off,\
    twilight_http_ratelimiting::in_memory=info,rustls::client=info,hyper_util::client=info,tokio_postgres=info";

#[tokio::main]
async fn main() -> Result<()> {
    dotenvy::dotenv().ok();
    init_logging();
    let config = Config::parse();
    let pool = db::connect(&config.database_url)?;
    db::migrate(&pool).await?;

    let http =
        HttpClient::builder().token(config.token.clone()).default_allowed_mentions(AllowedMentions::default()).build();
    let (user, application) =
        tokio::try_join!(async { anyhow::Ok(http.current_user().await?.model().await?) }, async {
            anyhow::Ok(http.current_user_application().await?.model().await?)
        },)?;
    tracing::info!(user = %user.name, "Logged in");

    let gateway = gateway::config(&config)?;
    let bot = Bot::new(config, http, user.id, application.id, pool)?;
    bot.settings.load(&bot.db).await?;
    let bot = Arc::new(bot);
    let shards = gateway::shards(&bot, gateway).await?;
    commands::register(&bot).await?;
    spawn_workers(&bot);
    gateway::run(bot, shards).await
}

fn init_logging() {
    let filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new(DEFAULT_LOG_FILTER));
    tracing_subscriber::fmt()
        .with_ansi(std::io::IsTerminal::is_terminal(&std::io::stderr()))
        .with_env_filter(filter)
        .init();
    // Panics go to the log with the rest, location and backtrace included, instead of only to stderr.
    std::panic::set_hook(Box::new(|info| {
        let backtrace = std::backtrace::Backtrace::capture();
        tracing::error!("{info}\n{backtrace}");
    }));
}

/// Starts everything that runs beside the gateway.
fn spawn_workers(bot: &Arc<Bot>) {
    tokio::spawn(services::qalc::update_rates());
    services::currency::spawn_refresh(Arc::clone(bot));
    ai::cleanup::spawn(Arc::clone(bot));
    ai::embeddings::spawn(Arc::clone(bot));
    ai::predictions::spawn(Arc::clone(bot));
    services::pfp::spawn_daily(Arc::clone(bot));
    if let Some(port) = bot.config.web_port {
        let db = bot.db.clone();
        tokio::spawn(async move {
            if let Err(error) = web::serve(db, port).await {
                tracing::error!("Web server error: {error:?}");
            }
        });
    }
}
