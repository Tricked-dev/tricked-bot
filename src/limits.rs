//! Fixed-window rate limits.

use std::{
    collections::HashMap,
    hash::Hash,
    sync::Mutex,
    time::{Duration, Instant},
};

use crate::sync::lock;

/// Messages handled per allowed bot per window, so two bots can't keep each other talking.
pub const BOT_LIMIT: (Duration, u32) = (Duration::from_mins(10), 10);

/// Keys are cleared of expired windows once there are more than this many.
const PRUNE_AT: usize = 4096;

/// One key's current window: when it started, how long it lasts, and the hits in it.
#[derive(Debug, Clone, Copy)]
struct Window {
    start: Instant,
    length: Duration,
    hits: u32,
}

/// Each key may be hit `limit` times per `window`.
#[derive(Debug)]
pub struct RateLimit<K = u64> {
    window: Duration,
    limit: u32,
    windows: Mutex<HashMap<K, Window>>,
}

impl<K: Eq + Hash> RateLimit<K> {
    /// A limit of `limit` hits per `window`.
    pub fn new(window: Duration, limit: u32) -> Self {
        Self { window, limit, windows: Mutex::default() }
    }

    /// Records a hit for `key`. Returns how long until the key may be used again when it's over the limit.
    pub fn hit(&self, key: K) -> Option<Duration> {
        self.hit_within(key, self.window, self.limit)
    }

    /// The same, held to `limit` hits per `window` instead, for limits a server can change.
    pub fn hit_within(&self, key: K, window: Duration, limit: u32) -> Option<Duration> {
        let now = Instant::now();
        let mut windows = lock(&self.windows);
        if windows.len() > PRUNE_AT {
            windows.retain(|_, kept| now - kept.start < kept.length);
        }
        let current = windows.entry(key).or_insert(Window { start: now, length: window, hits: 0 });
        if now - current.start >= window {
            *current = Window { start: now, length: window, hits: 0 };
        }
        current.length = window;
        current.hits = current.hits.saturating_add(1);
        (current.hits > limit).then(|| window.saturating_sub(now - current.start))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blocks_after_the_limit_until_the_window_ends() {
        let limit = RateLimit::new(Duration::from_mins(1), 2);
        assert!(limit.hit(1).is_none());
        assert!(limit.hit(1).is_none());
        let wait = limit.hit(1).unwrap();
        assert!(wait <= Duration::from_mins(1) && wait > Duration::from_secs(59));
        assert!(limit.hit(2).is_none(), "keys are independent");

        let expired = RateLimit::new(Duration::ZERO, 1);
        assert!(expired.hit(1).is_none());
        assert!(expired.hit(1).is_none(), "a new window starts once the old one ends");

        let changed = RateLimit::new(Duration::from_mins(1), 2);
        assert!(changed.hit_within(1, Duration::from_mins(1), 1).is_none());
        assert!(changed.hit_within(1, Duration::from_mins(1), 1).is_some(), "the given limit wins");
    }

    #[test]
    fn pruning_keeps_each_window_for_its_own_length() {
        let limit = RateLimit::<(u64, u64)>::new(Duration::from_hours(1), 1);
        assert!(limit.hit((1, 7)).is_none());
        assert!(limit.hit((2, 7)).is_none(), "the same member in another server has their own window");
        for key in 0..=PRUNE_AT as u64 {
            limit.hit_within((3, key), Duration::ZERO, 1);
        }
        assert!(limit.hit((1, 7)).is_some(), "a long window outlives pruning by short ones");
        assert!(lock(&limit.windows).len() < 10, "expired short windows were pruned");
    }
}
