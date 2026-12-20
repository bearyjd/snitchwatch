use super::*;

fn decode(text: &str) -> Result<ClientMessage, IntentDecodeError> {
    decode_client_message(text)
}

#[test]
fn the_four_requests_decode() {
    assert_eq!(
        decode(r#"{"action":"threatFeedsStatus","requestId":"a-1"}"#).unwrap(),
        ClientMessage::ThreatFeedsStatus {
            request_id: "a-1".into()
        }
    );
    assert_eq!(
        decode(
            r#"{"action":"threatFeedsEnable","requestId":"a-2","consentTextId":"threat-feeds-v1"}"#
        )
        .unwrap(),
        ClientMessage::ThreatFeedsEnable {
            request_id: "a-2".into(),
            consent_text_id: "threat-feeds-v1".into(),
            feeds_digest: None,
        }
    );
    assert_eq!(
        decode(r#"{"action":"threatFeedsDisable","requestId":"a-3"}"#).unwrap(),
        ClientMessage::ThreatFeedsDisable {
            request_id: "a-3".into()
        }
    );
    assert_eq!(
        decode(r#"{"action":"threatFeedsFindings","requestId":"a-4"}"#).unwrap(),
        ClientMessage::ThreatFeedsFindings {
            request_id: "a-4".into()
        }
    );
}

#[test]
fn enable_may_carry_the_digest_of_the_list_the_gui_rendered() {
    let digest = crate::threat_feeds::consent::current_digest();
    let text = format!(
        r#"{{"action":"threatFeedsEnable","requestId":"a-2","consentTextId":"threat-feeds-v1","feedsDigest":"{digest}"}}"#
    );
    assert_eq!(
        decode(&text).unwrap(),
        ClientMessage::ThreatFeedsEnable {
            request_id: "a-2".into(),
            consent_text_id: "threat-feeds-v1".into(),
            feeds_digest: Some(digest),
        }
    );
    // Not a digest: refused, never passed on as free text.
    for bad in [
        "",
        "abc",
        "ZZ",
        &"A".repeat(64),
        &"a".repeat(65),
        &"g".repeat(64),
    ] {
        let text = format!(
            r#"{{"action":"threatFeedsEnable","requestId":"a-2","consentTextId":"threat-feeds-v1","feedsDigest":"{bad}"}}"#
        );
        assert!(decode(&text).expect_err(&text).threat_feeds, "{bad}");
    }
}

#[test]
fn a_status_from_an_older_bridge_still_decodes_with_the_new_fields_absent() {
    let status: ThreatFeedsStatus = serde_json::from_value(serde_json::json!({
        "enabled": true, "persistent": true, "consentTextId": "threat-feeds-v1",
        "refreshIntervalSecs": 21600,
        "feeds": [{"id":"a","name":"A","url":"https://a/","terms":"t","lastUpdatedMs":null,
                   "lastAttemptMs":null,"entries":3,"lastError":null}]
    }))
    .unwrap();
    assert!(status.feeds_digest.is_empty() && !status.reconsent_required);
    assert_eq!(status.max_list_age_secs, 0);
    assert!(!status.feeds[0].expired);
}

#[test]
fn every_malformed_request_is_refused_with_a_threat_feeds_error_and_its_id() {
    for text in [
        // wrong or missing consent, and a URL smuggled in
        r#"{"action":"threatFeedsEnable","requestId":"r1","consentTextId":"connection-history-v1"}"#,
        r#"{"action":"threatFeedsEnable","requestId":"r1"}"#,
        r#"{"action":"threatFeedsEnable","requestId":"r1","consentTextId":"threat-feeds-v1","url":"https://evil.example/x"}"#,
        r#"{"action":"threatFeedsEnable","requestId":"r1","consentTextId":"threat-feeds-v1","feeds":["x"]}"#,
        // unknown fields, bad ids, duplicates
        r#"{"action":"threatFeedsStatus","requestId":"r1","extra":1}"#,
        r#"{"action":"threatFeedsStatus","requestId":"r1","requestId":"r1"}"#,
        r#"{"action":"threatFeedsStatus"}"#,
        r#"{"action":"threatFeedsFindings","requestId":""}"#,
        r#"{"action":"threatFeedsFindings","requestId":"has space"}"#,
        r#"{"action":"threatFeedsDisable","requestId":7}"#,
    ] {
        let error = decode(text).expect_err(text);
        assert!(error.threat_feeds, "{text}");
        assert!(!error.history_api && !error.history_control && error.export.is_none());
    }
    let error =
        decode(r#"{"action":"threatFeedsStatus","requestId":"keep-me","extra":1}"#).unwrap_err();
    assert_eq!(error.request_id.as_deref(), Some("keep-me"));
}

#[test]
fn other_actions_are_not_threat_feed_errors() {
    let error = decode(r#"{"action":"nonsense"}"#).unwrap_err();
    assert!(!error.threat_feeds);
    let error = decode(r#"{"action":"historyStatus"}"#).unwrap_err();
    assert!(!error.threat_feeds && error.history_api);
}

#[test]
fn a_result_round_trips_and_names_its_request() {
    let message = ServerMessage::ThreatFeedsResult {
        request_id: "r9".into(),
        outcome: ThreatFeedsOutcome::Unavailable,
    };
    let json = serde_json::to_value(&message).unwrap();
    assert_eq!(json["action"], "threatFeedsResult");
    assert_eq!(json["requestId"], "r9");
    assert_eq!(json["outcome"], "unavailable");
    assert_eq!(
        serde_json::from_value::<ServerMessage>(json).unwrap(),
        message
    );
}

#[test]
fn an_incomplete_disable_names_whether_the_saved_choice_is_off() {
    let message = ServerMessage::ThreatFeedsResult {
        request_id: "r1".into(),
        outcome: ThreatFeedsOutcome::DisableIncomplete {
            status: ThreatFeedsStatus {
                enabled: false,
                persistent: true,
                consent_text_id: THREAT_FEEDS_CONSENT_TEXT_ID.into(),
                refresh_interval_secs: 1,
                feeds: vec![],
                feeds_digest: String::new(),
                reconsent_required: false,
                max_list_age_secs: 0,
            },
            choice_saved_off: false,
        },
    };
    let json = serde_json::to_value(&message).unwrap();
    assert_eq!(json["outcome"], "disableIncomplete");
    assert_eq!(json["choiceSavedOff"], false);
    assert_eq!(json["status"]["enabled"], false);
    assert_eq!(
        serde_json::from_value::<ServerMessage>(json).unwrap(),
        message
    );
}

#[test]
fn debug_output_never_prints_findings() {
    let finding = crate::threat_feeds::findings::Finding {
        id: 1,
        feed_id: "f".into(),
        feed_name: "SECRET-FEED-NAME".into(),
        matched_entry: "203.0.113.77".into(),
        list_updated_ms: 1,
        first_seen_ms: 1,
        last_seen_ms: 1,
        count: 1,
        connection: crate::threat_feeds::findings::ConnectionSummary {
            process: "p".into(),
            process_path: None,
            dst_ip: "203.0.113.77".into(),
            dst_host: String::new(),
            dst_port: 1,
            protocol: "tcp".into(),
            action: None,
        },
    };
    let message = ServerMessage::ThreatFeedsResult {
        request_id: "r".into(),
        outcome: ThreatFeedsOutcome::Findings {
            status: ThreatFeedsStatus {
                enabled: true,
                persistent: false,
                consent_text_id: THREAT_FEEDS_CONSENT_TEXT_ID.into(),
                refresh_interval_secs: 1,
                feeds: vec![],
                feeds_digest: String::new(),
                reconsent_required: false,
                max_list_age_secs: 0,
            },
            findings: vec![finding],
            cap: 200,
        },
    };
    let debug = format!("{message:?}");
    assert!(
        !debug.contains("203.0.113.77") && !debug.contains("SECRET"),
        "{debug}"
    );
}

#[test]
fn a_request_without_a_digest_serializes_without_the_field() {
    // What the GUI sends to a v1 bridge, which rejects unknown fields.
    let wire = serde_json::to_value(ClientMessage::ThreatFeedsEnable {
        request_id: "a-9".into(),
        consent_text_id: "threat-feeds-v1".into(),
        feeds_digest: None,
    })
    .unwrap();
    assert!(wire.get("feedsDigest").is_none(), "{wire}");
    let with = serde_json::to_value(ClientMessage::ThreatFeedsEnable {
        request_id: "a-9".into(),
        consent_text_id: "threat-feeds-v1".into(),
        feeds_digest: Some("a".repeat(64)),
    })
    .unwrap();
    assert!(with.get("feedsDigest").is_some());
}
