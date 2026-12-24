//! Limits on connections that have not presented the token yet, and which
//! accept errors the server survives.

use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use tokio::sync::{OwnedSemaphorePermit, Semaphore};

/// How long a connection may take to upgrade, and then to send the token.
pub(super) const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(5);

/// Connections that may be waiting to authenticate at once. More wait in the
/// kernel's queue.
pub(super) const MAX_UNAUTHENTICATED: usize = 64;

/// Pause after a failed accept: the cause (no free descriptor) outlives an
/// immediate retry.
pub(super) const ACCEPT_RETRY: Duration = Duration::from_millis(500);

/// One connection's waiting slot. Freed by [`Self::release`] when the token is
/// accepted, or when the last clone is dropped with the connection.
#[derive(Clone)]
pub(super) struct WaitingSlot(Arc<Mutex<Option<OwnedSemaphorePermit>>>);

impl WaitingSlot {
    pub(super) async fn acquire(slots: &Arc<Semaphore>) -> std::io::Result<Self> {
        let permit = slots
            .clone()
            .acquire_owned()
            .await
            .map_err(std::io::Error::other)?;
        Ok(Self(Arc::new(Mutex::new(Some(permit)))))
    }

    pub(super) fn release(&self) {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).take();
    }
}

/// Whether a failed accept says nothing about the listener itself, so a later
/// one can succeed.
pub(super) fn accept_error_passes(error: &std::io::Error) -> bool {
    matches!(
        error.raw_os_error(),
        Some(
            libc::EMFILE
                | libc::ENFILE
                | libc::ENOBUFS
                | libc::ENOMEM
                | libc::ECONNABORTED
                | libc::EINTR
        )
    )
}
