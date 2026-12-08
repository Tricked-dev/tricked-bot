//! [`command!`](crate::command), which declares a command and its options.

/// Declares a slash command: a struct whose fields are its options.
///
/// The doc comment on the struct is the command's description and the one on each field the option's. A field's
/// type says what kind of option it is ([`Param`](crate::framework::Param)); an `Option` is optional. `where`
/// holds an option to [`Limits`](crate::framework::Limits). `requires` names the
/// [`Permissions`](twilight_model::guild::Permissions) a member needs: Discord hides the command from everyone else,
/// and the registry refuses it to them. The behaviour is a separate [`Command`](crate::framework::Command)
/// implementation.
///
/// ```ignore
/// command! {
///     /// Show someone's level
///     pub struct Level as "level" {
///         /// The user to show the level of
///         user: Option<Id<UserMarker>>,
///     }
/// }
///
/// command! {
///     /// Change the server's settings
///     pub struct Config as "config" requires MANAGE_GUILD {}
/// }
/// ```
#[macro_export]
macro_rules! command {
    (@permissions) => { None };
    (@permissions $($permission:ident)|+) => {
        Some(::twilight_model::guild::Permissions::empty()$(.union(::twilight_model::guild::Permissions::$permission))+)
    };
    (
        $(#[doc = $doc:literal])+
        $vis:vis struct $name:ident as $command:literal $(requires $($permission:ident)|+)? {
            $(
                $(#[doc = $option_doc:literal])+
                $field:ident: $type:ty $(where $limits:expr)?
            ),* $(,)?
        }
    ) => {
        $(#[doc = $doc])+
        $vis struct $name {
            $(
                $(#[doc = $option_doc])+
                pub $field: $type,
            )*
        }

        impl $crate::framework::Declared for $name {
            const SPEC: $crate::framework::CommandSpec = $crate::framework::CommandSpec {
                name: $command,
                description: $crate::framework::doc(concat!($($doc),+)),
                options: &[$(
                    $crate::framework::OptionSpec::of::<$type>(
                        stringify!($field),
                        $crate::framework::doc(concat!($($option_doc),+)),
                    )
                    $(.limits($limits))?
                ),*],
                permissions: $crate::command!(@permissions $($($permission)|+)?),
            };

            fn parse(
                #[allow(unused_variables, reason = "a command without options reads none")]
                options: &$crate::framework::Options<'_>,
            ) -> Result<Self, $crate::framework::ParamError> {
                Ok(Self {
                    $($field: options.take::<$type>(
                        Self::SPEC.option(stringify!($field)).ok_or($crate::framework::ParamError::Missing(stringify!($field)))?,
                    )?,)*
                })
            }
        }
    };
}

/// Declares an enum whose variants are the choices of a text option, each with the text Discord shows and sends.
///
/// ```ignore
/// choice! {
///     /// A primary colour
///     pub enum Colour {
///         Red = "red",
///         Blue = "blue",
///     }
/// }
/// ```
#[macro_export]
macro_rules! choice {
    (
        $(#[doc = $doc:literal])+
        $vis:vis enum $name:ident {
            $($(#[doc = $variant_doc:literal])* $variant:ident = $text:literal),+ $(,)?
        }
    ) => {
        $(#[doc = $doc])+
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
        $vis enum $name {
            $($(#[doc = $variant_doc])* $variant),+
        }

        impl $name {
            /// Every choice, in order.
            pub const ALL: &'static [Self] = &[$(Self::$variant),+];

            /// The text Discord shows and sends for it.
            #[must_use]
            pub const fn name(self) -> &'static str {
                match self {
                    $(Self::$variant => $text),+
                }
            }
        }

        impl $crate::framework::Param for $name {
            const KIND: ::twilight_model::application::command::CommandOptionType =
                ::twilight_model::application::command::CommandOptionType::String;
            const CHOICES: &'static [&'static str] = &[$($text),+];

            fn read(
                value: Option<&::twilight_model::application::interaction::application_command::CommandOptionValue>,
                name: &'static str,
            ) -> Result<Self, $crate::framework::ParamError> {
                match <String as $crate::framework::Param>::read(value, name)?.as_str() {
                    $($text => Ok(Self::$variant),)+
                    _ => Err($crate::framework::ParamError::Choice(name)),
                }
            }
        }
    };
}
