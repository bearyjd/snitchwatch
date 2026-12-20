//! Lock order of `enforce()` (issue #485 M1): `pass_lock`, then `switch_lock`,
//! then the std `statuses` mutex. The pass takes `switch_lock` after the
//! sink's `apply()` and before it records its statuses, so a later audit
//! record (P07-4) can be ordered against transitions.

use super::*;
use async_trait::async_trait;
use chrono::Utc;
use std::sync::atomic::{AtomicBool, Ordering};
use tokio::sync::Semaphore;

/// Reports every wanted rule installed, but only once the test lets it.
struct GatedSink {
    entered: Semaphore,
    release: Semaphore,
    gated: AtomicBool,
}

impl GatedSink {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            entered: Semaphore::new(0),
            release: Semaphore::new(0),
            gated: AtomicBool::new(true),
        })
    }
}

#[async_trait]
impl ProfileRuleSink for GatedSink {
    async fn apply(&self, wanted: &[Rule]) -> Vec<Enforcement> {
        if self.gated.load(Ordering::SeqCst) {
            self.entered.add_permits(1);
            self.release.acquire().await.unwrap().forget();
        }
        vec![Enforcement::RuleInstalled { at: Utc::now() }; wanted.len()]
    }
}

fn rule(id: &str) -> ProfileRule {
    ProfileRule {
        id: id.into(),
        action: "deny".into(),
        operand: "dest.host".into(),
        data: "nas.local".into(),
        operator: None,
    }
}

async fn manager_with_gate() -> (Arc<ProfilesManager>, Arc<GatedSink>) {
    let sink = GatedSink::new();
    let mgr = Arc::new(
        ProfilesManager::new(Arc::new(ProfileStore::open_in_memory().unwrap()))
            .with_rule_sink(sink.clone()),
    );
    mgr.create_profile("home", "Home", vec![]).await.unwrap();
    mgr.add_rule("home", rule("r1")).await.unwrap();
    mgr.create_profile("office", "Office", vec![])
        .await
        .unwrap();
    mgr.add_rule("office", rule("r2")).await.unwrap();
    (mgr, sink)
}

async fn yield_a_lot() {
    for _ in 0..50 {
        tokio::task::yield_now().await;
    }
}

#[tokio::test]
async fn a_pass_records_its_statuses_only_under_switch_lock() {
    let (mgr, sink) = manager_with_gate().await;
    mgr.activate("home", None).await.unwrap();

    let pass = tokio::spawn({
        let mgr = mgr.clone();
        async move { mgr.enforce().await }
    });
    sink.entered.acquire().await.unwrap().forget();

    let held = mgr.switch_lock.lock().await;
    sink.release.add_permits(1);
    yield_a_lot().await;
    assert!(
        !pass.is_finished(),
        "the pass must wait for switch_lock before recording"
    );
    assert_eq!(mgr.rule_status("home", "r1"), Some(Enforcement::Pending));

    drop(held);
    pass.await.unwrap();
    assert!(matches!(
        mgr.rule_status("home", "r1"),
        Some(Enforcement::RuleInstalled { .. })
    ));
}

#[tokio::test]
async fn a_pass_racing_activate_drops_its_stale_statuses() {
    let (mgr, sink) = manager_with_gate().await;
    mgr.activate("home", None).await.unwrap();
    let pass = tokio::spawn({
        let mgr = mgr.clone();
        async move { mgr.enforce().await }
    });
    sink.entered.acquire().await.unwrap().forget();

    // The pass holds no switch_lock while the sink works, so a click lands.
    mgr.activate("office", None).await.unwrap();
    sink.gated.store(false, Ordering::SeqCst);
    sink.release.add_permits(1);
    pass.await.unwrap();

    assert_eq!(mgr.rule_status("home", "r1"), None);
    assert_eq!(
        mgr.rule_status("office", "r2"),
        Some(Enforcement::Pending),
        "the home pass must not mark office's rules"
    );
}

#[tokio::test]
async fn a_pass_racing_deactivate_drops_its_stale_statuses() {
    let (mgr, sink) = manager_with_gate().await;
    mgr.activate("home", None).await.unwrap();
    let pass = tokio::spawn({
        let mgr = mgr.clone();
        async move { mgr.enforce().await }
    });
    sink.entered.acquire().await.unwrap().forget();

    mgr.deactivate(None).await.unwrap();
    sink.gated.store(false, Ordering::SeqCst);
    sink.release.add_permits(1);
    pass.await.unwrap();

    assert_eq!(mgr.rule_status("home", "r1"), None);
}
