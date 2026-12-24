//! `SystemFacts` — the single interface every sub-check reads the host
//! through. This trait is the seam that makes the classification/diffing
//! logic testable without real hardware, `rpm-ostree`, or `chkrootkit`:
//! tests implement it with synthetic strings, production uses [`LiveSystem`]
//! which shells out to the real primitives.
//!
//! Every method returns [`ScanError::PrimitiveUnavailable`] when the
//! underlying command/path is absent, so orchestration can downgrade an
//! individual sub-check to a "skipped" note instead of failing the scan.

use std::path::Path;

use crate::checks::base_tree::{
    is_commit_hex, lookup_path_ok, parse_checksum, parse_ls_entry, CommitEntry,
};
use crate::error::{Result, ScanError};

/// What the host says about who provides a loaded module's file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ModuleOwner {
    Package(String),
    /// The module file exists and no package owns it.
    Unowned,
    /// There is no module file on disk for the loaded name.
    NoFile,
}

/// All host reads the scanner performs, behind one trait for testability.
///
/// Provenance for loaded modules is expressed via the same three tiers the
/// baseline spec uses for files: base OSTree tree, layered package, or
/// anomalous. `base_tree_modules` + `module_layered_package` feed tiers 1
/// and 2; `module_signed` informs anomaly severity for tier 3.
pub trait SystemFacts {
    /// Contents of `/proc/cmdline` — the actually-booted kernel arguments.
    fn proc_cmdline(&self) -> Result<String>;

    /// Output of `rpm-ostree kargs` — the committed kernel argument set for
    /// the active deployment (the expected-state source for kargs drift).
    fn committed_kargs(&self) -> Result<String>;

    /// Contents of `/proc/modules` (equivalently `lsmod` minus the header).
    fn proc_modules(&self) -> Result<String>;

    /// Module names shipped under the base tree's
    /// `/usr/lib/modules/$(uname -r)/`. Tier-1 provenance source.
    fn base_tree_modules(&self) -> Result<Vec<String>>;

    /// The layered/DKMS package owning `module` (tier 2), or which way there
    /// is none. A lookup that failed is an `Err`, never an absence.
    fn module_layered_package(&self, module: &str) -> Result<ModuleOwner>;

    /// Whether the whole-scan watchdog has begun to expire this process, so
    /// that nothing read so far may be trusted as a finished scan.
    fn watchdog_expired(&self) -> bool {
        false
    }

    /// Whether `module` carries a signature (`modinfo -F sig_key` non-empty).
    fn module_signed(&self, module: &str) -> Result<bool>;

    /// Active kernel lockdown token from `/sys/kernel/security/lockdown`
    /// (`none` / `integrity` / `confidentiality`).
    fn lockdown_state(&self) -> Result<String>;

    /// Secure Boot enabled? Via `mokutil --sb-state` (or EFI var read).
    fn secure_boot_enabled(&self) -> Result<bool>;

    /// Absolute path to `chkrootkit`, or `None` if not installed.
    fn chkrootkit_path(&self) -> Option<String>;

    /// Run `chkrootkit` and return its stdout. Only called when
    /// [`chkrootkit_path`](Self::chkrootkit_path) returned `Some`.
    fn run_chkrootkit(&self, program: &str) -> Result<String>;

    /// Output of one fixed `rpm -Va --nomtime --noscripts --nodeps`: a line
    /// per file failing verification. Drift is data, not an error (see
    /// `command::run`'s exit allowance).
    fn rpm_verify_all(&self) -> Result<String>;

    /// Name of the package owning `path` (an absolute path), or `None` when
    /// no package owns it.
    fn file_owner(&self, path: &str) -> Result<Option<String>>;

    /// Raw `rpm-ostree status --json`.
    fn deployment_status_json(&self) -> Result<String>;

    /// Whether `ostree` is resolvable in the trusted directories (the
    /// base-tree primitive's pre-check; `false` degrades the whole pass).
    fn ostree_available(&self) -> bool;

    /// What the base commit `commit` holds at the absolute `path` (baseline
    /// spec rule 2), or `None` when the commit has no such path. A failed
    /// lookup is an `Err`, never `None`.
    fn commit_entry(&self, commit: &str, path: &str) -> Result<Option<CommitEntry>>;

    /// The OSTree checksum of what is on disk at the absolute `path`, not
    /// following a final symlink. A path that vanished is an `Err`.
    fn path_checksum(&self, path: &str) -> Result<String>;
}

/// Deadline of one `rpm -qf` owner lookup (the check as a whole is bounded by
/// `checks::file_drift::FILE_DRIFT_BUDGET`; a lookup may overshoot it once).
pub(crate) const FILE_OWNER_DEADLINE: std::time::Duration = std::time::Duration::from_secs(15);

/// Deadline of each module audit lookup (`modinfo`, `rpm -qf`).
pub(crate) const MODULE_LOOKUP_DEADLINE: std::time::Duration = std::time::Duration::from_secs(5);

/// Deadline of each `ostree` spawn of the base-tree pass (`ls`, `checksum`).
pub(crate) const OSTREE_LOOKUP_DEADLINE: std::time::Duration = std::time::Duration::from_secs(10);

/// Refuse a base-tree lookup that could reach `ostree` as anything but a
/// 64-hex commit (when given) and one absolute path: runs before any spawn.
fn lookup_request(commit: Option<&str>, path: &str) -> Result<()> {
    let refuse = |what: &str| ScanError::Io {
        path: path.to_string(),
        source: std::io::Error::new(std::io::ErrorKind::InvalidInput, what.to_string()),
    };
    if commit.is_some_and(|c| !is_commit_hex(c)) {
        return Err(refuse("base-tree lookup needs a 64-hex commit"));
    }
    if !lookup_path_ok(path) {
        return Err(refuse(
            "base-tree lookup needs an absolute path without control characters",
        ));
    }
    Ok(())
}

/// Absence is proven only by the `OstreeAbsent` allowance (marker stdout);
/// any other output, including an empty one, must parse or fail closed.
fn entry_from_output(out: &str, path: &str) -> Result<Option<CommitEntry>> {
    if out == crate::command::OSTREE_ABSENT_MARKER {
        return Ok(None);
    }
    parse_ls_entry(out, path).map(Some)
}

/// A failed `ostree checksum` of a path that no longer exists is a vanished
/// file (kind `NotFound`), distinct from a deadline or I/O failure on a path
/// that is still there.
fn vanished_if_gone(error: ScanError, path: &str) -> ScanError {
    let failed_exit = matches!(
        &error,
        ScanError::Io { source, .. } if source.kind() == std::io::ErrorKind::Other
    );
    let gone =
        std::fs::symlink_metadata(path).is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound);
    if failed_exit && gone {
        return ScanError::Io {
            path: path.to_string(),
            source: std::io::Error::new(std::io::ErrorKind::NotFound, "file vanished during scan"),
        };
    }
    error
}

/// [`SystemFacts::module_layered_package`] over `run`: `modinfo -n` for the
/// module's file, then `rpm -qf` for its owner. No output, `(builtin)` or a
/// path that is not there all mean there is no module file.
fn module_owner_with(
    module: &str,
    run: impl Fn(&str, &[&str]) -> Result<String>,
) -> Result<ModuleOwner> {
    let out = run("modinfo", &["-n", module])?;
    let filename = out.lines().next().unwrap_or("").trim();
    let gone =
        || std::fs::metadata(filename).is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound);
    if !filename.starts_with('/') || gone() {
        return Ok(ModuleOwner::NoFile);
    }
    let owner = run("rpm", &["-qf", filename])?;
    let owner = owner.trim();
    if owner.is_empty() {
        Err(ScanError::Io {
            path: "rpm".to_string(),
            source: std::io::Error::new(std::io::ErrorKind::InvalidData, "no owner answer"),
        })
    } else if owner.contains("not owned by any package") {
        Ok(ModuleOwner::Unowned)
    } else {
        Ok(ModuleOwner::Package(owner.to_string()))
    }
}

/// Production [`SystemFacts`]: reads real sysfs/procfs paths and shells out
/// to `rpm-ostree`, `modinfo`, `rpm`, `mokutil`, `chkrootkit`.
///
/// NOTE: this type holds no state and spawns no background work. Each method
/// is a one-shot read/exec. There is deliberately no constructor that starts
/// anything long-lived — the whole binary is a transient pkexec invocation.
#[derive(Debug, Default, Clone, Copy)]
pub struct LiveSystem;

impl LiveSystem {
    pub fn new() -> Self {
        LiveSystem
    }

    fn read_file(path: &str) -> Result<String> {
        std::fs::read_to_string(path).map_err(|source| {
            if source.kind() == std::io::ErrorKind::NotFound {
                ScanError::PrimitiveUnavailable(format!("{path} not present"))
            } else {
                ScanError::Io {
                    path: path.to_string(),
                    source,
                }
            }
        })
    }

    /// Run `program args...`, returning stdout on success. A missing binary
    /// maps to `PrimitiveUnavailable` so the caller can skip cleanly.
    fn run(program: &str, args: &[&str]) -> Result<String> {
        crate::command::run(program, args).map_err(|source| Self::run_error(program, source))
    }

    fn run_within(program: &str, args: &[&str], deadline: std::time::Duration) -> Result<String> {
        crate::command::run_with_deadline(program, args, deadline)
            .map_err(|source| Self::run_error(program, source))
    }

    fn run_error(program: &str, source: std::io::Error) -> ScanError {
        if source.kind() == std::io::ErrorKind::NotFound {
            ScanError::PrimitiveUnavailable(format!("{program} not installed"))
        } else {
            ScanError::Io {
                path: program.to_string(),
                source,
            }
        }
    }

    fn which(program: &str) -> Option<String> {
        crate::command::trusted_program(program).map(|path| path.to_string_lossy().into_owned())
    }

    fn uname_release() -> Result<String> {
        Ok(Self::run("uname", &["-r"])?.trim().to_string())
    }
}

impl SystemFacts for LiveSystem {
    fn watchdog_expired(&self) -> bool {
        crate::command::watchdog_expired()
    }

    fn proc_cmdline(&self) -> Result<String> {
        Self::read_file("/proc/cmdline")
    }

    fn committed_kargs(&self) -> Result<String> {
        Self::run("rpm-ostree", &["kargs"])
    }

    fn proc_modules(&self) -> Result<String> {
        Self::read_file("/proc/modules")
    }

    fn base_tree_modules(&self) -> Result<Vec<String>> {
        let release = Self::uname_release()?;
        let dir = format!("/usr/lib/modules/{release}");
        let root = Path::new(&dir);
        if !root.exists() {
            return Err(ScanError::PrimitiveUnavailable(format!(
                "{dir} not present"
            )));
        }
        let mut names = Vec::new();
        collect_module_names(root, &mut names)
            .map_err(|source| ScanError::Io { path: dir, source })?;
        Ok(names)
    }

    fn module_layered_package(&self, module: &str) -> Result<ModuleOwner> {
        module_owner_with(module, |program, args| {
            Self::run_within(program, args, MODULE_LOOKUP_DEADLINE)
        })
    }

    fn module_signed(&self, module: &str) -> Result<bool> {
        let args = ["-F", "sig_key", module];
        let sig = Self::run_within("modinfo", &args, MODULE_LOOKUP_DEADLINE)?;
        Ok(!sig.trim().is_empty())
    }

    fn lockdown_state(&self) -> Result<String> {
        let raw = Self::read_file("/sys/kernel/security/lockdown")?;
        Ok(parse_lockdown_active(&raw))
    }

    fn secure_boot_enabled(&self) -> Result<bool> {
        let out = Self::run("mokutil", &["--sb-state"])?;
        Ok(out.to_lowercase().contains("secureboot enabled"))
    }

    fn chkrootkit_path(&self) -> Option<String> {
        Self::which("chkrootkit")
    }

    fn run_chkrootkit(&self, program: &str) -> Result<String> {
        // `-q` = quiet: print only infected/warning lines.
        Self::run(program, &["-q"])
    }

    fn rpm_verify_all(&self) -> Result<String> {
        let budget = crate::checks::file_drift::FILE_DRIFT_BUDGET;
        Self::run_within("rpm", &crate::command::RPM_VERIFY_ARGS, budget)
    }

    fn file_owner(&self, path: &str) -> Result<Option<String>> {
        if !path.starts_with('/') {
            return Err(ScanError::Io {
                path: path.to_string(),
                source: std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    "owner lookup needs an absolute path",
                ),
            });
        }
        let args = [
            "-qf",
            "--queryformat",
            crate::command::OWNER_QUERYFORMAT,
            path,
        ];
        let out = Self::run_within("rpm", &args, FILE_OWNER_DEADLINE)?;
        let name = out.lines().next().unwrap_or("").trim();
        if name.is_empty() || name.contains("not owned by any package") {
            Ok(None)
        } else {
            Ok(Some(name.to_string()))
        }
    }

    fn deployment_status_json(&self) -> Result<String> {
        Self::run("rpm-ostree", &["status", "--json"])
    }

    fn ostree_available(&self) -> bool {
        Self::which("ostree").is_some()
    }

    fn commit_entry(&self, commit: &str, path: &str) -> Result<Option<CommitEntry>> {
        lookup_request(Some(commit), path)?;
        let mut args: Vec<&str> = crate::command::OSTREE_LS_ARGS.to_vec();
        args.extend([commit, path]);
        let out = Self::run_within("ostree", &args, OSTREE_LOOKUP_DEADLINE)?;
        entry_from_output(&out, path)
    }

    fn path_checksum(&self, path: &str) -> Result<String> {
        lookup_request(None, path)?;
        let mut args: Vec<&str> = crate::command::OSTREE_CHECKSUM_ARGS.to_vec();
        args.push(path);
        let out = Self::run_within("ostree", &args, OSTREE_LOOKUP_DEADLINE)
            .map_err(|e| vanished_if_gone(e, path))?;
        parse_checksum(&out)
    }
}

/// Parse `/sys/kernel/security/lockdown`'s bracketed-active format,
/// e.g. `[none] integrity confidentiality` -> `none`.
pub fn parse_lockdown_active(raw: &str) -> String {
    for token in raw.split_whitespace() {
        if let Some(inner) = token.strip_prefix('[').and_then(|t| t.strip_suffix(']')) {
            return inner.to_string();
        }
    }
    raw.trim().to_string()
}

fn collect_module_names(dir: &Path, out: &mut Vec<String>) -> std::io::Result<()> {
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        if path.is_dir() {
            collect_module_names(&path, out)?;
        } else if let Some(name) = module_name_from_file(&path).filter(|_| path.is_file()) {
            out.push(name);
        }
    }
    Ok(())
}

/// Extract a canonical module name from a `.ko`/`.ko.xz`/`.ko.zst` filename,
/// normalizing hyphens to underscores (the kernel treats them equivalently
/// and `/proc/modules` always reports underscores).
fn module_name_from_file(path: &Path) -> Option<String> {
    let name = path.file_name()?.to_str()?;
    let base = name.split(".ko").next()?;
    if base == name {
        return None; // no `.ko` segment: not a module file
    }
    Some(base.replace('-', "_"))
}

/// In-memory [`SystemFacts`] for tests: every host read is fed a synthetic
/// value. Unset primitives default to `PrimitiveUnavailable` so a test that
/// forgets to provide one fails loudly rather than silently reading the real
/// host. Builder methods return `Self` for ergonomic per-test setup.
#[cfg(test)]
pub mod testing {
    use super::*;
    use std::collections::{HashMap, HashSet};

    #[derive(Debug, Default, Clone)]
    pub struct SyntheticFacts {
        proc_cmdline: Option<String>,
        committed_kargs: Option<String>,
        proc_modules: Option<String>,
        base_tree_modules: Option<Vec<String>>,
        layered: HashMap<String, String>,
        signed: HashSet<String>,
        lockdown: Option<String>,
        secure_boot: Option<bool>,
        chkrootkit: Option<String>,
        chkrootkit_output: Option<String>,
        rpm_verify: Option<String>,
        owners: HashMap<String, String>,
        owner_errors: HashSet<String>,
        deployment_json: Option<String>,
        ostree_missing: bool,
        entries: HashMap<String, Option<CommitEntry>>,
        entry_errors: HashSet<String>,
        checksums: HashMap<String, String>,
        checksum_errors: HashMap<String, std::io::ErrorKind>,
        watchdog_expired: HashSet<String>,
        without_file: HashSet<String>,
        failures: HashSet<String>,
        expired: bool,
        pub lookups: std::cell::Cell<usize>,
        lookup_delay: std::time::Duration,
    }

    impl SyntheticFacts {
        pub fn new() -> Self {
            Self::default()
        }

        pub fn with_proc_cmdline(mut self, v: impl Into<String>) -> Self {
            self.proc_cmdline = Some(v.into());
            self
        }
        pub fn with_committed_kargs(mut self, v: impl Into<String>) -> Self {
            self.committed_kargs = Some(v.into());
            self
        }
        pub fn with_proc_modules(mut self, v: impl Into<String>) -> Self {
            self.proc_modules = Some(v.into());
            self
        }
        pub fn with_base_tree_modules<I, S>(mut self, mods: I) -> Self
        where
            I: IntoIterator<Item = S>,
            S: Into<String>,
        {
            self.base_tree_modules = Some(mods.into_iter().map(Into::into).collect());
            self
        }
        pub fn with_layered_module(
            mut self,
            module: impl Into<String>,
            pkg: impl Into<String>,
        ) -> Self {
            self.layered.insert(module.into(), pkg.into());
            self
        }
        pub fn with_signed_module(mut self, module: impl Into<String>) -> Self {
            self.signed.insert(module.into());
            self
        }
        /// The loaded module has no file on disk.
        pub fn with_module_without_file(mut self, module: impl Into<String>) -> Self {
            self.without_file.insert(module.into());
            self
        }
        /// The named read fails with a generic I/O error: `committed_kargs`,
        /// `secure_boot`, `lockdown`, `chkrootkit`, `proc_modules`,
        /// `module:<name>` (its owner lookup) or `signature:<name>`.
        pub fn with_failure(mut self, what: impl Into<String>) -> Self {
            self.failures.insert(what.into());
            self
        }
        /// The whole-scan watchdog has begun to expire the scanner.
        pub fn with_watchdog_expired(mut self) -> Self {
            self.expired = true;
            self
        }
        fn fail_if(&self, what: &str) -> Result<()> {
            if !self.failures.contains(what) {
                return Ok(());
            }
            Err(ScanError::Io {
                path: what.to_string(),
                source: std::io::Error::other("synthetic failure"),
            })
        }
        pub fn with_lockdown(mut self, v: impl Into<String>) -> Self {
            self.lockdown = Some(v.into());
            self
        }
        pub fn with_secure_boot(mut self, enabled: bool) -> Self {
            self.secure_boot = Some(enabled);
            self
        }
        pub fn with_chkrootkit(
            mut self,
            program: impl Into<String>,
            output: impl Into<String>,
        ) -> Self {
            self.chkrootkit = Some(program.into());
            self.chkrootkit_output = Some(output.into());
            self
        }

        pub fn with_rpm_verify(mut self, v: impl Into<String>) -> Self {
            self.rpm_verify = Some(v.into());
            self
        }
        pub fn with_owner(mut self, path: impl Into<String>, pkg: impl Into<String>) -> Self {
            self.owners.insert(path.into(), pkg.into());
            self
        }
        /// `file_owner(path)` fails with an I/O error (a hung/failed `rpm -qf`).
        pub fn with_owner_error(mut self, path: impl Into<String>) -> Self {
            self.owner_errors.insert(path.into());
            self
        }
        pub fn with_deployment_json(mut self, v: impl Into<String>) -> Self {
            self.deployment_json = Some(v.into());
            self
        }
        /// Every `commit_entry` takes this long (budget tests).
        pub fn with_lookup_delay(mut self, delay: std::time::Duration) -> Self {
            self.lookup_delay = delay;
            self
        }
        /// `ostree` is not installed (degraded base-tree pass).
        pub fn without_ostree(mut self) -> Self {
            self.ostree_missing = true;
            self
        }
        /// The commit holds `entry` at `path`.
        pub fn with_commit_entry(mut self, path: impl Into<String>, entry: CommitEntry) -> Self {
            self.entries.insert(path.into(), Some(entry));
            self
        }
        /// The commit has no `path`.
        pub fn with_commit_absent(mut self, path: impl Into<String>) -> Self {
            self.entries.insert(path.into(), None);
            self
        }
        /// `commit_entry(path)` fails (e.g. a failed `ostree ls`).
        pub fn with_commit_entry_error(mut self, path: impl Into<String>) -> Self {
            self.entry_errors.insert(path.into());
            self
        }
        pub fn with_path_checksum(
            mut self,
            path: impl Into<String>,
            sum: impl Into<String>,
        ) -> Self {
            self.checksums.insert(path.into(), sum.into());
            self
        }
        /// `path_checksum(path)` fails with a generic I/O error.
        pub fn with_path_checksum_error(self, path: impl Into<String>) -> Self {
            self.with_path_checksum_failure(path, std::io::ErrorKind::Other)
        }
        /// `path_checksum(path)` fails because the file no longer exists.
        pub fn with_path_vanished(self, path: impl Into<String>) -> Self {
            self.with_path_checksum_failure(path, std::io::ErrorKind::NotFound)
        }
        /// `path_checksum(path)` hits its deadline (a FIFO-like decoy).
        pub fn with_path_timeout(self, path: impl Into<String>) -> Self {
            self.with_path_checksum_failure(path, std::io::ErrorKind::TimedOut)
        }
        /// `path_checksum(path)` fails because the whole-scan watchdog fired.
        pub fn with_path_watchdog_expired(mut self, path: impl Into<String>) -> Self {
            self.watchdog_expired.insert(path.into());
            self
        }
        fn with_path_checksum_failure(
            mut self,
            path: impl Into<String>,
            kind: std::io::ErrorKind,
        ) -> Self {
            self.checksum_errors.insert(path.into(), kind);
            self
        }

        fn unavailable(what: &str) -> ScanError {
            ScanError::PrimitiveUnavailable(format!("synthetic: {what} not configured"))
        }
    }

    impl SystemFacts for SyntheticFacts {
        fn proc_cmdline(&self) -> Result<String> {
            self.proc_cmdline
                .clone()
                .ok_or_else(|| Self::unavailable("proc_cmdline"))
        }
        fn committed_kargs(&self) -> Result<String> {
            self.fail_if("committed_kargs")?;
            self.committed_kargs
                .clone()
                .ok_or_else(|| Self::unavailable("committed_kargs"))
        }
        fn proc_modules(&self) -> Result<String> {
            self.fail_if("proc_modules")?;
            self.proc_modules
                .clone()
                .ok_or_else(|| Self::unavailable("proc_modules"))
        }
        fn base_tree_modules(&self) -> Result<Vec<String>> {
            // Default to an empty base tree (nothing shipped) so unconfigured
            // modules fall through to the layered/anomalous tiers.
            Ok(self.base_tree_modules.clone().unwrap_or_default())
        }
        fn module_layered_package(&self, module: &str) -> Result<ModuleOwner> {
            self.fail_if(&format!("module:{module}"))?;
            if self.without_file.contains(module) {
                return Ok(ModuleOwner::NoFile);
            }
            Ok(self
                .layered
                .get(module)
                .map_or(ModuleOwner::Unowned, |pkg| {
                    ModuleOwner::Package(pkg.clone())
                }))
        }
        fn watchdog_expired(&self) -> bool {
            self.expired
        }
        fn module_signed(&self, module: &str) -> Result<bool> {
            self.fail_if(&format!("signature:{module}"))?;
            Ok(self.signed.contains(module))
        }
        fn lockdown_state(&self) -> Result<String> {
            self.fail_if("lockdown")?;
            self.lockdown
                .clone()
                .ok_or_else(|| Self::unavailable("lockdown_state"))
        }
        fn secure_boot_enabled(&self) -> Result<bool> {
            self.fail_if("secure_boot")?;
            self.secure_boot
                .ok_or_else(|| Self::unavailable("secure_boot"))
        }
        fn chkrootkit_path(&self) -> Option<String> {
            self.chkrootkit.clone()
        }
        fn run_chkrootkit(&self, _program: &str) -> Result<String> {
            self.fail_if("chkrootkit")?;
            self.chkrootkit_output
                .clone()
                .ok_or_else(|| Self::unavailable("chkrootkit_output"))
        }
        fn rpm_verify_all(&self) -> Result<String> {
            self.rpm_verify
                .clone()
                .ok_or_else(|| Self::unavailable("rpm_verify_all"))
        }
        fn file_owner(&self, path: &str) -> Result<Option<String>> {
            if self.owner_errors.contains(path) {
                return Err(ScanError::Io {
                    path: path.to_string(),
                    source: std::io::Error::other("synthetic rpm -qf failure"),
                });
            }
            Ok(self.owners.get(path).cloned())
        }
        fn deployment_status_json(&self) -> Result<String> {
            self.deployment_json
                .clone()
                .ok_or_else(|| Self::unavailable("deployment_status_json"))
        }
        fn ostree_available(&self) -> bool {
            !self.ostree_missing
        }
        fn commit_entry(&self, _commit: &str, path: &str) -> Result<Option<CommitEntry>> {
            self.lookups.set(self.lookups.get() + 1);
            std::thread::sleep(self.lookup_delay);
            if self.entry_errors.contains(path) {
                return Err(ScanError::Io {
                    path: path.to_string(),
                    source: std::io::Error::other("synthetic ostree ls failure"),
                });
            }
            self.entries
                .get(path)
                .cloned()
                .ok_or_else(|| Self::unavailable("commit_entry"))
        }
        fn path_checksum(&self, path: &str) -> Result<String> {
            self.lookups.set(self.lookups.get() + 1);
            if self.watchdog_expired.contains(path) {
                return Err(ScanError::Io {
                    path: path.to_string(),
                    source: std::io::Error::new(
                        std::io::ErrorKind::TimedOut,
                        crate::command::WatchdogExpired,
                    ),
                });
            }
            if let Some(kind) = self.checksum_errors.get(path) {
                return Err(ScanError::Io {
                    path: path.to_string(),
                    source: std::io::Error::new(*kind, "synthetic ostree checksum failure"),
                });
            }
            self.checksums
                .get(path)
                .cloned()
                .ok_or_else(|| Self::unavailable("path_checksum"))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const COMMIT: &str = "d39c44ff4c9cf2ef204e6e025429558ac2772758b62e458a2a7d068fdd793410";

    #[test]
    fn lookups_refuse_relative_option_like_and_control_character_paths_before_spawning() {
        for bad in ["usr/bin/a", "-d", "--help", "", "/usr/a\nb", "/usr/a\u{1b}"] {
            assert!(lookup_request(None, bad).is_err(), "{bad:?}");
            assert!(lookup_request(Some(COMMIT), bad).is_err(), "{bad:?}");
        }
        assert!(lookup_request(None, "/usr/bin/a").is_ok());
        assert!(lookup_request(Some(COMMIT), "/usr/bin/a").is_ok());
    }

    #[test]
    fn only_the_absent_marker_means_absent_and_empty_output_fails_closed() {
        let path = "/usr/bin/a";
        assert!(entry_from_output("", path).is_err());
        let marker = crate::command::OSTREE_ABSENT_MARKER;
        assert_eq!(entry_from_output(marker, path).unwrap(), None);
    }

    #[test]
    fn a_failed_checksum_of_a_missing_path_is_a_vanished_file_only_then() {
        let dir = std::env::temp_dir().join(format!("sw-vanish-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let present = dir.join("here");
        std::fs::write(&present, "x").unwrap();
        let failure = || ScanError::Io {
            path: "ostree".to_string(),
            source: std::io::Error::other("system primitive failed"),
        };
        let kind = |e: ScanError| match e {
            ScanError::Io { source, .. } => Some(source.kind()),
            _ => None,
        };
        let gone = dir.join("gone");
        let vanished = vanished_if_gone(failure(), gone.to_str().unwrap());
        assert_eq!(kind(vanished), Some(std::io::ErrorKind::NotFound));
        let still_there = vanished_if_gone(failure(), present.to_str().unwrap());
        assert_eq!(kind(still_there), Some(std::io::ErrorKind::Other));
        let timeout = ScanError::Io {
            path: "ostree".to_string(),
            source: std::io::Error::from(std::io::ErrorKind::TimedOut),
        };
        let kept = vanished_if_gone(timeout, gone.to_str().unwrap());
        assert_eq!(kind(kept), Some(std::io::ErrorKind::TimedOut));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_commit_that_is_not_64_hex_is_refused_before_spawning() {
        for bad in ["unknown", "abc", "", "--help", &COMMIT.to_uppercase()] {
            assert!(lookup_request(Some(bad), "/usr/bin/a").is_err(), "{bad}");
        }
    }

    #[test]
    fn parses_bracketed_lockdown_state() {
        assert_eq!(
            parse_lockdown_active("[none] integrity confidentiality"),
            "none"
        );
        assert_eq!(
            parse_lockdown_active("none [integrity] confidentiality"),
            "integrity"
        );
        assert_eq!(parse_lockdown_active("plainvalue"), "plainvalue");
    }

    #[test]
    fn normalizes_module_filename() {
        assert_eq!(
            module_name_from_file(Path::new("/lib/modules/x/nvidia-drm.ko.xz")).as_deref(),
            Some("nvidia_drm")
        );
        assert_eq!(
            module_name_from_file(Path::new("/lib/modules/x/xfs.ko")).as_deref(),
            Some("xfs")
        );
        assert_eq!(
            module_name_from_file(Path::new("/lib/modules/x/README")),
            None
        );
    }

    #[test]
    fn a_module_without_a_file_is_known_without_asking_rpm() {
        for out in ["", "(builtin)\n", "/nonexistent/sw/x.ko.xz\n"] {
            let got = module_owner_with("x", |program, _| {
                assert_eq!(program, "modinfo", "{out:?}");
                Ok(out.to_string())
            });
            assert_eq!(got.unwrap(), ModuleOwner::NoFile, "{out:?}");
        }
    }

    #[test]
    fn an_owner_lookup_tells_unowned_owned_and_failed_apart() {
        let file = std::env::current_exe().unwrap().display().to_string();
        let ask = |rpm: Option<String>| {
            module_owner_with("x", |program, _| match (program, &rpm) {
                ("modinfo", _) => Ok(format!("{file}\n")),
                (_, Some(out)) => Ok(out.clone()),
                (_, None) => Err(ScanError::Io {
                    path: "rpm".to_string(),
                    source: std::io::Error::other("rpmdb locked"),
                }),
            })
        };
        let unowned = format!("file {file} is not owned by any package\n");
        assert_eq!(ask(Some(unowned)).unwrap(), ModuleOwner::Unowned);
        assert_eq!(
            ask(Some("kmod-x-1-1\n".to_string())).unwrap(),
            ModuleOwner::Package("kmod-x-1-1".to_string())
        );
        assert!(ask(Some(String::new())).is_err());
        assert!(ask(None).is_err());
    }
}

#[cfg(test)]
mod module_file_tests {
    use super::*;

    #[test]
    fn a_dangling_link_is_no_module_file() {
        let dir = tempfile::tempdir().unwrap();
        let (real, link, dangling) = (
            dir.path().join("real.ko"),
            dir.path().join("link.ko"),
            dir.path().join("dangling.ko"),
        );
        std::fs::write(&real, "").unwrap();
        std::os::unix::fs::symlink(&real, &link).unwrap();
        std::os::unix::fs::symlink(dir.path().join("gone.ko"), &dangling).unwrap();

        let mut names = Vec::new();
        collect_module_names(dir.path(), &mut names).unwrap();
        names.sort();
        assert_eq!(names, ["link", "real"]);

        let owner = |path: &Path| {
            module_owner_with("x", |program, _| {
                Ok(match program {
                    "modinfo" => format!("{}\n", path.display()),
                    _ => "kernel-modules\n".to_string(),
                })
            })
            .unwrap()
        };
        assert!(matches!(owner(&dangling), ModuleOwner::NoFile));
        assert!(matches!(owner(&link), ModuleOwner::Package(_)));
    }
}
