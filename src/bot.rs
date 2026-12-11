//! The state every handler shares.

use std::{
    collections::HashMap,
    sync::{Arc, Mutex, RwLock},
    time::Duration,
};

use anyhow::Result;
use deadpool_postgres::Pool;
use twilight_cache_inmemory::ResourceType;
use twilight_http::Client as HttpClient;
use twilight_model::id::{
    Id,
    marker::{ApplicationMarker, ChannelMarker, UserMarker},
};

use crate::{
    ai::{memory::AuthorLocks, openrouter::OpenRouter, reply::ReplyTasks, voice::VoiceState},
    cache::Cache,
    commands,
    config::Config,
    decider::{Decider, cooldown::Cooldown, reply_gate::ReplyGate},
    events::typing::TypingIndicator,
    framework::Registry,
    limits::{BOT_LIMIT, RateLimit},
    quiz::PendingQuiz,
    services::currency::CurrencyRates,
    settings::Store,
};

/// Shared, mostly immutable bot context. Mutable parts sit behind short-lived locks that are never held across an
/// `.await`, so every event can be handled concurrently. Deliberately not `Debug`: it holds the bot token and API
/// keys.
pub struct Bot {
    pub config: Config,
    pub id: Id<UserMarker>,
    pub application_id: Id<ApplicationMarker>,
    pub http: Arc<HttpClient>,
    pub cache: Cache,
    pub db: Pool,
    /// The slash commands.
    pub commands: Registry,
    /// Each server's `/config` settings.
    pub settings: Store,
    /// General-purpose HTTP client with a shared connection pool.
    pub web: reqwest::Client,
    /// Client for untrusted media URLs: no redirects and a short timeout.
    pub media: reqwest::Client,
    pub ai: Option<OpenRouter>,
    pub decider: Option<Decider>,
    /// Optional faster decider used only to rank memory names.
    pub recall_decider: Option<Decider>,
    /// Messages per member of each server, held to that server's `user-limit`.
    pub user_limit: RateLimit<(u64, u64)>,
    /// Messages per channel, held to the server's `channel-limit`.
    pub channel_limit: RateLimit,
    pub dm_limit: RateLimit,
    pub allowed_bot_limit: RateLimit,
    /// Minimum time between two channel topic changes.
    pub topic_limit: RateLimit,
    pub reply_gate: Mutex<ReplyGate>,
    /// When each channel last got a Community Note.
    pub note_cooldown: Mutex<Cooldown>,
    /// When each channel last got a ruling or poll.
    pub ruling_cooldown: Mutex<Cooldown>,
    pub replies: ReplyTasks,
    pub voice: VoiceState,
    pub memory_locks: AuthorLocks,
    pub quizzes: Mutex<HashMap<Id<ChannelMarker>, PendingQuiz>>,
    pub typing: Mutex<TypingIndicator>,
    pub currency: RwLock<CurrencyRates>,
}

impl Bot {
    /// The bot, with its HTTP clients and empty state.
    pub fn new(
        config: Config,
        http: HttpClient,
        id: Id<UserMarker>,
        application_id: Id<ApplicationMarker>,
        db: Pool,
    ) -> Result<Self> {
        let web = reqwest::Client::builder().user_agent(concat!("tricked-bot/", env!("CARGO_PKG_VERSION"))).build()?;
        let media = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(15))
            .build()?;
        let decider = Decider::from_parts(&web, config.decider_url.clone(), config.decider_api_key.clone());
        let recall_decider =
            Decider::from_parts(&web, config.decider_recall_url.clone(), config.decider_api_key.clone());
        tracing::info!("decider: {}", if decider.is_some() { "configured" } else { "disabled" });
        Ok(Self {
            ai: OpenRouter::from_config(web.clone(), &config),
            id,
            application_id,
            http: Arc::new(http),
            cache: Cache::builder()
                .resource_types(ResourceType::MESSAGE | ResourceType::MEMBER | ResourceType::USER)
                .build(),
            db,
            commands: commands::registry(),
            settings: Store::default(),
            web,
            media,
            decider,
            recall_decider,
            user_limit: RateLimit::new(Duration::from_secs(30), 10),
            channel_limit: RateLimit::new(Duration::from_mins(1), 120),
            dm_limit: RateLimit::new(Duration::from_hours(1), 30),
            allowed_bot_limit: RateLimit::new(BOT_LIMIT.0, BOT_LIMIT.1),
            topic_limit: RateLimit::new(Duration::from_secs(150), 1),
            reply_gate: Mutex::default(),
            note_cooldown: Mutex::default(),
            ruling_cooldown: Mutex::default(),
            replies: ReplyTasks::default(),
            voice: VoiceState::default(),
            memory_locks: AuthorLocks::default(),
            quizzes: Mutex::default(),
            typing: Mutex::default(),
            currency: RwLock::default(),
            config,
        })
    }

    /// The `OpenRouter` client, or an error when no API key is configured.
    pub fn ai(&self) -> Result<&OpenRouter> {
        self.ai.as_ref().ok_or_else(|| anyhow::anyhow!("OpenRouter API key not configured"))
    }
}
