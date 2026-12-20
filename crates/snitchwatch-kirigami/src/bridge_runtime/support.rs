//! Private one-request delivery, scoped to the authenticated WebSocket.
use std::sync::{atomic::AtomicU64, Arc, Mutex};
use std::time::Duration;

use snitchwatch_bridge::{
    auth::Token,
    bridge_capabilities::SUPPORT_BUNDLE_V1,
    ws_messages::{ClientMessage, SupportBundleOutcome},
};
use tokio::sync::oneshot;

use super::{BridgeHandles, ConnectionState, QueuedClientMessage};
use crate::support_bundle::{Bridge, Unavailable};

#[derive(Default)]
pub(super) struct State {
    pub(super) token: Option<Token>,
    pub(super) capabilities: Vec<String>,
    pub(super) pending: Option<Pending>,
}

pub(super) struct Pending {
    id: String,
    reply: oneshot::Sender<SupportBundleOutcome>,
}

struct Request {
    state: Arc<Mutex<ConnectionState>>,
    session: u64,
    id: String,
}

impl Drop for Request {
    fn drop(&mut self) {
        let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
        if state.connection_id == self.session
            && state
                .support
                .pending
                .as_ref()
                .is_some_and(|pending| pending.id == self.id)
        {
            state.support.pending = None;
        }
    }
}

impl BridgeHandles {
    pub(crate) fn support_token(&self) -> Option<Token> {
        self.connection
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .support
            .token
            .clone()
    }

    pub(crate) async fn request_support_bundle(&self) -> (Bridge, Option<Token>) {
        let (request, reply, token) = {
            let mut state = self.connection.lock().unwrap_or_else(|p| p.into_inner());
            let token = state.support.token.clone();
            let unavailable =
                |reason, capabilities| (Bridge::Unavailable(reason, capabilities), token.clone());
            if !state.connected {
                return unavailable(Unavailable::NotConnected, Vec::new());
            }
            if !state
                .support
                .capabilities
                .iter()
                .any(|name| name == SUPPORT_BUNDLE_V1)
            {
                return unavailable(
                    Unavailable::BridgeTooOld,
                    state.support.capabilities.clone(),
                );
            }
            if state.support.pending.is_some() {
                return unavailable(Unavailable::Busy, Vec::new());
            }
            static NEXT: AtomicU64 = AtomicU64::new(1);
            let id = crate::request_session::next("support", &NEXT);
            let session = state.connection_id;
            let (tx, rx) = oneshot::channel();
            let message = ClientMessage::SupportBundle {
                request_id: id.clone(),
                sender_uid: None,
                reply: None,
            };
            if let Err(error) = self.inbound_tx.try_send(QueuedClientMessage {
                connection_id: session,
                message,
            }) {
                let reason = match error {
                    tokio::sync::mpsc::error::TrySendError::Full(_) => Unavailable::Busy,
                    tokio::sync::mpsc::error::TrySendError::Closed(_) => Unavailable::NotConnected,
                };
                return unavailable(reason, Vec::new());
            }
            state.support.pending = Some(Pending {
                id: id.clone(),
                reply: tx,
            });
            (
                Request {
                    state: self.connection.clone(),
                    session,
                    id,
                },
                rx,
                token,
            )
        };
        let response = tokio::time::timeout(Duration::from_secs(5), reply).await;
        let bridge = match response {
            Ok(Ok(SupportBundleOutcome::Section { section })) => Bridge::Section(section),
            Ok(Ok(SupportBundleOutcome::Busy)) => {
                Bridge::Unavailable(Unavailable::Busy, Vec::new())
            }
            Ok(Ok(SupportBundleOutcome::Unavailable)) => {
                Bridge::Unavailable(Unavailable::Failed, Vec::new())
            }
            Ok(Err(_)) => Bridge::Unavailable(Unavailable::NotConnected, Vec::new()),
            Err(_) => Bridge::Unavailable(Unavailable::Timeout, Vec::new()),
        };
        drop(request);
        (bridge, token)
    }
}

pub(super) fn deliver(
    connection: &Mutex<ConnectionState>,
    session: u64,
    id: &str,
    outcome: SupportBundleOutcome,
) {
    let mut state = connection.lock().unwrap_or_else(|p| p.into_inner());
    if state.connected
        && state.connection_id == session
        && state
            .support
            .pending
            .as_ref()
            .is_some_and(|pending| pending.id == id)
    {
        if let Some(pending) = state.support.pending.take() {
            let _ = pending.reply.send(outcome);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bridge_runtime::{disconnect_and_discard, mark_connected, HeldBackNotices};
    use tokio::sync::{broadcast, mpsc};

    #[tokio::test]
    async fn request_is_capability_gated_and_only_its_own_session_and_id_can_answer() {
        let (broadcast_tx, _) = broadcast::channel(8);
        let (inbound_tx, mut rx) = mpsc::channel(8);
        let connection = Arc::new(Mutex::new(ConnectionState::default()));
        let handles = BridgeHandles {
            broadcast_tx,
            inbound_tx,
            runtime: tokio::runtime::Handle::current(),
            connection: connection.clone(),
            held_back: HeldBackNotices::default(),
        };
        assert!(matches!(
            handles.request_support_bundle().await.0,
            Bridge::Unavailable(Unavailable::NotConnected, _)
        ));
        let session = mark_connected(&connection, false);
        assert!(matches!(
            handles.request_support_bundle().await.0,
            Bridge::Unavailable(Unavailable::BridgeTooOld, _)
        ));
        assert!(rx.try_recv().is_err());
        connection
            .lock()
            .unwrap()
            .support
            .capabilities
            .push(SUPPORT_BUNDLE_V1.into());
        let task = tokio::spawn({
            let handles = handles.clone();
            async move { handles.request_support_bundle().await }
        });
        let queued = rx.recv().await.unwrap();
        assert_eq!(queued.connection_id, session);
        let ClientMessage::SupportBundle { request_id, .. } = queued.message else {
            panic!("unexpected request")
        };
        deliver(
            &connection,
            session + 1,
            &request_id,
            SupportBundleOutcome::Unavailable,
        );
        deliver(
            &connection,
            session,
            "wrong-id",
            SupportBundleOutcome::Unavailable,
        );
        assert!(!task.is_finished());
        assert!(matches!(
            handles.request_support_bundle().await.0,
            Bridge::Unavailable(Unavailable::Busy, _)
        ));
        deliver(
            &connection,
            session,
            &request_id,
            SupportBundleOutcome::Section {
                section: serde_json::json!({}),
            },
        );
        assert!(matches!(task.await.unwrap().0, Bridge::Section(_)));

        let task = tokio::spawn({
            let handles = handles.clone();
            async move { handles.request_support_bundle().await }
        });
        let _queued = rx.recv().await;
        disconnect_and_discard(&connection, &mut rx);
        assert!(matches!(
            task.await.unwrap().0,
            Bridge::Unavailable(Unavailable::NotConnected, _)
        ));
    }
}
