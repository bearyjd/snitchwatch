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

const MAX_LOOKUPS: usize = 128;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Report {
    pub eligible: usize,
    pub checked: usize,
    pub missing: Vec<MissingRule>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MissingRule {
    pub rule: String,
    pub path: String,
}

/// The system service's verified real /usr/bin directory.
pub struct HostExecutables(File);

#[derive(Clone, Copy, PartialEq, Eq)]
enum Evidence {
    Present,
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

    fn evidence(&self, name: &str) -> Evidence {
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
        let mode = unsafe { stat.assume_init() }.st_mode;
        if mode & libc::S_IFMT == libc::S_IFREG && mode & 0o111 != 0 {
            Evidence::Present
        } else {
            Evidence::Unknown
        }
    }

    pub fn check(&self, cache: &RulesCache) -> Option<Report> {
        let mut report = Report {
            eligible: 0,
            checked: 0,
            missing: Vec::new(),
        };
        let mut evidence = BTreeMap::new();
        for rule in cache.rules()?.values() {
            let Some(name) = subject(rule) else { continue };
            report.eligible += 1;
            let result = if evidence.len() < MAX_LOOKUPS {
                Some(*evidence.entry(name).or_insert_with(|| self.evidence(name)))
            } else {
                evidence.get(name).copied()
            };
            match result {
                Some(Evidence::Present) => report.checked += 1,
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
        Some(report)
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
        assert!(host.check(&cache).is_none());
        cache.replace_all(vec![
            rule("run", "/usr/bin/run", true),
            rule("plain", "/usr/bin/plain", true),
            rule("link", "/usr/bin/link", true),
            rule("missing", "/usr/bin/absent", true),
            rule("outside", "/opt/bin/absent", true),
        ]);
        let report = host.check(&cache).unwrap();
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
}
