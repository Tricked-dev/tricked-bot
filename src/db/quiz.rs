//! The `math_question` table: every math quiz question ever asked, so none is asked twice.

use anyhow::Result;
use deadpool_postgres::Pool;

/// Stores a newly generated question. Returns `false` when it was asked before.
pub async fn remember(pool: &Pool, question: &str, answer: f64) -> Result<bool> {
    let inserted = pool
        .get()
        .await?
        .execute(
            "INSERT INTO math_question (question, answer)
             SELECT $1, $2 WHERE NOT EXISTS (SELECT 1 FROM math_question WHERE question = $1)",
            &[&question, &answer],
        )
        .await?;
    Ok(inserted == 1)
}

#[cfg(test)]
mod tests {
    use crate::db::tests::{drop_schema, scratch_pool};

    #[tokio::test]
    #[ignore = "requires TEST_DATABASE_URL; creates and drops its own schema"]
    async fn questions_are_remembered_once() {
        let (pool, schema) = scratch_pool().await;
        assert!(super::remember(&pool, "1 + 1", 2.0).await.unwrap());
        assert!(!super::remember(&pool, "1 + 1", 2.0).await.unwrap());
        drop_schema(&pool, &schema).await;
    }
}
