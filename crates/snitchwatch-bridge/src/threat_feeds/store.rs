//! What survives a restart: the user's consent and each feed's last good
//! list, under `<state>/threat-feeds/`. Findings are never saved.
//!
//! Files go through `state_file` (0600, owner-only, no symlinks, size
//! capped, replaced by an atomic rename). A missing, unreadable, corrupt or
//! oversized file is treated as absent: a feed starts empty and is fetched
//! again, and without a valid consent the feature stays off.

use std::fs;
use std::io;
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::feeds::FeedFormat;
use super::parse::{parse, Cidr};
use super::schedule::Attempt;
use crate::state_file;

const STATE_FILE: &str = "state.json";
const ATTEMPTS_FILE: &str = "attempts.json";
const STATE_MAX_BYTES: u64 = 4 * 1024;
/// 50,000 entries of at most ~45 bytes each, with room to spare.
const FEED_MAX_BYTES: u64 = 4 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Consent {
    pub enabled: bool,
    pub consent_text_id: String,
    pub accepted_ms: i64,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct FeedFile {
    fetched_ms: i64,
    /// One entry per line, in the form `parse` reads.
    list: String,
}

/// The last attempt per feed id: what keeps the one-fetch-an-hour limit
/// across restarts.
#[derive(Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct AttemptsFile {
    feeds: std::collections::BTreeMap<String, Attempt>,
}

/// What "forget everything" could not do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Leftover {
    /// The saved choice is off for good (it says disabled, or is gone), but
    /// some other file could not be removed.
    Files,
    /// The saved choice may still say enabled: the feature could come back
    /// on at the next start.
    Choice,
}

#[derive(Debug, Clone)]
pub struct Store {
    dir: PathBuf,
}

impl Store {
    pub fn new(state_dir: &Path) -> Store {
        Store {
            dir: state_dir.join("threat-feeds"),
        }
    }

    /// Creates the 0700 folder if it is missing; it must be a real folder.
    fn ensure_dir(&self) -> io::Result<()> {
        match fs::symlink_metadata(&self.dir) {
            Ok(meta) if meta.is_dir() => Ok(()),
            Ok(_) => Err(state_file::invalid(
                "the threat feed folder is not a folder",
            )),
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                fs::DirBuilder::new().mode(0o700).create(&self.dir)
            }
            Err(e) => Err(e),
        }
    }

    fn read<T: for<'de> Deserialize<'de>>(&self, name: &str, max: u64) -> Option<T> {
        let bytes = state_file::read(&self.dir.join(name), max).ok()??;
        serde_json::from_slice(&bytes).ok()
    }

    fn write<T: Serialize>(&self, name: &str, value: &T) -> io::Result<()> {
        self.ensure_dir()?;
        let bytes = serde_json::to_vec(value).map_err(|e| state_file::invalid(e.to_string()))?;
        state_file::write(&self.dir.join(name), &bytes)
    }

    pub fn load_consent(&self) -> Option<Consent> {
        self.read(STATE_FILE, STATE_MAX_BYTES)
    }

    pub fn save_consent(&self, consent: &Consent) -> io::Result<()> {
        self.write(STATE_FILE, consent)
    }

    /// `ids[i]`'s last attempt, in the same order; absent or unreadable is
    /// `None`.
    pub fn load_attempts(&self, ids: &[&str]) -> Vec<Option<Attempt>> {
        let file: AttemptsFile = self
            .read(ATTEMPTS_FILE, STATE_MAX_BYTES)
            .unwrap_or_default();
        ids.iter().map(|id| file.feeds.get(*id).copied()).collect()
    }

    pub fn save_attempts(&self, ids: &[&str], attempts: &[Option<Attempt>]) -> io::Result<()> {
        let feeds = ids
            .iter()
            .zip(attempts)
            .filter_map(|(id, a)| a.map(|a| ((*id).to_owned(), a)))
            .collect();
        self.write(ATTEMPTS_FILE, &AttemptsFile { feeds })
    }

    pub fn load_feed(&self, id: &str) -> Option<(i64, Vec<Cidr>)> {
        let file: FeedFile = self.read(&format!("{id}.json"), FEED_MAX_BYTES)?;
        // Re-validated like a fresh download: a cache someone edited is no
        // more trusted than a feed.
        let entries = parse(FeedFormat::IpText, file.list.as_bytes()).ok()?;
        Some((file.fetched_ms, entries))
    }

    pub fn save_feed(&self, id: &str, fetched_ms: i64, entries: &[Cidr]) -> io::Result<()> {
        let list: String = entries.iter().map(|e| format!("{e}\n")).collect();
        self.write(&format!("{id}.json"), &FeedFile { fetched_ms, list })
    }

    /// Turns the saved choice off with an atomic write first, then removes
    /// everything. If the removal fails part way, the choice is already off.
    pub fn forget_all(&self) -> Result<(), Leftover> {
        if !matches!(fs::symlink_metadata(&self.dir), Ok(m) if m.is_dir()) {
            // Nothing there to read as consent (or nothing safe to touch).
            return self.remove_all().map_err(|_| Leftover::Choice);
        }
        let off = Consent {
            enabled: false,
            consent_text_id: String::new(),
            accepted_ms: 0,
        };
        let choice_is_off = self.save_consent(&off).is_ok();
        match self.remove_all() {
            Ok(()) => Ok(()),
            Err(_) if choice_is_off || self.consent_file_is_gone() => Err(Leftover::Files),
            Err(_) => Err(Leftover::Choice),
        }
    }

    fn consent_file_is_gone(&self) -> bool {
        matches!(
            fs::symlink_metadata(self.dir.join(STATE_FILE)),
            Err(e) if e.kind() == io::ErrorKind::NotFound
        )
    }

    /// Removes the consent first (so a crash half way leaves the feature
    /// off), then every other file and the folder itself. Every removal is
    /// tried; the first failure is returned. A folder that is a link or not
    /// a folder is never followed.
    pub fn remove_all(&self) -> io::Result<()> {
        match fs::symlink_metadata(&self.dir) {
            Ok(meta) if meta.is_dir() => {}
            Ok(_) => {
                return Err(state_file::invalid(
                    "the threat feed folder is not a folder",
                ))
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(e),
        }
        let mut first_error: Option<io::Error> = None;
        let mut note = |result: io::Result<()>| match result {
            Err(e) if e.kind() != io::ErrorKind::NotFound && first_error.is_none() => {
                first_error = Some(e);
            }
            _ => {}
        };
        note(fs::remove_file(self.dir.join(STATE_FILE)));
        match fs::read_dir(&self.dir) {
            Ok(entries) => {
                for entry in entries.flatten() {
                    if entry.file_type().is_ok_and(|t| !t.is_dir()) {
                        note(fs::remove_file(entry.path()));
                    }
                }
            }
            Err(e) => note(Err(e)),
        }
        note(fs::remove_dir(&self.dir));
        first_error.map_or(Ok(()), Err)
    }
}
