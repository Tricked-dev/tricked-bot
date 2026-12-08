# Feature inventory

Everything the bot does, taken from the 2.0 code before the rewrite. The rewrite keeps all of it; a change
in behaviour is a bug.

## Gateway

- Intents: guilds, guild members, guild messages, typing, polls, DMs, message content.
- Only the events below are deserialized; everything else is skipped by the shard.
- The cache keeps messages (with their polls and live vote counts), members and users.
- Presence: idle, "Competing in" the `STATUS` text.
- Every event is handled on its own task after the cache has seen it, in gateway order.

## Slash commands (registered in the `DISCORD` guild)

| Command | What it does |
| --- | --- |
| `/level [user]` | Level, leaderboard position, XP towards the next level and a 20-cell bar. Private "No level yet" for unknown users. |
| `/qalc expression` | Runs `qalc` with a 2 s limit and returns the result or the error. |
| `/translate from to text` | Google Translate's free endpoint; `auto` source shows "Auto Detected". |
| `/usd`, `/euro`, `/yen`, `/pln`, `/cad amount` | Converts into the other four currencies with open.er-api.com rates (refreshed every 6 h, fallback rates when down). |

Failures are answered privately with "Something went wrong: …".

## Guild messages, in order

1. `TODAY_I_CHANNEL`: messages not starting with "today i" are deleted.
2. Rate limits: 120 messages per channel per minute; 10 per user per 30 s (waits up to 5 s for the window).
   Allowed bots (`ALLOWED_BOTS`): 10 messages per 10 minutes each, servers only, never the bot itself.
3. Non-direct messages count towards the unprompted-reply gate.
4. Voice messages are transcribed (see AI) before anything reads them.
5. A newer message (or a text edit) from someone with an unfinished AI reply restarts that reply.
6. The first gag that applies:
   - Responders on whole messages (case-insensitive): `L` "+ ratio", `DN` "Digital Native", `GN` a YouTube
     link, `clown` "You are a clown", reactions for `F` 🇫, `skull` 💀, `rust` 🦀, `java` 🤮.
   - Pending quiz answers; a new quiz with 1/500 odds each (AI math question with 30 s, colour swatch with 60 s).
     Correct: 250–999 XP with carry-over. Expired math: answer shown and the starter is timed out for a minute.
   - XP: 5–19 per message plus 2–6 per attachment; a level-up is congratulated (with a ping) after 3–8 s.
   - `t!ratewaifu <text>`: a stable FNV-1a score 0–10 with a one-sentence AI explanation (fallback text).
   - `RENAME_CHANNELS`: 1/10 odds, at most every 150 s across channels, sets the channel topic to the message
     (or "No furry shit!!!!!" for uwu/owo).
   - Dad joke: "im X"/"i am X" in under four words without links → "Hi X i'm Tricked-bot".
   - A ping or reply to the bot starts an AI reply.
   - 1/75 zalgo echo, 1/500 nickname theft from a random cached member, 1/55 word shuffle.
   - `qalc …` / `calc …` prefix runs qalc.
7. A background decider check runs for memory writing and, in `DECIDER_REPLY_MODE=live`, unprompted posts.

## Other events

- DMs: 30 per user per hour (with a notice), always answered by the AI and checked for memories.
- Edits restart an unfinished reply to that message when its text changed.
- Deletes (single and bulk) cancel unfinished replies and delete the bot's finished replies to them.
- Poll votes are counted on the cached poll; an ended poll gets an AI reaction.
- Typing: 1/100 odds to post "<name> is typing" (never twice in a row for one person; the previous one is deleted).
- Messages and edits are logged with attachments and embed URLs.

## AI ("The Trickster", OpenRouter)

- Streaming replies edited every 1.5 s, one in-flight reply per author and channel, up to 2 restarts, 120 s limit,
  "AI Error" stand-ins, cancellation that deletes late posts.
- Prompt: persona, voice examples, per-user relationship/examples, recalled memories, 25 messages of context with
  reply tags, embeds, polls with votes, voice transcripts, images (up to 4, flattened to PNG via ffmpeg), time.
- Token budget per request (`OPENROUTER_MAX_REQUEST_TOKENS`, `OPENROUTER_MAX_REPLY_TOKENS`) with prompt caching.
- Hidden directives: `[gif: …]` (Klipy with `KLIPY_API_KEY`, nekos.best otherwise, `DISABLE_GIFS`),
  `[voice: …]` (TTS as native Ogg/Opus voice messages), `[predict <wait>: …]` (stored, followed up when due).
- Optional refusal rewrite (`OPENROUTER_FALLBACK_MODEL`, decider-scored).
- Memories: extracted by `OPENROUTER_MEMORY_MODEL`, embedded with `OPENROUTER_EMBEDDING_MODEL` in the
  background, recalled by embedding shortlist plus decider ranking, capped at 254 per user with archive cleanup.
- Voice: incoming voice messages (≤ 8 MiB, ≤ 2 min) transcribed once with an at-most-once DB claim.
- Timing records (`ai_timing`) per stage.

## Decider ("Jev")

- Yes/no and multiple-choice questions against `DECIDER_URL` with `JEV_API_KEY`; optional `DECIDER_RECALL_URL`.
- Durable-memory check, reply gate (threshold, follow-up threshold, message cooldown), Community Notes,
  rulings and polls with per-channel overrides and reserved cooldowns.

## Background jobs

- qalc exchange-rate refresh at startup; currency rates every 6 h.
- Memory embeddings, memory cleanup, prediction follow-ups.
- Daily profile picture at midnight UTC from a random image in `PFP_CHANNEL` (Tenor pages resolved, square
  crop, GIFs stay animated, expired attachments deleted), and on startup with `PFP_ON_STARTUP`.

## Web UI (`WEB_PORT`)

Users list, user page and profile edit, memories list/create/edit/delete, JSON and CSV export, stylesheet.

## Storage (PostgreSQL)

Tables `user`, `memory`, `memory_archive`, `math_question`, `prediction`, `voice_transcript`; idempotent
migrations run on every start (`docs/MIGRATION.md` covers the SQLite import).

## Packaging

Cargo, Nix flake (crane, ffmpeg and qalc on the wrapper's PATH), Docker (cargo-chef, Debian slim with ffmpeg and
qalc), docker-compose with PostgreSQL, GitHub Actions running fmt, clippy and tests.
