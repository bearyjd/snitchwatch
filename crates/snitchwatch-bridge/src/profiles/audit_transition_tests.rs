use super::*;
use crate::profiles::audit::{AuditStore, AUDIT_FILE_NAME};
use crate::profiles::audit_writer::{spawn, system_clock};
use crate::ws_messages::PROFILE_AUDIT_NETWORKS_CONSENT_TEXT_ID;

#[tokio::test]
async fn audit_transition_rows_preserve_order_actors_and_network_consent() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(AUDIT_FILE_NAME);
    let clock = system_clock();
    let (audit, task) = spawn(AuditStore::load(path.clone(), clock()), clock);
    let profiles = ProfilesManager::new(Arc::new(ProfileStore::open_in_memory().unwrap()));
    profiles.attach_audit(audit.clone()).await;
    profiles.attach_audit(audit.clone()).await;
    profiles
        .create_profile("home", "Home", vec![])
        .await
        .unwrap();
    profiles
        .create_profile("office", "Office", vec!["Office*".into()])
        .await
        .unwrap();
    profiles
        .create_profile("unused", "Unused", vec![])
        .await
        .unwrap();

    profiles
        .on_network_observed(Some("private-off-canary".into()))
        .await
        .unwrap();
    profiles.activate("home", Some(41)).await.unwrap();
    assert_eq!(
        audit
            .read(None, 10)
            .unwrap()
            .wait()
            .await
            .unwrap()
            .page
            .records
            .len(),
        2
    );
    assert!(!std::fs::read_to_string(&path)
        .unwrap()
        .contains("private-off-canary"));

    audit
        .enable_networks(Some(42), PROFILE_AUDIT_NETWORKS_CONSENT_TEXT_ID)
        .unwrap()
        .wait()
        .await
        .unwrap();
    profiles
        .on_network_observed(Some("OfficeSSID\u{202e}".into()))
        .await
        .unwrap();
    let page = audit.read(None, 10).unwrap().wait().await.unwrap().page;
    let [network, released, manual, startup] = page.records.as_slice() else {
        panic!("expected startup, manual activation, held choice release, and network activation")
    };
    assert_eq!(
        (network.kind, network.trigger, network.actor_uid),
        (Kind::Activated, Trigger::Network, None)
    );
    assert_eq!(network.from.as_ref().unwrap().id(), "home");
    assert_eq!(network.to.as_ref().unwrap().id(), "office");
    assert_eq!(network.network.as_deref(), Some("OfficeSSID"));
    assert_eq!(
        (released.kind, released.trigger, released.actor_uid),
        (Kind::ManualChoiceCleared, Trigger::Network, None)
    );
    assert_eq!(released.from.as_ref().unwrap().id(), "home");
    assert_eq!(released.network.as_deref(), Some("OfficeSSID"));
    assert!(network.seq > released.seq && released.seq > manual.seq);
    assert_eq!(manual.actor_uid, Some(41));
    assert_eq!(manual.network, None);
    assert_eq!(startup.kind, Kind::Startup);
    assert_eq!(startup.to, None);

    profiles.deactivate(Some(43)).await.unwrap();
    profiles.deactivate(Some(44)).await.unwrap();
    profiles.activate("home", Some(45)).await.unwrap();
    profiles.delete_profile("unused", Some(46)).await.unwrap();
    profiles.delete_profile("home", Some(47)).await.unwrap();
    let page = audit.read(None, 10).unwrap().wait().await.unwrap().page;
    assert_eq!(page.records.len(), 7);
    let deleted = &page.records[0];
    assert_eq!(
        (deleted.kind, deleted.trigger, deleted.actor_uid),
        (Kind::Deactivated, Trigger::ProfileDeleted, Some(47))
    );
    assert_eq!(deleted.from.as_ref().unwrap().name(), "Home");
    assert_eq!(deleted.to, None);
    let deactivated = &page.records[2];
    assert_eq!(
        (deactivated.kind, deactivated.trigger, deactivated.actor_uid),
        (Kind::Deactivated, Trigger::Manual, Some(43))
    );
    assert_eq!(deactivated.from.as_ref().unwrap().id(), "office");
    assert!(audit
        .disable_networks(Some(42))
        .unwrap()
        .wait()
        .await
        .unwrap()
        .erased
        .unwrap());
    let page = audit.read(None, 10).unwrap().wait().await.unwrap().page;
    assert_eq!(page.records.len(), 7);
    assert!(page.records.iter().all(|record| record.network.is_none()));
    assert!(!std::fs::read_to_string(path)
        .unwrap()
        .contains("OfficeSSID"));
    task.abort();
}
