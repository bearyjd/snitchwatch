//! Limits on connections that have not presented the token yet, and which
//! accept errors the server survives.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use tokio::sync::{OwnedSemaphorePermit, Semaphore};

/// How long a connection may take to upgrade, and then to send the token.
pub(super) const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(5);

/// Connections that may be waiting to authenticate at once. More wait in the
/// kernel's queue.
pub(super) const MAX_UNAUTHENTICATED: usize = 64;

/// Pause after a failed accept: the cause (no free descriptor) outlives an
/// immediate retry.
pub const ACCEPT_RETRY: Duration = Duration::from_millis(500);

/// How many of those may come from one user, so that no user can keep every
/// other one out. A GUI needs one.
pub(super) const MAX_UNAUTHENTICATED_PER_USER: usize = 32;

/// Peers whose user could not be read share one count.
const UNKNOWN_USER: u32 = u32::MAX;

/// The slots of the connections that have not authenticated yet.
#[derive(Clone)]
pub(super) struct WaitingSlots {
    free: Arc<Semaphore>,
    per_user: Arc<Mutex<HashMap<u32, usize>>>,
}

impl WaitingSlots {
    pub(super) fn new() -> Self {
        Self {
            free: Arc::new(Semaphore::new(MAX_UNAUTHENTICATED)),
            per_user: Arc::default(),
        }
    }

    /// Wait for a free slot, before accepting a connection.
    pub(super) async fn free(&self) -> std::io::Result<OwnedSemaphorePermit> {
        self.free
            .clone()
            .acquire_owned()
            .await
            .map_err(std::io::Error::other)
    }

    /// Give the free slot to a connection of `user`, or `None` when that user
    /// has too many waiting.
    pub(super) fn take(
        &self,
        permit: OwnedSemaphorePermit,
        user: Option<u32>,
    ) -> Option<WaitingSlot> {
        let user = user.unwrap_or(UNKNOWN_USER);
        let mut per_user = lock(&self.per_user);
        let waiting = per_user.entry(user).or_default();
        if *waiting >= MAX_UNAUTHENTICATED_PER_USER {
            return None;
        }
        *waiting += 1;
        Some(WaitingSlot(Arc::new(Mutex::new(Some(Held {
            _permit: permit,
            user,
            per_user: self.per_user.clone(),
        })))))
    }
}

struct Held {
    _permit: OwnedSemaphorePermit,
    user: u32,
    per_user: Arc<Mutex<HashMap<u32, usize>>>,
}

impl Drop for Held {
    fn drop(&mut self) {
        let mut per_user = lock(&self.per_user);
        if let Some(waiting) = per_user.get_mut(&self.user) {
            *waiting -= 1;
            if *waiting == 0 {
                per_user.remove(&self.user);
            }
        }
    }
}

/// One connection's waiting slot. Freed by [`Self::release`] when the token is
/// accepted, or when the last clone is dropped with the connection.
#[derive(Clone)]
pub(super) struct WaitingSlot(Arc<Mutex<Option<Held>>>);

impl WaitingSlot {
    pub(super) fn release(&self) {
        lock(&self.0).take();
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Whether a failed accept says nothing about the listener itself, so a later
/// one can succeed.
pub fn accept_error_passes(error: &std::io::Error) -> bool {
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
