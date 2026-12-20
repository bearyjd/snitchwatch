use std::sync::Arc;
use std::time::Duration;

use tokio::time::Instant;

use super::feeds::FEEDS;
use super::service::*;
use super::store::Store;
use super::test_support::*;
use crate::ws_messages::{ClientMessage, ServerMessage, ThreatFeedsOutcome};

const HOUR: Duration = Duration::from_secs(3600);

fn service(fetcher: &Arc<FakeFetcher>) -> Arc<ThreatFeeds> {
    ThreatFeeds::with_clock(fetcher.clone(), None, Arc::new(|| 1_000_000))
}

fn persisted(fetcher: &Arc<FakeFetcher>, dir: &std::path::Path) -> Arc<ThreatFeeds> {
    ThreatFeeds::with_clock(
        fetcher.clone(),
        Some(Store::new(dir)),
        Arc::new(|| 1_000_000),
    )
}

fn feed_status(service: &ThreatFeeds, id: &str) -> crate::ws_messages::ThreatFeedStatus {
    service
        .status()
        .feeds
        .into_iter()
        .find(|f| f.id == id)
        .unwrap()
}

#[tokio::test(start_paused = true)]
async fn off_by_default_it_fetches_nothing_matches_nothing_and_lists_the_urls() {
    let fetcher = FakeFetcher::healthy();
    let s = service(&fetcher);
    assert!(s.tick().await.is_none());
    s.observe(&row("50.16.16.211"));
    assert!(fetcher.calls().is_empty());
    assert!(s.findings().is_empty());
    let status = s.status();
    assert!(!status.enabled);
    let urls: Vec<_> = status.feeds.iter().map(|f| f.url.as_str()).collect();
    assert_eq!(urls, [FEODO, DROP4, DROP6]);
    assert!(status
        .feeds
        .iter()
        .all(|f| f.entries == 0 && f.last_updated_ms.is_none()));
    assert_eq!(status.refresh_interval_secs, 6 * 3600);
}

#[tokio::test(start_paused = true)]
async fn enabling_fetches_every_feed_once_and_new_connections_match() {
    let fetcher = FakeFetcher::healthy();
    let s = service(&fetcher);
    s.enable().await.unwrap();
    s.tick().await;
    assert_eq!(fetcher.calls().len(), 3);
    assert_eq!(feed_status(&s, "feodo-ipblocklist").entries, 2);
    assert_eq!(feed_status(&s, "spamhaus-drop-v4").entries, 1);
    assert_eq!(
        feed_status(&s, "spamhaus-drop-v4").last_updated_ms,
        Some(1_000_000)
    );

    s.observe(&row("50.16.16.211"));
    s.observe(&row("1.10.20.5"));
    s.observe(&row("2001:db8::99"));
    s.observe(&row("93.184.216.34"));
    s.observe(&row(""));
    let found = s.findings();
    assert_eq!(found.len(), 3);
    let drop = found
        .iter()
        .find(|f| f.feed_id == "spamhaus-drop-v4")
        .unwrap();
    assert_eq!(drop.feed_name, "Spamhaus DROP (IPv4)");
    assert_eq!(drop.matched_entry, "1.10.16.0/20");
    assert_eq!(drop.list_updated_ms, 1_000_000);
    assert_eq!(drop.connection.dst_ip, "1.10.20.5");
    assert_eq!(drop.connection.process, "curl");
    let host = found
        .iter()
        .find(|f| f.feed_id == "feodo-ipblocklist")
        .unwrap();
    assert_eq!(host.matched_entry, "50.16.16.211");
}

#[tokio::test(start_paused = true)]
async fn what_is_stored_for_display_is_sanitized() {
    let fetcher = FakeFetcher::healthy();
    let s = service(&fetcher);
    s.enable().await.unwrap();
    s.tick().await;
    let mut r = row("50.16.16.211");
    r.process = "<b>evil</b>\u{1b}[31m".into();
    r.process_path = Some("/tmp/<script>".into());
    r.dst_host = "a<i>b".into();
    s.observe(&r);
    let f = &s.findings()[0];
    let all = format!("{:?}", f.connection);
    assert!(!all.contains('\u{1b}'), "{all}");
    // Shown as plain text, so the characters stay as they are (no `&lt;`).
    assert_eq!(f.connection.process, "<b>evil</b>[31m");
    assert_eq!(f.connection.process_path.as_deref(), Some("/tmp/<script>"));
    assert_eq!(f.connection.dst_host, "a<i>b");
}

#[tokio::test(start_paused = true)]
async fn text_with_an_ampersand_or_look_alike_characters_is_shown_literally_and_capped() {
    let fetcher = FakeFetcher::healthy();
    let s = service(&fetcher);
    s.enable().await.unwrap();
    s.tick().await;
    let mut r = row("50.16.16.211");
    r.process = "Tom & Jerry <x>".into();
    r.dst_host = format!("ev\u{2028}il\u{200b}.\u{202e}test{}", "x".repeat(400));
    s.observe(&r);
    let f = &s.findings()[0];
    assert_eq!(f.connection.process, "Tom & Jerry <x>");
    assert!(f.connection.dst_host.starts_with("evil.test"));
    assert_eq!(f.connection.dst_host.chars().count(), 253 + 1);
    assert!(f.connection.dst_host.ends_with('…'));
}

#[tokio::test(start_paused = true)]
async fn a_failed_garbage_or_empty_refresh_keeps_the_previous_good_list() {
    let fetcher = FakeFetcher::healthy();
    let s = service(&fetcher);
    s.enable().await.unwrap();
    s.tick().await;
    for bad in [
        Err("Couldn't download the list".to_string()),
        Ok(b"\xff\xfe garbage".to_vec()),
        Ok(b"\n \r\n".to_vec()),
        Ok(b"not an ip\n".to_vec()),
        Ok(format!("{}\n10.0.0.1/8\n", FEODO_BODY).into_bytes()),
    ] {
        fetcher.set(FEODO, bad);
        tokio::time::advance(7 * HOUR + HOUR).await;
        s.tick().await;
        let status = feed_status(&s, "feodo-ipblocklist");
        assert_eq!(status.entries, 2, "the good list must survive");
        assert!(status.last_error.is_some());
        assert_eq!(status.last_updated_ms, Some(1_000_000));
        s.observe(&row("50.16.16.211"));
        assert!(!s.findings().is_empty());
    }
}

#[tokio::test(start_paused = true)]
async fn a_good_refresh_clears_the_error_and_replaces_the_list() {
    let fetcher = FakeFetcher::healthy();
    let s = service(&fetcher);
    s.enable().await.unwrap();
    fetcher.set(FEODO, Err("down".into()));
    s.tick().await;
    assert!(feed_status(&s, "feodo-ipblocklist").last_error.is_some());
    assert_eq!(feed_status(&s, "feodo-ipblocklist").entries, 0);
    fetcher.set(FEODO, Ok(b"192.0.2.55\n".to_vec()));
    tokio::time::advance(HOUR).await;
    s.tick().await;
    let status = feed_status(&s, "feodo-ipblocklist");
    assert_eq!((status.entries, status.last_error), (1, None));
    s.observe(&row("50.16.16.211"));
    assert!(s.findings().is_empty(), "the old entry is gone");
    s.observe(&row("192.0.2.55"));
    assert_eq!(s.findings().len(), 1);
}

#[tokio::test(start_paused = true)]
async fn it_refreshes_about_every_six_hours_with_jitter_and_not_before() {
    let fetcher = FakeFetcher::healthy();
    let s = service(&fetcher);
    s.enable().await.unwrap();
    let start = Instant::now();
    let next = s.tick().await.expect("a next refresh is scheduled");
    let wait = next - start;
    assert!(
        wait >= 6 * HOUR && wait <= Duration::from_secs(6 * 3600 + 6 * 3600 * 15 / 100 + 1),
        "{wait:?}"
    );

    tokio::time::advance(5 * HOUR).await;
    s.tick().await;
    assert_eq!(fetcher.call_count(FEODO), 1, "not due yet");

    tokio::time::advance(HOUR + HOUR).await;
    s.tick().await;
    assert_eq!(fetcher.call_count(FEODO), 2);
}

#[tokio::test(start_paused = true)]
async fn failures_back_off_an_hour_then_two_then_four() {
    let fetcher = FakeFetcher::healthy();
    fetcher.fail_all("down");
    let s = service(&fetcher);
    s.enable().await.unwrap();
    let mut waits = Vec::new();
    for _ in 0..5 {
        let before = Instant::now();
        let next = s.tick().await.unwrap();
        waits.push((next - before).as_secs());
        tokio::time::advance(next - before).await;
    }
    assert_eq!(waits, [3600, 2 * 3600, 4 * 3600, 4 * 3600, 4 * 3600]);
    assert_eq!(fetcher.call_count(FEODO), 5);
}

#[tokio::test(start_paused = true)]
async fn enabling_twice_does_not_refetch_and_disabling_forgets_everything() {
    let fetcher = FakeFetcher::healthy();
    let s = service(&fetcher);
    s.enable().await.unwrap();
    s.tick().await;
    s.enable().await.unwrap();
    s.tick().await;
    assert_eq!(fetcher.calls().len(), 3);
    s.observe(&row("50.16.16.211"));
    assert_eq!(s.findings().len(), 1);

    s.disable().await.unwrap();
    assert!(!s.status().enabled);
    assert!(s.findings().is_empty());
    assert!(s
        .status()
        .feeds
        .iter()
        .all(|f| f.entries == 0 && f.last_updated_ms.is_none()));
    s.observe(&row("50.16.16.211"));
    assert!(s.findings().is_empty());
    tokio::time::advance(20 * HOUR).await;
    assert!(s.tick().await.is_none());
    assert_eq!(fetcher.calls().len(), 3, "no fetch while off");

    s.enable().await.unwrap();
    s.tick().await;
    assert_eq!(fetcher.calls().len(), 6);
}

#[tokio::test(start_paused = true)]
async fn a_finding_made_while_a_refresh_is_in_flight_is_not_lost_or_duplicated() {
    let fetcher = FakeFetcher::healthy();
    let s = service(&fetcher);
    s.enable().await.unwrap();
    s.tick().await;
    s.observe(&row("50.16.16.211"));
    tokio::time::advance(8 * HOUR).await;
    s.tick().await;
    s.observe(&row("50.16.16.211"));
    let found = s.findings();
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].count, 2);
}

#[tokio::test(start_paused = true)]
async fn consent_and_lists_survive_a_restart_and_disable_removes_them() {
    let dir = tempfile::tempdir().unwrap();
    let fetcher = FakeFetcher::healthy();
    let first = persisted(&fetcher, dir.path());
    assert!(!first.status().enabled);
    first.enable().await.unwrap();
    first.tick().await;
    assert!(first.status().persistent);

    // A new process: enabled, lists loaded from disk without a fetch.
    let before = fetcher.calls().len();
    let second = persisted(&fetcher, dir.path());
    assert!(second.status().enabled);
    assert_eq!(feed_status(&second, "feodo-ipblocklist").entries, 2);
    second.observe(&row("50.16.16.211"));
    assert_eq!(second.findings().len(), 1);
    assert_eq!(fetcher.calls().len(), before);

    second.disable().await.unwrap();
    let third = persisted(&fetcher, dir.path());
    assert!(!third.status().enabled);
    // Every list and the choice are gone; only the attempt times stay (they
    // keep the one-an-hour limit across an off and an on).
    let left: Vec<_> = std::fs::read_dir(dir.path().join("threat-feeds"))
        .map(|d| d.flatten().map(|e| e.file_name()).collect())
        .unwrap_or_default();
    assert_eq!(left, ["attempts.json"], "{left:?}");
}

#[tokio::test(start_paused = true)]
async fn a_corrupt_cache_or_a_changed_consent_is_ignored_not_trusted() {
    let dir = tempfile::tempdir().unwrap();
    let fetcher = FakeFetcher::healthy();
    let first = persisted(&fetcher, dir.path());
    first.enable().await.unwrap();
    first.tick().await;
    let feodo = dir.path().join("threat-feeds/feodo-ipblocklist.json");
    assert!(feodo.exists());
    std::fs::write(&feodo, b"{ not json").unwrap();
    let again = persisted(&fetcher, dir.path());
    assert!(again.status().enabled);
    assert_eq!(
        feed_status(&again, "feodo-ipblocklist").entries,
        0,
        "ignored, refetched later"
    );
    assert_eq!(feed_status(&again, "spamhaus-drop-v4").entries, 1);

    let state = dir.path().join("threat-feeds/state.json");
    std::fs::write(
        &state,
        format!(
            r#"{{"enabled":true,"consentTextId":"old-text","acceptedMs":1,"feedsDigest":"{}"}}"#,
            super::consent::current_digest()
        )
        .as_bytes(),
    )
    .unwrap();
    let changed = persisted(&fetcher, dir.path());
    assert!(
        !changed.status().enabled,
        "consent for other wording is not consent"
    );
}

#[tokio::test(start_paused = true)]
async fn requests_are_answered_to_the_asker_with_a_status_or_the_findings() {
    let fetcher = FakeFetcher::healthy();
    let s = service(&fetcher);
    let reply = |message: ServerMessage| match message {
        ServerMessage::ThreatFeedsResult {
            request_id,
            outcome,
        } => (request_id, outcome),
        other => panic!("{other:?}"),
    };
    let (id, outcome) = reply(
        s.handle(&ClientMessage::ThreatFeedsStatus {
            request_id: "a".into(),
        })
        .await,
    );
    assert_eq!(id, "a");
    assert!(matches!(outcome, ThreatFeedsOutcome::Status { status } if !status.enabled));

    let (_, outcome) = reply(
        s.handle(&ClientMessage::ThreatFeedsEnable {
            request_id: "b".into(),
            consent_text_id: "threat-feeds-v1".into(),
            feeds_digest: None,
        })
        .await,
    );
    assert!(matches!(outcome, ThreatFeedsOutcome::Status { status } if status.enabled));
    s.tick().await;
    s.observe(&row("50.16.16.211"));
    let (_, outcome) = reply(
        s.handle(&ClientMessage::ThreatFeedsFindings {
            request_id: "c".into(),
        })
        .await,
    );
    match outcome {
        ThreatFeedsOutcome::Findings {
            findings,
            cap,
            status,
        } => {
            assert_eq!((findings.len(), cap), (1, 200));
            assert!(status.enabled);
        }
        other => panic!("{other:?}"),
    }
    let (_, outcome) = reply(
        s.handle(&ClientMessage::ThreatFeedsDisable {
            request_id: "d".into(),
        })
        .await,
    );
    assert!(matches!(outcome, ThreatFeedsOutcome::Status { status } if !status.enabled));
    let (_, outcome) = reply(
        s.handle(&ClientMessage::ThreatFeedsFindings {
            request_id: "e".into(),
        })
        .await,
    );
    assert!(
        matches!(outcome, ThreatFeedsOutcome::Findings { findings, .. } if findings.is_empty())
    );
}

#[tokio::test(start_paused = true)]
async fn a_store_that_cannot_be_written_refuses_to_enable() {
    let dir = tempfile::tempdir().unwrap();
    let blocked = dir.path().join("threat-feeds");
    std::fs::write(&blocked, b"a file where the folder should be").unwrap();
    let fetcher = FakeFetcher::healthy();
    let s = persisted(&fetcher, dir.path());
    assert!(s.enable().await.is_err());
    assert!(!s.status().enabled);
    s.tick().await;
    assert!(fetcher.calls().is_empty());
}

#[test]
fn the_feed_table_has_unique_ids_and_https_urls() {
    let mut ids: Vec<_> = FEEDS.iter().map(|f| f.id).collect();
    ids.sort_unstable();
    ids.dedup();
    assert_eq!(ids.len(), FEEDS.len());
    assert!(FEEDS.iter().all(|f| f.url.starts_with("https://")));
}

/// Spamhaus asks for no more than one automatic fetch an hour: turning the
/// switch off and on again must not be a way around that.
#[tokio::test(start_paused = true)]
async fn turning_it_off_and_on_again_never_refetches_a_feed_within_the_hour() {
    let fetcher = FakeFetcher::healthy();
    let s = service(&fetcher);
    s.enable().await.unwrap();
    s.tick().await;
    assert_eq!(fetcher.calls().len(), 3);

    for _ in 0..3 {
        s.disable().await.unwrap();
        s.enable().await.unwrap();
        let next = s.tick().await.expect("on, so a next try is scheduled");
        assert_eq!(fetcher.calls().len(), 3, "no new call within the hour");
        assert!(next - Instant::now() <= HOUR);
        tokio::time::advance(Duration::from_secs(60)).await;
    }

    // Once the hour since each attempt has passed, it fetches again.
    tokio::time::advance(HOUR).await;
    s.tick().await;
    assert_eq!(fetcher.calls().len(), 6);
}
