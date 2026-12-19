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
use crate::state_file;

const STATE_FILE: &str = "state.json";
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

    /// Removes the consent first (so a crash half way leaves the feature
    /// off), then every other file and the folder itself.
    pub fn remove_all(&self) -> io::Result<()> {
        match fs::remove_file(self.dir.join(STATE_FILE)) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
        let entries = match fs::read_dir(&self.dir) {
            Ok(entries) => entries,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(e),
        };
        for entry in entries.flatten() {
            if entry.file_type().is_ok_and(|t| t.is_file()) {
                let _ = fs::remove_file(entry.path());
            }
        }
        let _ = fs::remove_dir(&self.dir);
        Ok(())
    }
}
