//! PR 10: the control gate, disable first. Every operation is judged by what
//! is observable afterwards: rows, ledger, settings, generation, readers.

use std::fs;
use std::ops::Deref;
use std::time::{Duration, Instant};

use super::control::{ControlGate, Limits, Refused};
use super::control_files::Step;
use super::control_preview::{Preview, PreviewSession, PreviewSessionGuard, TokenId};
use super::control_support::{consent, count, event};
use super::reader_registry::NotAdmitted;
use super::test_support::{state_dir, tempdir};
use super::{Location, Mode, enable, locate};

/// One connection for the gate fixtures that preview and confirm as a client.
pub(crate) struct TestControlGate {
    gate: ControlGate,
    connection: PreviewSessionGuard,
}

impl TestControlGate {
    pub(super) fn new(gate: ControlGate) -> Self {
        let connection = gate.open_preview_session();
        Self { gate, connection }
    }

    pub(super) fn preview_client(&self) -> PreviewSession {
        self.connection.handle()
    }

    pub(super) fn preview(&self) -> Result<Preview, Refused> {
        self.preview_client().preview()
    }

    pub(super) fn clear(&self, token: TokenId) -> Result<(), Refused> {
        self.preview_client().clear(token)
    }

    pub(super) fn delete(&self, token: TokenId) -> Result<(), Refused> {
        self.preview_client().delete(token)
    }

    pub(super) fn clear_observed(
        &self,
        token: TokenId,
        observe: &dyn Fn(Step),
    ) -> Result<(), Refused> {
        self.preview_client().clear_observed(token, observe)
    }

    pub(super) fn delete_observed(
        &self,
        token: TokenId,
        observe: &dyn Fn(Step),
    ) -> Result<(), Refused> {
        self.preview_client().delete_observed(token, observe)
    }
}

impl Deref for TestControlGate {
    type Target = ControlGate;

    fn deref(&self) -> &Self::Target {
        &self.gate
    }
}

pub(super) struct GateRig {
    pub root: tempfile::TempDir,
    pub state: std::path::PathBuf,
    pub location: Location,
    pub gate: TestControlGate,
}

pub(super) fn gate_rig(limits: Limits) -> GateRig {
    let root = tempdir();
    let state = state_dir(&root);
    let location = locate(Mode::User, Some(&state)).unwrap();
    enable(&location, consent()).unwrap();
    let gate = ControlGate::start(Mode::User, Some(&state), limits);
    GateRig {
        root,
        state,
        location,
        gate: TestControlGate::new(gate),
    }
}

pub(super) fn feed(rig: &GateRig, n: usize) {
    let capture = rig.gate.slot().get().expect("recording");
    let events: Vec<_> = (0..n)
        .map(|i| event("/usr/bin/curl", &format!("h{i}.example"), 20 + i as i64))
        .collect();
    capture.observe(&events.iter().collect::<Vec<_>>());
}

pub(super) fn settings_json(rig: &GateRig) -> String {
    fs::read_to_string(rig.location.settings_path()).unwrap()
}

pub(super) fn wait_for(what: &str, mut ready: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(30);
    while !ready() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn disable_keeps_history_and_settings_and_advances_the_generation() {
    let rig = gate_rig(Limits::default());
    let before = rig.gate.generation().current();
    feed(&rig, 3);
    rig.gate.disable().unwrap();
    assert!(rig.gate.slot().get().is_none(), "recording stopped");
    assert_eq!(count(&rig.location, "SELECT COUNT(*) FROM events"), 3);
    assert_eq!(
        count(
            &rig.location,
            "SELECT COUNT(*) FROM sessions WHERE end_kind = 'disabled'"
        ),
        1
    );
    let settings = settings_json(&rig);
    assert!(settings.contains("\"enabled\":false"), "{settings}");
    assert!(
        settings.contains("\"text_id\":\"t\""),
        "consent kept: {settings}"
    );
    assert_eq!(rig.gate.generation().current(), before + 1);
    assert!(rig.gate.readers().try_acquire().is_ok(), "readers reopened");
}

#[test]
fn a_disable_blocked_in_the_writer_join_holds_nothing_hostage() {
    let rig = gate_rig(Limits::default());
    let capture = rig.gate.slot().get().unwrap();
    feed(&rig, 2);
    // The slow disk: another connection holds the write lock.
    let blocker = rusqlite::Connection::open(rig.location.db_path()).unwrap();
    blocker.execute_batch("BEGIN IMMEDIATE;").unwrap();
    let before = rig.gate.generation().current();
    let gate = rig.gate.clone();
    let op = std::thread::spawn(move || gate.disable());
    wait_for("the generation to advance", || {
        rig.gate.generation().current() > before
    });
    // The new mode is durable before the writer is stopped (crash safety):
    // the join is still blocked behind the lock while settings say off.
    wait_for("the settings to say off", || {
        settings_json(&rig).contains("\"enabled\":false")
    });
    assert!(!op.is_finished(), "the writer join is still waiting");
    // Closed admission, and a second operation is refused at once.
    assert_eq!(
        rig.gate.readers().try_acquire().err(),
        Some(NotAdmitted::ControlOperation)
    );
    assert_eq!(rig.gate.disable(), Err(Refused::InProgress));
    // `Shared::control` is not held across the join: a prompt is refused at
    // once instead of waiting for the writer.
    // Wait until the writer's stop is under way (the queue refuses events),
    // so the join is what the prompt would have to wait behind.
    let probe = event("/usr/bin/curl", "probe.example", 99);
    wait_for("the queue to close", || {
        let at = Instant::now();
        capture.observe(&[&probe]);
        assert!(at.elapsed() < Duration::from_millis(500), "observe waited");
        capture.stats().dropped_queue > 0
    });
    let started = Instant::now();
    assert!(
        capture
            .begin_decision(&super::control_support::conn("/a", "h"))
            .is_none()
    );
    assert!(started.elapsed() < Duration::from_millis(500));
    blocker.execute_batch("ROLLBACK;").unwrap();
    op.join().unwrap().unwrap();
}

#[test]
fn a_reader_that_will_not_stop_fails_the_disable_closed() {
    let limits = Limits {
        quiesce: Duration::from_millis(100),
        extension: Duration::from_millis(100),
        ..Limits::default()
    };
    let rig = gate_rig(limits);
    let stuck = rig.gate.readers().try_acquire().unwrap();
    let before = rig.gate.generation().current();
    let settings = settings_json(&rig);
    assert_eq!(rig.gate.disable(), Err(Refused::ReaderBusy));
    assert_eq!(rig.gate.generation().current(), before, "nothing advanced");
    assert_eq!(settings_json(&rig), settings, "nothing saved");
    let capture = rig.gate.slot().get().expect("still recording");
    assert!(
        capture
            .begin_decision(&super::control_support::conn("/a", "h"))
            .is_some()
    );
    drop(stuck);
    assert!(rig.gate.readers().try_acquire().is_ok(), "readers reopened");
}

#[test]
fn a_settings_failure_restores_recording() {
    use std::os::unix::fs::PermissionsExt;
    let rig = gate_rig(Limits::default());
    let dir = rig.location.dir().to_owned();
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o500)).unwrap();
    let result = rig.gate.disable();
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o700)).unwrap();
    assert!(matches!(result, Err(Refused::Settings(_))), "{result:?}");
    let capture = rig.gate.slot().get().expect("recording continues");
    assert!(
        capture
            .begin_decision(&super::control_support::conn("/a", "h"))
            .is_some()
    );
    assert!(settings_json(&rig).contains("\"enabled\":true"));
    let _ = &rig.state;
}

#[test]
fn retention_expansion_keeps_rows_and_refused_shrink_leaves_state_unchanged() {
    let rig = gate_rig(Limits::default());
    rig.gate.slot().get().unwrap().observe(&[&event(
        "/usr/bin/retained",
        "retained.example",
        super::control_wire::now_ms(),
    )]);
    let original = rig.gate.generation().current();
    rig.gate.update_retention(90, 256).unwrap();
    let expanded = super::settings::load_read_only(&rig.location)
        .unwrap()
        .unwrap();
    assert_eq!((expanded.retention_days, expanded.budget_mib), (90, 256));
    assert_eq!(rig.gate.generation().current(), original + 1);
    assert_eq!(count(&rig.location, "SELECT count(*) FROM events"), 1);
    assert!(matches!(
        rig.gate.update_retention(7, 16),
        Err(Refused::RetentionNeedsEviction)
    ));
    assert_eq!(rig.gate.generation().current(), original + 1);
    assert_eq!(
        super::settings::load_read_only(&rig.location)
            .unwrap()
            .unwrap(),
        expanded
    );
    assert_eq!(count(&rig.location, "SELECT count(*) FROM events"), 1);
}
