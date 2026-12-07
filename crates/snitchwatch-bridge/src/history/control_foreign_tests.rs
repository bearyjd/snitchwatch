//! #444: what takes the name `history.db` between the recheck and the rename
//! is not the store that was checked. It is never replaced and never
//! recorded into.

use std::fs;
use std::path::Path;

use super::control::{Limits, Refused};
use super::control_clear_tests::{feed_canary, wait_rows};
use super::control_files::{with_fault, Fault, Step};
use super::control_staged_tests::{previewed_with_one_to_carry, staged_left};
use super::control_support::count;
use super::control_tests::{gate_rig, GateRig};

/// A valid store that is not the one being cleared: a copy with one more row,
/// kept outside the history directory.
fn another_store(rig: &GateRig) -> Vec<u8> {
    let side = rig.root.path().join("restored.db");
    fs::copy(rig.location.db_path(), &side).unwrap();
    let db = rusqlite::Connection::open(&side).unwrap();
    db.execute(
        "INSERT INTO events (ts_ms, dst_host, action, answered_by) \
         VALUES (1, 'restored.example', 'allow', 'rule')",
        [],
    )
    .unwrap();
    drop(db);
    fs::read(&side).unwrap()
}

/// Puts that store under the live name, as restoring a backup would.
fn restore_over(rig: &GateRig, live: &Path) {
    fs::rename(rig.root.path().join("restored.db"), live).unwrap();
}

fn assert_left_alone(rig: &GateRig, planted: &[u8], case: &str) {
    assert!(rig.gate.slot().get().is_none(), "{case}: recording off");
    assert_eq!(
        fs::read(rig.location.db_path()).unwrap(),
        planted,
        "{case}: not a byte of it changed"
    );
    assert_eq!(
        count(&rig.location, "SELECT COUNT(*) FROM sessions"),
        1,
        "{case}: no session was written into it"
    );
    assert_eq!(staged_left(rig), Vec::<String>::new(), "{case}");
}

fn assert_says_recording_stays_off(result: &Result<(), Refused>, case: &str) {
    let Err(Refused::RollbackFailed { reason, .. }) = result else {
        panic!("{case}: {result:?}");
    };
    assert!(reason.contains("history.db"), "{case}: {reason}");
    assert!(reason.contains("left as it was"), "{case}: {reason}");
    assert!(reason.contains("recording stays off"), "{case}: {reason}");
}

#[test]
fn a_store_swapped_in_after_the_recheck_is_not_replaced() {
    for step in [Step::Begin, Step::Created, Step::Staged] {
        let (rig, token) = previewed_with_one_to_carry();
        let planted = std::cell::RefCell::new(Vec::new());
        let result = rig.gate.clear_observed(token, &|at| {
            if at == step {
                planted.replace(another_store(&rig));
                restore_over(&rig, &rig.location.db_path());
            }
        });
        let case = format!("{step:?}");
        assert_says_recording_stays_off(&result, &case);
        let Err(Refused::RollbackFailed { refused, .. }) = &result else {
            unreachable!();
        };
        assert!(
            refused.contains("not the store that was checked"),
            "{refused}"
        );
        assert_left_alone(&rig, &planted.borrow(), &case);
    }
}

#[test]
fn a_swapped_store_is_a_plain_refusal_when_not_recording() {
    let rig = gate_rig(Limits::default());
    feed_canary(&rig, 1);
    wait_rows(&rig, 1);
    rig.gate.disable().unwrap();
    let token = rig.gate.preview().unwrap().token;
    let db = rusqlite::Connection::open(rig.location.db_path()).unwrap();
    db.execute(
        "INSERT INTO events (ts_ms, action, answered_by) VALUES (1, 'allow', 'rule')",
        [],
    )
    .unwrap();
    drop(db);
    let planted = std::cell::RefCell::new(Vec::new());
    let result = rig.gate.clear_observed(token, &|at| {
        if at == Step::Staged {
            planted.replace(another_store(&rig));
            restore_over(&rig, &rig.location.db_path());
        }
    });
    let Err(Refused::Files(reason)) = &result else {
        panic!("{result:?}");
    };
    assert!(reason.contains("nothing was replaced"), "{reason}");
    assert_left_alone(&rig, &planted.borrow(), "off");
}

#[test]
fn a_staging_failure_beside_a_swapped_store_does_not_record_into_it() {
    let (rig, token) = previewed_with_one_to_carry();
    let planted = std::cell::RefCell::new(Vec::new());
    let result = with_fault(Fault::StagedSync, || {
        rig.gate.clear_observed(token, &|at| {
            if at == Step::Carried {
                planted.replace(another_store(&rig));
                restore_over(&rig, &rig.location.db_path());
            }
        })
    });
    assert_says_recording_stays_off(&result, "staging");
    assert_left_alone(&rig, &planted.borrow(), "staging");
}

#[test]
fn a_store_that_appears_where_there_was_none_is_not_recorded_into() {
    let rig = gate_rig(Limits::default());
    feed_canary(&rig, 1);
    wait_rows(&rig, 1);
    let planted = another_store(&rig);
    fs::remove_file(rig.location.db_path()).unwrap();
    let token = rig.gate.preview().unwrap().token;
    let result = rig.gate.clear_observed(token, &|at| {
        if at == Step::Staged {
            restore_over(&rig, &rig.location.db_path());
        }
    });
    assert_says_recording_stays_off(&result, "appeared");
    assert_left_alone(&rig, &planted, "appeared");
}
