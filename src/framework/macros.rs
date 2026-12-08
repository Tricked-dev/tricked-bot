//! [`command!`](crate::command), which declares a command and its options.

/// Declares a slash command: a struct whose fields are its options.
///
/// The doc comment on the struct is the command's description and the one on each field the option's. A field's
/// type says what kind of option it is ([`Param`](crate::framework::Param)); an `Option` is optional. `where`
/// holds an option to [`Limits`](crate::framework::Limits). The behaviour is a separate
/// [`Command`](crate::framework::Command) implementation.
///
/// ```ignore
/// command! {
///     /// Show someone's level
///     pub struct Level as "level" {
///         /// The user to show the level of
///         user: Option<Id<UserMarker>>,
///     }
/// }
/// ```
#[macro_export]
macro_rules! command {
    (
        $(#[doc = $doc:literal])+
        $vis:vis struct $name:ident as $command:literal {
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
