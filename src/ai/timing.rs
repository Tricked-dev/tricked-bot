//! Timings for the work before and during a reply, without logging prompt contents.

use std::{future::Future, time::Instant};

use twilight_model::id::{Id, marker::MessageMarker};

use super::prompt::ages::sent_ms;
use crate::time::unix_now;

pub async fn measure<T>(message_id: Id<MessageMarker>, stage: &'static str, work: impl Future<Output = T>) -> T {
    let started = Instant::now();
    let result = work.await;
    record(message_id, stage, started);
    result
}

pub fn record(message_id: Id<MessageMarker>, stage: &'static str, started: Instant) {
    let source_age_ms = unix_now().as_millis().saturating_sub(u128::from(sent_ms(message_id)));
    tracing::info!(target: "ai_timing", msg_id = %message_id, stage, latency_ms = started.elapsed().as_millis(),
        source_age_ms);
}
