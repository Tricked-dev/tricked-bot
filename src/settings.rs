//! Per-server settings that admins change with `/config`: stored in Postgres, cached in memory, and read on every
//! message without touching the database.

use std::{collections::HashMap, fmt, sync::Arc, time::Duration};

use anyhow::Result;
use deadpool_postgres::Pool;
use serde::{Deserialize, Serialize};
use twilight_model::id::{
    Id,
    marker::{ChannelMarker, GuildMarker},
};

use crate::{
    choice, db,
    sync::{read, write},
};

/// Messages allowed per window.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Quota {
    /// How many messages.
    pub count: u32,
    /// The window, in seconds.
    pub secs: u32,
}

impl Quota {
    /// The most messages a quota allows per window.
    const MAX_COUNT: u32 = 1000;
    /// The longest window, a day.
    const MAX_SECS: u32 = 86_400;

    /// The window as a duration.
    pub fn window(self) -> Duration {
        Duration::from_secs(self.secs.into())
    }

    fn parse(value: &str) -> Result<Self, String> {
        let invalid = || format!("`{value}` is not a quota: write messages/seconds, like `10/30`.");
        let (count, secs) = value.split_once('/').ok_or_else(invalid)?;
        let count: u32 = count.trim().parse().map_err(|_| invalid())?;
        let secs: u32 = secs.trim().trim_end_matches('s').parse().map_err(|_| invalid())?;
        let quota = Self { count, secs };
        quota.check()?;
        Ok(quota)
    }

    fn check(self) -> Result<(), String> {
        if !(1..=Self::MAX_COUNT).contains(&self.count) {
            return Err(format!("A quota allows 1 to {} messages.", Self::MAX_COUNT));
        }
        if !(1..=Self::MAX_SECS).contains(&self.secs) {
            return Err(format!("A quota's window is 1 to {} seconds.", Self::MAX_SECS));
        }
        Ok(())
    }
}

impl fmt::Display for Quota {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}/{}", self.count, self.secs)
    }
}

/// Which of the bot's gags run.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
#[expect(clippy::struct_excessive_bools, reason = "one switch per gag, each set on its own")]
pub struct Gags {
    /// Canned answers to set phrases.
    pub responders: bool,
    /// "Hi X, I'm dad".
    pub dad_jokes: bool,
    /// Replacing a channel's topic with a recent message.
    pub topic: bool,
    /// Renaming someone after someone else.
    pub nicknames: bool,
    /// `ratewaifu`.
    pub ratewaifu: bool,
    /// Echoing a message in zalgo.
    pub zalgo: bool,
    /// Echoing a message with its words shuffled.
    pub shuffle: bool,
    /// `qalc` and `calc` in plain messages.
    pub calc: bool,
}

impl Default for Gags {
    fn default() -> Self {
        Self {
            responders: true,
            dad_jokes: true,
            topic: true,
            nicknames: true,
            ratewaifu: true,
            zalgo: true,
            shuffle: true,
            calc: true,
        }
    }
}

/// One server's settings. Fields missing from a stored row take their defaults, so new settings need no migration.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Messages each member may send the bot.
    pub user_limit: Quota,
    /// Messages handled per channel.
    pub channel_limit: Quota,
    /// Which gags run.
    pub gags: Gags,
    /// Math and colour quizzes.
    pub quizzes: bool,
    /// AI replies, prompted or not.
    pub ai: bool,
    /// The channels the AI may reply in; empty for every channel.
    pub ai_channels: Vec<u64>,
    /// XP gained per message, in percent of the usual amount.
    pub xp_rate: u16,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            user_limit: Quota { count: 10, secs: 30 },
            channel_limit: Quota { count: 120, secs: 60 },
            gags: Gags::default(),
            quizzes: true,
            ai: true,
            ai_channels: Vec::new(),
            xp_rate: 100,
        }
    }
}

impl Settings {
    /// The highest XP rate, in percent.
    const MAX_XP_RATE: u16 = 1000;
    /// The most channels the AI can be limited to.
    const MAX_AI_CHANNELS: usize = 50;

    /// Whether the AI may reply in `channel`.
    pub fn ai_allowed(&self, channel: Id<ChannelMarker>) -> bool {
        self.ai && (self.ai_channels.is_empty() || self.ai_channels.contains(&channel.get()))
    }

    /// `xp` scaled by the XP rate.
    pub fn scale_xp(&self, xp: i32) -> i32 {
        i32::try_from(i64::from(xp) * i64::from(self.xp_rate) / 100).unwrap_or(i32::MAX)
    }

    /// Whether every value is within its range, as `/config` keeps them.
    fn check(&self) -> Result<(), String> {
        self.user_limit.check()?;
        self.channel_limit.check()?;
        if self.xp_rate > Self::MAX_XP_RATE {
            return Err(format!("The XP rate is 0 to {}%.", Self::MAX_XP_RATE));
        }
        if self.ai_channels.len() > Self::MAX_AI_CHANNELS {
            return Err(format!("The AI can be limited to at most {} channels.", Self::MAX_AI_CHANNELS));
        }
        Ok(())
    }
}

choice! {
    /// A setting `/config` shows and changes.
    pub enum Setting {
        UserLimit = "user-limit",
        ChannelLimit = "channel-limit",
        XpRate = "xp-rate",
        Quizzes = "quizzes",
        Ai = "ai",
        AiChannels = "ai-channels",
        Responders = "responders",
        DadJokes = "dad-jokes",
        Topic = "topic",
        Nicknames = "nicknames",
        Ratewaifu = "ratewaifu",
        Zalgo = "zalgo",
        Shuffle = "shuffle",
        Calc = "calc",
    }
}

impl Setting {
    /// What `value` means for this setting.
    pub const fn help(self) -> &'static str {
        match self {
            Self::UserLimit => "messages/seconds each member may send, like `10/30`",
            Self::ChannelLimit => "messages/seconds handled per channel, like `120/60`",
            Self::XpRate => "percent of the usual XP per message, 0 to 1000",
            Self::AiChannels => "channel mentions or IDs the AI may reply in, or `all`",
            _ => "`on` or `off`",
        }
    }

    /// The setting's value in `settings`, as a user reads it.
    pub fn show(self, settings: &Settings) -> String {
        let quota = |quota: Quota| format!("{quota} ({} messages per {} s)", quota.count, quota.secs);
        match self {
            Self::UserLimit => quota(settings.user_limit),
            Self::ChannelLimit => quota(settings.channel_limit),
            _ => self.value(settings),
        }
    }

    /// The setting's value in `settings`, as [`Self::apply`] takes it.
    fn value(self, settings: &Settings) -> String {
        let on = |on: bool| if on { "on" } else { "off" }.to_owned();
        match self {
            Self::UserLimit => settings.user_limit.to_string(),
            Self::ChannelLimit => settings.channel_limit.to_string(),
            Self::XpRate => format!("{}%", settings.xp_rate),
            Self::AiChannels if settings.ai_channels.is_empty() => "all".to_owned(),
            Self::AiChannels => settings.ai_channels.iter().map(|id| format!("<#{id}>")).collect::<Vec<_>>().join(" "),
            Self::Quizzes => on(settings.quizzes),
            Self::Ai => on(settings.ai),
            Self::Responders => on(settings.gags.responders),
            Self::DadJokes => on(settings.gags.dad_jokes),
            Self::Topic => on(settings.gags.topic),
            Self::Nicknames => on(settings.gags.nicknames),
            Self::Ratewaifu => on(settings.gags.ratewaifu),
            Self::Zalgo => on(settings.gags.zalgo),
            Self::Shuffle => on(settings.gags.shuffle),
            Self::Calc => on(settings.gags.calc),
        }
    }

    /// Sets the setting in `settings` from `value`; `default` restores its default. An invalid value changes nothing.
    ///
    /// # Errors
    ///
    /// What the user is told when `value` is not valid for the setting.
    pub fn apply(self, settings: &mut Settings, value: &str) -> Result<(), String> {
        let value = value.trim();
        if value.eq_ignore_ascii_case("default") {
            let defaults = Settings::default();
            return self.apply(settings, &self.value(&defaults));
        }
        let mut changed = settings.clone();
        self.set(&mut changed, value)?;
        changed.check()?;
        *settings = changed;
        Ok(())
    }

    fn set(self, settings: &mut Settings, value: &str) -> Result<(), String> {
        let toggle = |slot: &mut bool| -> Result<(), String> {
            *slot = parse_toggle(value)?;
            Ok(())
        };
        let gags = &mut settings.gags;
        match self {
            Self::UserLimit => settings.user_limit = Quota::parse(value)?,
            Self::ChannelLimit => settings.channel_limit = Quota::parse(value)?,
            Self::XpRate => settings.xp_rate = parse_rate(value)?,
            Self::AiChannels => settings.ai_channels = parse_channels(value)?,
            Self::Quizzes => toggle(&mut settings.quizzes)?,
            Self::Ai => toggle(&mut settings.ai)?,
            Self::Responders => toggle(&mut gags.responders)?,
            Self::DadJokes => toggle(&mut gags.dad_jokes)?,
            Self::Topic => toggle(&mut gags.topic)?,
            Self::Nicknames => toggle(&mut gags.nicknames)?,
            Self::Ratewaifu => toggle(&mut gags.ratewaifu)?,
            Self::Zalgo => toggle(&mut gags.zalgo)?,
            Self::Shuffle => toggle(&mut gags.shuffle)?,
            Self::Calc => toggle(&mut gags.calc)?,
        }
        Ok(())
    }
}

fn parse_toggle(value: &str) -> Result<bool, String> {
    match value.to_ascii_lowercase().as_str() {
        "on" | "true" | "yes" | "enable" | "enabled" => Ok(true),
        "off" | "false" | "no" | "disable" | "disabled" => Ok(false),
        _ => Err(format!("`{value}` is not `on` or `off`.")),
    }
}

fn parse_rate(value: &str) -> Result<u16, String> {
    let rate = value.trim_end_matches('%').trim().parse().map_err(|_| format!("`{value}` is not a percentage."))?;
    if rate > Settings::MAX_XP_RATE {
        return Err(format!("The XP rate is 0 to {}%.", Settings::MAX_XP_RATE));
    }
    Ok(rate)
}

/// Channel mentions or IDs, separated by spaces or commas, or `all` for none.
fn parse_channels(value: &str) -> Result<Vec<u64>, String> {
    if value.eq_ignore_ascii_case("all") {
        return Ok(Vec::new());
    }
    let mut channels = Vec::new();
    for word in value.split([' ', ',']).filter(|word| !word.is_empty()) {
        let id = word.strip_prefix("<#").and_then(|id| id.strip_suffix('>')).unwrap_or(word);
        match id.parse::<u64>() {
            Ok(id) if id != 0 => {
                if !channels.contains(&id) {
                    channels.push(id);
                }
            }
            _ => return Err(format!("`{word}` is not a channel.")),
        }
    }
    if channels.is_empty() {
        return Err("Name at least one channel, or `all`.".to_owned());
    }
    Ok(channels)
}

/// Every server's settings, cached. Servers that never changed a setting share the defaults.
#[derive(Debug, Default)]
pub struct Store {
    guilds: std::sync::RwLock<HashMap<Id<GuildMarker>, Arc<Settings>>>,
    defaults: Arc<Settings>,
    /// Serializes changes, so two admins changing settings at once can't undo each other.
    changing: tokio::sync::Mutex<()>,
}

impl Store {
    /// Loads every server's stored settings. A row that is out of range is ignored, so its server gets the defaults.
    pub async fn load(&self, pool: &Pool) -> Result<()> {
        let mut loaded = HashMap::new();
        for (guild, json) in db::settings::all(pool).await? {
            match serde_json::from_str::<Settings>(&json).map_err(|error| error.to_string()).and_then(|settings| {
                settings.check()?;
                Ok(settings)
            }) {
                Ok(settings) => {
                    loaded.insert(guild, Arc::new(settings));
                }
                Err(error) => tracing::warn!(guild = %guild, "Ignoring stored settings: {error}"),
            }
        }
        *write(&self.guilds) = loaded;
        Ok(())
    }

    /// The server's settings.
    pub fn get(&self, guild: Option<Id<GuildMarker>>) -> Arc<Settings> {
        guild.and_then(|guild| read(&self.guilds).get(&guild).cloned()).unwrap_or_else(|| Arc::clone(&self.defaults))
    }

    /// Changes one of the server's settings, stores them and caches them. Returns the new settings.
    ///
    /// # Errors
    ///
    /// The user-facing reason when `value` is invalid, or a storage failure.
    pub async fn set(
        &self,
        pool: &Pool,
        guild: Id<GuildMarker>,
        setting: Setting,
        value: &str,
    ) -> Result<Result<Arc<Settings>, String>> {
        let _changing = self.changing.lock().await;
        let mut settings = Settings::clone(&self.get(Some(guild)));
        if let Err(reason) = setting.apply(&mut settings, value) {
            return Ok(Err(reason));
        }
        db::settings::save(pool, guild.get(), &serde_json::to_string(&settings)?).await?;
        let settings = Arc::new(settings);
        write(&self.guilds).insert(guild, Arc::clone(&settings));
        Ok(Ok(settings))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::tests::{drop_schema, scratch_pool};

    #[test]
    fn defaults_are_how_the_bot_always_behaved() {
        let settings = Settings::default();
        assert_eq!(settings.user_limit, Quota { count: 10, secs: 30 });
        assert_eq!(settings.channel_limit, Quota { count: 120, secs: 60 });
        assert!(settings.ai && settings.quizzes && settings.gags == Gags::default() && settings.gags.zalgo);
        assert_eq!(settings.scale_xp(17), 17);
        assert!(settings.ai_allowed(Id::new(5)));
    }

    #[test]
    fn rows_missing_newer_fields_take_their_defaults() {
        let settings: Settings = serde_json::from_str(r#"{"quizzes": false, "gags": {"zalgo": false}}"#).unwrap();
        assert!(!settings.quizzes && !settings.gags.zalgo);
        assert!(settings.gags.responders && settings.ai);
        assert_eq!(settings.xp_rate, 100);
    }

    #[test]
    fn values_are_parsed_and_held_to_their_ranges() {
        let mut settings = Settings::default();
        Setting::UserLimit.apply(&mut settings, "5/60s").unwrap();
        assert_eq!(settings.user_limit, Quota { count: 5, secs: 60 });
        assert_eq!(Setting::UserLimit.show(&settings), "5/60 (5 messages per 60 s)");
        for bad in ["0/30", "5/0", "5", "a/b", "1001/30", "5/86401"] {
            assert!(Setting::ChannelLimit.apply(&mut settings, bad).is_err(), "{bad}");
        }
        assert_eq!(settings.channel_limit, Settings::default().channel_limit);
        Setting::XpRate.apply(&mut settings, "150%").unwrap();
        assert_eq!(settings.scale_xp(10), 15);
        assert!(Setting::XpRate.apply(&mut settings, "1001").is_err());
        assert!(Setting::XpRate.apply(&mut settings, "-5").is_err());
        Setting::Zalgo.apply(&mut settings, "OFF").unwrap();
        assert!(!settings.gags.zalgo);
        assert!(Setting::Zalgo.apply(&mut settings, "maybe").is_err());
        Setting::Zalgo.apply(&mut settings, "default").unwrap();
        assert!(settings.gags.zalgo);
        Setting::UserLimit.apply(&mut settings, "default").unwrap();
        assert_eq!(settings.user_limit, Settings::default().user_limit);
    }

    #[test]
    fn the_ai_can_be_limited_to_channels() {
        let mut settings = Settings::default();
        Setting::AiChannels.apply(&mut settings, "<#10>, 20 <#10>").unwrap();
        assert_eq!(settings.ai_channels, [10, 20]);
        assert_eq!(Setting::AiChannels.show(&settings), "<#10> <#20>");
        assert!(settings.ai_allowed(Id::new(20)) && !settings.ai_allowed(Id::new(30)));
        assert!(Setting::AiChannels.apply(&mut settings, "<#x>").is_err());
        assert!(Setting::AiChannels.apply(&mut settings, " ").is_err());
        let many = (1..=51).map(|id| id.to_string()).collect::<Vec<_>>().join(" ");
        assert!(Setting::AiChannels.apply(&mut settings, &many).is_err());
        assert_eq!(settings.ai_channels, [10, 20], "a refused value changes nothing");
        Setting::Ai.apply(&mut settings, "off").unwrap();
        assert!(!settings.ai_allowed(Id::new(20)));
        Setting::AiChannels.apply(&mut settings, "all").unwrap();
        assert_eq!(Setting::AiChannels.show(&settings), "all");
    }

    #[test]
    fn every_setting_shows_a_value_it_accepts() {
        let defaults = Settings::default();
        for setting in Setting::ALL {
            let mut settings = defaults.clone();
            setting.apply(&mut settings, &setting.value(&defaults)).unwrap();
            assert_eq!(settings, defaults, "{}", setting.name());
        }
    }

    #[tokio::test]
    #[ignore = "requires TEST_DATABASE_URL; creates and drops its own schema"]
    async fn settings_are_stored_per_server_and_survive_a_restart() {
        let (pool, schema) = scratch_pool().await;
        let store = Store::default();
        store.load(&pool).await.unwrap();
        let (one, two) = (Id::new(1), Id::new(2));
        let changed = store.set(&pool, one, Setting::Zalgo, "off").await.unwrap().unwrap();
        assert!(!changed.gags.zalgo);
        assert!(store.set(&pool, one, Setting::XpRate, "9000").await.unwrap().is_err());
        store.set(&pool, one, Setting::XpRate, "50").await.unwrap().unwrap();
        assert!(store.get(Some(two)).gags.zalgo, "other servers keep the defaults");

        let restarted = Store::default();
        restarted.load(&pool).await.unwrap();
        let loaded = restarted.get(Some(one));
        assert!(!loaded.gags.zalgo);
        assert_eq!(loaded.xp_rate, 50);
        assert_eq!(*restarted.get(Some(two)), Settings::default());
        assert_eq!(*restarted.get(None), Settings::default());
        drop_schema(&pool, &schema).await;
    }
}
