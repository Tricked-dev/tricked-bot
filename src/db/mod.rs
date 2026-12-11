//! PostgreSQL storage: the pool, migrations, and one module of queries per table.

pub mod memories;
pub mod predictions;
pub mod quiz;
pub mod settings;
pub mod users;
pub mod voice;

use anyhow::Result;
use deadpool_postgres::{Manager, Pool};
use tokio_postgres::{Row, types::ToSql};

pub use memories::Memory;
pub use predictions::Prediction;
pub use users::User;

/// Every migration is idempotent and re-applied on startup, in order. There never was a 003.
const MIGRATIONS: [&str; 9] = [
    include_str!("../../migrations/001_init.sql"),
    include_str!("../../migrations/002_improve_types.sql"),
    include_str!("../../migrations/004_memory_archive.sql"),
    include_str!("../../migrations/005_drop_profile_evolution.sql"),
    include_str!("../../migrations/006_memory_embeddings.sql"),
    include_str!("../../migrations/007_predictions.sql"),
    include_str!("../../migrations/008_prediction_delivery.sql"),
    include_str!("../../migrations/009_voice_transcripts.sql"),
    include_str!("../../migrations/010_guild_settings_and_leaderboard.sql"),
];

/// Most connections the pool opens.
const POOL_SIZE: usize = 16;

/// A pool for `url`. Connections open lazily.
pub fn connect(url: &str) -> Result<Pool> {
    Ok(Pool::builder(Manager::new(url.parse()?, tokio_postgres::NoTls)).max_size(POOL_SIZE).build()?)
}

/// Brings the schema up to date.
pub async fn migrate(pool: &Pool) -> Result<()> {
    let client = pool.get().await?;
    for migration in MIGRATIONS {
        client.batch_execute(migration).await?;
    }
    Ok(())
}

/// A statement's parameters.
type Params<'a> = &'a [&'a (dyn ToSql + Sync)];

/// Runs `sql` on a pooled connection, prepared once per connection, and returns how many rows it changed.
async fn execute(pool: &Pool, sql: &str, params: Params<'_>) -> Result<u64> {
    let client = pool.get().await?;
    Ok(client.execute(&client.prepare_cached(sql).await?, params).await?)
}

/// The rows `sql` returns.
async fn query(pool: &Pool, sql: &str, params: Params<'_>) -> Result<Vec<Row>> {
    let client = pool.get().await?;
    Ok(client.query(&client.prepare_cached(sql).await?, params).await?)
}

/// The row `sql` returns, if any.
async fn query_opt(pool: &Pool, sql: &str, params: Params<'_>) -> Result<Option<Row>> {
    let client = pool.get().await?;
    Ok(client.query_opt(&client.prepare_cached(sql).await?, params).await?)
}

/// Discord snowflakes fit in 63 bits, so the cast is lossless.
const fn sql_id(id: u64) -> i64 {
    id.cast_signed()
}

/// A count or limit as PostgreSQL's `bigint`.
fn sql_count(count: usize) -> Result<i64> {
    Ok(i64::try_from(count)?)
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// A pool whose connections live in a fresh schema of the `TEST_DATABASE_URL` database, and that schema.
    pub async fn scratch_pool() -> (Pool, String) {
        let url = std::env::var("TEST_DATABASE_URL").expect("test database");
        let schema = format!("tricked_bot_test_{}_{}", std::process::id(), rand::random::<u32>());
        let pool = schema_pool(&url, &schema);
        pool.get().await.unwrap().batch_execute(&format!("CREATE SCHEMA {schema}")).await.unwrap();
        migrate(&pool).await.unwrap();
        (pool, schema)
    }

    /// Another pool on `schema`, as a restarted bot would have.
    pub fn schema_pool(url: &str, schema: &str) -> Pool {
        let mut config: tokio_postgres::Config = url.parse().unwrap();
        config.options(format!("-c search_path={schema}"));
        Pool::builder(Manager::new(config, tokio_postgres::NoTls)).build().unwrap()
    }

    /// Drops the schema [`scratch_pool`] made.
    pub async fn drop_schema(pool: &Pool, schema: &str) {
        pool.get().await.unwrap().batch_execute(&format!("DROP SCHEMA {schema} CASCADE")).await.unwrap();
    }

    /// How many rows `table` has.
    pub async fn count(pool: &Pool, table: &str) -> i64 {
        pool.get().await.unwrap().query_one(&format!("SELECT count(*) FROM {table}"), &[]).await.unwrap().get(0)
    }

    #[tokio::test]
    #[ignore = "requires TEST_DATABASE_URL; creates and drops its own schema"]
    async fn migrations_apply_twice() {
        let (pool, schema) = scratch_pool().await;
        migrate(&pool).await.unwrap();
        drop_schema(&pool, &schema).await;
    }
}
