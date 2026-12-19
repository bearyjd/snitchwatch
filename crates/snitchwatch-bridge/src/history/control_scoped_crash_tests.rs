//! PR 10b: a `kill -9` inside a retention reduction. A child process runs
//! the real gate and kills itself after the named step; this process
//! restarts a gate on what is left.

use std::os::unix::process::ExitStatusExt;
use std::path::Path;
use std::process::Command;

use super::control::{ControlGate, Limits};
use super::control_scoped::ScopedStep;
use super::control_support::{consent, count, event};
use super::control_wire::now_ms;
use super::test_support::{state_dir, tempdir};
use super::{enable, locate, settings, Mode};

const KILL_AT: &str = "SW_SCOPED_CRASH_AT";
const STATE: &str = "SW_SCOPED_CRASH_STATE";
const DAY_MS: i64 = 86_400_000;

/// The child: 400 old rows and two new ones, reduce to 7 days, die at the step.
/// One confirmed pass removes at most a tenth of the 402 rows: 40, so two
/// chunks (32, then 8).
#[test]
fn reduce_child() {
    let (Ok(at), Ok(state)) = (std::env::var(KILL_AT), std::env::var(STATE)) else {
        return;
    };
    let gate = ControlGate::start(Mode::User, Some(Path::new(&state)), Limits::default());
    let capture = gate.slot().get().expect("recording");
    let now = now_ms();
    let mut events: Vec<_> = (0..400)
        .map(|i| {
            // Ten processes: admission lets one process take 100 at most.
            event(
                &format!("/opt/canary-5521/bin{}", i % 10),
                &format!("{i}.canary-5521.example"),
                now - 10 * DAY_MS + i,
            )
        })
        .collect();
    events.push(event("/usr/bin/curl", "new0.example", now - 1_000));
    events.push(event("/usr/bin/curl", "new1.example", now - 900));
    capture.observe(&events.iter().collect::<Vec<_>>());
    let location = locate(Mode::User, Some(Path::new(&state))).unwrap();
    while count(&location, "SELECT COUNT(*) FROM events") < 402 {
        std::thread::sleep(Duration::from_millis(5));
    }
    let connection = gate.open_preview_session();
    let session = connection.handle();
    let token = session.preview_retention(7).unwrap().token;
    let kill = |step: ScopedStep| {
        if format!("{step:?}") == at {
            // SAFETY: kill(2) on our own pid; no memory is touched.
            unsafe { libc::kill(libc::getpid(), libc::SIGKILL) };
        }
    };
    let _ = session.reduce_retention_observed(token, &kill);
}

use std::time::Duration;

#[test]
fn a_kill_between_chunks_leaves_whole_chunks_and_the_new_retention() {
    // (step, old rows left, retention days on disk)
    for (step, old_left, days) in [
        ("Begin", 400, 30),
        ("SettingsSaved", 400, 7),
        ("Chunk(1)", 368, 7),
        ("Chunk(2)", 360, 7),
        ("Evicted", 360, 7),
    ] {
        let root = tempdir();
        let state = state_dir(&root);
        let location = locate(Mode::User, Some(&state)).unwrap();
        enable(&location, consent()).unwrap();
        let status = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "history::control_scoped_crash_tests::reduce_child",
            ])
            .args(["--test-threads=1", "--nocapture"])
            .env(KILL_AT, step)
            .env(STATE, &state)
            .status()
            .unwrap();
        assert_eq!(status.signal(), Some(libc::SIGKILL), "{step}: {status:?}");
        let old = "SELECT COUNT(*) FROM events WHERE dst_host LIKE '%canary-5521%'";
        assert_eq!(count(&location, old), old_left, "{step}");
        assert_eq!(
            count(
                &location,
                "SELECT COUNT(*) FROM events WHERE dst_host LIKE 'new%'"
            ),
            2,
            "{step}"
        );
        assert_eq!(
            count(
                &location,
                "SELECT COUNT(*) FROM pragma_integrity_check WHERE integrity_check <> 'ok'"
            ),
            0,
            "{step}"
        );
        // Removed rows and their marker are one transaction: either both or
        // neither, per chunk.
        let removed = 400 - old_left;
        assert_eq!(
            count(
                &location,
                "SELECT COALESCE(SUM(count), 0) FROM gaps WHERE cause = 'evicted'"
            ),
            removed,
            "{step}"
        );
        let on_disk = settings::load_read_only(&location).unwrap().unwrap();
        assert_eq!(i64::from(on_disk.retention_days), days, "{step}");
        // Restart: history is still enabled and records again.
        let gate = ControlGate::start(Mode::User, Some(&state), Limits::default());
        assert!(gate.slot().get().is_some(), "{step}: recording again");
    }
}

/// The child: 70 rows inside a range and two outside, delete the range, die
/// at the step.
#[test]
fn range_child() {
    let (Ok(at), Ok(state)) = (std::env::var(KILL_AT), std::env::var(STATE)) else {
        return;
    };
    let gate = ControlGate::start(Mode::User, Some(Path::new(&state)), Limits::default());
    let capture = gate.slot().get().expect("recording");
    let mut events: Vec<_> = (0..70)
        .map(|i| {
            event(
                "/opt/canary-5521/bin",
                &format!("{i}.canary-5521.example"),
                1_000 + i,
            )
        })
        .collect();
    events.push(event("/usr/bin/curl", "new0.example", 5_000_000));
    events.push(event("/usr/bin/curl", "new1.example", 5_000_001));
    capture.observe(&events.iter().collect::<Vec<_>>());
    let location = locate(Mode::User, Some(Path::new(&state))).unwrap();
    while count(&location, "SELECT COUNT(*) FROM events") < 72 {
        std::thread::sleep(Duration::from_millis(5));
    }
    let connection = gate.open_preview_session();
    let session = connection.handle();
    let token = session.preview_range(0, 2_000_000).unwrap().token;
    let kill = |step: ScopedStep| {
        if format!("{step:?}") == at {
            // SAFETY: kill(2) on our own pid; no memory is touched.
            unsafe { libc::kill(libc::getpid(), libc::SIGKILL) };
        }
    };
    let _ = session.delete_range_observed(token, &kill);
}

#[test]
fn a_kill_inside_a_range_delete_leaves_whole_chunks_with_one_merged_marker() {
    // (step, range rows left, evicted rows in the ledger)
    for (step, left, markers) in [
        ("Begin", 70, 0),
        ("Chunk(1)", 38, 1),
        ("Chunk(2)", 6, 1),
        ("Chunk(3)", 0, 1),
        ("Evicted", 0, 1),
    ] {
        let root = tempdir();
        let state = state_dir(&root);
        let location = locate(Mode::User, Some(&state)).unwrap();
        enable(&location, consent()).unwrap();
        let status = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "history::control_scoped_crash_tests::range_child",
            ])
            .args(["--test-threads=1", "--nocapture"])
            .env(KILL_AT, step)
            .env(STATE, &state)
            .status()
            .unwrap();
        assert_eq!(status.signal(), Some(libc::SIGKILL), "{step}: {status:?}");
        let old = "SELECT COUNT(*) FROM events WHERE dst_host LIKE '%canary-5521%'";
        assert_eq!(count(&location, old), left, "{step}");
        assert_eq!(
            count(
                &location,
                "SELECT COUNT(*) FROM events WHERE dst_host LIKE 'new%'"
            ),
            2,
            "{step}: nothing outside the range was touched"
        );
        assert_eq!(
            count(
                &location,
                "SELECT COUNT(*) FROM pragma_integrity_check WHERE integrity_check <> 'ok'"
            ),
            0,
            "{step}"
        );
        // Each chunk and its marker are one transaction, and the chunks'
        // markers merge: the count says exactly how many rows went.
        assert_eq!(
            count(
                &location,
                "SELECT COUNT(*) FROM gaps WHERE cause = 'evicted'"
            ),
            markers,
            "{step}"
        );
        assert_eq!(
            count(
                &location,
                "SELECT COALESCE(SUM(count), 0) FROM gaps WHERE cause = 'evicted'"
            ),
            70 - left,
            "{step}"
        );
        let gate = ControlGate::start(Mode::User, Some(&state), Limits::default());
        assert!(gate.slot().get().is_some(), "{step}: recording again");
    }
}
