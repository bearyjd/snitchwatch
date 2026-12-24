//! Orchestration: run all privileged-tier sub-checks as ordered sub-steps of
//! ONE invocation (privileged spec §3), producing one scan report.
//!
//! Ordering (spec §3): file-integrity → kargs drift → module audit →
//! Secure Boot/lockdown → chkrootkit (slowest, last, so a cancelled
//! long-running scan still records the cheaper checks' results).
//!
//! A sub-check that is unavailable or fails is recorded as a `SkippedCheck`
//! and the scan continues — a degraded scan is visibly degraded, never
//! silently "all clear". Only a store failure or the whole-scan watchdog ends
//! it without a report.

use scanner_core::deployment::{parse_status_json, DeploymentState};

use crate::checks::{file_drift, kargs, lockdown, modules, rootkit};
use crate::error::{Result, ScanError};
use crate::facts::SystemFacts;
use crate::model::{CheckType, Classification, Finding, SkippedCheck};
use crate::store::{ReconcileReport, ScanStore, TIER_PRIVILEGED};

/// Full result of one privileged-tier invocation.
#[derive(Debug, Default)]
pub struct ScanReport {
    pub scan_id: i64,
    /// Anomalous findings, reconciled into new / still-outstanding / resolved.
    pub reconciled: ReconcileReport,
    /// Informational (non-anomaly) findings, e.g. current Secure Boot state.
    pub informational: Vec<Finding>,
    /// Sub-checks that could not run (missing primitive / not installed).
    pub skipped: Vec<SkippedCheck>,
}

/// Wire form of `--json` output. `scanner-broker::Report` and the Kirigami
/// scanner summary consume it; `tests/report_contract.rs` pins the shape.
pub fn report_json(report: &ScanReport) -> serde_json::Value {
    let pairs = |v: &[crate::store::ReconciledFinding]| {
        v.iter()
            .map(|f| serde_json::json!({"path": f.path, "detail": f.detail}))
            .collect::<Vec<_>>()
    };
    serde_json::json!({
        "scan_id": report.scan_id,
        "new": pairs(&report.reconciled.new),
        "still_outstanding": pairs(&report.reconciled.still_outstanding),
        "resolved": report.reconciled.resolved.iter().map(|f| serde_json::json!({"path": f.path})).collect::<Vec<_>>(),
        "informational": report.informational.iter().map(|f| serde_json::json!({"path": f.path, "detail": f.detail})).collect::<Vec<_>>(),
        "skipped": report.skipped.iter().map(|s| serde_json::json!({"check": s.check, "reason": s.reason})).collect::<Vec<_>>(),
    })
}

/// The scan's single `rpm-ostree status --json` read, parsed.
fn read_deployment(facts: &dyn SystemFacts) -> Result<DeploymentState> {
    parse_status_json(&facts.deployment_status_json()?).map_err(|e| ScanError::Io {
        path: "rpm-ostree status --json".to_string(),
        source: std::io::Error::new(std::io::ErrorKind::InvalidData, e.to_string()),
    })
}

/// Run the ordered privileged-tier scan against `facts`, persisting results
/// to `store`. The booted deployment checksum (from the one
/// `rpm-ostree status --json` read, `"unknown"` when unreadable) tags the
/// scan run and feeds the file-drift base-tree comparison.
pub fn run_privileged_scan(facts: &dyn SystemFacts, store: &ScanStore) -> Result<ScanReport> {
    let deployment = read_deployment(facts);
    let tag = deployment
        .as_ref()
        .map_or("unknown", |d| d.checksum.as_str());
    let scan_id = store.start_scan(tag, TIER_PRIVILEGED)?;

    let mut anomalies: Vec<Finding> = Vec::new();
    let mut informational: Vec<Finding> = Vec::new();
    let mut skipped: Vec<SkippedCheck> = Vec::new();
    // Checks that ran to completion; only these may resolve prior findings.
    let mut completed: Vec<CheckType> = Vec::new();

    // Secure Boot / lockdown values, stored together with the findings.
    let mut snapshots: Vec<(&'static str, String)> = Vec::new();

    // 1. File-integrity/drift check (rpm -Va, classified per baseline spec §1).
    //    A failed primitive is a visible skip, never an abort: the cheaper
    //    checks below must still run (privileged spec §3).
    run_file_drift_step(
        facts,
        &deployment,
        &mut anomalies,
        &mut skipped,
        &mut completed,
    );

    // 2. Kargs drift (cheap).
    match run_kargs(facts) {
        Ok(mut f) => {
            anomalies.append(&mut f);
            completed.push(CheckType::KargsDrift);
        }
        Err(e) => skipped.push(failed("kargs_drift", e)),
    }

    // 3. Loaded-module audit (cheap). It completes, and so may resolve earlier
    //    findings, only if every module was checked.
    match modules::audit_modules(facts) {
        Ok(audit) => {
            anomalies.extend(audit.findings);
            if audit.unchecked.is_empty() {
                completed.push(CheckType::ModuleAnomaly);
            } else {
                let names: Vec<String> = audit
                    .unchecked
                    .iter()
                    .map(|(name, why)| file_drift::escape_untrusted(&format!("{name} ({why})")))
                    .collect();
                skipped.push(SkippedCheck {
                    check: "module_anomaly_incomplete",
                    reason: format!(
                        "could not check loaded modules: {}; prior module findings kept open",
                        names.join(", ")
                    ),
                });
            }
        }
        Err(e) => skipped.push(failed("module_anomaly", e)),
    }

    // 4. Secure Boot / lockdown state (cheap). Transition detection reads the
    //    state_snapshots table.
    if run_state_checks(
        facts,
        store,
        &mut anomalies,
        &mut informational,
        &mut skipped,
        &mut snapshots,
    )? {
        completed.push(CheckType::LockdownState);
    }

    // 5. chkrootkit (slowest — last).
    match rootkit::scan_rootkits(facts) {
        Ok(rootkit::RootkitOutcome::Scanned(mut f)) => {
            anomalies.append(&mut f);
            completed.push(CheckType::RootkitSignature);
        }
        Ok(rootkit::RootkitOutcome::Skipped { reason }) => skipped.push(SkippedCheck {
            check: "rootkit_signature",
            reason,
        }),
        Err(e) => skipped.push(failed("rootkit_signature_failed", e)),
    }

    // Any failure above may be the watchdog's kill: record and report nothing.
    if facts.watchdog_expired() {
        return Err(ScanError::Io {
            path: "scan watchdog".to_string(),
            source: std::io::Error::new(
                std::io::ErrorKind::TimedOut,
                crate::command::WatchdogExpired,
            ),
        });
    }
    let reconciled = store.record_scan(scan_id, &anomalies, &completed, &snapshots)?;

    Ok(ScanReport {
        scan_id,
        reconciled,
        informational,
        skipped,
    })
}

/// The skip note of a check that could not run or did not finish.
fn failed(check: &'static str, error: ScanError) -> SkippedCheck {
    let reason = match error {
        ScanError::PrimitiveUnavailable(reason) => reason,
        other => other.to_string(),
    };
    SkippedCheck { check, reason }
}

/// Constant coverage note: files under `/usr` that no package owns are not
/// enumerated (`rpm -Va` cannot list them), so rule 5 covers only rpm-owned
/// files. It never blocks completion: no unowned-enumeration finding exists
/// that a run could wrongly resolve (plan 2026-11-21 Non-goals).
const UNOWNED_NOT_CHECKED: &str = "unowned files under /usr are not enumerated (rpm -Va cannot see them); see plan 2026-11-21 Non-goals";

/// Run the file-drift check. It counts as completed (so its earlier findings
/// may resolve) once `rpm -Va` was read and understood and the run is not
/// incomplete. A degraded base-tree pass (no `ostree`, no usable booted commit)
/// still counts: it reports a superset of a healthy run's anomalies, so it
/// cannot resolve what a healthy run would keep. Lines `rpm -Va` printed that
/// were not understood fail closed: reported, and nothing resolves.
fn run_file_drift_step(
    facts: &dyn SystemFacts,
    deployment: &Result<DeploymentState>,
    anomalies: &mut Vec<Finding>,
    skipped: &mut Vec<SkippedCheck>,
    completed: &mut Vec<CheckType>,
) {
    let outcome = match deployment
        .as_ref()
        .map_err(|e| ScanError::Io {
            path: "rpm-ostree status --json".to_string(),
            source: std::io::Error::other(e.to_string()),
        })
        .and_then(|d| file_drift::run_file_drift(facts, d))
    {
        Ok(outcome) => outcome,
        Err(error) => {
            skipped.push(failed("file_drift", error));
            return;
        }
    };
    anomalies.extend(outcome.findings);
    skipped.push(SkippedCheck {
        check: "file_drift_unowned",
        reason: UNOWNED_NOT_CHECKED.to_string(),
    });
    let incomplete = outcome.incomplete.is_some();
    if let Some(reason) = outcome.incomplete {
        skipped.push(SkippedCheck {
            check: "file_drift_incomplete",
            reason: format!("{reason}; prior file_drift findings kept open"),
        });
    }
    if let Some(reason) = outcome.base_tree_unavailable {
        skipped.push(SkippedCheck {
            check: "file_drift_base_tree",
            reason,
        });
    }
    if outcome.unparsed_lines > 0 {
        skipped.push(SkippedCheck {
            check: "file_drift_unparsed",
            reason: format!(
                "{} rpm -Va output lines were not understood; prior file_drift findings kept open",
                outcome.unparsed_lines
            ),
        });
    } else if !incomplete {
        completed.push(CheckType::FileDrift);
    }
}

fn run_kargs(facts: &dyn SystemFacts) -> Result<Vec<Finding>> {
    let cmdline = facts.proc_cmdline()?;
    let committed = facts.committed_kargs()?;
    Ok(kargs::diff_kargs(&cmdline, &committed))
}

/// Secure Boot + lockdown transition checks. Anomalous transitions go to
/// `anomalies`; the current-state informational findings go to
/// `informational`; the values to remember go to `snapshots`. Each dimension
/// is independent: a failed read skips only that dimension. Returns whether
/// both dimensions ran, i.e. whether `LockdownState` findings may resolve.
fn run_state_checks(
    facts: &dyn SystemFacts,
    store: &ScanStore,
    anomalies: &mut Vec<Finding>,
    informational: &mut Vec<Finding>,
    skipped: &mut Vec<SkippedCheck>,
    snapshots: &mut Vec<(&'static str, String)>,
) -> Result<bool> {
    let mut ran = 0;
    // Secure Boot.
    match facts.secure_boot_enabled() {
        Ok(enabled) => {
            let prior = store.get_state_snapshot(lockdown::SNAP_SECURE_BOOT)?;
            let eval = lockdown::eval_secure_boot(prior.as_deref(), enabled);
            snapshots.push((eval.snapshot_key, eval.new_value));
            route(eval.finding, anomalies, informational);
            ran += 1;
        }
        Err(e) => skipped.push(failed("secure_boot", e)),
    }

    // Kernel lockdown.
    match facts.lockdown_state() {
        Ok(state) => {
            let prior = store.get_state_snapshot(lockdown::SNAP_LOCKDOWN)?;
            let eval = lockdown::eval_lockdown(prior.as_deref(), &state);
            snapshots.push((eval.snapshot_key, eval.new_value));
            route(eval.finding, anomalies, informational);
            ran += 1;
        }
        Err(e) => skipped.push(failed("lockdown", e)),
    }

    Ok(ran == 2)
}

fn route(finding: Finding, anomalies: &mut Vec<Finding>, informational: &mut Vec<Finding>) {
    match finding.classification {
        Classification::Anomalous => anomalies.push(finding),
        Classification::Informational => informational.push(finding),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::facts::testing::SyntheticFacts;
    use crate::store::NOT_RECHECKED;

    fn base_facts() -> SyntheticFacts {
        SyntheticFacts::new()
            .with_proc_cmdline("BOOT_IMAGE=/vmlinuz root=UUID=x quiet")
            .with_committed_kargs("quiet")
            .with_proc_modules("xfs 1 0 - Live 0x0\n")
            .with_base_tree_modules(["xfs"])
            .with_lockdown("integrity")
            .with_secure_boot(true)
    }

    #[test]
    fn clean_system_first_scan_only_informational_and_skips() {
        let store = ScanStore::open_in_memory().unwrap();
        let report = run_privileged_scan(&base_facts(), &store).unwrap();
        // No anomalies.
        assert!(report.reconciled.new.is_empty());
        // Two informational state findings (secure boot + lockdown).
        assert_eq!(report.informational.len(), 2);
        // file_drift (rpm/rpm-ostree unconfigured here) + chkrootkit skipped.
        let skipped: Vec<_> = report.skipped.iter().map(|s| s.check).collect();
        assert!(skipped.contains(&"file_drift"));
        assert!(skipped.contains(&"rootkit_signature"));
    }

    #[test]
    fn kargs_drift_surfaces_as_new_anomaly() {
        let facts = base_facts().with_committed_kargs(""); // nothing committed → quiet is drift
        let store = ScanStore::open_in_memory().unwrap();
        let report = run_privileged_scan(&facts, &store).unwrap();
        assert!(report
            .reconciled
            .new
            .iter()
            .any(|f| f.path == "kargs:quiet"));
    }

    #[test]
    fn anomalous_module_surfaces_as_new_anomaly() {
        let facts =
            base_facts().with_proc_modules("xfs 1 0 - Live 0x0\nrk_hidden 1 0 - Live 0x0\n");
        let store = ScanStore::open_in_memory().unwrap();
        let report = run_privileged_scan(&facts, &store).unwrap();
        assert!(report
            .reconciled
            .new
            .iter()
            .any(|f| f.path == "module:rk_hidden"));
    }

    #[test]
    fn secure_boot_disable_transition_flags_between_scans() {
        let store = ScanStore::open_in_memory().unwrap();
        // Scan 1: enabled.
        run_privileged_scan(&base_facts(), &store).unwrap();
        // Scan 2: now disabled → weakening transition → anomaly.
        let facts2 = base_facts().with_secure_boot(false);
        let report = run_privileged_scan(&facts2, &store).unwrap();
        assert!(report
            .reconciled
            .new
            .iter()
            .any(|f| f.path == "lockdown:secureboot"));
    }

    #[test]
    fn chkrootkit_infection_surfaces() {
        let facts =
            base_facts().with_chkrootkit("/usr/sbin/chkrootkit", "Checking 'lkm'... INFECTED\n");
        let store = ScanStore::open_in_memory().unwrap();
        let report = run_privileged_scan(&facts, &store).unwrap();
        assert!(report
            .reconciled
            .new
            .iter()
            .any(|f| f.path == "rootkit:chkrootkit:lkm"));
    }

    #[test]
    fn unavailable_kargs_primitive_skips_not_fails() {
        // No proc_cmdline configured → PrimitiveUnavailable → skipped.
        let facts = SyntheticFacts::new()
            .with_proc_modules("xfs 1 0 - Live 0x0\n")
            .with_base_tree_modules(["xfs"])
            .with_lockdown("none")
            .with_secure_boot(false);
        let store = ScanStore::open_in_memory().unwrap();
        let report = run_privileged_scan(&facts, &store).unwrap();
        assert!(report.skipped.iter().any(|s| s.check == "kargs_drift"));
    }

    const DEPLOY: &str = r#"{"deployments":[{"booted":true,"checksum":"c","packages":[]}]}"#;

    fn drift_facts(verify: &str) -> SyntheticFacts {
        base_facts()
            .with_deployment_json(DEPLOY)
            .with_rpm_verify(verify)
            .with_owner("/usr/bin/bash", "bash")
    }

    #[test]
    fn not_understood_rpm_output_fails_closed_and_resolves_nothing() {
        let store = ScanStore::open_in_memory().unwrap();
        let tampered = drift_facts("S.5....T.    /usr/bin/bash\n");
        let r1 = run_privileged_scan(&tampered, &store).unwrap();
        assert!(r1.reconciled.new.iter().any(|f| f.path == "/usr/bin/bash"));
        assert!(!r1.skipped.iter().any(|s| s.check == "file_drift"));

        let r2 = run_privileged_scan(&drift_facts("error: odd\n"), &store).unwrap();
        assert!(r2.skipped.iter().any(|s| s.check == "file_drift_unparsed"));
        assert!(r2.reconciled.resolved.is_empty(), "{:?}", r2.reconciled);
    }

    /// Facts under which every check but file_drift reports one anomaly.
    fn noisy_facts() -> SyntheticFacts {
        base_facts()
            .with_committed_kargs("")
            .with_proc_modules("rk 1 0 - Live 0x0\n")
            .with_chkrootkit("/usr/sbin/chkrootkit", "Checking 'lkm'... INFECTED\n")
    }

    #[test]
    fn a_failed_check_is_a_skip_and_resolves_nothing() {
        for (failure, skip, finding) in [
            ("committed_kargs", "kargs_drift", "kargs:quiet"),
            ("proc_modules", "module_anomaly", "module:rk"),
            ("secure_boot", "secure_boot", "lockdown:secureboot"),
            ("lockdown", "lockdown", "lockdown:secureboot"),
            (
                "chkrootkit",
                "rootkit_signature_failed",
                "rootkit:chkrootkit:lkm",
            ),
        ] {
            let store = ScanStore::open_in_memory().unwrap();
            run_privileged_scan(&noisy_facts(), &store).unwrap();
            // Secure Boot turns off, so there is a lockdown finding to keep.
            run_privileged_scan(&noisy_facts().with_secure_boot(false), &store).unwrap();
            let facts = noisy_facts().with_secure_boot(false).with_failure(failure);
            let report = run_privileged_scan(&facts, &store)
                .unwrap_or_else(|e| panic!("{failure} aborted the scan: {e}"));
            let skipped = report.skipped.iter().find(|s| s.check == skip);
            assert!(
                skipped.is_some_and(|s| s.reason.contains("synthetic failure")),
                "{failure}: {:?}",
                report.skipped
            );
            let resolved = &report.reconciled.resolved;
            assert!(
                !resolved.iter().any(|f| f.path == finding),
                "{failure}: {resolved:?}"
            );
            // Nor may it leave the report: that reads as "nothing left".
            let open = &report.reconciled.still_outstanding;
            assert!(
                open.iter()
                    .any(|f| f.path == finding && f.detail.ends_with(NOT_RECHECKED)),
                "{failure}: {open:?}"
            );
        }
    }

    #[test]
    fn one_module_that_cannot_be_checked_does_not_stop_or_resolve_the_audit() {
        let modules = |list: &str| base_facts().with_proc_modules(list);
        let store = ScanStore::open_in_memory().unwrap();
        run_privileged_scan(&modules("a 1\nb 1\n"), &store).unwrap();

        let facts = modules("a 1\nc 1\n").with_failure("module:a");
        let report = run_privileged_scan(&facts, &store).unwrap();
        let new: Vec<_> = report.reconciled.new.iter().map(|f| &f.path).collect();
        assert_eq!(new, ["module:c"]);
        assert!(report.reconciled.resolved.is_empty(), "b stays open");
        let open: Vec<_> = report.reconciled.still_outstanding.iter().collect();
        assert_eq!(open.len(), 2, "{open:?}");
        assert!(open.iter().all(|f| f.detail.ends_with(NOT_RECHECKED)));
        assert_eq!((&*open[0].path, &*open[1].path), ("module:a", "module:b"));
        let skip = report
            .skipped
            .iter()
            .find(|s| s.check == "module_anomaly_incomplete");
        assert!(
            skip.is_some_and(|s| s.reason.contains("a (")),
            "{:?}",
            report.skipped
        );

        let report = run_privileged_scan(&modules("c 1\n"), &store).unwrap();
        assert_eq!(report.reconciled.resolved.len(), 2);
    }

    #[test]
    fn a_store_failure_aborts_and_keeps_the_secure_boot_transition() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("scans.db");
        let store = ScanStore::open(&db).unwrap();
        run_privileged_scan(&base_facts(), &store).unwrap();

        let other = rusqlite::Connection::open(&db).unwrap();
        other
            .execute_batch(
                "CREATE TRIGGER boom BEFORE INSERT ON findings \
                 BEGIN SELECT RAISE(ABORT, 'boom'); END;",
            )
            .unwrap();
        let weaker = base_facts().with_secure_boot(false);
        let error = run_privileged_scan(&weaker, &store).unwrap_err();
        assert!(matches!(error, ScanError::Sqlite(_)), "{error}");

        other.execute_batch("DROP TRIGGER boom").unwrap();
        let report = run_privileged_scan(&weaker, &store).unwrap();
        assert!(
            report
                .reconciled
                .new
                .iter()
                .any(|f| f.path == "lockdown:secureboot"),
            "the transition was lost: {:?}",
            report.reconciled
        );
    }

    #[test]
    fn an_expired_watchdog_never_yields_or_records_a_report() {
        // With and without a check failing: a primitive the watchdog killed
        // can look like any failure, or be absorbed by the check that ran it.
        for facts in [
            noisy_facts().with_watchdog_expired(),
            noisy_facts()
                .with_failure("chkrootkit")
                .with_watchdog_expired(),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let db = dir.path().join("scans.db");
            let store = ScanStore::open(&db).unwrap();
            let result = run_privileged_scan(&facts, &store);
            assert!(result.is_err(), "reported success: {result:?}");
            let count: i64 = rusqlite::Connection::open(&db)
                .unwrap()
                .query_row(
                    "SELECT (SELECT COUNT(*) FROM findings) \
                     + (SELECT COUNT(*) FROM state_snapshots) \
                     + (SELECT COUNT(*) FROM scan_runs WHERE finished_at IS NOT NULL)",
                    [],
                    |row| row.get(0),
                )
                .unwrap();
            assert_eq!(count, 0, "an expired scan recorded results");
        }
    }
}
