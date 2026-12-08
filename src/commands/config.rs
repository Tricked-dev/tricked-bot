//! `/config`: the server's settings, shown to and changed by members who can manage the server.

use std::fmt::Write as _;

use crate::{
    bot::Bot,
    command,
    framework::{Command, CommandError, Ctx, Limits, Reply},
    settings::{Setting, Settings},
};

command! {
    /// Show or change this server's settings
    pub struct Config as "config" requires MANAGE_GUILD {
        /// The setting to show or change; leave out to list them all
        setting: Option<Setting>,
        /// The new value, or `default`; leave out to show the setting
        value: Option<String> where Limits::length(1, 1000),
    }
}

impl Command<Bot> for Config {
    async fn run(self, cx: Ctx<'_, Bot>) -> Result<Reply, CommandError> {
        let Some(guild) = cx.guild else {
            return Ok(Reply::new("Settings belong to a server; use this command in one.").private());
        };
        let settings = &cx.state.settings;
        let reply = match (self.setting, self.value) {
            (None, None) => list(&settings.get(Some(guild))),
            (None, Some(_)) => "Pick the setting to change.".to_owned(),
            (Some(setting), None) => describe(setting, &settings.get(Some(guild))),
            (Some(setting), Some(value)) => match settings.set(&cx.state.db, guild, setting, &value).await? {
                Ok(changed) => format!("Changed. {}", describe(setting, &changed)),
                Err(reason) => format!("{reason}\n`{}` takes {}.", setting.name(), setting.help()),
            },
        };
        Ok(Reply::new(reply).private())
    }
}

/// Every setting and its value.
fn list(settings: &Settings) -> String {
    let mut text = "**Settings for this server**\n".to_owned();
    for setting in Setting::ALL {
        // Writing to a String cannot fail.
        let _ = writeln!(text, "`{}`: {}", setting.name(), setting.show(settings));
    }
    text.push_str("Change one with `/config setting value`; `default` restores its default.");
    text
}

/// One setting, its value and what it takes.
fn describe(setting: Setting, settings: &Settings) -> String {
    format!("`{}` is {}. It takes {}.", setting.name(), setting.show(settings), setting.help())
}

#[cfg(test)]
mod tests {
    use twilight_model::{
        application::interaction::application_command::{CommandDataOption, CommandOptionValue},
        guild::Permissions,
        id::Id,
    };

    use super::*;
    use crate::{
        db::tests::{drop_schema, scratch_pool},
        framework::{Declared, Options},
        testing::{bot_with, test_bot},
    };

    fn cx(bot: &Bot, permissions: Option<Permissions>) -> Ctx<'_, Bot> {
        Ctx { state: bot, author: Some(Id::new(2)), channel: Some(Id::new(3)), guild: Some(Id::new(1)), permissions }
    }

    fn given(setting: &str, value: Option<&str>) -> Vec<CommandDataOption> {
        let mut given =
            vec![CommandDataOption { name: "setting".into(), value: CommandOptionValue::String(setting.into()) }];
        given.extend(
            value.map(|value| CommandDataOption {
                name: "value".into(),
                value: CommandOptionValue::String(value.into()),
            }),
        );
        given
    }

    #[test]
    fn discord_hides_it_from_members_who_cannot_manage_the_server() {
        let command = Config::SPEC.discord();
        assert_eq!(command.default_member_permissions, Some(Permissions::MANAGE_GUILD));
        assert_eq!(command.options[0].choices.as_ref().map(Vec::len), Some(Setting::ALL.len()));
    }

    #[tokio::test]
    async fn only_managers_may_see_or_change_settings() {
        let bot = test_bot();
        let change = given("zalgo", Some("off"));
        for permissions in [None, Some(Permissions::SEND_MESSAGES | Permissions::MANAGE_MESSAGES)] {
            let error = bot.commands.run("config", cx(&bot, permissions), Options::new(&change)).await.unwrap_err();
            std::assert_matches!(error, CommandError::Forbidden);
        }
        assert!(bot.settings.get(Some(Id::new(1))).gags.zalgo, "nothing changed");
        let listed = bot.commands.run("config", cx(&bot, Some(Permissions::MANAGE_GUILD)), Options::new(&[])).await;
        let listed = listed.unwrap();
        assert!(listed.private && listed.content.contains("`user-limit`: 10/30 (10 messages per 30 s)"));
        let show = given("ai", None);
        let shown = bot.commands.run("config", cx(&bot, Some(Permissions::ADMINISTRATOR)), Options::new(&show)).await;
        assert_eq!(shown.unwrap().content, "`ai` is on. It takes `on` or `off`.");
    }

    #[tokio::test]
    async fn invalid_values_are_explained_without_storing_anything() {
        let bot = test_bot();
        let cx = cx(&bot, Some(Permissions::MANAGE_GUILD));
        let reply = bot.commands.run("config", cx, Options::new(&given("xp-rate", Some("lots")))).await.unwrap();
        assert_eq!(
            reply.content,
            "`lots` is not a percentage.\n`xp-rate` takes percent of the usual XP per message, 0 to 1000."
        );
        assert!(reply.private);
    }

    #[tokio::test]
    #[ignore = "requires TEST_DATABASE_URL; creates and drops its own schema"]
    async fn changes_apply_at_once_and_are_stored() {
        let (pool, schema) = scratch_pool().await;
        let bot = bot_with(pool.clone());
        let cx = cx(&bot, Some(Permissions::MANAGE_GUILD));
        let reply = bot.commands.run("config", cx, Options::new(&given("ai-channels", Some("<#3> <#4>")))).await;
        assert!(reply.unwrap().content.starts_with("Changed. `ai-channels` is <#3> <#4>."));
        let reply = bot.commands.run("config", cx, Options::new(&given("user-limit", Some("3/10")))).await.unwrap();
        assert!(reply.content.starts_with("Changed."));
        let settings = bot.settings.get(Some(Id::new(1)));
        assert!(settings.ai_allowed(Id::new(4)) && !settings.ai_allowed(Id::new(5)));
        assert_eq!(settings.user_limit.count, 3);

        let restarted = bot_with(pool.clone());
        restarted.settings.load(&pool).await.unwrap();
        assert_eq!(restarted.settings.get(Some(Id::new(1))), settings);
        drop_schema(&pool, &schema).await;
    }
}
