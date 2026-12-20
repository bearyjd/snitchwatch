//! The writer task end to end: real channels, a real file, gates instead of
//! sleeps. The writer is held at a gate while the test arranges what is
//! queued, then released.

use super::tests::{clock, rec, NOW};
use super::*;
use crate::profiles::audit::{Ring, AUDIT_FILE_NAME};
use crate::profiles::audit_writer_gates::{Gate, Gates, Held};
use std::future::Future;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::time::Duration;

pub(super) const CANARY: &str = "canary-ssid-7f3a";
const CANARY_2: &str = "canary-ssid-9c1e";
pub(super) const CONSENT: &str = "profile-audit-networks-v1";

pub(super) async fn within<T>(work: impl Future<Output = T>) -> T {
    tokio::time::timeout(Duration::from_secs(20), work)
        .await
        .expect("the writer answered in time")
}

pub(super) fn path_in(dir: &tempfile::TempDir) -> PathBuf {
    dir.path().join(AUDIT_FILE_NAME)
}

pub(super) fn gated(top: &Held) -> Gates {
    Gates {
        top: Some(top.share()),
        ..Default::default()
    }
}

pub(super) fn start(path: &Path, gates: Gates) -> (AuditHandle, JoinHandle<()>) {
    let store = AuditStore::load(path.to_path_buf(), NOW);
    let (handle, mut writer, receivers) = build(store, clock());
    writer.gates = gates;
    (handle, tokio::spawn(writer.run(receivers)))
}

/// Ends the writer (it flushes) so the file can be read.
pub(super) async fn stop(handle: AuditHandle, join: JoinHandle<()>) {
    drop(handle);
    within(join).await.unwrap();
}

pub(super) async fn page(handle: &AuditHandle) -> PageReply {
    within(handle.read(None, 100).unwrap().wait())
        .await
        .unwrap()
}

pub(super) fn ring_of(path: &Path) -> Ring {
    Ring::parse(&std::fs::read(path).unwrap(), NOW).unwrap()
}

pub(super) fn text_of(path: &Path) -> String {
    String::from_utf8_lossy(&std::fs::read(path).unwrap()).into_owned()
}

/// A file with recording on and `networks` as its records' network ids.
pub(super) fn seed(path: &Path, networks: &[Option<&str>]) {
    let mut store = AuditStore::load(path.to_path_buf(), NOW);
    store.ring_mut().set_network_ids(NetworkIds {
        enabled: true,
        consent_text_id: Some(CONSENT.into()),
        accepted_ms: Some(1),
        accepted_by_uid: Some(7),
    });
    for network in networks {
        store
            .ring_mut()
            .push(rec(Kind::Activated, network.as_deref()), NOW);
    }
    store.save(NOW);
    assert!(store.persistent());
}

pub(super) fn networks_of(reply: &PageReply) -> Vec<Option<String>> {
    reply
        .page
        .records
        .iter()
        .map(|r| r.network.clone())
        .collect()
}

#[tokio::test]
async fn an_enable_held_behind_a_disable_does_not_turn_recording_back_on() {
    let dir = tempfile::tempdir().unwrap();
    let path = path_in(&dir);
    let top = Gate::closed();
    let (handle, join) = start(&path, gated(&top));

    let enable = handle.enable_networks(Some(1), CONSENT).unwrap(); // lower E
    let disable = handle.disable_networks(Some(2)).unwrap(); // higher E
    assert!(!handle.network_mirror(), "the later disable set the mirror");
    top.open();

    let enabled = within(enable.wait()).await.unwrap();
    assert!(!enabled.settings.enabled, "the answer is the current state");
    assert_eq!(enabled.erased, None);
    let disabled = within(disable.wait()).await.unwrap();
    assert_eq!(disabled.erased, Some(true));
    assert!(!disabled.settings.enabled);
    assert!(!ring_of(&path).network_ids().enabled, "the file agrees");
    stop(handle, join).await;

    let (handle, join) = start(&path, Gates::default());
    assert!(!handle.network_mirror());
    handle.record(rec(Kind::Activated, Some(CANARY))).unwrap();
    assert_eq!(networks_of(&page(&handle).await), vec![None]);
    stop(handle, join).await;
    assert!(!text_of(&path).contains(CANARY));
}

#[tokio::test]
async fn an_enable_the_writer_already_holds_is_overtaken_by_a_disable_registered_meanwhile() {
    let dir = tempfile::tempdir().unwrap();
    let path = path_in(&dir);
    let before = Gate::closed();
    let (handle, join) = start(
        &path,
        Gates {
            before_command: Some(before.share()),
            ..Default::default()
        },
    );
    let enable = handle.enable_networks(Some(1), CONSENT).unwrap();
    before.arrived().await; // the writer holds the enable, has applied no disable
    let disable = handle.disable_networks(Some(2)).unwrap();
    before.open();

    let enabled = within(enable.wait()).await.unwrap();
    assert!(!enabled.settings.enabled, "the disable was applied first");
    assert_eq!(within(disable.wait()).await.unwrap().erased, Some(true));
    stop(handle, join).await;
    assert!(!ring_of(&path).network_ids().enabled);
}

#[tokio::test]
async fn an_enable_is_written_with_its_consent_and_flips_the_mirror_once_queued() {
    let dir = tempfile::tempdir().unwrap();
    let path = path_in(&dir);
    let (handle, join) = start(&path, Gates::default());
    assert!(!handle.network_mirror());
    let enable = handle.enable_networks(Some(1000), CONSENT).unwrap();
    assert!(handle.network_mirror());
    let answer = within(enable.wait()).await.unwrap();
    assert!(answer.settings.enabled);
    assert_eq!(answer.settings.accepted_by_uid, Some(1000));
    stop(handle, join).await;
    let saved = ring_of(&path);
    assert!(saved.network_ids().enabled);
    assert_eq!(
        saved.network_ids().consent_text_id.as_deref(),
        Some(CONSENT)
    );
}

#[tokio::test]
async fn each_disable_waiter_is_answered_by_the_application_that_covers_its_own_epoch() {
    let dir = tempfile::tempdir().unwrap();
    let write = Gate::closed();
    let (handle, join) = start(
        &path_in(&dir),
        Gates {
            in_write: Some(write.share()),
            ..Default::default()
        },
    );
    let first = handle.disable_networks(None).unwrap();
    write.arrived().await; // inside the first application's write
    let mut second = handle.disable_networks(None).unwrap();

    write.grant(1);
    assert_eq!(within(first.wait()).await.unwrap().erased, Some(true));
    write.arrived().await; // the second application has started
    assert!(
        second.try_get().is_none(),
        "answered by a write that began before it registered"
    );
    write.open();
    assert_eq!(within(second.wait()).await.unwrap().erased, Some(true));
    stop(handle, join).await;
}

#[tokio::test]
async fn a_disable_is_never_refused_for_room_and_a_refused_command_changes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let top = Gate::closed();
    let (handle, join) = start(&path_in(&dir), gated(&top));
    let clears: Vec<_> = (0..PRIORITY_CHANNEL as u32)
        .map(|uid| handle.clear(Some(uid)).unwrap())
        .collect();
    let epoch = handle.epoch();

    assert!(matches!(handle.clear(Some(9)), Err(Refused::Busy)));
    assert!(matches!(
        handle.enable_networks(Some(9), CONSENT),
        Err(Refused::Busy)
    ));
    assert_eq!(handle.epoch(), epoch, "a busy answer bumps nothing");
    assert!(!handle.network_mirror(), "and flips no mirror");

    let disable = handle.disable_networks(Some(1)).unwrap();
    top.open();
    assert_eq!(within(disable.wait()).await.unwrap().erased, Some(true));
    for clear in clears {
        assert!(within(clear.wait()).await.unwrap().cleared);
    }
    stop(handle, join).await;
}

#[tokio::test]
async fn at_most_sixteen_disable_waiters_are_kept_and_every_disable_is_answered() {
    let dir = tempfile::tempdir().unwrap();
    let top = Gate::closed();
    let (handle, join) = start(&path_in(&dir), gated(&top));
    let all: Vec<_> = (0..MAX_DISABLE_WAITERS + 4)
        .map(|_| handle.disable_networks(None).unwrap())
        .collect();
    assert_eq!(handle.shared().waiter_count(), MAX_DISABLE_WAITERS);
    // A full waiter list doesn't touch the other commands' room.
    let clear = handle.clear(None).expect("a clear is not refused");
    let enable = handle
        .enable_networks(None, CONSENT)
        .expect("nor an enable");
    top.open();
    assert!(within(clear.wait()).await.unwrap().cleared);
    assert_eq!(within(enable.wait()).await.unwrap().erased, None);
    for pending in all {
        assert_eq!(within(pending.wait()).await.unwrap().erased, Some(true));
    }
    assert_eq!(handle.shared().waiter_count(), 0);
    stop(handle, join).await;
}

#[tokio::test]
async fn a_disable_erases_the_canary_from_the_ring_the_page_and_the_file_and_keeps_every_record() {
    let dir = tempfile::tempdir().unwrap();
    let path = path_in(&dir);
    seed(&path, &[Some(CANARY), None, Some(CANARY_2)]);
    let (handle, join) = start(&path, Gates::default());
    assert!(handle.network_mirror());
    handle.record(rec(Kind::Activated, Some(CANARY))).unwrap();
    let before = page(&handle).await;
    assert!(
        networks_of(&before).contains(&Some(CANARY.to_string())),
        "control"
    );

    let disabled = within(handle.disable_networks(Some(5)).unwrap().wait())
        .await
        .unwrap();
    assert_eq!(disabled.erased, Some(true));
    let after = page(&handle).await;
    assert_eq!(after.page.records.len(), 4, "nothing was deleted");
    assert!(networks_of(&after).iter().all(Option::is_none));
    stop(handle, join).await;
    let text = text_of(&path);
    assert!(!text.contains(CANARY) && !text.contains(CANARY_2));
    assert_eq!(ring_of(&path).records().len(), 4);
}

#[tokio::test]
async fn a_stale_producer_mirror_cannot_put_a_network_id_in_the_ring_or_the_file() {
    let dir = tempfile::tempdir().unwrap();
    let path = path_in(&dir);
    let (handle, join) = start(&path, Gates::default());
    handle.shared().mirror.store(true, Ordering::SeqCst); // forced stale
    handle.record(rec(Kind::Activated, Some(CANARY))).unwrap();
    assert_eq!(networks_of(&page(&handle).await), vec![None]);
    stop(handle, join).await;
    assert!(!text_of(&path).contains(CANARY));
}

#[tokio::test]
async fn a_record_built_after_a_disable_but_read_before_it_is_still_stripped() {
    let dir = tempfile::tempdir().unwrap();
    let path = path_in(&dir);
    seed(&path, &[]);
    let after_read = Gate::closed();
    let (handle, join) = start(
        &path,
        Gates {
            after_record: Some(after_read.share()),
            ..Default::default()
        },
    );
    handle.record(rec(Kind::Activated, None)).unwrap();
    after_read.arrived().await; // the writer holds record 1, has not seen the disable
    let disable = handle.disable_networks(None).unwrap();
    handle.shared().mirror.store(true, Ordering::SeqCst); // forced stale
    handle.record(rec(Kind::Activated, Some(CANARY))).unwrap(); // built after the bump
    after_read.open();

    assert_eq!(within(disable.wait()).await.unwrap().erased, Some(true));
    assert!(networks_of(&page(&handle).await)
        .iter()
        .all(Option::is_none));
    stop(handle, join).await;
    assert!(!text_of(&path).contains(CANARY));
}

#[tokio::test]
async fn disable_record_enable_strips_the_record_built_before_the_disable() {
    let dir = tempfile::tempdir().unwrap();
    let path = path_in(&dir);
    seed(&path, &[]);
    let top = Gate::closed();
    let (handle, join) = start(&path, gated(&top));
    handle.record(rec(Kind::Activated, Some(CANARY))).unwrap(); // epoch 0, mirror on
    let disable = handle.disable_networks(None).unwrap();
    let enable = handle.enable_networks(Some(3), CONSENT).unwrap();
    handle.record(rec(Kind::Activated, Some(CANARY_2))).unwrap(); // after the enable
    top.open();

    within(disable.wait()).await.unwrap();
    assert!(within(enable.wait()).await.unwrap().settings.enabled);
    let reply = page(&handle).await;
    assert_eq!(
        networks_of(&reply),
        vec![Some(CANARY_2.to_string()), None],
        "newest first: the later record keeps its id, the earlier is stripped"
    );
    stop(handle, join).await;
    let text = text_of(&path);
    assert!(text.contains(CANARY_2) && !text.contains(CANARY));
}

#[tokio::test]
async fn a_record_built_after_a_clear_and_read_before_it_survives_after_the_cleared_record() {
    let dir = tempfile::tempdir().unwrap();
    let path = path_in(&dir);
    let after_read = Gate::closed();
    let (handle, join) = start(
        &path,
        Gates {
            after_record: Some(after_read.share()),
            ..Default::default()
        },
    );
    handle.record(rec(Kind::Activated, None)).unwrap();
    after_read.arrived().await;
    after_read.grant(1);
    assert_eq!(
        page(&handle).await.page.records.len(),
        1,
        "flushed to the ring"
    );

    handle.record(rec(Kind::Deactivated, None)).unwrap(); // built before the bump
    after_read.arrived().await; // the writer holds it
    let clear = handle.clear(Some(1000)).unwrap();
    handle.record(rec(Kind::Startup, None)).unwrap(); // built after the bump
    after_read.open();

    assert!(within(clear.wait()).await.unwrap().cleared);
    let reply = page(&handle).await;
    let kinds: Vec<_> = reply.page.records.iter().map(|r| r.kind).collect();
    assert_eq!(kinds, vec![Kind::Startup, Kind::Cleared], "newest first");
    let records = &reply.page.records;
    assert!(records[0].seq > records[1].seq, "listed after it by seq");
    assert_eq!(records[1].actor_uid, Some(1000));
    stop(handle, join).await;
    assert_eq!(ring_of(&path).records().len(), 2);
}

#[tokio::test]
async fn two_concurrent_clears_leave_one_cleared_record_the_later_one() {
    for _ in 0..25 {
        let (handle, writer, receivers) = build(AuditStore::in_memory(), clock());
        let join = tokio::spawn(writer.run(receivers));
        let pendings: Vec<_> = std::thread::scope(|scope| {
            let threads: Vec<_> = (0..2u32)
                .map(|uid| {
                    let handle = handle.clone();
                    scope.spawn(move || handle.clear(Some(uid)).unwrap())
                })
                .collect();
            threads.into_iter().map(|t| t.join().unwrap()).collect()
        });
        for pending in pendings {
            assert!(within(pending.wait()).await.unwrap().cleared);
        }
        let reply = page(&handle).await;
        assert_eq!(
            reply.page.records.len(),
            1,
            "the second clear removed the first"
        );
        assert_eq!(
            reply.page.records[0].seq, 2,
            "the later one, by epoch and seq"
        );
        stop(handle, join).await;
    }
}

#[tokio::test]
async fn a_clear_under_a_full_record_channel_still_completes_and_leaves_only_cleared() {
    let dir = tempfile::tempdir().unwrap();
    let top = Gate::closed();
    let (handle, join) = start(&path_in(&dir), gated(&top));
    for _ in 0..RECORD_CHANNEL {
        assert_eq!(
            handle.record(rec(Kind::Activated, None)),
            Ok(Offered::Queued)
        );
    }
    assert_eq!(
        handle.record(rec(Kind::Activated, None)),
        Ok(Offered::Dropped)
    );
    let clear = handle.clear(Some(1)).unwrap();
    top.open();
    assert!(within(clear.wait()).await.unwrap().cleared);
    let reply = page(&handle).await;
    assert_eq!(reply.page.records.len(), 1);
    assert_eq!(reply.page.records[0].kind, Kind::Cleared);
    assert_eq!(reply.dropped_since_load, 0, "a clear resets the counters");
    stop(handle, join).await;
}

#[tokio::test]
async fn a_clear_resets_the_drop_counters_but_a_later_drop_stays_reported() {
    let dir = tempfile::tempdir().unwrap();
    let top = Gate::closed();
    let (handle, join) = start(&path_in(&dir), gated(&top));
    for _ in 0..RECORD_CHANNEL {
        handle.record(rec(Kind::Activated, None)).unwrap();
    }
    assert_eq!(
        handle.record(rec(Kind::Activated, None)),
        Ok(Offered::Dropped)
    );
    assert_eq!(handle.dropped_since_load(), 1);
    let clear = handle.clear(None).unwrap();
    assert_eq!(handle.dropped_since_load(), 0, "reset at the Clear");
    // The channel is still full: this one is lost after the Clear.
    assert_eq!(
        handle.record(rec(Kind::Activated, None)),
        Ok(Offered::Dropped)
    );
    top.open();
    assert!(within(clear.wait()).await.unwrap().cleared);
    assert_eq!(
        page(&handle).await.dropped_since_load,
        1,
        "not wiped by the writer"
    );

    assert_eq!(
        handle.record(rec(Kind::Activated, None)),
        Ok(Offered::Queued)
    );
    let reply = page(&handle).await;
    assert_eq!(reply.page.records[0].dropped_before, Some(1));
    stop(handle, join).await;
}

#[tokio::test]
async fn a_clear_with_nothing_dropped_leaves_the_next_record_unmarked() {
    let dir = tempfile::tempdir().unwrap();
    let (handle, join) = start(&path_in(&dir), Gates::default());
    assert!(
        within(handle.clear(None).unwrap().wait())
            .await
            .unwrap()
            .cleared
    );
    handle.record(rec(Kind::Activated, None)).unwrap();
    assert_eq!(page(&handle).await.page.records[0].dropped_before, None);
    stop(handle, join).await;
}

#[tokio::test]
async fn a_full_read_channel_is_busy_and_never_takes_a_priority_slot() {
    let dir = tempfile::tempdir().unwrap();
    let top = Gate::closed();
    let (handle, join) = start(&path_in(&dir), gated(&top));
    let reads: Vec<_> = (0..READ_CHANNEL)
        .map(|_| handle.read(None, 10).unwrap())
        .collect();
    assert!(matches!(handle.read(None, 10), Err(Refused::Busy)));
    let clear = handle.clear(None).unwrap();
    top.open();
    for read in reads {
        within(read.wait()).await.unwrap();
    }
    assert!(within(clear.wait()).await.unwrap().cleared);
    stop(handle, join).await;
}

#[tokio::test]
async fn a_stalled_writer_drops_the_excess_and_the_next_record_carries_the_count() {
    let dir = tempfile::tempdir().unwrap();
    let path = path_in(&dir);
    let write = Gate::closed();
    let (handle, join) = start(
        &path,
        Gates {
            in_write: Some(write.share()),
            ..Default::default()
        },
    );
    assert_eq!(
        handle.record(rec(Kind::Activated, None)),
        Ok(Offered::Queued)
    );
    write.arrived().await; // the writer holds record 1, inside its first write
    let outcomes: Vec<_> = (0..39)
        .map(|_| handle.record(rec(Kind::Activated, None)).unwrap())
        .collect();
    let accepted = 1 + outcomes.iter().filter(|o| **o == Offered::Queued).count();
    let dropped = outcomes.iter().filter(|o| **o == Offered::Dropped).count();
    assert_eq!((accepted, dropped), (33, 7));
    assert_eq!(handle.dropped_since_load(), 7);
    write.open();

    assert_eq!(page(&handle).await.page.records.len(), 33);
    assert_eq!(
        handle.record(rec(Kind::Activated, None)),
        Ok(Offered::Queued)
    );
    let reply = page(&handle).await;
    assert_eq!(reply.page.records[0].dropped_before, Some(7));
    assert_eq!(reply.dropped_since_load, 7);
    assert_eq!(
        handle.record(rec(Kind::Activated, None)),
        Ok(Offered::Queued)
    );
    assert_eq!(page(&handle).await.page.records[0].dropped_before, None);
    stop(handle, join).await;

    let saved = ring_of(&path);
    assert_eq!(
        saved
            .records()
            .iter()
            .filter(|r| r.dropped_before == Some(7))
            .count(),
        1,
        "persisted in the file"
    );
    let (handle, join) = start(&path, Gates::default());
    assert_eq!(handle.dropped_since_load(), 0);
    assert_eq!(page(&handle).await.dropped_since_load, 0);
    stop(handle, join).await;
}

#[tokio::test]
async fn seqs_continue_from_the_loaded_file_and_start_at_one_for_a_missing_one() {
    let dir = tempfile::tempdir().unwrap();
    let path = path_in(&dir);
    let (handle, join) = start(&path, Gates::default());
    handle.record(rec(Kind::Activated, None)).unwrap();
    assert_eq!(page(&handle).await.page.records[0].seq, 1);
    stop(handle, join).await;
    let (handle, join) = start(&path, Gates::default());
    handle.record(rec(Kind::Activated, None)).unwrap();
    assert_eq!(page(&handle).await.page.records[0].seq, 2);
    stop(handle, join).await;
}

pub(super) fn write_bad_file(path: &Path) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::write(path, b"not json").unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)).unwrap();
}

#[tokio::test]
async fn a_clear_replaces_a_bridge_owned_file_that_cannot_be_used() {
    let dir = tempfile::tempdir().unwrap();
    let path = path_in(&dir);
    write_bad_file(&path);
    let (handle, join) = start(&path, Gates::default());
    assert!(!page(&handle).await.persistent);
    let answer = within(handle.clear(Some(3)).unwrap().wait()).await.unwrap();
    assert_eq!(
        answer,
        ClearAnswer {
            cleared: true,
            reason: None
        }
    );
    stop(handle, join).await;
    let saved = ring_of(&path);
    assert_eq!(saved.records().len(), 1);
    assert_eq!(saved.records()[0].kind, Kind::Cleared);
    assert!(
        !saved.network_ids().enabled,
        "a replaced file starts with it off"
    );
}

#[tokio::test]
async fn a_clear_leaves_a_symlink_or_hard_linked_file_untouched_and_says_why() {
    for hard in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let path = path_in(&dir);
        let other = dir.path().join("other");
        write_bad_file(&other);
        if hard {
            std::fs::hard_link(&other, &path).unwrap();
        } else {
            symlink(&other, &path).unwrap();
        }
        let (handle, join) = start(&path, Gates::default());
        let answer = within(handle.clear(None).unwrap().wait()).await.unwrap();
        assert_eq!(
            answer,
            ClearAnswer {
                cleared: false,
                reason: Some(CLEAR_FAILED_REASON)
            }
        );
        assert_eq!(
            page(&handle).await.page.records.len(),
            1,
            "the ring was cleared"
        );
        stop(handle, join).await;
        assert_eq!(std::fs::read(&other).unwrap(), b"not json");
        assert_eq!(
            std::fs::symlink_metadata(&path).unwrap().is_symlink(),
            !hard
        );
    }
}

#[tokio::test]
async fn a_disable_on_an_unusable_bridge_owned_file_replaces_it_with_a_cleared_record() {
    let dir = tempfile::tempdir().unwrap();
    let path = path_in(&dir);
    write_bad_file(&path);
    let (handle, join) = start(&path, Gates::default());
    let answer = within(handle.disable_networks(Some(5)).unwrap().wait())
        .await
        .unwrap();
    assert_eq!(answer.erased, Some(true));
    stop(handle, join).await;
    let saved = ring_of(&path);
    assert_eq!(saved.records().len(), 1);
    assert_eq!(saved.records()[0].kind, Kind::Cleared);
    assert_eq!(saved.records()[0].actor_uid, Some(5));
    assert!(!saved.network_ids().enabled);
}

#[tokio::test]
async fn a_disable_on_an_unsafe_file_reports_erased_false_and_leaves_it_alone() {
    let dir = tempfile::tempdir().unwrap();
    let path = path_in(&dir);
    let other = dir.path().join("other");
    write_bad_file(&other);
    symlink(&other, &path).unwrap();
    let (handle, join) = start(&path, Gates::default());
    let answer = within(handle.disable_networks(None).unwrap().wait())
        .await
        .unwrap();
    assert_eq!(answer.erased, Some(false));
    assert_eq!(answer.reason, Some(ERASE_FAILED_REASON));
    assert!(!answer.settings.enabled, "recording stopped regardless");
    assert!(!handle.network_mirror());
    assert!(
        page(&handle).await.page.records.is_empty(),
        "nothing was cleared, so no cleared row"
    );
    stop(handle, join).await;
    assert_eq!(std::fs::read(&other).unwrap(), b"not json");
}
