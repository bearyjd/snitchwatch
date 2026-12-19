//! Test seam for `ThreatFeeds::refresh_one`: parks a refresh at a named point
//! until the test lets it go, so a disable (or a disable and an enable) can
//! land in exactly the window a guard protects. Compiled only for tests.

use std::sync::Arc;

use tokio::sync::Notify;

use super::ThreatFeeds;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Stage {
    /// The matcher is built; the swap-in (guarded by the epoch) is next.
    BeforeSwap,
    /// The result is committed in memory; the file write is next.
    BeforePersist,
}

pub(crate) struct Park {
    at: Stage,
    reached: Arc<Notify>,
    resume: Arc<Notify>,
}

/// What a test holds: wait on `reached`, then `resume.notify_one()`.
pub(crate) struct Parked {
    pub reached: Arc<Notify>,
    pub resume: Arc<Notify>,
}

impl ThreatFeeds {
    /// The next refresh to get to `at` stops there.
    pub(crate) fn park_at(&self, at: Stage) -> Parked {
        let (reached, resume) = (Arc::new(Notify::new()), Arc::new(Notify::new()));
        self.park.lock().unwrap().push(Park {
            at,
            reached: reached.clone(),
            resume: resume.clone(),
        });
        Parked { reached, resume }
    }

    pub(super) async fn checkpoint(&self, at: Stage) {
        let parked = {
            let mut all = self.park.lock().unwrap();
            all.iter().position(|p| p.at == at).map(|i| all.remove(i))
        };
        if let Some(parked) = parked {
            parked.reached.notify_one();
            parked.resume.notified().await;
        }
    }
}
