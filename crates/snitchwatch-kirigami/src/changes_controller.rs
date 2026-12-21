//! Qt adapter for a bounded comparison of recorded History pages.

use std::net::IpAddr;
use std::pin::Pin;
use std::time::{SystemTime, UNIX_EPOCH};

use cxx_qt::CxxQtType;
use cxx_qt_lib::QString;
use serde_json::Value;
use snitchwatch_bridge::translator::display::strip_display_hazards;
use snitchwatch_bridge::translator::process_binding::is_bindable_process_path;

use crate::changes::Scan;
use crate::rules::simulator::{SimulationForm, DAEMON_PROTOCOLS};

const MAX_PAGE_BYTES: usize = 1024 * 1024;
const INVALID_PAGE: &str = "The history page could not be read. Run the comparison again.";

#[cxx_qt::bridge]
pub mod qobject {
    unsafe extern "C++" {
        include!("cxx-qt-lib/qstring.h");
        type QString = cxx_qt_lib::QString;
    }

    extern "RustQt" {
        #[qobject]
        #[qml_element]
        #[qproperty(bool, done)]
        #[qproperty(QString, report_json, cxx_name = "reportJson")]
        #[qproperty(QString, error_text, cxx_name = "errorText")]
        #[qproperty(i32, scanned)]
        type ChangesController = super::ChangesControllerRust;

        #[qinvokable]
        fn begin(self: Pin<&mut ChangesController>, days: i32);

        #[qinvokable]
        fn ingest(self: Pin<&mut ChangesController>, page_json: &QString);

        #[qinvokable]
        fn reset(self: Pin<&mut ChangesController>);

        #[qinvokable]
        fn prefill(self: &ChangesController, finding: i32, row: i32) -> QString;
    }
}

#[derive(Default)]
pub struct ChangesControllerRust {
    done: bool,
    report_json: QString,
    error_text: QString,
    scanned: i32,
    scan: Option<Scan>,
    report: Option<Value>,
}

impl qobject::ChangesController {
    fn begin(mut self: Pin<&mut Self>, days: i32) {
        self.as_mut().reset();
        let now_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |since| since.as_millis() as i64);
        self.rust_mut().scan = Some(Scan::new(now_ms, days));
    }

    fn ingest(mut self: Pin<&mut Self>, page_json: &QString) {
        let Some(mut scan) = self.as_mut().rust_mut().scan.take() else {
            return;
        };
        let text = page_json.to_string();
        let Some(page) = decode_page(&text) else {
            self.set_error_text(QString::from(INVALID_PAGE));
            return;
        };
        let count = page["events"].as_array().map_or(0, Vec::len) as i32;
        match scan.push(&page) {
            Ok(done) => {
                let scanned = self.scanned().saturating_add(count);
                if done {
                    let report = scan.report();
                    let json = report.to_string();
                    self.as_mut().rust_mut().report = Some(report);
                    self.as_mut().set_report_json(QString::from(&json));
                    self.as_mut().set_done(true);
                } else {
                    self.as_mut().rust_mut().scan = Some(scan);
                }
                self.set_scanned(scanned);
            }
            Err(error) => self.set_error_text(QString::from(&error)),
        }
    }

    fn reset(mut self: Pin<&mut Self>) {
        {
            let mut state = self.as_mut().rust_mut();
            state.scan = None;
            state.report = None;
        }
        self.as_mut().set_done(false);
        self.as_mut().set_report_json(QString::default());
        self.as_mut().set_error_text(QString::default());
        self.set_scanned(0);
    }

    fn prefill(&self, finding: i32, row: i32) -> QString {
        self.report
            .as_ref()
            .and_then(|report| report.get("findings")?.get(usize::try_from(finding).ok()?))
            .and_then(|finding| finding.get("events")?.get(usize::try_from(row).ok()?))
            .and_then(simulation_form)
            .and_then(|form| serde_json::to_string(&form).ok())
            .map_or_else(QString::default, |json| QString::from(&json))
    }
}

fn decode_page(text: &str) -> Option<Value> {
    if text.len() > MAX_PAGE_BYTES {
        return None;
    }
    let value: Value = serde_json::from_str(text).ok()?;
    value.get("events")?.as_array()?;
    Some(value)
}

fn event_text<'a>(event: &'a Value, key: &str) -> Option<&'a str> {
    match event.get(key) {
        None | Some(Value::Null) => Some(""),
        Some(value) => value.as_str(),
    }
}

fn valid_host(host: &str) -> bool {
    let name = host.strip_suffix('.').unwrap_or(host);
    name.len() <= 253
        && name.split('.').all(|label| {
            !label.is_empty()
                && label.len() <= 63
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        })
}

/// Require both conditions the existing editor uses for an app-bound draft.
/// History may record a DNS question as the host on port 53. In that case
/// use the destination address, never the question, as the rule target.
fn simulation_form(event: &Value) -> Option<SimulationForm> {
    if event.get("truncated")?.as_bool()? {
        return None;
    }
    let path = event_text(event, "process_path")?;
    if path.len() > 4096
        || path.trim() != path
        || path.contains(['…', '\u{fffd}'])
        || strip_display_hazards(path) != path
        || !is_bindable_process_path(path)
    {
        return None;
    }
    let host = event_text(event, "dst_host")?;
    let ip = event_text(event, "dst_ip")?;
    let mut address = if ip.is_empty() {
        None
    } else {
        Some(ip.parse::<IpAddr>().ok()?)
    };
    let port = match event.get("dst_port") {
        None | Some(Value::Null) => 0,
        Some(value) => i64::from(u16::try_from(value.as_i64()?).ok()?),
    };
    let dest_host = if let Ok(literal) = host.parse::<IpAddr>() {
        if address.is_some_and(|ip| ip != literal) {
            return None;
        }
        if port != 53 {
            address = Some(literal);
        }
        ""
    } else if host.is_empty() || port == 53 {
        ""
    } else if valid_host(host) {
        host
    } else {
        return None;
    };
    if dest_host.is_empty() && address.is_none() {
        return None;
    }
    let protocol = event_text(event, "protocol")?;
    Some(SimulationForm {
        process_path: path.to_owned(),
        dest_host: dest_host.to_owned(),
        dest_host_empty: dest_host.is_empty() && address.is_some() && port != 53,
        dest_ip: address.map_or_else(String::new, |ip| ip.to_string()),
        dest_port: port,
        protocol: if DAEMON_PROTOCOLS.contains(&protocol) {
            protocol.to_owned()
        } else {
            String::new()
        },
        ..SimulationForm::default()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn prefill_preserves_app_and_destination() {
        let event = json!({
            "truncated": false, "process_path": "/usr/bin/example", "dst_host": "test.example",
            "dst_ip": "192.0.2.1", "dst_port": 443, "protocol": "tcp"
        });
        let form = simulation_form(&event).unwrap();
        assert_eq!(form.process_path, "/usr/bin/example");
        assert_eq!(form.dest_host, "test.example");
        assert_eq!(form.dest_port, 443);
        let draft = crate::rules::editor::prefill(&form);
        assert_eq!(draft.conditions.len(), 3);
        assert!(draft.conditions.iter().any(|c| c.operand == "process.path"));
        assert!(draft.conditions.iter().any(|c| c.operand == "dest.host"));
    }

    #[test]
    fn rejects_truncated_unbound_and_invalid_drafts() {
        let valid = json!({
            "truncated": false, "process_path": "/usr/bin/example", "dst_host": "test.example"
        });
        for (key, value) in [
            ("truncated", json!(true)),
            ("truncated", Value::Null),
            ("process_path", json!("/usr/bin/exam…")),
            ("process_path", json!("example")),
            ("process_path", json!("/proc/self/exe")),
            ("process_path", json!("/usr/bin/exa\u{202e}mple")),
            ("dst_host", json!("")),
            ("dst_host", json!("*.example")),
            ("dst_ip", json!("not an IP")),
            ("dst_port", json!(-1)),
        ] {
            let mut event = valid.clone();
            event[key] = value;
            assert!(simulation_form(&event).is_none(), "{key}");
        }
    }

    #[test]
    fn dns_question_never_becomes_a_destination_rule() {
        let mut event = json!({
            "truncated": false, "process_path": "/usr/bin/example", "dst_host": "query.example",
            "dst_ip": "192.0.2.53", "dst_port": 53, "protocol": "udp"
        });
        let form = simulation_form(&event).unwrap();
        assert!(form.dest_host.is_empty());
        assert_eq!(form.dest_ip, "192.0.2.53");
        event["dst_ip"] = Value::Null;
        assert!(simulation_form(&event).is_none());
    }

    #[test]
    fn rejects_invalid_and_excessive_page_json() {
        assert!(decode_page(r#"{"events":[]}"#).is_some());
        for text in ["", "[]", r#"{"events":"not an array"}"#] {
            assert!(decode_page(text).is_none());
        }
        assert!(decode_page(&" ".repeat(MAX_PAGE_BYTES + 1)).is_none());
    }
}
