//! Loaded kernel-module audit.
//!
//! Enumerates `/proc/modules` and classifies each loaded module through the
//! baseline spec's own three-tier provenance model (privileged spec §2) —
//! NOT a bespoke hardware-dependent "expected modules" allowlist:
//!
//!   1. Shipped under the base OSTree tree's `/usr/lib/modules/$(uname -r)/`
//!      → expected (base tree).
//!   2. Shipped by a layered/DKMS package (`rpm -qf` resolves an owner)
//!      → expected (layered package).
//!   3. Neither → anomalous. Severity is informed by signature status: an
//!      unsigned module outside both tiers is exactly the signal a
//!      rootkit-installed module would produce.
//!
//! A loaded module with no module file on disk is anomalous too. A lookup that
//! fails leaves that module unchecked; the others are still audited.

use std::time::{Duration, Instant};

use crate::error::Result;
use crate::facts::{ModuleOwner, SystemFacts};
use crate::model::{CheckType, Finding};

/// Module provenance, mirroring the baseline spec's file-provenance tiers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Provenance {
    BaseTree,
    LayeredPackage(String),
    /// Owned by no package.
    Anomalous {
        signed: Option<bool>,
    },
    NoFile,
}

/// Parse the module names (first whitespace-delimited column) from
/// `/proc/modules` content.
pub fn parse_loaded_modules(proc_modules: &str) -> Vec<String> {
    proc_modules
        .lines()
        .filter_map(|line| line.split_whitespace().next())
        .filter(|name| !name.is_empty())
        .map(|name| name.to_string())
        .collect()
}

/// Classify one module against the three tiers using the provided facts.
///
/// Kept as a standalone function taking `&dyn SystemFacts` + the precomputed
/// base-tree set so it is unit-testable against synthetic provenance data.
pub fn classify_module(
    module: &str,
    base_tree: &std::collections::HashSet<String>,
    facts: &dyn SystemFacts,
) -> Result<Provenance> {
    if base_tree.contains(module) {
        return Ok(Provenance::BaseTree);
    }
    match facts.module_layered_package(module)? {
        ModuleOwner::Package(pkg) => return Ok(Provenance::LayeredPackage(pkg)),
        ModuleOwner::NoFile => return Ok(Provenance::NoFile),
        ModuleOwner::Unowned => {}
    }
    // Tier 3: anomalous. Signature presence informs severity/detail.
    // A failed signature check leaves the finding, with the signature unknown.
    let signed = facts.module_signed(module).ok();
    Ok(Provenance::Anomalous { signed })
}

/// Time the whole audit may spend before the remaining modules are left
/// unchecked, so that hanging lookups cannot use up the scan watchdog. The sum
/// is asserted next to `file_drift::FILE_DRIFT_BUDGET`.
pub const MODULE_AUDIT_BUDGET: Duration = Duration::from_secs(8);

/// What the audit found, and which modules it could not check and why.
#[derive(Debug, Default)]
pub struct ModuleAudit {
    pub findings: Vec<Finding>,
    pub unchecked: Vec<(String, String)>,
}

/// Audit all loaded modules, returning one finding per anomalous module.
/// Base-tree and layered-package modules produce no finding (expected).
pub fn audit_modules(facts: &dyn SystemFacts) -> Result<ModuleAudit> {
    audit_modules_within(facts, MODULE_AUDIT_BUDGET)
}

fn audit_modules_within(facts: &dyn SystemFacts, budget: Duration) -> Result<ModuleAudit> {
    let proc_modules = facts.proc_modules()?;
    let base_tree: std::collections::HashSet<String> =
        facts.base_tree_modules()?.into_iter().collect();

    let mut audit = ModuleAudit::default();
    let started = Instant::now();
    for module in parse_loaded_modules(&proc_modules) {
        let provenance = if !base_tree.contains(&module) && started.elapsed() >= budget {
            Err("module audit time budget exceeded".to_string())
        } else {
            classify_module(&module, &base_tree, facts).map_err(|e| e.to_string())
        };
        let why = match provenance {
            Err(reason) => {
                audit.unchecked.push((module, reason));
                continue;
            }
            Ok(Provenance::BaseTree | Provenance::LayeredPackage(_)) => continue,
            Ok(Provenance::NoFile) => "there is no module file on disk for it".to_string(),
            Ok(Provenance::Anomalous { signed }) => {
                let sig_note = match signed {
                    Some(true) => "signed",
                    Some(false) => "unsigned (modinfo sig_key empty)",
                    None => "its signature could not be checked",
                };
                format!("its module file is owned by no package; {sig_note}")
            }
        };
        audit.findings.push(Finding::anomalous(
            CheckType::ModuleAnomaly,
            format!("module:{module}"),
            format!("loaded module '{module}' not found in base tree /usr/lib/modules; {why}"),
        ));
    }
    Ok(audit)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::facts::testing::SyntheticFacts;

    #[test]
    fn parses_proc_modules_names() {
        let content = "\
xfs 2916352 1 - Live 0xffffffffc0a00000
nvidia 62640128 456 - Live 0xffffffffc0400000 (POE)
";
        assert_eq!(parse_loaded_modules(content), vec!["xfs", "nvidia"]);
    }

    #[test]
    fn base_tree_module_is_expected() {
        let facts = SyntheticFacts::new().with_base_tree_modules(["xfs"]);
        let base: std::collections::HashSet<String> = ["xfs".to_string()].into_iter().collect();
        assert_eq!(
            classify_module("xfs", &base, &facts).unwrap(),
            Provenance::BaseTree
        );
    }

    #[test]
    fn layered_package_module_is_expected() {
        let facts = SyntheticFacts::new().with_layered_module("nvidia", "akmod-nvidia-3:550.el9");
        let base = std::collections::HashSet::new();
        assert_eq!(
            classify_module("nvidia", &base, &facts).unwrap(),
            Provenance::LayeredPackage("akmod-nvidia-3:550.el9".to_string())
        );
    }

    #[test]
    fn unknown_unsigned_module_is_anomalous() {
        let facts = SyntheticFacts::new(); // no base tree, no layered owner, unsigned
        let base = std::collections::HashSet::new();
        assert_eq!(
            classify_module("xyz_hidden", &base, &facts).unwrap(),
            Provenance::Anomalous {
                signed: Some(false)
            }
        );
    }

    #[test]
    fn audit_flags_only_the_anomalous_module() {
        let facts = SyntheticFacts::new()
            .with_proc_modules(
                "xfs 1 0 - Live 0x0\nnvidia 1 0 - Live 0x0\nxyz_hidden 1 0 - Live 0x0\n",
            )
            .with_base_tree_modules(["xfs"])
            .with_layered_module("nvidia", "akmod-nvidia");
        let findings = audit_modules(&facts).unwrap().findings;
        assert_eq!(findings.len(), 1);
        assert_eq!(findings[0].path, "module:xyz_hidden");
        assert!(findings[0].detail.contains("unsigned"));
    }

    #[test]
    fn a_failed_signature_check_is_not_reported_as_unsigned() {
        let facts = SyntheticFacts::new()
            .with_proc_modules("weird 1 0 - Live 0x0\n")
            .with_failure("signature:weird");
        let findings = audit_modules(&facts).unwrap().findings;
        assert_eq!(findings.len(), 1);
        assert!(findings[0].detail.ends_with("could not be checked"));
        assert!(!findings[0].detail.contains("unsigned"));
    }

    #[test]
    fn signed_unknown_module_notes_signature() {
        let facts = SyntheticFacts::new()
            .with_proc_modules("weird 1 0 - Live 0x0\n")
            .with_signed_module("weird");
        let findings = audit_modules(&facts).unwrap().findings;
        assert_eq!(findings.len(), 1);
        assert!(findings[0].detail.contains("signed"));
        assert!(!findings[0].detail.contains("unsigned"));
    }

    #[test]
    fn findings_say_whether_there_is_no_file_or_no_owner() {
        let facts = SyntheticFacts::new()
            .with_proc_modules("ghost 1 0 - Live 0x0\nloose 1 0 - Live 0x0\n")
            .with_module_without_file("ghost");
        let store = crate::store::ScanStore::open_in_memory().unwrap();
        let report = crate::scan::run_privileged_scan(&facts, &store).unwrap();
        let detail = |path: &str| {
            let found = report.reconciled.new.iter().find(|f| f.path == path);
            found.unwrap().detail.clone()
        };
        let ghost = detail("module:ghost");
        assert!(ghost.contains("no module file"), "{ghost}");
        assert!(!ghost.contains("sig_key"), "{ghost}");
        let loose = detail("module:loose");
        assert!(loose.contains("owned by no package"), "{loose}");
    }

    #[test]
    fn modules_past_the_time_budget_are_unchecked_not_clean() {
        let facts = SyntheticFacts::new()
            .with_proc_modules("xfs 1\nrk 1\n")
            .with_base_tree_modules(["xfs"]);
        let audit = audit_modules_within(&facts, Duration::ZERO).unwrap();
        assert!(audit.findings.is_empty());
        assert_eq!(audit.unchecked.len(), 1);
        assert_eq!(audit.unchecked[0].0, "rk");
    }
}
