//! PR 10b: range delete and retention reduction. Every case is judged by
//! what is observable afterwards: rows, snapshots, ledger, settings, files,
//! generation and the capture in the slot.

use std::cell::RefCell;
use std::fs;
use std::time::Duration;

use super::control::{Limits, Refused};
use super::control_files::{with_fault, Fault};
use super::control_scoped::ScopedStep;
use super::control_support::{count, event, rule};
use super::control_tests::{gate_rig, wait_for, GateRig};
use super::control_wire::now_ms;

const DAY_MS: i64 = 86_400_000;

pub(super) fn rows(rig: &GateRig) -> i64 {
    count(&rig.location, "SELECT COUNT(*) FROM events")
}

/// Records one event per `(host, ts_ms)` under a rule named for the host, so
/// that each has a snapshot of its own, and waits until they are stored.
pub(super) fn seed(rig: &GateRig, at: &[(&str, i64)]) {
    let before = rows(rig);
    let capture = rig.gate.slot().get().expect("recording");
    let events: Vec<_> = at
        .iter()
        .map(|(host, ms)| {
            let mut e = event("/usr/bin/curl", host, *ms);
            e.rule = Some(rule(&format!("rule-{host}"), "allow"));
            e
        })
        .collect();
    capture.observe(&events.iter().collect::<Vec<_>>());
    let want = before + at.len() as i64;
    wait_for("the rows", || rows(rig) == want);
}

pub(super) fn hosts(rig: &GateRig) -> Vec<String> {
    let db = rusqlite::Connection::open_with_flags(
        rig.location.db_path(),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .unwrap();
    let mut q = db
        .prepare("SELECT dst_host FROM events ORDER BY ts_ms, id")
        .unwrap();
    q.query_map([], |r| r.get::<_, String>(0))
        .unwrap()
        .map(Result::unwrap)
        .collect()
}

fn snapshots(rig: &GateRig) -> i64 {
    count(&rig.location, "SELECT COUNT(*) FROM rules_seen")
}

#[test]
fn a_range_preview_counts_the_window_and_changes_nothing() {
    let rig = gate_rig(Limits::default());
    seed(&rig, &[("a", 100), ("b", 200), ("c", 300), ("d", 400)]);
    let (db, settings) = (
        fs::read(rig.location.db_path()).unwrap(),
        fs::read(rig.location.settings_path()).unwrap(),
    );
    let generation = rig.gate.generation().current();
    let capture = rig.gate.slot().get().unwrap();
    let preview = rig.gate.preview_client().preview_range(200, 400).unwrap();
    assert_eq!(
        (preview.count, preview.from_ms, preview.to_ms),
        (2, Some(200), Some(300))
    );
    assert!(preview.approx_bytes > 0 && !preview.leftover);
    assert_eq!(fs::read(rig.location.db_path()).unwrap(), db);
    assert_eq!(fs::read(rig.location.settings_path()).unwrap(), settings);
    assert_eq!(rig.gate.generation().current(), generation);
    assert!(std::sync::Arc::ptr_eq(
        &capture,
        &rig.gate.slot().get().unwrap()
    ));
    assert_eq!(rig.gate.readers().in_use(), 0, "the slot is returned");
}

#[test]
fn a_range_preview_refuses_an_empty_or_inverted_window() {
    let rig = gate_rig(Limits::default());
    seed(&rig, &[("a", 100)]);
    for (from, to) in [(5, 5), (9, 3)] {
        assert!(
            matches!(
                rig.gate.preview_client().preview_range(from, to),
                Err(Refused::Unavailable(_))
            ),
            "{from}..{to}"
        );
    }
}

#[test]
fn range_whole_store_preview_directs_to_clear() {
    let rig = gate_rig(Limits::default());
    seed(&rig, &[("a", 100)]);
    let client = rig.gate.preview_client();
    assert!(matches!(
        client.preview_range(i64::MIN, i64::MAX),
        Err(Refused::Unavailable(reason)) if reason.contains("clear the history")
    ));
    assert_eq!(hosts(&rig), ["a"]);
    let clear = client.preview().unwrap();
    assert_eq!(clear.count, 1);
    assert!(client.clear(clear.token).is_ok());
    assert!(hosts(&rig).is_empty());
}

#[test]
fn range_whole_store_confirmation_refuses_after_the_survivor_disappears() {
    let rig = gate_rig(Limits::default());
    seed(&rig, &[("outside", 100), ("inside", 200)]);
    let client = rig.gate.preview_client();
    let token = client.preview_range(200, 300).unwrap().token;
    remove_outside_row(&rig);
    assert!(matches!(
        client.delete_range(token),
        Err(Refused::Unavailable(reason)) if reason.contains("clear the history")
    ));
    assert_eq!(hosts(&rig), ["inside"]);
    assert_eq!(
        count(
            &rig.location,
            "SELECT COUNT(*) FROM gaps WHERE cause = 'evicted'"
        ),
        0
    );
    assert!(rig.gate.slot().get().is_some());
}

fn remove_outside_row(rig: &GateRig) {
    let conn = rusqlite::Connection::open(rig.location.db_path()).unwrap();
    conn.busy_timeout(Duration::from_secs(10)).unwrap();
    assert_eq!(
        conn.execute("DELETE FROM events WHERE dst_host = 'outside'", [])
            .unwrap(),
        1
    );
}

#[test]
fn a_range_delete_removes_exactly_the_window_and_its_orphaned_snapshots() {
    let rig = gate_rig(Limits::default());
    seed(&rig, &[("a", 100), ("b", 200), ("c", 300), ("d", 400)]);
    assert_eq!(snapshots(&rig), 4);
    let settings = fs::read(rig.location.settings_path()).unwrap();
    let generation = rig.gate.generation().current();
    let client = rig.gate.preview_client();
    let token = client.preview_range(200, 400).unwrap().token;
    assert_eq!(client.delete_range(token), Ok(2));
    // `from` is inclusive, `to` exclusive.
    assert_eq!(hosts(&rig), ["a", "d"]);
    assert_eq!(snapshots(&rig), 2, "no snapshot outlives its last event");
    assert_eq!(
        count(
            &rig.location,
            "SELECT COUNT(*) FROM gaps WHERE cause = 'evicted'"
        ),
        1,
        "the removal left its marker"
    );
    assert_eq!(fs::read(rig.location.settings_path()).unwrap(), settings);
    assert!(rig.gate.generation().current() > generation);
    assert!(rig.gate.slot().get().is_some(), "recording resumed");
    seed(&rig, &[("e", 500)]);
}

#[test]
fn what_was_accepted_after_the_preview_survives_inside_the_window() {
    let rig = gate_rig(Limits::default());
    seed(&rig, &[("outside", 50), ("a", 200), ("b", 250)]);
    let client = rig.gate.preview_client();
    let token = client.preview_range(100, 300).unwrap().token;
    seed(&rig, &[("late", 260)]);
    remove_outside_row(&rig);
    assert_eq!(client.delete_range(token), Ok(2));
    assert_eq!(hosts(&rig), ["late"]);
}

#[test]
fn a_token_is_authority_for_its_own_operation_only() {
    let rig = gate_rig(Limits::default());
    seed(&rig, &[("a", 100), ("b", 200)]);
    let client = rig.gate.preview_client();
    let (db, settings) = (
        fs::read(rig.location.db_path()).unwrap(),
        fs::read(rig.location.settings_path()).unwrap(),
    );
    let range = client.preview_range(0, 200).unwrap().token;
    assert_eq!(client.clear(range), Err(Refused::StaleToken));
    let range = client.preview_range(0, 200).unwrap().token;
    assert_eq!(client.delete(range), Err(Refused::StaleToken));
    let all = client.preview().unwrap().token;
    assert_eq!(client.delete_range(all), Err(Refused::StaleToken));
    let all = client.preview().unwrap().token;
    assert_eq!(client.reduce_retention(all), Err(Refused::StaleToken));
    let range = client.preview_range(0, 200).unwrap().token;
    assert_eq!(client.reduce_retention(range), Err(Refused::StaleToken));
    assert_eq!(fs::read(rig.location.db_path()).unwrap(), db);
    assert_eq!(fs::read(rig.location.settings_path()).unwrap(), settings);
    assert_eq!(hosts(&rig), ["a", "b"]);
}

#[test]
fn another_connection_cannot_spend_a_scoped_token() {
    let rig = gate_rig(Limits::default());
    seed(&rig, &[("a", 100), ("kept", 1_000)]);
    let token = rig
        .gate
        .preview_client()
        .preview_range(0, 1_000)
        .unwrap()
        .token;
    let other = rig.gate.open_preview_session();
    assert_eq!(other.handle().delete_range(token), Err(Refused::StaleToken));
    assert_eq!(rows(&rig), 2);
    assert_eq!(rig.gate.preview_client().delete_range(token), Ok(1));
}

#[test]
fn a_stuck_reader_refuses_a_range_delete_with_nothing_changed() {
    let rig = gate_rig(Limits {
        quiesce: Duration::from_millis(30),
        extension: Duration::from_millis(30),
        ..Limits::default()
    });
    seed(&rig, &[("a", 100), ("kept", 1_000)]);
    let client = rig.gate.preview_client();
    let token = client.preview_range(0, 1_000).unwrap().token;
    let (db, generation) = (
        fs::read(rig.location.db_path()).unwrap(),
        rig.gate.generation().current(),
    );
    let capture = rig.gate.slot().get().unwrap();
    let stuck = rig.gate.readers().try_acquire().unwrap();
    assert_eq!(client.delete_range(token), Err(Refused::ReaderBusy));
    drop(stuck);
    assert_eq!(fs::read(rig.location.db_path()).unwrap(), db);
    assert_eq!(rig.gate.generation().current(), generation);
    assert!(std::sync::Arc::ptr_eq(
        &capture,
        &rig.gate.slot().get().unwrap()
    ));
    assert!(rig.gate.readers().try_acquire().is_ok(), "readers reopened");
}

#[test]
fn a_changed_set_is_refused_and_recording_goes_on() {
    let rig = gate_rig(Limits::default());
    seed(&rig, &[("a", 100), ("b", 200)]);
    let client = rig.gate.preview_client();
    let token = client.preview_range(0, 200).unwrap().token;
    // Coalescing raises a repeat count without a new maximum id.
    let db = rusqlite::Connection::open(rig.location.db_path()).unwrap();
    db.execute("UPDATE events SET repeat_count = repeat_count + 1", [])
        .unwrap();
    drop(db);
    assert_eq!(client.delete_range(token), Err(Refused::Changed));
    assert_eq!(hosts(&rig), ["a", "b"]);
    assert!(rig.gate.slot().get().is_some(), "recording restarted");
    seed(&rig, &[("c", 300)]);
}

#[test]
fn a_leftover_journal_refuses_and_leaves_the_files_alone() {
    let rig = gate_rig(Limits::default());
    seed(&rig, &[("a", 100), ("b", 200)]);
    let client = rig.gate.preview_client();
    let token = client.preview_range(0, 200).unwrap().token;
    let journal = rig.location.dir().join("history.db-journal");
    let result = client.delete_range_observed(token, &|step| {
        if step == ScopedStep::Begin {
            fs::write(&journal, b"not empty").unwrap();
        }
    });
    let Err(Refused::Files(reason)) = result else {
        panic!("{result:?}");
    };
    assert!(reason.contains("history.db-journal"), "{reason}");
    assert_eq!(hosts(&rig), ["a", "b"], "nothing was removed");
    assert!(rig.gate.slot().get().is_some(), "recording restarted");
}

/// Seed 100 recent victims and a survivor at the exclusive upper bound.
fn seed_chunked_range(rig: &GateRig) -> i64 {
    let to = now_ms();
    let mut events: Vec<_> = (0..100)
        .map(|i| {
            let mut target = event("/usr/bin/curl", &format!("h{i}"), to - 100 + i);
            target.rule = Some(rule(&format!("rule-h{i}"), "allow"));
            target
        })
        .collect();
    // The victims fill curl's per-process burst. Use a separate process so
    // the survivor does not depend on a token refilling between submissions.
    let mut survivor = event("/usr/bin/wget", "kept", to);
    survivor.rule = Some(rule("rule-kept", "allow"));
    events.push(survivor);
    let capture = rig.gate.slot().get().expect("recording");
    capture.observe(&events.iter().collect::<Vec<_>>());
    wait_for("the rows", || rows(rig) == 101);
    to
}

#[test]
fn removal_is_chunked_with_a_marker_and_stops_at_its_time_limit() {
    let rig = gate_rig(Limits {
        removal: Duration::ZERO,
        ..Limits::default()
    });
    let to = seed_chunked_range(&rig);
    let client = rig.gate.preview_client();
    let token = client.preview_range(0, to).unwrap().token;
    let chunks = RefCell::new(0);
    let result = client.delete_range_observed(token, &|step| {
        if matches!(step, ScopedStep::Chunk(_)) {
            *chunks.borrow_mut() += 1;
        }
    });
    let Err(Refused::PartiallyRemoved { events, .. }) = result else {
        panic!("{result:?}");
    };
    assert_eq!(*chunks.borrow(), 1, "one chunk, then the time limit");
    assert!(events > 0 && events < 100, "{events}");
    assert_eq!(rows(&rig), 101 - events as i64, "what was removed stays so");
    assert!(rig.gate.slot().get().is_some(), "recording resumed");
    assert_eq!(
        count(
            &rig.location,
            "SELECT COALESCE(SUM(count), 0) FROM gaps WHERE cause = 'evicted'"
        ),
        events as i64,
        "the chunk left its marker"
    );
}

#[test]
fn a_set_that_fits_one_chunk_is_not_called_partial_when_time_is_spent() {
    let rig = gate_rig(Limits {
        removal: Duration::ZERO,
        ..Limits::default()
    });
    seed(&rig, &[("a", 100), ("b", 200), ("c", 300), ("kept", 1_000)]);
    let client = rig.gate.preview_client();
    let token = client.preview_range(0, 1_000).unwrap().token;
    assert_eq!(client.delete_range(token), Ok(3));
    assert_eq!(hosts(&rig), ["kept"]);
}

#[test]
fn a_full_removal_takes_every_chunk_with_its_marker() {
    let rig = gate_rig(Limits::default());
    let to = seed_chunked_range(&rig);
    let client = rig.gate.preview_client();
    let token = client.preview_range(0, to).unwrap().token;
    let chunks = RefCell::new(0);
    assert_eq!(
        client.delete_range_observed(token, &|step| {
            if matches!(step, ScopedStep::Chunk(_)) {
                *chunks.borrow_mut() += 1;
            }
        }),
        Ok(100)
    );
    assert_eq!(*chunks.borrow(), 4, "100 rows in chunks of 32");
    assert_eq!(hosts(&rig), ["kept"]);
    assert_eq!(snapshots(&rig), 1);
    assert_eq!(
        count(
            &rig.location,
            "SELECT COALESCE(SUM(count), 0) FROM gaps WHERE cause = 'evicted'"
        ),
        100
    );
}

#[test]
fn the_not_recorded_window_is_a_disabled_gap_not_silence() {
    let rig = gate_rig(Limits::default());
    seed(&rig, &[("a", 100), ("kept", 1_000)]);
    let client = rig.gate.preview_client();
    let token = client.preview_range(0, 1_000).unwrap().token;
    client.delete_range(token).unwrap();
    assert_eq!(
        count(
            &rig.location,
            "SELECT COUNT(*) FROM gaps WHERE cause = 'disabled'"
        ),
        1
    );
}

#[test]
fn removed_content_is_gone_from_every_file_and_kept_content_is_not() {
    let rig = gate_rig(Limits::default());
    seed(
        &rig,
        &[
            ("gone-canary-7731.example", 100),
            ("kept-canary-7731.example", 5_000),
        ],
    );
    let client = rig.gate.preview_client();
    let token = client.preview_range(0, 1_000).unwrap().token;
    client.delete_range(token).unwrap();
    let find = |needle: &[u8]| -> Vec<String> {
        fs::read_dir(rig.location.dir())
            .unwrap()
            .map(|e| e.unwrap().path())
            .filter(|p| fs::read(p).is_ok_and(|b| b.windows(needle.len()).any(|w| w == needle)))
            .map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
            .collect()
    };
    assert_eq!(find(b"gone-canary-7731"), Vec::<String>::new());
    assert_eq!(
        find(b"kept-canary-7731"),
        ["history.db"],
        "positive control"
    );
}

pub(super) fn old_and_new(rig: &GateRig) {
    let now = now_ms();
    let old: Vec<(String, i64)> = (0..40)
        .map(|i| (format!("old{i}"), now - 10 * DAY_MS + i))
        .collect();
    let mut all: Vec<(&str, i64)> = old.iter().map(|(h, t)| (h.as_str(), *t)).collect();
    all.extend([("new0", now - DAY_MS), ("new1", now - 1_000)]);
    seed(rig, &all);
}

/// Eight old events and two new ones: a store that fits one chunk, so a
/// confirmed reduction removes the whole set in one pass (the one-tenth cap
/// has a floor of one chunk, as the writer's expiry has).
pub(super) fn few_old_and_new(rig: &GateRig) {
    let now = now_ms();
    let old: Vec<(String, i64)> = (0..8)
        .map(|i| (format!("old{i}"), now - 10 * DAY_MS + i))
        .collect();
    let mut all: Vec<(&str, i64)> = old.iter().map(|(h, t)| (h.as_str(), *t)).collect();
    all.extend([("new0", now - DAY_MS), ("new1", now - 1_000)]);
    seed(rig, &all);
}

/// Previews and confirms `days` again and again, as a client continuing a
/// capped reduction does, until a confirm finishes; returns the passes.
pub(super) fn finish_reduction(client: &super::control_preview::PreviewSession, days: u16) -> u32 {
    let mut passes = 0;
    loop {
        passes += 1;
        assert!(passes < 40, "the continuation does not end");
        let preview = client.preview_retention(days).unwrap();
        match client.reduce_retention(preview.token) {
            Ok(_) => return passes,
            Err(Refused::PartiallyRemoved { .. }) => {}
            other => panic!("{other:?}"),
        }
    }
}

pub(super) fn saved(rig: &GateRig) -> super::Settings {
    super::settings::load_read_only(&rig.location)
        .unwrap()
        .unwrap()
}

#[test]
fn a_retention_reduction_removes_what_the_new_limit_evicts_and_nothing_else() {
    let rig = gate_rig(Limits::default());
    few_old_and_new(&rig);
    let before = saved(&rig);
    assert_eq!(before.retention_days, 30);
    let client = rig.gate.preview_client();
    let preview = client.preview_retention(7).unwrap();
    assert_eq!(preview.count, 8, "all 8 are older than 7 days");
    assert!(preview.approx_bytes > 0);
    assert_eq!(saved(&rig), before, "a preview changes nothing");
    // A store that fits one chunk goes in one pass, as the writer's own age
    // expiry does; a larger one is capped (see the guard tests).
    assert_eq!(client.reduce_retention(preview.token), Ok(8));
    assert_eq!(hosts(&rig), ["new0", "new1"]);
    let after = saved(&rig);
    assert_eq!(after.retention_days, 7);
    assert_eq!(after.budget_mib, before.budget_mib);
    assert_eq!(after.consent, before.consent);
    assert!(rig.gate.slot().get().is_some(), "recording resumed");
}

#[test]
fn the_new_retention_is_on_disk_before_the_first_chunk() {
    let rig = gate_rig(Limits::default());
    few_old_and_new(&rig);
    let client = rig.gate.preview_client();
    let token = client.preview_retention(7).unwrap().token;
    let seen = RefCell::new(Vec::new());
    client
        .reduce_retention_observed(token, &|step| {
            seen.borrow_mut()
                .push((step, saved(&rig).retention_days, rows(&rig)));
        })
        .unwrap();
    let seen = seen.into_inner();
    let saved_at = seen
        .iter()
        .position(|(s, ..)| *s == ScopedStep::SettingsSaved)
        .expect("settings saved");
    let first = seen
        .iter()
        .position(|(s, ..)| matches!(s, ScopedStep::Chunk(_)))
        .expect("a chunk");
    assert!(saved_at < first, "{seen:?}");
    assert_eq!(seen[saved_at].1, 7);
    assert_eq!(seen[saved_at].2, 10, "nothing removed yet");
}

#[test]
fn a_retention_preview_refuses_what_is_not_a_reduction() {
    let rig = gate_rig(Limits::default());
    old_and_new(&rig);
    let client = rig.gate.preview_client();
    for days in [30, 90, 8, 0] {
        assert!(
            matches!(client.preview_retention(days), Err(Refused::Unavailable(_))),
            "{days}"
        );
    }
    assert_eq!(rig.gate.readers().in_use(), 0);
}

#[test]
fn retention_changed_since_the_preview_is_refused() {
    let rig = gate_rig(Limits::default());
    old_and_new(&rig);
    let client = rig.gate.preview_client();
    let token = client.preview_retention(7).unwrap().token;
    // Settings written behind the gate's back (no generation change): the
    // preview's premise (it was 30) no longer holds.
    let raised = super::Settings {
        retention_days: 90,
        ..saved(&rig)
    };
    super::settings::save(&rig.location, &raised).unwrap();
    assert_eq!(client.reduce_retention(token), Err(Refused::Changed));
    assert_eq!(rows(&rig), 42);
    assert_eq!(saved(&rig).retention_days, 90);
}

#[test]
fn a_settings_failure_removes_nothing_and_recording_goes_on() {
    let rig = gate_rig(Limits::default());
    old_and_new(&rig);
    let client = rig.gate.preview_client();
    let token = client.preview_retention(7).unwrap().token;
    let result = with_fault(Fault::SettingsSave, || client.reduce_retention(token));
    assert!(matches!(result, Err(Refused::Settings(_))), "{result:?}");
    assert_eq!(rows(&rig), 42, "no row was removed");
    assert_eq!(saved(&rig).retention_days, 30, "the old limit stands");
    assert!(rig.gate.slot().get().is_some(), "recording restarted");
    seed(&rig, &[("after", now_ms())]);
}

#[test]
fn a_first_chunk_failure_puts_the_old_retention_back() {
    let rig = gate_rig(Limits::default());
    old_and_new(&rig);
    let client = rig.gate.preview_client();
    let token = client.preview_retention(7).unwrap().token;
    let result = with_fault(Fault::FirstChunk, || client.reduce_retention(token));
    let Err(Refused::Unavailable(reason)) = result else {
        panic!("{result:?}");
    };
    assert!(reason.contains("nothing was removed"), "{reason}");
    assert_eq!(rows(&rig), 42, "every row is still there");
    assert_eq!(saved(&rig).retention_days, 30, "the new limit was undone");
    assert!(rig.gate.slot().get().is_some(), "recording restarted");
    seed(&rig, &[("after", now_ms())]);
}

#[test]
fn a_first_chunk_failure_of_a_range_delete_removes_nothing() {
    let rig = gate_rig(Limits::default());
    seed(&rig, &[("a", 100), ("b", 200)]);
    let client = rig.gate.preview_client();
    let token = client.preview_range(0, 200).unwrap().token;
    let result = with_fault(Fault::FirstChunk, || client.delete_range(token));
    assert!(matches!(result, Err(Refused::Unavailable(_))), "{result:?}");
    assert_eq!(hosts(&rig), ["a", "b"]);
    assert!(rig.gate.slot().get().is_some(), "recording restarted");
}

#[test]
fn a_range_with_nothing_in_it_is_not_previewed() {
    let rig = gate_rig(Limits::default());
    seed(&rig, &[("a", 100), ("kept", 1_000)]);
    let client = rig.gate.preview_client();
    let other = client.preview_range(0, 1_000).unwrap().token;
    let generation = rig.gate.generation().current();
    assert!(matches!(
        client.preview_range(5_000, 6_000),
        Err(Refused::Unavailable(_))
    ));
    assert_eq!(rig.gate.generation().current(), generation);
    assert_eq!(client.delete_range(other), Ok(1), "the other token lives");
}

#[test]
fn an_old_event_accepted_after_a_retention_preview_is_not_in_its_set() {
    let rig = gate_rig(Limits::default());
    few_old_and_new(&rig);
    let client = rig.gate.preview_client();
    let token = client.preview_retention(7).unwrap().token;
    seed(&rig, &[("late-old", now_ms() - 10 * DAY_MS)]);
    assert_eq!(client.reduce_retention(token), Ok(8));
    assert_eq!(hosts(&rig), ["late-old", "new0", "new1"]);
}

#[test]
fn a_reduction_that_stopped_partway_is_continued_by_previewing_again() {
    let rig = gate_rig(Limits {
        removal: Duration::ZERO,
        ..Limits::default()
    });
    old_and_new(&rig);
    let client = rig.gate.preview_client();
    let token = client.preview_retention(7).unwrap().token;
    let Err(Refused::PartiallyRemoved { events, .. }) = client.reduce_retention(token) else {
        panic!("a pass is capped at a tenth of the 42 rows");
    };
    assert_eq!(events, 4);
    assert_eq!(saved(&rig).retention_days, 7, "the limit is already saved");
    assert_eq!(rows(&rig), 38);
    // The same days again: what is left of the set, not a refusal.
    let again = client.preview_retention(7).unwrap();
    assert_eq!(again.count, 36);
    assert!(matches!(
        client.reduce_retention(again.token),
        Err(Refused::PartiallyRemoved { .. })
    ));
    finish_reduction(&client, 7);
    assert_eq!(hosts(&rig), ["new0", "new1"]);
    assert_eq!(saved(&rig).retention_days, 7);
    // Nothing older is left: the same days are a refusal again.
    assert!(matches!(
        client.preview_retention(7),
        Err(Refused::Unavailable(_))
    ));
    assert_eq!(rig.gate.readers().in_use(), 0, "no ticket is kept");
}

#[test]
fn an_older_event_accepted_after_the_preview_does_not_shorten_the_marker() {
    let rig = gate_rig(Limits::default());
    few_old_and_new(&rig);
    let removed_last = count(
        &rig.location,
        "SELECT MAX(ts_ms) FROM events WHERE dst_host LIKE 'old%'",
    );
    let client = rig.gate.preview_client();
    let token = client.preview_retention(7).unwrap().token;
    // Older than every row in the set, and newer than the 30 day limit.
    seed(&rig, &[("late-old", now_ms() - 20 * DAY_MS)]);
    assert_eq!(client.reduce_retention(token), Ok(8));
    assert_eq!(hosts(&rig), ["late-old", "new0", "new1"]);
    assert_eq!(
        count(
            &rig.location,
            &format!(
                "SELECT COUNT(*) FROM gaps WHERE cause = 'evicted' AND end_ms >= {removed_last}"
            )
        ),
        1,
        "the marker reaches the last removed row"
    );
}
