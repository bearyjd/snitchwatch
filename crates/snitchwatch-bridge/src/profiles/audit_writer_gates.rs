//! Test-build gates for the audit writer: a point in the writer that stops
//! until the test grants it, and tells the test it got there. They replace
//! sleeps, so a test waits on an observable instead of on time.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use tokio::sync::Semaphore;

/// Closed until [`Gate::grant`] or [`Gate::open`]. Each pass consumes one
/// grant.
pub struct Gate {
    reached: Semaphore,
    grants: Semaphore,
    poisoned: AtomicBool,
}

/// The test's end of a gate. It opens the gate when dropped, so a test that
/// panics while the writer is held does not leave a `spawn_blocking` thread
/// stuck (which would hang the runtime's shutdown).
pub struct Held(Arc<Gate>);

impl Held {
    /// The writer's end, for [`Gates`].
    pub fn share(&self) -> Arc<Gate> {
        self.0.clone()
    }
}

impl std::ops::Deref for Held {
    type Target = Gate;

    fn deref(&self) -> &Gate {
        &self.0
    }
}

impl Drop for Held {
    fn drop(&mut self) {
        self.0.open();
    }
}

impl Gate {
    pub fn closed() -> Held {
        Held(Arc::new(Self {
            reached: Semaphore::new(0),
            grants: Semaphore::new(0),
            poisoned: AtomicBool::new(false),
        }))
    }

    /// The writer reaches the gate and waits for a grant.
    pub async fn pass(&self) {
        self.reached.add_permits(1);
        self.grants.acquire().await.expect("open").forget();
    }

    /// [`Gate::pass`] from a `spawn_blocking` thread.
    pub fn pass_blocking(&self) {
        assert!(
            !self.poisoned.swap(false, Ordering::SeqCst),
            "the file task was poisoned by the test"
        );
        tokio::runtime::Handle::current().block_on(self.pass());
    }

    /// Waits until the writer has reached the gate once more.
    pub async fn arrived(&self) {
        self.reached.acquire().await.expect("open").forget();
    }

    pub fn grant(&self, passes: usize) {
        self.grants.add_permits(passes);
    }

    /// Makes the next [`Gate::pass_blocking`] panic, to fail the writer's
    /// file task once.
    pub fn poison(&self) {
        self.poisoned.store(true, Ordering::SeqCst);
    }

    /// Lets every later pass through.
    pub fn open(&self) {
        self.grants.add_permits(1 << 20);
    }
}

/// Where the writer stops: the top of its loop, right after it read a
/// record, holding a priority command it has not applied yet, and inside a
/// file write.
#[derive(Default, Clone)]
pub struct Gates {
    pub top: Option<Arc<Gate>>,
    pub after_record: Option<Arc<Gate>>,
    pub before_command: Option<Arc<Gate>>,
    pub in_write: Option<Arc<Gate>>,
}
