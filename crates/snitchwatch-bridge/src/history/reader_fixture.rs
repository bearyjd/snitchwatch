//! Test fixture for the reader suites: a real store in a tempdir, written
//! through the real writer's connection, read through the real reader.

use super::caps::ProcessPath;
use super::ledger::{record_gap, Gap, GapCause, LedgerLimits};
use super::lifecycle::Generation;
use super::reader::{
    read_page, read_page_scoped, Context, Cursor, End, Limits, Outcome, Page, Request, Scoped,
};
use super::reader_filter::Scope;
use super::reader_registry::CancelToken;
use super::record::{insert_event, Action, AnsweredBy, EventRecord};
use super::retention_support::{rig, rig_with, Rig};
use super::session::{start_session, SessionEnd};

pub(super) const NOW_MS: i64 = 1_000_000_000;

pub(super) struct Fx {
    pub rig: Rig,
    pub db: std::path::PathBuf,
    pub generation: Generation,
    pub cancel: CancelToken,
    pub limits: Limits,
    pub live_session_start_ms: Option<i64>,
    pub standing: Option<super::gaps::StandingLabels>,
    pub now_ms: i64,
}

impl Fx {
    pub fn new() -> Self {
        Self::on(rig())
    }

    /// A store with a `total`-byte budget (the default is 16 MiB; the
    /// production default is 64 MiB), for rows too big for the small one.
    pub fn with_budget(total: u64) -> Self {
        Self::on(rig_with(total))
    }

    fn on(rig: Rig) -> Self {
        Self {
            db: rig.location.db_path(),
            rig,
            generation: Generation::default(),
            cancel: CancelToken::default(),
            limits: Limits::default(),
            live_session_start_ms: None,
            standing: None,
            now_ms: NOW_MS,
        }
    }

    pub fn ctx(&self) -> Context<'_> {
        Context {
            location: &self.rig.location,
            generation: &self.generation,
            cancel: &self.cancel,
            now_ms: self.now_ms,
            live_session_start_ms: self.live_session_start_ms,
            standing: self.standing,
            limits: self.limits,
        }
    }

    pub fn conn(&self) -> &rusqlite::Connection {
        self.rig.engine.connection()
    }

    pub fn events(&self, timestamps: impl IntoIterator<Item = i64>) {
        for ts in timestamps {
            let mut e = EventRecord::new(ts, Action::Allow, AnsweredBy::Rule);
            e.process_path = Some(ProcessPath::new("/usr/bin/curl"));
            insert_event(self.conn(), &e).unwrap();
        }
    }

    pub fn gap(&self, start: i64, end: i64, cause: GapCause, count: u64) {
        let gap = Gap {
            start_ms: start,
            end_ms: end,
            start_exact: true,
            cause,
            count,
        };
        let limits = LedgerLimits::from_budget(self.rig.engine.budget());
        record_gap(self.conn(), &gap, &limits).unwrap();
    }

    /// An uncertain gap, for a test that only needs the ledger to have rows.
    pub fn uncertain_gap(&self, start: i64, end: i64) {
        self.gap(start, end, GapCause::Uncertain, 1);
    }

    /// Upstream loss of at least `count` items between `start` and `end`.
    pub fn lost(&self, start: i64, end: i64, count: u64) {
        self.gap(start, end, GapCause::UpstreamLoss, count);
    }

    /// A recording session that began at `start` and is still running.
    pub fn recording_since(&mut self, start: i64) {
        self.session(start);
        self.live_session_start_ms = Some(start);
    }

    pub fn session(&self, start: i64) {
        let limits = LedgerLimits::from_budget(self.rig.engine.budget());
        start_session(self.conn(), &limits, start, start).unwrap();
    }

    pub fn end_session(&self, end: i64, kind: SessionEnd) {
        super::session::end_session(self.conn(), end, kind).unwrap();
    }

    pub fn read(&self, cursor: Option<Cursor>, limit: usize) -> Outcome {
        read_page(&Request { cursor, limit }, &self.ctx())
    }

    pub fn page(&self, cursor: Option<Cursor>, limit: usize) -> Page {
        match self.read(cursor, limit) {
            Outcome::Page(page) => *page,
            other => panic!("expected a page, got {other:?}"),
        }
    }

    /// A filtered or ranged read. The cursor carries the scope's digest, as
    /// the wire's will; an unfiltered scope carries none.
    pub fn read_scoped(&self, scope: &Scope, cursor: Option<Cursor>, limit: usize) -> Outcome {
        let digest = (cursor.is_some() && !scope.is_unfiltered()).then(|| scope.digest());
        let scoped = Scoped {
            scope: scope.clone(),
            cursor_digest: digest,
        };
        read_page_scoped(&Request { cursor, limit }, scoped, &self.ctx())
    }

    pub fn page_scoped(&self, scope: &Scope, cursor: Option<Cursor>, limit: usize) -> Page {
        match self.read_scoped(scope, cursor, limit) {
            Outcome::Page(page) => *page,
            other => panic!("expected a page, got {other:?}"),
        }
    }

    pub fn all_pages_scoped(&self, scope: &Scope, limit: usize) -> Vec<Page> {
        self.pages_by(|cursor| self.page_scoped(scope, cursor, limit))
    }

    /// Every page from the head to the end, newest first.
    pub fn all_pages(&self, limit: usize) -> Vec<Page> {
        self.pages_by(|cursor| self.page(cursor, limit))
    }

    fn pages_by(&self, read: impl Fn(Option<Cursor>) -> Page) -> Vec<Page> {
        let mut pages = Vec::new();
        let mut cursor = None;
        loop {
            let page = read(cursor);
            if page.end == End::More {
                assert!(
                    page.next_cursor.is_some() && page.next_cursor != cursor,
                    "End::More without progress: cursor {cursor:?} -> {:?}",
                    page.next_cursor
                );
            }
            cursor = page.next_cursor;
            let done = page.next_cursor.is_none();
            pages.push(page);
            assert!(pages.len() < 10_000, "paging never ends");
            if done {
                return pages;
            }
        }
    }
}
