//! `DepthBudget` (issue #485, M3).

use super::depth::{MAX_RESCAN_DEPTH, MAX_SHELL_DEPTH, MAX_WRAPPER_DEPTH};
use super::{CapHit, DepthBudget, Scope};

#[test]
fn caps_are_the_spec_values() {
    assert_eq!(
        (MAX_WRAPPER_DEPTH, MAX_SHELL_DEPTH, MAX_RESCAN_DEPTH),
        (4, 3, 2)
    );
    let b = DepthBudget::new();
    assert_eq!(b.remaining(Scope::Wrapper), 4);
    assert_eq!(b.remaining(Scope::Shell), 3);
    assert_eq!(b.remaining(Scope::Rescan), 2);
}

#[test]
fn fourth_wrapper_is_ok_and_fifth_hits_the_wrapper_cap() {
    let mut b = DepthBudget::new();
    for _ in 0..4 {
        b = b.enter_wrapper().expect("within the cap");
    }
    assert_eq!(b.remaining(Scope::Wrapper), 0);
    assert_eq!(
        b.enter_wrapper(),
        Err(CapHit {
            scope: Scope::Wrapper
        })
    );
}

#[test]
fn third_shell_string_is_ok_and_fourth_hits_the_shell_cap() {
    let mut b = DepthBudget::new();
    for _ in 0..3 {
        b = b.enter_shell().expect("within the cap");
    }
    assert_eq!(
        b.enter_shell(),
        Err(CapHit {
            scope: Scope::Shell
        })
    );
}

#[test]
fn second_rescan_is_ok_and_third_hits_the_rescan_cap() {
    let mut b = DepthBudget::new();
    for _ in 0..2 {
        b = b.enter_rescan().expect("within the cap");
    }
    assert_eq!(
        b.enter_rescan(),
        Err(CapHit {
            scope: Scope::Rescan
        })
    );
}

#[test]
fn each_scope_spends_only_its_own_counter() {
    let w = DepthBudget::new().enter_wrapper().unwrap();
    assert_eq!(
        (w.remaining(Scope::Shell), w.remaining(Scope::Rescan)),
        (3, 2)
    );
    let s = DepthBudget::new().enter_shell().unwrap();
    assert_eq!(
        (s.remaining(Scope::Wrapper), s.remaining(Scope::Rescan)),
        (4, 2)
    );
    let r = DepthBudget::new().enter_rescan().unwrap();
    assert_eq!(
        (r.remaining(Scope::Wrapper), r.remaining(Scope::Shell)),
        (4, 3)
    );
}

#[test]
fn an_exhausted_scope_does_not_block_the_others() {
    let mut b = DepthBudget::new();
    for _ in 0..4 {
        b = b.enter_wrapper().unwrap();
    }
    assert!(b.enter_wrapper().is_err());
    // The ordinary leftover element (`watch 'curl -u me:S3cret x'`) still gets
    // its rescan, and a shell string inside it still gets its budget.
    let b = b.enter_rescan().expect("rescan budget is separate");
    assert!(b.enter_shell().is_ok());
}

#[test]
fn entering_a_child_leaves_the_parent_unchanged() {
    let parent = DepthBudget::new();
    let child = parent.enter_wrapper().unwrap();
    assert_eq!(parent.remaining(Scope::Wrapper), 4);
    assert_eq!(child.remaining(Scope::Wrapper), 3);
    // Two siblings of one parent each get the same budget.
    assert_eq!(parent.enter_wrapper().unwrap(), child);
}

#[test]
fn a_single_leftover_never_reaches_a_cap() {
    // One rescan level is the ordinary case; it must not be near the cap.
    let b = DepthBudget::new().enter_rescan().unwrap();
    assert_eq!(b.remaining(Scope::Rescan), MAX_RESCAN_DEPTH - 1);
    assert!(b.enter_rescan().is_ok());
}
