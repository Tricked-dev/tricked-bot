//! `/level`: someone's level, leaderboard position and progress.

use twilight_model::id::{Id, marker::UserMarker};

use crate::{
    command,
    db::{self, users::Ranked},
    framework::{Command, CommandError, Ctx, Reply},
    levels,
};

command! {
    /// Show someone's level
    pub struct Level as "level" {
        /// The user to show the level of
        user: Option<Id<UserMarker>>,
    }
}

impl Command for Level {
    async fn run(self, cx: Ctx<'_>) -> Result<Reply, CommandError> {
        let id = match self.user {
            Some(user) => user,
            None => cx.author()?,
        };
        let Some(Ranked { rank, level, xp, .. }) = db::users::ranked(&cx.bot.db, id.get()).await? else {
            return Ok(Reply::new("No level yet, send some messages first.").private());
        };
        let required = levels::xp_required_for_level(level);
        let bar = levels::progress_bar(xp, required);
        Ok(Reply::new(format!("Level: {level}, position: {rank}\nXP: {xp}/{required}\n{bar}")))
    }
}
