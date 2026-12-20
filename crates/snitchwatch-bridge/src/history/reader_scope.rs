//! The wire's one door to the filtered reader (H03-2).
//!
//! `reader_filter` and the frontier read are private to `history`; this is the
//! thin public shape the WebSocket layer needs: the request's filter and
//! range, checked once at decode (no clock) and again at routing (the clock's
//! `now + 1 day` bound), the digest the page's cursor carries, and the read.
//! It holds no logic of its own: every bound is `Scope::new`'s and every
//! cursor refusal is the reader's `admit`.

use super::reader::{read_page_scoped, Context, Outcome, Request, Scoped};
use super::reader_filter::Scope;
pub use super::reader_filter::{Filter, Range};

/// A filter or range the bounds refuse. It names nothing: a value may be a
/// path or a host.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Refused;

/// Every bound of a filter and range except the clock's: a range may end up to
/// a day past `now`, which only the router, holding the clock, can check. The
/// clock passed here is the latest one, so that bound cannot bind.
pub fn check(filter: &Filter, range: Option<Range>) -> Result<(), Refused> {
    Scope::new(filter.clone(), range, i64::MAX)
        .map(drop)
        .map_err(|_| Refused)
}

/// A checked, normalised filter and range with the digest the request's cursor
/// carried.
#[derive(Debug, Clone)]
pub struct ReadScope(Scoped);

impl ReadScope {
    /// Every bound, with `now_ms` as the clock. `cursor_digest` is what the
    /// request's cursor says it was made under.
    pub fn new(
        filter: Filter,
        range: Option<Range>,
        cursor_digest: Option<String>,
        now_ms: i64,
    ) -> Result<Self, Refused> {
        let scope = Scope::new(filter, range, now_ms).map_err(|_| Refused)?;
        Ok(Self(Scoped {
            scope,
            cursor_digest,
        }))
    }

    /// The digest this request's pages bind their cursor to; `None` for the
    /// unfiltered request, whose cursors carry none.
    pub fn digest(&self) -> Option<String> {
        (!self.0.scope.is_unfiltered()).then(|| self.0.scope.digest())
    }
}

/// [`super::reader::read_page`] under a filter and range. A cursor that does
/// not belong to the scope is `Outcome::InvalidRequest`.
pub fn read_page_filtered(request: &Request, scope: ReadScope, ctx: &Context<'_>) -> Outcome {
    read_page_scoped(request, scope.0, ctx)
}
