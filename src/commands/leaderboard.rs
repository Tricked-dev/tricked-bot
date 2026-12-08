//! `/leaderboard`: the members with the most levels and XP, ten to a page, and where the caller stands.

use std::fmt::Write as _;

use crate::{
    bot::Bot,
    command,
    db::{self, users::Ranked},
    framework::{Command, CommandError, Ctx, Limits, Reply},
};

/// Members per page.
const PER_PAGE: i64 = 10;

command! {
    /// Show the members with the highest levels
    pub struct Leaderboard as "leaderboard" {
        /// The page to show, ten members each
        page: Option<i64> where Limits::range(1.0, 1000.0),
    }
}

impl Command<Bot> for Leaderboard {
    async fn run(self, cx: Ctx<'_, Bot>) -> Result<Reply, CommandError> {
        let page = self.page.unwrap_or(1);
        let caller = cx.author()?;
        let (ranked, own) = db::users::leaderboard(&cx.state.db, (page - 1) * PER_PAGE, PER_PAGE, caller.get()).await?;
        if ranked.is_empty() {
            return Ok(Reply::new(format!("Nobody is on page {page} yet.")).private());
        }
        let own = own.filter(|own| !ranked.iter().any(|ranked| ranked.id == own.id));
        Ok(Reply::new(render(page, &ranked, own.as_ref())))
    }
}

/// The page as a message. Names are plain text, so nobody is pinged.
fn render(page: i64, ranked: &[Ranked], own: Option<&Ranked>) -> String {
    let mut text = format!("**Leaderboard**, page {page}\n");
    for entry in ranked {
        line(&mut text, entry);
    }
    if let Some(own) = own {
        text.push_str("\nYou:\n");
        line(&mut text, own);
    }
    text
}

fn line(text: &mut String, entry: &Ranked) {
    let name = entry.display_name().replace(['*', '_', '`', '~', '|', '\\'], "");
    // Writing to a String cannot fail.
    let _ = writeln!(text, "{}. {name}: level {}, {} XP", entry.rank, entry.level, entry.xp);
}

#[cfg(test)]
mod tests {
    use twilight_model::{
        application::interaction::application_command::{CommandDataOption, CommandOptionValue},
        id::Id,
    };

    use super::*;
    use crate::{
        db::{
            tests::{drop_schema, scratch_pool},
            users::tests::add,
        },
        framework::{Options, ParamError},
        testing::bot_with,
    };

    fn ranked(rank: i64, name: &str) -> Ranked {
        Ranked { rank, id: rank, name: name.into(), level: 3, xp: 40 }
    }

    #[test]
    fn a_page_lists_its_members_and_the_caller_below_it() {
        let page = [ranked(11, "a*b"), ranked(12, "")];
        let text = render(2, &page, Some(&ranked(40, "me")));
        assert_eq!(
            text,
            "**Leaderboard**, page 2\n11. ab: level 3, 40 XP\n12. User 12: level 3, 40 XP\n\nYou:\n40. me: level 3, 40 XP\n"
        );
        assert!(!render(1, &page, None).contains("You:"));
    }

    fn cx(bot: &Bot, author: u64) -> Ctx<'_, Bot> {
        Ctx { state: bot, author: Some(Id::new(author)), channel: None, guild: Some(Id::new(1)), permissions: None }
    }

    #[tokio::test]
    async fn pages_out_of_range_are_refused_before_the_database() {
        let bot = crate::testing::test_bot();
        let given = [CommandDataOption { name: "page".into(), value: CommandOptionValue::Integer(0) }];
        let error = bot.commands.run("leaderboard", cx(&bot, 1), Options::new(&given)).await.unwrap_err();
        std::assert_matches!(error, CommandError::Param(ParamError::TooSmall("page", _)));
    }

    #[tokio::test]
    #[ignore = "requires TEST_DATABASE_URL; creates and drops its own schema"]
    async fn the_caller_is_shown_only_outside_the_page() {
        let (pool, schema) = scratch_pool().await;
        for id in 1..=25 {
            add(&pool, id, &format!("user{id}"), i32::try_from(100 - id).unwrap(), 0).await;
        }
        let bot = bot_with(pool.clone());
        let run = |author, page: Option<i64>| {
            let given: Vec<_> = page
                .map(|page| CommandDataOption { name: "page".into(), value: CommandOptionValue::Integer(page) })
                .into_iter()
                .collect();
            let bot = &bot;
            async move { bot.commands.run("leaderboard", cx(bot, author), Options::new(&given)).await.unwrap() }
        };
        let first = run(3, None).await;
        assert!(first.content.starts_with("**Leaderboard**, page 1\n1. user1: level 99, 0 XP\n"));
        assert!(first.content.contains("10. user10:") && !first.content.contains("11."));
        assert!(!first.content.contains("You:"), "the caller is already on the page");
        let with_caller = run(22, None).await;
        assert!(with_caller.content.ends_with("You:\n22. user22: level 78, 0 XP\n"));
        let third = run(22, Some(3)).await;
        assert!(third.content.contains("21. user21:") && third.content.contains("25. user25:"));
        assert!(!third.content.contains("You:"));
        assert_eq!(run(1, Some(4)).await, Reply::new("Nobody is on page 4 yet.").private());
        drop_schema(&pool, &schema).await;
    }
}
