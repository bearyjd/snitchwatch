//! The Threat Feeds page's view of the bridge: opt-in, read-only findings.
//! Replies are private to this client, so they get their own channel instead
//! of the shared live stream (like history).
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::LazyLock;
use std::time::{Duration, Instant};

use cxx_qt::{CxxQtType, Threading};
use cxx_qt_lib::QString;
use serde_json::{json, Value};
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

/// What a finding offers to deny (`crate::threat_deny::choices`), as JSON,
/// from the finding and the loaded findings list (both JSON, both untrusted:
/// anything unreadable offers nothing).
pub(crate) fn deny_choices(finding_json: &str, findings_json: &str) -> String {
    let finding: Value = serde_json::from_str(finding_json).unwrap_or_default();
    let all: Value = serde_json::from_str(findings_json).unwrap_or_default();
    let all = all["findings"].as_array().cloned().unwrap_or_default();
    crate::threat_deny::choices(&finding, &all).to_string()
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
        /// What a finding (JSON) offers to deny: its exact address, and its
        /// listed range with what that covers, as JSON. Sends nothing.
        #[qinvokable]
        #[cxx_name = "denyChoices"]
        fn deny_choices(self: &ThreatFeedsController, finding_json: &QString) -> QString;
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

pub(crate) fn interpret(reply: &Value) -> Option<Update> {
    match reply["outcome"].as_str()? {
        "status" if reply["status"].is_object() => {
            Some(Update::Status(cleaned(reply["status"].clone())))
        }
        "findings" if reply["status"].is_object() && reply["findings"].is_array() => {
            Some(Update::Findings {
                status: cleaned(reply["status"].clone()),
                findings: cleaned(json!({"findings": reply["findings"], "cap": reply["cap"]})),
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
    fn deny_choices(&self, finding_json: &QString) -> QString {
        QString::from(&deny_choices(
            &finding_json.to_string(),
            &self.findings_json.to_string(),
        ))
    }

    fn start(mut self: Pin<&mut Self>) {
        self.as_mut().rust_mut().active = true;
        if !self.feed_started {
            if let Some(handles) = crate::bridge_runtime::handles() {
                let qt = self.qt_thread();
                let incoming = handles.clone();
                let rx = REPLIES.subscribe();
                handles.runtime().spawn(crate::bridge_dispatch::run_feed(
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
        let id = format!("threat-ui-{}", NEXT_ID.fetch_add(1, Ordering::Relaxed));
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
        self.send(
            json!({"action": "threatFeedsEnable", "consentTextId": THREAT_FEEDS_CONSENT_TEXT_ID}),
            true,
        );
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
    fn deny_choices_come_from_the_finding_and_the_loaded_list() {
        let finding =
            json!({"matchedEntry":"198.51.100.0/24","connection":{"dstIp":"198.51.100.7"}});
        let all = json!({"findings":[finding.clone()],"cap":200});
        let out = deny_choices(&finding.to_string(), &all.to_string());
        let out: Value = serde_json::from_str(&out).unwrap();
        assert_eq!(out["address"], "198.51.100.7");
        assert_eq!(out["network"], "198.51.100.0/24");
        assert_eq!(out["networkFindings"], 1);
        // Garbage in, nothing offered.
        let none: Value = serde_json::from_str(&deny_choices("{", "[")).unwrap();
        assert_eq!(
            (none["address"].as_str(), none["network"].as_str()),
            (Some(""), Some(""))
        );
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
