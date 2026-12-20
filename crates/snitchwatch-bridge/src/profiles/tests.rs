//! Tests for [`super::ProfilesManager`]: profile actions, enforcement
//! passes and statuses (issue #46 Part 2), and auto vs. manual activation
//! (issue #82).

use super::test_helpers::{CapturingRuleSink, FakeNetworkWatcher};
use super::*;
use std::time::Duration;

fn manager() -> ProfilesManager {
    ProfilesManager::new(Arc::new(ProfileStore::open_in_memory().unwrap()))
}

fn with_sink() -> (ProfilesManager, Arc<CapturingRuleSink>) {
    let sink = Arc::new(CapturingRuleSink::default());
    (manager().with_rule_sink(sink.clone()), sink)
}

fn host_rule(id: &str, host: &str) -> ProfileRule {
    ProfileRule {
        id: id.into(),
        action: "deny".into(),
        operand: "dest.host".into(),
        data: host.into(),
        operator: None,
    }
}

fn active(mgr: &ProfilesManager) -> Option<String> {
    mgr.store().get_active().unwrap().map(|p| p.id)
}

async fn two_profiles(mgr: &ProfilesManager) {
    mgr.create_profile("home", "Home", vec!["Home*".into()])
        .await
        .unwrap();
    mgr.create_profile("office", "Office", vec!["Office*".into()])
        .await
        .unwrap();
}

#[tokio::test]
async fn create_profile_emits_profiles_changed_event() {
    let mgr = manager();
    let mut rx = mgr.subscribe();
    mgr.create_profile("home", "At Home", vec!["Home*".into()])
        .await
        .unwrap();
    assert!(matches!(
        rx.recv().await.unwrap(),
        ProfileEvent::ProfilesChanged
    ));
    assert_eq!(mgr.store().list_profiles().unwrap().len(), 1);
}

/// Activating only changes the store and asks for a pass; the pass installs
/// the profile's rules and records each one's status.
#[tokio::test]
async fn a_pass_installs_the_active_profiles_rules_and_records_their_status() {
    let (mgr, sink) = with_sink();
    mgr.create_profile("home", "Home", vec![]).await.unwrap();
    mgr.add_rule("home", host_rule("r1", "nas.local"))
        .await
        .unwrap();
    let mut rx = mgr.subscribe();
    mgr.activate("home", None).await.unwrap();
    assert!(matches!(
        rx.recv().await.unwrap(),
        ProfileEvent::ActiveProfileChanged { profile_id: Some(ref id) } if id == "home"
    ));
    assert!(
        sink.calls.lock().unwrap().is_empty(),
        "activation sends nothing"
    );
    assert_eq!(mgr.rule_status("home", "r1"), Some(Enforcement::Pending));

    mgr.enforce().await;
    assert_eq!(sink.last().unwrap(), vec!["850-profile:home:r1"]);
    assert!(matches!(
        mgr.rule_status("home", "r1"),
        Some(Enforcement::RuleInstalled { .. })
    ));
    assert_eq!(
        mgr.rule_status("office", "r1"),
        None,
        "only the active profile"
    );
}

/// A saved rule the policy refuses is never handed to the sink, and says
/// why; the profile's other rules still go in.
#[tokio::test]
async fn a_refused_saved_rule_is_not_installed_and_says_why() {
    let (mgr, sink) = with_sink();
    let store = mgr.store().clone();
    store
        .upsert_profile(&Profile {
            id: "home".into(),
            name: "Home".into(),
            network_matchers: vec![],
            rules: vec![host_rule("r1", "a.example"), host_rule("r2", "")],
            active: false,
        })
        .unwrap();
    mgr.activate("home", None).await.unwrap();
    mgr.enforce().await;
    assert_eq!(sink.last().unwrap(), vec!["850-profile:home:r1"]);
    match mgr.rule_status("home", "r2") {
        Some(Enforcement::NotEnforced { reason }) => {
            assert!(reason.starts_with("Not installed: "), "{reason}");
            assert!(reason.contains("blank host name"), "{reason}");
        }
        other => panic!("{other:?}"),
    }
}

#[tokio::test]
async fn switching_or_deactivating_changes_what_a_pass_wants() {
    let (mgr, sink) = with_sink();
    two_profiles(&mgr).await;
    mgr.add_rule("home", host_rule("r1", "a.example"))
        .await
        .unwrap();
    mgr.add_rule("office", host_rule("o1", "b.example"))
        .await
        .unwrap();
    mgr.activate("home", None).await.unwrap();
    mgr.enforce().await;
    mgr.activate("office", None).await.unwrap();
    assert_eq!(
        mgr.rule_status("office", "o1"),
        Some(Enforcement::Pending),
        "a new activation starts pending"
    );
    mgr.enforce().await;
    assert_eq!(sink.last().unwrap(), vec!["850-profile:office:o1"]);
    mgr.deactivate(None).await.unwrap();
    mgr.enforce().await;
    assert_eq!(sink.last().unwrap(), Vec::<String>::new());
    assert_eq!(active(&mgr), None);
}

#[tokio::test]
async fn deleting_the_active_profile_deactivates_it() {
    let (mgr, sink) = with_sink();
    mgr.create_profile("home", "Home", vec![]).await.unwrap();
    mgr.add_rule("home", host_rule("r1", "a.example"))
        .await
        .unwrap();
    mgr.activate("home", None).await.unwrap();
    mgr.delete_profile("home", None).await.unwrap();
    mgr.enforce().await;
    assert_eq!(sink.last().unwrap(), Vec::<String>::new());
    assert_eq!(mgr.store().manual_choice().unwrap(), None);
}

/// `AddProfileRule` is a system boundary: a rule that isn't installable,
/// a bad id, or one rule too many is refused and nothing is stored.
#[tokio::test]
async fn add_rule_refuses_what_the_bridge_wouldnt_install() {
    let mgr = manager();
    mgr.create_profile("home", "Home", vec![]).await.unwrap();
    let relative = ProfileRule {
        operand: "process.path".into(),
        data: "curl".into(),
        ..host_rule("r1", "")
    };
    for rule in [relative, host_rule("a/b", "x.example"), host_rule("r2", "")] {
        assert!(matches!(
            mgr.add_rule("home", rule).await,
            Err(ProfilesError::Refused(_))
        ));
    }
    for i in 0..MAX_RULES_PER_PROFILE {
        mgr.add_rule("home", host_rule(&format!("r{i}"), "x.example"))
            .await
            .unwrap();
    }
    assert!(matches!(
        mgr.add_rule("home", host_rule("one-more", "x.example"))
            .await,
        Err(ProfilesError::Refused(_))
    ));
    let stored = mgr.store().get_profile("home").unwrap().unwrap().rules;
    assert_eq!(stored.len(), MAX_RULES_PER_PROFILE);
}

/// PR #104 review: a Part 1 profile may hold more rules than one may now;
/// only the first 64 are installed, and the rest say why.
#[tokio::test]
async fn a_pass_installs_at_most_64_rules_of_a_saved_profile() {
    let (mgr, sink) = with_sink();
    let rules = (0..70)
        .map(|i| host_rule(&format!("r{i}"), "x.example"))
        .collect();
    mgr.store()
        .upsert_profile(&Profile {
            id: "home".into(),
            name: "Home".into(),
            network_matchers: vec![],
            rules,
            active: false,
        })
        .unwrap();
    mgr.activate("home", None).await.unwrap();
    mgr.enforce().await;
    assert_eq!(sink.last().unwrap().len(), MAX_RULES_PER_PROFILE);
    match mgr.rule_status("home", "r69") {
        Some(Enforcement::NotEnforced { reason }) => assert!(reason.contains("64"), "{reason}"),
        other => panic!("{other:?}"),
    }
}

#[tokio::test]
async fn auto_switch_activates_the_matching_profile_on_a_network_change() {
    let mgr = manager();
    two_profiles(&mgr).await;
    mgr.on_network_observed(Some("Home-5G".into()))
        .await
        .unwrap();
    assert_eq!(active(&mgr).as_deref(), Some("home"));
    mgr.on_network_observed(Some("Office-Guest".into()))
        .await
        .unwrap();
    assert_eq!(active(&mgr).as_deref(), Some("office"));
    mgr.on_network_observed(Some("Coffee-Shop".into()))
        .await
        .unwrap();
    assert_eq!(
        active(&mgr).as_deref(),
        Some("office"),
        "no match: left as is"
    );
}

#[tokio::test]
async fn a_manual_choice_holds_on_its_network_until_the_network_changes() {
    let mgr = manager();
    two_profiles(&mgr).await;
    mgr.on_network_observed(Some("Home-5G".into()))
        .await
        .unwrap();
    mgr.activate("office", None).await.unwrap();
    mgr.on_network_observed(Some("Home-5G".into()))
        .await
        .unwrap();
    assert_eq!(active(&mgr).as_deref(), Some("office"));
    mgr.on_network_observed(Some("Home-Guest".into()))
        .await
        .unwrap();
    assert_eq!(
        active(&mgr).as_deref(),
        Some("home"),
        "a new network decides"
    );
}

/// Issue #82: the first reading after a restart, on the network the manual
/// choice was made on, keeps it; another network lets auto-switch decide.
#[tokio::test]
async fn a_manual_choice_survives_a_restart_on_the_same_network() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("profiles.sqlite3");
    let open = || ProfilesManager::new(Arc::new(ProfileStore::open(&path).unwrap()));
    let before = open();
    two_profiles(&before).await;
    before
        .on_network_observed(Some("Home-5G".into()))
        .await
        .unwrap();
    before.activate("office", None).await.unwrap();
    drop(before);

    let same = open();
    same.on_network_observed(Some("Home-5G".into()))
        .await
        .unwrap();
    assert_eq!(
        active(&same).as_deref(),
        Some("office"),
        "kept after a restart"
    );
    drop(same);

    let moved = open();
    moved
        .on_network_observed(Some("Home-Guest".into()))
        .await
        .unwrap();
    assert_eq!(
        active(&moved).as_deref(),
        Some("home"),
        "another network decides"
    );
    assert_eq!(moved.store().manual_choice().unwrap(), None);
}

/// After a restart the active profile's rules start pending, and the first
/// pass records what the firewall holds: never "not installed" for a rule
/// that is in place.
#[tokio::test]
async fn statuses_follow_the_active_profile_after_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("profiles.sqlite3");
    let before = ProfilesManager::new(Arc::new(ProfileStore::open(&path).unwrap()));
    before.create_profile("home", "Home", vec![]).await.unwrap();
    before
        .add_rule("home", host_rule("r1", "a.example"))
        .await
        .unwrap();
    before.activate("home", None).await.unwrap();
    drop(before);

    let sink = Arc::new(CapturingRuleSink::default());
    let after = ProfilesManager::new(Arc::new(ProfileStore::open(&path).unwrap()))
        .with_rule_sink(sink.clone());
    assert_eq!(after.rule_status("home", "r1"), Some(Enforcement::Pending));
    after.enforce().await;
    assert!(matches!(
        after.rule_status("home", "r1"),
        Some(Enforcement::RuleInstalled { .. })
    ));
}

/// PR #104 review M1: losing the network (a reboot before Wi-Fi joins,
/// suspend, a drop) is no network change: it neither acts nor clears the
/// manual choice. Only a different network does.
#[tokio::test]
async fn no_network_neither_acts_nor_clears_the_manual_choice() {
    let mgr = manager();
    two_profiles(&mgr).await;
    mgr.on_network_observed(Some("Home-5G".into()))
        .await
        .unwrap();
    mgr.activate("office", None).await.unwrap();
    mgr.on_network_observed(None).await.unwrap();
    assert!(
        mgr.store().manual_choice().unwrap().is_some(),
        "None cleared it"
    );
    mgr.on_network_observed(Some("Home-5G".into()))
        .await
        .unwrap();
    assert_eq!(active(&mgr).as_deref(), Some("office"));
    mgr.on_network_observed(None).await.unwrap();
    mgr.on_network_observed(Some("Home-Guest".into()))
        .await
        .unwrap();
    assert_eq!(
        active(&mgr).as_deref(),
        Some("home"),
        "a different network decides"
    );
}

/// The choice is saved with the newest network reading (falling back to the
/// last settled one), never none; a choice made with no network known yet is
/// kept by the first network that settles in the same run.
#[tokio::test]
async fn a_choice_falls_back_to_the_last_settled_network() {
    let mgr = manager();
    two_profiles(&mgr).await;
    mgr.on_network_observed(Some("Home-5G".into()))
        .await
        .unwrap();
    mgr.activate("office", None).await.unwrap();
    let saved = mgr.store().manual_choice().unwrap().unwrap();
    assert_eq!(saved.network.as_deref(), Some("Home-5G"));

    let fresh = manager();
    two_profiles(&fresh).await;
    fresh.on_network_observed(None).await.unwrap();
    fresh.activate("home", None).await.unwrap();
    assert_eq!(
        fresh.store().manual_choice().unwrap().unwrap().network,
        None
    );
    fresh
        .on_network_observed(Some("Office-Guest".into()))
        .await
        .unwrap();
    assert_eq!(active(&fresh).as_deref(), Some("home"), "the click held");
    let adopted = fresh.store().manual_choice().unwrap().unwrap();
    assert_eq!(adopted.network.as_deref(), Some("Office-Guest"));
}

/// A reboot before Wi-Fi joins: the first readings are no network, then the
/// network the choice was made on.
#[tokio::test]
async fn a_restart_without_a_network_yet_keeps_the_choice() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("profiles.sqlite3");
    let open = || ProfilesManager::new(Arc::new(ProfileStore::open(&path).unwrap()));
    let before = open();
    two_profiles(&before).await;
    before
        .on_network_observed(Some("Home-5G".into()))
        .await
        .unwrap();
    before.activate("office", None).await.unwrap();
    drop(before);
    let after = open();
    after.on_network_observed(None).await.unwrap();
    after
        .on_network_observed(Some("Home-5G".into()))
        .await
        .unwrap();
    assert_eq!(active(&after).as_deref(), Some("office"));
}

/// A click while a new network is still settling is saved with that
/// network (the newest one seen), so the settled reading doesn't override
/// it (PR #104 re-review).
#[tokio::test]
async fn a_click_during_the_settle_time_is_saved_with_the_newest_network() {
    let mgr = manager();
    two_profiles(&mgr).await;
    mgr.on_network_observed(Some("Home-5G".into()))
        .await
        .unwrap();
    mgr.note_network(Some("Office-Guest".into()));
    mgr.note_network(None);
    mgr.activate("home", None).await.unwrap();
    let saved = mgr.store().manual_choice().unwrap().unwrap();
    assert_eq!(saved.network.as_deref(), Some("Office-Guest"));
    mgr.on_network_observed(Some("Office-Guest".into()))
        .await
        .unwrap();
    assert_eq!(active(&mgr).as_deref(), Some("home"));
}

/// A choice saved with no network known by an earlier run is not adopted
/// by this run's first network: only this run's own click is.
#[tokio::test]
async fn an_earlier_runs_choice_without_a_network_is_not_adopted() {
    let mgr = manager();
    two_profiles(&mgr).await;
    mgr.store()
        .set_manual_choice(&ManualChoice {
            profile_id: Some("office".into()),
            network: None,
        })
        .unwrap();
    mgr.store().set_active(Some("office")).unwrap();
    mgr.on_network_observed(Some("Home-5G".into()))
        .await
        .unwrap();
    assert_eq!(active(&mgr).as_deref(), Some("home"));
    assert_eq!(mgr.store().manual_choice().unwrap(), None);
}

/// PR #104 re-review: creating a profile under an existing id would have
/// wiped its rules and its active flag (and a pass would then purge them).
#[tokio::test]
async fn creating_an_existing_or_unusable_profile_id_is_refused() {
    let (mgr, _sink) = with_sink();
    mgr.create_profile("home", "Home", vec![]).await.unwrap();
    mgr.add_rule("home", host_rule("r1", "a.example"))
        .await
        .unwrap();
    mgr.activate("home", None).await.unwrap();
    assert!(matches!(
        mgr.create_profile("home", "Home again", vec![]).await,
        Err(ProfilesError::Refused(_))
    ));
    let home = mgr.store().get_profile("home").unwrap().unwrap();
    assert!(home.active && home.rules.len() == 1, "{home:?}");
    for id in ["a/b", "", &"x".repeat(65)] {
        assert!(
            matches!(
                mgr.create_profile(id, "X", vec![]).await,
                Err(ProfilesError::Refused(_))
            ),
            "{id}"
        );
    }
}

/// A flapping network is acted on once it settles, not on every change.
#[tokio::test(start_paused = true)]
async fn a_flapping_network_is_acted_on_once_it_settles() {
    let mgr = Arc::new(manager());
    two_profiles(&mgr).await;
    let mut events = mgr.subscribe();
    let (watcher, tx) = FakeNetworkWatcher::new(None);
    let handle = mgr.clone().spawn_auto_switch(watcher);
    tokio::time::sleep(Duration::from_millis(10)).await;
    for network in ["Home-5G", "Office-Guest", "Home-5G", "Office-Guest"] {
        tx.send(Some(network.into())).unwrap();
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
    assert_eq!(active(&mgr), None, "nothing while it flaps");
    tokio::time::sleep(tasks::NETWORK_SETTLE).await;
    assert_eq!(active(&mgr).as_deref(), Some("office"));
    let mut switches = 0;
    while let Ok(event) = events.try_recv() {
        if matches!(event, ProfileEvent::ActiveProfileChanged { .. }) {
            switches += 1;
        }
    }
    assert_eq!(switches, 1);
    handle.abort();
}

#[tokio::test]
async fn the_enforcer_runs_a_pass_on_requests_and_on_each_rules_snapshot() {
    let (mgr, sink) = with_sink();
    let mgr = Arc::new(mgr);
    let (synced_tx, synced_rx) = tokio::sync::watch::channel(0u64);
    let handles = mgr.clone().spawn_enforcer(vec![synced_rx]);
    let passes = || sink.calls.lock().unwrap().len();
    let wait_for = |n: usize| async move {
        for _ in 0..200 {
            if passes() >= n {
                return;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        panic!("only {} passes, wanted {n}", passes());
    };
    wait_for(1).await;
    synced_tx.send(1).unwrap();
    wait_for(2).await;
    mgr.create_profile("home", "Home", vec![]).await.unwrap();
    mgr.activate("home", None).await.unwrap();
    wait_for(3).await;
    for handle in handles {
        handle.abort();
    }
}

/// Reconcile runs at connect, before the first `ping` says the daemon is
/// 1.9: a `source.network` rule is installed under v1.8.0's policy, then
/// refused by name once the version is known. A repeat of the same version
/// runs no pass.
#[tokio::test]
async fn a_source_network_rule_is_refused_once_a_ping_says_the_daemon_is_1_9() {
    use crate::blocklists::Enforcement;
    use crate::grpc_server::UiService;
    use snitchwatch_proto::protocol::ui_server::Ui;
    use snitchwatch_proto::protocol::{PingRequest, Statistics};

    let service = UiService::new(
        Arc::new(tokio::sync::Mutex::new(
            crate::cache::connections::ConnectionCache::new(16),
        )),
        tokio::sync::broadcast::channel(16).0,
        Arc::new(crate::tray_state::TrayStatePublisher::new()),
        Arc::new(crate::notice::NoticeBus::new()),
        Arc::new(crate::filter_pause::FilterPause::new()),
    );
    let sink = Arc::new(CapturingRuleSink {
        version: service.daemon_version_handle(),
        ..Default::default()
    });
    let mgr = Arc::new(manager().with_rule_sink(sink.clone()));
    let handles = mgr
        .clone()
        .spawn_enforcer(vec![service.daemon_version_changed()]);
    let ping = |daemon_version: &str| {
        tonic::Request::new(PingRequest {
            id: 1,
            stats: Some(Statistics {
                daemon_version: daemon_version.into(),
                ..Default::default()
            }),
        })
    };
    async fn wait_until(mgr: &ProfilesManager, done: impl Fn(Option<Enforcement>) -> bool) {
        for _ in 0..400 {
            if done(mgr.rule_status("home", "lan")) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        panic!("status stayed {:?}", mgr.rule_status("home", "lan"));
    }

    mgr.create_profile("home", "Home", vec![]).await.unwrap();
    let rule = ProfileRule {
        id: "lan".into(),
        action: "deny".into(),
        operand: String::new(),
        data: String::new(),
        operator: Some(serde_json::json!({
            "type": "network", "operand": "source.network", "data": "10.0.0.0/8",
        })),
    };
    mgr.add_rule("home", rule).await.unwrap();
    mgr.activate("home", None).await.unwrap();
    wait_until(&mgr, |s| {
        matches!(s, Some(Enforcement::RuleInstalled { .. }))
    })
    .await;

    service.ping(ping("v1.9.0-rc1")).await.unwrap();
    wait_until(&mgr, |s| {
        matches!(s, Some(Enforcement::NotEnforced { reason })
            if reason.contains(crate::rule_policy::SOURCE_NETWORK_REFUSED))
    })
    .await;
    let passes = sink.calls.lock().unwrap().len();
    service.ping(ping("1.9.0")).await.unwrap();
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert_eq!(sink.calls.lock().unwrap().len(), passes, "same version");
    for handle in handles {
        handle.abort();
    }
}
