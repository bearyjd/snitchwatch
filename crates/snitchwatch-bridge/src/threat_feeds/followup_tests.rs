//! Issue #488: consent bound to the feed list, empty and expired lists, the
//! limit across off and on, and the two windows of a refresh that a disable
//! can land in. Wall clock and tokio clock move together ([`Clocks`]).

use std::sync::Arc;
use std::time::Duration;

use super::consent::current_digest;
use super::expiry::MAX_LIST_AGE;
use super::feeds::FEEDS;
use super::persistence_tests::{Clocks, START_MS};
use super::service::seam::Stage;
use super::service::ThreatFeeds;
use super::store::{Consent, Store};
use super::test_support::*;
use crate::ws_messages::{
    ClientMessage, ServerMessage, ThreatFeedStatus, ThreatFeedsOutcome, ThreatFeedsStatus,
};

const HOUR: Duration = Duration::from_secs(3600);
const DAY: Duration = Duration::from_secs(24 * 3600);

fn feed(status: &ThreatFeedsStatus, id: &str) -> ThreatFeedStatus {
    status.feeds.iter().find(|f| f.id == id).unwrap().clone()
}

fn save_consent(dir: &std::path::Path, digest: &str) {
    Store::new(dir)
        .save_consent(&Consent {
            enabled: true,
            consent_text_id: "threat-feeds-v1".into(),
            accepted_ms: 1,
            feeds_digest: digest.into(),
        })
        .unwrap();
}

fn result(message: ServerMessage) -> ThreatFeedsOutcome {
    match message {
        ServerMessage::ThreatFeedsResult { outcome, .. } => outcome,
        other => panic!("{other:?}"),
    }
}

fn enable_message(digest: Option<String>, consent_text_id: &str) -> ClientMessage {
    ClientMessage::ThreatFeedsEnable {
        request_id: "e".into(),
        consent_text_id: consent_text_id.into(),
        feeds_digest: digest,
    }
}

// ---- consent bound to the feed list ----------------------------------

#[tokio::test(start_paused = true)]
async fn a_choice_saved_for_another_feed_list_fetches_nothing_and_asks_again() {
    for saved in [String::new(), "0".repeat(64)] {
        let dir = tempfile::tempdir().unwrap();
        let clocks = Clocks::new();
        save_consent(dir.path(), &saved);
        let fetcher = FakeFetcher::healthy();
        let s = clocks.start(fetcher.clone(), dir.path());
        let status = s.status();
        assert!(!status.enabled, "saved digest {saved:?}");
        assert!(status.reconsent_required);
        assert_eq!(status.feeds_digest, current_digest());
        assert!(s.tick().await.is_none());
        s.observe(&row("50.16.16.211"));
        assert!(
            fetcher.calls().is_empty(),
            "nothing is fetched until it is agreed"
        );
        assert!(s.findings().is_empty());

        // Seeing the list and enabling again is what ends it, and saves the
        // new digest (so the next start is just on).
        s.enable().await.unwrap();
        assert!(s.status().enabled && !s.status().reconsent_required);
        s.tick().await;
        assert_eq!(fetcher.calls().len(), 3);
        let again = clocks.start(fetcher.clone(), dir.path());
        assert!(again.status().enabled && !again.status().reconsent_required);
    }
}

#[tokio::test(start_paused = true)]
async fn a_choice_for_the_current_list_is_simply_on_and_a_fresh_install_needs_no_reconsent() {
    let dir = tempfile::tempdir().unwrap();
    save_consent(dir.path(), &current_digest());
    let s = Clocks::new().start(FakeFetcher::healthy(), dir.path());
    assert!(s.status().enabled && !s.status().reconsent_required);
    let fresh = tempfile::tempdir().unwrap();
    let s = Clocks::new().start(FakeFetcher::healthy(), fresh.path());
    assert!(!s.status().enabled && !s.status().reconsent_required);
}

#[tokio::test(start_paused = true)]
async fn disabling_while_a_new_list_awaits_consent_clears_the_request() {
    let dir = tempfile::tempdir().unwrap();
    save_consent(dir.path(), "");
    let s = Clocks::new().start(FakeFetcher::healthy(), dir.path());
    assert!(s.status().reconsent_required);
    s.disable().await.unwrap();
    assert!(!s.status().reconsent_required);
    let restarted = Clocks::new().start(FakeFetcher::healthy(), dir.path());
    assert!(!restarted.status().enabled && !restarted.status().reconsent_required);
}

#[tokio::test(start_paused = true)]
async fn an_enable_for_a_list_the_user_was_not_shown_is_refused_and_saves_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let fetcher = FakeFetcher::healthy();
    let s = Clocks::new().start(fetcher.clone(), dir.path());
    let outcome = result(
        s.handle(&enable_message(Some("0".repeat(64)), "threat-feeds-v1"))
            .await,
    );
    match outcome {
        ThreatFeedsOutcome::ConsentStale { status } => {
            assert!(!status.enabled);
            assert_eq!(
                status.feeds_digest,
                current_digest(),
                "the list to show now"
            );
            assert_eq!(status.feeds.len(), FEEDS.len());
        }
        other => panic!("{other:?}"),
    }
    assert!(!s.is_enabled());
    assert!(
        Store::new(dir.path()).load_consent().is_none(),
        "nothing saved"
    );
    s.tick().await;
    assert!(fetcher.calls().is_empty());

    // The digest of the list that was shown enables it, and is what is saved.
    let outcome = result(
        s.handle(&enable_message(Some(current_digest()), "threat-feeds-v1"))
            .await,
    );
    assert!(matches!(outcome, ThreatFeedsOutcome::Status { status } if status.enabled));
    let saved = Store::new(dir.path()).load_consent().unwrap();
    assert_eq!(saved.feeds_digest, current_digest());
}

#[tokio::test(start_paused = true)]
async fn an_enable_without_a_digest_binds_to_the_current_list() {
    // An older GUI sends none: it rendered this bridge's own status.
    let dir = tempfile::tempdir().unwrap();
    let s = Clocks::new().start(FakeFetcher::healthy(), dir.path());
    let outcome = result(s.handle(&enable_message(None, "threat-feeds-v1")).await);
    assert!(matches!(outcome, ThreatFeedsOutcome::Status { status } if status.enabled));
    assert_eq!(
        Store::new(dir.path()).load_consent().unwrap().feeds_digest,
        current_digest()
    );
}

/// The decoder checks the id; a message built in code must not get past
/// `handle` with another one.
#[tokio::test(start_paused = true)]
async fn handle_itself_refuses_another_consent_text() {
    let fetcher = FakeFetcher::healthy();
    let s = ThreatFeeds::with_clock(fetcher.clone(), None, Arc::new(|| 1_000_000));
    for id in ["connection-history-v1", "", "threat-feeds-v2"] {
        let outcome = result(s.handle(&enable_message(None, id)).await);
        assert!(
            matches!(outcome, ThreatFeedsOutcome::InvalidRequest),
            "{id:?}"
        );
        assert!(!s.is_enabled(), "{id:?}");
    }
    s.tick().await;
    assert!(fetcher.calls().is_empty());
}

// ---- empty and expired lists -----------------------------------------

#[tokio::test(start_paused = true)]
async fn a_feed_that_delists_everything_is_an_empty_list_not_an_error() {
    let fetcher = FakeFetcher::healthy();
    let s = ThreatFeeds::with_clock(fetcher.clone(), None, Arc::new(|| 1_000_000));
    s.enable().await.unwrap();
    s.tick().await;
    s.observe(&row("50.16.16.211"));
    assert_eq!(s.findings().len(), 1);

    fetcher.set(FEODO, Ok(b"# Feodo\n# nothing listed today\n".to_vec()));
    tokio::time::advance(7 * HOUR).await;
    s.tick().await;
    let status = feed(&s.status(), "feodo-ipblocklist");
    assert_eq!(status.entries, 0);
    assert_eq!(
        status.last_error, None,
        "a valid empty list is not an error"
    );
    assert!(!status.expired);
    // The delisted address no longer produces a finding.
    let before = s.findings()[0].count;
    s.observe(&row("50.16.16.211"));
    assert_eq!(s.findings()[0].count, before);
}

#[tokio::test(start_paused = true)]
async fn a_blank_body_keeps_the_old_list_and_says_the_feed_was_empty() {
    let fetcher = FakeFetcher::healthy();
    let s = ThreatFeeds::with_clock(fetcher.clone(), None, Arc::new(|| 1_000_000));
    s.enable().await.unwrap();
    s.tick().await;
    fetcher.set(FEODO, Ok(Vec::new()));
    tokio::time::advance(7 * HOUR).await;
    s.tick().await;
    let status = feed(&s.status(), "feodo-ipblocklist");
    assert_eq!(status.entries, 2, "kept until it expires");
    assert_eq!(status.last_error.as_deref(), Some("The feed was empty"));
}

#[tokio::test(start_paused = true)]
async fn a_list_that_cannot_be_refreshed_expires_and_stops_matching() {
    let fetcher = FakeFetcher::healthy();
    let s = ThreatFeeds::with_clock(fetcher.clone(), None, Arc::new(|| 1_000_000));
    s.enable().await.unwrap();
    s.tick().await;
    assert_eq!(MAX_LIST_AGE, 3 * DAY);
    assert_eq!(s.status().max_list_age_secs, 3 * 24 * 3600);
    fetcher.fail_all("Couldn't download the list");

    // Failing for two days: the old list is still used, and said to be.
    for _ in 0..12 {
        tokio::time::advance(4 * HOUR).await;
        s.tick().await;
    }
    let status = feed(&s.status(), "feodo-ipblocklist");
    assert!(!status.expired && status.entries == 2);
    s.observe(&row("50.16.16.211"));
    assert_eq!(s.findings().len(), 1);

    // Past three days: dropped, truthfully.
    for _ in 0..8 {
        tokio::time::advance(4 * HOUR).await;
        s.tick().await;
    }
    let status = feed(&s.status(), "feodo-ipblocklist");
    assert!(status.expired);
    assert_eq!(status.entries, 0);
    assert_eq!(
        status.last_updated_ms,
        Some(1_000_000),
        "when it was last good"
    );
    let count = s.findings()[0].count;
    s.observe(&row("50.16.16.211"));
    s.observe(&row("1.10.20.5"));
    assert_eq!(s.findings().len(), 1, "nothing new from an expired list");
    assert_eq!(s.findings()[0].count, count);

    // A good fetch brings it back.
    fetcher.set(FEODO, Ok(FEODO_BODY.as_bytes().to_vec()));
    tokio::time::advance(8 * HOUR).await;
    s.tick().await;
    let status = feed(&s.status(), "feodo-ipblocklist");
    assert!(!status.expired && status.entries == 2);
}

#[tokio::test(start_paused = true)]
async fn the_next_wake_includes_the_moment_a_list_ages_out() {
    let fetcher = FakeFetcher::healthy();
    let s = ThreatFeeds::with_clock(fetcher.clone(), None, Arc::new(|| 1_000_000));
    s.enable().await.unwrap();
    let t0 = tokio::time::Instant::now();
    s.tick().await;
    fetcher.fail_all("down");
    // Walk to just before the end of day three, one failing retry at a time.
    let mut wake = s.tick().await.unwrap();
    while t0 + MAX_LIST_AGE - HOUR > wake {
        tokio::time::advance(wake - tokio::time::Instant::now()).await;
        wake = s.tick().await.unwrap();
    }
    assert!(
        wake <= t0 + MAX_LIST_AGE,
        "the loop must wake no later than the expiry"
    );
}

#[tokio::test(start_paused = true)]
async fn an_expired_specific_entry_does_not_shadow_a_live_broader_one() {
    let fetcher = FakeFetcher::healthy();
    // Feodo lists a /24 inside the /20 that Spamhaus DROP lists.
    fetcher.set(FEODO, Ok(b"1.10.16.0/24\n".to_vec()));
    let s = ThreatFeeds::with_clock(fetcher.clone(), None, Arc::new(|| 1_000_000));
    s.enable().await.unwrap();
    s.tick().await;
    s.observe(&row("1.10.16.9"));
    assert_eq!(s.findings()[0].feed_id, "feodo-ipblocklist");

    fetcher.set(FEODO, Err("down".into()));
    for _ in 0..20 {
        tokio::time::advance(4 * HOUR).await;
        s.tick().await;
    }
    assert!(feed(&s.status(), "feodo-ipblocklist").expired);
    assert!(!feed(&s.status(), "spamhaus-drop-v4").expired);
    s.observe(&row("1.10.16.77"));
    let found = s.findings();
    let hit = found
        .iter()
        .find(|f| f.connection.dst_ip == "1.10.16.77")
        .expect("the live broader entry still matches");
    assert_eq!(hit.feed_id, "spamhaus-drop-v4");
}

#[tokio::test(start_paused = true)]
async fn a_cached_list_that_is_too_old_or_from_the_future_is_not_loaded() {
    for fetched_ago_ms in [
        MAX_LIST_AGE.as_millis() as i64 + 60_000,
        2 * MAX_LIST_AGE.as_millis() as i64,
        -86_400_000, // from tomorrow
    ] {
        let dir = tempfile::tempdir().unwrap();
        let clocks = Clocks::new();
        save_consent(dir.path(), &current_digest());
        std::fs::write(
            dir.path().join("threat-feeds/feodo-ipblocklist.json"),
            format!(
                r#"{{"fetchedMs":{},"list":"50.16.16.211\n"}}"#,
                START_MS - fetched_ago_ms
            ),
        )
        .unwrap();
        let fetcher = FakeFetcher::healthy();
        let s = clocks.start(fetcher.clone(), dir.path());
        let status = feed(&s.status(), "feodo-ipblocklist");
        assert!(status.expired, "{fetched_ago_ms}");
        assert_eq!(status.entries, 0);
        s.observe(&row("50.16.16.211"));
        assert!(s.findings().is_empty(), "an old list matches nothing");
        s.tick().await;
        assert_eq!(fetcher.call_count(FEODO), 1, "and it is fetched again");
        assert!(!feed(&s.status(), "feodo-ipblocklist").expired);
    }
}

#[tokio::test(start_paused = true)]
async fn an_empty_list_is_saved_and_loaded_as_an_empty_list() {
    let dir = tempfile::tempdir().unwrap();
    let clocks = Clocks::new();
    let fetcher = FakeFetcher::healthy();
    fetcher.set(FEODO, Ok(b"# none\n".to_vec()));
    let s = clocks.start(fetcher.clone(), dir.path());
    s.enable().await.unwrap();
    s.tick().await;
    let restarted = clocks.start(fetcher.clone(), dir.path());
    let status = feed(&restarted.status(), "feodo-ipblocklist");
    assert_eq!(status.entries, 0);
    assert_eq!(status.last_updated_ms, Some(START_MS), "its time survived");
    assert!(!status.expired);
}

// ---- the one-an-hour limit across off, restart and on ----------------

#[tokio::test(start_paused = true)]
async fn off_a_restart_and_on_still_waits_out_the_hour() {
    let dir = tempfile::tempdir().unwrap();
    let clocks = Clocks::new();
    let fetcher = FakeFetcher::healthy();
    let first = clocks.start(fetcher.clone(), dir.path());
    first.enable().await.unwrap();
    first.tick().await;
    assert_eq!(fetcher.calls().len(), 3);
    first.disable().await.unwrap();
    drop(first);

    // Ten minutes later a new process is started (still off) and turned on.
    clocks.advance(10 * Duration::from_secs(60)).await;
    let second = clocks.start(fetcher.clone(), dir.path());
    assert!(!second.status().enabled);
    second.enable().await.unwrap();
    second.tick().await;
    assert_eq!(
        fetcher.calls().len(),
        3,
        "no feed is asked again inside the hour"
    );

    clocks.advance(51 * Duration::from_secs(60)).await;
    // Halfway through the next pass (the first feed done, the others not
    // yet) the saved attempts still hold every feed: the file is written back
    // whole, so an attempt forgotten in memory would be lost on disk.
    let parked = second.park_at(Stage::BeforePersist);
    let running = spawn_tick(&second).await;
    parked.reached.notified().await;
    let ids: Vec<_> = FEEDS.iter().map(|f| f.id).collect();
    let attempts = Store::new(dir.path()).load_attempts(&ids);
    assert!(attempts.iter().all(Option::is_some), "{attempts:?}");
    parked.resume.notify_one();
    running.await.unwrap();
    assert_eq!(
        fetcher.calls().len(),
        6,
        "an hour after the first, every feed"
    );
}

#[tokio::test(start_paused = true)]
async fn off_and_on_in_one_process_keeps_every_saved_attempt_when_the_file_is_rewritten() {
    let dir = tempfile::tempdir().unwrap();
    let clocks = Clocks::new();
    let fetcher = FakeFetcher::healthy();
    let s = clocks.start(fetcher.clone(), dir.path());
    s.enable().await.unwrap();
    s.tick().await;
    s.disable().await.unwrap();
    s.enable().await.unwrap();
    s.tick().await;
    assert_eq!(fetcher.calls().len(), 3, "still inside the hour");

    clocks.advance(61 * Duration::from_secs(60)).await;
    let parked = s.park_at(Stage::BeforePersist);
    let running = spawn_tick(&s).await;
    parked.reached.notified().await;
    let ids: Vec<_> = FEEDS.iter().map(|f| f.id).collect();
    let attempts = Store::new(dir.path()).load_attempts(&ids);
    assert!(attempts.iter().all(Option::is_some), "{attempts:?}");
    parked.resume.notify_one();
    running.await.unwrap();
}

// ---- the windows a disable can land in -------------------------------

async fn spawn_tick(s: &Arc<ThreatFeeds>) -> tokio::task::JoinHandle<()> {
    let s = s.clone();
    tokio::spawn(async move {
        s.tick().await;
    })
}

/// A disable and an enable while the matcher built from the old answer is
/// waiting to be swapped in: it belongs to the old run and must be dropped.
/// (Only the epoch comparison can tell: the feature is on again.)
#[tokio::test(start_paused = true)]
async fn a_matcher_built_before_a_disable_and_enable_is_not_swapped_in() {
    let dir = tempfile::tempdir().unwrap();
    let fetcher = FakeFetcher::healthy();
    // The other feeds answer nothing usable, so no later swap can hide a
    // stale one.
    fetcher.set(DROP4, Err("down".into()));
    fetcher.set(DROP6, Err("down".into()));
    let s = Clocks::new().start(fetcher.clone(), dir.path());
    s.enable().await.unwrap();
    let parked = s.park_at(Stage::BeforeSwap);
    let running = spawn_tick(&s).await;
    parked.reached.notified().await;

    s.disable().await.unwrap();
    s.enable().await.unwrap();
    parked.resume.notify_one();
    running.await.unwrap();

    s.observe(&row("50.16.16.211"));
    assert!(
        s.findings().is_empty(),
        "the old run's list must not match in the new run: {:?}",
        s.findings()
    );
}

/// A full disable between the in-memory commit and the file write: nothing
/// may be written afterwards.
#[tokio::test(start_paused = true)]
async fn a_disable_between_the_commit_and_the_write_leaves_no_list_behind() {
    let dir = tempfile::tempdir().unwrap();
    let fetcher = FakeFetcher::healthy();
    let s = Clocks::new().start(fetcher.clone(), dir.path());
    s.enable().await.unwrap();
    let parked = s.park_at(Stage::BeforePersist);
    let running = spawn_tick(&s).await;
    parked.reached.notified().await;
    assert_eq!(
        feed(&s.status(), "feodo-ipblocklist").entries,
        2,
        "committed"
    );

    s.disable().await.unwrap();
    parked.resume.notify_one();
    running.await.unwrap();

    let store = Store::new(dir.path());
    assert!(
        store.load_feed("feodo-ipblocklist").is_none(),
        "no list written"
    );
    assert!(store.load_consent().is_none_or(|c| !c.enabled));
    let left: Vec<_> = std::fs::read_dir(dir.path().join("threat-feeds"))
        .map(|d| {
            d.flatten()
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default();
    assert!(
        left.iter().all(|name| name == "attempts.json"),
        "only the attempt times may remain: {left:?}"
    );
    assert!(!s.is_enabled());
}
