//! What the writer does when there is nothing to write: it sleeps to its next
//! deadline, commits only on the idle beat, and still commits at once for
//! whatever cannot wait that long.

use std::sync::atomic::{AtomicBool, AtomicI64, AtomicUsize, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

use rusqlite::Connection as Db;
use snitchwatch_proto::protocol::{Connection, Event, Rule};

use super::super::durable::tests::engine_at;
use super::super::gaps::{Losses, Pulse};
use super::super::ledger::{read_gaps, GapCause, LedgerLimits};
use super::super::pins::PinRegistry;
use super::super::record::Action;
use super::super::retention_support::{event, fill, high_water, rig, used, Rig};
use super::super::session::read_watermark;
use super::super::test_support::{state_dir, tempdir};
use super::super::writer::{Engine, TxnKind, WriteError};
use super::super::{enable, locate, Consent, Location, Mode};
use super::{Capture, CaptureConfig};
use crate::cache::rule_hits::UpstreamLoss;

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
    idle_with(tick, beat, prepare, |_| {})
}

fn idle_with(
    tick: Duration,
    beat: Duration,
    prepare: impl FnOnce(&mut Engine),
    tweak: impl FnOnce(&mut CaptureConfig),
) -> Idle {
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
    tweak(&mut config);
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
    // A tick seen, so the writer has its baseline from before the step.
    wait_for("a tick", || idle.capture.writer_turns_for_test() > 0);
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

/// What a live daemon does with nothing happening: ping, as the bridge reports
/// each one to history, so that a ping guard is always pinned and moves on.
/// Returns the first guard's time. On a machine too slow to move the guard in
/// `time` it goes on until it has.
fn ping_for(idle: &Idle, time: Duration) -> i64 {
    let started = Instant::now();
    let (mut since_ms, mut first, mut observation) = (None, None, 0);
    let slow = started + time + Duration::from_secs(20);
    while started.elapsed() < time || (idle.registry.oldest() <= first && Instant::now() < slow) {
        let at_ms = idle.registry.now();
        observation += 1;
        idle.capture.observe_upstream_loss(UpstreamLoss {
            since_ms,
            at_ms: Some(at_ms),
            observation: Some(observation),
            ..Default::default()
        });
        since_ms = Some(at_ms);
        first = first.or(idle.registry.oldest());
        std::thread::sleep(TICK * 2);
    }
    let first = first.expect("no ping guard");
    let held = idle.registry.oldest().expect("no ping guard");
    assert!(held > first, "the guard did not move: {held}");
    first
}

/// The real idle state. A guard that is at or past the watermark is nothing to
/// commit for: the idle beat alone commits.
#[test]
fn a_pinging_daemon_with_no_events_costs_one_commit_an_idle_interval() {
    let interval = TICK * 50;
    let started = Instant::now();
    let idle = idle(TICK, interval, |_| {});
    let first = ping_for(&idle, interval * 4);
    // After a stall the next beat may still be due.
    wait_for("the watermark to move", || idle.watermark() > first);
    let beats = idle.beats.load(Ordering::SeqCst);
    // Never more than one an interval, however slowly the machine runs.
    let most = started.elapsed().as_millis() / interval.as_millis();
    assert!(beats >= 1 && beats as u128 <= most, "{beats} of {most}");
}

/// An open outage is pending but not due: its row is written when the daemon
/// comes back, and until then its pin and the last guard are nothing new.
#[test]
fn an_open_daemon_outage_costs_no_commit_before_the_idle_beat() {
    let idle = idle(TICK, HOUR, |_| {});
    ping_for(&idle, TICK * 10);
    // One commit, to bring the watermark up to the last guard: as an idle
    // beat leaves it.
    idle.capture
        .shared
        .lose(|l| &mut l.queue, 1, idle.registry.accept().ok());
    wait_for("the queue-overflow row", || {
        idle.has_gap(GapCause::QueueOverflow)
    });
    // The row commits before the beat's last commit: wait for all of it.
    wait_for("the beat to finish", || {
        idle.capture.stats().heartbeats >= 1
    });
    idle.settle();
    assert_eq!(Some(idle.watermark()), idle.registry.oldest());
    let beats = idle.beats.load(Ordering::SeqCst);
    idle.capture.daemon_down();
    idle.settle();
    idle.settle();
    assert_eq!(idle.beats.load(Ordering::SeqCst), beats);
    assert!(!idle.has_gap(GapCause::DaemonDisconnected));
}

/// A store with a session, for driving a [`Pulse`] by hand. The registry's
/// clock advances with real time and runs `on_read` first.
fn by_hand(
    on_read: impl Fn() + Send + Sync + 'static,
) -> (tempfile::TempDir, Engine, PinRegistry, LedgerLimits) {
    let root = tempdir();
    let state = state_dir(&root);
    let location = locate(Mode::User, Some(&state)).unwrap();
    let consent = Consent {
        text_id: "t".into(),
        accepted_ms: 1,
    };
    enable(&location, consent).unwrap();
    let started = Instant::now();
    let registry = PinRegistry::with_clock(Arc::new(move || {
        on_read();
        START + started.elapsed().as_millis() as i64
    }));
    let mut engine = engine_at(&location);
    let limits = LedgerLimits::from_budget(engine.budget());
    engine.begin_session(&registry, &limits).unwrap();
    (root, engine, registry, limits)
}

/// A tally waiting to be written, so the next tick beats whatever the time.
fn one_loss(registry: &PinRegistry) -> Mutex<Losses> {
    let mut losses = Losses::new();
    let _ = losses.queue.record(registry, 1);
    Mutex::new(losses)
}

/// A tick reads the clock several times. A stall at any of them must not leave
/// a later sample pairing a new wall time with an old monotonic one.
#[test]
fn a_stall_at_any_clock_read_of_a_tick_is_not_read_as_a_clock_step() {
    for nth in 1..=4 {
        // Stalls the clock read this many reads from now, once.
        let countdown = Arc::new(AtomicUsize::new(0));
        let reads = countdown.clone();
        let (_root, mut engine, registry, limits) = by_hand(move || {
            if reads.load(Ordering::SeqCst) > 0 && reads.fetch_sub(1, Ordering::SeqCst) == 1 {
                // Longer than the slew tolerance.
                std::thread::sleep(Duration::from_millis(1_500));
            }
        });
        let losses = one_loss(&registry);
        let mut pulse = Pulse::new(Duration::ZERO, HOUR, registry.now());
        countdown.store(nth, Ordering::SeqCst);
        assert!(pulse
            .beat(&mut engine, &registry, &limits, &losses)
            .unwrap());
        assert_eq!(
            countdown.load(Ordering::SeqCst),
            0,
            "read {nth} did not run"
        );
        pulse
            .beat(&mut engine, &registry, &limits, &losses)
            .unwrap();
        assert!(!pulse.take_jumped(), "a stall at read {nth} became a jump");
    }
}

/// Stamped after the commit, the beat due on the twelfth tick of five seconds
/// came on the thirteenth.
#[test]
fn the_idle_interval_runs_from_the_tick_not_the_end_of_its_commit() {
    let slow = Arc::new(AtomicBool::new(false));
    let armed = slow.clone();
    let (_root, mut engine, registry, limits) = by_hand(|| {});
    engine.fault_before_commit_for_test(Box::new(move || {
        if armed.swap(false, Ordering::SeqCst) {
            std::thread::sleep(Duration::from_millis(1_500));
        }
        None
    }));
    let losses = one_loss(&registry);
    let interval = Duration::from_secs(1);
    let mut pulse = Pulse::new(Duration::ZERO, interval, registry.now());
    slow.store(true, Ordering::SeqCst);
    assert!(pulse.due());
    assert!(pulse
        .beat(&mut engine, &registry, &limits, &losses)
        .unwrap());
    assert!(pulse.due());
    assert!(
        pulse
            .beat(&mut engine, &registry, &limits, &losses)
            .unwrap(),
        "more than the interval has passed since the last tick that beat"
    );
}

/// A queue with no room cannot keep the shutdown wake for a writer that is not
/// yet waiting, so that writer must not sleep until a deadline.
#[test]
fn a_writer_that_no_wake_can_be_left_for_polls() {
    let idle = idle_with(HOUR, HOUR, |_| {}, |c| c.queue_max_count = 0);
    wait_for("turns with no deadline due", || {
        idle.capture.writer_turns_for_test() >= 2
    });
}

#[test]
fn a_zero_interval_is_polled_not_spun_on() {
    let idle = idle(Duration::ZERO, HOUR, |_| {});
    std::thread::sleep(Duration::from_millis(700));
    let turns = idle.capture.writer_turns_for_test();
    // About one a poll; a spinning writer takes thousands.
    assert!(turns < 50, "{turns} turns");
}
