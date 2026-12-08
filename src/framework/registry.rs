//! Every command of the bot: checked once, listed for Discord and found by name when one is used.

use std::{collections::HashSet, pin::Pin};

use twilight_model::{
    application::{
        command::Command as DiscordCommand,
        interaction::{Interaction, InteractionData},
    },
    http::interaction::InteractionResponse,
};

use super::{Command, CommandError, CommandSpec, Ctx, Options, Reply};

/// A command's future, boxed so every command fits one table.
type Running<'a> = Pin<Box<dyn Future<Output = Result<Reply, CommandError>> + Send + 'a>>;

/// One command in a [`Registry`].
pub struct Entry<S> {
    spec: &'static CommandSpec,
    run: for<'a> fn(Ctx<'a, S>, Options<'a>) -> Running<'a>,
}

impl<S: Sync> Entry<S> {
    /// The entry of command `C`.
    #[must_use]
    pub const fn of<C: Command<S> + 'static>() -> Self {
        Self { spec: &C::SPEC, run: run::<S, C> }
    }
}

fn run<'a, S: Sync, C: Command<S> + 'static>(cx: Ctx<'a, S>, options: Options<'a>) -> Running<'a> {
    Box::pin(async move {
        if C::SPEC.permissions.is_some_and(|required| !cx.allows(required)) {
            return Err(CommandError::Forbidden);
        }
        C::parse(&options)?.run(cx).await
    })
}

/// Why a command cannot be registered as written: what Discord would refuse.
#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub enum SpecError {
    /// Two commands, or two options of one command, share a name.
    #[error("`{0}` is used twice")]
    Duplicate(String),
    /// A name that is not 1 to 32 lower-case letters, digits, `-` or `_`.
    #[error("`{0}` is not a valid name")]
    Name(String),
    /// A description that is not 1 to 100 characters.
    #[error("`{0}` needs a description of 1 to 100 characters")]
    Description(String),
    /// More than 25 options, or more than 25 choices for one.
    #[error("`{0}` has more than 25 options or choices")]
    TooManyOptions(String),
}

/// The bot's commands, sorted by name.
pub struct Registry<S> {
    entries: Vec<Entry<S>>,
}

impl<S: Sync> Registry<S> {
    /// A registry of `entries`.
    ///
    /// # Errors
    ///
    /// [`SpecError`] for a command Discord would refuse.
    pub fn new(mut entries: Vec<Entry<S>>) -> Result<Self, SpecError> {
        entries.sort_unstable_by_key(|entry| entry.spec.name);
        let mut names = HashSet::new();
        for spec in entries.iter().map(|entry| entry.spec) {
            validate(spec)?;
            if !names.insert(spec.name) {
                return Err(SpecError::Duplicate(spec.name.to_owned()));
            }
        }
        Ok(Self { entries })
    }

    /// Every command, as Discord registers them.
    #[must_use]
    pub fn commands(&self) -> Vec<DiscordCommand> {
        self.entries.iter().map(|entry| entry.spec.discord()).collect()
    }

    /// The answer to `interaction` when it is a slash command, failures included; `None` for anything else.
    pub async fn respond(&self, state: &S, interaction: &Interaction) -> Option<InteractionResponse> {
        let Some(InteractionData::ApplicationCommand(data)) = &interaction.data else {
            return None;
        };
        let cx = Ctx {
            state,
            author: interaction.author_id(),
            channel: interaction.channel.as_ref().map(|channel| channel.id),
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
    pub async fn run(&self, name: &str, cx: Ctx<'_, S>, options: Options<'_>) -> Result<Reply, CommandError> {
        let at = self
            .entries
            .binary_search_by_key(&name, |entry| entry.spec.name)
            .map_err(|_| CommandError::Unknown(name.to_owned()))?;
        (self.entries[at].run)(cx, options).await
    }
}

fn validate(spec: &CommandSpec) -> Result<(), SpecError> {
    let name_ok = |name: &str| {
        (1..=32).contains(&name.len())
            && name.bytes().all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || b"-_".contains(&byte))
    };
    let description_ok = |text: &str| (1..=100).contains(&text.chars().count());
    if !name_ok(spec.name) {
        return Err(SpecError::Name(spec.name.to_owned()));
    }
    if !description_ok(spec.description) {
        return Err(SpecError::Description(spec.name.to_owned()));
    }
    if spec.options.len() > 25 {
        return Err(SpecError::TooManyOptions(spec.name.to_owned()));
    }
    let mut names = HashSet::new();
    for option in spec.options {
        let path = || format!("{} {}", spec.name, option.name);
        if !name_ok(option.name) {
            return Err(SpecError::Name(path()));
        }
        if !description_ok(option.description) {
            return Err(SpecError::Description(path()));
        }
        if !names.insert(option.name) {
            return Err(SpecError::Duplicate(path()));
        }
        if option.choices.len() > 25 {
            return Err(SpecError::TooManyOptions(path()));
        }
        if !option.choices.iter().all(|choice| description_ok(choice)) {
            return Err(SpecError::Description(path()));
        }
    }
    Ok(())
}

#[cfg(test)]
#[allow(clippy::unused_async_trait_impl, reason = "test commands answer at once but must still be async")]
mod tests {
    use twilight_model::{
        application::interaction::application_command::{CommandDataOption, CommandOptionValue},
        id::{Id, marker::UserMarker},
    };

    use super::*;
    use crate::framework::{Declared, Limits, ParamError};

    /// Counts how often commands ran.
    #[derive(Default)]
    struct Counter(std::sync::atomic::AtomicU32);

    crate::command! {
        /// Add to the counter
        struct Add as "add" {
            /// How much to add
            amount: i64 where Limits::range(1.0, 5.0),
            /// Who asked
            who: Option<Id<UserMarker>>,
        }
    }

    impl Command<Counter> for Add {
        async fn run(self, cx: Ctx<'_, Counter>) -> Result<Reply, CommandError> {
            let amount = u32::try_from(self.amount).map_err(anyhow::Error::from)?;
            let total = cx.state.0.fetch_add(amount, std::sync::atomic::Ordering::Relaxed) + amount;
            let who = self.who.map_or_else(|| cx.author().map(|id| id.to_string()), |id| Ok(id.to_string()))?;
            Ok(Reply::new(format!("{who}: {total}")))
        }
    }

    crate::command! {
        /// Always fails
        struct Fail as "fail" {}
    }

    impl Command<Counter> for Fail {
        async fn run(self, _: Ctx<'_, Counter>) -> Result<Reply, CommandError> {
            Err(anyhow::anyhow!("broken").into())
        }
    }

    crate::choice! {
        /// Which way to count
        enum Direction {
            /// Upwards
            Up = "up",
            Down = "down",
        }
    }

    crate::command! {
        /// Reset the counter
        struct Reset as "reset" requires MANAGE_GUILD | BAN_MEMBERS {
            /// Which way the next count goes
            direction: Option<Direction>,
        }
    }

    impl Command<Counter> for Reset {
        async fn run(self, cx: Ctx<'_, Counter>) -> Result<Reply, CommandError> {
            cx.state.0.store(0, std::sync::atomic::Ordering::Relaxed);
            Ok(Reply::new(self.direction.map_or("reset", Direction::name)).private())
        }
    }

    fn registry() -> Registry<Counter> {
        Registry::new(vec![Entry::of::<Fail>(), Entry::of::<Add>(), Entry::of::<Reset>()]).unwrap()
    }

    fn cx(state: &Counter) -> Ctx<'_, Counter> {
        Ctx { state, author: Some(Id::new(7)), channel: None, guild: None, permissions: None }
    }

    fn option(name: &str, value: CommandOptionValue) -> CommandDataOption {
        CommandDataOption { name: name.into(), value }
    }

    #[test]
    fn the_macro_describes_fields_as_options() {
        assert_eq!(Add::SPEC.name, "add");
        assert_eq!(Add::SPEC.description, "Add to the counter");
        let names: Vec<_> = Add::SPEC.options.iter().map(|option| (option.name, option.required)).collect();
        assert_eq!(names, [("amount", true), ("who", false)]);
        assert_eq!(Add::SPEC.options[0].description, "How much to add");
        assert_eq!(Fail::SPEC.options.len(), 0);
        let commands: Vec<_> = registry().commands().into_iter().map(|command| command.name).collect();
        assert_eq!(commands, ["add", "fail", "reset"]);
        assert_eq!(Reset::SPEC.options[0].choices, ["up", "down"]);
        assert_eq!(Direction::ALL, [Direction::Up, Direction::Down]);
    }

    #[tokio::test]
    async fn commands_that_require_permissions_are_refused_to_others() {
        use twilight_model::guild::Permissions;

        let registry = registry();
        let state = Counter::default();
        let required = Permissions::MANAGE_GUILD | Permissions::BAN_MEMBERS;
        assert_eq!(Reset::SPEC.permissions, Some(required));
        let given = [option("direction", CommandOptionValue::String("down".into()))];
        for permissions in [None, Some(Permissions::MANAGE_GUILD), Some(Permissions::SEND_MESSAGES)] {
            let cx = Ctx { permissions, ..cx(&state) };
            let error = registry.run("reset", cx, Options::new(&given)).await.unwrap_err();
            std::assert_matches!(error, CommandError::Forbidden);
        }
        for permissions in [required | Permissions::SEND_MESSAGES, Permissions::ADMINISTRATOR] {
            let cx = Ctx { permissions: Some(permissions), ..cx(&state) };
            let reply = registry.run("reset", cx, Options::new(&given)).await.unwrap();
            assert_eq!(reply, Reply::new("down").private());
        }
        let cx = Ctx { permissions: Some(required), ..cx(&state) };
        let wrong = [option("direction", CommandOptionValue::String("sideways".into()))];
        let error = registry.run("reset", cx, Options::new(&wrong)).await.unwrap_err();
        std::assert_matches!(error, CommandError::Param(ParamError::Choice("direction")));
    }

    #[tokio::test]
    async fn commands_run_by_name_and_failures_become_private_text() {
        let registry = registry();
        let state = Counter::default();
        let given = [option("amount", CommandOptionValue::Integer(2))];
        assert_eq!(registry.run("add", cx(&state), Options::new(&given)).await.unwrap(), Reply::new("7: 2"));
        let given =
            [option("amount", CommandOptionValue::Integer(3)), option("who", CommandOptionValue::User(Id::new(9)))];
        assert_eq!(registry.run("add", cx(&state), Options::new(&given)).await.unwrap(), Reply::new("9: 5"));

        let too_many = [option("amount", CommandOptionValue::Integer(6))];
        let error = registry.run("add", cx(&state), Options::new(&too_many)).await.unwrap_err();
        std::assert_matches!(error, CommandError::Param(ParamError::TooLarge("amount", _)));
        assert_eq!(error.to_string(), "`amount` is at most 5.");
        let error = registry.run("fail", cx(&state), Options::new(&[])).await.unwrap_err();
        assert_eq!(error.to_string(), "Something went wrong: broken");
        let error = registry.run("nope", cx(&state), Options::new(&[])).await.unwrap_err();
        std::assert_matches!(error, CommandError::Unknown(_));
    }

    #[test]
    fn commands_discord_would_refuse_are_refused_at_startup() {
        const BAD_NAME: CommandSpec = CommandSpec { name: "Add", description: "x", options: &[], permissions: None };
        const NO_DESCRIPTION: CommandSpec =
            CommandSpec { name: "add", description: "", options: &[], permissions: None };
        assert_eq!(validate(&BAD_NAME), Err(SpecError::Name("Add".into())));
        assert_eq!(validate(&NO_DESCRIPTION), Err(SpecError::Description("add".into())));
        let twice = Registry::<Counter>::new(vec![Entry::of::<Add>(), Entry::of::<Add>()]);
        assert_eq!(twice.err(), Some(SpecError::Duplicate("add".into())));
    }
}
