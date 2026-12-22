use super::*;

const NOW: i64 = 10 * DAY_MS;
const RECENT: i64 = NOW - DAY_MS;
const BASELINE: i64 = RECENT - DAY_MS;
const GENERATION: &str = "000000000000002a";

fn event(id: i64, ts: i64, app: &str, host: &str, port: i64, action: &str, repeats: i64) -> Value {
    json!({
        "id": id, "ts_ms": ts, "process_path": app, "dst_host": host,
        "dst_ip": "192.0.2.1", "dst_port": port, "protocol": "TCP", "action": action,
        "rule_name": "example-rule", "repeat_count": repeats, "truncated": false,
        "possible_duplicate": false, "src_ip": "192.0.2.2", "rule_hash": "unneeded"
    })
}

fn page(head: bool, lo: i64, hi: i64, events: Vec<Value>, next: Option<(i64, i64)>) -> Value {
    json!({
        "generation": GENERATION, "at_head": head, "events": events,
        "window_lo_ms": lo, "window_hi_ms": hi, "partial": null,
        "coverage": [{"kind":"Recorded","start_ms":lo,"end_ms":hi}],
        "gaps": [], "standing":{"stock_default_unobservable":"No", "no_gui_prompts":"No"},
        "end": if next.is_some() { "More" } else { "OldestRecorded" },
        "next_cursor":next.map(|(ts,id)| json!({"tsMs":ts,"id":id,"generation":GENERATION}))
    })
}

fn findings(report: &Value) -> &[Value] {
    report["findings"].as_array().unwrap()
}

fn warns(report: &Value, text: &str) -> bool {
    report["warnings"]
        .as_array()
        .unwrap()
        .iter()
        .any(|warning| warning == text)
}

#[test]
fn boundaries_duplicate_and_older_pages() {
    let mut scan = Scan::new(NOW, 1);
    let shared = event(5, RECENT, "/app", "Example.TEST.", 443, "allow", 1);
    assert!(!scan
        .push(&page(
            true,
            RECENT,
            NOW,
            vec![
                event(7, NOW + 1, "/future", "example.test", 443, "allow", 1),
                event(6, NOW, "/new", "new.test", 443, "allow", 1),
                shared.clone(),
            ],
            Some((RECENT, 5))
        ))
        .unwrap());
    assert!(!scan
        .push(&page(
            false,
            BASELINE,
            RECENT,
            vec![
                shared,
                event(4, RECENT - 1, "/app", "example.test", 443, "allow", 1),
                event(3, BASELINE, "/app", "old.test", 123, "allow", 1),
            ],
            Some((BASELINE, 3))
        ))
        .unwrap());
    assert!(scan
        .push(&page(
            false,
            BASELINE - 1,
            BASELINE,
            vec![
                event(2, BASELINE, "/app", "kept.test", 123, "allow", 1),
                event(1, BASELINE - 1, "/new", "new.test", 443, "allow", 1),
            ],
            Some((BASELINE - 1, 1))
        ))
        .unwrap());
    let report = scan.report();
    assert_eq!(report["recentCount"], 2);
    assert_eq!(report["baselineCount"], 3);
    assert_eq!(report["complete"], true);
    assert!(warns(&report, DUPLICATE));
    assert!(findings(&report).iter().all(|f| f["app"] == "/new"));
    assert!(findings(&report).iter().any(|f| f["kind"] == "app"));
}

#[test]
fn novelty_uses_app_specific_baselines_and_samples() {
    let mut scan = Scan::new(NOW, 1);
    let mut no_fields = event(1, BASELINE, "/missing", "", 0, "allow", 1);
    no_fields["dst_ip"] = Value::Null;
    let mut ip = event(4, RECENT + 1, "/known", "", 123, "deny", 2);
    ip["dst_ip"] = json!("2001:0db8:0000:0000::1");
    assert!(scan
        .push(&page(
            true,
            BASELINE - 1,
            NOW,
            vec![
                event(
                    5,
                    RECENT + 2,
                    "/known",
                    "KNOWN.TEST.",
                    123,
                    "default-deny",
                    1
                ),
                ip,
                event(3, RECENT, "/missing", "new.test", 443, "allow", 1),
                event(2, RECENT - 1, "/known", "known.test", 443, "allow", 1),
                no_fields,
            ],
            None
        ))
        .unwrap());
    let report = scan.report();
    let finds = findings(&report);
    assert!(finds.iter().all(|f| f["app"] == "/known"));
    assert!(finds
        .iter()
        .any(|f| f["kind"] == "destination" && f["value"] == "2001:db8::1"));
    assert!(finds
        .iter()
        .any(|f| f["kind"] == "port" && f["value"] == "tcp/123" && f["count"] == 2));
    let denial = finds.iter().find(|f| f["kind"] == "denial").unwrap();
    assert_eq!(denial["count"], 3);
    for sample in denial["events"].as_array().unwrap() {
        assert_eq!(sample["process_path"], "/known");
        assert_eq!(sample["truncated"], false);
        assert_eq!(sample["rule_name"], "example-rule");
        assert!(sample.get("src_ip").is_none() && sample.get("rule_hash").is_none());
    }
    assert!(warns(&report, MISSING));
}

#[test]
fn no_baseline_still_reports_observed_denials() {
    let mut scan = Scan::new(NOW, 1);
    let mut truncated = event(4, NOW, "/bad", "bad.test", 443, "deny", 10);
    truncated["truncated"] = json!(true);
    let mut duplicate = event(3, NOW, "/bad", "bad.test", 443, "deny", 10);
    duplicate["possible_duplicate"] = json!(true);
    let mut malformed = event(2, NOW, "/bad", "bad.test", 443, "deny", 0);
    malformed["process_path"] = json!({"invalid":"value"});
    let mut input = page(
        true,
        RECENT,
        NOW,
        vec![
            truncated,
            duplicate,
            malformed,
            event(1, RECENT, "/app", "host.test", 443, "blocklist", 3),
        ],
        None,
    );
    input["end"] = json!("RetentionFloor");
    input["partial"] = json!("Gaps");
    input["coverage"][0]["kind"] = json!("Gap");
    assert!(scan.push(&input).unwrap());
    let report = scan.report();
    assert_eq!(report["baselineUsable"], false);
    assert_eq!(report["complete"], false);
    assert_eq!(report["recentCount"], 1);
    assert_eq!(findings(&report).len(), 1);
    assert_eq!(findings(&report)[0]["kind"], "denial");
    for warning in [
        TRUNCATED, DUPLICATE, MALFORMED, GAP, PARTIAL, FLOOR, INCOMPLETE,
    ] {
        assert!(warns(&report, warning), "missing warning {warning}");
    }
}

#[test]
fn covered_observations_remain_usable_when_a_gap_is_reported() {
    let mut scan = Scan::new(NOW, 1);
    let mut input = page(
        true,
        BASELINE - 1,
        NOW,
        vec![
            event(2, RECENT, "/new", "host.test", 443, "allow", 1),
            event(1, BASELINE, "/known", "host.test", 443, "allow", 1),
        ],
        None,
    );
    input["gaps"] = json!([{"start_ms":BASELINE,"end_ms":RECENT,"cause":"disabled"}]);
    assert!(scan.push(&input).unwrap());
    let report = scan.report();
    assert_eq!(report["baselineUsable"], true);
    assert!(warns(&report, GAP) && warns(&report, COVERAGE));
    assert!(findings(&report)
        .iter()
        .any(|f| f["kind"] == "app" && f["app"] == "/new"));
}

#[test]
fn malformed_or_non_advancing_pages_stop_the_scan() {
    let mut scan = Scan::new(NOW, 1);
    assert!(scan.push(&json!({})).is_err());
    assert_eq!(scan.report()["complete"], false);
    let mut scan = Scan::new(NOW, 1);
    assert!(!scan
        .push(&page(true, RECENT, NOW, vec![], Some((RECENT, 1))))
        .unwrap());
    assert!(scan
        .push(&page(false, RECENT, RECENT, vec![], Some((RECENT, 1))))
        .is_err());
    assert!(warns(&scan.report(), INCOMPLETE));
}

#[test]
fn scans_and_findings_are_bounded() {
    let mut scan = Scan::new(NOW, 1);
    scan.pages = MAX_PAGES - 1;
    assert!(scan
        .push(&page(false, RECENT, NOW, vec![], Some((RECENT, 1))))
        .unwrap());
    assert!(warns(&scan.report(), LIMIT));

    let mut scan = Scan::new(NOW, 1);
    scan.bytes = MAX_BYTES - 1;
    assert!(scan.push(&page(true, RECENT, NOW, vec![], None)).unwrap());
    assert!(warns(&scan.report(), LIMIT));

    let mut scan = Scan::new(NOW, 1);
    scan.seen.extend(1..=MAX_ROWS as i64);
    let row = event(
        MAX_ROWS as i64 + 1,
        RECENT,
        "/app",
        "host.test",
        443,
        "allow",
        1,
    );
    assert!(scan
        .push(&page(true, RECENT, NOW, vec![row], None))
        .unwrap());
    assert!(warns(&scan.report(), LIMIT));
    assert_eq!(scan.report()["recentCount"], 0);

    let mut scan = Scan::new(NOW, 1);
    let mut events: Vec<_> = (2..202)
        .rev()
        .map(|id| {
            event(
                id,
                RECENT,
                &format!("/app{id}"),
                "new.test",
                443,
                "allow",
                1,
            )
        })
        .collect();
    events.push(event(1, BASELINE, "/before", "old.test", 443, "allow", 1));
    assert!(scan
        .push(&page(true, BASELINE - 1, NOW, events, None))
        .unwrap());
    let report = scan.report();
    assert_eq!(findings(&report).len(), MAX_FINDINGS);
    assert!(warns(
        &report,
        "Only a limited number of findings are shown."
    ));
}

#[test]
fn isolated_denials_do_not_consume_the_findings_limit() {
    let mut scan = Scan::new(NOW, 1);
    let mut events: Vec<_> = (6..206)
        .rev()
        .map(|id| {
            event(
                id,
                RECENT,
                &format!("/once{id}"),
                "host.test",
                443,
                "deny",
                1,
            )
        })
        .collect();
    events.extend(
        (1..=5)
            .rev()
            .map(|id| event(id, RECENT, "/repeated", "host.test", 443, "deny", 1)),
    );
    assert!(scan
        .push(&page(true, BASELINE - 1, NOW, events, None))
        .unwrap());
    let report = scan.report();
    let found = findings(&report);
    assert_eq!(found.len(), 1);
    assert_eq!(found[0]["app"], "/repeated");
    assert_eq!(found[0]["count"], 5);
    assert_eq!(found[0]["events"].as_array().unwrap().len(), 3);
}

#[test]
fn earliest_surviving_event_is_not_a_recording_start() {
    let mut scan = Scan::new(NOW, 1);
    let mut input = page(
        true,
        BASELINE - 1,
        NOW,
        vec![
            event(2, RECENT, "/new", "host.test", 443, "allow", 1),
            event(1, BASELINE + 1, "/known", "host.test", 443, "allow", 1),
        ],
        None,
    );
    input["retention_floor_ms"] = json!(BASELINE + 1);
    assert!(scan.push(&input).unwrap());
    let report = scan.report();
    assert!(!warns(&report, FLOOR));
    assert_eq!(findings(&report).len(), 1, "a new app is one finding");
}

#[test]
fn digest_only_counts_selected_rows_and_unions_coverage() {
    let mut scan = Scan::new(NOW, 1);
    let boundary = event(5, RECENT, "/app", "host.example", 443, "deny", 9);
    let middle = NOW - 100;
    let mut first = page(
        true,
        middle,
        NOW,
        vec![
            event(9, NOW + 1, "/app", "host.example", 443, "allow", 1),
            event(8, NOW, "/app", "host.example", 443, "allow", 7),
            event(7, NOW - 1, "/app", "host.example", 443, "blocklist", 1),
            event(
                6,
                middle,
                "/app",
                "host.example",
                443,
                "pending-unanswered",
                1,
            ),
        ],
        Some((middle, 6)),
    );
    first["gaps"] = json!([{"start_ms":NOW-120,"end_ms":NOW-70}]);
    assert!(!scan.push(&first).unwrap());

    let mut truncated = event(4, RECENT + 1, "/app", "host.example", 443, "allow", 1);
    truncated["truncated"] = json!(true);
    let mut second = page(
        false,
        BASELINE - 1,
        NOW - 80,
        vec![
            truncated,
            boundary.clone(),
            boundary,
            event(1, RECENT - 1, "/app", "host.example", 443, "allow", 1),
        ],
        None,
    );
    second["coverage"] = json!([
        {"kind":"Recorded","start_ms":RECENT + 40,"end_ms":NOW - 80},
        {"kind":"Gap","start_ms":NOW-120,"end_ms":NOW-90}
    ]);
    second["gaps"] = json!([{"start_ms":NOW-120,"end_ms":NOW-70}]);
    assert!(scan.push(&second).unwrap());
    let digest = &scan.report()["digest"];
    assert_eq!(digest["fromMs"], RECENT);
    assert_eq!(digest["toMs"], NOW);
    assert_eq!(digest["allowed"], 1);
    assert_eq!(digest["denied"], 1);
    assert_eq!(digest["blocklisted"], 1);
    assert_eq!(digest["unanswered"], 1);
    assert_eq!(digest["omitted"], 2);
    assert_eq!(digest["gapMs"], 50);
    assert_eq!(digest["gapRegions"], 1);
    assert_eq!(digest["uncoveredMs"], 40);
    assert_eq!(digest["recordedMs"], DAY_MS - 90);
}

#[test]
fn digest_rule_versions_require_daemon_evidence_from_both_records() {
    let sample = |id, time, answered_by, hash| {
        let mut row = event(id, time, "/app", "host.example", 443, "allow", 1);
        row["rule_name"] = json!("rule\u{202e}name");
        row["rule_hash"] = json!(hash);
        row["answered_by"] = json!(answered_by);
        row
    };
    const A: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    const B: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
    let mut scan = Scan::new(NOW, 1);
    let mut first = page(
        true,
        RECENT,
        NOW,
        vec![
            sample(6, NOW, "rule", A),
            sample(5, NOW - 1, "gui", B),
            sample(4, NOW - 2, "rule", "malformed"),
            sample(3, RECENT, "rule", A),
        ],
        Some((RECENT, 3)),
    );
    assert!(!scan.push(&first).unwrap());
    assert_eq!(scan.report()["digest"]["ruleEvidenceRows"], 2);
    assert_eq!(scan.report()["digest"]["differentVersions"], json!([]));
    let mut second = page(
        false,
        BASELINE - 1,
        RECENT,
        vec![sample(2, RECENT - 1, "rule", B)],
        None,
    );
    assert!(scan.push(&second).unwrap());
    assert_eq!(scan.report()["digest"]["differentVersions"], json!([]));
    first["events"][2]["rule_hash"] = json!(B);
    let mut scan = Scan::new(NOW, 1);
    scan.push(&first).unwrap();
    second["events"] = json!([]);
    scan.push(&second).unwrap();
    let digest = &scan.report()["digest"];
    assert_eq!(digest["ruleEvidenceRows"], 3);
    assert_eq!(
        digest["differentVersions"],
        json!([{"name":"rulename","firstMs":RECENT,"lastMs":NOW}])
    );
    assert!(!digest.to_string().contains(A));
    assert!(!digest.to_string().contains(B));
}
