//! A process-local timer for suppressing prompt presentation only.
//!
//! This module has no settings, bridge requests or verdict path. The
//! boot-time clock includes suspend and ignores wall clock adjustments.
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, Ordering};

const MINUTES: [i32; 3] = [15, 30, 60];
const SECOND_MS: u64 = 1_000;

#[derive(Default)]
struct Session(AtomicU64);

impl Session {
    fn remaining(&self, now: u64) -> i32 {
        self.0
            .load(Ordering::Relaxed)
            .saturating_sub(now)
            .div_ceil(SECOND_MS) as i32
    }

    fn start(&self, now: u64, minutes: i32) -> bool {
        if !MINUTES.contains(&minutes) {
            return false;
        }
        let duration = minutes as u64 * 60 * SECOND_MS;
        let Some(deadline) = now.checked_add(duration) else {
            return false;
        };
        let old = self.0.load(Ordering::Relaxed);
        old <= now
            && self
                .0
                .compare_exchange(old, deadline, Ordering::Relaxed, Ordering::Relaxed)
                .is_ok()
    }

    fn stop(&self) {
        self.0.store(0, Ordering::Relaxed);
    }
}

static SESSION: Session = Session(AtomicU64::new(0));

fn boot_ms() -> Option<u64> {
    let mut time = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // SAFETY: the valid, writable timespec lives until clock_gettime returns.
    let result = unsafe { libc::clock_gettime(libc::CLOCK_BOOTTIME, &mut time) };
    if result != 0 {
        return None;
    }
    let seconds = u64::try_from(time.tv_sec).ok()?;
    let nanos = u64::try_from(time.tv_nsec).ok()?;
    seconds
        .checked_mul(SECOND_MS)?
        .checked_add(nanos / 1_000_000)
}

/// Check at the notification dispatch point, independent of the Qt timer
/// that keeps the displayed countdown fresh.
pub(crate) fn quiet() -> bool {
    boot_ms().is_some_and(|now| SESSION.remaining(now) > 0)
}

#[cxx_qt::bridge]
pub mod qobject {
    extern "RustQt" {
        #[qobject]
        #[qml_element]
        #[qproperty(i32, remaining_seconds, cxx_name = "remainingSeconds")]
        type GamingSession = super::GamingSessionRust;

        #[qinvokable]
        fn start(self: Pin<&mut GamingSession>, minutes: i32) -> bool;

        #[qinvokable]
        fn stop(self: Pin<&mut GamingSession>);

        #[qinvokable]
        fn tick(self: Pin<&mut GamingSession>);
    }
}

#[derive(Default)]
pub struct GamingSessionRust {
    remaining_seconds: i32,
}

impl qobject::GamingSession {
    fn start(mut self: Pin<&mut Self>, minutes: i32) -> bool {
        let started = boot_ms().is_some_and(|now| SESSION.start(now, minutes));
        self.as_mut().tick();
        started
    }

    fn stop(self: Pin<&mut Self>) {
        SESSION.stop();
        self.set_remaining_seconds(0);
    }

    fn tick(self: Pin<&mut Self>) {
        self.set_remaining_seconds(boot_ms().map_or(0, |now| SESSION.remaining(now)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opt_in_is_bounded_and_cannot_extend_an_active_session() {
        let session = Session::default();
        let start = 12_000;
        assert_eq!(session.remaining(start), 0);
        for bad in [0, 1, 5, 120, -15] {
            assert!(!session.start(start, bad));
        }
        assert!(session.start(start, 15));
        assert!(!session.start(start + 20_000, 60));
        assert_eq!(session.remaining(start + 899_999), 1);
        assert_eq!(session.remaining(start + 900_000), 0);
        assert!(session.start(start + 900_000, 60));
    }

    #[test]
    fn time_elapsed_during_suspend_counts_and_restart_does_not_restore() {
        let session = Session::default();
        assert!(session.start(1000, 30));
        // No tick occurred before the next clock observation.
        assert_eq!(session.remaining(1_801_000), 0);
        assert!(session.start(1_801_001, 15));
        assert_eq!(Session::default().remaining(1_801_001), 0);
        session.stop();
        assert_eq!(session.remaining(1_801_001), 0);
    }
}
