//! Fixed-window rate limits.

use std::{
    collections::HashMap,
    sync::Mutex,
    time::{Duration, Instant},
};

use crate::sync::lock;

/// Messages handled per allowed bot per window, so two bots can't keep each other talking.
pub const BOT_LIMIT: (Duration, u32) = (Duration::from_mins(10), 10);

/// Keys are cleared of expired windows once there are more than this many.
const PRUNE_AT: usize = 4096;

/// Each key may be hit `limit` times per `window`.
#[derive(Debug)]
pub struct RateLimit {
    window: Duration,
    limit: u32,
    windows: Mutex<HashMap<u64, (Instant, u32)>>,
}

impl RateLimit {
    /// A limit of `limit` hits per `window`.
    pub fn new(window: Duration, limit: u32) -> Self {
        Self { window, limit, windows: Mutex::default() }
    }

    /// Records a hit for `key`. Returns how long until the key may be used again when it's over the limit.
    pub fn hit(&self, key: u64) -> Option<Duration> {
        self.hit_within(key, self.window, self.limit)
    }

    /// The same, held to `limit` hits per `window` instead, for limits a server can change.
    pub fn hit_within(&self, key: u64, window: Duration, limit: u32) -> Option<Duration> {
        let now = Instant::now();
        let mut windows = lock(&self.windows);
        if windows.len() > PRUNE_AT {
            windows.retain(|_, (start, _)| now - *start < window);
        }
        let (start, hits) = windows.entry(key).or_insert((now, 0));
        if now - *start >= window {
            (*start, *hits) = (now, 0);
        }
        *hits = hits.saturating_add(1);
        (*hits > limit).then(|| window.saturating_sub(now - *start))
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
}
