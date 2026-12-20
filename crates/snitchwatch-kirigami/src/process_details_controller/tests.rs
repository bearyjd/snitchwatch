use super::*;

#[test]
fn reply_requires_the_same_session_request_and_row() {
    let request = Pending {
        id: "pd-one".into(),
        selection: Some("ask-1".into()),
        sent: Instant::now(),
        disabling: false,
    };
    assert!(request.matches("pd-one", Some("ask-1")));
    assert!(!request.matches("pd-two", Some("ask-1")));
    assert!(!request.matches("pd-one", Some("ask-2")));
    assert!(!request.matches("pd-one", None));
}

#[test]
fn inspection_rejects_a_row_from_another_service_generation() {
    assert_eq!(row_session("27:"), Some(27));
    assert_eq!(row_session("26:"), Some(26));
    assert_eq!(row_session("27"), None);
    assert_eq!(row_session(""), None);
}

#[test]
fn failed_disable_explains_the_live_and_saved_states_separately() {
    let settings = Settings {
        enabled: false,
        persistent: false,
        consent: None,
    };
    assert!(settings_notice(&settings, true).contains("capture may resume after restarting"));
    assert!(!settings_notice(&settings, false).contains("capture may resume"));
}
