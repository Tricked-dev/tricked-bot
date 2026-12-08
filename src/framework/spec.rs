//! What Discord is told of a command and its options, fixed at compile time.

use twilight_model::{
    application::command::{
        Command as DiscordCommand, CommandOption, CommandOptionChoice, CommandOptionChoiceValue, CommandOptionType,
        CommandOptionValue, CommandType,
    },
    guild::Permissions,
    id::Id,
};

use super::Param;

/// A doc comment as a description: without the space rustdoc keeps after `///`.
#[must_use]
pub const fn doc(text: &'static str) -> &'static str {
    text.trim_ascii()
}

/// The limits an option's value is held to, by Discord and again when it is read.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Limits {
    /// The least a number may be.
    pub min_value: Option<f64>,
    /// The most a number may be.
    pub max_value: Option<f64>,
    /// The fewest characters text may have.
    pub min_length: Option<u16>,
    /// The most characters text may have.
    pub max_length: Option<u16>,
}

impl Limits {
    /// No limits.
    pub const NONE: Self = Self { min_value: None, max_value: None, min_length: None, max_length: None };

    /// Numbers from `min` to `max`.
    #[must_use]
    pub const fn range(min: f64, max: f64) -> Self {
        Self { min_value: Some(min), max_value: Some(max), min_length: None, max_length: None }
    }

    /// Text from `min` to `max` characters long.
    #[must_use]
    pub const fn length(min: u16, max: u16) -> Self {
        Self { min_value: None, max_value: None, min_length: Some(min), max_length: Some(max) }
    }
}

/// One option of a command.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OptionSpec {
    /// The kind of value it holds.
    pub kind: CommandOptionType,
    /// Its name, as a user types it.
    pub name: &'static str,
    /// What Discord shows under it.
    pub description: &'static str,
    /// Whether it must be given.
    pub required: bool,
    /// What its value is held to.
    pub limits: Limits,
    /// The only values text may take; empty for any.
    pub choices: &'static [&'static str],
}

impl OptionSpec {
    /// The option a `T` is read from, named `name`.
    #[must_use]
    pub const fn of<T: Param>(name: &'static str, description: &'static str) -> Self {
        Self { kind: T::KIND, name, description, required: T::REQUIRED, limits: Limits::NONE, choices: T::CHOICES }
    }

    /// The same, held to `limits`.
    #[must_use]
    pub const fn limits(self, limits: Limits) -> Self {
        Self { limits, ..self }
    }

    fn discord(&self) -> CommandOption {
        // Integer options take integer bounds; the limits are small whole numbers, so the cast is exact.
        #[expect(clippy::cast_possible_truncation, reason = "integer limits are whole numbers well within i64")]
        let number = |value: Option<f64>| {
            value.map(|value| match self.kind {
                CommandOptionType::Integer => CommandOptionValue::Integer(value as i64),
                _ => CommandOptionValue::Number(value),
            })
        };
        CommandOption {
            autocomplete: None,
            channel_types: None,
            choices: (!self.choices.is_empty()).then(|| {
                self.choices
                    .iter()
                    .map(|choice| CommandOptionChoice {
                        name: (*choice).to_owned(),
                        name_localizations: None,
                        value: CommandOptionChoiceValue::String((*choice).to_owned()),
                    })
                    .collect()
            }),
            description: self.description.to_owned(),
            description_localizations: None,
            kind: self.kind,
            max_length: self.limits.max_length,
            max_value: number(self.limits.max_value),
            min_length: self.limits.min_length,
            min_value: number(self.limits.min_value),
            name: self.name.to_owned(),
            name_localizations: None,
            options: None,
            required: Some(self.required),
        }
    }
}

/// A slash command as Discord is told of it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CommandSpec {
    /// What a user types after `/`.
    pub name: &'static str,
    /// What Discord shows beside it.
    pub description: &'static str,
    /// Its options, in the order of the command's fields.
    pub options: &'static [OptionSpec],
    /// What a member needs to see and use it. Discord hides it from others, and it is checked again when used.
    pub permissions: Option<Permissions>,
}

impl CommandSpec {
    /// The option named `name`.
    #[must_use]
    pub fn option(&self, name: &str) -> Option<&'static OptionSpec> {
        self.options.iter().find(|option| option.name == name)
    }

    /// The command in the shape Discord registers. Required options come first, as Discord demands.
    #[must_use]
    pub fn discord(&self) -> DiscordCommand {
        let mut options: Vec<_> = self.options.iter().map(OptionSpec::discord).collect();
        options.sort_by_key(|option| option.required != Some(true));
        #[expect(deprecated, reason = "twilight still has the field Discord replaced with contexts")]
        DiscordCommand {
            application_id: None,
            contexts: None,
            default_member_permissions: self.permissions,
            dm_permission: None,
            description: self.description.to_owned(),
            description_localizations: None,
            guild_id: None,
            id: None,
            integration_types: None,
            kind: CommandType::ChatInput,
            name: self.name.to_owned(),
            name_localizations: None,
            nsfw: None,
            options,
            version: Id::new(1),
        }
    }
}

#[cfg(test)]
mod tests {
    use twilight_model::id::{Id, marker::UserMarker};

    use super::*;

    #[test]
    fn docs_lose_their_leading_space() {
        assert_eq!(doc(" Show someone's level"), "Show someone's level");
    }

    #[test]
    fn required_options_are_registered_first() {
        const SPEC: CommandSpec = CommandSpec {
            name: "pick",
            description: "Pick one",
            options: &[
                OptionSpec::of::<Option<Id<UserMarker>>>("who", "Someone"),
                OptionSpec::of::<f64>("amount", "How much").limits(Limits::range(1.0, 10.0)),
            ],
            permissions: Some(Permissions::MANAGE_GUILD),
        };
        let command = SPEC.discord();
        let names: Vec<_> = command.options.iter().map(|option| option.name.as_str()).collect();
        assert_eq!(names, ["amount", "who"]);
        assert_eq!(command.options[0].min_value, Some(CommandOptionValue::Number(1.0)));
        let count = OptionSpec::of::<i64>("count", "How many").limits(Limits::range(1.0, 5.0)).discord();
        assert_eq!(count.max_value, Some(CommandOptionValue::Integer(5)), "integer options take integer bounds");
        assert_eq!(command.options[1].kind, CommandOptionType::User);
        assert_eq!(command.options[1].required, Some(false));
        assert_eq!(command.default_member_permissions, Some(Permissions::MANAGE_GUILD));
    }

    #[test]
    fn choices_are_offered_to_discord() {
        let mut option = OptionSpec::of::<String>("colour", "A colour");
        assert_eq!(option.discord().choices, None);
        option.choices = &["red"];
        let choices = option.discord().choices.unwrap();
        assert_eq!(choices[0].value, CommandOptionChoiceValue::String("red".into()));
    }
}
