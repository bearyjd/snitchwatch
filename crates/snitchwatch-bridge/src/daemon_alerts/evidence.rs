//! Optional evidence from a trusted system daemon. The opaque instance is only
//! for attribution across connections, never authorization or serialization.
use super::{DaemonAlertStore, GenericTopic, StoredAlert, FALLBACK_SUBSCRIBE_GRACE};
use crate::ws_messages::ListFailures;
use std::time::Instant;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Instance(pub(crate) [u8; 32]);

#[derive(Clone, Copy)]
pub(crate) struct ListSample {
    pub sequence: u64,
    pub failures: ListFailures,
}

#[derive(Default)]
pub(super) struct Evidence {
    active: Option<Instance>,
    fallback_source: Option<Instance>,
    // The new daemon's startup alert can beat its Subscribe. Never let an
    // unconfirmed process evict evidence from the current one.
    pending: std::collections::VecDeque<(Instance, StoredAlert)>,
    subscribed_at: Option<Instant>,
    lists: Option<ListSample>,
}

impl Evidence {
    pub(super) fn accept(
        &mut self,
        source: Option<Instance>,
        stream_owner: Option<Instance>,
        alert: &StoredAlert,
    ) -> bool {
        match source {
            Some(id) if self.active != Some(id) || stream_owner != Some(id) => {
                self.park(id, alert.clone());
                return false;
            }
            None if self.active.is_some() || stream_owner.is_some() => return false,
            _ => {}
        }
        self.fallback_source = source;
        true
    }

    fn park(&mut self, id: Instance, alert: StoredAlert) {
        // A newer report may already be parked while stream selection catches up.
        if let Some(pos) = self.pending.iter().position(|(key, _)| *key == id) {
            if self.pending[pos].1.recorded_at >= alert.recorded_at {
                return;
            }
            self.pending.remove(pos);
        }
        if self.pending.len() >= 4 {
            self.pending.pop_front();
        }
        self.pending.push_back((id, alert));
    }

    fn hide_fallback(
        &mut self,
        topics: &mut std::collections::HashMap<GenericTopic, StoredAlert>,
    ) -> bool {
        let source = self.fallback_source.take();
        let Some(alert) = topics.remove(&GenericTopic::MonitorFallback) else {
            return false;
        };
        if let Some(id) = source {
            self.park(id, alert);
        }
        true
    }

    pub(super) fn clear_pending(&mut self) {
        self.pending.clear();
        self.fallback_source = None;
    }

    pub(super) fn outage(
        &mut self,
        sampled_at: Instant,
        topics: &mut std::collections::HashMap<GenericTopic, StoredAlert>,
    ) -> bool {
        if self.subscribed_at.is_some_and(|t| t > sampled_at) {
            return false;
        }
        self.active = None;
        self.lists = None;
        topics
            .get(&GenericTopic::MonitorFallback)
            .is_some_and(|alert| alert.recorded_at <= sampled_at)
            && self.hide_fallback(topics)
    }

    fn failures(&self) -> Option<ListFailures> {
        self.lists
            .map(|s| s.failures)
            .filter(|f| f.budget != 0 || f.other != 0)
    }
}

impl DaemonAlertStore {
    pub(crate) fn subscribed(&self, source: Option<Instance>, now: Instant) -> bool {
        let mut state = self.evidence.lock().unwrap_or_else(|e| e.into_inner());
        state.subscribed_at = Some(now);
        let mut changed = false;
        if state.active != source {
            changed = state.failures().is_some();
            state.lists = None;
            state.active = source;
        }
        let mut topics = self
            .generic_by_topic
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let key = GenericTopic::MonitorFallback;
        let incoming = state
            .pending
            .iter()
            .position(|(id, _)| Some(*id) == source)
            .and_then(|pos| state.pending.remove(pos));
        if topics.get(&key).is_some_and(|alert| {
            source != state.fallback_source
                || (source.is_none()
                    && now.saturating_duration_since(alert.recorded_at) > FALLBACK_SUBSCRIBE_GRACE)
        }) {
            // Tagged daemons can have overlapping streams. If the current
            // stream is replaced, its process may own the stream again.
            changed |= state.hide_fallback(&mut topics);
        }
        if let Some((id, alert)) = incoming {
            if topics
                .get(&key)
                .is_none_or(|visible| visible.recorded_at < alert.recorded_at)
            {
                state.fallback_source = Some(id);
                topics.insert(key, alert);
                changed = true;
            }
        }
        changed
    }

    pub(crate) fn list_failures(&self) -> Option<ListFailures> {
        self.evidence
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .failures()
    }

    /// Only the current daemon can publish a newer observation. A heartbeat
    /// without evidence never implies a successful load.
    pub(crate) fn observe_lists(&self, id: Instance, sample: ListSample) -> bool {
        let mut state = self.evidence.lock().unwrap_or_else(|e| e.into_inner());
        if state.active != Some(id)
            || state
                .lists
                .is_some_and(|old| old.sequence >= sample.sequence)
        {
            return false;
        }
        let before = state.failures();
        state.lists = Some(sample);
        before != state.failures()
    }

    pub(crate) fn select_stream(&self, id: Option<Instance>, legacy_subscribe: bool) -> bool {
        let now = Instant::now();
        if id.is_some() || legacy_subscribe {
            return self.subscribed(id, now);
        }
        let mut state = self.evidence.lock().unwrap_or_else(|e| e.into_inner());
        if state.active.is_none() && state.fallback_source.is_none() {
            return false;
        }
        let had_failure = state.failures().is_some();
        let mut topics = self
            .generic_by_topic
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        state.outage(now, &mut topics) || had_failure
    }
}
