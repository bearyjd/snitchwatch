//! Compare two adjacent periods of recorded history. A difference is an
//! observation about these records, never evidence of an application update.
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::io::{self, Write};
use std::net::IpAddr;

mod digest;

use digest::Digest;

const DAY_MS: i64 = 86_400_000;
const MAX_PAGES: usize = 200;
const MAX_ROWS: usize = 10_000;
const MAX_BYTES: usize = 16 * 1024 * 1024;
const MAX_FINDINGS: usize = 100;
const MAX_SAMPLES: usize = 3;
const MAX_TEXT: usize = 512;

const COVERAGE: &str =
    "Differences are relative to available records only. Missing history may explain them.";
const UNKNOWN: &str = "Some history coverage is unknown.";
const GAP: &str = "History has a reported gap in the comparison period.";
const FLOOR: &str = "Recorded or retained history does not cover the full comparison period.";
const PARTIAL: &str = "The bridge returned partial history pages.";
const LIMIT: &str = "The comparison stopped at its scan limit.";
const MALFORMED: &str = "Some history data was malformed and could not be used.";
const TRUNCATED: &str = "Truncated records were omitted.";
const DUPLICATE: &str = "Duplicate or possibly duplicate records were omitted.";
const MISSING: &str = "Some records lack an application, destination, or protocol and port.";
const INCOMPLETE: &str = "The scan did not reach the start of the comparison period.";

pub(crate) struct Scan {
    now: i64,
    recent_start: i64,
    baseline_start: i64,
    generation: Option<String>,
    cursor: Option<(i64, i64)>,
    pages: usize,
    bytes: usize,
    seen: BTreeSet<i64>,
    rows: Vec<Row>,
    warnings: BTreeSet<&'static str>,
    done: bool,
    complete: bool,
    digest: Digest,
}

struct Row {
    recent: bool,
    app: Option<String>,
    destination: Option<String>,
    port: Option<String>,
    denied: bool,
    repeats: u32,
    sample: Value,
}

#[derive(Clone, Copy, Eq, Ord, PartialEq, PartialOrd)]
enum Kind {
    App,
    Destination,
    Port,
    Denial,
}

impl Kind {
    fn wire(self) -> &'static str {
        match self {
            Self::App => "app",
            Self::Destination => "destination",
            Self::Port => "port",
            Self::Denial => "denial",
        }
    }
}

#[derive(Default)]
struct Finding<'a> {
    count: u64,
    events: Vec<&'a Value>,
}

#[derive(Default)]
struct Previous<'a> {
    destinations: BTreeSet<&'a str>,
    ports: BTreeSet<&'a str>,
}

impl Scan {
    pub(crate) fn new(now_ms: i64, days: i32) -> Self {
        let span = i64::from(days.clamp(1, 90)) * DAY_MS;
        let mut warnings = BTreeSet::new();
        if !(1..=90).contains(&days) {
            warnings.insert("The comparison period was limited to 1–90 days.");
        }
        Self {
            now: now_ms,
            recent_start: now_ms.saturating_sub(span),
            baseline_start: now_ms.saturating_sub(2 * span),
            generation: None,
            cursor: None,
            pages: 0,
            bytes: 0,
            seen: BTreeSet::new(),
            rows: Vec::new(),
            warnings,
            done: false,
            complete: false,
            digest: Digest::new(now_ms.saturating_sub(span), now_ms),
        }
    }

    pub(crate) fn push(&mut self, page: &Value) -> Result<bool, String> {
        if self.done {
            return Ok(true);
        }
        let mut size = Size {
            remaining: MAX_BYTES - self.bytes,
        };
        if serde_json::to_writer(&mut size, page).is_err() {
            return Ok(self.stop_at_limit());
        }
        self.bytes = MAX_BYTES - size.remaining;
        self.pages += 1;

        let (Some(events), Some(generation), Some(lo), Some(hi)) = (
            page["events"].as_array(),
            token(&page["generation"]),
            page["window_lo_ms"].as_i64(),
            page["window_hi_ms"].as_i64(),
        ) else {
            return self.bad_page("History returned a malformed comparison page.");
        };
        if lo > hi || self.generation.as_ref().is_some_and(|g| g != &generation) {
            return self.bad_page("History changed during the comparison.");
        }
        if page["at_head"].as_bool() != Some(self.pages == 1) {
            return self.bad_page("The comparison did not receive the expected history page.");
        }
        let end = page["end"].as_str();
        let next = if end == Some("More") {
            let cursor = &page["next_cursor"];
            let (Some(ts), Some(id)) = (cursor["tsMs"].as_i64(), cursor["id"].as_i64()) else {
                return self.bad_page("History did not provide a usable continuation.");
            };
            if token(&cursor["generation"]).as_ref() != Some(&generation)
                || id <= 0
                || self.cursor.is_some_and(|old| (ts, id) >= old)
            {
                return self.bad_page("History pagination stopped making progress.");
            }
            Some((ts, id))
        } else if matches!(
            end,
            Some("OldestRecorded" | "RetentionFloor" | "RangeStart")
        ) && page["next_cursor"].is_null()
        {
            None
        } else {
            return self.bad_page("History returned an inconsistent continuation.");
        };
        self.generation = Some(generation);
        self.cursor = next;
        self.note_coverage(page, lo, hi);
        self.digest.note_page(page, lo, hi);
        let mut previous = None;
        for event in events {
            if let (Some(ts), Some(id)) = (event["ts_ms"].as_i64(), event["id"].as_i64()) {
                if previous.is_some_and(|key| (ts, id) > key) {
                    return self.bad_page("History events arrived out of order.");
                }
                previous = Some((ts, id));
            }
            if self.seen.len() >= MAX_ROWS {
                return Ok(self.stop_at_limit());
            }
            self.observe(event);
        }

        // Equality does not suffice: another page may contain more events at
        // the same timestamp as the lower boundary.
        if lo < self.baseline_start
            || next.is_some_and(|(ts, _)| ts < self.baseline_start)
            || next.is_none()
        {
            self.complete = lo <= self.baseline_start;
            self.done = true;
        } else if self.pages >= MAX_PAGES || self.bytes >= MAX_BYTES {
            return Ok(self.stop_at_limit());
        }
        Ok(self.done)
    }

    fn note_coverage(&mut self, page: &Value, lo: i64, hi: i64) {
        if self.pages == 1 && hi < self.now {
            self.warnings.insert(UNKNOWN);
        }
        if !page["partial"].is_null() {
            self.warnings.insert(PARTIAL);
        }
        if (page["end"] == "RetentionFloor" || page["end"] == "OldestRecorded")
            && lo > self.baseline_start
        {
            self.warnings.insert(FLOOR);
        }
        let overlaps = |item: &Value| {
            item["start_ms"]
                .as_i64()
                .zip(item["end_ms"].as_i64())
                .filter(|(start, end)| start <= end)
                .map(|(start, end)| start <= self.now && end >= self.baseline_start)
        };
        if let Some(segments) = page["coverage"].as_array().filter(|s| !s.is_empty()) {
            for segment in segments {
                match (overlaps(segment), segment["kind"].as_str()) {
                    (Some(false), _) | (Some(true), Some("Recorded")) => {}
                    (Some(true), Some("BeforeFloor")) => {
                        self.warnings.insert(FLOOR);
                    }
                    (Some(true), Some("Gap")) => {
                        self.warnings.insert(GAP);
                    }
                    _ => {
                        self.warnings.insert(UNKNOWN);
                    }
                }
            }
        } else {
            self.warnings.insert(UNKNOWN);
        }
        if let Some(gaps) = page["gaps"].as_array() {
            if gaps.iter().any(|gap| overlaps(gap) == Some(true)) {
                self.warnings.insert(GAP);
            }
            if gaps.iter().any(|gap| overlaps(gap).is_none()) {
                self.warnings.insert(UNKNOWN);
            }
        } else {
            self.warnings.insert(UNKNOWN);
        }
        let standing = &page["standing"];
        if standing["stock_default_unobservable"] != "No" || standing["no_gui_prompts"] != "No" {
            self.warnings
                .insert("Some default decisions or prompts may be absent from the records.");
        }
    }

    fn observe(&mut self, event: &Value) {
        let (Some(ts), Some(id)) = (
            event["ts_ms"].as_i64(),
            event["id"].as_i64().filter(|id| *id > 0),
        ) else {
            self.warnings.insert(MALFORMED);
            self.digest.mark_limited();
            return;
        };
        if ts < self.baseline_start || ts > self.now {
            return;
        }
        let recent = ts >= self.recent_start;
        if event["possible_duplicate"] == true || !self.seen.insert(id) {
            self.warnings.insert(DUPLICATE);
            if recent {
                self.digest.omit();
            }
            return;
        }
        if event["truncated"] == true {
            self.warnings.insert(TRUNCATED);
            if recent {
                self.digest.omit();
            }
            return;
        }
        let Some(row) = Row::read(event, recent) else {
            self.warnings.insert(MALFORMED);
            if recent {
                self.digest.omit();
            }
            return;
        };
        if recent {
            self.digest.note_event(event, ts);
        }
        if row.app.is_none() || row.destination.is_none() || row.port.is_none() {
            self.warnings.insert(MISSING);
        }
        self.rows.push(row);
    }

    fn stop_at_limit(&mut self) -> bool {
        self.warnings.insert(LIMIT);
        self.digest.mark_limited();
        self.done = true;
        true
    }

    fn bad_page(&mut self, message: &str) -> Result<bool, String> {
        self.warnings.insert(MALFORMED);
        self.done = true;
        Err(message.to_owned())
    }

    pub(crate) fn report(&self) -> Value {
        let (recent, baseline): (Vec<_>, Vec<_>) = self.rows.iter().partition(|row| row.recent);
        let mut previous = BTreeMap::<&str, Previous<'_>>::new();
        for row in &baseline {
            let Some(app) = row.app.as_deref() else {
                continue;
            };
            let previous = previous.entry(app).or_default();
            previous.destinations.extend(row.destination.as_deref());
            previous.ports.extend(row.port.as_deref());
        }
        let baseline_usable = !previous.is_empty();
        let mut denies = BTreeMap::new();
        for row in &recent {
            if let Some(app) = row.app.as_deref().filter(|_| row.denied) {
                *denies.entry(app).or_insert(0u64) += u64::from(row.repeats);
            }
        }
        let mut findings: BTreeMap<_, Finding<'_>> = BTreeMap::new();
        let mut finding_limit = false;
        for row in &recent {
            let Some(app) = row.app.as_deref() else {
                continue;
            };
            let mut add = |kind, value, count| {
                let key = (kind, app, value);
                if findings.len() == MAX_FINDINGS && !findings.contains_key(&key) {
                    finding_limit = true;
                    return;
                }
                let finding = findings.entry(key).or_default();
                finding.count += count;
                if finding.events.len() < MAX_SAMPLES {
                    finding.events.push(&row.sample);
                }
            };
            if row.denied && denies[app] >= 3 {
                add(Kind::Denial, "Denied connections", u64::from(row.repeats));
            }
            if !baseline_usable {
                continue;
            }
            let Some(known) = previous.get(app) else {
                add(Kind::App, app, 1);
                continue;
            };
            if let Some(dst) = row.destination.as_deref() {
                if !known.destinations.is_empty() && !known.destinations.contains(dst) {
                    add(Kind::Destination, dst, 1);
                }
            }
            if let Some(port) = row.port.as_deref() {
                if !known.ports.is_empty() && !known.ports.contains(port) {
                    add(Kind::Port, port, 1);
                }
            }
        }
        let findings: Vec<_> = findings.into_iter()
            .map(|((kind, app, value), finding)| {
                json!({"kind":kind.wire(),"app":app,"value":value,"count":finding.count,"events":finding.events})
            }).collect();
        let mut warnings: Vec<_> = self.warnings.iter().copied().collect();
        if !self.complete {
            warnings.push(INCOMPLETE);
        }
        if !baseline_usable {
            warnings
                .push("There are no usable earlier application records for novelty comparisons.");
        }
        if finding_limit {
            warnings.push("Only a limited number of findings are shown.");
        }
        warnings.push("History excludes traffic suppressed by no-log rules.");
        warnings.push(COVERAGE);
        json!({"recentCount":recent.len(),"baselineCount":baseline.len(),"warnings":warnings,
            "findings":findings,"complete":self.complete,"baselineUsable":baseline_usable,
            "digest":self.digest.report()})
    }
}

impl Row {
    fn read(event: &Value, recent: bool) -> Option<Self> {
        if event["truncated"] != false || event["possible_duplicate"] != false {
            return None;
        }
        let repeats = u32::try_from(event["repeat_count"].as_i64()?)
            .ok()
            .filter(|n| *n > 0)?;
        let action = event["action"].as_str()?;
        let denied = matches!(action, "deny" | "default-deny" | "blocklist");
        if !denied && !matches!(action, "allow" | "default-allow" | "pending-unanswered") {
            return None;
        }
        let mut sample = Map::new();
        for field in [
            "process_path",
            "dst_host",
            "dst_ip",
            "protocol",
            "rule_name",
        ] {
            let value = &event[field];
            if !value.is_null() {
                let text = value.as_str()?;
                if text.len() > MAX_TEXT || text.chars().any(char::is_control) {
                    return None;
                }
            }
            sample.insert(field.to_owned(), value.clone());
        }
        if !event["dst_port"].is_null() && !event["dst_port"].is_i64() {
            return None;
        }
        for field in [
            "id",
            "ts_ms",
            "dst_port",
            "action",
            "repeat_count",
            "truncated",
        ] {
            sample.insert(field.to_owned(), event[field].clone());
        }
        let app = event["process_path"]
            .as_str()
            .filter(|s| !s.trim().is_empty())
            .map(str::to_owned);
        let destination = event["dst_host"].as_str().and_then(host).or_else(|| {
            event["dst_ip"]
                .as_str()?
                .trim()
                .parse::<IpAddr>()
                .ok()
                .map(|ip| ip.to_string())
        });
        let port = event["protocol"].as_str().and_then(|raw| {
            let protocol = raw.trim();
            let port = u16::try_from(event["dst_port"].as_i64()?)
                .ok()
                .filter(|p| *p > 0)?;
            (!protocol.is_empty()
                && protocol.len() <= 16
                && protocol
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-'))
            .then(|| format!("{}/{port}", protocol.to_ascii_lowercase()))
        });
        Some(Self {
            recent,
            app,
            destination,
            port,
            denied,
            repeats,
            sample: Value::Object(sample),
        })
    }
}

fn host(raw: &str) -> Option<String> {
    let raw = raw.trim().trim_end_matches('.');
    if raw.is_empty() || raw.chars().any(char::is_whitespace) {
        return None;
    }
    Some(
        raw.parse::<IpAddr>()
            .map_or_else(|_| raw.to_lowercase(), |ip| ip.to_string()),
    )
}

fn token(generation: &Value) -> Option<String> {
    generation
        .as_str()
        .filter(|token| {
            token.len() == 16
                && token
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        })
        .map(str::to_owned)
}

/// Count serialized bytes with a fixed-space writer. A malformed or enormous
/// page cannot allocate another copy of itself in the comparison engine.
struct Size {
    remaining: usize,
}

impl Write for Size {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.remaining = self
            .remaining
            .checked_sub(bytes.len())
            .ok_or_else(|| io::Error::other("history comparison byte limit"))?;
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[cfg(test)]
mod tests;
