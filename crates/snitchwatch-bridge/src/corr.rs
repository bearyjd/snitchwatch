//! Correlation IDs (O04-1): a short, content-free tag that follows one action
//! from a client's request through the bridge log to the daemon command.
//!
//! A [`Corr`] is **a log-join hint, not an identity.** A client chooses its own
//! `requestId`, so it can reuse another session's value; nothing may use a
//! `Corr` for an access, routing or rate decision. The connection number
//! (`conn`) travels beside it so two sessions that pick the same id stay
//! distinguishable in the log.
//!
//! The text of a `Corr` is always one of:
//! - a client's `requestId`, only when [`valid_request_id`] holds for it;
//! - `b-<conn>-<n>`, assigned to a message without a valid `requestId`;
//! - `b-local-<n>`, for an in-process sender ([`Corr::local`]);
//! - `i-<kind>-<n>`, for a command the bridge starts itself ([`Corr::internal`]).
//!
//! so printing one can never write attacker text of more than 64 bytes of
//! `[A-Za-z0-9-]` to a log.

use crate::ws_messages::{ClientMessage, valid_request_id};
use std::fmt;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

/// Process-wide counters. Connections start at 1: `conn` 0 means "no
/// connection" (an in-process or bridge-started command).
static NEXT_CONN: AtomicU64 = AtomicU64::new(1);
static NEXT_TAG: AtomicU64 = AtomicU64::new(1);

/// The next connection number; taken once per accepted WebSocket connection.
pub fn next_conn() -> u64 {
    NEXT_CONN.fetch_add(1, Ordering::Relaxed)
}

fn next_tag() -> u64 {
    NEXT_TAG.fetch_add(1, Ordering::Relaxed)
}

/// A validated correlation tag. Cheap to clone.
#[derive(Clone, PartialEq, Eq)]
pub struct Corr {
    text: Arc<str>,
    conn: u64,
}

impl Corr {
    /// The client's own `requestId`, when it is valid; `None` otherwise.
    /// Carries no connection number until [`Corr::on_conn`].
    pub fn from_request_id(id: &str) -> Option<Self> {
        valid_request_id(id).then(|| Self {
            text: id.into(),
            conn: 0,
        })
    }

    /// The tag for the `n`th message of connection `conn` that has no valid
    /// `requestId`.
    pub fn assigned(conn: u64, n: u64) -> Self {
        Self {
            text: format!("b-{conn}-{n}").into(),
            conn,
        }
    }

    /// The tag for a command the bridge starts itself. `kind` is a static
    /// name (`enforce`, `blocklist`, `leftover`, `orphan`, `test`).
    pub fn internal(kind: &'static str) -> Self {
        debug_assert!(valid_request_id(kind), "internal corr kind: {kind}");
        Self {
            text: format!("i-{kind}-{}", next_tag()).into(),
            conn: 0,
        }
    }

    /// The tag for an in-process sender: tests, the example, anything that
    /// does not come from a WebSocket connection.
    pub fn local() -> Self {
        Self {
            text: format!("b-local-{}", next_tag()).into(),
            conn: 0,
        }
    }

    /// The same tag, seen on connection `conn`.
    #[must_use]
    pub fn on_conn(mut self, conn: u64) -> Self {
        self.conn = conn;
        self
    }

    pub fn as_str(&self) -> &str {
        &self.text
    }

    /// The connection it arrived on; 0 for a bridge-started or in-process tag.
    pub fn conn(&self) -> u64 {
        self.conn
    }
}

impl fmt::Display for Corr {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.text)
    }
}

impl fmt::Debug for Corr {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Corr({})", self.text)
    }
}

/// A client message and the [`Corr`] `ws_server` gave it, as queued on
/// `WsHandles.inbound`.
pub struct Inbound {
    pub corr: Corr,
    pub message: ClientMessage,
}

impl Inbound {
    /// For an in-process sender (tests, the example): corr `b-local-<n>`.
    pub fn local(message: ClientMessage) -> Self {
        Self {
            corr: Corr::local(),
            message,
        }
    }
}

impl From<ClientMessage> for Inbound {
    fn from(message: ClientMessage) -> Self {
        Self::local(message)
    }
}

/// The corr and the action name only: the payload (a ticket, a rule, a
/// document) never reaches a log through here.
impl fmt::Debug for Inbound {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Inbound")
            .field("corr", &self.corr)
            .field("action", &self.message.action())
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
#[path = "corr_tests.rs"]
mod tests;
