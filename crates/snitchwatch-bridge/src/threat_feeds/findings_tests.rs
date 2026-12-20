use super::findings::*;

fn finding(entry: &str, ip: &str, process: &str, at: i64) -> Finding {
    Finding {
        id: 0,
        feed_id: "feodo-ipblocklist".into(),
        feed_name: "abuse.ch Feodo Tracker".into(),
        matched_entry: entry.into(),
        list_updated_ms: 1_000,
        first_seen_ms: at,
        last_seen_ms: at,
        count: 1,
        connection: ConnectionSummary {
            process: process.into(),
            process_path: Some(format!("/usr/bin/{process}")),
            dst_ip: ip.into(),
            dst_host: String::new(),
            dst_port: 443,
            protocol: "tcp".into(),
            action: Some("allow".into()),
        },
    }
}

#[test]
fn the_ring_starts_empty_and_assigns_increasing_ids() {
    let mut ring = Ring::default();
    assert!(ring.is_empty());
    ring.record(finding("1.1.1.1", "1.1.1.1", "curl", 10));
    ring.record(finding("2.2.2.2", "2.2.2.2", "curl", 20));
    let ids: Vec<u64> = ring.snapshot().iter().map(|f| f.id).collect();
    assert_eq!(ids.len(), 2);
    assert!(ids[0] != ids[1] && ids.iter().all(|id| *id > 0));
}

#[test]
fn the_snapshot_lists_the_most_recently_seen_first() {
    let mut ring = Ring::default();
    ring.record(finding("1.1.1.1", "1.1.1.1", "a", 10));
    ring.record(finding("2.2.2.2", "2.2.2.2", "a", 20));
    ring.record(finding("1.1.1.1", "1.1.1.1", "a", 30));
    let all = ring.snapshot();
    let seen: Vec<&str> = all.iter().map(|f| f.matched_entry.as_str()).collect();
    assert_eq!(seen, ["1.1.1.1", "2.2.2.2"]);
}

#[test]
fn a_repeat_of_the_same_entry_and_program_counts_instead_of_adding_a_row() {
    let mut ring = Ring::default();
    ring.record(finding("1.1.1.1", "1.1.1.1", "curl", 10));
    ring.record(finding("1.1.1.1", "1.1.1.1", "curl", 25));
    ring.record(finding("1.1.1.1", "1.1.1.1", "curl", 40));
    let all = ring.snapshot();
    assert_eq!(all.len(), 1);
    assert_eq!(
        (all[0].count, all[0].first_seen_ms, all[0].last_seen_ms),
        (3, 10, 40)
    );
}

#[test]
fn a_different_program_or_entry_is_its_own_finding() {
    let mut ring = Ring::default();
    ring.record(finding("1.1.1.0/24", "1.1.1.1", "curl", 10));
    ring.record(finding("1.1.1.0/24", "1.1.1.1", "wget", 12));
    ring.record(finding("2.2.2.0/24", "2.2.2.2", "curl", 13));
    assert_eq!(ring.len(), 3);
}

#[test]
fn many_addresses_in_one_listed_range_are_one_finding_with_a_count() {
    // 200 distinct destinations in one netblock must not flush the ring.
    let mut ring = Ring::default();
    ring.record(finding("9.9.9.9", "9.9.9.9", "other", 1));
    for i in 0..(FINDINGS_CAP as i64 + 50) {
        let ip = format!("1.1.{}.{}", i / 250, i % 250 + 1);
        ring.record(finding("1.1.0.0/16", &ip, "curl", 10 + i));
    }
    let all = ring.snapshot();
    assert_eq!(all.len(), 2);
    let range = all.iter().find(|f| f.connection.process == "curl").unwrap();
    assert_eq!(range.count, FINDINGS_CAP as u32 + 50);
    // The latest destination is the one shown.
    assert_eq!(range.connection.dst_ip, "1.1.0.250");
    assert!(all.iter().any(|f| f.connection.process == "other"));
}

#[test]
fn a_clock_that_goes_backwards_does_not_make_new_findings_the_eviction_candidate() {
    let mut ring = Ring::default();
    for i in 0..FINDINGS_CAP as i64 {
        let ip = format!("10.0.{i}.1");
        ring.record(finding(&ip, &ip, "curl", 1_000_000 + i));
    }
    // The wall clock jumps back a day; these are the newest findings.
    for i in 0..10 {
        let ip = format!("20.0.{i}.1");
        ring.record(finding(&ip, &ip, "curl", 5 + i));
    }
    let all = ring.snapshot();
    assert_eq!(all.len(), FINDINGS_CAP);
    let entries: Vec<&str> = all.iter().map(|f| f.matched_entry.as_str()).collect();
    for i in 0..10 {
        assert!(entries.contains(&format!("20.0.{i}.1").as_str()), "{i}");
    }
    // The oldest by arrival went, not the newest.
    assert!(!entries.contains(&"10.0.0.1"));
    // And the snapshot lists the newest arrival first.
    assert_eq!(all[0].matched_entry, "20.0.9.1");
}

#[test]
fn the_ring_is_bounded_and_evicts_the_least_recently_seen() {
    let mut ring = Ring::default();
    for i in 0..(FINDINGS_CAP as i64 + 25) {
        let ip = format!("10.{}.{}.1", i / 250, i % 250);
        ring.record(finding(&ip, &ip, "curl", i));
    }
    assert_eq!(ring.len(), FINDINGS_CAP);
    let all = ring.snapshot();
    assert_eq!(all[0].last_seen_ms, FINDINGS_CAP as i64 + 24);
    assert_eq!(all.last().unwrap().last_seen_ms, 25);
}

#[test]
fn a_refreshed_old_finding_survives_eviction() {
    let mut ring = Ring::default();
    ring.record(finding("9.9.9.9", "9.9.9.9", "old", 0));
    for i in 1..FINDINGS_CAP as i64 {
        let ip = format!("10.0.{}.1", i);
        ring.record(finding(&ip, &ip, "curl", i));
    }
    ring.record(finding("9.9.9.9", "9.9.9.9", "old", 1_000));
    ring.record(finding("8.8.8.8", "8.8.8.8", "new", 1_001));
    assert!(ring
        .snapshot()
        .iter()
        .any(|f| f.connection.process == "old"));
}

#[test]
fn clear_empties_the_ring() {
    let mut ring = Ring::default();
    ring.record(finding("1.1.1.1", "1.1.1.1", "curl", 1));
    ring.clear();
    assert!(ring.is_empty() && ring.snapshot().is_empty());
}

#[test]
fn findings_serialize_in_camel_case() {
    let json = serde_json::to_value(finding("1.1.1.1", "1.1.1.1", "curl", 5)).unwrap();
    assert_eq!(json["feedName"], "abuse.ch Feodo Tracker");
    assert_eq!(json["matchedEntry"], "1.1.1.1");
    assert_eq!(json["listUpdatedMs"], 1000);
    assert_eq!(json["connection"]["dstPort"], 443);
}
