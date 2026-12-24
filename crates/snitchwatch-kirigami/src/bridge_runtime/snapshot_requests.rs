//! One `RequestSnapshot` for the feeds that ask close together. Each one
//! makes the bridge rebroadcast all state, and at start about a dozen feeds
//! subscribe at once.

use std::time::Duration;

use snitchwatch_bridge::ws_messages::ClientMessage;
use tokio::sync::watch;
use tokio::time::{timeout_at, Instant};

use super::{BridgeHandles, SendClientMessageError};

/// The request goes once no feed has asked for this long...
const QUIET: Duration = Duration::from_millis(25);
/// ...and no later than this after the first of them asked.
const LONGEST_WAIT: Duration = Duration::from_millis(100);
const RETRY: Duration = Duration::from_millis(100);

impl BridgeHandles {
    /// Ask for a snapshot answering a subscription (or a lag) made before
    /// this call. It is sent, and retried until accepted, by one task shared
    /// by all feeds, so it doesn't depend on the asking feed staying alive.
    pub(crate) fn want_snapshot(&self) -> Result<(), SendClientMessageError> {
        let mut state = self.connection.lock().unwrap_or_else(|p| p.into_inner());
        let wanted = state.snapshot_wanted.get_or_insert_with(|| {
            let (wanted, asked) = watch::channel(());
            self.runtime.spawn(send_requests(self.clone(), asked));
            wanted
        });
        // No receiver: the sender task ended because the client stopped.
        wanted.send(()).map_err(|_| SendClientMessageError::Stopped)
    }
}

async fn send_requests(handles: BridgeHandles, mut asked: watch::Receiver<()>) {
    while asked.changed().await.is_ok() {
        let latest = Instant::now() + LONGEST_WAIT;
        while Instant::now() < latest
            && matches!(
                timeout_at(latest.min(Instant::now() + QUIET), asked.changed()).await,
                Ok(Ok(()))
            )
        {}
        loop {
            // Marked seen before the send, never after: whoever asks once the
            // request may already be on its way gets another one.
            asked.borrow_and_update();
            match handles.try_send(ClientMessage::RequestSnapshot) {
                Ok(()) => break,
                Err(SendClientMessageError::Stopped) => return,
                Err(_) => tokio::time::sleep(RETRY).await,
            }
        }
    }
}
