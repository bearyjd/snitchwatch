//! The Threat Feeds page's view of the bridge: opt-in, read-only findings.
//! Replies are private to this client, so they get their own channel instead
//! of the shared live stream (like history).
use std::pin::Pin;
use std::sync::atomic::AtomicU64;
use std::sync::LazyLock;
use std::time::{Duration, Instant};

use cxx_qt::{CxxQtType, Threading};
use cxx_qt_lib::QString;
use serde_json::{json, Value};
use snitchwatch_bridge::threat_feeds::consent::feeds_digest;
use snitchwatch_bridge::threat_feeds::findings::FINDINGS_CAP;
use snitchwatch_bridge::ws_messages::{ClientMessage, ServerMessage, THREAT_FEEDS_CONSENT_TEXT_ID};
use tokio::sync::broadcast;

use crate::bridge_runtime::ReceivedServerMessage;

static REPLIES: LazyLock<broadcast::Sender<ReceivedServerMessage>> =
    LazyLock::new(|| broadcast::channel(4).0);

/// A receiver of the private replies, for the background notice task
/// (`crate::threat_watch`); each consumer ignores ids it did not send.
pub(crate) fn subscribe_replies() -> broadcast::Receiver<ReceivedServerMessage> {
    REPLIES.subscribe()
}

const REQUEST_TIMEOUT: Duration = Duration::from_secs(15);

#[cxx_qt::bridge]
pub mod qobject {
    unsafe extern "C++" {
        include!("cxx-qt-lib/qstring.h");
        type QString = cxx_qt_lib::QString;
    }

    extern "RustQt" {
        #[qobject]
        #[qml_element]
        #[qproperty(bool, available)]
        #[qproperty(bool, connected)]
        #[qproperty(bool, busy)]
        #[qproperty(QString, status_json, cxx_name = "statusJson")]
        #[qproperty(QString, findings_json, cxx_name = "findingsJson")]
        #[qproperty(QString, notice)]
        type ThreatFeedsController = super::ThreatFeedsControllerRust;

        #[qinvokable]
        fn start(self: Pin<&mut ThreatFeedsController>);
        #[qinvokable]
        fn poll(self: Pin<&mut ThreatFeedsController>);
        #[qinvokable]
        fn refresh(self: Pin<&mut ThreatFeedsController>);
        #[qinvokable]
        fn enable(self: Pin<&mut ThreatFeedsController>);
        #[qinvokable]
        fn disable(self: Pin<&mut ThreatFeedsController>);
        #[qinvokable]
        fn suspend(self: Pin<&mut ThreatFeedsController>);
    }

    impl cxx_qt::Threading for ThreatFeedsController {}
}

#[derive(Default)]
pub struct ThreatFeedsControllerRust {
    available: bool,
    connected: bool,
    busy: bool,
    status_json: QString,
    findings_json: QString,
    notice: QString,
    active: bool,
    feed_started: bool,
    session: Option<u64>,
    pending: Option<(String, Instant)>,
    /// A change (enable or disable) is in flight: its answer is followed by
    /// a findings request so the page shows what is now true.
    after_change: bool,
}

pub(crate) fn route_threat_feeds_reply(
    message: ReceivedServerMessage,
) -> Option<ReceivedServerMessage> {
    if interests(&message.message) {
        let _ = REPLIES.send(message);
        None
    } else {
        Some(message)
    }
}

fn interests(message: &ServerMessage) -> bool {
    matches!(message, ServerMessage::ThreatFeedsResult { .. })
}

/// The digest of the feed list as this page rendered it (ids and URLs from
/// the status it shows), so a consent covers what the user saw and not what
/// the bridge says at click time. `None` when no list is shown.
pub(crate) fn rendered_digest(status_json: &str) -> Option<String> {
    let status: Value = serde_json::from_str(status_json).ok()?;
    let feeds = status["feeds"].as_array().filter(|f| !f.is_empty())?;
    let pairs: Option<Vec<(&str, &str)>> = feeds
        .iter()
        .map(|f| Some((f["id"].as_str()?, f["url"].as_str()?)))
        .collect();
    Some(feeds_digest(pairs?))
}

/// The enable request. On a session that advertised `threatFeedsConsentV2`
/// it names the list rendered; on an older bridge it names nothing (that
/// bridge would reject the field, and does not bind consent to a list).
/// `None`: nothing to enable against yet.
pub(crate) fn enable_wire(status_json: &str, consent_v2: bool) -> Option<Value> {
    let mut wire =
        json!({"action": "threatFeedsEnable", "consentTextId": THREAT_FEEDS_CONSENT_TEXT_ID});
    if consent_v2 {
        wire["feedsDigest"] = json!(rendered_digest(status_json)?);
    }
    Some(wire)
}

/// What a reply means for the page. Pure, so it is tested without Qt.
#[derive(Debug, PartialEq)]
pub(crate) enum Update {
    Status(String),
    /// Off for this run, but saved files remain; says whether the saved
    /// choice is off too.
    StatusWithNotice(String, &'static str),
    Findings {
        status: String,
        findings: String,
    },
    Notice(&'static str),
}

/// Text in a reply is untrusted (it came from a feed and from connections,
/// through a bridge): stripped of control and direction characters and capped
/// here, before QML sees it, and shown only as plain text.
fn cleaned(mut value: Value) -> String {
    crate::threat_deny::clean_value(&mut value, 600);
    value.to_string()
}

/// The findings as the page gets them: at most the bridge's cap, cleaned, and
/// each with the denial it offers (`threat_deny::attach_choices`), computed
/// here once so the page does no work per row.
fn cleaned_findings(findings: &Value, cap: &Value) -> String {
    let kept: Vec<Value> = findings
        .as_array()
        .map(|all| all.iter().take(FINDINGS_CAP).cloned().collect())
        .unwrap_or_default();
    let mut value = json!({"findings": kept, "cap": cap});
    crate::threat_deny::clean_value(&mut value, 600);
    if let Some(items) = value["findings"].as_array_mut() {
        crate::threat_deny::attach_choices(items);
    }
    value.to_string()
}

pub(crate) fn interpret(reply: &Value) -> Option<Update> {
    match reply["outcome"].as_str()? {
        "status" if reply["status"].is_object() => {
            Some(Update::Status(cleaned(reply["status"].clone())))
        }
        "findings" if reply["status"].is_object() && reply["findings"].is_array() => {
            Some(Update::Findings {
                status: cleaned(reply["status"].clone()),
                findings: cleaned_findings(&reply["findings"], &reply["cap"]),
            })
        }
        "disableIncomplete" if reply["status"].is_object() => Some(Update::StatusWithNotice(
            cleaned(reply["status"].clone()),
            if reply["choiceSavedOff"].as_bool() == Some(true) {
                "Turned off, but some saved files could not be removed. \
                 They stay off and are not used."
            } else {
                "Turned off for now, but the saved choice could not be updated. \
                 Threat feeds may turn back on when the bridge restarts."
            },
        )),
        "consentStale" if reply["status"].is_object() => Some(Update::StatusWithNotice(
            cleaned(reply["status"].clone()),
            "The list of feeds changed while you were looking. Nothing was turned on. \
             Review the list below and enable again.",
        )),
        "unavailable" => Some(Update::Notice(
            "This bridge doesn't support threat feeds. Update Snitchwatch.",
        )),
        "invalidRequest" => Some(Update::Notice("The bridge rejected that request.")),
        _ => Some(Update::Notice(
            "The bridge couldn't complete that. Nothing was changed; try again.",
        )),
    }
}

impl qobject::ThreatFeedsController {
    fn start(mut self: Pin<&mut Self>) {
        self.as_mut().rust_mut().active = true;
        if !self.feed_started {
            if let Some(handles) = crate::bridge_runtime::handles() {
                let qt = self.qt_thread();
                let incoming = handles.clone();
                let rx = REPLIES.subscribe();
                let (gone, runtime) = (crate::result_feed::gone(&qt), handles.runtime());
                runtime.spawn(crate::bridge_dispatch::run_feed_until(
                    gone,
                    rx,
                    || Ok(()),
                    "ThreatFeedsController",
                    interests,
                    move |session, _, text| {
                        let guard = incoming.clone();
                        let _ = qt.queue(move |object| {
                            if guard.is_current_session(session) {
                                object.deliver(session, &text);
                            }
                        });
                    },
                ));
                self.as_mut().rust_mut().feed_started = true;
            }
        }
        self.poll();
    }

    fn suspend(mut self: Pin<&mut Self>) {
        let mut this = self.as_mut().rust_mut();
        this.active = false;
        this.session = None;
        this.pending = None;
        this.after_change = false;
        self.as_mut().set_available(false);
        self.as_mut().set_connected(false);
        self.as_mut().set_busy(false);
        self.as_mut().set_status_json(QString::default());
        self.as_mut().set_findings_json(QString::default());
        self.set_notice(QString::default());
    }

    fn poll(mut self: Pin<&mut Self>) {
        if !self.active {
            return;
        }
        let handles = crate::bridge_runtime::handles();
        let connected = handles.as_ref().is_some_and(|h| h.is_connected());
        if self.connected != connected {
            self.as_mut().set_connected(connected);
        }
        let session = handles.and_then(|h| h.threat_feeds_session());
        if self.session != session {
            let mut this = self.as_mut().rust_mut();
            this.session = session;
            this.pending = None;
            this.after_change = false;
            self.as_mut().set_busy(false);
            self.as_mut().set_available(session.is_some());
            self.as_mut().set_status_json(QString::default());
            self.as_mut().set_findings_json(QString::default());
            self.as_mut().set_notice(QString::default());
            if session.is_some() {
                self.as_mut().refresh();
            }
        } else if self
            .pending
            .as_ref()
            .is_some_and(|(_, at)| at.elapsed() > REQUEST_TIMEOUT)
        {
            self.as_mut().rust_mut().pending = None;
            self.as_mut().rust_mut().after_change = false;
            self.as_mut().set_busy(false);
            self.set_notice(QString::from(
                "The bridge did not answer. Refresh to check its current state.",
            ));
        }
    }

    fn send(mut self: Pin<&mut Self>, mut wire: Value, change: bool) -> bool {
        if !self.active || self.busy {
            return false;
        }
        let Some((handles, session)) = crate::bridge_runtime::handles().and_then(|handles| {
            handles
                .threat_feeds_session()
                .map(|session| (handles, session))
        }) else {
            return false;
        };
        if self.session != Some(session) {
            return false;
        }
        static NEXT_ID: AtomicU64 = AtomicU64::new(1);
        let id = crate::request_session::next("threat-ui", &NEXT_ID);
        wire["requestId"] = json!(id);
        let sent = serde_json::from_value::<ClientMessage>(wire)
            .is_ok_and(|msg| handles.try_send_for_session(session, msg).is_ok());
        if sent {
            let mut this = self.as_mut().rust_mut();
            this.pending = Some((id, Instant::now()));
            this.after_change = change;
            self.as_mut().set_notice(QString::default());
            self.set_busy(true);
        } else {
            self.set_notice(QString::from(
                "The bridge could not accept the threat feeds request.",
            ));
        }
        sent
    }

    fn refresh(self: Pin<&mut Self>) {
        self.send(json!({"action": "threatFeedsFindings"}), false);
    }

    fn enable(self: Pin<&mut Self>) {
        let consent_v2 =
            crate::bridge_runtime::handles().is_some_and(|h| h.threat_feeds_consent_v2());
        match enable_wire(&self.status_json.to_string(), consent_v2) {
            Some(wire) => {
                self.send(wire, true);
            }
            None => self.set_notice(QString::from(
                "The list of feeds isn't loaded yet. Refresh, review it and try again.",
            )),
        }
    }

    fn disable(self: Pin<&mut Self>) {
        self.send(json!({"action": "threatFeedsDisable"}), true);
    }

    fn deliver(mut self: Pin<&mut Self>, session: u64, text: &str) {
        let Ok(reply) = serde_json::from_str::<Value>(text) else {
            return;
        };
        if !self.active || Some(session) != self.session {
            return;
        }
        if !self
            .pending
            .as_ref()
            .is_some_and(|(id, _)| reply["requestId"].as_str() == Some(id))
        {
            return;
        }
        let follow_up = std::mem::take(&mut self.as_mut().rust_mut().after_change);
        self.as_mut().rust_mut().pending = None;
        self.as_mut().set_busy(false);
        match interpret(&reply) {
            Some(Update::Status(status)) => {
                self.as_mut().set_status_json(QString::from(status));
                // Off drops the findings with the lists; on needs a fresh ask.
                self.as_mut().set_findings_json(QString::default());
                if follow_up {
                    self.refresh();
                }
            }
            Some(Update::Findings { status, findings }) => {
                self.as_mut().set_status_json(QString::from(status));
                self.set_findings_json(QString::from(findings));
            }
            Some(Update::StatusWithNotice(status, notice)) => {
                self.as_mut().set_status_json(QString::from(status));
                self.as_mut().set_findings_json(QString::default());
                self.set_notice(QString::from(notice));
            }
            Some(Update::Notice(notice)) => self.set_notice(QString::from(notice)),
            None => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_findings_reply_carries_status_findings_and_the_cap() {
        let reply =
            json!({"outcome":"findings","status":{"enabled":true},"findings":[{"id":1}],"cap":200});
        let Some(Update::Findings { status, findings }) = interpret(&reply) else {
            panic!("expected findings");
        };
        assert_eq!(status, r#"{"enabled":true}"#);
        let findings: Value = serde_json::from_str(&findings).unwrap();
        assert_eq!(findings["cap"], 200);
        assert_eq!(findings["findings"][0]["id"], 1);
    }

    #[test]
    fn untrusted_text_is_cleaned_and_capped_before_it_reaches_the_page() {
        let hostile = "<img src=\"http://x/\"><b>x</b>";
        let reply = json!({"outcome":"findings",
            "status":{"enabled":true,"feeds":[{"name":"n\u{202E}ame","lastError":"e".repeat(2000)}]},
            "findings":[{"feedName": "F".repeat(500), "matchedEntry": "1.2.3.0/24\u{7}",
                "connection":{"process": hostile, "dstHost": "h\nost\u{202E}", "dstPort": 443}}],
            "cap":200});
        let Some(Update::Findings { status, findings }) = interpret(&reply) else {
            panic!("expected findings");
        };
        let findings: Value = serde_json::from_str(&findings).unwrap();
        let f = &findings["findings"][0];
        assert_eq!(f["feedName"].as_str().unwrap().chars().count(), 80);
        assert_eq!(f["matchedEntry"], "1.2.3.0/24");
        // Markup stays text: nothing is stripped, the labels are PlainText.
        assert_eq!(f["connection"]["process"], hostile);
        assert_eq!(f["connection"]["dstHost"], "host");
        assert_eq!(f["connection"]["dstPort"], 443);
        let status: Value = serde_json::from_str(&status).unwrap();
        assert_eq!(status["feeds"][0]["name"], "name");
        assert!(
            status["feeds"][0]["lastError"]
                .as_str()
                .unwrap()
                .chars()
                .count()
                <= 600
        );
    }

    #[test]
    fn a_stale_consent_shows_the_new_list_and_asks_again() {
        let reply = json!({"outcome":"consentStale","status":{"enabled":false,
            "feeds":[{"id":"a","url":"https://a.example/"}]}});
        let Some(Update::StatusWithNotice(status, notice)) = interpret(&reply) else {
            panic!("expected a status with a notice");
        };
        assert!(status.contains("https://a.example/"));
        assert!(notice.contains("Nothing was turned on"), "{notice}");
        assert!(matches!(
            interpret(&json!({"outcome":"consentStale"})),
            Some(Update::Notice(_))
        ));
    }

    fn rendered() -> String {
        json!({"enabled": false, "feeds": [
            {"id": "b", "url": "https://b.example/y"},
            {"id": "a", "url": "https://a.example/x"}]})
        .to_string()
    }

    #[test]
    fn enable_names_the_list_that_was_rendered_only_on_a_v2_bridge() {
        let v2 = enable_wire(&rendered(), true).unwrap();
        let expected = feeds_digest([("a", "https://a.example/x"), ("b", "https://b.example/y")]);
        assert_eq!(v2["feedsDigest"], expected.as_str());
        assert_eq!(v2["consentTextId"], "threat-feeds-v1");
        // An older bridge rejects the field: it is not sent, and nothing is
        // needed from the status.
        let v1 = enable_wire(&rendered(), false).unwrap();
        assert!(v1.get("feedsDigest").is_none(), "{v1}");
        assert!(enable_wire("", false).is_some());
        // The request the GUI sends decodes on the bridge.
        let mut wire = v2;
        wire["requestId"] = json!("threat-ui-1");
        assert!(serde_json::from_value::<ClientMessage>(wire).is_ok());
        let mut wire = v1;
        wire["requestId"] = json!("threat-ui-2");
        assert!(serde_json::from_value::<ClientMessage>(wire).is_ok());
    }

    #[test]
    fn without_a_rendered_list_a_v2_enable_is_not_sent_at_all() {
        for status in [
            "",
            "{",
            "{}",
            r#"{"feeds":[]}"#,
            r#"{"feeds":[{"id":"a"}]}"#,
        ] {
            assert_eq!(enable_wire(status, true), None, "{status}");
        }
    }

    #[test]
    fn findings_get_their_deny_choices_once_and_are_bounded() {
        let many: Vec<Value> = (0..1000)
            .map(|i| {
                json!({"matchedEntry":"198.51.100.0/24",
                "connection":{"dstIp": format!("198.51.100.{}", i % 250 + 1)}})
            })
            .collect();
        let reply =
            json!({"outcome":"findings","status":{"enabled":true},"findings":many,"cap":200});
        let Some(Update::Findings { findings, .. }) = interpret(&reply) else {
            panic!("expected findings");
        };
        let findings: Value = serde_json::from_str(&findings).unwrap();
        let items = findings["findings"].as_array().unwrap();
        assert_eq!(items.len(), 200);
        assert_eq!(items[0]["choices"]["address"], "198.51.100.1");
        assert_eq!(items[0]["choices"]["network"], "198.51.100.0/24");
        assert_eq!(items[0]["choices"]["networkFindings"], 200);
    }

    #[test]
    fn an_incomplete_disable_says_what_is_and_is_not_off() {
        for (saved_off, needle) in [(true, "stay off"), (false, "may turn back on")] {
            let reply = json!({"outcome":"disableIncomplete","status":{"enabled":false},
                "choiceSavedOff": saved_off});
            let Some(Update::StatusWithNotice(status, notice)) = interpret(&reply) else {
                panic!("expected a status with a notice");
            };
            assert_eq!(status, r#"{"enabled":false}"#);
            assert!(notice.contains(needle), "{notice}");
            assert!(!notice.contains("Nothing was changed"), "{notice}");
        }
        // Without a status it is still an honest failure, never a blank page.
        assert!(matches!(
            interpret(&json!({"outcome":"disableIncomplete"})),
            Some(Update::Notice(_))
        ));
    }

    #[test]
    fn a_malformed_findings_reply_is_a_notice_not_a_blank_page() {
        let reply = json!({"outcome":"findings","status":{"enabled":true}});
        assert!(matches!(interpret(&reply), Some(Update::Notice(_))));
    }

    #[test]
    fn unavailable_says_to_update_and_every_other_failure_changes_nothing() {
        let unavailable = interpret(&json!({"outcome":"unavailable"}));
        assert_eq!(
            unavailable,
            Some(Update::Notice(
                "This bridge doesn't support threat feeds. Update Snitchwatch."
            ))
        );
        for outcome in ["failed", "invalidRequest", "something-new"] {
            assert!(matches!(
                interpret(&json!({"outcome": outcome})),
                Some(Update::Notice(_))
            ));
        }
        assert_eq!(interpret(&json!({})), None);
    }

    #[test]
    fn only_threat_feed_results_are_taken_off_the_shared_stream() {
        let mine = ReceivedServerMessage {
            connection_id: 1,
            message: ServerMessage::ThreatFeedsResult {
                request_id: "x".into(),
                outcome: snitchwatch_bridge::ws_messages::ThreatFeedsOutcome::Failed,
            },
        };
        assert!(route_threat_feeds_reply(mine).is_none());
        let other = ReceivedServerMessage {
            connection_id: 1,
            message: ServerMessage::Authenticated {
                capabilities: vec![],
            },
        };
        assert!(route_threat_feeds_reply(other).is_some());
    }
}
