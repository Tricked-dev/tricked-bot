//! `/level`: someone's level, leaderboard position and progress.

use twilight_model::id::{Id, marker::UserMarker};

use crate::{
    bot::Bot,
    command, db,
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

impl Command<Bot> for Level {
    async fn run(self, cx: Ctx<'_, Bot>) -> Result<Reply, CommandError> {
        let id = match self.user {
            Some(user) => user,
            None => cx.author()?,
        };
        let db = &cx.state.db;
        let Some(user) = db::users::get(db, id.get()).await? else {
            return Ok(Reply::new("No level yet, send some messages first.").private());
        };
        // The user was just read, so only a concurrent delete leaves them without a rank.
        let Some(rank) = db::users::rank(db, id.get()).await? else {
            return Ok(Reply::new("No level yet, send some messages first.").private());
        };
        Ok(Reply::new(card(user.level, user.xp, rank)))
    }
}

fn card(level: i32, xp: i32, rank: i64) -> String {
    let required = levels::xp_required_for_level(level);
    let bar = levels::progress_bar(xp, required);
    format!("Level: {level}, position: {rank}\nXP: {xp}/{required}\n{bar}")
}
