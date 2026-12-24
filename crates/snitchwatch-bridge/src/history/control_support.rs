//! Test rig for the control gate: a real store in a tempdir, a capture on the
//! shared generation, and small helpers. Test-only.

use std::sync::atomic::AtomicI64;
use std::sync::Arc;

use rusqlite::Connection as Db;
use snitchwatch_proto::protocol::{Connection, Event, Operator, Rule};

use super::admission::AdmissionConfig;
use super::capture::{Capture, CaptureConfig};
use super::durable::tests::{engine_at, manual_clock};
use super::lifecycle::{AcceptanceSeq, Generation};
use super::pins::PinRegistry;
use super::test_support::{state_dir, tempdir};
use super::{enable, locate, Consent, Location, Mode};

pub(crate) fn config() -> CaptureConfig {
    let mut admission = AdmissionConfig::standard();
    admission.process_rate = 1_000_000;
    admission.process_burst = 1_000_000;
    admission.global_rate = 1_000_000;
    admission.global_burst = 1_000_000;
    CaptureConfig {
        queue_max_bytes: super::writer::QUEUE_MAX_BYTES,
        queue_max_count: super::writer::QUEUE_MAX_COUNT,
        admission,
        heartbeat_every: std::time::Duration::from_secs(3600),
        idle_beat_every: std::time::Duration::from_secs(3600),
        pause_min: std::time::Duration::from_millis(500),
        pause_max: std::time::Duration::from_secs(60),
        expiry_every: std::time::Duration::from_secs(600),
        retention_days: 30,
    }
}

pub(crate) fn consent() -> Consent {
    Consent {
        text_id: "t".into(),
        accepted_ms: 1,
    }
}

pub(crate) struct Rig {
    pub root: tempfile::TempDir,
    pub location: Location,
    pub registry: Arc<PinRegistry>,
    pub clock: Arc<AtomicI64>,
    pub generation: Arc<Generation>,
    pub acceptance: Arc<AcceptanceSeq>,
    pub capture: Capture,
}

/// An enabled store with a running capture on a shared generation.
pub(crate) fn rig() -> Rig {
    let root = tempdir();
    let state = state_dir(&root);
    let location = locate(Mode::User, Some(&state)).unwrap();
    enable(&location, consent()).unwrap();
    let (clock, read) = manual_clock(10_000);
    let registry = Arc::new(PinRegistry::with_clock(read));
    let generation = Arc::new(Generation::from_epoch(7));
    let acceptance = Arc::new(AcceptanceSeq::default());
    let capture = Capture::spawn_shared(
        engine_at(&location),
        registry.clone(),
        config(),
        generation.clone(),
        acceptance.clone(),
    )
    .unwrap();
    Rig {
        root,
        location,
        registry,
        clock,
        generation,
        acceptance,
        capture,
    }
}

pub(crate) fn conn(path: &str, host: &str) -> Connection {
    Connection {
        protocol: "tcp".into(),
        src_ip: "192.168.1.10".into(),
        src_port: 51544,
        dst_ip: "140.82.121.4".into(),
        dst_host: host.into(),
        dst_port: 443,
        user_id: 1000,
        process_id: 4242,
        process_path: path.into(),
        ..Connection::default()
    }
}

pub(crate) fn rule(name: &str, action: &str) -> Rule {
    Rule {
        name: name.into(),
        action: action.into(),
        duration: "always".into(),
        enabled: true,
        operator: Some(Operator {
            r#type: "simple".into(),
            operand: "process.path".into(),
            data: "/usr/bin/curl".into(),
            ..Operator::default()
        }),
        ..Rule::default()
    }
}

pub(crate) fn event(path: &str, host: &str, ms: i64) -> Event {
    Event {
        time: String::new(),
        connection: Some(conn(path, host)),
        rule: Some(rule("allow-web", "allow")),
        unixnano: ms * 1_000_000,
    }
}

/// Waits until `capture` has committed `rows` events. Asks the writer, not the
/// file: on a slow disk its back-to-back commits can keep a reader locked out.
pub(crate) fn wait_written(capture: &Capture, rows: u64) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(120);
    while capture.stats().written < rows {
        assert!(
            std::time::Instant::now() < deadline,
            "{rows} rows not written: {:?}",
            capture.stats()
        );
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
}

pub(crate) fn count(location: &Location, sql: &str) -> i64 {
    let db = Db::open_with_flags(
        location.db_path(),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .unwrap();
    db.query_row(sql, [], |r| r.get(0)).unwrap()
}

/// Starts a gate after the previous holder of the writer lock was dropped.
/// Dropping joins the writer and closes the descriptor at once, but a
/// concurrent `Command::spawn` in this test process holds a copy of every
/// open descriptor (and so of the `flock`) until its child execs; a real
/// restart has no such copy. Waits, on the observable "the lock is free
/// again", instead of failing on that window.
pub(crate) fn start_after_drop(
    state: &std::path::Path,
    limits: super::control::Limits,
) -> super::control_tests::TestControlGate {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    loop {
        let gate = super::control::ControlGate::start(Mode::User, Some(state), limits);
        let in_use = gate
            .0
            .blocked
            .as_deref()
            .is_some_and(|r| r.contains("in use by another bridge"));
        if !in_use || std::time::Instant::now() >= deadline {
            return super::control_tests::TestControlGate::new(gate);
        }
        drop(gate);
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
}

/// Leaves `history.db` as a commit cut off half-way: its pages already
/// rewritten and a journal beside it holding the old ones. Made on a copy
/// elsewhere, whose open transaction is large enough to reach the file.
pub(crate) fn cut_off_a_commit(location: &Location) {
    let scratch = tempdir();
    let work = scratch.path().join("work.db");
    std::fs::copy(location.db_path(), &work).unwrap();
    let before = std::fs::read(&work).unwrap();
    let db = Db::open(&work).unwrap();
    db.execute_batch(
        "PRAGMA cache_size = 1; BEGIN; DELETE FROM events; CREATE TABLE pad (b BLOB);",
    )
    .unwrap();
    for _ in 0..64 {
        db.execute("INSERT INTO pad VALUES (randomblob(4000))", [])
            .unwrap();
    }
    std::fs::copy(&work, location.db_path()).unwrap();
    std::fs::copy(
        scratch.path().join("work.db-journal"),
        location.dir().join("history.db-journal"),
    )
    .unwrap();
    assert_ne!(
        std::fs::read(location.db_path()).unwrap(),
        before,
        "positive control: the unfinished commit reached the file"
    );
}

/// The cut-off commit was undone, not merely its journal removed.
pub(crate) fn assert_rolled_back(location: &Location, events: i64, case: &str) {
    assert!(
        !location.dir().join("history.db-journal").exists(),
        "{case}: the journal was rolled back, not skipped"
    );
    let db = Db::open_with_flags(
        location.db_path(),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .unwrap();
    let text = |sql: &str| -> String { db.query_row(sql, [], |r| r.get(0)).unwrap() };
    assert_eq!(text("PRAGMA integrity_check"), "ok", "{case}");
    assert_eq!(
        count(
            location,
            "SELECT COUNT(*) FROM sqlite_master WHERE name = 'pad'"
        ),
        0,
        "{case}"
    );
    assert_eq!(
        count(location, "SELECT COUNT(*) FROM events"),
        events,
        "{case}: the rows are back"
    );
}
