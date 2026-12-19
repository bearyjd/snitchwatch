//! PR 10: the only code that removes history files.
//!
//! Everything here works on one directory handle, opened `O_NOFOLLOW |
//! O_DIRECTORY` and checked (0700, ours) by [`open::open_checked`], and names
//! files **relative to it**: `fstatat`, `renameat` and `unlinkat` on exact,
//! compiled-in names. There is no glob, no directory listing, no recursion
//! and no path built from anything stored or requested. An entry that is not
//! a plain file (a symlink, a FIFO, a directory) is refused before anything
//! is touched, never followed.
//!
//! A store is removed by renaming `history.db` to a tombstone, then
//! unlinking the tombstone, each followed by a directory fsync. A crash
//! between the two leaves no `history.db` and a tombstone that
//! [`StoreDir::finish_leftover`] removes on the next start, enabled or not.
//!
//! A clear that records, or has rows to keep, instead builds the new store
//! beside the old one and renames it over `history.db` (see `replace`). A
//! crash before that rename leaves the old store and a staged file that
//! [`StoreDir::finish_leftover`] removes too. Where there was no store, the
//! rename never replaces: whatever has appeared at the name is left.

use std::ffi::CString;
use std::fs;
use std::io;
use std::os::fd::AsRawFd;
use std::path::Path;

use super::{open, Unavailable, DB_FILE, SETTINGS_FILE};

/// A store being removed lives under this name until it is unlinked.
pub(super) const TOMBSTONE: &str = "history.db.deleting";
/// The sidecars SQLite may leave beside `history.db`.
const SIDECARS: [&str; 3] = ["history.db-journal", "history.db-wal", "history.db-shm"];
/// The store a clear is building, until it takes the live name.
pub(super) const STAGED: &str = "history.db.new";
const STAGED_JOURNAL: &str = "history.db.new-journal";
const STAGED_SIDECARS: [&str; 3] = [STAGED_JOURNAL, "history.db.new-wal", "history.db.new-shm"];
/// Every name a staged store can leave.
const STAGED_NAMES: [&str; 4] = [
    STAGED,
    STAGED_SIDECARS[0],
    STAGED_SIDECARS[1],
    STAGED_SIDECARS[2],
];

/// Where a removal has got to; reported after each step completes, so a test
/// can kill the process at exactly that point. Production passes a no-op.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Step {
    /// Checked, nothing changed yet.
    Begin,
    /// `history.db` is now the tombstone.
    Renamed,
    /// The tombstone was unlinked or absent. The directory sync may be pending.
    TombstoneRemoved,
    /// A clear created the staged store, with its schema and no rows.
    Created,
    /// A clear committed what was accepted after the preview into it.
    Carried,
    /// The staged store is closed and synced; the old one is untouched.
    Staged,
    /// The staged store has the live name; the directory is not yet synced.
    Replaced,
}

#[derive(Debug, thiserror::Error)]
pub(super) enum FilesError {
    #[error("{0}")]
    Directory(Unavailable),
    /// An entry that is not a plain file: left exactly as it was.
    #[error("{0} is not a plain file; nothing was removed")]
    NotPlain(&'static str),
    /// A sidecar of a store that is supposed to be closed (a commit did not
    /// finish, so the next start's own recovery must see it), or a tombstone
    /// where a store is about to be replaced.
    #[error("{0} is present; nothing was removed")]
    Sidecar(&'static str),
    #[error("{0} is missing; nothing was replaced")]
    Missing(&'static str),
    /// Not the file that was created for staging, or it gained a link.
    #[error("{0} is not the file that was staged; nothing was replaced")]
    NotStaged(&'static str),
    /// The path no longer leads to the directory that is held.
    #[error("the history directory was moved or replaced; nothing was replaced")]
    Moved,
    /// The staged file does not hold what the clear wrote.
    #[error("{0} does not hold the rows to keep ({1}); nothing was replaced")]
    StagedContent(&'static str, String),
    /// Another file has taken the name since the recheck.
    #[error("{0} is not the store that was checked; nothing was replaced")]
    NotChecked(&'static str),
    /// The tombstone was unlinked, or the store replaced, but another name
    /// for the same file keeps the deleted history on disk.
    #[error("another link to the deleted history remains ({0})")]
    Linked(&'static str),
    /// A staged name held a file with another name: only copies of rows.
    #[error("a leftover staged copy of history ({0}) has another link, which remains")]
    StagedLinked(&'static str),
    #[error("{0} is not a plain file. Stop the bridge that owns history before removing the entry by hand, then restart it")]
    UnsafeLeftover(&'static str),
    #[error("{reason}")]
    CleanupReport {
        tombstone_linked: bool,
        not_durable: bool,
        reason: String,
    },
    #[error("{0}: {1}")]
    Io(&'static str, io::Error),
}

impl FilesError {
    pub(super) fn tombstone_linked(&self) -> bool {
        matches!(
            self,
            Self::Linked(TOMBSTONE)
                | Self::CleanupReport {
                    tombstone_linked: true,
                    ..
                }
        )
    }

    pub(super) fn unlink_not_durable(&self) -> bool {
        matches!(
            self,
            Self::CleanupReport {
                not_durable: true,
                ..
            }
        )
    }
}

/// Facts established while cleaning up exact names, even if an unlink fails.
#[derive(Default)]
struct Cleanup {
    removed: bool,
    tombstone_linked: bool,
    staged_linked: Option<&'static str>,
}

impl Cleanup {
    fn finish(self, dir: &StoreDir, result: Result<(), FilesError>) -> Result<(), FilesError> {
        let sync = if self.removed {
            dir.sync_unlinked().err()
        } else {
            None
        };
        let link = if self.tombstone_linked {
            Some(FilesError::Linked(TOMBSTONE))
        } else {
            self.staged_linked.map(FilesError::StagedLinked)
        };
        let failure = result.err();
        let not_durable = sync.is_some();
        let mut reasons = [link, failure, sync].into_iter().flatten();
        let Some(first) = reasons.next() else {
            return Ok(());
        };
        let second = reasons.next();
        if second.is_none() && !not_durable {
            return Err(first);
        }
        let mut reason = if not_durable {
            format!("unlinked history files may reappear after a power loss. {first}")
        } else {
            first.to_string()
        };
        for error in second.into_iter().chain(reasons) {
            reason.push_str(&format!(". {error}"));
        }
        Err(FilesError::CleanupReport {
            tombstone_linked: self.tombstone_linked,
            not_durable,
            reason,
        })
    }
}

#[path = "control_replace.rs"]
mod replace;
#[cfg(test)]
pub(super) use replace::{take_fault, with_fault, Fault};
pub(super) use replace::{FileId, Replaced};

pub(super) struct StoreDir {
    handle: fs::File,
}

fn cname(name: &'static str) -> CString {
    CString::new(name).expect("a compiled-in name has no NUL")
}

impl StoreDir {
    pub(super) fn open(dir: &Path, euid: u32) -> Result<Self, FilesError> {
        open::open_checked(dir, euid)
            .map(|handle| Self { handle })
            .map_err(FilesError::Directory)
    }

    fn fd(&self) -> i32 {
        self.handle.as_raw_fd()
    }

    /// What `name` is, judged without following a link; `None` when there is
    /// no such name.
    fn stat(&self, name: &'static str) -> Result<Option<libc::stat>, FilesError> {
        let c = cname(name);
        let mut st = std::mem::MaybeUninit::<libc::stat>::zeroed();
        // SAFETY: valid fd, NUL-terminated name, and `st` is a stat buffer.
        let rc = unsafe {
            libc::fstatat(
                self.fd(),
                c.as_ptr(),
                st.as_mut_ptr(),
                libc::AT_SYMLINK_NOFOLLOW,
            )
        };
        if rc != 0 {
            let e = io::Error::last_os_error();
            return if e.kind() == io::ErrorKind::NotFound {
                Ok(None)
            } else {
                Err(FilesError::Io(name, e))
            };
        }
        // SAFETY: `fstatat` succeeded and filled the buffer.
        Ok(Some(unsafe { st.assume_init() }))
    }

    /// `Some(is_plain_file)` when `name` exists, `None` when it does not.
    fn plain(&self, name: &'static str) -> Result<Option<bool>, FilesError> {
        Ok(self
            .stat(name)?
            .map(|st| st.st_mode & libc::S_IFMT == libc::S_IFREG))
    }

    fn require_plain(&self, name: &'static str) -> Result<bool, FilesError> {
        match self.plain(name)? {
            None => Ok(false),
            Some(true) => Ok(true),
            Some(false) => Err(FilesError::NotPlain(name)),
        }
    }

    fn unlink(&self, name: &'static str) -> Result<(), FilesError> {
        let c = cname(name);
        // SAFETY: valid fd and NUL-terminated name; no directory flag.
        if unsafe { libc::unlinkat(self.fd(), c.as_ptr(), 0) } != 0 {
            return Err(FilesError::Io(name, io::Error::last_os_error()));
        }
        Ok(())
    }

    /// Hold the inode through unlink and check which links remain afterwards.
    /// O_PATH needs no read permission and never opens the target for I/O.
    fn unlink_checked(&self, name: &'static str, cleanup: &mut Cleanup) -> Result<(), FilesError> {
        use std::os::unix::fs::MetadataExt;

        let held = self.open_at(name, libc::O_PATH)?;
        let meta = held.metadata().map_err(|e| FilesError::Io(name, e))?;
        if !meta.is_file() {
            return Err(FilesError::NotPlain(name));
        }
        self.unlink(name)?;
        cleanup.removed = true;
        let links = held
            .metadata()
            .map_err(|e| FilesError::Io("checking remaining history links after unlink", e))?
            .nlink();
        if links > 0 {
            if name == TOMBSTONE {
                cleanup.tombstone_linked = true;
            } else {
                cleanup.staged_linked = Some(name);
            }
        }
        Ok(())
    }

    fn sync_unlinked(&self) -> Result<(), FilesError> {
        #[cfg(test)]
        if replace::injected(Fault::CleanupSync) || replace::injected(Fault::StagedUnlinkAndSync) {
            return Err(FilesError::Io(
                "the history directory",
                replace::injected_error(),
            ));
        }
        self.sync()
    }

    fn sync(&self) -> Result<(), FilesError> {
        self.handle
            .sync_all()
            .map_err(|e| FilesError::Io("the history directory", e))
    }

    /// Whether a tombstone or a staged file is there: what an earlier removal
    /// left, and [`finish_leftover`](Self::finish_leftover) removes. Changes
    /// nothing.
    pub(super) fn has_leftover(&self) -> Result<bool, FilesError> {
        for name in [TOMBSTONE].into_iter().chain(STAGED_NAMES) {
            if self.require_plain(name)? {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Every name that belongs to a store is a plain file or absent, and the
    /// live store has no sidecar. Changes nothing.
    pub(super) fn check_removable(&self) -> Result<(), FilesError> {
        for name in [DB_FILE, TOMBSTONE].into_iter().chain(STAGED_NAMES) {
            self.require_plain(name)?;
        }
        for name in SIDECARS {
            if self.require_plain(name)? {
                return Err(FilesError::Sidecar(name));
            }
        }
        Ok(())
    }

    /// Whether the store, its settings, a tombstone or a staged store is
    /// here: there is history to own.
    pub(super) fn has_history(&self) -> Result<bool, FilesError> {
        for name in [DB_FILE, SETTINGS_FILE, TOMBSTONE, STAGED] {
            if self.plain(name)?.is_some() {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// A rollback journal is beside the store: a commit was cut off, and
    /// only a writable open of the store rolls it back.
    pub(super) fn journal_present(&self) -> Result<bool, FilesError> {
        self.require_plain(SIDECARS[0])
    }

    /// Opens (creating, 0600) the plain file `name` in this directory,
    /// refusing a link or anything that is not a regular file.
    pub(super) fn open_private(
        &self,
        name: &'static str,
    ) -> Result<std::os::fd::OwnedFd, FilesError> {
        use std::os::fd::FromRawFd;
        let c = cname(name);
        let flags = libc::O_RDWR | libc::O_CREAT | libc::O_NOFOLLOW | libc::O_CLOEXEC;
        // SAFETY: valid fd and NUL-terminated name; the mode is passed as the
        // variadic argument `openat` reads when O_CREAT is set.
        let raw = unsafe { libc::openat(self.fd(), c.as_ptr(), flags, 0o600 as libc::c_uint) };
        if raw < 0 {
            let e = io::Error::last_os_error();
            return Err(if e.raw_os_error() == Some(libc::ELOOP) {
                FilesError::NotPlain(name)
            } else {
                FilesError::Io(name, e)
            });
        }
        // SAFETY: `raw` is a fresh descriptor nothing else owns.
        let owned = unsafe { std::os::fd::OwnedFd::from_raw_fd(raw) };
        let meta = fs::File::from(owned.try_clone().map_err(|e| FilesError::Io(name, e))?)
            .metadata()
            .map_err(|e| FilesError::Io(name, e))?;
        if !meta.is_file() {
            return Err(FilesError::NotPlain(name));
        }
        Ok(owned)
    }

    /// Removes the store: `history.db` becomes the tombstone, then the
    /// tombstone is unlinked. Nothing else is touched.
    pub(super) fn remove_store(&self, observe: &dyn Fn(Step)) -> Result<(), FilesError> {
        self.check_removable()?;
        observe(Step::Begin);
        // A stale tombstone is ours and already deleted in all but name.
        if self.require_plain(TOMBSTONE)? {
            let mut cleanup = Cleanup::default();
            let result = self.unlink_checked(TOMBSTONE, &mut cleanup);
            cleanup.finish(self, result)?;
        }
        if self.require_plain(DB_FILE)? {
            self.rename(DB_FILE, TOMBSTONE)
                .map_err(|e| FilesError::Io(DB_FILE, e))?;
            // Reported before the sync: from the rename on, the store is gone.
            observe(Step::Renamed);
            self.sync()?;
        } else {
            observe(Step::Renamed);
        }
        let mut cleanup = Cleanup::default();
        if self.require_plain(TOMBSTONE)? {
            let result = self.unlink_checked(TOMBSTONE, &mut cleanup);
            if cleanup.removed {
                observe(Step::TombstoneRemoved);
            }
            cleanup.finish(self, result)
        } else {
            observe(Step::TombstoneRemoved);
            Ok(())
        }
    }

    fn rename(&self, from: &'static str, to: &'static str) -> io::Result<()> {
        let (from, to) = (cname(from), cname(to));
        // SAFETY: valid fd, NUL-terminated names, both relative to that fd.
        let rc = unsafe { libc::renameat(self.fd(), from.as_ptr(), self.fd(), to.as_ptr()) };
        if rc != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    /// Removes `settings.json` by its exact name (delete). Temp files of a
    /// save carry a random name and hold only settings; they are not named
    /// here.
    pub(super) fn remove_settings(&self) -> Result<(), FilesError> {
        if self.require_plain(SETTINGS_FILE)? {
            self.unlink(SETTINGS_FILE)?;
            self.sync()?;
        }
        Ok(())
    }

    /// Removes the staged store and its sidecars by their exact names.
    fn remove_staged(&self) -> Result<(), FilesError> {
        let mut cleanup = Cleanup::default();
        let result = self.unlink_staged(&mut cleanup);
        cleanup.finish(self, result)
    }

    fn unlink_staged(&self, cleanup: &mut Cleanup) -> Result<(), FilesError> {
        let mut present = Vec::new();
        for name in STAGED_NAMES {
            if self.require_plain(name)? {
                present.push(name);
            }
        }
        for name in present {
            #[cfg(test)]
            if replace::injected(Fault::StagedUnlink)
                || replace::injected(Fault::StagedUnlinkAndSync) && name == STAGED_JOURNAL
            {
                return Err(FilesError::Io(name, replace::injected_error()));
            }
            self.unlink_checked(name, cleanup)?;
        }
        Ok(())
    }

    /// Removes the tombstone, orphaned live sidecars, and the staged store.
    /// Syncs any successful unlinks, including on a later error.
    pub(super) fn finish_leftover(&self) -> Result<(), FilesError> {
        let mut cleanup = Cleanup::default();
        let result = (|| {
            if self.require_plain(TOMBSTONE)? {
                self.unlink_checked(TOMBSTONE, &mut cleanup)?;
            }
            if !self.require_plain(DB_FILE)? {
                for name in SIDECARS {
                    if self.require_plain(name)? {
                        self.unlink(name)?;
                        cleanup.removed = true;
                    }
                }
            }
            self.unlink_staged(&mut cleanup)
        })();
        let result = result.map_err(|error| match error {
            FilesError::NotPlain(name) if name != DB_FILE => FilesError::UnsafeLeftover(name),
            other => other,
        });
        cleanup.finish(self, result)
    }
}

/// Finishes what a crashed removal left, at every bridge start (history on
/// or off). Best effort: a directory that is absent, unsafe or unreadable is
/// the caller's own `unavailable`, and a failure is logged, not fatal.
pub(super) fn recover(location: &super::Location) {
    match open::dir_exists(location.dir()) {
        Ok(true) => {}
        _ => return,
    }
    let result = StoreDir::open(location.dir(), open::effective_uid()).and_then(|dir| {
        // Whatever is left over, the live store's journal is still checked.
        if let Err(error) = dir.finish_leftover() {
            tracing::warn!(%error, "history could not finish removing an old store");
        }
        dir.journal_present()
    });
    match result {
        Ok(true) => roll_back_journal(location),
        Ok(false) => {}
        Err(error) => tracing::warn!(%error, "history could not check for a leftover journal"),
    }
}

/// A commit that was cut off while history was off leaves a hot journal that
/// nothing else would ever open the store to roll back, and a read-only open
/// (the preview, the reader) cannot. Under the writer lock, at start, open
/// the store once for write and let SQLite finish or discard the commit. A
/// store that is missing is left missing; whatever stays is refused by the
/// removal's own check.
fn roll_back_journal(location: &super::Location) {
    if !location.db_path().exists() {
        return;
    }
    let result = crate::sqlite_file::open_owner_only(&location.db_path())
        .map_err(|e| e.to_string())
        .and_then(|conn| {
            conn.query_row("SELECT COUNT(*) FROM sqlite_master", [], |r| {
                r.get::<_, i64>(0)
            })
            .map_err(|e| e.to_string())
        });
    if let Err(error) = result {
        tracing::warn!(%error, "a leftover journal could not be rolled back");
    }
}
