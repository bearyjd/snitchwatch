use serde::Serialize;
use serde_json::{json, Value};

use crate::{
    analysis_export::{bundle_profile_label, fresh_key},
    daemon_config::DaemonVersion,
    log_ring::LogEntry,
    redact::{try_redact_text, RULES_VERSION},
    ws_messages::{
        CheckKind, CheckStatus, DaemonPolicy, DiagnosticCheck, HistoryHealth, HistoryStatus,
    },
};

pub const MAX_SECTION_BYTES: usize = 256 * 1024;

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Mode {
    System,
    User,
    Dev,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Monitor {
    Ebpf,
    Proc,
    Audit,
}

#[derive(Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MonitorSummary {
    pub configured: Option<Monitor>,
    pub active: Option<Monitor>,
    pub fallback: bool,
}

#[derive(Clone, Copy, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Statistics {
    pub uptime: u64,
    pub dns_responses: u64,
    pub rules: u64,
    pub connections: u64,
    pub ignored: u64,
    pub accepted: u64,
    pub dropped: u64,
    pub rule_hits: u64,
    pub rule_misses: u64,
}

impl From<&snitchwatch_proto::protocol::Statistics> for Statistics {
    fn from(stats: &snitchwatch_proto::protocol::Statistics) -> Self {
        Self {
            uptime: stats.uptime,
            dns_responses: stats.dns_responses,
            rules: stats.rules,
            connections: stats.connections,
            ignored: stats.ignored,
            accepted: stats.accepted,
            dropped: stats.dropped,
            rule_hits: stats.rule_hits,
            rule_misses: stats.rule_misses,
        }
    }
}

#[derive(Clone, Copy, Default, Serialize, PartialEq, Eq, Debug)]
#[serde(rename_all = "camelCase")]
pub struct CommandCounts {
    pub sent_24h: u64,
    pub refused_24h: u64,
    pub timed_out_24h: u64,
}

#[derive(Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BlocklistCounts {
    pub ok: u64,
    pub failed: u64,
    pub pending: u64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HistorySummary {
    health: HistoryHealth,
    enabled: bool,
    retention_days: Option<u16>,
    budget_mib: Option<u16>,
    gap_rows_24h: Option<u64>,
}

/// Read-only aggregate for diagnostics, constructed by the recording gate.
pub type ReadHistorySummary = std::sync::Arc<dyn Fn() -> HistorySummary + Send + Sync>;

impl HistorySummary {
    pub fn snapshot(status: Option<HistoryStatus>, gap_rows_24h: Option<u64>) -> Self {
        match status {
            Some(status) => Self {
                health: status.health,
                enabled: status.enabled,
                retention_days: Some(status.retention_days),
                budget_mib: Some(status.budget_mib),
                gap_rows_24h: gap_rows_24h.filter(|_| status.enabled),
            },
            None => Self {
                health: HistoryHealth::Off,
                enabled: false,
                retention_days: None,
                budget_mib: None,
                gap_rows_24h: None,
            },
        }
    }
}

pub struct ProfileSummary {
    pub count: u64,
    pub active_id: Option<String>,
    pub audit: Option<AuditSummary>,
}

#[derive(Clone, Copy)]
pub struct AuditSummary {
    pub persistent: bool,
    pub transitions_24h: u64,
}

pub struct Snapshot {
    pub mode: Mode,
    pub capabilities: Vec<String>,
    pub uptime_secs: u64,
    pub connected: bool,
    pub daemon_version: Option<DaemonVersion>,
    pub monitor: MonitorSummary,
    pub checks: Vec<DiagnosticCheck>,
    pub statistics: Option<Statistics>,
    pub last_ping_ago_ms: Option<u64>,
    pub gui_sessions: usize,
    pub grpc_peer_trusted: bool,
    pub recording_overview: HistorySummary,
    pub profiles: ProfileSummary,
    pub blocklists: BlocklistCounts,
    pub commands: CommandCounts,
    pub logs: Vec<LogEntry>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Unavailable {
    Snapshot,
    Redaction,
    Size,
    Token,
}

#[derive(Serialize)]
struct Check {
    kind: CheckKind,
    status: &'static str,
}

/// Build a closed JSON shape from one bounded snapshot. Errors carry no
/// source values; neither the profile key nor the token enters the output.
pub fn build(snapshot: Snapshot, handshake_token: Option<&str>) -> Result<Value, Unavailable> {
    let key = fresh_key().map_err(|_| Unavailable::Redaction)?;
    let active = snapshot
        .profiles
        .active_id
        .as_deref()
        .map(|id| bundle_profile_label(&key, id))
        .transpose()
        .map_err(|_| Unavailable::Redaction)?;
    let mut profiles = json!({ "count": snapshot.profiles.count, "active": active });
    if let Some(audit) = snapshot.profiles.audit {
        profiles["auditPersistent"] = json!(audit.persistent);
        profiles["transitions24h"] = json!(audit.transitions_24h);
    }
    let checks: Vec<_> = snapshot
        .checks
        .into_iter()
        .map(|check| Check {
            kind: check.kind,
            status: match check.status {
                CheckStatus::Ok => "ok",
                CheckStatus::Failed { .. } => "failed",
                CheckStatus::Unknown => "unknown",
            },
        })
        .collect();
    let subscriptions = snapshot
        .blocklists
        .ok
        .saturating_add(snapshot.blocklists.failed)
        .saturating_add(snapshot.blocklists.pending);

    let allowed_capabilities = crate::bridge_capabilities::for_services(true, true);
    let capabilities: Vec<_> = snapshot
        .capabilities
        .into_iter()
        .filter(|capability| allowed_capabilities.contains(capability))
        .collect();
    let mut section = json!({
        "bridge": {
            "version": env!("CARGO_PKG_VERSION"),
            "mode": snapshot.mode,
            "capabilities": capabilities,
            "uptimeSecs": snapshot.uptime_secs,
        },
        "daemon": {
            "connected": snapshot.connected,
            "version": snapshot.daemon_version.map(|version| version.to_string()),
            "policy": DaemonPolicy::for_daemon(snapshot.daemon_version),
            "monitor": snapshot.monitor,
            "checks": checks,
            "statistics": snapshot.statistics,
            "lastPingAgoMs": snapshot.last_ping_ago_ms,
        },
        "transport": {
            "guiSessions": snapshot.gui_sessions,
            "grpcPeerTrusted": snapshot.grpc_peer_trusted,
        },
        "history": snapshot.recording_overview,
        "profiles": profiles,
        "blocklists": { "subscriptions": subscriptions, "statuses": snapshot.blocklists },
        "commands": snapshot.commands,
        "logRing": [],
        "redaction": { "rulesVersion": RULES_VERSION, "redactions": 0 },
        "truncated": false,
    });
    let mut redactions = 0usize;
    let mut entries = Vec::with_capacity(snapshot.logs.len());
    for mut log in snapshot.logs {
        let redacted = try_redact_text(&log.message, None).map_err(|_| Unavailable::Redaction)?;
        redactions = redactions.saturating_add(redacted.redactions);
        log.message = redacted.text;
        entries.push(serde_json::to_value(log).map_err(|_| Unavailable::Redaction)?);
    }
    section["redaction"]["redactions"] = json!(redactions);

    let mut size = encoded_len(&section)?;
    for (index, entry) in entries.iter().enumerate() {
        size = size.saturating_add(encoded_len(entry)? + usize::from(index != 0));
    }
    let mut discard = 0;
    while size > MAX_SECTION_BYTES && discard < entries.len() {
        discard += 1;
        size -= encoded_len(&entries[discard - 1])? + usize::from(discard < entries.len());
    }
    section["truncated"] = json!(discard > 0);
    section["logRing"] = Value::Array(entries.into_iter().skip(discard).collect());
    let encoded = serde_json::to_vec(&section).map_err(|_| Unavailable::Size)?;
    if encoded.len() > MAX_SECTION_BYTES {
        return Err(Unavailable::Size);
    }
    if let Some(token) = handshake_token.filter(|token| !token.is_empty()) {
        if encoded
            .windows(token.len())
            .any(|window| window == token.as_bytes())
        {
            return Err(Unavailable::Token);
        }
    }
    Ok(section)
}

fn encoded_len(value: &Value) -> Result<usize, Unavailable> {
    serde_json::to_vec(value)
        .map(|bytes| bytes.len())
        .map_err(|_| Unavailable::Size)
}

#[cfg(test)]
#[path = "section_tests.rs"]
mod tests;
