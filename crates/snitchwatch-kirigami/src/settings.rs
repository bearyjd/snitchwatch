//! Persisted user preferences: the RDAP opt-in, the duration an Allow
//! remembers, and the silent mode (LS redesign phase 1).
//!
//! Pure `std::fs` + `serde_json` logic, no Qt/bridge dependency — mirrors
//! `crate::autostart`'s split between plain-Rust read/write functions and
//! the cxx-qt controller (`settings_controller.rs`) that calls them off the
//! Qt thread. Stored as a small JSON file rather than a presence-only flag
//! (as autostart's `.desktop` file is) since this is expected to grow more
//! than one preference.

use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::ip_research::providers::{validate_custom_template, Availability, PROVIDERS};

pub const IP_RESEARCH_SCHEMA_VERSION: u32 = 1;
pub const MAX_CUSTOM_RESEARCH_PROVIDERS: usize = 32;

/// A local browser template, never an API credential or a network request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CustomProviderDefinition {
    pub id: String,
    pub name: String,
    pub template: String,
    #[serde(default = "custom_ipv4_default")]
    pub supports_ipv4: bool,
    #[serde(default)]
    pub supports_ipv6: bool,
}

fn custom_ipv4_default() -> bool {
    true
}

/// Independent of pending-dialog RDAP; every provider starts disabled.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct IpResearchSettings {
    pub schema_version: u32,
    pub enabled_provider_ids: Vec<String>,
    pub custom_definitions: Vec<CustomProviderDefinition>,
}

impl Default for IpResearchSettings {
    fn default() -> Self {
        Self {
            schema_version: IP_RESEARCH_SCHEMA_VERSION,
            enabled_provider_ids: Vec::new(),
            custom_definitions: Vec::new(),
        }
    }
}

impl<'de> Deserialize<'de> for IpResearchSettings {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        struct Raw {
            schema_version: u32,
            #[serde(default)]
            enabled_provider_ids: Vec<String>,
            #[serde(default)]
            custom_definitions: Vec<serde_json::Value>,
        }
        // A malformed research section must not discard unrelated preferences.
        let value = serde_json::Value::deserialize(deserializer)?;
        let Ok(raw) = serde_json::from_value::<Raw>(value) else {
            tracing::warn!("IP research settings ignored: malformed section");
            return Ok(Self::default());
        };
        let custom_definitions = raw
            .custom_definitions
            .into_iter()
            .filter_map(|value| match serde_json::from_value(value) {
                Ok(definition) => Some(definition),
                Err(_) => {
                    tracing::warn!("IP research custom provider dropped: malformed definition");
                    None
                }
            })
            .collect();
        Ok(Self {
            schema_version: raw.schema_version,
            enabled_provider_ids: raw.enabled_provider_ids,
            custom_definitions,
        }
        .sanitized())
    }
}

/// Display names are plain, single-line text. A positive character policy also
/// excludes Unicode formatting/bidi controls and invisible separators, rather
/// than trying to enumerate those evolving Unicode categories. Non-ASCII
/// letters and numbers remain usable; markup delimiters/entities do not.
fn valid_provider_name(name: &str) -> bool {
    name.chars().all(|c| {
        c.is_alphanumeric()
            || c == ' '
            || (c.is_ascii_punctuation() && !matches!(c, '<' | '>' | '&'))
    })
}

impl IpResearchSettings {
    /// Revalidate both file input and edits before saving. Diagnostics contain
    /// only fixed reasons, never provider input, indicators, or URLs.
    pub fn sanitized(&self) -> Self {
        if self.schema_version != IP_RESEARCH_SCHEMA_VERSION {
            tracing::warn!("IP research settings ignored: unsupported schema version");
            return Self::default();
        }
        let mut settings = Self::default();
        let mut seen = std::collections::HashSet::new();
        let mut duplicates = std::collections::HashSet::new();
        for definition in &self.custom_definitions {
            if !seen.insert(definition.id.as_str()) {
                duplicates.insert(definition.id.as_str());
            }
        }
        for definition in &self.custom_definitions {
            let invalid_identity = definition.id.is_empty()
                || definition.id.len() > 64
                || !definition
                    .id
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
                || definition.name.trim().is_empty()
                || definition.name.len() > 128
                || !valid_provider_name(&definition.name)
                || PROVIDERS
                    .iter()
                    .any(|provider| provider.id == definition.id)
                || duplicates.contains(definition.id.as_str());
            if invalid_identity {
                tracing::warn!(
                    "IP research custom provider dropped: invalid or duplicate identity"
                );
                continue;
            }
            if let Err(reason) = validate_custom_template(&definition.template) {
                tracing::warn!(%reason, "IP research custom provider dropped");
                continue;
            }
            if settings.custom_definitions.len() == MAX_CUSTOM_RESEARCH_PROVIDERS {
                tracing::warn!("IP research custom provider dropped: provider limit reached");
                continue;
            }
            settings.custom_definitions.push(definition.clone());
        }
        for id in &self.enabled_provider_ids {
            let available = PROVIDERS.iter().any(|provider| {
                provider.id == id
                    && provider.availability != Availability::Unavailable
                    && provider.supports_ipv4
            }) || settings
                .custom_definitions
                .iter()
                .any(|provider| provider.id == *id && provider.supports_ipv4);
            if available && !settings.enabled_provider_ids.contains(id) {
                settings.enabled_provider_ids.push(id.clone());
            }
        }
        settings
    }
}

/// What happens to a new prompt without anyone being asked (LS redesign
/// phase 1). `Off` shows the alert; `Allow`/`Deny` answer it once at arrival
/// and mark the row "needs a rule".
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SilentMode {
    #[default]
    Off,
    Allow,
    Deny,
}

impl SilentMode {
    pub fn token(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Allow => "allow",
            Self::Deny => "deny",
        }
    }

    /// `None` for anything but the three tokens: a UI bug must not turn
    /// into a silent Deny.
    pub fn from_token(token: &str) -> Option<Self> {
        match token {
            "off" => Some(Self::Off),
            "allow" => Some(Self::Allow),
            "deny" => Some(Self::Deny),
            _ => None,
        }
    }
}

/// The duration tokens a default may hold (`pending_decision::parse_duration`
/// vocabulary). The one list the alert, the sheet and the settings page use is
/// `qml/Durations.qml`; a test keeps them equal.
pub const DURATION_TOKENS: [&str; 4] = ["this_time", "for_5_minutes", "until_restart", "forever"];

/// The label `qml/Durations.qml` shows for a duration token (a test keeps the
/// two equal), for surfaces that cannot read the QML list.
pub fn duration_label(token: &str) -> &'static str {
    match normalize_duration(token) {
        "this_time" => "Once",
        "for_5_minutes" => "5 minutes",
        "until_restart" => "Until firewall restarts",
        _ => "Forever",
    }
}

/// What an Allow remembers until the user picks otherwise. Not `this_time`:
/// the daemon stores only `always` rules, so a once-only Allow means the same
/// prompt next time.
pub const DEFAULT_DURATION: &str = "forever";

/// `token` when it names a duration (the pre-rename `until_quit` included),
/// else [`DEFAULT_DURATION`].
pub fn normalize_duration(token: &str) -> &'static str {
    let token = if token == "until_quit" {
        "until_restart"
    } else {
        token
    };
    DURATION_TOKENS
        .into_iter()
        .find(|known| *known == token)
        .unwrap_or(DEFAULT_DURATION)
}

fn default_duration() -> String {
    DEFAULT_DURATION.to_string()
}

/// Persisted preferences. `#[serde(default)]` on every field means an older
/// or partially-written file still parses — missing fields fall back to
/// their default rather than failing the whole read.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Settings {
    /// Whether the pending-decision insight panel is allowed to query
    /// `rdap.org` for registration info. Opt-in, default off: a firewall
    /// app must not send every pending connection's remote IP to a
    /// third-party service unless the user has explicitly asked for it.
    /// Reverse DNS (via the system resolver) is unaffected by this flag.
    #[serde(default)]
    pub rdap_enabled: bool,
    #[serde(default)]
    pub ip_research: IpResearchSettings,
    /// The duration token inline and notification Allow/Deny remember for
    /// (and the alert preselects). See [`normalize_duration`].
    #[serde(default = "default_duration")]
    pub default_duration: String,
    /// `None`: the user has not chosen yet (onboarding asks). Acts as `Off`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub silent_mode: Option<SilentMode>,
    /// A running learning window (a time-bounded "Allow and record"), if any.
    /// See [`Learning`] and `crate::learning`. Read through [`read_settings`],
    /// which clamps it, so a hand-edited file cannot create a longer window.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub learning: Option<Learning>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            rdap_enabled: false,
            ip_research: IpResearchSettings::default(),
            default_duration: default_duration(),
            silent_mode: None,
            learning: None,
        }
    }
}

/// Default length of a learning window: 24 hours.
pub const LEARNING_DEFAULT_MS: i64 = 24 * 60 * 60 * 1000;
/// The longest a learning window may ever be: 7 days.
pub const LEARNING_MAX_MS: i64 = 7 * 24 * 60 * 60 * 1000;

/// A learning window, persisted next to `silent_mode` while it runs. It can
/// only END EARLY: it is over when the wall clock passes `ends_ms` OR the
/// running time counted in `elapsed_ms` reaches `duration_ms`, so a clock set
/// backwards cannot stretch it (`crate::learning::is_expired`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Learning {
    /// Wall-clock start, milliseconds since the Unix epoch.
    pub started_ms: i64,
    /// Wall-clock end, milliseconds since the Unix epoch.
    pub ends_ms: i64,
    /// Intended length of the window.
    pub duration_ms: i64,
    /// Time the GUI has actually been running inside the window, saved about
    /// once a minute.
    pub elapsed_ms: i64,
    /// What `silent_mode` was before the window, restored when it ends.
    /// `None` is "unchosen" and is restored as unchosen, not as `Off`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub previous_mode: Option<SilentMode>,
}

impl Learning {
    /// A window starting at `now_ms` lasting `duration_ms`, bounded by
    /// [`LEARNING_MAX_MS`] (a negative length is an already-over window).
    pub fn begin(now_ms: i64, duration_ms: i64, previous_mode: Option<SilentMode>) -> Self {
        Self {
            started_ms: now_ms,
            ends_ms: now_ms.saturating_add(duration_ms),
            duration_ms,
            elapsed_ms: 0,
            previous_mode,
        }
        .clamped()
    }

    /// The same window forced inside the limits: never longer than
    /// [`LEARNING_MAX_MS`], never ending later than `started_ms` plus that.
    /// Any negative figure makes it an already-over window (zero length), so
    /// a damaged file ends learning instead of extending it.
    pub fn clamped(&self) -> Self {
        if [
            self.started_ms,
            self.ends_ms,
            self.duration_ms,
            self.elapsed_ms,
        ]
        .iter()
        .any(|v| *v < 0)
        {
            return Self {
                duration_ms: 0,
                elapsed_ms: 0,
                ..self.clone()
            };
        }
        Self {
            duration_ms: self.duration_ms.min(LEARNING_MAX_MS),
            ends_ms: self
                .ends_ms
                .min(self.started_ms.saturating_add(LEARNING_MAX_MS)),
            ..self.clone()
        }
    }
}

impl Settings {
    /// The duration token to use, always a known one.
    pub fn duration_token(&self) -> &'static str {
        normalize_duration(&self.default_duration)
    }

    /// The mode in force: not chosen acts as `Off`.
    pub fn effective_silent_mode(&self) -> SilentMode {
        self.silent_mode.unwrap_or_default()
    }
}

const MAX_SETTINGS_BYTES: u64 = 1024 * 1024;

/// Bound allocation and reject special files using metadata from the opened
/// descriptor. O_NONBLOCK prevents even opening a FIFO from waiting for a writer;
/// O_NOFOLLOW prevents a settings symlink from redirecting reads elsewhere.
fn read_settings_body(path: &Path) -> std::io::Result<String> {
    use std::io::{Error, ErrorKind, Read};
    let file = crate::logging::open_no_follow(path, std::fs::OpenOptions::new().read(true))?;
    let metadata = file.metadata()?;
    if !metadata.is_file() || metadata.len() > MAX_SETTINGS_BYTES {
        return Err(Error::new(ErrorKind::InvalidData, "invalid settings file"));
    }
    let mut body = String::new();
    file.take(MAX_SETTINGS_BYTES + 1)
        .read_to_string(&mut body)?;
    if body.len() as u64 > MAX_SETTINGS_BYTES {
        return Err(Error::new(
            ErrorKind::InvalidData,
            "settings file too large",
        ));
    }
    Ok(body)
}

/// Read persisted settings, degrading to defaults on invalid, oversized or
/// nonregular files. Call off the GUI thread except for explicit transactions.
pub fn read_settings(path: &Path) -> Settings {
    let settings: Settings = read_settings_body(path)
        .ok()
        .and_then(|body| serde_json::from_str(&body).ok())
        .unwrap_or_default();
    Settings {
        learning: settings.learning.as_ref().map(Learning::clamped),
        ip_research: settings.ip_research.sanitized(),
        ..settings
    }
}

/// Persist `settings` as pretty-printed JSON, into an owner-only directory it
/// creates or re-checks (0700), as an owner-only file (0600).
pub fn write_settings(path: &Path, settings: &Settings) -> std::io::Result<()> {
    let settings = Settings {
        ip_research: settings.ip_research.sanitized(),
        ..settings.clone()
    };
    let body = serde_json::to_string_pretty(&settings)
        .unwrap_or_else(|_| "{\"rdap_enabled\":false}".to_string());
    // Re-checks the directory on every write (#170): the cached no-HOME root
    // check can go stale if `/tmp/snitchwatch-<uid>` is recreated meanwhile.
    crate::private_files::write_private(path, body.as_bytes())
}

/// Convenience read for the one flag `PendingInsight::lookup` needs, without
/// callers having to know the full [`Settings`] shape.
pub fn read_rdap_enabled(path: &Path) -> bool {
    read_settings(path).rdap_enabled
}

#[cfg(test)]
mod tests {
    use super::*;

    fn custom_provider(id: &str, template: &str) -> CustomProviderDefinition {
        CustomProviderDefinition {
            id: id.to_string(),
            name: "Custom provider".to_string(),
            template: template.to_string(),
            supports_ipv4: true,
            supports_ipv6: false,
        }
    }

    #[test]
    fn ip_research_import_disables_ipv6_only_custom_providers() {
        let mut provider = custom_provider("v6-only", "https://example.com/{ip}");
        provider.supports_ipv4 = false;
        provider.supports_ipv6 = true;
        let research = IpResearchSettings {
            custom_definitions: vec![provider],
            enabled_provider_ids: vec!["v6-only".into()],
            ..IpResearchSettings::default()
        };
        let loaded: IpResearchSettings =
            serde_json::from_str(&serde_json::to_string(&research).unwrap()).unwrap();
        assert_eq!(loaded.custom_definitions.len(), 1);
        assert!(loaded.enabled_provider_ids.is_empty());
        assert!(research.sanitized().enabled_provider_ids.is_empty());
    }

    #[test]
    fn ip_research_display_names_reject_markup_format_and_line_controls() {
        for name in [
            "<b>Office</b>",
            "Office &lt;trusted&gt;",
            "Office\nReports",
            "Office\rReports",
            "Office\tReports",
            "Office\u{202e}Reports",
            "Office\u{2066}Reports",
            "Office\u{200f}Reports",
            "Office\u{200b}Reports",
            "Office\u{00ad}Reports",
            "Office\u{feff}Reports",
            "Office\u{2028}Reports",
            "Office\u{2029}Reports",
            "Office\u{e0001}Reports",
        ] {
            let mut provider = custom_provider("office", "https://example.com/{ip}");
            provider.name = name.into();
            let research = IpResearchSettings {
                custom_definitions: vec![provider],
                enabled_provider_ids: vec!["office".into()],
                ..IpResearchSettings::default()
            };
            let loaded: IpResearchSettings =
                serde_json::from_str(&serde_json::to_string(&research).unwrap()).unwrap();
            assert!(loaded.custom_definitions.is_empty(), "accepted {name:?}");
            assert!(loaded.enabled_provider_ids.is_empty());
            assert!(research.sanitized().custom_definitions.is_empty());
        }
        let mut provider = custom_provider("office", "https://example.com/{ip}");
        provider.name = "Büro 東京 / office-1 (reports)".into();
        let research = IpResearchSettings {
            custom_definitions: vec![provider],
            ..IpResearchSettings::default()
        };
        assert_eq!(
            research.sanitized().custom_definitions,
            research.custom_definitions
        );
    }

    #[test]
    fn settings_reader_rejects_nonregular_symlink_and_oversized_files() {
        use std::os::unix::ffi::OsStrExt;
        let dir = tempfile::tempdir().unwrap();
        let pipe = dir.path().join("settings.json");
        let name = std::ffi::CString::new(pipe.as_os_str().as_bytes()).unwrap();
        // SAFETY: name is a valid NUL-terminated path owned for this call.
        assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
        let (send, recv) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            send.send(read_settings_body(&pipe).is_err()).unwrap();
        });
        assert!(
            recv.recv_timeout(std::time::Duration::from_secs(2))
                .unwrap(),
            "FIFO without a writer must be rejected without waiting"
        );
        assert!(read_settings_body(dir.path()).is_err());
        let regular = dir.path().join("regular.json");
        std::fs::write(&regular, br#"{"rdap_enabled":true}"#).unwrap();
        assert!(read_settings(&regular).rdap_enabled);
        let link = dir.path().join("link.json");
        std::os::unix::fs::symlink(&regular, &link).unwrap();
        assert!(read_settings_body(&link).is_err());
        std::fs::OpenOptions::new()
            .write(true)
            .open(&regular)
            .unwrap()
            .set_len(MAX_SETTINGS_BYTES + 1)
            .unwrap();
        assert!(read_settings_body(&regular).is_err());
        assert!(!read_settings(&regular).rdap_enabled);
    }

    #[test]
    fn ip_research_defaults_and_old_settings_keep_every_provider_off() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        assert_eq!(
            read_settings(&path).ip_research,
            IpResearchSettings::default()
        );
        for body in [
            "{}",
            r#"{"rdap_enabled":true,"default_duration":"until_restart","silent_mode":"deny"}"#,
        ] {
            std::fs::write(&path, body).unwrap();
            let settings = read_settings(&path);
            assert_eq!(settings.ip_research, IpResearchSettings::default());
            if body != "{}" {
                assert!(settings.rdap_enabled);
                assert_eq!(settings.default_duration, "until_restart");
                assert_eq!(settings.silent_mode, Some(SilentMode::Deny));
            }
        }
    }

    #[test]
    fn ip_research_load_drops_invalid_custom_definitions_and_unknown_ids() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        std::fs::write(
            &path,
            r#"{"rdap_enabled":true,"ip_research":{"schema_version":1,
                "enabled_provider_ids":["unknown","valid","invalid","no-family","hurricane-electric","valid"],
                "custom_definitions":[
                    {"id":"valid","name":"Custom","template":"https://example.com/ip/{ip}"},
                    {"id":"invalid","name":"Invalid","template":"http://example.com/{ip}"},
                    {"id":"no-family","name":"Unavailable","template":"https://example.com/{ip}","supports_ipv4":false},
                    {"id":"missing-fields"},
                    {"id":"abuseipdb","name":"Collision","template":"https://example.com/{ip}"}
                ]}}"#,
        )
        .unwrap();
        let settings = read_settings(&path);
        assert!(settings.rdap_enabled);
        assert_eq!(
            settings.ip_research.enabled_provider_ids,
            ["valid", "hurricane-electric"]
        );
        assert_eq!(settings.ip_research.custom_definitions.len(), 2);
        assert!(settings.ip_research.custom_definitions[0].supports_ipv4);
        assert!(!settings.ip_research.custom_definitions[0].supports_ipv6);
    }

    #[test]
    fn ip_research_save_revalidates_custom_definitions_and_preserves_rdap() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        let mut settings = Settings {
            rdap_enabled: true,
            ..Settings::default()
        };
        settings.ip_research.custom_definitions = vec![
            custom_provider("valid", "https://example.com/{ip}"),
            custom_provider("invalid", "https://localhost/{ip}"),
            custom_provider("duplicate", "https://example.com/{ip}"),
            custom_provider("duplicate", "https://other.com/{ip}"),
        ];
        settings.ip_research.enabled_provider_ids =
            vec!["valid".into(), "invalid".into(), "duplicate".into()];
        write_settings(&path, &settings).unwrap();
        let loaded = read_settings(&path);
        assert!(loaded.rdap_enabled);
        assert_eq!(loaded.ip_research.enabled_provider_ids, ["valid"]);
        assert_eq!(loaded.ip_research.custom_definitions.len(), 1);
        let body = std::fs::read_to_string(&path).unwrap();
        assert!(!body.contains("localhost"));
        assert!(!body.contains("duplicate"));
        assert_eq!(
            loaded.ip_research.schema_version,
            IP_RESEARCH_SCHEMA_VERSION
        );
    }

    #[test]
    fn ip_research_unknown_schema_and_malformed_section_fail_closed_independently() {
        for research in [
            serde_json::json!({"schema_version": 999, "enabled_provider_ids": ["abuseipdb"]}),
            serde_json::json!({"enabled_provider_ids": ["abuseipdb"]}),
            serde_json::json!({"schema_version": 1, "custom_definitions": "invalid"}),
            serde_json::Value::Null,
        ] {
            let settings: Settings = serde_json::from_value(serde_json::json!({
                "rdap_enabled": true,
                "default_duration": "until_restart",
                "ip_research": research,
            }))
            .unwrap();
            assert!(settings.rdap_enabled);
            assert_eq!(settings.default_duration, "until_restart");
            assert_eq!(settings.ip_research, IpResearchSettings::default());
        }
    }

    #[test]
    fn read_settings_defaults_to_rdap_disabled_when_file_missing() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("settings.json");
        assert_eq!(read_settings(&p), Settings::default());
        assert!(!read_rdap_enabled(&p));
    }

    #[test]
    fn read_settings_defaults_to_rdap_disabled_when_file_malformed() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("settings.json");
        std::fs::write(&p, "not json").unwrap();
        assert_eq!(read_settings(&p), Settings::default());
    }

    #[test]
    fn write_then_read_settings_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("nested").join("settings.json");
        write_settings(
            &p,
            &Settings {
                rdap_enabled: true,
                ..Settings::default()
            },
        )
        .unwrap();
        assert!(read_rdap_enabled(&p));
    }

    /// #170: a settings write re-checks its directory: a foreign-owned one is
    /// refused and nothing lands in it; a symlinked file isn't followed.
    #[test]
    fn write_settings_refuses_a_foreign_dir_and_a_symlinked_file() {
        let (foreign, _guard) = crate::private_files::foreign_owned_dir();
        let p = foreign.join("settings.json");
        assert!(write_settings(&p, &Settings::default()).is_err());
        assert!(!p.exists());

        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("target");
        std::fs::write(&target, "keep").unwrap();
        let link = dir.path().join("settings.json");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        assert!(write_settings(&link, &Settings::default()).is_err());
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "keep");
    }

    #[test]
    fn write_settings_overwrites_existing_file() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("settings.json");
        write_settings(
            &p,
            &Settings {
                rdap_enabled: true,
                ..Settings::default()
            },
        )
        .unwrap();
        write_settings(
            &p,
            &Settings {
                rdap_enabled: false,
                ..Settings::default()
            },
        )
        .unwrap();
        assert!(!read_rdap_enabled(&p));
    }

    #[test]
    fn read_settings_tolerates_a_partial_json_object() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("settings.json");
        std::fs::write(&p, "{}").unwrap();
        assert_eq!(read_settings(&p), Settings::default());
    }

    #[test]
    fn an_old_file_gets_a_remembering_default_and_no_silent_choice() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("settings.json");
        std::fs::write(&p, r#"{"rdap_enabled":true}"#).unwrap();
        let settings = read_settings(&p);
        assert!(settings.rdap_enabled);
        assert_eq!(settings.duration_token(), "forever");
        assert_eq!(settings.silent_mode, None);
        assert_eq!(settings.effective_silent_mode(), SilentMode::Off);
    }

    #[test]
    fn duration_and_silent_mode_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("settings.json");
        let settings = Settings {
            default_duration: "until_restart".into(),
            silent_mode: Some(SilentMode::Deny),
            ..Settings::default()
        };
        write_settings(&p, &settings).unwrap();
        assert_eq!(read_settings(&p), settings);
        assert!(std::fs::read_to_string(&p)
            .unwrap()
            .contains("\"silent_mode\": \"deny\""));
    }

    #[test]
    fn an_unchosen_silent_mode_is_not_written() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("settings.json");
        write_settings(&p, &Settings::default()).unwrap();
        assert!(!std::fs::read_to_string(&p).unwrap().contains("silent_mode"));
    }

    #[test]
    fn a_garbled_duration_falls_back_to_forever_and_the_old_token_is_renamed() {
        let with = |d: &str| Settings {
            default_duration: d.into(),
            ..Settings::default()
        };
        assert_eq!(with("bogus").duration_token(), "forever");
        assert_eq!(with("").duration_token(), "forever");
        assert_eq!(with("until_quit").duration_token(), "until_restart");
        for token in DURATION_TOKENS {
            assert_eq!(with(token).duration_token(), token);
        }
    }

    #[test]
    fn silent_mode_tokens_round_trip_and_reject_unknown() {
        for mode in [SilentMode::Off, SilentMode::Allow, SilentMode::Deny] {
            assert_eq!(SilentMode::from_token(mode.token()), Some(mode));
        }
        assert_eq!(SilentMode::from_token("deny "), None);
        assert_eq!(SilentMode::from_token(""), None);
    }

    fn window() -> Learning {
        Learning {
            started_ms: 1_000,
            ends_ms: 1_000 + LEARNING_DEFAULT_MS,
            duration_ms: LEARNING_DEFAULT_MS,
            elapsed_ms: 60_000,
            previous_mode: Some(SilentMode::Deny),
        }
    }

    #[test]
    fn an_old_file_has_no_learning_window() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("settings.json");
        std::fs::write(&p, r#"{"rdap_enabled":true,"silent_mode":"deny"}"#).unwrap();
        let settings = read_settings(&p);
        assert_eq!(settings.learning, None);
        assert_eq!(settings.silent_mode, Some(SilentMode::Deny));
        write_settings(&p, &settings).unwrap();
        assert!(!std::fs::read_to_string(&p).unwrap().contains("learning"));
    }

    #[test]
    fn a_learning_window_round_trips_including_an_unchosen_previous_mode() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("settings.json");
        for previous_mode in [None, Some(SilentMode::Off), Some(SilentMode::Deny)] {
            let settings = Settings {
                silent_mode: Some(SilentMode::Allow),
                learning: Some(Learning {
                    previous_mode,
                    ..window()
                }),
                ..Settings::default()
            };
            write_settings(&p, &settings).unwrap();
            assert_eq!(read_settings(&p), settings);
        }
    }

    #[test]
    fn a_hostile_file_cannot_create_a_longer_window() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("settings.json");
        std::fs::write(
            &p,
            r#"{"silent_mode":"allow","learning":{"started_ms":5,"ends_ms":9223372036854775807,
               "duration_ms":9223372036854775807,"elapsed_ms":0}}"#,
        )
        .unwrap();
        let learning = read_settings(&p).learning.unwrap();
        assert_eq!(learning.duration_ms, LEARNING_MAX_MS);
        assert_eq!(learning.ends_ms, 5 + LEARNING_MAX_MS);
        assert_eq!(learning.previous_mode, None);
    }

    #[test]
    fn negative_figures_make_an_already_over_window() {
        for hostile in [
            Learning {
                duration_ms: -1,
                ..window()
            },
            Learning {
                ends_ms: -1,
                ..window()
            },
            Learning {
                started_ms: -1,
                ..window()
            },
            Learning {
                elapsed_ms: -1,
                ..window()
            },
        ] {
            let clamped = hostile.clamped();
            assert_eq!(clamped.duration_ms, 0, "{hostile:?}");
            assert!(clamped.elapsed_ms >= clamped.duration_ms);
        }
    }

    #[test]
    fn begin_clamps_the_length_and_survives_extreme_input() {
        let l = Learning::begin(1_000, LEARNING_DEFAULT_MS, None);
        assert_eq!(
            (l.started_ms, l.ends_ms, l.elapsed_ms),
            (1_000, 1_000 + LEARNING_DEFAULT_MS, 0)
        );
        let long = Learning::begin(1_000, i64::MAX, Some(SilentMode::Off));
        assert_eq!(long.duration_ms, LEARNING_MAX_MS);
        assert_eq!(long.ends_ms, 1_000 + LEARNING_MAX_MS);
        let late = Learning::begin(i64::MAX, LEARNING_MAX_MS, None);
        assert_eq!(late.ends_ms, i64::MAX);
        assert_eq!(Learning::begin(1_000, -5, None).duration_ms, 0);
    }
}
