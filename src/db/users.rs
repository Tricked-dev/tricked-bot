//! The `user` table: levels, XP and the profile the AI is given.

use anyhow::Result;
use deadpool_postgres::Pool;
use tokio_postgres::Row;

use super::sql_id;
use crate::levels::xp_required_for_level;

const COLUMNS: &str = "id, level, xp, name, relationship, example_input, example_output";
/// Creates user `$1` named `$2` with a blank profile.
const INSERT: &str = r#"INSERT INTO "user" (id, name, level, xp, social_credit, relationship, example_input, example_output)
    VALUES ($1, $2, 0, 0, 0, '', '', '')"#;

/// A member the bot knows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct User {
    pub id: i64,
    pub level: i32,
    pub xp: i32,
    pub name: String,
    pub relationship: String,
    pub example_input: String,
    pub example_output: String,
}

impl User {
    /// The stored name, or a placeholder for users whose name was never recorded.
    pub fn display_name(&self) -> String {
        if self.name.is_empty() { format!("User {}", self.id) } else { self.name.clone() }
    }
}

impl From<&Row> for User {
    fn from(row: &Row) -> Self {
        Self {
            id: row.get(0),
            level: row.get(1),
            xp: row.get(2),
            name: row.get(3),
            relationship: row.get(4),
            example_input: row.get(5),
            example_output: row.get(6),
        }
    }
}

/// Creates the user unless they exist, so DM authors and users intercepted by responders have a stable identity.
pub async fn ensure(pool: &Pool, id: u64, name: &str) -> Result<()> {
    pool.get().await?.execute(&format!("{INSERT} ON CONFLICT (id) DO NOTHING"), &[&sql_id(id), &name]).await?;
    Ok(())
}

/// Adds XP to a user, creating them on their first message without any XP.
///
/// Returns the new level when the gain reached the next threshold. `carry_over` keeps the surplus XP for the new
/// level instead of starting it at zero. The upsert locks the row until the transaction commits, so concurrent awards
/// queue behind each other instead of overwriting XP or levelling up twice.
pub async fn award_xp(pool: &Pool, id: u64, name: &str, gained: i32, carry_over: bool) -> Result<Option<i32>> {
    let mut client = pool.get().await?;
    let transaction = client.transaction().await?;
    let award = transaction
        .prepare_cached(&format!(
            r#"{INSERT} ON CONFLICT (id) DO UPDATE SET name = EXCLUDED.name, xp = "user".xp + $3
               RETURNING level, xp, (xmax = 0) AS inserted"#
        ))
        .await?;
    let row = transaction.query_one(&award, &[&sql_id(id), &name, &gained]).await?;
    let (level, xp, inserted): (i32, i32, bool) = (row.get(0), row.get(1), row.get(2));
    let required = xp_required_for_level(level);
    let new_level = if inserted || xp < required {
        None
    } else {
        let level_up =
            transaction.prepare_cached(r#"UPDATE "user" SET level = level + 1, xp = $2 WHERE id = $1"#).await?;
        let remaining = if carry_over { xp - required } else { 0 };
        transaction.execute(&level_up, &[&sql_id(id), &remaining]).await?;
        Some(level + 1)
    };
    transaction.commit().await?;
    Ok(new_level)
}

/// The user, when the bot knows them.
pub async fn get(pool: &Pool, id: u64) -> Result<Option<User>> {
    let client = pool.get().await?;
    let statement = client.prepare_cached(&format!(r#"SELECT {COLUMNS} FROM "user" WHERE id = $1"#)).await?;
    Ok(client.query_opt(&statement, &[&sql_id(id)]).await?.as_ref().map(User::from))
}

/// Every user, by ID.
pub async fn all(pool: &Pool) -> Result<Vec<User>> {
    let rows = pool.get().await?.query(&format!(r#"SELECT {COLUMNS} FROM "user" ORDER BY id"#), &[]).await?;
    Ok(rows.iter().map(User::from).collect())
}

/// One-based leaderboard position of someone at `level`; ties share the better rank.
pub async fn rank(pool: &Pool, level: i32) -> Result<i64> {
    let row = pool.get().await?.query_one(r#"SELECT count(*) + 1 FROM "user" WHERE level > $1"#, &[&level]).await?;
    Ok(row.get(0))
}

/// Saves the user's name and profile.
pub async fn update_profile(pool: &Pool, user: &User) -> Result<()> {
    pool.get()
        .await?
        .execute(
            r#"UPDATE "user" SET name = $1, relationship = $2, example_input = $3, example_output = $4 WHERE id = $5"#,
            &[&user.name, &user.relationship, &user.example_input, &user.example_output, &user.id],
        )
        .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::tests::{drop_schema, scratch_pool};

    #[tokio::test]
    #[ignore = "requires TEST_DATABASE_URL; creates and drops its own schema"]
    async fn xp_levels_and_ranks() {
        let (pool, schema) = scratch_pool().await;
        assert_eq!(award_xp(&pool, 1, "alice", 50, false).await.unwrap(), None, "first message only creates");
        assert_eq!(award_xp(&pool, 1, "alice", 10, false).await.unwrap(), Some(1), "level 0 needs no XP");
        assert_eq!(award_xp(&pool, 1, "alice", 25, true).await.unwrap(), Some(2));
        let alice = get(&pool, 1).await.unwrap().unwrap();
        assert_eq!((alice.level, alice.xp), (2, 5), "surplus over the 20 XP needed for level 2 carries over");

        ensure(&pool, 2, "bob").await.unwrap();
        let bob = User { relationship: "nemesis".into(), ..get(&pool, 2).await.unwrap().unwrap() };
        update_profile(&pool, &bob).await.unwrap();
        assert_eq!(get(&pool, 2).await.unwrap().unwrap().relationship, "nemesis");
        award_xp(&pool, 2, "bob", 1, false).await.unwrap();
        let racing = (0..8).map(|_| award_xp(&pool, 2, "bob", 1_000, false));
        let mut level_ups: Vec<_> =
            futures_util::future::join_all(racing).await.into_iter().filter_map(Result::unwrap).collect();
        level_ups.sort_unstable();
        let bob = get(&pool, 2).await.unwrap().unwrap();
        assert_ne!(level_ups, [] as [i32; 0]);
        assert_eq!(level_ups, (2..=bob.level).collect::<Vec<_>>(), "racing awards never skip or repeat a level");
        assert_eq!((rank(&pool, bob.level).await.unwrap(), rank(&pool, 0).await.unwrap()), (1, 3));
        assert_eq!(all(&pool).await.unwrap().len(), 2);

        ensure(&pool, 3, "carol").await.unwrap();
        assert_eq!(award_xp(&pool, 3, "carol", 0, true).await.unwrap(), Some(1));
        let racing = (0..8).map(|_| award_xp(&pool, 3, "carol", 15, true));
        for result in futures_util::future::join_all(racing).await {
            result.unwrap();
        }
        let carol = get(&pool, 3).await.unwrap().unwrap();
        let spent: i32 = (1..carol.level).map(xp_required_for_level).sum();
        assert_eq!(spent + carol.xp, 8 * 15, "racing awards with carry-over never lose XP");
        drop_schema(&pool, &schema).await;
    }
}
