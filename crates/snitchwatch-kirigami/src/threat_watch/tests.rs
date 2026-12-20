use std::time::{Duration, Instant};

use serde_json::{json, Value};

use super::*;

fn reply(enabled: bool, entries: &[(&str, &str)]) -> Value {
    let findings: Vec<Value> = entries
        .iter()
        .enumerate()
        .map(|(id, (feed, entry))| {
            json!({"id": id, "feedId": feed, "feedName": "Name", "matchedEntry": entry,
                "count": 1, "connection": {"dstIp": "203.0.113.9", "process": "curl"}})
        })
        .collect();
    json!({"outcome":"findings","status":{"enabled": enabled},"findings":findings,"cap":200})
}

fn mins(start: Instant, minutes: u64) -> Instant {
    start + Duration::from_secs(minutes * 60)
}

#[test]
fn the_first_snapshot_announces_what_the_user_has_not_been_told() {
    let mut gate = ThreatNotifier::default();
    let now = Instant::now();
    let seen = gate.observe(
        &reply(true, &[("a", "1.1.1.1"), ("a", "2.2.2.0/24")]),
        now,
        false,
    );
    assert_eq!(seen.post, Some(2));
    assert_eq!(seen.delay, POLL_ENABLED);
}

#[test]
fn a_finding_is_announced_once() {
    let mut gate = ThreatNotifier::default();
    let now = Instant::now();
    let snapshot = reply(true, &[("a", "1.1.1.1")]);
    assert_eq!(gate.observe(&snapshot, now, false).post, Some(1));
    assert_eq!(gate.observe(&snapshot, mins(now, 30), false).post, None);
}

#[test]
fn a_burst_inside_the_window_becomes_one_notice_with_a_count_after_it() {
    let mut gate = ThreatNotifier::default();
    let t0 = Instant::now();
    assert_eq!(
        gate.observe(&reply(true, &[("a", "1.1.1.1")]), t0, false)
            .post,
        Some(1)
    );
    let more = reply(
        true,
        &[("a", "1.1.1.1"), ("a", "2.2.2.2"), ("b", "3.3.3.3")],
    );
    assert_eq!(gate.observe(&more, mins(t0, 1), false).post, None);
    assert_eq!(gate.observe(&more, mins(t0, 9), false).post, None);
    // The window is over: one notice for the two not yet told, not three.
    assert_eq!(gate.observe(&more, mins(t0, 10), false).post, Some(2));
    assert_eq!(gate.observe(&more, mins(t0, 40), false).post, None);
}

#[test]
fn entries_are_deduplicated_by_feed_and_matched_entry_not_by_finding() {
    let mut gate = ThreatNotifier::default();
    let now = Instant::now();
    // Two addresses of one listed range: one entry. The same text in another
    // feed is another entry.
    let snapshot = reply(
        true,
        &[
            ("a", "198.51.100.0/24"),
            ("a", "198.51.100.0/24"),
            ("b", "198.51.100.0/24"),
        ],
    );
    assert_eq!(gate.observe(&snapshot, now, false).post, Some(2));
    // A bridge restart renumbers findings; the entry is still the same one.
    let renumbered = reply(true, &[("b", "198.51.100.0/24"), ("a", "198.51.100.0/24")]);
    assert_eq!(gate.observe(&renumbered, mins(now, 60), false).post, None);
}

#[test]
fn silent_mode_posts_nothing_and_tells_nothing() {
    let mut gate = ThreatNotifier::default();
    let now = Instant::now();
    let snapshot = reply(true, &[("a", "1.1.1.1")]);
    assert_eq!(gate.observe(&snapshot, now, true).post, None);
    assert_eq!(gate.told_len(), 0);
    // Out of silent mode the user hears of it, and silent mode used no window.
    assert_eq!(gate.observe(&snapshot, mins(now, 1), false).post, Some(1));
}

#[test]
fn turning_the_feeds_off_forgets_what_was_told_but_not_the_clock() {
    let mut gate = ThreatNotifier::default();
    let t0 = Instant::now();
    let snapshot = reply(true, &[("a", "1.1.1.1")]);
    assert_eq!(gate.observe(&snapshot, t0, false).post, Some(1));
    let off = gate.observe(&reply(false, &[]), mins(t0, 1), false);
    assert_eq!((off.post, off.delay), (None, POLL_DISABLED));
    assert_eq!(gate.told_len(), 0);
    // Back on with the same entry inside the window: held, not a free repeat.
    assert_eq!(gate.observe(&snapshot, mins(t0, 2), false).post, None);
    assert_eq!(gate.observe(&snapshot, mins(t0, 10), false).post, Some(1));
}

#[test]
fn what_is_remembered_is_bounded() {
    let mut gate = ThreatNotifier::default();
    let t0 = Instant::now();
    for batch in 0..12u64 {
        let owned: Vec<String> = (0..200).map(|n| format!("10.{batch}.{n}.1")).collect();
        let entries: Vec<(&str, &str)> = owned.iter().map(|e| ("a", e.as_str())).collect();
        gate.observe(&reply(true, &entries), mins(t0, batch * 10), false);
        assert!(gate.told_len() <= 1024, "{}", gate.told_len());
    }
}

#[test]
fn a_hostile_reply_cannot_grow_memory_or_post_a_wrong_count() {
    let mut gate = ThreatNotifier::default();
    let now = Instant::now();
    let huge: Vec<Value> = (0..5000)
        .map(|n| json!({"feedId":"a","matchedEntry": format!("e{n}"),"connection":{}}))
        .collect();
    let hostile = json!({"outcome":"findings","status":{"enabled":true},"findings":huge});
    let seen = gate.observe(&hostile, now, false);
    assert!(seen.post.unwrap() <= 500, "{:?}", seen.post);
    // Malformed entries are skipped, long text is cut to a bounded key.
    let junk = json!({"outcome":"findings","status":{"enabled":true},"findings":[
        1, "x", {}, {"feedId":3,"matchedEntry":"e"}, {"feedId":"a"},
        {"feedId":"a","matchedEntry":"z".repeat(100_000)}]});
    let mut fresh = ThreatNotifier::default();
    assert_eq!(fresh.observe(&junk, now, false).post, Some(1));
}

#[test]
fn anything_but_a_findings_reply_posts_nothing_and_slows_down() {
    let mut gate = ThreatNotifier::default();
    let now = Instant::now();
    for odd in [
        json!({}),
        json!({"outcome":"unavailable"}),
        json!({"outcome":"failed"}),
        json!({"outcome":"findings"}),
        json!({"outcome":"findings","status":{"enabled":true},"findings":"no"}),
    ] {
        let seen = gate.observe(&odd, now, false);
        assert_eq!((seen.post, seen.delay), (None, POLL_DISABLED), "{odd}");
    }
}

#[test]
fn the_notice_is_fixed_words_and_a_number_never_a_finding() {
    let (summary, one) = notice_text(1);
    assert!(summary.starts_with("Snitchwatch"), "{summary}");
    assert!(
        one.contains("Threat Feeds") && one.contains("not proof"),
        "{one}"
    );
    let (_, many) = notice_text(7);
    assert!(many.contains('7'), "{many}");
    for text in [&one, &many] {
        assert!(!text.contains(['<', '>', '&', '/', ':']), "{text}");
    }
}

fn wire_finding(entry: &str) -> snitchwatch_bridge::threat_feeds::findings::Finding {
    use snitchwatch_bridge::threat_feeds::findings::{ConnectionSummary, Finding};
    Finding {
        id: 1,
        feed_id: "feodo-ipblocklist".into(),
        feed_name: "Feed".into(),
        matched_entry: entry.into(),
        list_updated_ms: 1,
        first_seen_ms: 2,
        last_seen_ms: 3,
        count: 1,
        connection: ConnectionSummary {
            process: "curl".into(),
            process_path: None,
            dst_ip: "203.0.113.9".into(),
            dst_host: String::new(),
            dst_port: 443,
            protocol: "tcp".into(),
            action: None,
        },
    }
}

fn received(
    connection_id: u64,
    request_id: &str,
    findings: Vec<snitchwatch_bridge::threat_feeds::findings::Finding>,
) -> crate::bridge_runtime::ReceivedServerMessage {
    use snitchwatch_bridge::ws_messages::{ServerMessage, ThreatFeedsOutcome, ThreatFeedsStatus};
    crate::bridge_runtime::ReceivedServerMessage {
        connection_id,
        message: ServerMessage::ThreatFeedsResult {
            request_id: request_id.into(),
            outcome: ThreatFeedsOutcome::Findings {
                status: ThreatFeedsStatus {
                    enabled: true,
                    persistent: true,
                    consent_text_id: "threat-feeds-v1".into(),
                    refresh_interval_secs: 21600,
                    feeds: vec![],
                    feeds_digest: String::new(),
                    reconsent_required: false,
                    max_list_age_secs: 0,
                },
                findings,
                cap: 200,
            },
        },
    }
}

#[test]
fn the_request_decodes_as_the_findings_ask_with_a_valid_id() {
    use snitchwatch_bridge::ws_messages::{valid_request_id, ClientMessage};
    let message = findings_request("threat-watch-7").expect("a request");
    assert!(
        matches!(&message, ClientMessage::ThreatFeedsFindings { request_id } if request_id == "threat-watch-7")
    );
    assert!(valid_request_id("threat-watch-18446744073709551615"));
}

#[test]
fn only_the_findings_answer_to_this_request_on_this_session_is_taken() {
    let mine = received(5, "threat-watch-1", vec![wire_finding("203.0.113.0/24")]);
    assert!(reply_value(&mine, 5, "threat-watch-1").is_some());
    assert!(
        reply_value(&mine, 5, "threat-watch-2").is_none(),
        "another request"
    );
    assert!(
        reply_value(&mine, 6, "threat-watch-1").is_none(),
        "another session"
    );
    let other = crate::bridge_runtime::ReceivedServerMessage {
        connection_id: 5,
        message: snitchwatch_bridge::ws_messages::ServerMessage::Authenticated {
            capabilities: vec![],
        },
    };
    assert!(reply_value(&other, 5, "threat-watch-1").is_none());
}

#[test]
fn a_real_bridge_answer_makes_the_gate_post_once_with_the_right_count() {
    let mut gate = ThreatNotifier::default();
    let now = Instant::now();
    let answer = received(
        5,
        "threat-watch-1",
        vec![wire_finding("203.0.113.0/24"), wire_finding("198.51.100.7")],
    );
    let value = reply_value(&answer, 5, "threat-watch-1").unwrap();
    let seen = gate.observe(&value, now, false);
    assert_eq!(seen.post, Some(2));
    assert_eq!(seen.delay, POLL_ENABLED);
    assert_eq!(gate.observe(&value, mins(now, 60), false).post, None);
}
