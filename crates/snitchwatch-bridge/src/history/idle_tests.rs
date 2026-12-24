//! What the writer does when there is nothing to write: it sleeps to its next
//! deadline, commits only on the idle beat, and still commits at once for
//! whatever cannot wait that long.

use std::sync::atomic::{AtomicI64, AtomicUsize, Ordering};
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

use rusqlite::Connection as Db;
use snitchwatch_proto::protocol::{Connection, Event, Rule};

use super::super::durable::tests::engine_at;
use super::super::ledger::{read_gaps, GapCause};
use super::super::pins::PinRegistry;
use super::super::record::Action;
use super::super::retention_support::{event, fill, high_water, rig, used, Rig};
use super::super::session::read_watermark;
use super::super::test_support::{state_dir, tempdir};
use super::super::writer::{Engine, TxnKind, WriteError};
use super::super::{enable, locate, Consent, Location, Mode};
use super::{Capture, CaptureConfig};

const HOUR: Duration = Duration::from_secs(3600);
const TICK: Duration = Duration::from_millis(10);
const START: i64 = 1_000_000;

struct Idle {
    _root: tempfile::TempDir,
    location: Location,
    registry: Arc<PinRegistry>,
    /// The wall clock reads this plus the time since the start: a frozen one
    /// would read a late tick as a step back.
    clock: Arc<AtomicI64>,
    /// Commits with no rows: heartbeats.
    beats: Arc<AtomicUsize>,
    capture: Capture,
}

fn idle(tick: Duration, beat: Duration, prepare: impl FnOnce(&mut Engine)) -> Idle {
    let root = tempdir();
    let state = state_dir(&root);
    let location = locate(Mode::User, Some(&state)).unwrap();
    let consent = Consent {
        text_id: "t".into(),
        accepted_ms: 1,
    };
    enable(&location, consent).unwrap();
    let clock = Arc::new(AtomicI64::new(START));
    let (base, started) = (clock.clone(), Instant::now());
    let registry = Arc::new(PinRegistry::with_clock(Arc::new(move || {
        base.load(Ordering::SeqCst) + started.elapsed().as_millis() as i64
    })));
    let mut engine = engine_at(&location);
    let beats = Arc::new(AtomicUsize::new(0));
    let count = beats.clone();
    engine.set_observer(Box::new(move |report| {
        if report.kind == TxnKind::Ledger && report.units == 0 {
            count.fetch_add(1, Ordering::SeqCst);
        }
    }));
    prepare(&mut engine);
    let mut config = CaptureConfig::for_budget(engine.budget());
    config.heartbeat_every = tick;
    config.idle_beat_every = beat;
    let capture = Capture::spawn(engine, registry.clone(), config).unwrap();
    Idle {
        _root: root,
        location,
        registry,
        clock,
        beats,
        capture,
    }
}

impl Idle {
    fn db(&self) -> Db {
        Db::open(self.location.db_path()).unwrap()
    }

    fn watermark(&self) -> i64 {
        read_watermark(&self.db()).unwrap().unwrap()
    }

    fn has_gap(&self, cause: GapCause) -> bool {
        read_gaps(&self.db())
            .unwrap()
            .iter()
            .any(|g| g.cause == cause)
    }

    /// Lets the writer take a few ticks.
    fn settle(&self) {
        std::thread::sleep(TICK * 20);
    }
}

/// A hung writer fails the test; this does not measure speed.
fn wait_for(what: &str, mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(20);
    while !done() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn ticks_with_nothing_to_record_commit_nothing() {
    let idle = idle(TICK, HOUR, |_| {});
    idle.clock.store(START + 30_000, Ordering::SeqCst);
    // Long enough for several ticks even from a writer that polls.
    std::thread::sleep(Duration::from_millis(700));
    assert_eq!(idle.beats.load(Ordering::SeqCst), 0);
}

#[test]
fn an_idle_writer_still_beats_on_the_idle_interval() {
    let idle = idle(TICK, TICK * 5, |_| {});
    idle.clock.store(START + 30_000, Ordering::SeqCst);
    wait_for("the idle beat", || idle.watermark() >= START + 30_000);
}

#[test]
fn a_loss_is_written_on_the_next_tick_not_the_idle_beat() {
    let idle = idle(TICK, HOUR, |_| {});
    idle.capture
        .shared
        .lose(|l| &mut l.queue, 1, idle.registry.accept().ok());
    wait_for("the queue-overflow row", || {
        idle.has_gap(GapCause::QueueOverflow)
    });
}

#[test]
fn a_clock_jump_is_written_on_the_next_tick_not_the_idle_beat() {
    let idle = idle(TICK, HOUR, |_| {});
    idle.settle();
    idle.clock.store(START - 30_000, Ordering::SeqCst);
    wait_for("the clock-jump row", || idle.has_gap(GapCause::ClockJump));
}

/// A step back too small to be a jump can still leave a pin older than the
/// watermark: that must not wait for the idle beat, or a crash meanwhile
/// claims the pinned stretch as recorded.
#[test]
fn a_pin_behind_the_watermark_lowers_it_on_the_next_tick() {
    let idle = idle(TICK, HOUR, |_| {});
    assert!(idle.watermark() >= START);
    let _pin = idle.registry.add(START - 500).unwrap();
    wait_for("the lowered watermark", || idle.watermark() == START - 500);
}

#[test]
fn an_idle_writer_sleeps_until_its_next_deadline() {
    let idle = idle(HOUR, HOUR, |_| {});
    idle.settle();
    let turns = idle.capture.writer_turns_for_test();
    std::thread::sleep(Duration::from_millis(700));
    assert_eq!(idle.capture.writer_turns_for_test(), turns);
}

#[test]
fn shutdown_wakes_a_writer_whose_deadline_is_an_hour_away() {
    let idle = idle(HOUR, HOUR, |_| {});
    idle.settle();
    let Idle { capture, _root, .. } = idle;
    let (done, finished) = mpsc::channel();
    std::thread::spawn(move || {
        capture.shutdown();
        done.send(()).unwrap();
    });
    finished
        .recv_timeout(Duration::from_secs(20))
        .expect("shutdown waited for the writer's deadline");
}

/// The session start is retried promptly, not on the next tick.
#[test]
fn a_failed_session_start_is_retried_without_waiting_for_a_tick() {
    let idle = idle(HOUR, HOUR, |engine| {
        let mut armed = true;
        engine.fault_before_commit_for_test(Box::new(move || {
            std::mem::take(&mut armed).then(|| WriteError::Io(std::io::Error::other("injected")))
        }));
    });
    wait_for("the session", || {
        super::super::session::read_sessions(&idle.db()).is_ok_and(|s| !s.is_empty())
    });
}

#[test]
fn a_forced_expiry_pass_wakes_the_writer() {
    let idle = idle(HOUR, HOUR, |_| {});
    idle.settle();
    idle.capture.expire_now_for_test();
    wait_for("the expiry pass", || {
        idle.capture.stats().expiry_passes == 1
    });
}

/// Bytes an eviction frees while writing a batch go back to admission at once:
/// until they do, the process that lost the rows is still charged for them.
#[test]
fn bytes_a_write_evicts_are_given_back_without_waiting_for_a_deadline() {
    let rig = rig();
    let mut ts = 0;
    while used(&rig) <= high_water(&rig) {
        let rows: Vec<_> = (0..32)
            .map(|_| {
                ts += 1;
                event(ts, "/old/p", Action::Allow)
            })
            .collect();
        fill(&rig, rows);
    }
    let Rig {
        _root,
        location: _,
        engine,
        ..
    } = rig;
    let mut config = CaptureConfig::for_budget(engine.budget());
    config.heartbeat_every = HOUR;
    config.idle_beat_every = HOUR;
    config.expiry_every = HOUR;
    let capture = Capture::spawn(engine, Arc::new(PinRegistry::new()), config).unwrap();
    wait_for("the seed", || capture.retained_for_test("/old/p") > 0);
    let held = capture.retained_for_test("/old/p");
    capture.observe(&[&Event {
        connection: Some(Connection {
            process_path: "/new/p".into(),
            ..Default::default()
        }),
        rule: Some(Rule {
            name: "r".into(),
            action: "allow".into(),
            ..Default::default()
        }),
        unixnano: (ts + 1) * 1_000_000,
        ..Default::default()
    }]);
    wait_for("the freed bytes", || {
        capture.retained_for_test("/old/p") < held
    });
    assert_eq!(capture.stats().written, 1);
}
