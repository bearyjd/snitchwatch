//! Explicitly saved search criteria, separate from the recorded history.
use std::io::{self, Read};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use cxx_qt::CxxQtType;
use cxx_qt_lib::QString;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::qobject::HistoryController;
use crate::history_filter::{parse_history_terms, Wire};
use crate::history_range::{resolve, RangeChoice};
use crate::history_search::choice_from;
use crate::learned::{acquire_lock, lock_path_for, LockPolicy};
use crate::logging::{open_no_follow, refuse_unless_ours_meta};
use snitchwatch_bridge::translator::verdict::strip_display_hazards;

const VERSION: u32 = 1;
const MAX_ENTRIES: usize = 32;
const MAX_QUERY: usize = 1024;
const MAX_NAME: usize = 64;
const MAX_BYTES: u64 = 256 * 1024;
const MAX_DATE: i64 = 8_640_000_000_000_000;
const INVALID: &str =
    "The saved searches file is invalid or cannot be read. It has not been changed.";
const WRITE_FAILED: &str =
    "The saved searches change could not be confirmed. Reload the list and try again.";

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Entry {
    name: String,
    query: String,
    range: String,
    from_ms: i64,
    to_ms: i64,
}

impl Entry {
    fn choice(&self) -> Result<RangeChoice, &'static str> {
        match self.range.as_str() {
            "all" | "hour" | "day" | "week" if self.from_ms == 0 && self.to_ms == 0 => {}
            "custom"
                if 0 <= self.from_ms && self.from_ms < self.to_ms && self.to_ms <= MAX_DATE => {}
            _ => return Err("Choose a valid time range."),
        }
        Ok(choice_from(&self.range, self.from_ms, self.to_ms))
    }

    fn validate(&self) -> Result<(), &'static str> {
        if self.name.chars().count() > MAX_NAME
            || self.name.is_empty()
            || self.name.trim() != self.name
            || strip_display_hazards(&self.name) != self.name
        {
            return Err("Enter a name of 1–64 visible characters.");
        }
        if self.query.encode_utf16().take(MAX_QUERY + 1).count() > MAX_QUERY
            || strip_display_hazards(&self.query) != self.query
        {
            return Err("The search text cannot be saved as entered.");
        }
        if parse_history_terms(&self.query).wire() == Wire::Blocked {
            return Err("Resolve the search errors before saving.");
        }
        self.choice()?;
        Ok(())
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Saved {
    version: u32,
    entries: Vec<Entry>,
}

fn path() -> PathBuf {
    crate::paths::config_dir().join("saved-history-searches.json")
}

fn read(path: &Path) -> Result<Vec<Entry>, &'static str> {
    let file = match open_no_follow(path, std::fs::OpenOptions::new().read(true)) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(_) => return Err(INVALID),
    };
    let metadata = file.metadata().map_err(|_| INVALID)?;
    refuse_unless_ours_meta(path, &metadata).map_err(|_| INVALID)?;
    if metadata.mode() & 0o077 != 0 || metadata.len() > MAX_BYTES {
        return Err(INVALID);
    }
    let mut bytes = Vec::new();
    file.take(MAX_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| INVALID)?;
    if bytes.len() as u64 > MAX_BYTES {
        return Err(INVALID);
    }
    let saved: Saved = serde_json::from_slice(&bytes).map_err(|_| INVALID)?;
    if saved.version != VERSION || saved.entries.len() > MAX_ENTRIES {
        return Err(INVALID);
    }
    let mut names = std::collections::BTreeSet::new();
    for entry in &saved.entries {
        if entry.validate().is_err() || !names.insert(&entry.name) {
            return Err(INVALID);
        }
    }
    Ok(saved.entries)
}

fn update(
    path: &Path,
    edit: impl FnOnce(&mut Vec<Entry>) -> Result<(), &'static str>,
) -> Result<Vec<Entry>, &'static str> {
    let dir = path.parent().ok_or(WRITE_FAILED)?;
    crate::private_files::ensure_private_dir(dir).map_err(|_| WRITE_FAILED)?;
    // Explicit GUI operations never wait on another process's file lock.
    let policy = LockPolicy {
        attempts: 1,
        pause: Duration::ZERO,
    };
    let (lock, _) = acquire_lock(&lock_path_for(path), &policy);
    let _guard = lock.ok_or("Another Snitchwatch window is updating saved searches. Try again.")?;
    let mut entries = read(path)?;
    edit(&mut entries)?;
    let saved = Saved {
        version: VERSION,
        entries,
    };
    let body = serde_json::to_vec(&saved).map_err(|_| WRITE_FAILED)?;
    if body.len() as u64 > MAX_BYTES {
        return Err("There is no room for another saved search.");
    }
    crate::private_files::write_private(path, &body).map_err(|_| WRITE_FAILED)?;
    Ok(saved.entries)
}

fn response(result: Result<Value, &'static str>) -> QString {
    QString::from(
        result
            .unwrap_or_else(|error| json!({"error":error}))
            .to_string(),
    )
}

fn save(path: &Path, entry: Entry, now: i64) -> Result<Vec<Entry>, &'static str> {
    entry.validate()?;
    check_bounds(&entry, now)?;
    update(path, |entries| {
        if entries.iter().any(|item| item.name == entry.name) {
            return Err("A saved search already has that name.");
        }
        if entries.len() == MAX_ENTRIES {
            return Err("Remove a saved search before adding another. The limit is 32.");
        }
        entries.push(entry);
        Ok(())
    })
}

fn remove(path: &Path, name: &str) -> Result<Vec<Entry>, &'static str> {
    update(path, |entries| {
        let index = entries
            .iter()
            .position(|item| item.name == name)
            .ok_or("That saved search is no longer available.")?;
        entries.remove(index);
        Ok(())
    })
}

fn check_bounds(entry: &Entry, now: i64) -> Result<RangeChoice, &'static str> {
    let choice = entry.choice()?;
    if !resolve(choice, now).is_ok_and(|value| !value.clamped) {
        return Err("The saved time range cannot be searched with the current clock.");
    }
    Ok(choice)
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| {
            i64::try_from(elapsed.as_millis()).unwrap_or(i64::MAX)
        })
}

impl HistoryController {
    pub(crate) fn saved_investigations(&self) -> QString {
        response(read(&path()).map(|entries| json!({"entries":entries})))
    }

    pub(crate) fn save_investigation(
        &self,
        name: &QString,
        query: &QString,
        range: &QString,
        from_ms: i64,
        to_ms: i64,
    ) -> QString {
        if !self.active || !self.filter_available {
            return response(Err("A bridge with server-side History search is required."));
        }
        let entry = Entry {
            name: name.to_string().trim().to_owned(),
            query: query.to_string(),
            range: range.to_string(),
            from_ms,
            to_ms,
        };
        response(save(&path(), entry, now_ms()).map(|entries| json!({"entries":entries})))
    }

    pub(crate) fn remove_investigation(&self, name: &QString) -> QString {
        response(remove(&path(), &name.to_string()).map(|entries| json!({"entries":entries})))
    }

    pub(crate) fn reopen_investigation(mut self: Pin<&mut Self>, name: &QString) -> QString {
        if !self.active || !self.filter_available || self.busy || self.generation.is_none() {
            return response(Err("Wait for a bridge with server-side History search."));
        }
        if !serde_json::from_str::<Value>(&self.status_json.to_string())
            .is_ok_and(|status| status["enabled"] == true)
        {
            return response(Err(
                "Turn on Connection History before opening a saved search.",
            ));
        }
        let result = (|| {
            let name = name.to_string();
            let entry = read(&path())?
                .into_iter()
                .find(|item| item.name == name)
                .ok_or("That saved search is no longer available.")?;
            let now = now_ms();
            let choice = check_bounds(&entry, now)?;
            let search = &mut self.as_mut().rust_mut().get_mut().search;
            let old = search.clone();
            search.edit(&entry.query, choice);
            search.commit(now);
            search.arm_debounce();
            if !self.as_mut().query(None) {
                self.as_mut().rust_mut().search = old;
                return Err("The bridge could not start the saved search.");
            }
            // HistoryController owns the pending request and resolves a
            // relative preset once for this cursor chain.
            self.as_mut().clear_view();
            self.as_mut().publish_search();
            Ok(json!({"entry":entry}))
        })();
        response(result)
    }
}

#[cfg(test)]
mod tests;
