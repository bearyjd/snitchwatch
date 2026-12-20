//! Outbound daemon commands, reply correlation, and which daemon stream the
//! rules list comes from (issue #48).
//!
//! opensnitchd opens one bidirectional `Notifications` stream per connection
//! and answers every command with a `NotificationReply` carrying the
//! command's id: `OK`, or `ERROR` with the reason in `data`
//! (`vendor/opensnitch/daemon/ui/notifications.go` `sendNotificationReply`).
//! Its first message on a new stream is a HELLO, a reply with id 0
//! (`listenForNotifications`).
//!
//! **Current stream.** The open stream with the newest HELLO. When it closes,
//! "current" falls back to the newest still-open stream that sent a HELLO.
//! A non-zero reply counts only when it arrives on the stream that is
//! current at reply time (and, on the Unix transport, the stream the command
//! went to); other replies are logged and ignored. An `OK` for a rule
//! command updates the rules cache right here, in reply order, and so does
//! an `ERROR` that left the daemon changed: a refused `DELETE_RULE` already
//! dropped the rule from its memory (`RulesCache::apply_refused`).
//!
//! **Rules list.** A HELLO commits its connection's staged `Subscribe`
//! snapshot while this module's lock is held, so the committing stream is
//! current at that moment. The list belongs to that stream: when it closes,
//! or another stream becomes current without a snapshot of its own, the list
//! is withdrawn (cache `Unknown`, empty `SetRules`) rather than left standing
//! under a different stream. Within 30 s of its `Subscribe`, a staged
//! snapshot can be adopted again by another stream of the same connection
//! key, and on the Unix socket, when the stream holding it closes, a
//! fallback stream that adopted it too holds it instead (`PendingSnapshots`;
//! on TCP that stream may be another local process's). So on the Unix
//! socket a redialled daemon's old and new streams saying HELLO in either
//! order don't leave the new stream without a list; later than that, a
//! withdrawn list comes back only when the daemon reconnects.
//! That relies on the trusted system Unix socket's streams sharing one key
//! (`None`, see [`ConnKey`]): `RootUnixIncoming` attaches no id on purpose,
//! because a redial can send Subscribe on one connection and HELLO on the
//! next (`cache/rules_unix_peer_tests.rs`). Per-user (`UnixUser`)
//! connections have per-connection `PeerKey::Unix` ids (#391), as TCP's
//! addresses separate them.
//!
//! **Delivery, by transport.**
//! - [`DaemonTransport::Tcp`] (dev-only, behind `SNITCHWATCH_DEV_TCP=1`, `127.0.0.1`): every
//!   command fans out to every open stream, so a fake local "daemon" can
//!   never stop the real one from receiving it. `send` reports
//!   [`SendError::NoDaemon`] only when no stream is open at all, and
//!   in-flight waiters fail with [`CommandError::StreamClosed`] only when the
//!   last stream closes.
//!
//!   **Dev-only residual risk (nothing shipped uses this transport, #35).** Any local process
//!   can subscribe and send a later HELLO. While its stream is current, the
//!   Rules page shows *its* list and *its* replies decide command outcomes,
//!   and a toggle the user makes on one of its forged rows is sent, forged
//!   body and all, to every stream: the real daemon installs that body. The
//!   list is withdrawn the moment the stream closes or stops being current,
//!   and the Rules page then stays empty until the real daemon reconnects
//!   and sends its own list: a forged list is never left standing in its
//!   place (issue #61). A prompt from such a process that the user answers
//!   with a remembered duration also adds that rule to the list shown,
//!   whichever stream is current (`UiService::verdict_reply`); its name is
//!   bridge-made and its fields pass the same checks as any prompt answer.
//!   A snapshot over the rule limit is treated like a list: its count
//!   ("N rules … none are listed") shows only once its own stream says
//!   HELLO, and goes when that stream closes or stops being current.
//! - [`DaemonTransport::UnixUser`] (the per-user socket, #35): same as TCP,
//!   because any same-uid process can connect (security review 2026-11-16).
//! - [`DaemonTransport::Unix`] (system mode, root-only socket): commands go
//!   only to the current stream, and its waiters fail when that stream
//!   closes.
//!
//! Each stream has its own bounded queue fed with `try_send`, so a stream
//! that never reads drops its own commands instead of stalling the others.
//! The number of open streams is deliberately not capped: on TCP a cap would
//! let a local process fill it and lock the real daemon's stream out.

use crate::cache::rules::{Adopted, Receipt, RulesSync};
use crate::corr::Corr;
use crate::daemon_alerts::Instance;
use crate::log_ring::RingStr;
use crate::support_bundle::{command_window::{Command, CommandWindow}, section::{CommandCounts, Statistics}};
use snitchwatch_proto::protocol::{Action, Notification, NotificationReply, NotificationReplyCode, Rule};
use std::collections::HashMap;
use std::marker::PhantomData;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex as StdMutex, MutexGuard};
use std::time::Duration;
use tokio::sync::{mpsc, oneshot, watch};
use tokio::time::Instant;
use tracing::{info, warn};

/// Which daemon connection a `Subscribe` or a `Notifications` stream came
/// from, by transport:
/// - TCP (legacy mode): `Some(PeerKey::Tcp(peer address))`.
/// - Per-user Unix socket: `Some(PeerKey::Unix(id))`, a server-assigned id per
///   accepted connection ([`UnixPeerInfo`](crate::daemon_peer::UnixPeerInfo),
///   #391), as separate as TCP peers.
/// - `None`: no connection info (in-process `Request::new` calls, tests) and
///   every peer of the system (root-only) socket. `None` is one shared key
///   there on purpose: a daemon redial may send Subscribe on one connection
///   and HELLO on the next, which keeps the rule list only if they share a
///   key. Every system-mode peer is root (`RootUnixIncoming`).
pub type ConnKey = Option<PeerKey>;

/// One daemon connection. Two keys are the same connection only if equal.
/// Note for log readers: keys are logged with `?` (e.g. `version_gate.rs`), so
/// the output changed from `Some(127.0.0.1:4000)` to `Some(Tcp(127.0.0.1:4000))`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PeerKey {
    Tcp(SocketAddr),
    /// Server-assigned at accept, process-wide monotonic; never from the peer.
    Unix(u64),
}

/// Identifies one open `Notifications` stream.
pub type StreamId = u64;

/// Per-stream outbound queue. Rule commands are user-paced (one click each),
/// so this only absorbs a burst such as a batch delete.
const STREAM_QUEUE_CAPACITY: usize = 64;

/// How long after its waiter timed out a command's answer (`OK`, or an
/// `ERROR` that left the daemon changed) is still applied to the rules
/// cache (with a warning) instead of being ignored.
const LATE_REPLY_GRACE: Duration = Duration::from_secs(30);

/// How the daemon reaches this bridge; see the module doc.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DaemonTransport {
    #[default]
    Tcp,
    /// The root-only system socket: every peer is root.
    Unix,
    /// The per-user socket (#35): admits root and the bridge's own uid, so
    /// any same-uid process can connect. Behaves like [`Self::Tcp`] wherever
    /// that differs from [`Self::Unix`] (security review 2026-11-16, M1).
    UnixUser,
}

impl DaemonTransport {
    /// True only where every peer is proven to be the root daemon.
    pub fn peer_is_trusted_daemon(self) -> bool {
        self == Self::Unix
    }
}

/// The only notification types this bridge ever sends the root daemon. Any
/// other type is dropped at [`DaemonCommands::send`]: `CHANGE_CONFIG` in
/// particular can repoint the daemon's rules path, config paths, server
/// address and TLS files, and `NONE` closes the daemon's stream.
const ALLOWED_ACTIONS: [Action; 2] = [Action::ChangeRule, Action::DeleteRule];

/// Why [`DaemonCommands::send`] sent nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SendError {
    /// Not a rule command; see [`ALLOWED_ACTIONS`].
    NotAllowed,
    /// A rule name fails [`crate::rule_name::validate_rule_name`].
    InvalidRuleName,
    /// A rule name under a blocklist prefix outside
    /// [`DaemonCommands::send_blocklist`] (issue #45), under the profile
    /// prefix outside [`DaemonCommands::send_profile`] (issue #46), or under the prefix
    /// of the rules Snitchwatch ships, which nothing sends
    /// ([`crate::rule_name::is_reserved_name`]).
    ReservedName,
    /// A `CHANGE_RULE` whose operator is missing or fails
    /// [`crate::rule_policy::validate_operator`] (a `lists` operator among
    /// others), or a [`BlocklistCommand`] that isn't what its constructors
    /// build.
    RefusedOperator,
    /// No stream to send to: none open (TCP), or no current one (Unix).
    NoDaemon,
    /// Every target stream's queue was full or closing.
    NotQueued,
    /// A command that is only sent where the daemon's identity is proven
    /// (see [`DaemonCommands::send_leftover_delete`]), on a transport where
    /// it is not.
    NotOnThisTransport,
}

impl std::fmt::Display for SendError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::NotAllowed => "not a rule command; refused",
            Self::InvalidRuleName => {
                "a rule name could leave the daemon's rules directory; refused"
            }
            Self::ReservedName => {
                "a rule name reserved for blocklists or Snitchwatch's built-in rules; refused"
            }
            Self::RefusedOperator => "a rule condition the bridge won't send; refused",
            Self::NoDaemon => "no daemon connected",
            Self::NotQueued => "no daemon stream could queue the command",
            Self::NotOnThisTransport => {
                "this command isn't sent over the legacy per-user connection; refused"
            }
        })
    }
}

impl std::error::Error for SendError {}

/// Why a command did not get an `OK` from the daemon.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CommandError {
    /// The daemon replied `ERROR`; its reason text.
    Rejected(String),
    Timeout,
    StreamClosed,
}

/// Proof that a HELLO just made `stream` current, valid only while this
/// module's lock is held: it borrows the locked state, so it cannot outlive
/// the lock or be built anywhere else. [`RulesSync::commit`] requires one.
///
/// ```compile_fail
/// // Only `DaemonCommands::on_reply` can say a stream is current. (`conn`
/// // is a `ConnKey`: `None` here means "no connection info".)
/// let _ = snitchwatch_bridge::daemon_commands::BecameCurrent {
///     stream: 1,
///     conn: None,
///     _locked: std::marker::PhantomData,
/// };
/// ```
pub struct BecameCurrent<'locked> {
    stream: StreamId,
    conn: ConnKey,
    instance: Option<Instance>,
    _locked: PhantomData<&'locked Inner>,
}

impl<'locked> BecameCurrent<'locked> {
    fn new(locked: &'locked Inner, stream: StreamId) -> Self {
        let open = &locked.streams[&stream];
        Self {
            stream,
            conn: open.conn,
            instance: open.instance,
            _locked: PhantomData,
        }
    }

    pub fn stream(&self) -> StreamId {
        self.stream
    }

    pub fn conn(&self) -> ConnKey {
        self.conn
    }

    pub(crate) fn instance(&self) -> Option<Instance> {
        self.instance
    }
}

type Outcome = Result<(), CommandError>;

struct OpenStream {
    conn: ConnKey,
    instance: Option<Instance>,
    hello: Option<u64>,
    tx: mpsc::Sender<Notification>,
}

struct Waiter {
    /// Unix mode: the stream the command went to. `None` in TCP mode, where
    /// the command went to every stream.
    stream: Option<StreamId>,
    command: Notification,
    tx: oneshot::Sender<Outcome>,
    /// What the command's log lines are joined by (O04-1).
    corr: Corr,
    sent_at: Instant,
}

struct LateCommand {
    stream: Option<StreamId>,
    command: Notification,
    timed_out_at: Instant,
}

/// Which streams a command is sent to.
#[derive(Clone, Copy)]
enum Delivery {
    /// What the transport does for every command (see the module doc).
    Usual,
    /// Only the stream whose rule snapshot the cache holds: Unix only.
    CommittedStream,
}

/// What a guarded curated change may find under its name in the snapshot
/// that authorized it.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Guard {
    /// Nothing: an install.
    Absent,
    /// The same rule apart from `enabled`, turned to this.
    Toggle(bool),
    /// The entry's own unedited copy, replaced at its account's new uid
    /// (#120 36/41).
    Replace,
    /// A rule listed under the name: a delete decided from that list
    /// (#113's orphans).
    Present,
}

struct Inner {
    transport: DaemonTransport,
    next_stream: StreamId,
    next_hello: u64,
    /// Starts at 1: id 0 is the daemon's HELLO.
    next_id: u64,
    streams: HashMap<StreamId, OpenStream>,
    current: Option<StreamId>,
    /// The stream whose snapshot the rules cache holds. Always `None` or
    /// `current`.
    committed_by: Option<StreamId>,
    waiters: HashMap<u64, Waiter>,
    late: HashMap<u64, LateCommand>,
    support_counts: CommandWindow,
    support_ping: Option<(Instant, Option<Statistics>)>,
}

/// Shared handle; clones see the same streams and waiters.
#[derive(Clone)]
pub struct DaemonCommands {
    inner: Arc<StdMutex<Inner>>,
    ready: Arc<watch::Sender<u64>>,
    rules: RulesSync,
    /// The one list directory root a [`BlocklistCommand`] may point at, set
    /// once by the blocklist sink; until then none is sent.
    blocklist_root: Arc<std::sync::OnceLock<std::path::PathBuf>>,
    /// The version rules are checked against (`version_gate`).
    daemon_version: crate::daemon_config::SharedDaemonVersion,
}

/// Keeps a stream registered; dropping it closes the stream (also on a
/// panic in the reply loop, so no ghost stream keeps TCP waiters pending).
pub struct StreamRegistration {
    id: StreamId,
    commands: DaemonCommands,
}

/// A sent command's reply. Dropping it forgets the waiter.
pub struct PendingReply {
    id: u64,
    rx: oneshot::Receiver<Outcome>,
    inner: Arc<StdMutex<Inner>>,
}

/// The checks every command passes before it is queued anywhere.
fn check_sendable(notification: &Notification) -> Result<(), SendError> {
    if !ALLOWED_ACTIONS
        .iter()
        .any(|action| *action as i32 == notification.r#type)
    {
        warn!(
            action = notification.r#type,
            "refusing to send a non-rule command to the daemon"
        );
        return Err(SendError::NotAllowed);
    }
    // The root daemon turns the name into a file path.
    if let Some(error) = notification
        .rules
        .iter()
        .find_map(|rule| crate::rule_name::validate_rule_name(&rule.name).err())
    {
        warn!(%error, "refusing to send a rule command with an unsafe rule name");
        return Err(SendError::InvalidRuleName);
    }
    Ok(())
}

/// The streams `delivery` sends to, or why there are none.
fn targets(inner: &Inner, delivery: Delivery) -> Result<Vec<StreamId>, SendError> {
    let trusted = inner.transport.peer_is_trusted_daemon();
    let targets: Vec<StreamId> = match (trusted, delivery) {
        (false, Delivery::Usual) => inner.streams.keys().copied().collect(),
        (true, Delivery::Usual) => inner.current.into_iter().collect(),
        (false, Delivery::CommittedStream) => return Err(SendError::NotOnThisTransport),
        (true, Delivery::CommittedStream) => inner.committed_by.into_iter().collect(),
    };
    if targets.is_empty() {
        return Err(SendError::NoDaemon);
    }
    Ok(targets)
}

/// Queue `notification` (already given `id`) on each of `targets`; returns
/// how many took it. A stream whose queue is full drops its copy.
fn queue_on(inner: &Inner, targets: &[StreamId], id: u64, notification: &Notification) -> usize {
    let mut queued = 0;
    for &target in targets {
        match inner.streams[&target].tx.try_send(notification.clone()) {
            Ok(()) => queued += 1,
            Err(mpsc::error::TrySendError::Full(_)) => {
                warn!(
                    stream = target,
                    id, "daemon stream queue full; command dropped for it"
                )
            }
            Err(mpsc::error::TrySendError::Closed(_)) => {}
        }
    }
    queued
}

fn lock(inner: &StdMutex<Inner>) -> MutexGuard<'_, Inner> {
    inner.lock().unwrap_or_else(|e| e.into_inner())
}

impl DaemonCommands {
    pub fn new(transport: DaemonTransport, rules: RulesSync) -> Self {
        Self {
            inner: Arc::new(StdMutex::new(Inner {
                transport,
                next_stream: 1,
                next_hello: 1,
                next_id: 1,
                streams: HashMap::new(),
                current: None,
                committed_by: None,
                waiters: HashMap::new(),
                late: HashMap::new(),
                support_counts: CommandWindow::default(),
                support_ping: None,
            })),
            ready: Arc::new(watch::channel(0).0),
            rules,
            blocklist_root: Arc::default(),
            daemon_version: Default::default(),
        }
    }

    /// Generation bumped by every HELLO, after its snapshot (if any) is
    /// committed. Wait with a level check (`wait_for(|g| *g >= n)`), not
    /// `changed()`, which misses a HELLO handled before the receiver was
    /// taken.
    pub fn stream_ready(&self) -> watch::Receiver<u64> {
        self.ready.subscribe()
    }

    pub(crate) fn support_snapshot(&self) -> (CommandCounts, Option<Statistics>, Option<u64>) {
        let mut inner = lock(&self.inner);
        let (statistics, age) = inner.support_ping.map_or((None, None), |(at, statistics)| {
            (statistics, Some(u64::try_from(at.elapsed().as_millis()).unwrap_or(u64::MAX)))
        });
        (inner.support_counts.counts(), statistics, age)
    }

    /// How the daemon reaches this bridge.
    pub fn transport(&self) -> DaemonTransport {
        lock(&self.inner).transport
    }

    /// Coalesce the `SetRules` broadcasts of confirmed commands until the
    /// hold drops (a rule import, P2.7); see [`RulesSync::hold_publishes`].
    pub fn hold_rule_publishes(&self) -> crate::cache::rules::PublishHold {
        self.rules.hold_publishes()
    }

    /// Commands the daemon may yet answer in a way that changes the rules
    /// cache: those still waiting, and those that timed out within
    /// [`LATE_REPLY_GRACE`], whose `OK` is still applied. The rules-count
    /// hint reads nothing from the daemon while any exist. Takes only this
    /// lock, which the caller must not hold the rules cache lock across
    /// (`on_reply` nests the other way).
    pub fn in_flight(&self) -> usize {
        let inner = lock(&self.inner);
        let late = inner
            .late
            .values()
            .filter(|late| late.timed_out_at.elapsed() <= LATE_REPLY_GRACE)
            .count();
        inner.waiters.len() + late
    }

    /// Register a newly opened `Notifications` stream. The receiver yields
    /// the commands addressed to it and ends when the stream is closed.
    pub fn open_stream(&self, conn: ConnKey) -> (StreamRegistration, mpsc::Receiver<Notification>) {
        self.open_stream_with_instance(conn, None)
    }

    pub(crate) fn open_stream_with_instance(
        &self,
        conn: ConnKey,
        instance: Option<Instance>,
    ) -> (StreamRegistration, mpsc::Receiver<Notification>) {
        let (tx, rx) = mpsc::channel(STREAM_QUEUE_CAPACITY);
        let mut inner = lock(&self.inner);
        let id = inner.next_stream;
        inner.next_stream += 1;
        inner.streams.insert(
            id,
            OpenStream {
                conn,
                instance,
                hello: None,
                tx,
            },
        );
        let registration = StreamRegistration {
            id,
            commands: self.clone(),
        };
        (registration, rx)
    }

    /// Run a short operation while the current daemon instance cannot change.
    pub(crate) fn with_current_instance(&self, f: impl FnOnce(Option<Instance>) -> bool) -> bool {
        let inner = lock(&self.inner);
        f(inner
            .current
            .and_then(|stream| inner.streams[&stream].instance))
    }

    /// Apply a tagged refresh to the currently committed daemon stream.
    pub(crate) fn refresh_rules(
        &self,
        peer: ConnKey,
        rules: Vec<Rule>,
        receipt: Receipt,
        instance: Instance,
    ) -> bool {
        let inner = lock(&self.inner);
        let Some(stream) = inner.current else {
            return false;
        };
        let open = &inner.streams[&stream];
        if !inner.transport.peer_is_trusted_daemon()
            || inner.committed_by != Some(stream)
            || open.conn != peer
            || open.instance != Some(instance)
        {
            return false;
        }
        self.rules
            .refresh(&BecameCurrent::new(&inner, stream), rules, receipt)
    }

    /// Handle one inbound reply on `stream`. Returns whether it was a HELLO
    /// that made `stream` current.
    pub fn on_reply(&self, stream: StreamId, reply: &NotificationReply) -> bool {
        let mut inner = lock(&self.inner);
        if reply.id == 0 {
            return self.hello(&mut inner, stream);
        }
        if inner.current != Some(stream) {
            // A stale stream after a redial, or another local process.
            warn!(
                stream,
                id = reply.id,
                "ignoring a reply from a non-current daemon stream"
            );
            return false;
        }
        let ok = reply.code == NotificationReplyCode::Ok as i32;
        if let Some(waiter) = inner.waiters.get(&reply.id) {
            if waiter.stream.is_some_and(|sent_to| sent_to != stream) {
                warn!(
                    stream,
                    id = reply.id,
                    "ignoring a reply from a stream the command was not sent to"
                );
                return false;
            }
            let waiter = inner.waiters.remove(&reply.id).expect("checked above");
            if !ok {
                inner.support_counts.record(Command::Refused);
            }
            info!(
                ring = true,
                corr = waiter.corr.as_str(),
                conn = waiter.corr.conn(),
                notif = reply.id,
                ok,
                elapsedMs = waiter.sent_at.elapsed().as_millis() as u64,
                "daemon reply"
            );
            if ok {
                self.rules.apply_confirmed(&waiter.command);
            } else {
                self.rules.apply_refused(&waiter.command);
            }
            let outcome = if ok {
                Ok(())
            } else {
                Err(CommandError::Rejected(reply.data.clone()))
            };
            let _ = waiter.tx.send(outcome);
        } else if let Some(late) = inner.late.remove(&reply.id) {
            let in_time = late.timed_out_at.elapsed() <= LATE_REPLY_GRACE;
            let right_stream = late.stream.is_none_or(|sent_to| sent_to == stream);
            if ok && in_time && right_stream {
                warn!(
                    ring = true,
                    notif = reply.id,
                    "applying a daemon OK that arrived after its timeout"
                );
                self.rules.apply_confirmed(&late.command);
            } else if in_time && right_stream {
                warn!(
                    ring = true,
                    notif = reply.id,
                    "applying a daemon ERROR that arrived after its timeout"
                );
                self.rules.apply_refused(&late.command);
            } else {
                warn!(ring = true, notif = reply.id, ok, "ignoring a late daemon reply");
            }
        } else {
            warn!(ring = true, notif = reply.id, "ignoring a reply for an unknown command");
        }
        false
    }

    fn hello(&self, inner: &mut Inner, stream: StreamId) -> bool {
        let sequence = inner.next_hello;
        let Some(open) = inner.streams.get_mut(&stream) else {
            return false;
        };
        open.hello = Some(sequence);
        inner.next_hello += 1;
        if inner.current != Some(stream) {
            inner.support_ping = None;
        }
        inner.current = Some(stream);
        let committed = self.rules.commit(&BecameCurrent::new(inner, stream));
        if committed != Adopted::Nothing {
            inner.committed_by = Some(stream);
        } else if inner.committed_by.is_some_and(|by| by != stream) {
            self.rules.withdraw();
            inner.committed_by = None;
        }
        self.ready.send_modify(|generation| *generation += 1);
        info!(stream, ?committed, "daemon stream said HELLO; now current");
        true
    }

    /// Send a command, replacing its id with the next one. See the module
    /// doc for which streams receive it.
    ///
    /// Defense in depth for every path that builds a command (the GUI's go
    /// through `rule_wire::rule_from_wire` first): a `CHANGE_RULE`'s
    /// operator must pass [`crate::rule_policy::validate_operator_in`] for
    /// the connected daemon's version, and no
    /// rule may carry a reserved name (a blocklist one, a curated default's,
    /// or a packaged rule's). The bridge's own blocklist rules take
    /// [`send_blocklist`](Self::send_blocklist) and its curated defaults
    /// [`send_curated`](Self::send_curated) instead; packaged rules are
    /// never sent.
    ///
    /// `corr` joins this command's log lines to the request that caused it;
    /// a command the bridge starts itself passes [`Corr::internal`].
    pub fn send(
        &self,
        notification: Notification,
        corr: &Corr,
    ) -> Result<PendingReply, SendError> {
        if notification
            .rules
            .iter()
            .any(|rule| crate::rule_name::is_reserved_name(&rule.name))
        {
            warn!("refusing to send a rule command under a reserved rule name");
            return Err(SendError::ReservedName);
        }
        if self.refuses_conditions(&notification) {
            warn!("refusing to send a rule whose condition the bridge won't send");
            return Err(SendError::RefusedOperator);
        }
        self.dispatch(notification, corr)
    }

    /// The checks every command passes, then delivery to every stream the
    /// transport sends to.
    fn dispatch(&self, notification: Notification, corr: &Corr) -> Result<PendingReply, SendError> {
        self.dispatch_via(notification, Delivery::Usual, corr)
    }

    /// [`dispatch`](Self::dispatch) with the streams to send to chosen.
    fn dispatch_via(
        &self,
        notification: Notification,
        delivery: Delivery,
        corr: &Corr,
    ) -> Result<PendingReply, SendError> {
        self.dispatch_via_checked(notification, delivery, None, corr)
    }

    fn dispatch_via_checked(
        &self,
        mut notification: Notification,
        delivery: Delivery,
        curated: Option<(u64, Guard)>,
        corr: &Corr,
    ) -> Result<PendingReply, SendError> {
        check_sendable(&notification)?;
        let mut inner = lock(&self.inner);
        let mut targets = targets(&inner, delivery)?;
        // The committed stream may own only an over-limit count, no list: a
        // leftover delete needs the list it was decided from (PR #106 N3).
        if matches!(delivery, Delivery::CommittedStream) && !self.rules.has_list() {
            return Err(SendError::NoDaemon);
        }
        // HELLO, daemon replies and this admission share inner -> cache
        // lock order. Keep both through queue_on, preventing a new stream
        // or edited snapshot from receiving a previously planned install.
        let cache = self.rules.cache();
        let guarded_cache = curated.map(|_| cache.lock().unwrap_or_else(|e| e.into_inner()));
        if let Some((generation, reenable)) = curated {
            if *self.ready.borrow() != generation || inner.current != inner.committed_by {
                return Err(SendError::NoDaemon);
            }
            // Existing in-process test/development TCP transport remains
            // usable, but guarded broad work goes only to the one stream
            // whose current snapshot authorized it, never every TCP peer.
            targets = inner.committed_by.into_iter().collect();
            if targets.is_empty() {
                return Err(SendError::NoDaemon);
            }
            let cache = guarded_cache.as_ref().expect("guarded curated cache");
            let [rule] = notification.rules.as_slice() else {
                return Err(SendError::RefusedOperator);
            };
            let rules = cache.rules().ok_or(SendError::NoDaemon)?;
            if cache.left_out().contains_key(&rule.name) || cache.files_left().contains(&rule.name)
            {
                return Err(SendError::ReservedName);
            }
            let current = rules.get(&rule.name);
            let valid = match reenable {
                Guard::Toggle(enabled) => current.is_some_and(|current| {
                    (!enabled || !current.enabled)
                        && crate::curated::canonical::canonical(current)
                            == crate::curated::canonical::canonical(rule)
                }),
                Guard::Absent => current.is_none(),
                Guard::Present => current.is_some(),
                // Never turned on by the replace: a turn-off may have come
                // in since the caller looked (security review L1).
                Guard::Replace => current.is_some_and(|current| {
                    (current.enabled || !rule.enabled)
                        && crate::curated::entry_for_rule_name(&rule.name).is_some_and(|entry| {
                            crate::curated::canonical::is_unedited(Some(entry), None, current)
                        })
                }),
            };
            if !valid {
                return Err(SendError::ReservedName);
            }
        }
        let id = inner.next_id;
        inner.next_id += 1;
        notification.id = id;
        if queue_on(&inner, &targets, id, &notification) == 0 {
            return Err(SendError::NotQueued);
        }
        inner.support_counts.record(Command::Sent);
        // Explicit fields, never `Span::current()`: the one line that joins a
        // request's corr to the id the daemon logs. Only static text and
        // numbers: no rule name, path or host (O04-1).
        info!(
            ring = true,
            corr = corr.as_str(),
            conn = corr.conn(),
            notif = id,
            kind = Action::try_from(notification.r#type).ok().ring_str(),
            "daemon command sent"
        );
        let (tx, rx) = oneshot::channel();
        let stream = if curated.is_some() {
            inner.committed_by
        } else {
            if inner.transport.peer_is_trusted_daemon() {
                inner.current
            } else {
                None
            }
        };
        inner.waiters.insert(
            id,
            Waiter {
                stream,
                command: notification,
                tx,
                corr: corr.clone(),
                sent_at: Instant::now(),
            },
        );
        Ok(PendingReply {
            id,
            rx,
            inner: self.inner.clone(),
        })
    }

    /// On the Unix socket, the stream that is current now can restore its
    /// own previously adopted snapshot (`RulesSync::readopt`, PR #106 N1).
    /// Never on TCP, where the stream a
    /// list falls back to may be another local process's: its list is
    /// withdrawn as before.
    fn readopt_for_current(&self, inner: &Inner) -> Option<StreamId> {
        if !inner.transport.peer_is_trusted_daemon() {
            return None;
        }
        let next = inner.current?;
        let adopted = self.rules.readopt(&BecameCurrent::new(inner, next));
        (adopted != Adopted::Nothing).then_some(next)
    }

    fn close_stream(&self, stream: StreamId) {
        let mut inner = lock(&self.inner);
        if inner.streams.remove(&stream).is_none() {
            return;
        }
        if inner.current == Some(stream) {
            inner.support_ping = None;
            // Fall back to the newest still-open stream that said HELLO.
            inner.current = inner
                .streams
                .iter()
                .filter_map(|(id, open)| open.hello.map(|hello| (hello, *id)))
                .max()
                .map(|(_, id)| id);
            self.forget_version_without_current(&inner);
        }
        if inner.committed_by == Some(stream) {
            inner.committed_by = self.readopt_for_current(&inner);
            if inner.committed_by.is_none() {
                self.rules.withdraw();
            }
        }
        let failed: Vec<u64> = if inner.transport.peer_is_trusted_daemon() {
            inner
                .waiters
                .iter()
                .filter(|(_, waiter)| waiter.stream == Some(stream))
                .map(|(id, _)| *id)
                .collect()
        } else if inner.streams.is_empty() {
            inner.waiters.keys().copied().collect()
        } else {
            Vec::new()
        };
        for id in failed {
            if let Some(waiter) = inner.waiters.remove(&id) {
                let _ = waiter.tx.send(Err(CommandError::StreamClosed));
            }
        }
        info!(stream, current = ?inner.current, "daemon stream closed");
    }
}

impl StreamRegistration {
    pub fn id(&self) -> StreamId {
        self.id
    }
}

impl Drop for StreamRegistration {
    fn drop(&mut self) {
        self.commands.close_stream(self.id);
    }
}

impl PendingReply {
    /// The id the daemon will echo back.
    pub fn id(&self) -> u64 {
        self.id
    }

    /// On `Timeout`, the command is kept for [`LATE_REPLY_GRACE`] so a late
    /// `OK` still reaches the rules cache.
    pub async fn wait(mut self, timeout: Duration) -> Result<(), CommandError> {
        match tokio::time::timeout(timeout, &mut self.rx).await {
            Ok(Ok(outcome)) => outcome,
            // The waiter was dropped without an answer.
            Ok(Err(_)) => Err(CommandError::StreamClosed),
            Err(_) => {
                let mut inner = lock(&self.inner);
                if let Some(waiter) = inner.waiters.remove(&self.id) {
                    inner.support_counts.record(Command::TimedOut);
                    let now = Instant::now();
                    inner
                        .late
                        .retain(|_, late| now - late.timed_out_at <= LATE_REPLY_GRACE);
                    inner.late.insert(
                        self.id,
                        LateCommand {
                            stream: waiter.stream,
                            command: waiter.command,
                            timed_out_at: now,
                        },
                    );
                }
                Err(CommandError::Timeout)
            }
        }
    }
}

/// Forgets the waiter outright, not into `late` like a timeout: a later
/// answer is ignored, and the command stops counting as in flight (#120
/// item 33, pinned by `a_cancelled_wait_forgets_the_command`). Every holder
/// awaits [`PendingReply::wait`] to the end in a task of its own (rule
/// commands, rename and edit steps, `settle_rule_command`, the curated pass,
/// the profiles enforcer, the blocklist sink and leftover removal); only
/// shutdown aborts them, and the cache goes with it. A holder that may be
/// cancelled mid-wait (a `select!` arm, an aborted task) needs this to move
/// the waiter to `late` first.
impl Drop for PendingReply {
    fn drop(&mut self) {
        lock(&self.inner).waiters.remove(&self.id);
    }
}

#[path = "daemon_commands/blocklist_command.rs"]
mod blocklist_command;
pub use blocklist_command::BlocklistCommand;
mod curated_command;
pub use curated_command::CuratedCommand;

#[path = "daemon_commands/profile_command.rs"]
mod profile_command;
pub use profile_command::ProfileCommand;

mod version_gate;

#[cfg(test)]
#[path = "daemon_commands/tests.rs"]
mod tests;

#[cfg(test)]
#[path = "daemon_commands/send_policy_tests.rs"]
mod send_policy_tests;

#[cfg(test)]
#[path = "daemon_commands/refusal_tests.rs"]
mod refusal_tests;

#[cfg(test)]
#[path = "daemon_commands/in_flight_tests.rs"]
mod in_flight_tests;
