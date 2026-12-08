//! Reading a command's options: each field's type says what option it is and how its value is read.

use twilight_model::{
    application::{
        command::CommandOptionType,
        interaction::application_command::{CommandDataOption, CommandOptionValue},
    },
    id::{Id, marker::UserMarker},
};

use super::{OptionSpec, ParamError};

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
param!(bool, Boolean, CommandOptionValue::Boolean(value) => *value);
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

    /// The option `spec` describes, as a `T`, held to its limits.
    ///
    /// # Errors
    ///
    /// [`ParamError`] when it is missing, of another kind or outside its limits.
    pub fn take<T: Param>(&self, spec: &OptionSpec) -> Result<T, ParamError> {
        let value = self.0.iter().find(|option| option.name == spec.name).map(|option| &option.value);
        if let Some(value) = value {
            check(spec, value)?;
        }
        T::read(value, spec.name)
    }
}

/// Holds a value to the limits of its option, which Discord checks too unless its registration is out of date.
fn check(spec: &OptionSpec, value: &CommandOptionValue) -> Result<(), ParamError> {
    let limits = spec.limits;
    let number = match value {
        CommandOptionValue::Number(number) => Some(*number),
        #[expect(clippy::cast_precision_loss, reason = "limits are small numbers, exactly representable as f64")]
        CommandOptionValue::Integer(number) => Some(*number as f64),
        _ => None,
    };
    if let Some(number) = number {
        if let Some(min) = limits.min_value.filter(|min| number < *min) {
            return Err(ParamError::TooSmall(spec.name, min));
        }
        if let Some(max) = limits.max_value.filter(|max| number > *max) {
            return Err(ParamError::TooLarge(spec.name, max));
        }
    }
    if let CommandOptionValue::String(text) = value {
        if !spec.choices.is_empty() && !spec.choices.contains(&text.as_str()) {
            return Err(ParamError::Choice(spec.name));
        }
        let length = text.chars().count();
        if let Some(min) = limits.min_length.filter(|min| length < usize::from(*min)) {
            return Err(ParamError::TooShort(spec.name, min));
        }
        if let Some(max) = limits.max_length.filter(|max| length > usize::from(*max)) {
            return Err(ParamError::TooLong(spec.name, max));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::framework::Limits;

    fn given(name: &str, value: CommandOptionValue) -> CommandDataOption {
        CommandDataOption { name: name.to_owned(), value }
    }

    #[test]
    fn values_are_read_by_name_and_kind() {
        let given = [given("amount", CommandOptionValue::Number(2.5)), given("text", CommandOptionValue::Integer(3))];
        let options = Options::new(&given);
        let amount = OptionSpec::of::<f64>("amount", "");
        assert_eq!(options.take::<f64>(&amount), Ok(2.5));
        let text = OptionSpec::of::<String>("text", "");
        assert_eq!(options.take::<String>(&text), Err(ParamError::Shape("text")));
        let user = OptionSpec::of::<Id<UserMarker>>("user", "");
        assert_eq!(options.take::<Id<UserMarker>>(&user), Err(ParamError::Missing("user")));
        let optional = OptionSpec::of::<Option<Id<UserMarker>>>("user", "");
        assert_eq!(options.take::<Option<Id<UserMarker>>>(&optional), Ok(None));
    }

    #[test]
    fn limits_are_checked_again_when_read() {
        let given = [given("n", CommandOptionValue::Integer(11)), given("s", CommandOptionValue::String("héé".into()))];
        let options = Options::new(&given);
        let n = OptionSpec::of::<i64>("n", "").limits(Limits::range(1.0, 10.0));
        assert_eq!(options.take::<i64>(&n), Err(ParamError::TooLarge("n", 10.0)));
        let s = OptionSpec::of::<String>("s", "").limits(Limits::length(4, 10));
        assert_eq!(options.take::<String>(&s), Err(ParamError::TooShort("s", 4)));
        let s = OptionSpec::of::<String>("s", "").limits(Limits::length(1, 3));
        assert_eq!(options.take::<String>(&s).as_deref(), Ok("héé"), "characters, not bytes");
    }

    #[test]
    fn text_with_choices_must_be_one_of_them() {
        let given = [given("s", CommandOptionValue::String("blue".into()))];
        let options = Options::new(&given);
        let mut s = OptionSpec::of::<String>("s", "");
        s.choices = &["red", "blue"];
        assert_eq!(options.take::<String>(&s).as_deref(), Ok("blue"));
        s.choices = &["red"];
        assert_eq!(options.take::<String>(&s), Err(ParamError::Choice("s")));
    }
}
