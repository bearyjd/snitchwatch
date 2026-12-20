//! H03-2: the wire decode of `historyQuery`'s `filter`, `range` and digest
//! cursor (spec test 9). The reader's own bounds are tested in the reader; here
//! the question is that each one is refused *at the wire*, with the request id
//! echoed so the client gets `invalidRequest`.

use serde_json::{json, Value};

use crate::ws_messages::{decode_client_message, ClientMessage, IntentDecodeError};

const DIGEST: &str = "0123456789abcdef";

fn query(extra: Value) -> Value {
    let mut base = json!({"action": "historyQuery", "requestId": "q1"});
    base.as_object_mut()
        .unwrap()
        .extend(extra.as_object().unwrap().clone());
    base
}

fn decode(value: &Value) -> Result<ClientMessage, IntentDecodeError> {
    decode_client_message(&value.to_string())
}

fn refused(value: Value) {
    let error = decode(&value).expect_err(&format!("should be refused: {value}"));
    assert!(error.history_api, "must answer as a history reply: {value}");
    assert_eq!(error.request_id.as_deref(), Some("q1"));
}

fn cursor(extra: Value) -> Value {
    let mut base = json!({"generation": "000000000000000b", "tsMs": 5_000, "id": 7});
    base.as_object_mut()
        .unwrap()
        .extend(extra.as_object().unwrap().clone());
    base
}

fn text(n: usize) -> String {
    "a".repeat(n)
}

#[test]
fn a_filtered_query_with_every_field_decodes() {
    let message = decode(&query(json!({
        "cursor": null,
        "limit": 50,
        "filter": {
            "apps": ["firefox", "/usr/bin/curl"],
            "hosts": ["example.org"],
            "ports": [443, 8443],
            "actions": ["deny", "default-deny", "blocklist"],
            "answeredBy": ["rule", "default"],
            "protocols": ["tcp"],
            "rules": ["deny-telemetry"],
        },
        "range": {"fromMs": 1_000, "toMs": 2_000},
    })))
    .unwrap();
    assert!(matches!(message, ClientMessage::HistoryQuery { .. }));
}

#[test]
fn a_query_in_the_old_shape_decodes_and_reads_back_identically() {
    for old in [
        json!({"cursor": null, "limit": null}),
        json!({"cursor": cursor(json!({})), "limit": 25}),
    ] {
        let wire = query(old);
        let message = decode(&wire).unwrap();
        // Absent fields stay absent: the message carries nothing the old one
        // did not.
        assert_eq!(serde_json::to_value(&message).unwrap(), wire);
    }
}

#[test]
fn a_query_with_a_filter_but_no_cursor_or_limit_decodes() {
    assert!(decode(&query(json!({"filter": {"apps": ["a"]}}))).is_ok());
    assert!(decode(&query(json!({"range": {"fromMs": 0, "toMs": 1}}))).is_ok());
    // `filter: null` and `range: null` mean "none", as `cursor: null` does.
    assert!(decode(&query(json!({"filter": null, "range": null}))).is_ok());
    // An empty object names no field: the unfiltered request.
    assert!(decode(&query(json!({"filter": {}}))).is_ok());
}

#[test]
fn every_value_count_bound_is_refused() {
    let many = |n: usize| (0..n).map(|i| format!("v{i}")).collect::<Vec<_>>();
    refused(query(json!({"filter": {"apps": many(5)}})));
    refused(query(json!({"filter": {"hosts": many(5)}})));
    refused(query(
        json!({"filter": {"ports": (1..=9).collect::<Vec<_>>()}}),
    ));
    refused(query(json!({"filter": {"protocols": many(9)}})));
    refused(query(json!({"filter": {"rules": many(9)}})));
    // Each field is within its own bound; together they are 25 values.
    refused(query(json!({"filter": {
        "apps": many(4),
        "hosts": many(4),
        "ports": (1..=8).collect::<Vec<_>>(),
        "protocols": many(8),
        "rules": many(1),
    }})));
    // The same, one value fewer: 24 is allowed.
    assert!(decode(&query(json!({"filter": {
        "apps": many(4),
        "hosts": many(4),
        "ports": (1..=8).collect::<Vec<_>>(),
        "protocols": many(8),
    }})))
    .is_ok());
}

#[test]
fn every_length_bound_is_refused() {
    refused(query(json!({"filter": {"apps": [""]}})));
    refused(query(json!({"filter": {"apps": [text(129)]}})));
    refused(query(json!({"filter": {"hosts": [""]}})));
    refused(query(json!({"filter": {"hosts": [text(129)]}})));
    refused(query(json!({"filter": {"protocols": [text(17)]}})));
    refused(query(json!({"filter": {"rules": [text(257)]}})));
    assert!(decode(&query(json!({"filter": {"apps": [text(128)]}}))).is_ok());
    assert!(decode(&query(json!({"filter": {"rules": [text(256)]}}))).is_ok());
}

#[test]
fn unknown_enum_values_empty_lists_duplicates_and_bad_ports_are_refused() {
    refused(query(json!({"filter": {"actions": ["nope"]}})));
    refused(query(json!({"filter": {"answeredBy": ["nope"]}})));
    refused(query(json!({"filter": {"apps": []}})));
    refused(query(json!({"filter": {"ports": []}})));
    refused(query(json!({"filter": {"apps": ["a", "a"]}})));
    refused(query(json!({"filter": {"ports": [80, 80]}})));
    refused(query(json!({"filter": {"actions": ["deny", "deny"]}})));
    refused(query(json!({"filter": {"ports": [65_536]}})));
    refused(query(json!({"filter": {"ports": [-1]}})));
    refused(query(json!({"filter": {"ports": ["80"]}})));
    refused(query(json!({"filter": {"apps": "firefox"}})));
}

#[test]
fn unknown_fields_in_filter_and_range_are_refused() {
    refused(query(json!({"filter": {"country": ["DE"]}})));
    refused(query(
        json!({"filter": {"apps": ["a"], "possibleDuplicate": [true]}}),
    ));
    refused(query(
        json!({"range": {"fromMs": 1, "toMs": 2, "tz": "UTC"}}),
    ));
    refused(query(json!({"range": {"fromMs": 1}})));
    refused(query(json!({"filter": [], "range": 3})));
}

#[test]
fn a_range_must_start_before_it_ends_and_not_before_zero() {
    refused(query(json!({"range": {"fromMs": 2_000, "toMs": 2_000}})));
    refused(query(json!({"range": {"fromMs": 3_000, "toMs": 2_000}})));
    refused(query(json!({"range": {"fromMs": -1, "toMs": 2_000}})));
}

#[test]
fn a_digest_must_be_sixteen_lowercase_hex_digits() {
    let with = |digest: Value| {
        query(json!({
            "cursor": cursor(json!({"filterDigest": digest})),
            "filter": {"apps": ["a"]},
        }))
    };
    assert!(decode(&with(json!(DIGEST))).is_ok());
    for bad in [
        json!(""),
        json!("0123456789abcde"),
        json!("0123456789abcdef0"),
        json!("0123456789ABCDEF"),
        json!("0123456789abcdeg"),
        json!(16),
    ] {
        refused(with(bad));
    }
    // `null` says "no digest", as an absent field does.
    assert!(decode(&with(json!(null))).is_ok());
}

#[test]
fn a_cursor_still_needs_a_positive_id_and_no_other_field() {
    refused(query(json!({"cursor": cursor(json!({"id": 0}))})));
    refused(query(json!({"cursor": cursor(json!({"extra": 1}))})));
}

#[test]
fn a_digest_cursor_decodes_as_a_query_cursor() {
    let wire = query(json!({
        "cursor": cursor(json!({"filterDigest": DIGEST})),
        "filter": {"apps": ["a"]},
    }));
    let message = decode(&wire).unwrap();
    assert_eq!(
        serde_json::to_value(&message).unwrap()["cursor"]["filterDigest"],
        DIGEST
    );
}

#[test]
fn history_evidence_refuses_a_filter_digest_and_still_takes_three_fields() {
    let evidence =
        |event: Value| json!({"action": "historyEvidence", "requestId": "q1", "event": event});
    refused(evidence(cursor(json!({"filterDigest": DIGEST}))));
    assert!(matches!(
        decode(&evidence(cursor(json!({})))).unwrap(),
        ClientMessage::HistoryEvidence { .. }
    ));
}

#[test]
fn a_filtered_query_debugs_as_the_fixed_history_marker() {
    let message = decode(&query(json!({
        "cursor": cursor(json!({"filterDigest": DIGEST})),
        "filter": {"apps": ["secret-app-canary"], "hosts": ["secret-host-canary"]},
        "range": {"fromMs": 1_000, "toMs": 2_000},
    })))
    .unwrap();
    assert_eq!(format!("{message:?}"), "ClientMessage(History)");
    assert_eq!(format!("{message:#?}"), "ClientMessage(History)");
}
