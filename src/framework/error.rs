//! Why a command could not answer, and what its user is told.

/// Why an option could not be read. Its text is what the user is shown, privately.
#[derive(Clone, Debug, PartialEq, thiserror::Error)]
pub enum ParamError {
    /// An option that must be given was not.
    #[error("The option `{0}` is missing.")]
    Missing(&'static str),
    /// An option is not of the kind the command takes, as happens while Discord still has an older registration.
    #[error("The option `{0}` is not what this command takes.")]
    Shape(&'static str),
    /// A number below the option's minimum.
    #[error("`{0}` is at least {1}.")]
    TooSmall(&'static str, f64),
    /// A number above the option's maximum.
    #[error("`{0}` is at most {1}.")]
    TooLarge(&'static str, f64),
    /// Text shorter than the option allows.
    #[error("`{0}` has at least {1} characters.")]
    TooShort(&'static str, u16),
    /// Text that is not one of the option's choices.
    #[error("`{0}` must be one of the offered choices.")]
    Choice(&'static str),
    /// Text longer than the option allows.
    #[error("`{0}` has at most {1} characters.")]
    TooLong(&'static str, u16),
}

/// Why a command did not answer normally.
#[derive(Debug, thiserror::Error)]
pub enum CommandError {
    /// An option could not be read.
    #[error(transparent)]
    Param(#[from] ParamError),
    /// The interaction named a command the bot does not have.
    #[error("Unknown command `{0}`.")]
    Unknown(String),
    /// The interaction has no user.
    #[error("This command needs a user.")]
    NoAuthor,
    /// The user lacks the permissions the command requires.
    #[error("You don't have permission to use this command here.")]
    Forbidden,
    /// The command itself failed.
    #[error("Something went wrong: {0}")]
    Failed(#[from] anyhow::Error),
}
