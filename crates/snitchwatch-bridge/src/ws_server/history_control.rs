//! Private history requests from authenticated GUI sockets only.

use tokio::sync::mpsc;

use crate::history::control::Refused;
use crate::history::control_preview::PreviewSession;
use crate::history::control_preview::PreviewSessionGuard;
use crate::history::control_preview::TokenId;
use crate::ws_messages::{ClientMessage, HistoryControlOutcome as Outcome, HistoryControlToken};
use crate::ws_messages::{ReplyTo, ServerMessage};

const QUEUE: usize = 8;

#[derive(Clone)]
pub(super) struct Service {
    gate: crate::history::control::ControlGate,
    jobs: mpsc::Sender<Job>,
}

impl Service {
    pub(super) fn channel(
        gate: crate::history::control::ControlGate,
    ) -> (Self, mpsc::Receiver<Job>) {
        let (jobs, pending) = mpsc::channel(QUEUE);
        (Self { gate, jobs }, pending)
    }

    pub(super) fn connect(self) -> Option<Connection> {
        if self.jobs.is_closed() {
            return None;
        }
        Some(Connection {
            owner: self.gate.open_preview_session(),
            jobs: self.jobs,
        })
    }
}

pub(super) struct Connection {
    owner: PreviewSessionGuard,
    jobs: mpsc::Sender<Job>,
}

pub(super) struct Request {
    request_id: String,
    command: Command,
}

enum Command {
    Preview,
    Clear(HistoryControlToken),
    Delete(HistoryControlToken),
}

impl Request {
    pub(super) fn from_client(message: &ClientMessage) -> Option<Self> {
        let (request_id, command) = match message {
            ClientMessage::HistoryPreview { request_id } => (request_id, Command::Preview),
            ClientMessage::HistoryClear { request_id, token } => {
                (request_id, Command::Clear(*token))
            }
            ClientMessage::HistoryDelete { request_id, token } => {
                (request_id, Command::Delete(*token))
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
    pub(super) fn submit(self, connection: Option<&Connection>, reply: &ReplyTo) -> bool {
        let Some(reply) = reply.try_reserve_slot() else {
            return false;
        };
        let Some(connection) = connection else {
            respond(reply, self.request_id, Outcome::Unavailable);
            return true;
        };
        let job = Job {
            request: self,
            owner: connection.owner.handle(),
            reply,
        };
        match connection.jobs.try_send(job) {
            Ok(()) => {}
            Err(mpsc::error::TrySendError::Full(job)) => {
                respond(job.reply, job.request.request_id, Outcome::Busy);
            }
            Err(mpsc::error::TrySendError::Closed(job)) => {
                respond(job.reply, job.request.request_id, Outcome::Unavailable);
            }
        }
        true
    }
}

pub(super) struct Job {
    request: Request,
    owner: PreviewSession,
    reply: mpsc::OwnedPermit<ServerMessage>,
}

pub(super) async fn work(pending: Option<mpsc::Receiver<Job>>) {
    let Some(mut pending) = pending else {
        std::future::pending::<()>().await;
        return;
    };
    while let Some(Job {
        request,
        owner,
        reply,
    }) = pending.recv().await
    {
        // The guard stays on the socket. A queued job cannot revive it.
        let is_preview = matches!(request.command, Command::Preview);
        let outcome = tokio::task::spawn_blocking(move || run(request.command, &owner)).await;
        let outcome = outcome.unwrap_or_else(|error| {
            tracing::error!(is_panic = error.is_panic(), "history worker did not finish");
            if is_preview {
                Outcome::Unavailable
            } else {
                Outcome::OutcomeUnknown
            }
        });
        respond(reply, request.request_id, outcome);
    }
}

fn respond(reply: mpsc::OwnedPermit<ServerMessage>, request_id: String, outcome: Outcome) {
    reply.send(ServerMessage::HistoryControlResult {
        request_id,
        outcome,
    });
}

fn run(command: Command, owner: &PreviewSession) -> Outcome {
    let result = match command {
        Command::Preview => owner.preview().map(|preview| Outcome::Previewed {
            token: HistoryControlToken(preview.token.0),
            count: preview.count,
            from_ms: preview.from_ms,
            to_ms: preview.to_ms,
            approx_bytes: preview.approx_bytes,
            leftover: preview.leftover,
        }),
        Command::Clear(token) => owner.clear(TokenId(token.0)).map(|()| Outcome::Cleared),
        Command::Delete(token) => owner.delete(TokenId(token.0)).map(|()| Outcome::Deleted),
    };
    result.unwrap_or_else(refused)
}

fn refused(error: Refused) -> Outcome {
    match error {
        Refused::InProgress | Refused::ReaderBusy | Refused::Busy => Outcome::Busy,
        Refused::Unavailable(_) => Outcome::Unavailable,
        Refused::StaleToken => Outcome::StaleToken,
        Refused::Changed => Outcome::Changed,
        Refused::TooManyCarried => Outcome::TooManyCarried,
        Refused::Settings(_) | Refused::Files(_) => Outcome::Failed,
        Refused::RollbackFailed { .. } => Outcome::RollbackFailed,
        Refused::Incomplete(_) => Outcome::Incomplete,
        Refused::DataLeft(_) => Outcome::DataLeft,
        Refused::ClearedNotResumed { kept, .. } => Outcome::ClearedNotResumed { kept },
        Refused::ClearedNotDurable(_) => Outcome::ClearedNotDurable,
        Refused::ClearedWithWarnings(_) => Outcome::ClearedWithWarnings,
        Refused::ClearOutcomeUnknown(_) => Outcome::OutcomeUnknown,
    }
}
