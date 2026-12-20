//! The GUI accepts only this supportBundleV1 schema, independently of the
//! bridge-side allowlist. There are no generic nested values or free strings.
use serde_json::{Map, Value};

#[derive(Clone, Copy)]
enum Rule {
    UInt,
    Int,
    Bool,
    MaybeUInt,
    Version,
    Enum(&'static [&'static str], bool),
    Object(&'static [(&'static str, Rule)]),
    MaybeObject(&'static [(&'static str, Rule)]),
    Array(&'static Rule, usize),
    Capabilities,
    Profile,
    Correlation,
}

use Rule::*;

const BRIDGE: Rule = Object(&[
    ("version", Version),
    ("mode", Enum(&["system", "user", "dev"], false)),
    ("capabilities", Capabilities),
    ("uptimeSecs", UInt),
]);
const MONITOR: Rule = Enum(&["ebpf", "proc", "audit"], true);
const CHECK: Rule = Object(&[
    (
        "kind",
        Enum(
            &[
                "daemon_reachable",
                "firewall_running",
                "ebpf_support",
                "nftables_support",
            ],
            false,
        ),
    ),
    ("status", Enum(&["ok", "unknown", "failed"], false)),
]);
const DAEMON: Rule = Object(&[
    ("connected", Bool),
    ("version", Version),
    (
        "policy",
        Object(&[("refuseSourceNetwork", Bool), ("daemonVersion", Version)]),
    ),
    (
        "monitor",
        Object(&[
            ("configured", MONITOR),
            ("active", MONITOR),
            ("fallback", Bool),
        ]),
    ),
    ("checks", Array(&CHECK, 4)),
    (
        "statistics",
        MaybeObject(&[
            ("uptime", UInt),
            ("dnsResponses", UInt),
            ("rules", UInt),
            ("connections", UInt),
            ("ignored", UInt),
            ("accepted", UInt),
            ("dropped", UInt),
            ("ruleHits", UInt),
            ("ruleMisses", UInt),
        ]),
    ),
    ("lastPingAgoMs", MaybeUInt),
]);
const LOG: Rule = Object(&[
    ("atMs", UInt),
    ("level", Enum(&["INFO", "WARN", "ERROR"], false)),
    (
        "target",
        Enum(&["snitchwatch_bridge::daemon_commands"], false),
    ),
    (
        "file",
        Enum(&["crates/snitchwatch-bridge/src/daemon_commands.rs"], false),
    ),
    ("line", UInt),
    (
        "message",
        Enum(
            &[
                "daemon command sent",
                "daemon reply",
                "applying a daemon OK that arrived after its timeout",
                "applying a daemon ERROR that arrived after its timeout",
                "ignoring a late daemon reply",
                "ignoring a reply for an unknown command",
            ],
            false,
        ),
    ),
    (
        "fields",
        Object(&[
            ("corr", Correlation),
            ("conn", UInt),
            ("notif", Int),
            ("row", Correlation),
            ("ok", Bool),
            ("elapsedMs", UInt),
            ("missed", UInt),
            (
                "kind",
                Enum(
                    &[
                        "NONE",
                        "ENABLE_INTERCEPTION",
                        "DISABLE_INTERCEPTION",
                        "ENABLE_FIREWALL",
                        "DISABLE_FIREWALL",
                        "RELOAD_FW_RULES",
                        "CHANGE_CONFIG",
                        "ENABLE_RULE",
                        "DISABLE_RULE",
                        "DELETE_RULE",
                        "CHANGE_RULE",
                        "LOG_LEVEL",
                        "STOP",
                        "TASK_START",
                        "TASK_STOP",
                        "UNKNOWN",
                    ],
                    false,
                ),
            ),
        ]),
    ),
]);
const ROOT: Rule = Object(&[
    ("bridge", BRIDGE),
    ("daemon", DAEMON),
    (
        "transport",
        Object(&[("guiSessions", UInt), ("grpcPeerTrusted", Bool)]),
    ),
    (
        "history",
        Object(&[
            ("health", Enum(&["ready", "off", "unavailable"], false)),
            ("enabled", Bool),
            ("retentionDays", MaybeUInt),
            ("budgetMib", MaybeUInt),
            ("gapRows24h", MaybeUInt),
        ]),
    ),
    (
        "profiles",
        Object(&[
            ("count", UInt),
            ("active", Profile),
            ("auditPersistent", Bool),
            ("transitions24h", UInt),
        ]),
    ),
    (
        "blocklists",
        Object(&[
            ("subscriptions", UInt),
            (
                "statuses",
                Object(&[("ok", UInt), ("failed", UInt), ("pending", UInt)]),
            ),
        ]),
    ),
    (
        "commands",
        Object(&[
            ("sent24h", UInt),
            ("refused24h", UInt),
            ("timedOut24h", UInt),
        ]),
    ),
    ("logRing", Array(&LOG, 500)),
    (
        "redaction",
        Object(&[
            (
                "rulesVersion",
                Enum(&[snitchwatch_bridge::redact::RULES_VERSION], false),
            ),
            ("redactions", UInt),
        ]),
    ),
    ("truncated", Bool),
]);

pub(super) fn project(raw: &Value) -> Option<Value> {
    let mut section = apply(raw, ROOT)?;
    if !section["bridge"].is_object() || !section["daemon"].is_object() {
        return None;
    }
    // A newer bridge can mark new messages. Retain only records this client
    // can identify completely, and tell the preview that some were omitted.
    let entries = section["logRing"].as_array_mut()?;
    let received = raw["logRing"].as_array()?.len();
    entries.retain(|entry| {
        entry["message"].is_string()
            && entry["file"].is_string()
            && entry["target"].is_string()
            && entry["level"].is_string()
            && entry["atMs"].is_number()
            && entry["line"].is_number()
            && entry["fields"].is_object()
    });
    if entries.len() != received {
        section["truncated"] = Value::Bool(true);
    }
    Some(section)
}

fn apply(value: &Value, rule: Rule) -> Option<Value> {
    match rule {
        UInt => value.as_u64().map(Value::from),
        Int => value
            .as_i64()
            .map(Value::from)
            .or_else(|| value.as_u64().map(Value::from)),
        Bool => value.as_bool().map(Value::from),
        MaybeUInt if value.is_null() => Some(Value::Null),
        MaybeUInt => apply(value, UInt),
        Version if value.is_null() => Some(Value::Null),
        Version => version(value.as_str()?).map(Value::from),
        Enum(_, true) if value.is_null() => Some(Value::Null),
        Enum(allowed, _) => value
            .as_str()
            .filter(|token| allowed.contains(token))
            .map(Value::from),
        MaybeObject(_) if value.is_null() => Some(Value::Null),
        Object(fields) | MaybeObject(fields) => {
            let object = value.as_object()?;
            let mut result = Map::new();
            for &(key, rule) in fields {
                if let Some(value) = object.get(key).and_then(|item| apply(item, rule)) {
                    result.insert(key.to_owned(), value);
                }
            }
            Some(Value::Object(result))
        }
        Array(item, limit) => Some(Value::Array(
            value
                .as_array()?
                .iter()
                .take(limit)
                .filter_map(|element| apply(element, *item))
                .collect(),
        )),
        Capabilities => Some(serde_json::json!(capabilities(
            value.as_array()?.iter().filter_map(Value::as_str)
        ))),
        Profile if value.is_null() => Some(Value::Null),
        Profile => value
            .as_str()
            .filter(|label| {
                label.strip_prefix("p:").is_some_and(|hex| {
                    hex.len() == 32 && hex.bytes().all(|byte| byte.is_ascii_hexdigit())
                })
            })
            .map(Value::from),
        Correlation => value
            .as_str()
            .filter(|value| {
                (1..=64).contains(&value.len())
                    && value
                        .bytes()
                        .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
            })
            .map(Value::from),
    }
}

pub(super) fn capabilities<I, S>(provided: I) -> Vec<String>
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let allowed = snitchwatch_bridge::bridge_capabilities::for_services(true, true);
    let mut result = Vec::new();
    for value in provided {
        let value = value.as_ref();
        if allowed.iter().any(|allowed| allowed == value)
            && !result.iter().any(|seen| seen == value)
        {
            result.push(value.to_owned());
        }
    }
    result
}

pub(super) fn version(value: &str) -> Option<&str> {
    let mut pieces = value.split('.');
    if !(1..=32).contains(&value.len()) || pieces.clone().count() < 2 || pieces.clone().count() > 3
    {
        return None;
    }
    pieces
        .all(|part| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit()))
        .then_some(value)
}
