//! Bounded metadata-only evidence about the system bridge's /usr/bin.

use crate::cache::rules::RulesCache;
use crate::translator::verdict::strip_display_hazards;
use serde::{Deserialize, Serialize};
use snitchwatch_proto::protocol::Rule;
use std::collections::BTreeMap;
use std::ffi::CString;
use std::fs::File;
use std::io;
use std::mem::MaybeUninit;
use std::os::fd::{AsRawFd, FromRawFd};
use std::os::unix::fs::MetadataExt;
use std::sync::{Arc, LazyLock};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

const MAX_LOOKUPS: usize = 128;
const MAX_BASELINES: usize = 32;
static BASELINE_SLOTS: LazyLock<Arc<Semaphore>> =
    LazyLock::new(|| Arc::new(Semaphore::new(MAX_BASELINES)));

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Report {
    pub eligible: usize,
    pub checked: usize,
    pub missing: Vec<MissingRule>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub identity: Option<IdentityReport>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MissingRule {
    pub rule: String,
    pub path: String,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Operation {
    #[default]
    Presence,
    RecordBaseline,
    CompareBaseline,
}

impl Operation {
    pub fn is_presence(&self) -> bool {
        *self == Self::Presence
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "state",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum IdentityReport {
    Recorded {
        recorded: usize,
    },
    NoIdentities,
    BaselineBudgetExhausted,
    NoBaseline,
    DirectoryChanged,
    Compared {
        recorded: usize,
        compared: usize,
        current: usize,
        changes: Vec<IdentityChange>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IdentityChange {
    pub path: String,
    pub kind: ChangeKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ChangeKind {
    DifferentFile,
    MetadataChanged,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct FileId {
    device: u64,
    inode: u64,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Identity {
    file: FileId,
    ctime: (i64, i64),
    mtime: (i64, i64),
    size: i64,
    mode: u32,
    group: u32,
}

// No identity fields are serialized. Only this connection can use its own
// baseline, which is dropped when its reply channel and queued work go away.
#[derive(Default)]
pub struct IdentitySession(Option<RecordedBaseline>);

struct RecordedBaseline {
    baseline: Baseline,
    _slot: OwnedSemaphorePermit,
}

struct Baseline {
    directory: FileId,
    paths: BTreeMap<String, Identity>,
}

pub struct Snapshot {
    report: Report,
    baseline: Baseline,
}

impl IdentitySession {
    pub fn finish(&mut self, snapshot: Snapshot, operation: Operation) -> Report {
        self.finish_with_budget(snapshot, operation, &BASELINE_SLOTS)
    }

    fn finish_with_budget(
        &mut self,
        snapshot: Snapshot,
        operation: Operation,
        slots: &Arc<Semaphore>,
    ) -> Report {
        let Snapshot {
            mut report,
            baseline,
        } = snapshot;
        report.identity = match operation {
            Operation::Presence => None,
            Operation::RecordBaseline if baseline.paths.is_empty() => {
                Some(IdentityReport::NoIdentities)
            }
            Operation::RecordBaseline => {
                let recorded = baseline.paths.len();
                if let Some(saved) = &mut self.0 {
                    saved.baseline = baseline;
                } else {
                    let Ok(slot) = slots.clone().try_acquire_owned() else {
                        report.identity = Some(IdentityReport::BaselineBudgetExhausted);
                        return report;
                    };
                    self.0 = Some(RecordedBaseline {
                        baseline,
                        _slot: slot,
                    });
                }
                Some(IdentityReport::Recorded { recorded })
            }
            Operation::CompareBaseline => Some(match &self.0 {
                None => IdentityReport::NoBaseline,
                Some(saved) if saved.baseline.directory != baseline.directory => {
                    IdentityReport::DirectoryChanged
                }
                Some(saved) => saved.baseline.compare(&baseline),
            }),
        };
        report
    }
}

impl Baseline {
    fn compare(&self, current: &Self) -> IdentityReport {
        let mut compared = 0;
        let mut changes = Vec::new();
        for (name, before) in &self.paths {
            let Some(after) = current.paths.get(name) else {
                continue;
            };
            compared += 1;
            if before != after {
                let kind = if before.file != after.file {
                    ChangeKind::DifferentFile
                } else {
                    ChangeKind::MetadataChanged
                };
                changes.push(IdentityChange {
                    path: format!("/usr/bin/{name}"),
                    kind,
                });
            }
        }
        IdentityReport::Compared {
            recorded: self.paths.len(),
            compared,
            current: current.paths.len(),
            changes,
        }
    }
}

/// The system service's verified real /usr/bin directory.
pub struct HostExecutables(File);

#[derive(Clone, Copy, PartialEq, Eq)]
enum Evidence {
    Present(Option<Identity>),
    Missing,
    Unknown,
}

impl HostExecutables {
    /// The caller must also require system daemon transport.
    pub fn open() -> Option<Self> {
        fn open_dir(parent: libc::c_int, name: &std::ffi::CStr) -> Option<File> {
            // SAFETY: valid directory fd or AT_FDCWD, NUL-terminated name,
            // and no flags that take a mode argument.
            let fd = unsafe {
                libc::openat(
                    parent,
                    name.as_ptr(),
                    libc::O_PATH | libc::O_NOFOLLOW | libc::O_DIRECTORY | libc::O_CLOEXEC,
                )
            };
            if fd < 0 {
                return None;
            }
            // SAFETY: a successful openat returned a newly owned descriptor.
            let dir = unsafe { File::from_raw_fd(fd) };
            let meta = dir.metadata().ok()?;
            (meta.uid() == 0 && meta.mode() & 0o022 == 0).then_some(dir)
        }

        let usr = open_dir(libc::AT_FDCWD, c"/usr")?;
        open_dir(usr.as_raw_fd(), c"bin").map(Self)
    }

    fn evidence(&self, name: &str, owner: u32) -> Evidence {
        let Ok(name) = CString::new(name) else {
            return Evidence::Unknown;
        };
        let mut stat = MaybeUninit::<libc::stat>::uninit();
        // SAFETY: a live directory fd, a NUL-terminated single component, and
        // a writable output buffer. No symlink is followed.
        let result = unsafe {
            libc::fstatat(
                self.0.as_raw_fd(),
                name.as_ptr(),
                stat.as_mut_ptr(),
                libc::AT_SYMLINK_NOFOLLOW,
            )
        };
        if result != 0 {
            return if io::Error::last_os_error().raw_os_error() == Some(libc::ENOENT) {
                Evidence::Missing
            } else {
                Evidence::Unknown
            };
        }
        // SAFETY: successful fstatat filled the output.
        let stat = unsafe { stat.assume_init() };
        let mode = stat.st_mode;
        if mode & libc::S_IFMT == libc::S_IFREG && mode & 0o111 != 0 {
            let identity = (stat.st_uid == owner && mode & 0o022 == 0 && stat.st_ino != 0)
                .then_some(Identity {
                    file: FileId {
                        device: stat.st_dev,
                        inode: stat.st_ino,
                    },
                    ctime: (stat.st_ctime, stat.st_ctime_nsec),
                    mtime: (stat.st_mtime, stat.st_mtime_nsec),
                    size: stat.st_size,
                    mode,
                    group: stat.st_gid,
                });
            Evidence::Present(identity)
        } else {
            Evidence::Unknown
        }
    }

    pub fn observe(&self, cache: &RulesCache) -> Option<Snapshot> {
        let directory = self.0.metadata().ok()?;
        let owner = directory.uid();
        let directory = FileId {
            device: directory.dev(),
            inode: directory.ino(),
        };
        let mut report = Report {
            eligible: 0,
            checked: 0,
            missing: Vec::new(),
            identity: None,
        };
        let mut evidence = BTreeMap::new();
        for rule in cache.rules()?.values() {
            let Some(name) = subject(rule) else { continue };
            report.eligible += 1;
            let result = if evidence.len() < MAX_LOOKUPS {
                Some(
                    *evidence
                        .entry(name)
                        .or_insert_with(|| self.evidence(name, owner)),
                )
            } else {
                evidence.get(name).copied()
            };
            match result {
                Some(Evidence::Present(_)) => report.checked += 1,
                Some(Evidence::Missing) if report.missing.len() < MAX_LOOKUPS => {
                    report.checked += 1;
                    report.missing.push(MissingRule {
                        rule: strip_display_hazards(&rule.name),
                        path: format!("/usr/bin/{name}"),
                    });
                }
                _ => {}
            }
        }
        let paths = evidence
            .into_iter()
            .filter_map(|(name, evidence)| match evidence {
                Evidence::Present(Some(identity)) if identity.file.device == directory.device => {
                    Some((name.to_owned(), identity))
                }
                _ => None,
            })
            .collect();
        Some(Snapshot {
            report,
            baseline: Baseline { directory, paths },
        })
    }
}

fn subject(rule: &Rule) -> Option<&str> {
    let op = rule.operator.as_ref()?;
    let op = if op.r#type == "list" && op.operand == "list" {
        // The daemon ANDs the leaves. Only a single process path in a
        // flat conjunction supplies an unambiguous subject.
        if op
            .list
            .iter()
            .any(|leaf| !leaf.list.is_empty() || leaf.operand == "list")
        {
            return None;
        }
        let mut paths = op.list.iter().filter(|leaf| leaf.operand == "process.path");
        let subject = paths.next()?;
        if paths.next().is_some() {
            return None;
        }
        subject
    } else {
        op
    };
    if op.r#type != "simple" || op.operand != "process.path" || !op.sensitive || !op.list.is_empty()
    {
        return None;
    }
    let name = op.data.strip_prefix("/usr/bin/")?;
    if name.is_empty()
        || name.len() > 255
        || matches!(name, "." | "..")
        || !name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-' | b'+'))
    {
        return None;
    }
    Some(name)
}

#[cfg(test)]
mod tests {
    use super::*;
    use snitchwatch_proto::protocol::Operator;
    use std::os::unix::fs::{symlink, PermissionsExt};

    fn rule(name: &str, path: &str, sensitive: bool) -> Rule {
        Rule {
            name: name.to_owned(),
            operator: Some(Operator {
                r#type: "simple".into(),
                operand: "process.path".into(),
                data: path.to_owned(),
                sensitive,
                ..Default::default()
            }),
            ..Default::default()
        }
    }

    #[test]
    fn only_exact_direct_usr_bin_paths_are_subjects() {
        assert_eq!(
            subject(&rule("r", "/usr/bin/example-tool", true)),
            Some("example-tool")
        );
        for path in [
            "/bin/example",
            "/usr/bin/..",
            "/usr/bin/../example",
            "/usr/bin//example",
            "/usr/bin/",
            "/usr/bin/example\0x",
            "relative",
        ] {
            assert!(subject(&rule("r", path, true)).is_none(), "{path:?}");
        }
        assert!(subject(&rule("r", "/usr/bin/example-tool", false)).is_none());
        let app_leaf = rule("r", "/usr/bin/example-tool", true).operator.unwrap();
        let mut combined = Rule {
            operator: Some(Operator {
                r#type: "list".into(),
                operand: "list".into(),
                list: vec![
                    app_leaf.clone(),
                    Operator {
                        operand: "dest.host".into(),
                        ..Default::default()
                    },
                ],
                ..Default::default()
            }),
            ..Default::default()
        };
        assert_eq!(subject(&combined), Some("example-tool"));
        combined.operator.as_mut().unwrap().list.push(app_leaf);
        assert!(subject(&combined).is_none());
    }

    #[test]
    fn missing_is_distinct_from_symlink_non_executable_and_uncommitted_cache() {
        let root = tempfile::tempdir().unwrap();
        let run = root.path().join("run");
        std::fs::write(&run, "").unwrap();
        std::fs::set_permissions(&run, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::write(root.path().join("plain"), "").unwrap();
        symlink("absent", root.path().join("link")).unwrap();
        let host = HostExecutables(File::open(root.path()).unwrap());
        let mut cache = RulesCache::default();
        assert!(host.observe(&cache).is_none());
        cache.replace_all(vec![
            rule("run", "/usr/bin/run", true),
            rule("plain", "/usr/bin/plain", true),
            rule("link", "/usr/bin/link", true),
            rule("missing", "/usr/bin/absent", true),
            rule("outside", "/opt/bin/absent", true),
        ]);
        let report = host.observe(&cache).unwrap().report;
        assert_eq!(report.eligible, 4);
        assert_eq!(report.checked, 2);
        assert_eq!(
            report.missing,
            [MissingRule {
                rule: "missing".into(),
                path: "/usr/bin/absent".into()
            }]
        );
    }

    #[test]
    fn baseline_distinguishes_replacement_metadata_and_unknown_paths_per_connection() {
        use crate::ws_messages::ReplyTo;
        use tokio::sync::mpsc;
        let root = tempfile::tempdir().unwrap();
        let host = HostExecutables(File::open(root.path()).unwrap());
        let path = |name: &str| root.path().join(name);
        let make_file = |name: &str| {
            std::fs::write(path(name), "").unwrap();
            std::fs::set_permissions(path(name), std::fs::Permissions::from_mode(0o755)).unwrap();
        };
        for name in ["replaced", "modified", "symlinked"] {
            make_file(name);
        }
        let mut cache = RulesCache::default();
        cache.replace_all(vec![
            rule("one", "/usr/bin/replaced", true),
            rule("also-one", "/usr/bin/replaced", true),
            rule("two", "/usr/bin/modified", true),
            rule("three", "/usr/bin/symlinked", true),
        ]);
        let scan = || host.observe(&cache).unwrap();

        let (tx, _rx) = mpsc::channel(1);
        let (other_tx, _other_rx) = mpsc::channel(1);
        let connection = ReplyTo::new(tx);
        let other = ReplyTo::new(other_tx);
        let baseline = connection.finish_executable_check(scan(), Operation::RecordBaseline);
        assert_eq!(
            baseline.identity,
            Some(IdentityReport::Recorded { recorded: 3 })
        );
        assert_eq!(
            other
                .finish_executable_check(scan(), Operation::CompareBaseline)
                .identity,
            Some(IdentityReport::NoBaseline)
        );

        // Keep the earlier inode alive to make replacement deterministic.
        std::fs::rename(path("replaced"), path("old")).unwrap();
        make_file("replaced");
        std::fs::set_permissions(path("modified"), std::fs::Permissions::from_mode(0o700)).unwrap();
        std::fs::remove_file(path("symlinked")).unwrap();
        symlink("modified", path("symlinked")).unwrap();

        let report = connection
            .clone()
            .finish_executable_check(scan(), Operation::CompareBaseline);
        assert_eq!(
            report.identity,
            Some(IdentityReport::Compared {
                recorded: 3,
                compared: 2,
                current: 2,
                changes: vec![
                    IdentityChange {
                        path: "/usr/bin/modified".into(),
                        kind: ChangeKind::MetadataChanged
                    },
                    IdentityChange {
                        path: "/usr/bin/replaced".into(),
                        kind: ChangeKind::DifferentFile
                    },
                ],
            })
        );
        let wire = serde_json::to_value(report).unwrap();
        assert_eq!(
            wire["identity"]["changes"][0],
            serde_json::json!({
                "path": "/usr/bin/modified", "kind": "metadataChanged",
            })
        );

        let other_dir = tempfile::tempdir().unwrap();
        let other_host = HostExecutables(File::open(other_dir.path()).unwrap());
        assert_eq!(
            connection
                .finish_executable_check(
                    other_host.observe(&cache).unwrap(),
                    Operation::CompareBaseline
                )
                .identity,
            Some(IdentityReport::DirectoryChanged)
        );
        assert_eq!(
            connection
                .finish_executable_check(
                    other_host.observe(&cache).unwrap(),
                    Operation::RecordBaseline
                )
                .identity,
            Some(IdentityReport::NoIdentities)
        );
        assert_eq!(
            connection
                .finish_executable_check(scan(), Operation::CompareBaseline)
                .identity,
            Some(serde_json::from_value(wire["identity"].clone()).unwrap())
        );
    }

    #[test]
    fn baseline_budget_allows_replacement_and_recovers_when_the_owner_drops() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("example");
        std::fs::write(&path, "").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        let host = HostExecutables(File::open(dir.path()).unwrap());
        let mut cache = RulesCache::default();
        cache.replace_all(vec![rule("example", "/usr/bin/example", true)]);
        let check = || host.observe(&cache).unwrap();
        let slots = Arc::new(Semaphore::new(1));
        let mut first = IdentitySession::default();
        let mut second = IdentitySession::default();
        let record = |session: &mut IdentitySession| {
            session
                .finish_with_budget(check(), Operation::RecordBaseline, &slots)
                .identity
        };

        assert_eq!(
            record(&mut first),
            Some(IdentityReport::Recorded { recorded: 1 })
        );
        assert_eq!(
            record(&mut second),
            Some(IdentityReport::BaselineBudgetExhausted)
        );
        assert_eq!(
            record(&mut first),
            Some(IdentityReport::Recorded { recorded: 1 })
        );
        drop(first);
        assert_eq!(
            record(&mut second),
            Some(IdentityReport::Recorded { recorded: 1 })
        );
    }
}
