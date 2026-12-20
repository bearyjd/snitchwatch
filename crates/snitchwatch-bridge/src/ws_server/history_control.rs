//! Private history requests from authenticated GUI sockets only.

use std::sync::Arc;
use tokio::sync::mpsc;

use crate::cache::rules::SharedRulesCache;
use crate::history::lifecycle::Generation;
use crate::history::reader;
use crate::history::reader_registry::{
    CancelToken, ConnectionReads, RESPONSE_SLOTS, ResponseSlot, ResponseSlots, SEND_DEADLINE,
};
use crate::history::reader_scope;
use crate::ws_messages::{HistoryCursor, HistoryOutcome, QueryCursor};

use crate::history::control::Refused;
use crate::history::control_preview::Preview;
use crate::history::control_preview::PreviewSession;
use crate::history::control_preview::PreviewSessionGuard;
use crate::history::control_preview::TokenId;
use crate::ws_messages::{ClientMessage, HistoryControlOutcome as Outcome, HistoryControlToken};
use crate::ws_messages::{ReplyTo, ServerMessage};

const QUEUE: usize = 8;

#[derive(Clone)]
pub(super) struct Service {
    gate: crate::history::control::ControlGate,
    rules: Option<SharedRulesCache>,
    jobs: mpsc::Sender<Job>,
    slots: ResponseSlots<String>,
}

impl Service {
    pub(super) fn channel(
        gate: crate::history::control::ControlGate,
        rules: Option<SharedRulesCache>,
    ) -> (Self, mpsc::Receiver<Job>) {
        let (jobs, pending) = mpsc::channel(QUEUE);
        (
            Self {
                gate,
                rules,
                jobs,
                slots: ResponseSlots::with_deadline(RESPONSE_SLOTS, SEND_DEADLINE),
            },
            pending,
        )
    }

    pub(super) fn connect(self) -> Option<Connection> {
        if self.jobs.is_closed() {
            return None;
        }
        let (page_tx, page_rx) = mpsc::channel(1);
        Some(Connection {
            owner: self.gate.open_preview_session(),
            rules: self.rules,
            jobs: self.jobs,
            generation: self.gate.generation(),
            reads: Arc::new(self.gate.readers().connection()),
            slots: self.slots,
            page_tx,
            page_rx: Some(page_rx),
        })
    }
}

pub(super) struct Connection {
    owner: PreviewSessionGuard,
    rules: Option<SharedRulesCache>,
    jobs: mpsc::Sender<Job>,
    generation: Arc<Generation>,
    reads: Arc<ConnectionReads>,
    slots: ResponseSlots<String>,
    page_tx: mpsc::Sender<PendingPage>,
    page_rx: Option<mpsc::Receiver<PendingPage>>,
}

impl Connection {
    pub(super) fn generation(&self) -> Arc<Generation> {
        self.generation.clone()
    }

    pub(super) fn take_pages(&mut self) -> Option<mpsc::Receiver<PendingPage>> {
        self.page_rx.take()
    }
}

impl Drop for Connection {
    fn drop(&mut self) {
        self.reads.close();
    }
}

pub(super) struct PendingPage {
    pub(super) request_id: String,
    pub(super) slot: ResponseSlot<String>,
    pub(super) generation: Arc<Generation>,
    pub(super) expected: u64,
    pub(super) cancel: CancelToken,
    pub(super) expires: tokio::time::Instant,
}

pub(super) async fn receive_page(
    pages: &mut Option<mpsc::Receiver<PendingPage>>,
) -> Option<PendingPage> {
    match pages {
        Some(pages) => pages.recv().await,
        None => std::future::pending().await,
    }
}

pub(super) struct Request {
    request_id: String,
    command: Command,
}

enum Command {
    Preview,
    Clear(HistoryControlToken),
    Delete(HistoryControlToken),
    RangePreview(i64, i64),
    RangeDelete(HistoryControlToken),
    RetentionPreview(u16),
    RetentionReduce(HistoryControlToken),
    Api(Api),
}

enum Api {
    Status,
    Read(Read),
    Enable(String),
    Disable,
    Retention(u16, u16),
}

enum Read {
    Page(Box<PageQuery>),
    Evidence(HistoryCursor),
}

/// A `historyQuery`: the filter and range are the client's, unchecked until
/// the reader context gives the clock.
struct PageQuery {
    cursor: Option<QueryCursor>,
    limit: Option<usize>,
    filter: Option<reader_scope::Filter>,
    range: Option<reader_scope::Range>,
}

struct QueryDelivery {
    reads: Arc<ConnectionReads>,
    slot: ResponseSlot<String>,
    generation: Arc<Generation>,
    expected: u64,
    expires: tokio::time::Instant,
    send: mpsc::OwnedPermit<PendingPage>,
}

impl Request {
    pub(super) fn from_client(message: &ClientMessage) -> Option<Self> {
        let (request_id, command) = match message {
            ClientMessage::HistoryStatus { request_id } => (request_id, Command::Api(Api::Status)),
            ClientMessage::HistoryQuery {
                request_id,
                cursor,
                limit,
                filter,
                range,
            } => (
                request_id,
                Command::Api(Api::Read(Read::Page(Box::new(PageQuery {
                    cursor: cursor.clone(),
                    limit: *limit,
                    filter: filter.clone(),
                    range: *range,
                })))),
            ),
            ClientMessage::HistoryEvidence { request_id, event } => {
                (request_id, Command::Api(Api::Read(Read::Evidence(*event))))
            }
            ClientMessage::HistoryEnable {
                request_id,
                consent_text_id,
            } => (
                request_id,
                Command::Api(Api::Enable(consent_text_id.clone())),
            ),
            ClientMessage::HistoryDisable { request_id } => {
                (request_id, Command::Api(Api::Disable))
            }
            ClientMessage::HistoryRetention {
                request_id,
                retention_days,
                budget_mib,
            } => (
                request_id,
                Command::Api(Api::Retention(*retention_days, *budget_mib)),
            ),
            ClientMessage::HistoryPreview { request_id } => (request_id, Command::Preview),
            ClientMessage::HistoryClear { request_id, token } => {
                (request_id, Command::Clear(*token))
            }
            ClientMessage::HistoryDelete { request_id, token } => {
                (request_id, Command::Delete(*token))
            }
            ClientMessage::HistoryRangePreview {
                request_id,
                from_ms,
                to_ms,
            } => (request_id, Command::RangePreview(*from_ms, *to_ms)),
            ClientMessage::HistoryRangeDelete { request_id, token } => {
                (request_id, Command::RangeDelete(*token))
            }
            ClientMessage::HistoryRetentionPreview {
                request_id,
                retention_days,
            } => (request_id, Command::RetentionPreview(*retention_days)),
            ClientMessage::HistoryRetentionReduce { request_id, token } => {
                (request_id, Command::RetentionReduce(*token))
            }
            _ => return None,
        };
        Some(Self {
            request_id: request_id.clone(),
            command,
        })
    }

    /// Returns false if the socket has no room to accept a private answer.
    /// No operation is queued in that case.
    pub(super) fn submit(
        self,
        connection: Option<&Connection>,
        reply: &ReplyTo,
        corr: crate::Corr,
    ) -> bool {
        let Some(reply) = reply.try_reserve_slot() else {
            return false;
        };
        let Some(connection) = connection else {
            reject(reply, self, false);
            return true;
        };
        let query = if matches!(self.command, Command::Api(Api::Read(_))) {
            let Some(query) = connection.start_query() else {
                reject(reply, self, true);
                return true;
            };
            Some(query)
        } else {
            None
        };
        let job = Job {
            corr,
            request: self,
            owner: connection.owner.handle(),
            rules: connection.rules.clone(),
            reply,
            query,
        };
        match connection.jobs.try_send(job) {
            Ok(()) => {}
            Err(mpsc::error::TrySendError::Full(job)) => {
                reject(job.reply, job.request, true);
            }
            Err(mpsc::error::TrySendError::Closed(job)) => {
                reject(job.reply, job.request, false);
            }
        }
        true
    }
}

impl Connection {
    fn start_query(&self) -> Option<QueryDelivery> {
        self.reads.cancel_current();
        let slot = self.slots.acquire()?;
        let send = self.page_tx.clone().try_reserve_owned().ok()?;
        Some(QueryDelivery {
            reads: self.reads.clone(),
            slot,
            generation: self.generation.clone(),
            expected: self.generation.current(),
            expires: tokio::time::Instant::now() + SEND_DEADLINE,
            send,
        })
    }
}

pub(super) struct Job {
    corr: crate::Corr,
    request: Request,
    owner: PreviewSession,
    rules: Option<SharedRulesCache>,
    reply: mpsc::OwnedPermit<ServerMessage>,
    query: Option<QueryDelivery>,
}

pub(super) async fn work(pending: Option<mpsc::Receiver<Job>>) {
    let Some(mut pending) = pending else {
        std::future::pending::<()>().await;
        return;
    };
    while let Some(Job {
        corr,
        request,
        owner,
        rules,
        reply,
        query,
    }) = pending.recv().await
    {
        // The guard stays on the socket. A queued job cannot revive it.
        let read_only = matches!(
            request.command,
            Command::Preview
                | Command::RangePreview(..)
                | Command::RetentionPreview(_)
                | Command::Api(Api::Status | Api::Read(_))
        );
        let api = matches!(request.command, Command::Api(_));
        let request_id = request.request_id.clone();
        let result = tokio::task::spawn_blocking(move || match request.command {
            Command::Api(command) => {
                run_api(&request.request_id, command, &owner, query, rules.as_ref()).map(
                    |outcome| ServerMessage::HistoryResult {
                        request_id: request.request_id,
                        outcome,
                    },
                )
            }
            command => Some(ServerMessage::HistoryControlResult {
                request_id: request.request_id,
                outcome: run_control(command, &owner),
            }),
        })
        .await;
        let message = result.unwrap_or_else(|error| {
            tracing::error!(
                corr = %corr,
                conn = corr.conn(),
                is_panic = error.is_panic(),
                "history worker did not finish"
            );
            Some(if api {
                ServerMessage::HistoryResult {
                    request_id,
                    outcome: if read_only {
                        HistoryOutcome::Unavailable
                    } else {
                        HistoryOutcome::OutcomeUnknown
                    },
                }
            } else {
                ServerMessage::HistoryControlResult {
                    request_id,
                    outcome: if read_only {
                        Outcome::Unavailable
                    } else {
                        Outcome::OutcomeUnknown
                    },
                }
            })
        });
        if let Some(message) = message {
            reply.send(message);
        }
    }
}

fn reject(reply: mpsc::OwnedPermit<ServerMessage>, request: Request, busy: bool) {
    let Request {
        request_id,
        command,
    } = request;
    reply.send(if matches!(command, Command::Api(_)) {
        ServerMessage::HistoryResult {
            request_id,
            outcome: if busy {
                HistoryOutcome::Busy
            } else {
                HistoryOutcome::Unavailable
            },
        }
    } else {
        ServerMessage::HistoryControlResult {
            request_id,
            outcome: if busy {
                Outcome::Busy
            } else {
                Outcome::Unavailable
            },
        }
    });
}

fn run_control(command: Command, owner: &PreviewSession) -> Outcome {
    let result = match command {
        Command::Preview => owner.preview().map(previewed),
        Command::RangePreview(from, to) => owner.preview_range(from, to).map(previewed),
        Command::RetentionPreview(days) => owner.preview_retention(days).map(previewed),
        Command::Clear(token) => owner.clear(TokenId(token.0)).map(|()| Outcome::Cleared),
        Command::Delete(token) => owner.delete(TokenId(token.0)).map(|()| Outcome::Deleted),
        Command::RangeDelete(token) => owner
            .delete_range(TokenId(token.0))
            .map(|events| Outcome::Removed { events }),
        Command::RetentionReduce(token) => owner
            .reduce_retention(TokenId(token.0))
            .map(|events| Outcome::Removed { events }),
        Command::Api(_) => unreachable!("handled separately"),
    };
    result.unwrap_or_else(refused)
}

fn previewed(preview: Preview) -> Outcome {
    Outcome::Previewed {
        token: HistoryControlToken(preview.token.0),
        count: preview.count,
        from_ms: preview.from_ms,
        to_ms: preview.to_ms,
        approx_bytes: preview.approx_bytes,
        leftover: preview.leftover,
    }
}

fn refused(error: Refused) -> Outcome {
    match error {
        Refused::InProgress | Refused::ReaderBusy | Refused::Busy => Outcome::Busy,
        Refused::Unavailable(_) => Outcome::Unavailable,
        Refused::StaleToken => Outcome::StaleToken,
        Refused::Changed => Outcome::Changed,
        Refused::TooManyCarried => Outcome::TooManyCarried,
        Refused::Settings(_) | Refused::Files(_) | Refused::RetentionNeedsEviction => {
            Outcome::Failed
        }
        Refused::RollbackFailed { .. } => Outcome::RollbackFailed,
        Refused::Incomplete(_) => Outcome::Incomplete,
        Refused::DataLeft(_) => Outcome::DataLeft,
        Refused::ClearedNotResumed { kept, .. } => Outcome::ClearedNotResumed { kept },
        Refused::ClearedNotDurable(_) => Outcome::ClearedNotDurable,
        Refused::ClearedWithWarnings(_) => Outcome::ClearedWithWarnings,
        Refused::ClearOutcomeUnknown(_) => Outcome::OutcomeUnknown,
        Refused::PartiallyRemoved { events, .. } => Outcome::PartiallyRemoved { events },
        Refused::RemovedNotResumed { events, .. } => Outcome::RemovedNotResumed { events },
    }
}

fn run_api(
    request_id: &str,
    command: Api,
    owner: &PreviewSession,
    query: Option<QueryDelivery>,
    rules: Option<&SharedRulesCache>,
) -> Option<HistoryOutcome> {
    let gate = match owner.wire_gate() {
        Ok(gate) => gate,
        Err(_) => return Some(HistoryOutcome::Cancelled),
    };
    let result = match command {
        Api::Status => {
            return Some(HistoryOutcome::Status {
                status: gate.wire_status(),
            });
        }
        Api::Read(read) => {
            let Some(query) = query else {
                return Some(HistoryOutcome::Busy);
            };
            return run_read(request_id, owner, read, query, rules);
        }
        Api::Enable(text_id) => gate.enable(crate::history::Consent {
            text_id,
            accepted_ms: crate::history::control_wire::now_ms(),
        }),
        Api::Disable => gate.disable(),
        Api::Retention(days, budget) => gate.update_retention(days, budget),
    };
    Some(match result {
        Ok(()) => HistoryOutcome::Updated {
            status: gate.wire_status(),
        },
        Err(Refused::Busy | Refused::InProgress | Refused::ReaderBusy) => HistoryOutcome::Busy,
        Err(Refused::Unavailable(_)) => HistoryOutcome::Unavailable,
        Err(Refused::RetentionNeedsEviction) => HistoryOutcome::RetentionNeedsEviction,
        Err(_) => HistoryOutcome::Failed,
    })
}

fn run_read(
    request_id: &str,
    owner: &PreviewSession,
    read: Read,
    query: QueryDelivery,
    rules: Option<&SharedRulesCache>,
) -> Option<HistoryOutcome> {
    let QueryDelivery {
        reads,
        slot,
        generation,
        expected,
        expires,
        send,
    } = query;
    if slot.overdue() {
        return Some(HistoryOutcome::Cancelled);
    }
    if generation.current() != expected {
        return Some(HistoryOutcome::Superseded);
    }
    let Ok(ticket) = reads.begin() else {
        return Some(HistoryOutcome::Busy);
    };
    let pending = PendingPage {
        request_id: request_id.to_owned(),
        slot,
        generation,
        expected,
        cancel: ticket.cancel_token(),
        expires,
    };
    let outcome = owner.with_reader_context(&pending.cancel, |ctx| match read {
        Read::Page(query) => {
            let PageQuery {
                cursor,
                limit,
                filter,
                range,
            } = *query;
            let (cursor, carried) = cursor.map_or((None, None), |c| {
                let (cursor, digest) = c.into_parts();
                (Some(cursor), digest)
            });
            let request = reader::Request {
                cursor,
                limit: limit.unwrap_or(100),
            };
            // No filter, range or digest: the read is today's, untouched.
            let scope = if filter.is_none() && range.is_none() && carried.is_none() {
                None
            } else {
                match reader_scope::ReadScope::new(
                    filter.unwrap_or_default(),
                    range,
                    carried,
                    ctx.now_ms,
                ) {
                    Ok(scope) => Some(scope),
                    Err(reader_scope::Refused) => return Err(HistoryOutcome::InvalidRequest),
                }
            };
            let digest = scope.as_ref().and_then(reader_scope::ReadScope::digest);
            let outcome = match scope {
                Some(scope) => reader_scope::read_page_filtered(&request, scope, ctx),
                None => reader::read_page(&request, ctx),
            };
            match outcome {
                reader::Outcome::Page(page) => {
                    crate::ws_messages::history_wire::page_value(*page, digest)
                        .map(|page| HistoryOutcome::Page { page })
                        .map_err(|_| HistoryOutcome::Unavailable)
                }
                other => Err(read_failure(other)),
            }
        }
        Read::Evidence(event) => reader::read_evidence(event.into(), ctx, rules)
            .map_err(read_failure)
            .and_then(|evidence| {
                serde_json::to_value(evidence)
                    .map(|evidence| HistoryOutcome::Evidence {
                        generation: event.generation,
                        evidence,
                    })
                    .map_err(|_| HistoryOutcome::Unavailable)
            }),
    });
    drop(ticket);
    let outcome = match outcome {
        Ok(Ok(outcome)) => outcome,
        Ok(Err(refusal)) => return Some(refusal),
        Err(_) => return Some(HistoryOutcome::Unavailable),
    };
    if pending.generation.current() != pending.expected {
        return Some(HistoryOutcome::Superseded);
    }
    let Ok(wire) = serde_json::to_string(&ServerMessage::HistoryResult {
        request_id: request_id.to_owned(),
        outcome,
    }) else {
        return Some(HistoryOutcome::Unavailable);
    };
    if wire.len() > reader::Limits::default().page_bytes + 512 {
        return Some(HistoryOutcome::OversizedEvent);
    }
    if pending.cancel.is_cancelled() || pending.slot.overdue() || pending.slot.fill(wire).is_err() {
        return Some(HistoryOutcome::Cancelled);
    }
    send.send(pending);
    None
}

fn read_failure(outcome: reader::Outcome) -> HistoryOutcome {
    use reader::{Outcome, UnavailKind};
    match outcome {
        Outcome::StaleGeneration => HistoryOutcome::StaleGeneration,
        Outcome::Superseded => HistoryOutcome::Superseded,
        Outcome::Cancelled => HistoryOutcome::Cancelled,
        Outcome::InvalidRequest => HistoryOutcome::InvalidRequest,
        Outcome::Unavailable(unavailable) => match unavailable.kind {
            UnavailKind::Off => HistoryOutcome::Off,
            UnavailKind::TooExpensive => HistoryOutcome::TooExpensive,
            UnavailKind::OversizedEvent => HistoryOutcome::OversizedEvent,
            UnavailKind::Other | UnavailKind::LimitsTooSmall => HistoryOutcome::Unavailable,
        },
        Outcome::Page(_) => HistoryOutcome::Unavailable,
    }
}
