//! The bot's slash commands, registered in the configured guild.

mod config;
mod currency;
mod leaderboard;
mod level;
mod qalc;
mod translate;

use anyhow::Result;
use twilight_model::{application::interaction::Interaction, id::Id};

use crate::{
    bot::Bot,
    framework::{Entry, Registry},
};

/// Every slash command.
pub fn registry() -> Result<Registry<Bot>> {
    let mut entries = vec![
        Entry::of::<config::Config>(),
        Entry::of::<leaderboard::Leaderboard>(),
        Entry::of::<level::Level>(),
        Entry::of::<qalc::Qalc>(),
        Entry::of::<translate::Translate>(),
    ];
    entries.extend(currency::entries());
    Ok(Registry::new(entries)?)
}

/// Registers the commands in the configured guild, replacing whatever was there.
pub async fn register(bot: &Bot) -> Result<()> {
    let commands = bot.commands.commands();
    bot.http.interaction(bot.application_id).set_guild_commands(Id::new(bot.config.discord), &commands).await?;
    Ok(())
}

/// Answers a slash command. Other interactions are ignored.
pub async fn handle(bot: &Bot, interaction: &Interaction) -> Result<()> {
    let Some(response) = bot.commands.respond(bot, interaction).await else {
        return Ok(());
    };
    bot.http.interaction(bot.application_id).create_response(interaction.id, &interaction.token, &response).await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn every_command_is_valid_for_discord() {
        let names: Vec<_> = super::registry().unwrap().commands().into_iter().map(|command| command.name).collect();
        assert_eq!(names, ["cad", "config", "euro", "leaderboard", "level", "pln", "qalc", "translate", "usd", "yen"]);
    }
}
