//! The `prediction` table: claims the bot made in replies, leased to whoever delivers the follow-up.

use anyhow::Result;
use deadpool_postgres::Pool;
use tokio_postgres::Row;

use super::sql_id;

/// Open predictions one person can have at a time, so the bot can't promise a channel a flood of follow-ups.
const OPEN_PER_USER: i64 = 3;

/// A prediction that came due, with how long ago it was made.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Prediction {
    pub id: i64,
    pub claim_version: i64,
    pub channel_id: i64,
    pub message_id: i64,
    pub user_id: i64,
    pub claim: String,
    pub age_secs: i64,
}

impl From<&Row> for Prediction {
    fn from(row: &Row) -> Self {
        Self {
            id: row.get(0),
            claim_version: row.get(1),
            channel_id: row.get(2),
            message_id: row.get(3),
            user_id: row.get(4),
            claim: row.get(5),
            age_secs: row.get(6),
        }
    }
}

/// Stores a prediction about `user_id` to check back on after `wait_secs`, replying to `message_id`. Returns whether
/// it was stored; it isn't once the person already has [`OPEN_PER_USER`].
pub async fn add(
    pool: &Pool,
    channel_id: u64,
    message_id: u64,
    user_id: u64,
    claim: &str,
    wait_secs: f64,
) -> Result<bool> {
    let mut client = pool.get().await?;
    let tx = client.transaction().await?;
    // The count must use a snapshot taken after earlier writers commit. A separate transaction-scoped advisory
    // lock serializes this user's writers, including writers on other bot instances. Hash collisions only queue.
    tx.query_one("SELECT pg_advisory_xact_lock(15, hashint8($1::bigint))", &[&sql_id(user_id)]).await?;
    let inserted = tx
        .execute(
            "INSERT INTO prediction (channel_id, message_id, user_id, claim, due_at)
             SELECT $1, $2, $3, $4, now() + make_interval(secs => $5)
             WHERE (SELECT count(*) FROM prediction WHERE user_id = $3) < $6",
            &[&sql_id(channel_id), &sql_id(message_id), &sql_id(user_id), &claim, &wait_secs, &OPEN_PER_USER],
        )
        .await?;
    tx.commit().await?;
    Ok(inserted == 1)
}

/// Claims due predictions for ten minutes without deleting them. Concurrent workers skip claimed rows; a crashed
/// worker's lease expires. Versions prevent an old worker from acknowledging a newer claim.
pub async fn claim_due(pool: &Pool, limit: i64) -> Result<Vec<Prediction>> {
    let rows = pool
        .get()
        .await?
        .query(
            "UPDATE prediction SET retry_at = now() + interval '10 minutes', claim_version = claim_version + 1
             WHERE id IN (
                 SELECT id FROM prediction WHERE due_at <= now() AND retry_at <= now()
                 ORDER BY due_at, id LIMIT $1 FOR UPDATE SKIP LOCKED)
             RETURNING id, claim_version, channel_id, message_id, user_id, claim,
                 extract(epoch FROM now() - made_at)::bigint AS age_secs",
            &[&limit],
        )
        .await?;
    Ok(rows.iter().map(Prediction::from).collect())
}

/// Acknowledges successful delivery, or schedules a failed attempt for the next sweep. A stale claim cannot change
/// a prediction that has already been reclaimed by another worker.
pub async fn finish(pool: &Pool, prediction: &Prediction, delivered: bool) -> Result<bool> {
    let sql = if delivered {
        "DELETE FROM prediction WHERE id = $1 AND claim_version = $2"
    } else {
        "UPDATE prediction SET retry_at = now() + interval '1 minute' WHERE id = $1 AND claim_version = $2"
    };
    Ok(pool.get().await?.execute(sql, &[&prediction.id, &prediction.claim_version]).await? == 1)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::tests::{count, drop_schema, scratch_pool};

    #[tokio::test]
    #[ignore = "requires TEST_DATABASE_URL; creates and drops its own schema"]
    async fn open_predictions_are_capped_and_claimed_when_due() {
        let (pool, schema) = scratch_pool().await;
        for claim in ["back on windows", "quits vim", "buys a mac"] {
            assert!(add(&pool, 1, 10, 1, claim, 0.0).await.unwrap());
        }
        assert!(!add(&pool, 1, 11, 1, "one too many", 0.0).await.unwrap(), "open predictions are capped");
        assert!(add(&pool, 1, 12, 2, "not due yet", 3600.0).await.unwrap());
        let mut due = claim_due(&pool, 2).await.unwrap();
        due.sort_by(|a, b| a.claim.cmp(&b.claim));
        assert_eq!(due.iter().map(|p| p.claim.as_str()).collect::<Vec<_>>(), ["back on windows", "quits vim"]);
        assert_eq!((due[0].channel_id, due[0].message_id, due[0].user_id), (1, 10, 1));
        assert_eq!(claim_due(&pool, 10).await.unwrap().len(), 1, "claimed predictions are leased");
        assert!(claim_due(&pool, 10).await.unwrap().is_empty(), "later ones wait until due");
        drop_schema(&pool, &schema).await;
    }

    #[tokio::test]
    #[ignore = "requires TEST_DATABASE_URL; creates and drops its own schema"]
    async fn claiming_predictions_retains_them_until_delivery() {
        let (pool, schema) = scratch_pool().await;
        assert!(add(&pool, 1, 10, 1, "claim", 0.0).await.unwrap());
        let due = claim_due(&pool, 1).await.unwrap();
        assert_eq!(due.len(), 1);
        assert_eq!(count(&pool, "prediction").await, 1, "a failed delivery or crash must leave it recoverable");
        assert!(claim_due(&pool, 1).await.unwrap().is_empty(), "an active lease excludes other workers");
        assert!(finish(&pool, &due[0], false).await.unwrap());
        assert!(claim_due(&pool, 1).await.unwrap().is_empty(), "failures back off before retrying");
        // Simulate lease expiration after a crash or the failure backoff without waiting on wall time.
        pool.get()
            .await
            .unwrap()
            .batch_execute("UPDATE prediction SET retry_at = now() - interval '1 second'")
            .await
            .unwrap();
        let reclaimed = claim_due(&pool, 1).await.unwrap();
        assert_eq!(reclaimed[0].id, due[0].id);
        assert!(reclaimed[0].claim_version > due[0].claim_version);
        assert!(!finish(&pool, &due[0], true).await.unwrap(), "an expired worker cannot acknowledge a new claim");
        assert!(!finish(&pool, &due[0], false).await.unwrap(), "an expired worker cannot postpone a new claim");
        assert!(finish(&pool, &reclaimed[0], true).await.unwrap());
        assert_eq!(count(&pool, "prediction").await, 0, "only successful delivery removes the row");
        drop_schema(&pool, &schema).await;
    }

    #[tokio::test]
    #[ignore = "requires TEST_DATABASE_URL; creates and drops its own schema"]
    async fn concurrent_prediction_writers_respect_the_cap() {
        let (pool, schema) = scratch_pool().await;
        for _ in 0..2 {
            assert!(add(&pool, 1, 10, 1, "existing", 0.0).await.unwrap());
        }
        pool.get()
            .await
            .unwrap()
            .batch_execute(
                "CREATE FUNCTION slow_prediction() RETURNS trigger LANGUAGE plpgsql AS $$
                 BEGIN PERFORM pg_sleep(0.2); RETURN NEW; END $$;
                 CREATE TRIGGER slow_prediction BEFORE INSERT ON prediction
                 FOR EACH ROW EXECUTE FUNCTION slow_prediction();",
            )
            .await
            .unwrap();
        let writes = (0..8).map(|_| add(&pool, 1, 10, 1, "racing", 0.0));
        let results = futures_util::future::join_all(writes).await;
        let stored = results.into_iter().filter(|result| *result.as_ref().unwrap()).count();
        assert_eq!(stored, 1, "only one concurrent writer may fill the last slot");
        drop_schema(&pool, &schema).await;
    }
}
