//! Why a command could not answer, and what its user is told.

/// Why an option could not be read. Its text is what the user is shown, privately.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ParamError {
    #[error("The option `{0}` is missing.")]
    Missing(&'static str),
    /// As happens while Discord still has an older registration.
    #[error("The option `{0}` is not what this command takes.")]
    Shape(&'static str),
    #[error("`{0}` must be one of the offered choices.")]
    Choice(&'static str),
}

/// Why a command did not answer normally.
#[derive(Debug, thiserror::Error)]
pub enum CommandError {
    #[error(transparent)]
    Param(#[from] ParamError),
    #[error("Unknown command `{0}`.")]
    Unknown(String),
    /// The interaction has no user, which Discord never sends for a slash command.
    #[error("This command needs a user.")]
    NoAuthor,
    #[error("You don't have permission to use this command here.")]
    Forbidden,
    #[error("Something went wrong: {0}")]
    Failed(#[from] anyhow::Error),
}
