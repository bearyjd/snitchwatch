//! PR 10: clear and delete. Both run the gate's order (see [`super::control`])
//! and then the file work: a store is never emptied in place. A refusal
//! with the old store still whole restarts the writer on it.
//!
//! * **clear** keeps `settings.json` and consent and goes on recording if it
//!   was recording. What was accepted after the preview is **kept** (owner
//!   decision 2): the new store is built with it beside the old one, synced,
//!   and renamed over it (#444). From that rename on, the clear is never
//!   undone. A clear that is not recording and has nothing to keep removes
//!   the store as delete does.
//! * **delete** renames the store to a tombstone, unlinks it and removes
//!   `settings.json`: nothing is kept, history is off and needs a fresh
//!   consent to start again.
//!
//! The prompts pending at the time are discarded with the old store (owner
//! decision 5): no row, no gap, their pins go with the old registry.

use std::cell::Cell;
use std::sync::Arc;

use rusqlite::types::{Value, ValueRef};
use rusqlite::Connection;

use super::budget::Budget;
use super::control::{persist_off, restore_settings, spawn_capture, ControlGate, Refused};
use super::control_files::{FileId, FilesError, Replaced, Step, StoreDir, STAGED};
use super::control_preview::{
    recheck_tombstone, scan_events, Checksum, PreviewSession, ScanError, Token, TokenId, TokenScope,
};
use super::{schema, settings, Location, Settings, DB_FILE};

/// `PRAGMA synchronous = FULL`.
const SYNCHRONOUS_FULL: i64 = 2;

/// The most events that a clear carries into the new store.
const CARRY_MAX: i64 = 10_000;
pub(super) const EVENT_COLUMNS: &str =
    "ts_ms, decided_ts_ms, process_path, dst_host, dst_ip, dst_port, \
    protocol, action, answered_by, rule_name, rule_hash, rule_class, repeat_count, src_port, \
    src_ip, prompt_outcome";

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Clear,
    Delete,
}

/// What was accepted after the preview, to put in the new store.
#[derive(Default)]
struct Carry {
    events: Vec<Vec<Value>>,
    rules: Vec<(Vec<u8>, String, i64)>,
}

/// The store the recheck found under the live name.
struct Checked {
    id: FileId,
    /// What a clear keeps from it.
    carry: Carry,
    /// Held open until the replace is over, so that its inode cannot be
    /// given to another file in the meantime.
    open: Connection,
}

/// Why recording is not restarted after a refusal.
const LEFT_ALONE: &str = "history.db is not the store that was checked; it was left as it was \
    and recording stays off";

/// A retry that could not finish a leftover: the rows are still on disk when
/// the tombstone is, or when another link keeps them. Nothing here knows
/// whether recording is on, so it says nothing about it.
fn leftover_failed(location: &Location, e: FilesError) -> Refused {
    let tombstone = location.dir().join(super::control_files::TOMBSTONE);
    if e.tombstone_linked() || tombstone.symlink_metadata().is_ok() {
        Refused::DataLeft(e.to_string())
    } else {
        files(e)
    }
}

fn files(e: FilesError) -> Refused {
    Refused::Files(e.to_string())
}

impl PreviewSession {
    /// Removes all stored history, keeping settings and consent.
    pub fn clear(&self, token: TokenId) -> Result<(), Refused> {
        self.destructive(token, Kind::Clear, &|_| {})
    }

    /// [`clear`](Self::clear) reporting each file step, so a test can kill
    /// the process at exactly that point.
    #[cfg(test)]
    pub(super) fn clear_observed(
        &self,
        token: TokenId,
        observe: &dyn Fn(Step),
    ) -> Result<(), Refused> {
        self.destructive(token, Kind::Clear, observe)
    }

    /// [`delete`](Self::delete) reporting each file step.
    #[cfg(test)]
    pub(super) fn delete_observed(
        &self,
        token: TokenId,
        observe: &dyn Fn(Step),
    ) -> Result<(), Refused> {
        self.destructive(token, Kind::Delete, observe)
    }

    /// Removes the store and its settings; history is off afterwards.
    pub fn delete(&self, token: TokenId) -> Result<(), Refused> {
        self.destructive(token, Kind::Delete, &|_| {})
    }

    fn destructive(&self, id: TokenId, kind: Kind, observe: &dyn Fn(Step)) -> Result<(), Refused> {
        self.check_open()?;
        let gate = &self.gate;
        let _op = gate.begin()?;
        let location = gate.owned_location()?;
        let token = self.take_token(id)?;
        // A scoped token (PR 10b) is authority for its own operation only.
        if token.scope != TokenScope::All {
            return Err(Refused::StaleToken);
        }
        let guard = gate.quiesce()?;
        gate.check_owner()?;
        // What an earlier removal left (a tombstone that could not be
        // unlinked) is finished first, so a retry completes it.
        recheck_tombstone(&location, &token)?;
        StoreDir::open(location.dir(), super::open::effective_uid())
            .and_then(|dir| dir.finish_leftover())
            .map_err(|e| leftover_failed(&location, e))?;
        let capture = gate.0.slot.get();
        // Delete turns recording off first, and revokes consent in the same
        // write; nothing here is closed yet, so a refusal changes nothing.
        let changed = match kind {
            Kind::Delete => persist_off(&location, true, true)?,
            Kind::Clear => None,
        };
        if let Err(refused) = gate.close(&guard, capture.as_ref()) {
            restore_settings(&location, changed);
            return Err(refused);
        }
        gate.0.slot.set(None);
        if let Some(c) = &capture {
            c.quiesce_writer(false);
        }
        let outcome = gate.remove_and_finish(
            &location,
            &token,
            kind,
            (changed, capture.is_some()),
            observe,
        );
        drop(guard);
        outcome
    }
}

impl ControlGate {
    /// With the writer stopped: the file work, then what the outcome means.
    fn remove_and_finish(
        &self,
        location: &Location,
        token: &Token,
        kind: Kind,
        (changed, was_recording): (Option<Settings>, bool),
        observe: &dyn Fn(Step),
    ) -> Result<(), Refused> {
        if kind == Kind::Clear {
            return self.clear_files(location, token, was_recording, observe);
        }
        // Once the store is out of place the user's request cannot be undone.
        let reached = Cell::new(Step::Begin);
        let watch = |step| {
            reached.set(step);
            observe(step);
        };
        let done = previewed(location, token, false)
            .and_then(|(dir, _)| {
                dir.remove_store(&watch)
                    .map_err(|error| removal_failed(error, Kind::Delete, reached.get()))
            })
            .and_then(|()| {
                remove_settings(location).map_err(|error| {
                    Refused::Incomplete(format!("settings could not be removed: {error}"))
                })
            });
        match done {
            Err(refused) if reached.get() != Step::Begin => {
                // Delete means off: settings were saved off (consent revoked)
                // before anything closed, so keep them, respawn nothing and
                // say what failed.
                tracing::error!(%refused, "a delete failed after the store was removed");
                Err(refused)
            }
            Err(refused) => Err(self.undo(location, changed, was_recording, refused)),
            ok => ok,
        }
    }

    /// Clear: with rows to keep or recording to resume, the store is replaced
    /// by a staged one; otherwise there is nothing to make and it is removed.
    fn clear_files(
        &self,
        location: &Location,
        token: &Token,
        was_recording: bool,
        observe: &dyn Fn(Step),
    ) -> Result<(), Refused> {
        let (dir, found) = match previewed(location, token, true) {
            Ok(checked) => checked,
            Err(refused) => return Err(self.undo(location, None, was_recording, refused)),
        };
        // With no store there is nothing the staged one may replace.
        let (checked, carry, _open) = match found {
            Some(found) => (Some(found.id), found.carry, Some(found.open)),
            None => (None, Carry::default(), None),
        };
        if !was_recording && carry.events.is_empty() {
            return remove_unrecorded(&dir, observe);
        }
        observe(Step::Begin);
        let replaced = staging_settings(location, was_recording).and_then(|settings| {
            let id = stage(&dir, location, &settings, &carry, observe)?;
            let confirm = || confirm_staged(&dir, location, &carry);
            let replaced = dir
                .replace_store(id, checked, &confirm, observe)
                .map_err(files)?;
            Ok((settings, id, replaced))
        });
        match replaced {
            Ok((settings, id, replaced)) => {
                let resume = was_recording.then_some(&settings);
                let new = NewStore {
                    dir: &dir,
                    id,
                    carry: &carry,
                };
                self.after_replace(location, replaced, resume, new)
            }
            // Nothing was replaced.
            Err(refused) => {
                dir.discard_staged();
                if dir.taken_by_another(checked) {
                    return Err(left_alone(was_recording, refused));
                }
                Err(self.undo(location, None, was_recording, refused))
            }
        }
    }

    /// The rename was attempted and may have happened: nothing is undone.
    /// `resume` holds the settings to record with, if it was recording.
    fn after_replace(
        &self,
        location: &Location,
        replaced: Replaced,
        resume: Option<&Settings>,
        new: NewStore<'_>,
    ) -> Result<(), Refused> {
        let off = if resume.is_some() {
            "; recording stays off"
        } else {
            ""
        };
        let linked = match replaced {
            Replaced::Done { linked } => linked,
            Replaced::NotDurable { linked, reason } => {
                tracing::error!(%reason, "a cleared history store could not be made durable");
                let link = if linked {
                    format!("; {}", FilesError::Linked(DB_FILE))
                } else {
                    String::new()
                };
                return Err(Refused::ClearedNotDurable(format!("{reason}{link}{off}")));
            }
            Replaced::Unknown(reason) => {
                tracing::error!(%reason, "the outcome of a clear is unknown");
                return Err(Refused::ClearOutcomeUnknown(format!("{reason}{off}")));
            }
        };
        let resumed = resume.map(|settings| self.record_again(location, settings));
        if linked {
            return Err(linked_clear(resumed, off));
        }
        match resumed {
            Some(Err(reason)) => Err(not_resumed(location, new, reason)),
            _ => Ok(()),
        }
    }

    /// Records on the replaced store, with one retry: the clear cannot be
    /// undone, so a passing failure is worth a second try.
    pub(super) fn record_again(
        &self,
        location: &Location,
        settings: &Settings,
    ) -> Result<(), String> {
        let first = || {
            #[cfg(test)]
            if super::control_files::take_fault(super::control_files::Fault::FirstResume) {
                return Err("an injected failure".to_owned());
            }
            spawn_capture(location, settings, &self.0)
        };
        let capture = first().or_else(|reason| {
            tracing::warn!(%reason, "recording did not resume; trying once more");
            spawn_capture(location, settings, &self.0)
        })?;
        self.0.slot.set(Some(Arc::new(capture)));
        Ok(())
    }

    /// A refusal after the writer stopped: restart recording and say so if
    /// that failed too, instead of claiming that nothing changed.
    pub(super) fn undo(
        &self,
        location: &Location,
        changed: Option<Settings>,
        was_recording: bool,
        refused: Refused,
    ) -> Refused {
        tracing::warn!(%refused, "a control operation was refused; restarting recording");
        match self.rollback(location, changed, was_recording) {
            Ok(()) => refused,
            Err(reason) => Refused::RollbackFailed {
                refused: refused.to_string(),
                reason,
            },
        }
    }

    /// Put the settings back and record again on whatever store is there (a
    /// missing one is created empty).
    pub(super) fn rollback(
        &self,
        location: &Location,
        changed: Option<Settings>,
        was_recording: bool,
    ) -> Result<(), String> {
        if let Some(prior) = changed {
            settings::save(location, &prior).map_err(|e| format!("settings: {e}"))?;
        }
        if !was_recording {
            return Ok(());
        }
        let settings = settings::load(location)
            .map_err(|e| e.to_string())?
            .ok_or_else(|| "settings are gone".to_owned())?;
        let capture = spawn_capture(location, &settings, &self.0)?;
        self.0.slot.set(Some(Arc::new(capture)));
        Ok(())
    }
}

/// The store a clear put under the live name and the rows it should hold.
struct NewStore<'a> {
    dir: &'a StoreDir,
    id: FileId,
    carry: &'a Carry,
}

/// Recording did not resume on the new store. Its rows are claimed only
/// while that file still has the name and still holds them.
fn not_resumed(location: &Location, new: NewStore<'_>, reason: String) -> Refused {
    let held = crate::sqlite_file::open_owner_only_readonly(&location.db_path())
        .and_then(|conn| carry_difference(&conn, new.carry).map_err(Into::into));
    let kept = new.carry.events.len();
    let changed = match new.dir.file_at(DB_FILE) {
        Ok(Some((id, _))) if id == new.id => match held {
            Ok(None) => return Refused::ClearedNotResumed { kept, reason },
            Ok(Some(_)) => true,
            Err(_) => false,
        },
        Ok(_) | Err(FilesError::NotPlain(_)) => true,
        Err(_) => false,
    };
    let detail = if changed {
        format!("{DB_FILE} changed afterwards")
    } else {
        "the bridge could not verify which rows were kept".into()
    };
    Refused::ClearedWithWarnings(format!(
        "{detail}; recording could not be resumed: {reason}; \
         recording stays off"
    ))
}

/// A refusal beside a file that is not the one checked: recording is not
/// started on it, since that would write into it.
fn left_alone(was_recording: bool, refused: Refused) -> Refused {
    tracing::warn!(%refused, "history.db is not the store that was checked; leaving it");
    if !was_recording {
        return refused;
    }
    Refused::RollbackFailed {
        refused: refused.to_string(),
        reason: LEFT_ALONE.into(),
    }
}

/// With the writer stopped, before anything changes: the files can be
/// removed and the previewed rows still add up to the token. With `carry`,
/// also what came after them; `None` when there is no store.
fn previewed(
    location: &Location,
    token: &Token,
    carry: bool,
) -> Result<(StoreDir, Option<Checked>), Refused> {
    let dir = StoreDir::open(location.dir(), super::open::effective_uid()).map_err(files)?;
    dir.check_removable().map_err(files)?;
    // Identified before the scan opens it: a file swapped in from here on
    // differs from this one.
    let Some((id, _)) = dir.file_at(DB_FILE).map_err(files)? else {
        return Ok((dir, None));
    };
    let found = match crate::sqlite_file::open_owner_only_readonly(&location.db_path()) {
        Ok(mut conn) => Some(Checked {
            id,
            carry: recheck(&mut conn, token, carry, None)?,
            open: conn,
        }),
        Err(crate::sqlite_file::OpenError::Io(e)) if e.kind() == std::io::ErrorKind::NotFound => {
            None
        }
        Err(e) => return Err(Refused::Files(e.to_string())),
    };
    Ok((dir, found))
}

fn remove_settings(location: &Location) -> Result<(), Refused> {
    StoreDir::open(location.dir(), super::open::effective_uid())
        .and_then(|dir| dir.remove_settings())
        .map_err(files)
}

/// A clear with recording off and no rows to keep removes the store.
fn remove_unrecorded(dir: &StoreDir, observe: &dyn Fn(Step)) -> Result<(), Refused> {
    let reached = Cell::new(Step::Begin);
    dir.remove_store(&|step| {
        reached.set(step);
        observe(step);
    })
    .map_err(|error| {
        let refused = removal_failed(error, Kind::Clear, reached.get());
        if reached.get() != Step::Begin {
            tracing::error!(%refused, "a clear failed after the store was removed");
        }
        refused
    })
}

fn removal_failed(error: FilesError, kind: Kind, reached: Step) -> Refused {
    if reached == Step::Begin {
        return files(error);
    }
    if error.tombstone_linked() || reached == Step::Renamed {
        let recording = if kind == Kind::Delete {
            "; recording stays off"
        } else {
            ""
        };
        return Refused::DataLeft(format!("{error}{recording}"));
    }
    if kind == Kind::Delete {
        return Refused::Incomplete(error.to_string());
    }
    if error.unlink_not_durable() {
        return Refused::ClearedNotDurable(error.to_string());
    }
    Refused::ClearedWithWarnings(error.to_string())
}

/// A clear that replaced the store while another name still keeps the old
/// one. `resumed` is how resuming went, if it was recording.
fn linked_clear(resumed: Option<Result<(), String>>, off: &str) -> Refused {
    let recording = match resumed {
        None => String::new(),
        Some(Ok(())) => "; recording resumed on a new store".into(),
        Some(Err(reason)) => format!("; recording could not be resumed: {reason}{off}"),
    };
    let link = FilesError::Linked(DB_FILE);
    Refused::DataLeft(format!("{link}{recording}"))
}

/// The settings a staged store is built under. Without recording to resume,
/// unreadable ones do not stop the rows from being kept.
fn staging_settings(location: &Location, was_recording: bool) -> Result<Settings, Refused> {
    match settings::load(location) {
        Ok(Some(settings)) => Ok(settings),
        _ if !was_recording => Ok(Settings::default()),
        _ => Err(Refused::Settings("settings are gone".into())),
    }
}

/// Builds the store that will replace the old one: a file created through the
/// directory handle, the carry committed with `synchronous = FULL`, checked,
/// closed and synced. The old store is not touched.
fn stage(
    dir: &StoreDir,
    location: &Location,
    settings: &Settings,
    carry: &Carry,
    observe: &dyn Fn(Step),
) -> Result<FileId, Refused> {
    let id = dir.create_staged().map_err(files)?;
    let budget = Budget::new(u64::from(settings.budget_mib) * 1024 * 1024)
        .map_err(|e| Refused::Unavailable(e.to_string()))?;
    let mut conn = schema::prepare(&location.dir().join(STAGED), &budget)
        .map_err(|e| Refused::Unavailable(e.to_string()))?;
    dir.require_staged(id).map_err(files)?;
    observe(Step::Created);
    insert_carry(&mut conn, carry).map_err(Refused::Unavailable)?;
    observe(Step::Carried);
    check_staged(&conn, carry).map_err(Refused::Unavailable)?;
    conn.close()
        .map_err(|(_, e)| Refused::Unavailable(e.to_string()))?;
    dir.sync_staged(id).map_err(files)?;
    observe(Step::Staged);
    Ok(id)
}

/// With the writer stopped: the previewed rows still add up to the token,
/// and (for clear) what came after them, ready to carry.
fn recheck(
    conn: &mut Connection,
    token: &Token,
    carry: bool,
    scan_budget: Option<std::time::Duration>,
) -> Result<Carry, Refused> {
    let scan = scan_events(conn, Some(token.max_id), Arc::new(|| false), scan_budget).map_err(
        |e| match e {
            ScanError::Cancelled => Refused::Busy,
            ScanError::Failed(reason) => Refused::Unavailable(reason),
        },
    )?;
    let same: Checksum = scan.checksum;
    if same != token.checksum {
        return Err(Refused::Changed);
    }
    if carry {
        read_carry(conn, token.max_id)
    } else {
        Ok(Carry::default())
    }
}

fn read_carry(conn: &Connection, after: i64) -> Result<Carry, Refused> {
    read_carry_rows(conn, after).map_err(|e| match e {
        CarryError::TooMany => Refused::TooManyCarried,
        CarryError::Sql(e) => Refused::Unavailable(e.to_string()),
    })
}

enum CarryError {
    TooMany,
    Sql(rusqlite::Error),
}

impl From<rusqlite::Error> for CarryError {
    fn from(e: rusqlite::Error) -> Self {
        Self::Sql(e)
    }
}

fn read_carry_rows(conn: &Connection, after: i64) -> Result<Carry, CarryError> {
    let many: i64 = conn.query_row("SELECT COUNT(*) FROM events WHERE id > ?1", [after], |r| {
        r.get(0)
    })?;
    if many > CARRY_MAX {
        return Err(CarryError::TooMany);
    }
    // Nothing to read, and a store no writer has migrated since an older
    // bridge wrote it does not have every column named here.
    if many == 0 {
        return Ok(Carry::default());
    }
    let width = EVENT_COLUMNS.split(',').count();
    let mut stmt = conn.prepare(&format!(
        "SELECT {EVENT_COLUMNS} FROM events WHERE id > ?1 ORDER BY id"
    ))?;
    let events = stmt
        .query_map([after], |r| {
            (0..width).map(|i| r.get::<_, Value>(i)).collect()
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let mut stmt = conn.prepare(
        "SELECT rule_hash, snapshot, first_seen_ms FROM rules_seen WHERE rule_hash IN \
         (SELECT rule_hash FROM events WHERE id > ?1) ORDER BY rule_hash",
    )?;
    let rules = stmt
        .query_map([after], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(Carry { events, rules })
}

/// SQLite wrote the staged store by path. That path must still lead to the
/// directory held, and the file reached there must hold the carry.
fn confirm_staged(dir: &StoreDir, location: &Location, carry: &Carry) -> Result<(), FilesError> {
    dir.require_at(location.dir())?;
    let wrong = |reason: String| FilesError::StagedContent(STAGED, reason);
    let conn = crate::sqlite_file::open_owner_only_readonly(&location.dir().join(STAGED))
        .map_err(|e| wrong(e.to_string()))?;
    check_staged(&conn, carry).map_err(wrong)
}

/// One durable transaction on the staged store.
fn insert_carry(conn: &mut Connection, carry: &Carry) -> Result<(), String> {
    conn.execute_batch("PRAGMA synchronous = FULL;")
        .map_err(|e| e.to_string())?;
    if pragma(conn, "synchronous")? != SYNCHRONOUS_FULL {
        return Err("synchronous = FULL could not be set".into());
    }
    if carry.events.is_empty() {
        return Ok(());
    }
    let tx = conn.transaction().map_err(|e| e.to_string())?;
    for (hash, snapshot, first_seen) in &carry.rules {
        tx.execute(
            "INSERT OR IGNORE INTO rules_seen (rule_hash, snapshot, first_seen_ms) \
             VALUES (?1, ?2, ?3)",
            rusqlite::params![hash, snapshot, first_seen],
        )
        .map_err(|e| e.to_string())?;
    }
    let marks: Vec<String> = (1..=carry.events[0].len())
        .map(|i| format!("?{i}"))
        .collect();
    let insert = format!(
        "INSERT INTO events ({EVENT_COLUMNS}) VALUES ({})",
        marks.join(", ")
    );
    for row in &carry.events {
        tx.execute(&insert, rusqlite::params_from_iter(row))
            .map_err(|e| e.to_string())?;
    }
    tx.commit().map_err(|e| e.to_string())
}

fn pragma(conn: &Connection, name: &str) -> Result<i64, String> {
    conn.query_row(&format!("PRAGMA {name}"), [], |r| r.get(0))
        .map_err(|e| e.to_string())
}

/// The staged store is at this build's version and holds exactly the carry.
fn check_staged(conn: &Connection, carry: &Carry) -> Result<(), String> {
    match carry_difference(conn, carry).map_err(|error| error.to_string())? {
        None => Ok(()),
        Some(reason) => Err(reason),
    }
}

/// Compare both tables in one read transaction. A difference is distinct
/// from a query failure. SQLite assigns fresh row IDs when inserting the carry.
fn carry_difference(conn: &Connection, carry: &Carry) -> rusqlite::Result<Option<String>> {
    let tx = conn.unchecked_transaction()?;
    let version: i64 = tx.pragma_query_value(None, "user_version", |row| row.get(0))?;
    let difference = if version != schema::SCHEMA_VERSION {
        Some(format!("the store is at version {version}"))
    } else if !matches_carried_events(&tx, carry)? {
        Some("the events differ from the rows to keep".into())
    } else if !matches_carried_rules(&tx, carry)? {
        Some("the rule snapshots differ from the rows to keep".into())
    } else {
        None
    };
    tx.commit()?;
    Ok(difference)
}

fn matches_carried_events(conn: &Connection, carry: &Carry) -> rusqlite::Result<bool> {
    let mut stmt = conn.prepare(&format!("SELECT {EVENT_COLUMNS} FROM events ORDER BY id"))?;
    let mut rows = stmt.query([])?;
    for expected in &carry.events {
        let Some(row) = rows.next()? else {
            return Ok(false);
        };
        for (index, expected) in expected.iter().enumerate() {
            if row.get_ref(index)? != ValueRef::from(expected) {
                return Ok(false);
            }
        }
    }
    Ok(rows.next()?.is_none())
}

fn matches_carried_rules(conn: &Connection, carry: &Carry) -> rusqlite::Result<bool> {
    let mut stmt = conn
        .prepare("SELECT rule_hash, snapshot, first_seen_ms FROM rules_seen ORDER BY rule_hash")?;
    let mut rows = stmt.query([])?;
    for (hash, snapshot, first_seen) in &carry.rules {
        let Some(row) = rows.next()? else {
            return Ok(false);
        };
        if row.get_ref(0)? != ValueRef::Blob(hash)
            || row.get_ref(1)? != ValueRef::Text(snapshot.as_bytes())
            || row.get_ref(2)? != ValueRef::Integer(*first_seen)
        {
            return Ok(false);
        }
    }
    Ok(rows.next()?.is_none())
}
