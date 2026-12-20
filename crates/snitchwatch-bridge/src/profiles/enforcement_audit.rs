//! One bounded enforcement summary for the current recorded activation.

use std::sync::Arc;
use std::time::Duration;

use tokio::time::{sleep_until, Instant};

use super::audit::{profile_ref, EnforcementSummary, Kind, ProfileRef, Record, Trigger};
use super::{lock, Enforcement, Profile, ProfilesManager, Statuses};

const DEADLINE: Duration = Duration::from_secs(30);

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Activation {
    profile: ProfileRef,
    deadline: Instant,
}

pub(super) struct Completed {
    profile: ProfileRef,
    summary: EnforcementSummary,
}

impl Activation {
    pub(super) fn new(profile: &Profile) -> Option<Self> {
        Some(Self {
            profile: profile_ref(&profile.id, &profile.name)?,
            deadline: Instant::now() + DEADLINE,
        })
    }
}

impl Statuses {
    pub(super) fn enforcement_deadline_due(&self) -> bool {
        self.enforcement_audit
            .as_ref()
            .is_some_and(|activation| Instant::now() >= activation.deadline)
    }

    pub(super) fn finish_enforcement_audit(&mut self, timed_out: bool) -> Option<Completed> {
        self.enforcement_audit.as_ref()?;
        let mut installed = 0;
        let mut not_enforced = 0;
        let mut pending = 0;
        for status in self.rules.values() {
            match status {
                Enforcement::RuleInstalled { .. } => installed += 1,
                Enforcement::NotEnforced { .. } => not_enforced += 1,
                Enforcement::Pending | Enforcement::Unconfirmed { .. } => pending += 1,
            }
        }
        if pending > 0 && !timed_out {
            return None;
        }
        // A daemon refusal can echo a name, operand, or other rule data.
        // Summaries use fixed wording even if the regular rule view has details.
        let reason_sample = if pending > 0 {
            Some("Some rules were not confirmed within 30 seconds".into())
        } else if not_enforced > 0 {
            Some("Some rules were not installed".into())
        } else {
            None
        };
        let profile = self.enforcement_audit.take()?.profile;
        Some(Completed {
            profile,
            summary: EnforcementSummary {
                installed,
                not_enforced,
                pending,
                reason_sample,
            },
        })
    }
}

impl ProfilesManager {
    /// The caller holds switch_lock. A Clear consumes the pending activation
    /// summary with the rest of its history, even if disk replacement fails.
    pub(super) fn cancel_enforcement_audit(&self) {
        if lock(&self.statuses).enforcement_audit.take().is_some() {
            self.enforcement_audit_changed.notify_one();
        }
    }

    /// The caller holds switch_lock and has consumed this activation's token.
    pub(super) fn offer_enforcement_summary(&self, completed: Completed) {
        if let Some(writer) = self.audit.get() {
            let _ = writer.record(Record {
                seq: 0,
                at_ms: writer.now_ms(),
                kind: Kind::Enforced,
                from: None,
                to: Some(completed.profile),
                trigger: Trigger::Enforcement,
                network: None,
                actor_uid: None,
                enforcement: Some(completed.summary),
                dropped_before: None,
            });
        }
        self.enforcement_audit_changed.notify_one();
    }

    pub(super) async fn run_enforcement_audit_deadline(self: Arc<Self>) {
        loop {
            let changed = self.enforcement_audit_changed.notified();
            let deadline = lock(&self.statuses)
                .enforcement_audit
                .as_ref()
                .map(|activation| activation.deadline);
            let Some(deadline) = deadline else {
                changed.await;
                continue;
            };
            tokio::select! {
                _ = changed => {}
                _ = sleep_until(deadline) => {
                    let _switch = self.switch_lock.lock().await;
                    let completed = {
                        let mut statuses = lock(&self.statuses);
                        if statuses.enforcement_deadline_due() {
                            statuses.finish_enforcement_audit(true)
                        } else {
                            None
                        }
                    };
                    if let Some(completed) = completed {
                        self.offer_enforcement_summary(completed);
                    }
                }
            }
        }
    }
}
