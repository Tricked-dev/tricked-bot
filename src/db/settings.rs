//! The `guild_settings` table: each server's `/config` settings as JSON.

use anyhow::Result;
use deadpool_postgres::Pool;
use twilight_model::id::{Id, marker::GuildMarker};

use super::sql_id;

/// Every server's stored settings, as JSON text.
pub async fn all(pool: &Pool) -> Result<Vec<(Id<GuildMarker>, String)>> {
    let rows = pool.get().await?.query("SELECT guild_id, settings::text FROM guild_settings", &[]).await?;
    rows.iter()
        .map(|row| {
            let id = Id::new_checked(row.get::<_, i64>(0).cast_unsigned())
                .ok_or_else(|| anyhow::anyhow!("guild ID 0 in guild_settings"))?;
            Ok((id, row.get(1)))
        })
        .collect()
}

/// Stores the server's settings, given as JSON text.
pub async fn save(pool: &Pool, guild: u64, settings: &str) -> Result<()> {
    pool.get()
        .await?
        .execute(
            "INSERT INTO guild_settings (guild_id, settings) VALUES ($1, $2::text::jsonb)
             ON CONFLICT (guild_id) DO UPDATE SET settings = EXCLUDED.settings, updated_at = now()",
            &[&sql_id(guild), &settings],
        )
        .await?;
    Ok(())
}
