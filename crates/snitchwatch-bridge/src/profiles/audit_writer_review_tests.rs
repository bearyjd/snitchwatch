//! Writer cases found in review of P07-1c: ordering around a disable, a
//! failed file task, shutdown, and the batch bound.

use super::task_tests::{
    gated, networks_of, page, path_in, ring_of, seed, start, stop, text_of, within, CANARY, CONSENT,
};
use super::tests::{clock, rec};
use super::*;
use crate::profiles::audit_writer_gates::{Gate, Gates};

#[tokio::test]
async fn a_disable_published_while_an_earlier_one_is_written_overtakes_the_held_enable() {
    let dir = tempfile::tempdir().unwrap();
    let path = path_in(&dir);
    seed(&path, &[Some(CANARY)]);
    let before = Gate::closed();
    let write = Gate::closed();
    let (handle, join) = start(
        &path,
        Gates {
            before_command: Some(before.share()),
            in_write: Some(write.share()),
            ..Default::default()
        },
    );
    page(&handle).await; // the writer is idle in its select
    let first = handle.disable_networks(Some(1)).unwrap();
    let enable = handle.enable_networks(Some(2), CONSENT).unwrap();
    before.arrived().await; // the enable is in hand, the first disable unapplied
    before.open();
    write.arrived().await; // the first disable's write is in flight
    let later = handle.disable_networks(Some(3)).unwrap();
    write.open();

    let enabled = within(enable.wait()).await.unwrap();
    assert!(!enabled.settings.enabled, "the later disable came first");
    assert_eq!(within(first.wait()).await.unwrap().erased, Some(true));
    assert_eq!(within(later.wait()).await.unwrap().erased, Some(true));
    stop(handle, join).await;
    assert!(!ring_of(&path).network_ids().enabled);
    assert!(!text_of(&path).contains(CANARY));
}

#[tokio::test]
async fn a_failed_file_task_never_reports_a_later_clear_as_done() {
    let dir = tempfile::tempdir().unwrap();
    let path = path_in(&dir);
    seed(&path, &[Some(CANARY)]);
    let after = Gate::closed();
    let write = Gate::closed();
    write.poison(); // the first write panics in its blocking task
    write.open(); // later writes pass
    let (handle, join) = start(
        &path,
        Gates {
            after_record: Some(after.share()),
            in_write: Some(write.share()),
            ..Default::default()
        },
    );
    handle.record(rec(Kind::Activated, None)).unwrap();
    after.arrived().await; // the writer will drain both clears in one go
    let first = handle.clear(None).unwrap();
    let second = handle.clear(None).unwrap();
    after.open();

    for pending in [first, second] {
        let answer = within(pending.wait()).await.unwrap();
        assert!(!answer.cleared, "the real store was never cleared");
        assert_eq!(answer.reason, Some(CLEAR_FAILED_REASON));
    }
    within(join).await.unwrap();
    assert!(text_of(&path).contains(CANARY), "the file was not touched");
}

#[tokio::test]
async fn a_disable_does_not_starve_a_page_read() {
    let dir = tempfile::tempdir().unwrap();
    let top = Gate::closed();
    let (handle, join) = start(&path_in(&dir), gated(&top));
    let disable = handle.disable_networks(None).unwrap();
    let read = handle.read(None, 10).unwrap();
    top.grant(1); // one turn of the loop
    within(read.wait()).await.unwrap();
    within(disable.wait()).await.unwrap();
    top.open();
    stop(handle, join).await;
}

#[tokio::test]
async fn records_queued_when_the_last_handle_goes_are_still_written() {
    let dir = tempfile::tempdir().unwrap();
    let path = path_in(&dir);
    let top = Gate::closed();
    let (handle, join) = start(&path, gated(&top));
    handle.record(rec(Kind::Activated, None)).unwrap();
    drop(handle);
    top.open();
    within(join).await.unwrap();
    assert_eq!(ring_of(&path).records().len(), 1);
}

#[tokio::test]
async fn an_aborted_writer_releases_the_disable_waiters_and_refuses_new_ones() {
    let dir = tempfile::tempdir().unwrap();
    let top = Gate::closed();
    let (handle, join) = start(&path_in(&dir), gated(&top));
    let pending = handle.disable_networks(None).unwrap();
    join.abort();
    assert!(join.await.unwrap_err().is_cancelled());
    assert_eq!(within(pending.wait()).await.err(), Some(WriterGone));
    assert!(handle.disable_networks(None).is_err());
}

#[tokio::test]
async fn network_names_in_a_file_with_recording_off_are_not_served_or_kept() {
    let dir = tempfile::tempdir().unwrap();
    let path = path_in(&dir);
    seed(&path, &[Some(CANARY)]);
    let mut store = AuditStore::load(path.clone(), super::tests::NOW);
    store.ring_mut().set_network_ids(NetworkIds::default()); // off, names stay
    store.save(super::tests::NOW);
    assert!(text_of(&path).contains(CANARY));

    let (handle, join) = start(&path, Gates::default());
    assert_eq!(networks_of(&page(&handle).await), vec![None]);
    handle.record(rec(Kind::Activated, None)).unwrap();
    page(&handle).await;
    stop(handle, join).await;
    assert!(!text_of(&path).contains(CANARY));
}

#[tokio::test]
async fn one_batch_of_records_is_at_most_the_channel_size() {
    let (handle, mut writer, mut receivers) = build(AuditStore::in_memory(), clock());
    for _ in 0..RECORD_CHANNEL {
        handle.record(rec(Kind::Activated, None)).unwrap();
    }
    let first = receivers.records.try_recv().unwrap();
    handle.record(rec(Kind::Activated, None)).unwrap(); // the channel is full again
    writer.take_records(first, &mut receivers).await;
    assert_eq!(writer.store().ring().records().len(), RECORD_CHANNEL);
    assert!(receivers.records.try_recv().is_ok(), "the rest waits");
}
