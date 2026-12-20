use std::{sync::Arc, time::Instant};

use crate::{
    auth::Token,
    blocklists::BlocklistsManager,
    client_presence::ClientPresence,
    daemon_commands::DaemonCommands,
    daemon_config::SharedDaemonConfig,
    diagnostics::DiagnosticsCtx,
    log_ring::LogRing,
    profiles::ProfilesManager,
    ws_messages::{CheckKind, CheckStatus, MonitorFallback},
};
use serde_json::Value;

use super::section::{
    self, AuditSummary, HistorySummary, Mode, Monitor, MonitorSummary, ProfileSummary, Snapshot,
    Unavailable,
};

pub struct Sources {
    pub mode: Mode,
    pub capabilities: Vec<String>,
    pub started: Instant,
    pub token: Token,
    pub daemon: DaemonCommands,
    pub daemon_config: SharedDaemonConfig,
    pub diagnostics: Arc<DiagnosticsCtx>,
    pub presence: ClientPresence,
    pub read_recording_overview: Option<section::ReadHistorySummary>,
    pub profiles: Arc<ProfilesManager>,
    pub blocklists: Arc<BlocklistsManager>,
}

impl Sources {
    /// Takes only aggregate inputs, inside the router's blocking job.
    pub fn build(&self, audit: Option<AuditSummary>) -> Result<Value, Unavailable> {
        let checks = self.diagnostics.report();
        let connected = checks.iter().any(|check| {
            check.kind == CheckKind::DaemonReachable && check.status == CheckStatus::Ok
        });
        let fallback = connected
            .then(|| self.diagnostics.process_monitor())
            .flatten()
            .map(|report| report.fallback);
        let monitor = MonitorSummary {
            configured: connected
                .then(|| self.daemon_config.get())
                .flatten()
                .and_then(|config| config.monitor),
            active: match fallback {
                Some(MonitorFallback::EbpfDidNotStart) => Some(Monitor::Proc),
                // A live reload may roll back to the preceding method.
                _ => None,
            },
            fallback: fallback.is_some(),
        };
        let (count, active_id) = self
            .profiles
            .store()
            .support_snapshot()
            .map_err(|_| Unavailable::Snapshot)?;
        let blocklists = self
            .blocklists
            .store()
            .support_snapshot()
            .map_err(|_| Unavailable::Snapshot)?;
        let (commands, statistics, last_ping_ago_ms) = self.daemon.support_snapshot();
        let recording_overview = self
            .read_recording_overview
            .as_ref()
            .map_or_else(|| HistorySummary::snapshot(None, None), |read| read());
        section::build(
            Snapshot {
                mode: self.mode,
                capabilities: self.capabilities.clone(),
                uptime_secs: self.started.elapsed().as_secs(),
                connected,
                daemon_version: connected
                    .then(|| self.daemon.daemon_version().get())
                    .flatten(),
                monitor,
                checks,
                statistics: statistics.filter(|_| connected),
                last_ping_ago_ms,
                gui_sessions: self.presence.session_count(),
                grpc_peer_trusted: connected && self.daemon.transport().peer_is_trusted_daemon(),
                recording_overview,
                profiles: ProfileSummary {
                    count,
                    active_id,
                    audit,
                },
                blocklists,
                commands,
                logs: LogRing::global().snapshot(),
            },
            Some(self.token.as_str()),
        )
    }
}
