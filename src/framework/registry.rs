//! Every command of the bot: listed for Discord and found by name when one is used.

use std::pin::Pin;

use twilight_model::{
    application::{
        command::Command as DiscordCommand,
        interaction::{Interaction, InteractionData},
    },
    http::interaction::InteractionResponse,
};

use super::{Command, CommandError, CommandSpec, Ctx, Options, Reply};
use crate::bot::Bot;

/// A command's future, boxed so every command fits one table.
type Running<'a> = Pin<Box<dyn Future<Output = Result<Reply, CommandError>> + Send + 'a>>;

/// One command in a [`Registry`].
pub struct Entry {
    spec: &'static CommandSpec,
    run: for<'a> fn(Ctx<'a>, Options<'a>) -> Running<'a>,
}

impl Entry {
    /// The entry of command `C`.
    #[must_use]
    pub const fn of<C: Command + 'static>() -> Self {
        Self { spec: &C::SPEC, run: run::<C> }
    }
}

fn run<'a, C: Command + 'static>(cx: Ctx<'a>, options: Options<'a>) -> Running<'a> {
    Box::pin(async move {
        if C::SPEC.permissions.is_some_and(|required| !cx.allows(required)) {
            return Err(CommandError::Forbidden);
        }
        C::parse(&options)?.run(cx).await
    })
}

/// The bot's commands, sorted by name.
pub struct Registry {
    entries: Vec<Entry>,
}

impl Registry {
    /// A registry of `entries`.
    #[must_use]
    pub fn new(mut entries: Vec<Entry>) -> Self {
        entries.sort_unstable_by_key(|entry| entry.spec.name);
        Self { entries }
    }

    /// Every command, as Discord registers them.
    #[must_use]
    pub fn commands(&self) -> Vec<DiscordCommand> {
        self.entries.iter().map(|entry| entry.spec.discord()).collect()
    }

    /// The answer to `interaction` when it is a slash command, failures included; `None` for anything else.
    pub async fn respond(&self, bot: &Bot, interaction: &Interaction) -> Option<InteractionResponse> {
        let Some(InteractionData::ApplicationCommand(data)) = &interaction.data else {
            return None;
        };
        let cx = Ctx {
            bot,
            author: interaction.author_id(),
            guild: interaction.guild_id,
            permissions: interaction.member.as_ref().and_then(|member| member.permissions),
        };
        let reply = match self.run(&data.name, cx, Options::new(&data.options)).await {
            Ok(reply) => reply,
            Err(error) => {
                if let CommandError::Failed(failure) = &error {
                    tracing::warn!(command = data.name, "Slash command failed: {failure:?}");
                }
                Reply::new(error.to_string()).private()
            }
        };
        Some(reply.into_response())
    }

    /// Runs the command named `name` with `options`.
    ///
    /// # Errors
    ///
    /// [`CommandError`] for an unknown command, options that cannot be read, a user without the command's
    /// permissions, or a command that failed.
    pub async fn run(&self, name: &str, cx: Ctx<'_>, options: Options<'_>) -> Result<Reply, CommandError> {
        let at = self
            .entries
            .binary_search_by_key(&name, |entry| entry.spec.name)
            .map_err(|_| CommandError::Unknown(name.to_owned()))?;
        (self.entries[at].run)(cx, options).await
    }
}

#[cfg(test)]
#[allow(clippy::unused_async_trait_impl, reason = "test commands answer at once but must still be async")]
mod tests {
    use twilight_model::{
        application::interaction::application_command::{CommandDataOption, CommandOptionValue},
        guild::Permissions,
        id::{Id, marker::UserMarker},
    };

    use super::*;
    use crate::{
        framework::{Declared, ParamError},
        settings::Setting,
        testing::test_bot,
    };

    crate::command! {
        /// Add to a number
        struct Add as "add" {
            /// How much to add
            amount: i64,
            /// Who asked
            who: Option<Id<UserMarker>>,
        }
    }

    impl Command for Add {
        async fn run(self, cx: Ctx<'_>) -> Result<Reply, CommandError> {
            let who = self.who.map_or_else(|| cx.author(), Ok)?;
            Ok(Reply::new(format!("{who}: {}", self.amount + 1)))
        }
    }

    crate::command! {
        /// Always fails
        struct Fail as "fail" {}
    }

    impl Command for Fail {
        async fn run(self, _: Ctx<'_>) -> Result<Reply, CommandError> {
            Err(anyhow::anyhow!("broken").into())
        }
    }

    crate::command! {
        /// Reset a setting
        struct Reset as "reset" requires MANAGE_GUILD | BAN_MEMBERS {
            /// The setting to reset
            setting: Option<Setting>,
        }
    }

    impl Command for Reset {
        async fn run(self, _: Ctx<'_>) -> Result<Reply, CommandError> {
            Ok(Reply::new(self.setting.map_or("all", Setting::name)).private())
        }
    }

    fn registry() -> Registry {
        Registry::new(vec![Entry::of::<Fail>(), Entry::of::<Add>(), Entry::of::<Reset>()])
    }

    fn cx(bot: &Bot) -> Ctx<'_> {
        Ctx { bot, author: Some(Id::new(7)), guild: None, permissions: None }
    }

    fn option(name: &str, value: CommandOptionValue) -> CommandDataOption {
        CommandDataOption { name: name.into(), value }
    }

    #[tokio::test]
    async fn commands_that_require_permissions_are_refused_to_others() {
        let (registry, bot) = (registry(), test_bot());
        let required = Permissions::MANAGE_GUILD | Permissions::BAN_MEMBERS;
        assert_eq!(Reset::SPEC.permissions, Some(required));
        let given = [option("setting", CommandOptionValue::String("zalgo".into()))];
        for permissions in [None, Some(Permissions::MANAGE_GUILD), Some(Permissions::SEND_MESSAGES)] {
            let cx = Ctx { permissions, ..cx(&bot) };
            let error = registry.run("reset", cx, Options::new(&given)).await.unwrap_err();
            std::assert_matches!(error, CommandError::Forbidden);
        }
        for permissions in [required | Permissions::SEND_MESSAGES, Permissions::ADMINISTRATOR] {
            let cx = Ctx { permissions: Some(permissions), ..cx(&bot) };
            let reply = registry.run("reset", cx, Options::new(&given)).await.unwrap();
            assert_eq!(reply, Reply::new("zalgo").private());
        }
        let cx = Ctx { permissions: Some(required), ..cx(&bot) };
        let wrong = [option("setting", CommandOptionValue::String("sideways".into()))];
        let error = registry.run("reset", cx, Options::new(&wrong)).await.unwrap_err();
        std::assert_matches!(error, CommandError::Param(ParamError::Choice("setting")));
    }

    #[tokio::test]
    async fn commands_run_by_name_and_failures_become_private_text() {
        let (registry, bot) = (registry(), test_bot());
        let given = [option("amount", CommandOptionValue::Integer(2))];
        assert_eq!(registry.run("add", cx(&bot), Options::new(&given)).await.unwrap(), Reply::new("7: 3"));
        let given =
            [option("amount", CommandOptionValue::Integer(3)), option("who", CommandOptionValue::User(Id::new(9)))];
        assert_eq!(registry.run("add", cx(&bot), Options::new(&given)).await.unwrap(), Reply::new("9: 4"));
        let error = registry.run("fail", cx(&bot), Options::new(&[])).await.unwrap_err();
        assert_eq!(error.to_string(), "Something went wrong: broken");
        let error = registry.run("nope", cx(&bot), Options::new(&[])).await.unwrap_err();
        std::assert_matches!(error, CommandError::Unknown(_));
    }
}
