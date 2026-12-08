//! The `voice_transcript` table: at-most-once speech-to-text claims and the text of every voice message.

use anyhow::Result;
use deadpool_postgres::Pool;

use super::sql_id;

/// Where a transcript stands. A claim older than three minutes that never finished counts as failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Transcript {
    /// `processing`, `ready` or `failed`.
    pub status: String,
    /// The text, empty until it is ready.
    pub text: String,
}

/// Claims a clip before STT. A previous claim, including an interrupted one, is never silently rebilled.
pub async fn claim(pool: &Pool, message: u64, attachment: u64, channel: u64, model: &str) -> Result<bool> {
    let inserted = pool
        .get()
        .await?
        .execute(
            "INSERT INTO voice_transcript (message_id, attachment_id, channel_id, model, status)
             VALUES ($1, $2, $3, $4, 'processing') ON CONFLICT (message_id) DO NOTHING",
            &[&sql_id(message), &sql_id(attachment), &sql_id(channel), &model],
        )
        .await?;
    Ok(inserted == 1)
}

/// The message's transcript, when it was ever claimed.
pub async fn get(pool: &Pool, message: u64) -> Result<Option<Transcript>> {
    let row = pool
        .get()
        .await?
        .query_opt(
            "SELECT CASE WHEN status = 'processing' AND created_at < now() - interval '180 seconds'
                 THEN 'failed' ELSE status END, transcript
             FROM voice_transcript WHERE message_id = $1",
            &[&sql_id(message)],
        )
        .await?;
    Ok(row.map(|row| Transcript { status: row.get(0), text: row.get(1) }))
}

/// Completes a claim with its transcript, or marks it failed.
pub async fn finish(pool: &Pool, message: u64, transcript: Option<&str>) -> Result<()> {
    let status = if transcript.is_some() { "ready" } else { "failed" };
    pool.get()
        .await?
        .execute(
            "UPDATE voice_transcript SET status = $2, transcript = $3 WHERE message_id = $1 AND status = 'processing'",
            &[&sql_id(message), &status, &transcript.unwrap_or_default()],
        )
        .await?;
    Ok(())
}

/// Generated speech is already known text: it must never go through STT to enter conversation context.
pub async fn save_spoken(pool: &Pool, message: u64, channel: u64, text: &str, model: &str) -> Result<()> {
    pool.get()
        .await?
        .execute(
            "INSERT INTO voice_transcript (message_id, attachment_id, channel_id, model, status, transcript)
             VALUES ($1, 0, $2, $3, 'ready', $4) ON CONFLICT (message_id) DO NOTHING",
            &[&sql_id(message), &sql_id(channel), &model, &text],
        )
        .await?;
    Ok(())
}

/// The channel's latest 100 ready transcripts, newest first, by message ID.
pub async fn of_channel(pool: &Pool, channel: u64) -> Result<Vec<(u64, String)>> {
    let rows = pool
        .get()
        .await?
        .query(
            "SELECT message_id, transcript FROM voice_transcript WHERE channel_id = $1 AND status = 'ready'
             ORDER BY message_id DESC LIMIT 100",
            &[&sql_id(channel)],
        )
        .await?;
    Ok(rows.iter().map(|row| (row.get::<_, i64>(0).cast_unsigned(), row.get(1))).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::tests::{drop_schema, schema_pool, scratch_pool};

    fn ready(text: &str) -> Transcript {
        Transcript { status: "ready".into(), text: text.into() }
    }

    #[tokio::test]
    #[ignore = "requires TEST_DATABASE_URL; creates and drops its own schema"]
    async fn voice_transcripts_claim_once_and_survive_new_connections() {
        let (pool, schema) = scratch_pool().await;
        let claims = futures_util::future::join_all((0..8).map(|_| claim(&pool, 10, 20, 30, "stt"))).await;
        assert_eq!(claims.into_iter().filter(|r| *r.as_ref().unwrap()).count(), 1);
        finish(&pool, 10, Some("hello from audio")).await.unwrap();
        let restarted = schema_pool(&std::env::var("TEST_DATABASE_URL").unwrap(), &schema);
        assert!(!claim(&restarted, 10, 20, 30, "another-model").await.unwrap());
        assert_eq!(get(&restarted, 10).await.unwrap(), Some(ready("hello from audio")));
        assert_eq!(of_channel(&restarted, 30).await.unwrap(), [(10, "hello from audio".into())]);
        assert!(claim(&pool, 11, 21, 30, "stt").await.unwrap());
        finish(&pool, 11, None).await.unwrap();
        assert!(!claim(&pool, 11, 21, 30, "stt").await.unwrap());
        assert_eq!(get(&pool, 11).await.unwrap().unwrap().status, "failed");
        assert!(claim(&pool, 12, 22, 30, "stt").await.unwrap());
        pool.get()
            .await
            .unwrap()
            .execute(
                "UPDATE voice_transcript SET created_at = now() - interval '10 minutes' WHERE message_id = 12",
                &[],
            )
            .await
            .unwrap();
        assert_eq!(get(&pool, 12).await.unwrap().unwrap().status, "failed");
        assert!(!claim(&pool, 12, 22, 30, "stt").await.unwrap());
        save_spoken(&pool, 13, 30, "known spoken words", "tts").await.unwrap();
        assert!(!claim(&pool, 13, 0, 30, "stt").await.unwrap());
        assert_eq!(get(&pool, 13).await.unwrap().unwrap().text, "known spoken words");
        drop_schema(&pool, &schema).await;
    }
}
