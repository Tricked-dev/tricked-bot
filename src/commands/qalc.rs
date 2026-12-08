//! `/qalc`: a calculation with Qalculate!.

use crate::{
    bot::Bot,
    command,
    framework::{Command, CommandError, Ctx, Reply},
    services::qalc,
};

command! {
    /// Calculate mathematical expressions using Qalculate!
    pub struct Qalc as "qalc" {
        /// Mathematical expression to calculate
        expression: String,
    }
}

impl Command<Bot> for Qalc {
    async fn run(self, _: Ctx<'_, Bot>) -> Result<Reply, CommandError> {
        Ok(Reply::new(qalc::answer(&self.expression).await))
    }
}
