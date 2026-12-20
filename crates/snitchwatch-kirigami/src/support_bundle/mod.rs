//! Explicit, local support previews. Only the two consented tails carry free text.
mod bridge_section;
mod tails;

use std::{
    collections::VecDeque,
    path::Path,
    sync::{LazyLock, Mutex},
    time::{SystemTime, UNIX_EPOCH},
};

use serde::Serialize;
use serde_json::{json, Value};
use snitchwatch_bridge::{analysis_export::encode_artifact_pretty, redact::RULES_VERSION};

const NOTICE: &str = "Redacted support information. Review before sharing. Contains no connection history. Optional log tails, if included, can contain host names, IP addresses and file paths.";
const DAEMON_LOG_NOTICE: &str = "Not included. A daemon log lists the hosts, IP addresses and programs of your connections, and Snitchwatch cannot redact it. Add an excerpt only if you must: read it and cut anything private first (journalctl -u opensnitch --since '1 hour ago' | less).";

#[derive(Clone, Copy, Default)]
pub(crate) struct Options {
    pub(crate) crash: bool,
    pub(crate) gui: bool,
}

#[derive(Clone, Copy, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum Unavailable {
    NotConnected,
    BridgeTooOld,
    Timeout,
    Busy,
    Failed,
}

pub(crate) enum Bridge {
    Section(Value),
    Unavailable(Unavailable, Vec<String>),
}

#[derive(Default)]
pub(crate) struct Metadata {
    pub(crate) qt: String,
    pub(crate) kf6: String,
}

pub(crate) struct Preview {
    pub(crate) text: String,
    pub(crate) details: String,
}

#[derive(Clone, Copy, Debug)]
pub(crate) enum BuildError {
    Token,
    Size,
    Redaction,
}

impl BuildError {
    pub(crate) fn text(self) -> &'static str {
        match self {
            Self::Size => "The bundle is too large. Turn off the log tails and retry.",
            Self::Token | Self::Redaction => "Could not build a safe bundle.",
        }
    }
}

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "camelCase")]
struct Transition {
    state: &'static str,
    at_ms: u64,
}

static LINK: LazyLock<Mutex<VecDeque<Transition>>> = LazyLock::new(Mutex::default);

pub(crate) fn note_link(state: crate::bridge_runtime::LinkState) {
    let state = state.token();
    let mut transitions = LINK.lock().unwrap_or_else(|error| error.into_inner());
    if transitions.back().is_some_and(|entry| entry.state == state) {
        return;
    }
    if transitions.len() == 20 {
        transitions.pop_front();
    }
    transitions.push_back(Transition {
        state,
        at_ms: now_ms(),
    });
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |time| {
            u64::try_from(time.as_millis()).unwrap_or(u64::MAX)
        })
}

pub(crate) fn assemble(
    bridge: Bridge,
    options: Options,
    metadata: Metadata,
    crash_path: &Path,
    gui_path: &Path,
    home: Option<&str>,
    token: Option<&str>,
) -> Result<Preview, BuildError> {
    let mut bridge_note = "";
    let bridge = match bridge {
        Bridge::Section(section) => {
            let raw = section.to_string();
            if contains_token(&raw, token) {
                return Err(BuildError::Token);
            }
            let projected = (raw.len()
                <= snitchwatch_bridge::support_bundle::section::MAX_SECTION_BYTES)
                .then(|| bridge_section::project(&section))
                .flatten();
            match projected {
                Some(projected) => projected,
                None => {
                    bridge_note = "Background service diagnostics were unavailable. ";
                    json!({"unavailable":Unavailable::Failed})
                }
            }
        }
        Bridge::Unavailable(reason, capabilities) => {
            bridge_note = match reason {
                Unavailable::NotConnected => "Background service is not connected. ",
                Unavailable::BridgeTooOld => "Background service does not support bundles. ",
                Unavailable::Timeout => "Background service did not respond in time. ",
                Unavailable::Busy => {
                    "Another support bundle is being built, try again in a moment. "
                }
                Unavailable::Failed => "Background service diagnostics were unavailable. ",
            };
            if matches!(reason, Unavailable::BridgeTooOld) {
                json!({"unavailable":reason, "capabilities":bridge_section::capabilities(capabilities)})
            } else {
                json!({"unavailable":reason})
            }
        }
    };

    let settings = crate::settings::read_settings(&crate::paths::settings_path());
    let lag = crate::gui_lag::snapshot();
    let link: Vec<_> = LINK
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .iter()
        .copied()
        .collect();
    let desktop = known_desktop(std::env::var("XDG_CURRENT_DESKTOP").ok().as_deref());
    let platform = std::env::var("QT_QPA_PLATFORM").ok().filter(|p| {
        matches!(
            p.as_str(),
            "xcb" | "wayland" | "wayland-egl" | "offscreen" | "minimal"
        )
    });
    let mut gui = json!({
        "version": env!("CARGO_PKG_VERSION"),
        "qtVersion": bridge_section::version(&metadata.qt),
        "kf6Version": bridge_section::version(&metadata.kf6),
        "packaging": if Path::new("/.flatpak-info").is_file() { "flatpak" } else { "native" },
        "desktop": desktop,
        "environment": {
            "SNITCHWATCH_LOG": std::env::var_os("SNITCHWATCH_LOG").is_some(),
            "QT_QPA_PLATFORM": platform,
            "XDG_CURRENT_DESKTOP": desktop,
        },
        "settings": {
            "rdapEnabled": settings.rdap_enabled,
            "silentMode": settings.silent_mode,
            "defaultDuration": crate::settings::normalize_duration(&settings.default_duration),
        },
        "lag": {
            "stallBuckets": lag.stall_buckets,
            "maxStallMs": lag.max_stall_ms,
            "stallsSinceStart": lag.stalls_since_start,
            "stallsLastTenMinutes": lag.stalls_last_ten_minutes,
            "feedLagEvents": lag.feed_lag_events,
            "feedMissedMessages": lag.feed_missed_messages,
        },
        "linkTransitions": link,
    });
    let mut tails_included = Vec::new();
    let mut redactions = 0usize;
    for (requested, path, key, lines) in [
        (options.crash, crash_path, "crashLog", 50),
        (options.gui, gui_path, "guiLog", 200),
    ] {
        if requested {
            let tail = tails::read(path, lines, home, token)?;
            redactions = redactions.saturating_add(tail.redactions);
            if tail.text.is_some() {
                tails_included.push(key);
            }
            gui[key] = json!({
                "text": tail.text, "truncated": tail.truncated, "unavailable": tail.unavailable,
            });
        }
    }
    let bridge_redactions = bridge["redaction"]["redactions"].as_u64().unwrap_or(0);
    let gui_size = gui.to_string().len();
    let bridge_size = bridge.to_string().len();
    let text = encode(&json!({
        "format":"snitchwatch-support-bundle",
        "version":1,
        "createdMs":now_ms(),
        "notice":NOTICE,
        "tailsIncluded":tails_included,
        "redaction":{
            "rulesVersion":RULES_VERSION,
            "pseudonymKey":"per-bundle, not included",
            "counts":{"gui":redactions, "bridge":bridge_redactions},
        },
        "gui":gui,
        "bridge":bridge,
        "omitted":["daemon log (not readable by Snitchwatch; see notice)"],
        "howToAddDaemonLog":DAEMON_LOG_NOTICE,
    }))?;
    if contains_token(&text, token) {
        return Err(BuildError::Token);
    }
    Ok(Preview {
        details: format!("{bridge_note}GUI {gui_size} bytes · Background service {bridge_size} bytes · {} redactions", (redactions as u64).saturating_add(bridge_redactions)),
        text,
    })
}

fn known_desktop(value: Option<&str>) -> Option<&'static str> {
    let value = value?;
    [
        "KDE", "GNOME", "XFCE", "LXQt", "MATE", "Cinnamon", "COSMIC", "Unity",
    ]
    .into_iter()
    .find(|desktop| {
        value
            .split(':')
            .any(|name| name.eq_ignore_ascii_case(desktop))
    })
}

pub(crate) fn contains_token(text: &str, token: Option<&str>) -> bool {
    token.is_some_and(|token| !token.is_empty() && text.contains(token))
}

fn encode(value: &Value) -> Result<String, BuildError> {
    encode_artifact_pretty(value).map_err(|_| BuildError::Size)
}

#[cfg(test)]
mod tests;
