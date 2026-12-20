//! Bounded, in-memory capture of explicitly reviewed bridge events.
use std::{
    collections::{BTreeMap, VecDeque},
    fmt::{self, Write as _},
    sync::{Arc, Mutex, OnceLock},
    time::{SystemTime, UNIX_EPOCH},
};

use serde::Serialize;
use serde_json::{Number, Value};
use snitchwatch_proto::protocol::Action;
use tracing::{
    field::{Field, Visit},
    Event, Metadata,
};

const CAPACITY: usize = 500;
const MESSAGE_LIMIT: usize = 200;
static GLOBAL: OnceLock<LogRing> = OnceLock::new();

pub const FIELDS: &[&str] = &[
    "corr",
    "conn",
    "notif",
    "row",
    "ok",
    "elapsedMs",
    "missed",
    "kind",
    "error_kind",
];

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LogEntry {
    pub at_ms: u64,
    pub level: &'static str,
    pub target: &'static str,
    pub file: &'static str,
    pub line: u32,
    pub message: String,
    pub fields: BTreeMap<&'static str, Value>,
}

#[derive(Clone, Default)]
pub struct LogRing(Arc<Mutex<VecDeque<LogEntry>>>);

impl LogRing {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn global() -> &'static Self {
        GLOBAL.get_or_init(Self::new)
    }

    pub fn snapshot(&self) -> Vec<LogEntry> {
        self.0
            .lock()
            .map_or_else(|_| Vec::new(), |items| items.iter().cloned().collect())
    }

    /// Only needed by the capture layer's per-layer filter.
    pub fn marked_callsite(metadata: &Metadata<'_>) -> bool {
        metadata.is_event()
            && metadata.fields().field("ring").is_some()
            && (metadata.target() == "snitchwatch_bridge"
                || metadata.target().starts_with("snitchwatch_bridge::")
                || metadata.target() == "snitchwatch_bridge_cli"
                || metadata.target().starts_with("snitchwatch_bridge_cli::"))
    }

    pub fn record(&self, event: &Event<'_>) {
        let metadata = event.metadata();
        if !Self::marked_callsite(metadata) {
            return;
        }
        let (Some(file), Some(line)) = (metadata.file(), metadata.line()) else {
            return;
        };
        let mut marker = Marked::default();
        event.record(&mut marker);
        if !marker.0 {
            return;
        }
        let mut captured = Capture::default();
        event.record(&mut captured);
        let Some(message) = captured.message else {
            return;
        };
        let message = crate::redact::redact_text(&message.text, None);
        if let Ok(mut items) = self.0.lock() {
            if items.len() == CAPACITY {
                items.pop_front();
            }
            items.push_back(LogEntry {
                at_ms: SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .map_or(0, |duration| {
                        u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
                    }),
                level: metadata.level().as_str(),
                target: metadata.target(),
                file,
                line,
                message: message.chars().take(MESSAGE_LIMIT).collect(),
                fields: captured.fields,
            });
        }
    }
}

#[derive(Default)]
struct Marked(bool);

impl Visit for Marked {
    fn record_bool(&mut self, field: &Field, value: bool) {
        if field.name() == "ring" {
            self.0 = value;
        }
    }

    fn record_debug(&mut self, _: &Field, _: &dyn fmt::Debug) {}
}

#[derive(Default)]
struct Capture {
    message: Option<Message>,
    fields: BTreeMap<&'static str, Value>,
}

impl Capture {
    fn field(&mut self, field: &Field, value: impl FnOnce() -> Value) {
        if let Some(&name) = FIELDS.iter().find(|&&name| name == field.name()) {
            self.fields.insert(name, value());
        }
    }
}

impl Visit for Capture {
    fn record_bool(&mut self, field: &Field, value: bool) {
        self.field(field, || value.into());
    }

    fn record_i64(&mut self, field: &Field, value: i64) {
        self.field(field, || value.into());
    }

    fn record_u64(&mut self, field: &Field, value: u64) {
        self.field(field, || value.into());
    }

    fn record_i128(&mut self, field: &Field, value: i128) {
        if let Some(number) = Number::from_i128(value) {
            self.field(field, || number.into());
        }
    }

    fn record_u128(&mut self, field: &Field, value: u128) {
        if let Some(number) = Number::from_u128(value) {
            self.field(field, || number.into());
        }
    }

    fn record_f64(&mut self, field: &Field, value: f64) {
        if let Some(number) = Number::from_f64(value) {
            self.field(field, || number.into());
        }
    }

    fn record_str(&mut self, field: &Field, value: &str) {
        if field.name() == "message" {
            let mut message = Message::default();
            let _ = message.write_str(value);
            self.message = Some(message);
        } else if (1..=64).contains(&value.len())
            && value
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
        {
            self.field(field, || value.into());
        }
    }

    fn record_debug(&mut self, field: &Field, value: &dyn fmt::Debug) {
        // Tracing sends the message's format_args through Debug. The source
        // guard restricts marked messages to literals without placeholders.
        if field.name() == "message" {
            let mut message = Message::default();
            let _ = write!(message, "{value:?}");
            self.message = Some(message);
        }
    }
}

#[derive(Default)]
struct Message {
    text: String,
    chars: usize,
}

impl fmt::Write for Message {
    fn write_str(&mut self, value: &str) -> fmt::Result {
        for ch in value.chars().take(MESSAGE_LIMIT - self.chars) {
            self.text.push(ch);
            self.chars += 1;
        }
        Ok(())
    }
}

mod sealed {
    pub trait Sealed {}
    impl Sealed for Option<snitchwatch_proto::protocol::Action> {}
}

/// Static field values supplied by reviewed enums.
pub(crate) trait RingStr: sealed::Sealed {
    fn ring_str(&self) -> &'static str;
}

impl RingStr for Option<Action> {
    fn ring_str(&self) -> &'static str {
        self.map_or("UNKNOWN", |action| action.as_str_name())
    }
}
