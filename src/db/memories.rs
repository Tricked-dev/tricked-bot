//! The `memory` table: what the AI remembers about each user, with embeddings for recall, and its archive.

use anyhow::Result;
use deadpool_postgres::Pool;
use tokio_postgres::{Row, types::ToSql};

use super::{sql_count, sql_id};

const COLUMNS: &str = "id, user_id, key, content";

/// One remembered fact about a user.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Memory {
    pub id: i64,
    pub user_id: i64,
    pub key: String,
    pub content: String,
}

impl From<&Row> for Memory {
    fn from(row: &Row) -> Self {
        Self { id: row.get(0), user_id: row.get(1), key: row.get(2), content: row.get(3) }
    }
}

/// The user's memories, oldest first.
pub async fn of_user(pool: &Pool, user_id: u64) -> Result<Vec<Memory>> {
    let client = pool.get().await?;
    let statement =
        client.prepare_cached(&format!("SELECT {COLUMNS} FROM memory WHERE user_id = $1 ORDER BY id")).await?;
    let rows = client.query(&statement, &[&sql_id(user_id)]).await?;
    Ok(rows.iter().map(Memory::from).collect())
}

/// Every memory, by user and age.
pub async fn all(pool: &Pool) -> Result<Vec<Memory>> {
    let rows = pool.get().await?.query(&format!("SELECT {COLUMNS} FROM memory ORDER BY user_id, id"), &[]).await?;
    Ok(rows.iter().map(Memory::from).collect())
}

/// The memory with `id`.
pub async fn get(pool: &Pool, id: i64) -> Result<Option<Memory>> {
    let row = pool.get().await?.query_opt(&format!("SELECT {COLUMNS} FROM memory WHERE id = $1"), &[&id]).await?;
    Ok(row.as_ref().map(Memory::from))
}

/// Adds a memory.
pub async fn create(pool: &Pool, user_id: u64, key: &str, content: &str) -> Result<()> {
    pool.get()
        .await?
        .execute("INSERT INTO memory (user_id, key, content) VALUES ($1, $2, $3)", &[&sql_id(user_id), &key, &content])
        .await?;
    Ok(())
}

/// Stores `(key, content)` memories, replacing the content of keys the user already has.
///
/// Changed content drops the stale embedding. Identical content leaves the row untouched.
pub async fn upsert(pool: &Pool, user_id: u64, memories: &[(&str, &str)]) -> Result<()> {
    let client = pool.get().await?;
    let upsert = client
        .prepare_cached(
            "INSERT INTO memory (user_id, key, content) VALUES ($1, $2, $3)
             ON CONFLICT (user_id, key)
             DO UPDATE SET content = EXCLUDED.content, embedding = NULL, embedding_model = NULL
             WHERE memory.content IS DISTINCT FROM EXCLUDED.content",
        )
        .await?;
    for (key, content) in memories {
        client.execute(&upsert, &[&sql_id(user_id), key, content]).await?;
    }
    Ok(())
}

/// Returns the owner of the updated memory, or `None` when it doesn't exist. The memory is re-embedded later.
pub async fn update(pool: &Pool, id: i64, key: &str, content: &str) -> Result<Option<i64>> {
    let row = pool
        .get()
        .await?
        .query_opt(
            "UPDATE memory SET key = $1, content = $2, embedding = NULL, embedding_model = NULL
             WHERE id = $3 RETURNING user_id",
            &[&key, &content, &id],
        )
        .await?;
    Ok(row.map(|row| row.get(0)))
}

/// Returns the owner of the deleted memory, or `None` when it doesn't exist.
pub async fn delete(pool: &Pool, id: i64) -> Result<Option<i64>> {
    let row = pool.get().await?.query_opt("DELETE FROM memory WHERE id = $1 RETURNING user_id", &[&id]).await?;
    Ok(row.map(|row| row.get(0)))
}

/// `(memory id, embedding)` for each of the user's memories embedded by `model`.
pub async fn embeddings(pool: &Pool, user_id: u64, model: &str) -> Result<Vec<(i64, Vec<f32>)>> {
    let client = pool.get().await?;
    let statement = client
        .prepare_cached(
            "SELECT id, embedding FROM memory WHERE user_id = $1 AND embedding_model = $2 AND embedding IS NOT NULL",
        )
        .await?;
    let rows = client.query(&statement, &[&sql_id(user_id), &model]).await?;
    Ok(rows.iter().map(|row| (row.get(0), row.get(1))).collect())
}

/// Up to `limit` memories of any user that have no embedding from `model`, oldest first.
pub async fn unembedded(pool: &Pool, model: &str, limit: usize) -> Result<Vec<Memory>> {
    let rows = pool
        .get()
        .await?
        .query(
            &format!(
                "SELECT {COLUMNS} FROM memory
                 WHERE embedding IS NULL OR embedding_model IS DISTINCT FROM $1 ORDER BY id LIMIT $2"
            ),
            &[&model, &sql_count(limit)?],
        )
        .await?;
    Ok(rows.iter().map(Memory::from).collect())
}

/// Stores one embedding per memory and returns how many were stored.
///
/// Memories whose key or content changed since they were read are skipped, so their stale text is never kept.
pub async fn store_embeddings(pool: &Pool, model: &str, memories: &[Memory], embeddings: &[Vec<f32>]) -> Result<u64> {
    let client = pool.get().await?;
    let store = client
        .prepare_cached(
            "UPDATE memory SET embedding = $1, embedding_model = $2 WHERE id = $3 AND key = $4 AND content = $5",
        )
        .await?;
    let mut stored = 0;
    for (memory, embedding) in memories.iter().zip(embeddings) {
        stored += client.execute(&store, &[embedding, &model, &memory.id, &memory.key, &memory.content]).await?;
    }
    Ok(stored)
}

/// Users with more than `limit` memories.
pub async fn users_over_limit(pool: &Pool, limit: usize) -> Result<Vec<u64>> {
    let rows = pool
        .get()
        .await?
        .query("SELECT user_id FROM memory GROUP BY user_id HAVING count(*) > $1", &[&sql_count(limit)?])
        .await?;
    Ok(rows.iter().map(|row| row.get::<_, i64>(0).cast_unsigned()).collect())
}

/// Moves `memory` to the archive, but only the exact snapshot the decider reviewed, and only while its owner is
/// still over `limit`.
pub async fn archive_overflow(pool: &Pool, memory: &Memory, limit: usize) -> Result<bool> {
    let mut client = pool.get().await?;
    let tx = client.transaction().await?;
    // Held only for this short transaction, never during inference. Also coordinates web edits.
    tx.batch_execute("LOCK TABLE memory IN SHARE ROW EXCLUSIVE MODE").await?;
    let count: i64 = tx.query_one("SELECT count(*) FROM memory WHERE user_id = $1", &[&memory.user_id]).await?.get(0);
    if count <= sql_count(limit)? {
        return Ok(false);
    }
    let params: [&(dyn ToSql + Sync); 4] = [&memory.id, &memory.user_id, &memory.key, &memory.content];
    let deleted =
        tx.execute("DELETE FROM memory WHERE id = $1 AND user_id = $2 AND key = $3 AND content = $4", &params).await?;
    if deleted == 0 {
        return Ok(false);
    }
    tx.execute(
        "INSERT INTO memory_archive (memory_id, user_id, key, content, reason)
         VALUES ($1, $2, $3, $4, 'Jev overflow cleanup')",
        &params,
    )
    .await?;
    tx.commit().await?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        ai::{cleanup, memory::AuthorLocks, recall::LIMIT},
        db::{
            tests::{drop_schema, scratch_pool},
            users,
        },
    };

    #[tokio::test]
    #[ignore = "requires TEST_DATABASE_URL; creates and drops its own schema"]
    async fn memories_and_embeddings() {
        let (pool, schema) = scratch_pool().await;
        users::ensure(&pool, 1, "alice").await.unwrap();
        upsert(&pool, 1, &[("work", "builds bots")]).await.unwrap();
        upsert(&pool, 1, &[("work", "builds better bots")]).await.unwrap();
        create(&pool, 1, "food", "hates cilantro").await.unwrap();
        let memories = of_user(&pool, 1).await.unwrap();
        assert_eq!(
            memories.iter().map(|m| m.content.as_str()).collect::<Vec<_>>(),
            ["builds better bots", "hates cilantro"]
        );

        let model = "embedder";
        let pending = unembedded(&pool, model, 10).await.unwrap();
        assert_eq!(pending, memories);
        assert_eq!(store_embeddings(&pool, model, &pending, &[vec![1.0, 0.0], vec![0.0, 1.0]]).await.unwrap(), 2);
        assert_eq!(unembedded(&pool, model, 10).await.unwrap(), []);
        assert_eq!(unembedded(&pool, "other", 10).await.unwrap().len(), 2, "a new model re-embeds all");
        let embedded = embeddings(&pool, 1, model).await.unwrap();
        assert!(embedded.contains(&(memories[0].id, vec![1.0, 0.0])) && embedded.len() == 2);
        upsert(&pool, 1, &[("work", "builds better bots")]).await.unwrap();
        assert_eq!(unembedded(&pool, model, 10).await.unwrap(), [], "an identical upsert keeps the embedding");
        upsert(&pool, 1, &[("work", "builds the best bots")]).await.unwrap();
        assert_eq!(unembedded(&pool, model, 10).await.unwrap()[0].content, "builds the best bots");
        assert_eq!(embeddings(&pool, 1, model).await.unwrap().len(), 1);
        assert_eq!(store_embeddings(&pool, model, &memories[..1], &[vec![1.0, 0.0]]).await.unwrap(), 0, "stale text");

        assert_eq!(update(&pool, memories[1].id, "food", "loves cilantro").await.unwrap(), Some(1));
        assert_eq!(embeddings(&pool, 1, model).await.unwrap(), [], "an edit drops the embedding");
        assert_eq!(get(&pool, memories[1].id).await.unwrap().unwrap().content, "loves cilantro");
        assert_eq!(users_over_limit(&pool, 1).await.unwrap(), [1]);
        assert_eq!(delete(&pool, memories[1].id).await.unwrap(), Some(1));
        assert_eq!(delete(&pool, memories[1].id).await.unwrap(), None);
        assert_eq!(all(&pool).await.unwrap().len(), 1);
        drop_schema(&pool, &schema).await;
    }

    #[tokio::test]
    #[ignore = "requires TEST_DATABASE_URL; uses session-local temporary tables only"]
    async fn overflow_archive_is_recoverable_and_preserves_edits_and_cap() {
        let config = std::env::var("TEST_DATABASE_URL").expect("test database").parse().unwrap();
        let manager = deadpool_postgres::Manager::new(config, tokio_postgres::NoTls);
        let pool = Pool::builder(manager).max_size(1).build().unwrap();
        pool.get()
            .await
            .unwrap()
            .batch_execute(
                "CREATE TEMP TABLE memory (id BIGINT PRIMARY KEY, user_id BIGINT, key TEXT, content TEXT);
                 CREATE TEMP TABLE memory_archive (memory_id BIGINT, user_id BIGINT, key TEXT, content TEXT, reason TEXT);
                 INSERT INTO memory SELECT i, 1, 'key' || i, 'fact' FROM generate_series(1, 255) i;",
            )
            .await
            .unwrap();
        let memory = Memory { id: 1, user_id: 1, key: "key1".into(), content: "fact".into() };
        let stale = Memory { content: "old content".into(), ..memory.clone() };
        assert!(!archive_overflow(&pool, &stale, LIMIT).await.unwrap());
        let other = Memory { user_id: 2, ..memory.clone() };
        assert!(!archive_overflow(&pool, &other, LIMIT).await.unwrap());

        let app = axum::Router::new().route(
            "/",
            axum::routing::post(|axum::Json(body): axum::Json<serde_json::Value>| async move {
                let options = body["questions"]["selection"]["criteria"].as_object().unwrap();
                assert_eq!(options.len(), 32);
                assert!(!options.contains_key("m255"));
                let probabilities: serde_json::Map<_, _> = options
                    .keys()
                    .map(|id| (id.clone(), serde_json::json!(if id == "m1" { 1.0 } else { 0.0 })))
                    .collect();
                axum::Json(serde_json::json!({"answers": {"selection": {"probabilities": probabilities}}}))
            }),
        );
        let url = format!("http://{}", crate::testing::serve(app).await);
        let decider = crate::decider::Decider::new(reqwest::Client::new(), url, "test".into()).unwrap();
        cleanup::clean_user(&pool, &decider, &AuthorLocks::default(), 1).await.unwrap();

        let next = Memory { id: 2, user_id: 1, key: "key2".into(), content: "fact".into() };
        assert!(!archive_overflow(&pool, &next, LIMIT).await.unwrap());
        let client = pool.get().await.unwrap();
        let count: i64 = client.query_one("SELECT count(*) FROM memory", &[]).await.unwrap().get(0);
        assert_eq!(count, i64::try_from(LIMIT).unwrap());
        let content: String =
            client.query_one("SELECT content FROM memory_archive WHERE memory_id = 1", &[]).await.unwrap().get(0);
        assert_eq!(content, "fact");
    }
}
