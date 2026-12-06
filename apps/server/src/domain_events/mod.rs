//! Domain events runtime bridge for the web server.
//!
//! Receives domain events via DomainEventSink, debounces them, and triggers:
//! - Portfolio recalculation (market sync + snapshots + valuations)
//! - Asset enrichment for newly created assets
//! - Broker sync for eligible TrackingModeChanged events
//!
//! Events are debounced with a 1-second window and processed directly
//! by the queue worker to ensure proper tracking of in-progress work.

mod planner;
mod queue_worker;
mod sink;

use std::sync::atomic::{AtomicUsize, Ordering};

pub use sink::WebDomainEventSink;

/// Domain events and portfolio jobs accepted but not yet fully processed.
static PENDING_WORK: AtomicUsize = AtomicUsize::new(0);

/// True while a write is still being reflected in holdings and valuations,
/// so reads may be incomplete or stale.
pub fn rebuild_pending() -> bool {
    PENDING_WORK.load(Ordering::SeqCst) > 0
}

pub(crate) fn work_started(count: usize) {
    PENDING_WORK.fetch_add(count, Ordering::SeqCst);
}

pub(crate) fn work_done(count: usize) {
    let mut pending = PENDING_WORK.load(Ordering::SeqCst);
    while let Err(actual) = PENDING_WORK.compare_exchange(
        pending,
        pending.saturating_sub(count),
        Ordering::SeqCst,
        Ordering::SeqCst,
    ) {
        pending = actual;
    }
}
