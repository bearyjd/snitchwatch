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
    pub(super) fn accept(&mut self, source: Option<Instance>, alert: &StoredAlert) -> bool {
        if let Some(id) = source {
            if self.active != Some(id) {
                self.park(id, alert.clone());
                return false;
            }
        }
        self.fallback_source = source;
        true
    }

    fn park(&mut self, id: Instance, alert: StoredAlert) {
        // Bound out-of-order startup reports and disconnect/reconnect races.
        self.pending.retain(|(key, _)| *key != id);
        if self.pending.len() >= 4 {
            self.pending.pop_front();
        }
        self.pending.push_back((id, alert));
    }

    pub(super) fn clear_pending(&mut self) {
        self.pending.clear();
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
        let key = GenericTopic::MonitorFallback;
        if topics
            .get(&key)
            .is_some_and(|a| a.recorded_at <= sampled_at)
        {
            if let (Some(id), Some(alert)) = (self.fallback_source, topics.remove(&key)) {
                self.park(id, alert);
            }
            return true;
        }
        false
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
        if let Some(pos) = state.pending.iter().position(|(id, _)| Some(*id) == source) {
            if let Some((_, alert)) = state.pending.remove(pos) {
                state.fallback_source = source;
                topics.insert(key, alert);
                return true;
            }
        }
        if topics
            .get(&key)
            .is_some_and(|alert| match (source, state.fallback_source) {
                (Some(new), Some(old)) => old != new,
                _ => now.saturating_duration_since(alert.recorded_at) > FALLBACK_SUBSCRIBE_GRACE,
            })
        {
            topics.remove(&key);
            changed = true;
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
        if state.active.is_none() {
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
