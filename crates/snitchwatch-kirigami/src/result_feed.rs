//! Feeds of replies alone (rule command results, rule import/export, exports,
//! blocklist entry pages): no snapshot, as none carries a reply. Also what
//! ends a feed or watcher once its `QObject` is destroyed.
//!
//! Kept beside [`crate::bridge_dispatch`], whose [`run_feed_until`] it uses,
//! so that file stays small.

use std::pin::Pin;

use snitchwatch_bridge::ws_messages::ServerMessage;
use tokio::sync::{broadcast, watch};

use crate::bridge_dispatch::run_feed_until;
use crate::bridge_runtime::{BridgeHandles, ReceivedServerMessage, SendClientMessageError};
use crate::rule_commands::interests_rule_results;

/// Feed the bridge's `RuleCommandResult`s to `on_message`, on the Qt thread
/// of the object `qt_thread` belongs to, and only from the live bridge
/// session. Like every [`spawn_reply_feed`] it never asks for a snapshot
/// (PR #111 review, L8). Without a bridge runtime it logs and does nothing.
pub fn spawn_result_feed<T>(
    qt_thread: cxx_qt::CxxQtThread<T>,
    label: &'static str,
    on_message: fn(Pin<&mut T>, ServerMessage),
) where
    T: cxx_qt::Threading + 'static,
{
    let Some(handles) = crate::bridge_runtime::handles() else {
        tracing::warn!(feed = label, "bridge not running; no rule command results");
        return;
    };
    let session_handles = handles.clone();
    spawn_reply_feed(
        &handles,
        gone(&qt_thread),
        label,
        interests_rule_results,
        move |connection_id, message, _json| {
            let session_handles = session_handles.clone();
            let message = message.clone();
            let _ = qt_thread.queue(move |qobject| {
                from_current_session(
                    |id| session_handles.is_current_session(id),
                    connection_id,
                    message,
                    |message| on_message(qobject, message),
                );
            });
        },
    );
}

/// A feed of replies alone, ending once `gone` says its object is destroyed.
/// A reply lost to a lag stays lost: asking for a snapshot wouldn't resend it.
pub fn spawn_reply_feed<G, F>(
    handles: &BridgeHandles,
    gone: G,
    label: &'static str,
    interest: fn(&ServerMessage) -> bool,
    deliver: F,
) where
    G: Fn() -> bool + Send + 'static,
    F: Fn(u64, &ServerMessage, String) + Send + 'static,
{
    handles.runtime().spawn(run_feed_until(
        gone,
        handles.subscribe(),
        no_snapshot,
        label,
        interest,
        deliver,
    ));
}

/// Says whether the `QObject` behind `thread` is destroyed.
pub fn gone<T>(thread: &cxx_qt::CxxQtThread<T>) -> impl Fn() -> bool + Send + 'static
where
    T: cxx_qt::Threading + 'static,
{
    let thread = thread.clone();
    move || thread.is_destroyed()
}

/// Waits for the next link change. `false` once the object is gone, noticed at
/// the next bridge message: link changes alone are too rare.
pub(crate) async fn link_changed_while_alive(
    link: &mut watch::Receiver<u64>,
    messages: &mut broadcast::Receiver<ReceivedServerMessage>,
    gone: impl Fn() -> bool,
) -> bool {
    loop {
        tokio::select! {
            changed = link.changed() => return changed.is_ok() && !gone(),
            received = messages.recv() => {
                if gone() || matches!(received, Err(broadcast::error::RecvError::Closed)) {
                    return false;
                }
            }
        }
    }
}

/// A reply feed's snapshot request: none, reported as done so [`run_feed_until`]
/// stops trying (and asks for none after a lag either).
fn no_snapshot() -> Result<(), SendClientMessageError> {
    Ok(())
}

/// Runs `deliver` only for a message from the live bridge session
/// (`is_current`): a result from an older session answers a request whose
/// wait already ended when that session went away.
fn from_current_session<M>(
    is_current: impl Fn(u64) -> bool,
    connection_id: u64,
    message: M,
    deliver: impl FnOnce(M),
) {
    if is_current(connection_id) {
        deliver(message);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bridge_dispatch::run_feed;

    #[test]
    fn a_result_from_another_session_is_not_delivered() {
        let delivered = std::cell::RefCell::new(Vec::new());
        let is_current = |id| id == 2;
        from_current_session(is_current, 1, "old", |m| delivered.borrow_mut().push(m));
        from_current_session(is_current, 2, "live", |m| delivered.borrow_mut().push(m));
        assert_eq!(*delivered.borrow(), vec!["live"]);
    }

    /// A result feed keeps delivering after a lag, and its snapshot request
    /// (`no_snapshot`) sends nothing and reports done (PR #111 review).
    #[tokio::test]
    async fn a_result_feed_keeps_delivering_after_a_lag() {
        use crate::bridge_runtime::ReceivedServerMessage;
        use std::time::Duration;

        let (btx, brx) = tokio::sync::broadcast::channel(1);
        let (dtx, mut drx) = tokio::sync::mpsc::unbounded_channel();
        let feed = tokio::spawn(run_feed(
            brx,
            no_snapshot,
            "test-results",
            interests_rule_results,
            move |_id, _message, json| {
                let _ = dtx.send(json);
            },
        ));
        // Past the capacity of one: the next recv() sees Lagged.
        let result = || ServerMessage::RuleCommandResult {
            request_id: "r".into(),
            outcome: snitchwatch_bridge::ws_messages::RuleCommandOutcome::Ok,
        };
        for _ in 0..3 {
            btx.send(ReceivedServerMessage {
                connection_id: 1,
                message: result(),
            })
            .unwrap();
        }
        tokio::time::timeout(Duration::from_secs(1), drx.recv())
            .await
            .expect("no delivery after the lag")
            .expect("deliver channel closed");
        assert!(no_snapshot().is_ok(), "done, so never retried");
        drop(btx);
        tokio::time::timeout(Duration::from_secs(1), feed)
            .await
            .expect("feed did not exit")
            .unwrap();
    }
}
