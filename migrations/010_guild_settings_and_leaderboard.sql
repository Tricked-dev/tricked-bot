-- Settings changed with /config, one JSON document per server. Missing fields take their defaults.
CREATE TABLE IF NOT EXISTS guild_settings (
    guild_id   BIGINT      PRIMARY KEY,
    settings   JSONB       NOT NULL,
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

-- /leaderboard reads users in this order, a page at a time.
CREATE INDEX IF NOT EXISTS user_leaderboard ON "user" (level DESC, xp DESC, id);
