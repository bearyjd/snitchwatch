//! `modinfo -n` not-found allowance, the `rpm -qf` owner miss the module audit
//! relies on, and how a primitive the watchdog kills shows up.
use super::*;
use crate::facts::{LiveSystem, SystemFacts};

const NOT_FOUND: &str = "modinfo: ERROR: Module rk not found.\\n";

fn sh(script: &str, allow: Allow) -> io::Result<String> {
    capture_allowing(
        Command::new("/usr/bin/sh").args(["-c", script]),
        Duration::from_millis(250),
        allow,
    )
}

fn modinfo() -> Allow {
    allowance("modinfo", &["-n", "rk"])
}

#[test]
fn only_kmods_exact_not_found_exit_means_no_module_file() {
    let _lock = serial();
    let script = format!("printf '{NOT_FOUND}' >&2; exit 1");
    assert_eq!(sh(&script, modinfo()).unwrap(), "");
    for other in [
        "printf 'modinfo: ERROR: Module other not found.\\n' >&2; exit 1".to_string(),
        format!("printf 'libkmod: broken\\n{NOT_FOUND}' >&2; exit 1"),
        format!("echo x; printf '{NOT_FOUND}' >&2; exit 1"),
        format!("printf '{NOT_FOUND}' >&2; exit 2"),
        format!("printf '{NOT_FOUND}' >&2; kill -KILL $$"),
        "exit 1".to_string(),
    ] {
        assert!(sh(&other, modinfo()).is_err(), "{other}");
    }
    assert!(sh(&script, allowance("modinfo", &["-F", "sig_key", "rk"])).is_err());
}

#[test]
fn the_module_owner_miss_is_data_unless_rpm_also_complains() {
    let _lock = serial();
    let allow = || allowance("rpm", &["-qf", "/x"]);
    let miss = "printf 'file /x is not owned by any package\\n'";
    assert!(sh(&format!("{miss}; exit 1"), allow()).is_ok());
    let broken = format!("{miss}; echo 'error: rpmdb' >&2; exit 1");
    assert!(sh(&broken, allow()).is_err());
}

#[test]
fn a_primitive_killed_by_the_watchdog_is_only_visible_through_the_facts() {
    let _lock = serial();
    assert!(!LiveSystem::new().watchdog_expired());
    let killer = std::thread::spawn(|| {
        while active_pid() == 0 {
            std::thread::sleep(Duration::from_millis(1));
        }
        let _scope = ExpiryScope::enter().unwrap();
        kill_active_group();
    });
    let error = run_with_deadline("sleep", &["5"], Duration::from_secs(10)).unwrap_err();
    killer.join().unwrap();
    // It looks like any other failed primitive...
    assert!(!is_watchdog_expired(&error), "{error}");
    // ...so the scan has to ask.
    assert!(LiveSystem::new().watchdog_expired());
}
