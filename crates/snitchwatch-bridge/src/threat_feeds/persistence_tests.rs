//! What survives a restart, a crash and a failed "forget": the one-fetch-an-
//! hour limit, the saved choice, and the files. Wall clock and tokio clock
//! are moved together by [`Clocks`]; nothing sleeps.

use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::Arc;
use std::time::Duration;

use tokio::sync::{Notify, Semaphore};

use super::consent::current_digest;
use super::feeds::FEEDS;
use super::fetch::ThreatFeedFetch;
use super::schedule::{gap_after, startup_delay, Attempt, REFRESH_INTERVAL};
use super::service::*;
use super::store::{Consent, Leftover, Store};
use super::test_support::*;
use crate::ws_messages::{ClientMessage, ServerMessage, ThreatFeedsOutcome};

const MINUTE: Duration = Duration::from_secs(60);
pub(super) const START_MS: i64 = 1_700_000_000_000;

pub(super) struct Clocks(Arc<AtomicI64>);

impl Clocks {
    pub(super) fn new() -> Self {
        Clocks(Arc::new(AtomicI64::new(START_MS)))
    }
    pub(super) fn now_ms(&self) -> i64 {
        self.0.load(Ordering::SeqCst)
    }
    pub(super) fn clock(&self) -> Clock {
        let ms = self.0.clone();
        Arc::new(move || ms.load(Ordering::SeqCst))
    }
    pub(super) async fn advance(&self, by: Duration) {
        self.0
            .fetch_add(i64::try_from(by.as_millis()).unwrap(), Ordering::SeqCst);
        tokio::time::advance(by).await;
    }
    /// A new process over the same folder.
    pub(super) fn start(
        &self,
        fetcher: Arc<dyn ThreatFeedFetch>,
        dir: &std::path::Path,
    ) -> Arc<ThreatFeeds> {
        ThreatFeeds::with_clock(fetcher, Some(Store::new(dir)), self.clock())
    }
}

fn ids() -> Vec<&'static str> {
    FEEDS.iter().map(|f| f.id).collect()
}

fn consent(store: &Store) {
    store
        .save_consent(&Consent {
            enabled: true,
            consent_text_id: "threat-feeds-v1".into(),
            accepted_ms: 1,
            feeds_digest: current_digest(),
        })
        .unwrap();
}

fn attempted(store: &Store, attempt_ms: i64, failures: u32) {
    let all = vec![
        Some(Attempt {
            attempt_ms,
            failures
        });
        FEEDS.len()
    ];
    store.save_attempts(&ids(), &all).unwrap();
}

/// A fetcher that never answers, and says when it was asked.
struct Hang(Arc<Notify>);

#[async_trait::async_trait]
impl ThreatFeedFetch for Hang {
    async fn fetch(&self, _url: &str) -> Result<Vec<u8>, String> {
        self.0.notify_one();
        std::future::pending().await
    }
}

/// A fetcher that waits until released, then answers like the healthy one.
struct Gated {
    inner: Arc<FakeFetcher>,
    entered: Arc<Notify>,
    release: Arc<Semaphore>,
}

#[async_trait::async_trait]
impl ThreatFeedFetch for Gated {
    async fn fetch(&self, url: &str) -> Result<Vec<u8>, String> {
        self.entered.notify_one();
        self.release.acquire().await.unwrap().forget();
        self.inner.fetch(url).await
    }
}

#[tokio::test(start_paused = true)]
async fn a_restart_right_after_a_failed_attempt_waits_out_the_backoff() {
    let dir = tempfile::tempdir().unwrap();
    let clocks = Clocks::new();
    let store = Store::new(dir.path());
    consent(&store);
    attempted(&store, clocks.now_ms() - 5 * 60_000, 1);
    let fetcher = FakeFetcher::healthy();
    let s = clocks.start(fetcher.clone(), dir.path());
    assert!(s.status().enabled, "the saved choice still holds");

    let next = s.tick().await.expect("a retry is scheduled");
    assert!(fetcher.calls().is_empty(), "five minutes after a failure");
    let wait = next - tokio::time::Instant::now();
    assert!(wait > 54 * MINUTE && wait <= 55 * MINUTE, "{wait:?}");

    clocks.advance(54 * MINUTE).await;
    s.tick().await;
    assert!(fetcher.calls().is_empty(), "still inside the hour");
    clocks.advance(2 * MINUTE).await;
    s.tick().await;
    assert_eq!(fetcher.calls().len(), 3, "after the hour, every feed");
}

#[tokio::test(start_paused = true)]
async fn a_crash_looping_bridge_fetches_each_feed_once_an_hour() {
    let dir = tempfile::tempdir().unwrap();
    let clocks = Clocks::new();
    let fetcher = FakeFetcher::healthy();
    fetcher.fail_all("down");
    let first = clocks.start(fetcher.clone(), dir.path());
    first.enable().await.unwrap();
    first.tick().await;
    assert_eq!(fetcher.calls().len(), 3);
    drop(first);

    // A restart every two minutes for 50 minutes, as under RestartSec=2s
    // with no start limit but with a slow start-up.
    for _ in 0..25 {
        clocks.advance(2 * MINUTE).await;
        let again = clocks.start(fetcher.clone(), dir.path());
        assert!(again.status().enabled);
        again.tick().await;
    }
    assert_eq!(fetcher.calls().len(), 3, "no feed was asked again");

    clocks.advance(11 * MINUTE).await;
    let after = clocks.start(fetcher.clone(), dir.path());
    after.tick().await;
    assert_eq!(fetcher.calls().len(), 6, "an hour on, one more try each");
    // Two failures in a row: the next wait is two hours, kept across restarts.
    clocks.advance(90 * MINUTE).await;
    let later = clocks.start(fetcher.clone(), dir.path());
    later.tick().await;
    assert_eq!(fetcher.calls().len(), 6);
}

#[tokio::test(start_paused = true)]
async fn the_attempt_is_saved_before_the_request_so_a_kill_mid_request_counts() {
    let dir = tempfile::tempdir().unwrap();
    let clocks = Clocks::new();
    let asked = Arc::new(Notify::new());
    let hung = clocks.start(Arc::new(Hang(asked.clone())), dir.path());
    hung.enable().await.unwrap();
    // The process dies while the first request is still out.
    let outcome = tokio::time::timeout(5 * MINUTE, hung.tick()).await;
    assert!(outcome.is_err(), "the request never finished");
    asked.notified().await;
    drop(hung);

    let fetcher = FakeFetcher::healthy();
    clocks.advance(MINUTE).await;
    let restarted = clocks.start(fetcher.clone(), dir.path());
    restarted.tick().await;
    assert!(
        fetcher.calls().len() <= 2,
        "the feed that was in flight is not asked again within the hour: {:?}",
        fetcher.calls()
    );
    assert!(!fetcher.calls().contains(&FEODO.to_owned()));
}

#[tokio::test(start_paused = true)]
async fn an_attempt_time_in_the_future_counts_as_just_now() {
    let dir = tempfile::tempdir().unwrap();
    let clocks = Clocks::new();
    let store = Store::new(dir.path());
    consent(&store);
    attempted(&store, clocks.now_ms() + 86_400_000, 0);
    let fetcher = FakeFetcher::healthy();
    let s = clocks.start(fetcher.clone(), dir.path());
    s.tick().await;
    assert!(fetcher.calls().is_empty());
    clocks.advance(61 * MINUTE).await;
    s.tick().await;
    assert_eq!(fetcher.calls().len(), 3);
}

#[tokio::test(start_paused = true)]
async fn a_tampered_list_time_neither_panics_nor_counts_as_fresh() {
    for fetched in [i64::MIN, i64::MAX, -1] {
        let dir = tempfile::tempdir().unwrap();
        let clocks = Clocks::new();
        let store = Store::new(dir.path());
        consent(&store);
        let folder = dir.path().join("threat-feeds");
        std::fs::write(
            folder.join("feodo-ipblocklist.json"),
            format!(r#"{{"fetchedMs":{fetched},"list":"50.16.16.211\n"}}"#),
        )
        .unwrap();
        let fetcher = FakeFetcher::healthy();
        let s = clocks.start(fetcher.clone(), dir.path());
        s.tick().await;
        assert_eq!(
            fetcher.call_count(FEODO),
            1,
            "a list from {fetched} is stale, so it is fetched again"
        );
    }
}

#[test]
fn the_schedule_takes_the_later_of_the_list_age_and_the_attempt_gap() {
    let now = START_MS;
    let ago = |m: i64| now - m * 60_000;
    let at = |m: i64, failures| {
        Some(Attempt {
            attempt_ms: ago(m),
            failures,
        })
    };
    // Nothing saved: due now.
    assert_eq!(startup_delay(now, None, None), None);
    // A fresh list: due when it is six hours old.
    assert_eq!(
        startup_delay(now, Some(ago(60)), None),
        Some(REFRESH_INTERVAL - 60 * MINUTE)
    );
    // A stale list but a recent failure: wait out the backoff.
    assert_eq!(
        startup_delay(now, Some(ago(600)), at(5, 1)),
        Some(55 * MINUTE)
    );
    assert_eq!(startup_delay(now, None, at(30, 2)), Some(90 * MINUTE));
    // Past the backoff: due.
    assert_eq!(startup_delay(now, None, at(61, 1)), None);
    // Odd times never panic.
    assert_eq!(startup_delay(i64::MIN, Some(i64::MAX), None), None);
    assert_eq!(startup_delay(i64::MAX, Some(i64::MIN), None), None);
    assert_eq!(
        startup_delay(
            now,
            None,
            Some(Attempt {
                attempt_ms: i64::MAX,
                failures: u32::MAX
            })
        ),
        Some(gap_after(u32::MAX))
    );
    assert_eq!(gap_after(0), Duration::from_secs(3600));
    assert_eq!(gap_after(1), Duration::from_secs(3600));
    assert_eq!(gap_after(2), Duration::from_secs(7200));
    assert_eq!(gap_after(9), Duration::from_secs(4 * 3600));
}

#[tokio::test(start_paused = true)]
async fn a_failed_disable_still_leaves_the_choice_off_after_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    let clocks = Clocks::new();
    let fetcher = FakeFetcher::healthy();
    let s = clocks.start(fetcher.clone(), dir.path());
    s.enable().await.unwrap();
    s.tick().await;
    // Something the service did not write keeps the folder from being removed.
    std::fs::create_dir(dir.path().join("threat-feeds/stray")).unwrap();

    assert_eq!(s.disable().await, Err(Leftover::Files));
    assert!(!s.status().enabled);
    assert!(s.findings().is_empty());
    let after_restart = clocks.start(fetcher.clone(), dir.path());
    assert!(
        !after_restart.status().enabled,
        "a saved choice that says off must not turn itself back on"
    );
}

#[tokio::test(start_paused = true)]
async fn the_reply_to_an_incomplete_disable_says_the_choice_is_off_but_files_remain() {
    let dir = tempfile::tempdir().unwrap();
    let clocks = Clocks::new();
    let s = clocks.start(FakeFetcher::healthy(), dir.path());
    s.enable().await.unwrap();
    std::fs::create_dir(dir.path().join("threat-feeds/stray")).unwrap();
    let reply = s
        .handle(&ClientMessage::ThreatFeedsDisable {
            request_id: "d".into(),
        })
        .await;
    match reply {
        ServerMessage::ThreatFeedsResult {
            outcome:
                ThreatFeedsOutcome::DisableIncomplete {
                    status,
                    choice_saved_off,
                },
            ..
        } => {
            assert!(!status.enabled);
            assert!(choice_saved_off);
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn forgetting_reports_a_choice_it_could_not_turn_off() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let store = Store::new(dir.path());
    consent(&store);
    let folder = dir.path().join("threat-feeds");
    std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o500)).unwrap();
    let writable = std::fs::File::create(folder.join("probe")).is_ok();
    let result = store.forget_all();
    std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o700)).unwrap();
    if writable {
        return; // running as a user that ignores modes (root): nothing to prove
    }
    assert_eq!(result, Err(Leftover::Choice));
    assert!(
        store.load_consent().is_some_and(|c| c.enabled),
        "the choice really is still on disk, so the answer must say so"
    );
}

#[test]
fn forgetting_never_follows_a_link_to_another_folder() {
    let dir = tempfile::tempdir().unwrap();
    let other = dir.path().join("elsewhere");
    std::fs::create_dir(&other).unwrap();
    std::fs::write(other.join("precious.txt"), b"keep").unwrap();
    std::os::unix::fs::symlink(&other, dir.path().join("threat-feeds")).unwrap();
    let store = Store::new(dir.path());
    assert!(store.remove_all().is_err());
    assert!(store.forget_all().is_err());
    assert!(other.join("precious.txt").exists());
}

#[tokio::test(start_paused = true)]
async fn a_refresh_in_flight_when_it_is_disabled_leaves_no_file_behind() {
    let dir = tempfile::tempdir().unwrap();
    let clocks = Clocks::new();
    let (entered, release) = (Arc::new(Notify::new()), Arc::new(Semaphore::new(0)));
    let fetcher: Arc<dyn ThreatFeedFetch> = Arc::new(Gated {
        inner: FakeFetcher::healthy(),
        entered: entered.clone(),
        release: release.clone(),
    });
    let s = clocks.start(fetcher, dir.path());
    s.enable().await.unwrap();
    let running = tokio::spawn({
        let s = s.clone();
        async move { s.tick().await }
    });
    entered.notified().await;

    s.disable().await.unwrap();
    release.add_permits(10);
    running.await.unwrap();

    assert!(!s.status().enabled);
    assert!(
        s.status().feeds.iter().all(|f| f.entries == 0),
        "the answer that arrived after disable is thrown away"
    );
    s.observe(&row("50.16.16.211"));
    assert!(s.findings().is_empty());
    let left: Vec<_> = std::fs::read_dir(dir.path().join("threat-feeds"))
        .map(|d| d.flatten().map(|e| e.file_name()).collect())
        .unwrap_or_default();
    // Only the attempt times (the GET that was already out did go) remain:
    // no list, no saved choice.
    assert_eq!(left, ["attempts.json"], "files after disable: {left:?}");
    assert!(
        !clocks
            .start(FakeFetcher::healthy(), dir.path())
            .status()
            .enabled
    );
}

/// Off and on again while a request is out: the old answer belongs to the
/// old run and must not land in the new one.
#[tokio::test(start_paused = true)]
async fn an_answer_from_before_a_disable_and_enable_is_not_used() {
    let dir = tempfile::tempdir().unwrap();
    let clocks = Clocks::new();
    let (entered, release) = (Arc::new(Notify::new()), Arc::new(Semaphore::new(0)));
    let fetcher: Arc<dyn ThreatFeedFetch> = Arc::new(Gated {
        inner: FakeFetcher::healthy(),
        entered: entered.clone(),
        release: release.clone(),
    });
    let s = clocks.start(fetcher, dir.path());
    s.enable().await.unwrap();
    let running = tokio::spawn({
        let s = s.clone();
        async move { s.tick().await }
    });
    entered.notified().await;
    s.disable().await.unwrap();
    s.enable().await.unwrap();
    release.add_permits(10);
    running.await.unwrap();

    let feodo = s
        .status()
        .feeds
        .into_iter()
        .find(|f| f.id == "feodo-ipblocklist")
        .unwrap();
    assert_eq!(feodo.entries, 0, "the old answer was not applied");
    assert!(feodo.last_updated_ms.is_none());
}

#[tokio::test(start_paused = true)]
async fn enable_and_disable_at_the_same_time_leave_memory_and_disk_agreeing() {
    for _ in 0..20 {
        let dir = tempfile::tempdir().unwrap();
        let clocks = Clocks::new();
        let s = clocks.start(FakeFetcher::healthy(), dir.path());
        let _ = tokio::join!(s.enable(), s.disable());
        let on_disk = clocks
            .start(FakeFetcher::healthy(), dir.path())
            .status()
            .enabled;
        assert_eq!(s.status().enabled, on_disk, "memory and disk disagree");
        let _ = tokio::join!(s.disable(), s.enable());
        let on_disk = clocks
            .start(FakeFetcher::healthy(), dir.path())
            .status()
            .enabled;
        assert_eq!(s.status().enabled, on_disk, "memory and disk disagree");
    }
}

/// After a restart, switching it off and on again must not be a way around
/// the saved attempt either.
#[tokio::test(start_paused = true)]
async fn off_and_on_right_after_a_restart_still_waits_for_the_saved_attempt() {
    let dir = tempfile::tempdir().unwrap();
    let clocks = Clocks::new();
    let store = Store::new(dir.path());
    consent(&store);
    attempted(&store, clocks.now_ms() - 5 * 60_000, 1);
    let fetcher = FakeFetcher::healthy();
    let s = clocks.start(fetcher.clone(), dir.path());
    s.disable().await.unwrap();
    s.enable().await.unwrap();
    s.tick().await;
    assert!(fetcher.calls().is_empty(), "{:?}", fetcher.calls());
    clocks.advance(56 * MINUTE).await;
    s.tick().await;
    assert_eq!(fetcher.calls().len(), 3);
}
