//! The writer's rules, on the synchronous core (no task, no file): epochs,
//! the drop floor, the keep rule, the disable waiters.

use super::*;
use crate::profiles::audit::profile_ref;

pub(super) const NOW: i64 = 1_800_000_000_000;

pub(super) fn clock() -> Clock {
    Arc::new(|| NOW)
}

pub(super) fn rec(kind: Kind, network: Option<&str>) -> Record {
    Record {
        seq: 0,
        at_ms: NOW,
        kind,
        from: None,
        to: profile_ref("home", "At Home"),
        trigger: Trigger::Manual,
        network: network.map(str::to_string),
        actor_uid: None,
        enforcement: None,
        dropped_before: None,
    }
}

fn with_seq(seq: u64, network: Option<&str>) -> Record {
    Record {
        seq,
        ..rec(Kind::Activated, network)
    }
}

fn core() -> Writer {
    Writer::new(
        AuditStore::in_memory(),
        Arc::new(Shared::new(1, false)),
        clock(),
    )
}

fn seqs(writer: &Writer) -> Vec<u64> {
    writer
        .store()
        .ring()
        .records()
        .iter()
        .map(|r| r.seq)
        .collect()
}

fn cleared(seq: u64) -> Record {
    Record {
        seq,
        ..rec(Kind::Cleared, None)
    }
}

fn enable(writer: &mut Writer, epoch: u64) -> (NetworksAnswer, bool) {
    writer.apply_enable(epoch, "profile-audit-networks-v1".into(), NOW, Some(7))
}

fn networks(writer: &Writer) -> Vec<Option<String>> {
    writer
        .store()
        .ring()
        .records()
        .iter()
        .map(|r| r.network.clone())
        .collect()
}

#[test]
fn a_clear_drops_what_was_built_before_it_and_keeps_what_was_built_after() {
    let mut writer = core();
    writer.push_pending(0, with_seq(1, None));
    writer.merge_pending();
    // Read by the writer before the command: built after the bump (epoch 1).
    writer.push_pending(1, with_seq(3, None));
    // Built before the bump and delivered late.
    writer.push_pending(0, with_seq(4, None));
    writer.apply_clear(1, cleared(2));
    assert_eq!(
        seqs(&writer),
        vec![2, 3],
        "the cleared record, then the survivor"
    );
    assert_eq!(writer.store().ring().records()[0].kind, Kind::Cleared);
    assert_eq!(writer.drop_floor(), 1);
}

#[test]
fn a_clear_never_lowers_the_floor_and_a_late_record_below_it_is_dropped() {
    let mut writer = core();
    writer.apply_clear(5, cleared(10));
    // An out-of-order second clear, and records built before the first one.
    writer.apply_clear(3, cleared(8));
    assert_eq!(writer.drop_floor(), 5, "max, not the latest");
    writer.push_pending(4, with_seq(9, None));
    writer.push_pending(5, with_seq(11, None));
    writer.merge_pending();
    assert_eq!(seqs(&writer), vec![10, 11]);
}

#[test]
fn a_later_clear_removes_the_earlier_cleared_record() {
    let mut writer = core();
    writer.apply_clear(1, cleared(1));
    writer.apply_clear(2, cleared(2));
    assert_eq!(seqs(&writer), vec![2]);
}

#[test]
fn a_clear_resets_both_drop_counters() {
    let mut writer = core();
    writer.shared.dropped_pending.store(7, Ordering::SeqCst);
    writer.shared.dropped_since_load.store(7, Ordering::SeqCst);
    writer.apply_clear(1, cleared(1));
    assert_eq!(writer.shared.dropped_pending.load(Ordering::SeqCst), 0);
    assert_eq!(writer.shared.dropped_since_load.load(Ordering::SeqCst), 0);
}

#[test]
fn recording_off_strips_a_stale_mirrors_network_id() {
    let mut writer = core();
    writer.push_pending(0, with_seq(1, Some("canary-net")));
    writer.merge_pending();
    assert_eq!(
        networks(&writer),
        vec![None],
        "recording is off in the writer"
    );
}

#[test]
fn a_record_keeps_its_network_only_when_on_and_built_at_or_after_on_epoch() {
    let mut writer = core();
    assert!(enable(&mut writer, 3).1);
    writer.push_pending(2, with_seq(1, Some("before-enable")));
    writer.push_pending(3, with_seq(2, Some("after-enable")));
    writer.merge_pending();
    assert_eq!(
        networks(&writer),
        vec![None, Some("after-enable".to_string())]
    );
}

#[test]
fn disable_record_enable_strips_the_record_built_before_the_disable() {
    let mut writer = core();
    assert!(enable(&mut writer, 1).1);
    writer.apply_disable(2, None);
    assert!(enable(&mut writer, 3).1);
    // Built (epoch 1) before the disable, reaching the writer after the enable.
    writer.push_pending(1, with_seq(1, Some("built-before-disable")));
    writer.push_pending(3, with_seq(2, Some("built-after-enable")));
    writer.merge_pending();
    assert_eq!(
        networks(&writer),
        vec![None, Some("built-after-enable".to_string())]
    );
    assert_eq!(writer.store().ring().records().len(), 2, "nothing deleted");
}

#[test]
fn a_disable_strips_ring_and_queue_whatever_the_epoch_and_deletes_nothing() {
    let mut writer = core();
    enable(&mut writer, 1);
    writer.push_pending(1, with_seq(1, Some("in-ring")));
    writer.merge_pending();
    writer.push_pending(5, with_seq(2, Some("queued-newer")));
    writer.apply_disable(2, None);
    assert_eq!(networks(&writer), vec![None, None]);
    assert!(!writer.store().ring().network_ids().enabled);
}

#[test]
fn an_enable_older_than_an_applied_disable_is_a_no_op() {
    let mut writer = core();
    writer.apply_disable(5, None);
    let (answer, changed) = enable(&mut writer, 3);
    assert!(!changed);
    assert!(!answer.settings.enabled);
    assert_eq!(answer.erased, None);
    assert!(!writer.store().ring().network_ids().enabled);
    writer.push_pending(3, with_seq(1, Some("canary-net")));
    writer.merge_pending();
    assert_eq!(
        networks(&writer),
        vec![None],
        "on_epoch was not raised either"
    );
}

#[test]
fn an_enable_newer_than_a_disable_applies() {
    let mut writer = core();
    writer.apply_disable(5, None);
    let (answer, changed) = enable(&mut writer, 6);
    assert!(changed);
    assert!(answer.settings.enabled);
    assert_eq!(answer.settings.accepted_by_uid, Some(7));
}

fn answer() -> NetworksAnswer {
    NetworksAnswer {
        settings: NetworkIds::default(),
        erased: Some(true),
        reason: None,
    }
}

#[test]
fn a_waiter_is_answered_only_when_the_applied_epoch_covers_its_own() {
    let shared = Shared::new(1, false);
    let mut first = shared.register_waiter(1, None);
    let mut second = shared.register_waiter(2, None);
    let mut third = shared.register_waiter(3, None);
    shared.answer_waiters(2, &answer());
    assert!(first.try_get().is_some());
    assert!(second.try_get().is_some());
    assert!(third.try_get().is_none(), "registered after the value read");
    assert_eq!(shared.waiter_count(), 1);
    shared.answer_waiters(3, &answer());
    assert!(third.try_get().is_some());
    assert_eq!(shared.waiter_count(), 0);
}

#[test]
fn the_waiter_list_is_capped_and_an_extra_disable_shares_the_newest_answer() {
    let shared = Shared::new(1, false);
    let mut all: Vec<_> = (1..=MAX_DISABLE_WAITERS as u64)
        .map(|e| shared.register_waiter(e, None))
        .collect();
    let extra_epoch = MAX_DISABLE_WAITERS as u64 + 1;
    all.push(shared.register_waiter(extra_epoch, Some(9)));
    assert_eq!(
        shared.waiter_count(),
        MAX_DISABLE_WAITERS,
        "not refused, not grown"
    );
    assert_eq!(shared.newest_uid_up_to(extra_epoch), Some(9));

    shared.answer_waiters(extra_epoch - 1, &answer());
    let answered = all.iter_mut().filter_map(Pending::try_get).count();
    assert_eq!(
        answered,
        MAX_DISABLE_WAITERS - 1,
        "the newest now waits for the extra's epoch"
    );

    shared.answer_waiters(extra_epoch, &answer());
    assert!(all.iter_mut().all(|p| p.try_get().is_some()));
    assert_eq!(shared.waiter_count(), 0);
}

#[test]
fn seqs_are_drawn_from_one_counter_seeded_above_the_loaded_file() {
    let shared = Shared::new(50, false);
    assert_eq!(shared.next_seq.fetch_add(1, Ordering::SeqCst), 50);
    assert_eq!(Shared::new(0, false).next_seq.load(Ordering::SeqCst), 1);
}

#[test]
fn the_channel_and_waiter_sizes_are_the_spec_ones() {
    assert_eq!(
        (
            RECORD_CHANNEL,
            PRIORITY_CHANNEL,
            READ_CHANNEL,
            MAX_DISABLE_WAITERS
        ),
        (32, 4, 8, 16)
    );
}
