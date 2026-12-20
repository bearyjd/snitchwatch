use super::*;
use crate::profiles::audit::AuditStore;
use crate::profiles::audit_writer::{spawn, system_clock};

fn rule() -> ProfileRule {
    ProfileRule {
        id: "private-rule-id".into(),
        action: "deny".into(),
        operand: "dest.host".into(),
        data: "private-host.example".into(),
        operator: None,
    }
}

#[tokio::test]
async fn enforcement_audit_records_settled_counts_once_and_never_copies_a_reason() {
    let (writer, task) = spawn(AuditStore::in_memory(), system_clock());
    let manager = ProfilesManager::new(Arc::new(ProfileStore::open_in_memory().unwrap()))
        .with_rule_sink(Arc::new(NoopProfileRuleSink::new(
            "private-host.example: daemon refused private-rule-id",
        )));
    manager.attach_audit(writer.clone()).await;
    manager
        .create_profile("home", "Home", vec![])
        .await
        .unwrap();
    manager.add_rule("home", rule()).await.unwrap();
    manager.activate("home", None).await.unwrap();
    manager.enforce().await;
    manager.activate("home", None).await.unwrap();
    manager.enforce().await;
    manager.enforce().await;
    let page = writer.read(None, 20).unwrap().wait().await.unwrap().page;
    let summaries: Vec<_> = page
        .records
        .iter()
        .filter(|r| r.kind == Kind::Enforced)
        .collect();
    assert_eq!(summaries.len(), 1);
    let row = summaries[0];
    assert_eq!(row.to.as_ref().unwrap().id(), "home");
    assert_eq!(row.trigger, Trigger::Enforcement);
    assert_eq!(row.network, None);
    let result = row.enforcement.as_ref().unwrap();
    assert_eq!(
        (result.installed, result.not_enforced, result.pending),
        (0, 1, 0)
    );
    let reason = result.reason_sample.as_deref().unwrap();
    assert!(!reason.contains("private-host") && !reason.contains("private-rule-id"));
    task.abort();
}

#[derive(Default)]
struct HeldPass {
    entered: tokio::sync::Notify,
    release: tokio::sync::Notify,
    held_once: std::sync::atomic::AtomicBool,
}

#[async_trait::async_trait]
impl ProfileRuleSink for HeldPass {
    async fn apply(&self, wanted: &[Rule]) -> Vec<Enforcement> {
        if !self
            .held_once
            .swap(true, std::sync::atomic::Ordering::Relaxed)
        {
            self.entered.notify_one();
            self.release.notified().await;
        }
        vec![
            Enforcement::RuleInstalled {
                at: chrono::Utc::now()
            };
            wanted.len()
        ]
    }
}

async fn with_held_pass() -> (
    Arc<ProfilesManager>,
    Arc<HeldPass>,
    AuditHandle,
    tokio::task::JoinHandle<()>,
) {
    let (writer, task) = spawn(AuditStore::in_memory(), system_clock());
    let sink = Arc::new(HeldPass::default());
    let manager = Arc::new(
        ProfilesManager::new(Arc::new(ProfileStore::open_in_memory().unwrap()))
            .with_rule_sink(sink.clone()),
    );
    manager.attach_audit(writer.clone()).await;
    manager
        .create_profile("home", "Home", vec![])
        .await
        .unwrap();
    manager
        .create_profile("office", "Office", vec![])
        .await
        .unwrap();
    manager.add_rule("home", rule()).await.unwrap();
    manager.activate("home", None).await.unwrap();
    (manager, sink, writer, task)
}

async fn summaries(writer: &AuditHandle) -> Vec<Record> {
    writer
        .read(None, 20)
        .unwrap()
        .wait()
        .await
        .unwrap()
        .page
        .records
        .into_iter()
        .filter(|record| record.kind == Kind::Enforced)
        .collect()
}

#[tokio::test]
async fn enforcement_audit_cannot_use_a_pass_from_a_reactivation_or_superseded_activation() {
    for reentry in [false, true] {
        let (manager, sink, writer, task) = with_held_pass().await;
        let pass = tokio::spawn({
            let manager = manager.clone();
            async move { manager.enforce().await }
        });
        sink.entered.notified().await;
        if reentry {
            manager.activate("office", None).await.unwrap();
        }
        manager.activate("home", None).await.unwrap();
        sink.release.notify_one();
        pass.await.unwrap();
        assert_eq!(
            manager.rule_status("home", "private-rule-id"),
            Some(Enforcement::Pending)
        );
        assert!(summaries(&writer).await.is_empty());

        manager.enforce().await;
        let summaries = summaries(&writer).await;
        assert_eq!(summaries.len(), 1);
        assert_eq!(summaries[0].to.as_ref().unwrap().id(), "home");
        assert_eq!(summaries[0].enforcement.as_ref().unwrap().installed, 1);
        task.abort();
    }
}

#[tokio::test(start_paused = true)]
async fn enforcement_audit_times_out_without_waiting_for_a_daemon_pass() {
    let (manager, sink, writer, task) = with_held_pass().await;
    let enforcement_tasks = manager.clone().spawn_enforcer(Vec::new());
    sink.entered.notified().await;

    tokio::time::advance(std::time::Duration::from_secs(29)).await;
    assert!(lock(&manager.statuses).enforcement_audit.is_some());
    tokio::time::advance(std::time::Duration::from_secs(1)).await;
    for _ in 0..20 {
        if lock(&manager.statuses).enforcement_audit.is_none() {
            break;
        }
        tokio::task::yield_now().await;
    }
    assert!(lock(&manager.statuses).enforcement_audit.is_none());
    let rows = summaries(&writer).await;
    assert_eq!(rows.len(), 1);
    let summary = rows[0].enforcement.as_ref().unwrap();
    assert_eq!(
        (summary.installed, summary.not_enforced, summary.pending),
        (0, 0, 1)
    );

    sink.release.notify_one();
    manager.enforce().await;
    assert_eq!(summaries(&writer).await.len(), 1);
    for handle in enforcement_tasks {
        handle.abort();
    }
    task.abort();
}

#[tokio::test]
async fn enforcement_audit_clear_does_not_resurrect_a_pending_activation() {
    use super::audit_router::ProfileAuditRouter;
    use crate::ws_messages::{ClientMessage, ProfileAuditOutcome, ReplyTo, ServerMessage};

    let (manager, sink, writer, task) = with_held_pass().await;
    let router = ProfileAuditRouter::new(writer.clone(), manager.clone());
    let (tx, mut rx) = tokio::sync::mpsc::channel(2);
    let reply = ReplyTo::new(tx);
    router.try_route(
        ClientMessage::ProfileAuditClear {
            request_id: "clear".into(),
            sender_uid: Some(42),
            reply: Some(reply),
        },
        &crate::Corr::internal("test"),
    );
    assert!(matches!(
        rx.recv().await.unwrap(),
        ServerMessage::ProfileAudit {
            outcome: ProfileAuditOutcome::Cleared { .. },
            ..
        }
    ));
    sink.release.notify_one();
    manager.enforce().await;
    let page = writer.read(None, 5).unwrap().wait().await.unwrap().page;
    assert_eq!(page.records.len(), 1);
    assert_eq!(page.records[0].kind, Kind::Cleared);
    task.abort();
}
