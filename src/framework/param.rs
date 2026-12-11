//! Reading a command's options: each field's type says what option it is and how its value is read.

use twilight_model::{
    application::{
        command::CommandOptionType,
        interaction::application_command::{CommandDataOption, CommandOptionValue},
    },
    id::{Id, marker::UserMarker},
};

use super::ParamError;

/// A value a command takes from one of its options.
pub trait Param: Sized {
    /// The kind of option it is read from.
    const KIND: CommandOptionType;
    /// Whether the option must be given.
    const REQUIRED: bool = true;
    /// The only values a text option may take, offered by Discord as a list. Empty for any value.
    const CHOICES: &'static [&'static str] = &[];

    /// The value, from what the user gave for the option named `name`: `None` when it was left out.
    ///
    /// # Errors
    ///
    /// [`ParamError::Missing`] for a required option that was left out and [`ParamError::Shape`] for a value of
    /// another kind.
    fn read(value: Option<&CommandOptionValue>, name: &'static str) -> Result<Self, ParamError>;
}

impl<T: Param> Param for Option<T> {
    const KIND: CommandOptionType = T::KIND;
    const REQUIRED: bool = false;
    const CHOICES: &'static [&'static str] = T::CHOICES;

    fn read(value: Option<&CommandOptionValue>, name: &'static str) -> Result<Self, ParamError> {
        value.map(|value| T::read(Some(value), name)).transpose()
    }
}

/// Implements [`Param`] for a type read from one variant of [`CommandOptionValue`].
macro_rules! param {
    ($type:ty, $kind:ident, $value:pat => $read:expr) => {
        impl Param for $type {
            const KIND: CommandOptionType = CommandOptionType::$kind;

            fn read(value: Option<&CommandOptionValue>, name: &'static str) -> Result<Self, ParamError> {
                match value {
                    Some($value) => Ok($read),
                    Some(_) => Err(ParamError::Shape(name)),
                    None => Err(ParamError::Missing(name)),
                }
            }
        }
    };
}

param!(String, String, CommandOptionValue::String(text) => text.clone());
param!(i64, Integer, CommandOptionValue::Integer(number) => *number);
param!(f64, Number, CommandOptionValue::Number(number) => *number);
param!(Id<UserMarker>, User, CommandOptionValue::User(id) => *id);

/// The options a user filled in for a command.
#[derive(Clone, Copy, Debug)]
pub struct Options<'a>(&'a [CommandDataOption]);

impl<'a> Options<'a> {
    /// Options as Discord sent them.
    #[must_use]
    pub const fn new(given: &'a [CommandDataOption]) -> Self {
        Self(given)
    }

    /// The option named `name`, as a `T`. Discord holds it to its limits and choices.
    ///
    /// # Errors
    ///
    /// [`ParamError`] when it is missing or of another kind.
    pub fn take<T: Param>(&self, name: &'static str) -> Result<T, ParamError> {
        T::read(self.0.iter().find(|option| option.name == name).map(|option| &option.value), name)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn given(name: &str, value: CommandOptionValue) -> CommandDataOption {
        CommandDataOption { name: name.to_owned(), value }
    }

    #[test]
    fn values_are_read_by_name_and_kind() {
        let given = [given("amount", CommandOptionValue::Number(2.5)), given("text", CommandOptionValue::Integer(3))];
        let options = Options::new(&given);
        assert_eq!(options.take::<f64>("amount"), Ok(2.5));
        assert_eq!(options.take::<String>("text"), Err(ParamError::Shape("text")));
        assert_eq!(options.take::<Id<UserMarker>>("user"), Err(ParamError::Missing("user")));
        assert_eq!(options.take::<Option<Id<UserMarker>>>("user"), Ok(None));
    }
}
