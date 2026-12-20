//! Bridge-authoritative history state and the read-only query context.
use super::control::{ControlGate, Refused};
use super::control_preview::PreviewSession;
use super::reader::{self, Context};
use super::reader_registry::CancelToken;
use super::{State, settings};
use crate::ws_messages::{HistoryConsent, HistoryControlToken, HistoryHealth, HistoryStatus};

pub(crate) fn now_ms() -> i64 {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    i64::try_from(now.as_millis()).unwrap_or(i64::MAX)
}

impl ControlGate {
    pub(crate) fn wire_status(&self) -> HistoryStatus {
        // A bridge blocked by another writer must not serve pages or mutate
        // settings, but the existing atomic settings file still describes the
        // user’s consent and retention. Report it with unavailable health.
        let location = self.0.location.as_ref();
        let recording = self.slot().get().is_some_and(|capture| {
            capture.live_session_start_ms().is_some() && !capture.stats().cap_paused
        });
        let (settings, health) = match &location {
            Ok(location) => match super::load_state_read_only(location) {
                State::Unavailable(_) => (None, HistoryHealth::Unavailable),
                State::Enabled(settings) => {
                    let health = if recording {
                        HistoryHealth::Ready
                    } else {
                        HistoryHealth::Unavailable
                    };
                    (Some(settings), health)
                }
                State::Off => match settings::load_read_only(location) {
                    Ok(settings) => (settings, HistoryHealth::Off),
                    Err(_) => (None, HistoryHealth::Unavailable),
                },
            },
            Err(_) => (None, HistoryHealth::Unavailable),
        };
        let health = if self.0.blocked.is_some() {
            HistoryHealth::Unavailable
        } else {
            health
        };
        let settings = settings.unwrap_or_default();
        HistoryStatus {
            generation: HistoryControlToken(self.generation().current()),
            enabled: settings.enabled,
            recording,
            retention_days: settings.retention_days,
            budget_mib: settings.budget_mib,
            consent: settings.consent.map(|consent| HistoryConsent {
                text_id: consent.text_id,
                accepted_ms: consent.accepted_ms,
            }),
            database_path: location
                .ok()
                .map(|location| location.db_path().display().to_string()),
            health,
        }
    }
}

impl ControlGate {
    /// Give diagnostics a read-only aggregate. The callback never exposes
    /// the control gate, recorder, database paths or individual records.
    pub fn support_read_summary(&self) -> crate::support_bundle::section::ReadHistorySummary {
        let gate = self.clone();
        std::sync::Arc::new(move || {
            crate::support_bundle::section::HistorySummary::snapshot(
                Some(gate.wire_status()),
                gate.support_gap_count(),
            )
        })
    }

    /// Aggregate read through the same admission and SQLite limits as a
    /// history page. This method runs only on a blocking worker.
    pub(crate) fn support_gap_count(&self) -> Option<u64> {
        let ticket = self.readers().try_acquire().ok()?;
        let cancel = ticket.cancel_token();
        let location = self.location().ok()?;
        if !matches!(super::load_state_read_only(location), State::Enabled(_)) {
            return None;
        }

        let limits = reader::Limits::default();
        let control = super::reader_sql::Control::new(&cancel, &limits);
        let db = super::reader_open::open_validated(&location.db_path(), &control, limits.busy_wait).ok()?;
        let now = now_ms();
        let from = now.saturating_sub(86_400_000);
        control.begin_statement();
        let count = db.query_row(
            "SELECT count(*) FROM gaps WHERE end_ms >= ?1 AND start_ms <= ?2",
            [from, now],
            |row| row.get::<_, i64>(0),
        ).ok()?;
        (!cancel.is_cancelled()).then_some(count as u64)
    }
}

impl PreviewSession {
    pub(crate) fn with_reader_context<T>(
        &self,
        cancel: &CancelToken,
        read: impl FnOnce(&Context<'_>) -> T,
    ) -> Result<T, Refused> {
        self.check_open()?;
        let location = self.gate.location()?;
        let capture = self.gate.slot().get();
        let generation = self.gate.generation();
        Ok(read(&Context {
            location,
            generation: &generation,
            cancel,
            now_ms: now_ms(),
            live_session_start_ms: capture
                .as_ref()
                .and_then(|capture| capture.live_session_start_ms()),
            standing: capture.as_ref().map(|capture| capture.standing_labels()),
            limits: reader::Limits::default(),
        }))
    }

    pub(crate) fn wire_gate(&self) -> Result<&ControlGate, Refused> {
        self.check_open()?;
        Ok(&self.gate)
    }
}
