//! A small slash-command framework.
//!
//! A command is a type: [`command!`] declares its options as fields, each read through [`Param`] and described to
//! Discord by an [`OptionSpec`] that is fixed at compile time. Its behaviour is an implementation of [`Command`].
//! A [`Registry`] holds every command of the bot, checks them against Discord's rules once at startup, lists them
//! for registration and answers an interaction with a [`Reply`]. Anything a user did wrong, or that failed, is
//! answered privately.
//!
//! The framework is generic over the state commands run with, so it is tested without Discord or a bot.

mod error;
mod macros;
mod param;
mod registry;
mod reply;
mod spec;

pub use error::{CommandError, ParamError};
pub use param::{Options, Param};
pub use registry::{Entry, Registry, SpecError};
pub use reply::Reply;
pub use spec::{CommandSpec, Limits, OptionSpec, doc};

use twilight_model::{
    guild::Permissions,
    id::{
        Id,
        marker::{ChannelMarker, GuildMarker, UserMarker},
    },
};

/// What a command runs with: the bot's state and where it was used.
#[derive(Debug)]
pub struct Ctx<'a, S> {
    /// The state every command shares.
    pub state: &'a S,
    /// Who used the command.
    pub author: Option<Id<UserMarker>>,
    /// The channel it was used in.
    pub channel: Option<Id<ChannelMarker>>,
    /// The guild it was used in, when it was not a DM.
    pub guild: Option<Id<GuildMarker>>,
    /// What the user may do in the channel, as Discord computed it. `None` outside a guild.
    pub permissions: Option<Permissions>,
}

impl<S> Clone for Ctx<'_, S> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<S> Copy for Ctx<'_, S> {}

impl<S> Ctx<'_, S> {
    /// Who used the command.
    ///
    /// # Errors
    ///
    /// [`CommandError::NoAuthor`] for an interaction without a user, which Discord never sends for a slash command.
    pub fn author(&self) -> Result<Id<UserMarker>, CommandError> {
        self.author.ok_or(CommandError::NoAuthor)
    }

    /// Whether the user has every one of `required` here. Administrators have them all.
    #[must_use]
    pub fn allows(&self, required: Permissions) -> bool {
        self.permissions
            .is_some_and(|granted| granted.contains(Permissions::ADMINISTRATOR) || granted.contains(required))
    }
}

/// What [`command!`] writes for a command: what Discord is told of it, and how its options are read.
pub trait Declared: Sized {
    /// The command as Discord is told of it.
    const SPEC: CommandSpec;

    /// The command's options, from what a user filled in.
    ///
    /// # Errors
    ///
    /// [`ParamError`] for an option that is missing, of the wrong kind or outside its limits.
    fn parse(options: &Options<'_>) -> Result<Self, ParamError>;
}

/// What a command does when it is used with state `S`.
pub trait Command<S>: Declared + Send {
    /// Runs the command and says what to answer.
    fn run(self, cx: Ctx<'_, S>) -> impl Future<Output = Result<Reply, CommandError>> + Send;
}
