use super::*;

#[test]
fn a_valid_request_id_becomes_the_corr_and_an_invalid_one_does_not() {
    assert_eq!(
        Corr::from_request_id("t-abc-1").unwrap().as_str(),
        "t-abc-1"
    );
    assert!(Corr::from_request_id(&"a".repeat(64)).is_some());
    assert!(Corr::from_request_id(&"a".repeat(65)).is_none());
    for bad in ["", "has space", "a/b", "a_b", "ü", "a\nb", "a\"b"] {
        assert!(Corr::from_request_id(bad).is_none(), "{bad:?}");
    }
}

#[test]
fn assigned_and_local_and_internal_have_their_documented_shapes() {
    let assigned = Corr::assigned(7, 3);
    assert_eq!(assigned.as_str(), "b-7-3");
    assert_eq!(assigned.conn(), 7);
    assert!(Corr::local().as_str().starts_with("b-local-"));
    let internal = Corr::internal("enforce");
    assert!(internal.as_str().starts_with("i-enforce-"));
    assert_eq!(internal.conn(), 0);
    for corr in [assigned, Corr::local(), internal] {
        assert!(valid_request_id(corr.as_str()), "{corr}");
    }
}

#[test]
fn the_internal_counter_only_goes_up() {
    let n = |corr: &Corr| -> u64 { corr.as_str().rsplit('-').next().unwrap().parse().unwrap() };
    let first = Corr::internal("test");
    let second = Corr::internal("test");
    let third = Corr::local();
    assert!(n(&first) < n(&second) && n(&second) < n(&third));
}

#[test]
fn connection_numbers_are_distinct_and_start_above_zero() {
    let a = next_conn();
    let b = next_conn();
    assert!(a >= 1 && b > a);
}

#[test]
fn on_conn_keeps_the_text() {
    let corr = Corr::from_request_id("t-1").unwrap().on_conn(4);
    assert_eq!((corr.as_str(), corr.conn()), ("t-1", 4));
}

#[test]
fn display_and_debug_print_only_the_validated_text() {
    let corr = Corr::from_request_id("t-abc-1").unwrap().on_conn(9);
    assert_eq!(corr.to_string(), "t-abc-1");
    assert_eq!(format!("{corr:?}"), "Corr(t-abc-1)");
}

#[test]
fn an_inbound_debug_names_the_corr_and_action_but_not_the_payload() {
    let inbound = Inbound {
        corr: Corr::assigned(1, 1),
        message: ClientMessage::AddRule {
            rule: serde_json::json!({"name": "CANARYRULE", "host": "canary.example.invalid"}),
            request_id: Some("t-1".into()),
            reply: None,
        },
    };
    let shown = format!("{inbound:?}");
    assert!(
        shown.contains("b-1-1") && shown.contains("addRule"),
        "{shown}"
    );
    assert!(
        !shown.contains("CANARY") && !shown.contains("canary"),
        "{shown}"
    );
    let local = Inbound::from(ClientMessage::Undo);
    assert!(local.corr.as_str().starts_with("b-local-"));
}
