//! Optional metadata on the root-only tower transport. A refresh is a unary
//! rule snapshot, never a new session or a reason to replace a command stream.
use super::*;
use crate::daemon_alerts::{Instance, ListSample};
use crate::ws_messages::ListFailures;

const INSTANCE: &str = "x-snitchwatch-instance";
const REVISION: &str = "x-snitchwatch-rule-revision";
const REFRESH: &str = "x-snitchwatch-refresh";
const LISTS: &str = "x-snitchwatch-lists";

fn single<'a, T>(request: &'a Request<T>, key: &'static str) -> Option<&'a str> {
    let values = request.metadata().get_all(key);
    let mut iter = values.iter();
    let first = iter.next()?.to_str().ok()?;
    iter.next().is_none().then_some(first)
}

fn list_sample(value: &str) -> Option<ListSample> {
    let mut fields = value.split(':');
    let mut number = || {
        let s = fields.next()?;
        if (s.len() > 1 && s.starts_with('0')) || !s.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        s.parse::<u64>().ok()
    };
    let sequence = number()?;
    let budget = u32::try_from(number()?).ok()?;
    let other = u32::try_from(number()?).ok()?;
    fields.next().is_none().then_some(ListSample {
        sequence,
        failures: ListFailures { budget, other },
    })
}

pub(super) fn acknowledge<T>(response: &mut Response<T>) {
    response
        .metadata_mut()
        .insert(REFRESH, tonic::metadata::MetadataValue::from_static("1"));
}

impl UiService {
    fn rule_revision(&self) -> String {
        self.rules_handle()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .revision()
            .to_string()
    }

    pub(super) fn offer_refresh(&self, reply: &mut Response<PingReply>) {
        acknowledge(reply);
        if let Ok(value) = self.rule_revision().parse() {
            reply.metadata_mut().insert(REVISION, value);
        }
    }

    pub(super) fn instance<T>(&self, request: &Request<T>) -> Option<Instance> {
        if !self.commands.transport().peer_is_trusted_daemon() {
            return None;
        }
        let id: [u8; 32] = single(request, INSTANCE)?.as_bytes().try_into().ok()?;
        id.iter()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(b))
            .then_some(Instance(id))
    }

    pub(super) fn refresh_id(
        &self,
        request: &Request<ClientConfig>,
    ) -> Result<Option<Instance>, &'static str> {
        if !request.metadata().contains_key(REFRESH) {
            return Ok(None);
        }
        // This Ping revision predates snapshot capture. refresh_rules also
        // checks the receipt revision under the mutation lock at commit.
        if single(request, REVISION) != Some(self.rule_revision().as_str()) {
            return Err("rule revision changed");
        }
        if single(request, REFRESH) != Some("1") {
            return Err("invalid refresh marker");
        }
        self.instance(request)
            .map(Some)
            .ok_or("unidentified refresh")
    }

    fn publish_evidence(&self) {
        if let Some(ctx) = self.diagnostics_ctx.get() {
            let _ = ctx.publish(&self.broadcast);
        }
    }

    // Resolve after HELLO or stream close under the same lock as stream
    // selection. A delayed Subscribe cannot take ownership of a live stream.
    pub(super) fn sync_evidence(&self, legacy_subscribe: bool) {
        let changed = self.commands.with_current_instance(|current| {
            if legacy_subscribe && current.is_some() {
                return false;
            }
            self.alert_store.select_stream(current, legacy_subscribe)
        });
        if changed {
            self.publish_evidence();
        }
    }

    pub(super) fn observe_evidence(&self, request: &Request<PingRequest>) -> bool {
        let Some(id) = self.instance(request) else {
            return false;
        };
        let sample = single(request, LISTS).and_then(list_sample);
        let mut changed = false;
        let matching = self.commands.with_current_instance(|current| {
            if current != Some(id) {
                return false;
            }
            if let Some(sample) = sample {
                changed = self.alert_store.observe_lists(id, sample);
            }
            true
        });
        if changed {
            self.publish_evidence();
        }
        matching
    }
}
