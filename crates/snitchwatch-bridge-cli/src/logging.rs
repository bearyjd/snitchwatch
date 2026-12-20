//! The standalone CLI's subscriber. Dependency frame payloads are never logged.
use snitchwatch_bridge::log_ring::LogRing;
use tracing::{Event, Level, Subscriber};
use tracing_subscriber::{
    filter::{filter_fn, FilterExt},
    layer::{Context, SubscriberExt},
    util::SubscriberInitExt,
    EnvFilter, Layer,
};

struct RingLayer(LogRing);

impl RingLayer {
    fn new(ring: &LogRing) -> Self {
        Self(ring.clone())
    }
}

impl<S: Subscriber> Layer<S> for RingLayer {
    fn on_event(&self, event: &Event<'_>, _context: Context<'_, S>) {
        self.0.record(event);
    }
}

/// Install logging once, before starting the bridge. A separate hard cap cannot
/// be overridden by a more specific RUST_LOG directive.
pub fn init() {
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info"));
    let frame_cap = filter_fn(|metadata| {
        let frame_logger = ["tungstenite", "tokio_tungstenite"].iter().any(|target| {
            metadata
                .target()
                .strip_prefix(target)
                .is_some_and(|rest| rest.is_empty() || rest.starts_with("::"))
        });
        !frame_logger || *metadata.level() <= Level::INFO
    });
    tracing_subscriber::registry()
        .with(RingLayer::new(LogRing::global()).with_filter(filter_fn(LogRing::marked_callsite)))
        .with(tracing_subscriber::fmt::layer().with_filter(filter.and(frame_cap)))
        .init();
}

#[cfg(test)]
mod tests;
