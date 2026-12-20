use super::*;
use serde_json::json;
use std::collections::VecDeque;

const GEN: &str = "0123456789abcdef";
const NOW_MS: i64 = 1_766_080_800_000;

fn t(ms: i64) -> String {
    format!("t{ms}")
}

fn cursor(ts: i64, id: i64) -> Value {
    json!({"generation": GEN, "tsMs": ts, "id": id, "filterDigest": "00ff00ff00ff00ff"})
}

fn base() -> Value {
    json!({"action": "historyQuery", "limit": 50})
}

/// A page the way the bridge serialises a filtered one.
fn page(events: Vec<Value>, partial: Option<&str>, end: &str, next: Option<Value>) -> Value {
    let mut page = json!({
        "generation": GEN, "events": events, "gaps": [], "end": end,
        "next_cursor": next, "examined": 20000, "matched": 0,
        "scannedFromMs": 1000, "scannedToMs": 5000, "gapsScope": "window",
    });
    if let Some(partial) = partial {
        page["partial"] = json!(partial);
    }
    page
}

/// Zero matches, cut by the scan cap: the `n`th such page of a run, scanning
/// back one span further each time.
fn empty(n: i64) -> Value {
    let mut p = page(vec![], Some("Scan"), "More", Some(cursor(9000 - n, 7)));
    p["scannedToMs"] = json!(10_000 - n * 1000);
    p["scannedFromMs"] = json!(9_000 - n * 1000);
    p
}

fn found() -> Value {
    page(
        vec![json!({"ts_ms": 4000, "id": 3, "action": "deny"})],
        None,
        "More",
        Some(cursor(3999, 2)),
    )
}

enum Reply {
    Page(Value),
    Outcome(&'static str),
}

/// A scripted bridge: records every request and answers from the script.
#[derive(Default)]
struct Fake {
    sent: Vec<Value>,
    script: VecDeque<Reply>,
}

#[derive(Debug)]
enum Done {
    Shown(Value),
    Failed(Failure),
    Blocked,
}

/// One user action, the way the controller does it: send, read the reply,
/// follow `Continue`, resend the same request on `Retry`.
fn act(search: &mut Search, fake: &mut Fake, mut cursor: Option<Value>, now: Instant) -> Done {
    search.begin_action();
    loop {
        let mut request = base();
        if let Some(cursor) = &cursor {
            request["cursor"] = cursor.clone();
        }
        if search.apply(&mut request) == Applied::Blocked {
            return Done::Blocked;
        }
        fake.sent.push(request);
        match fake.script.pop_front().expect("the script ran out") {
            Reply::Page(page) => match search.on_page(&page) {
                Next::Show => return Done::Shown(page),
                Next::Continue(next) => cursor = Some(next),
            },
            Reply::Outcome(outcome) => match search.on_failure(outcome, now) {
                Failure::Retry(_) => continue,
                other => return Done::Failed(other),
            },
        }
    }
}

fn fake(script: Vec<Reply>) -> Fake {
    Fake {
        sent: vec![],
        script: script.into(),
    }
}

fn capable(text: &str, choice: RangeChoice) -> Search {
    let mut search = Search::default();
    search.set_capable(true);
    search.edit(text, choice);
    assert!(search.commit(NOW_MS), "a new scope is a change");
    search
}

/// A reply to a freshly built request (what `on_page` is only ever given).
fn feed(search: &mut Search, page: &Value) -> Next {
    search.apply(&mut base());
    search.on_page(page)
}

fn state(search: &Search) -> Value {
    search.to_json(&t)
}

// ---- capability gate ----

#[test]
fn without_the_capability_no_filter_or_range_is_ever_sent() {
    let mut search = Search::default();
    search.edit("app:firefox verdict:deny", RangeChoice::LastHour);
    search.commit(NOW_MS);
    for cursor in [None, Some(cursor(5, 5))] {
        let mut request = base();
        if let Some(cursor) = cursor {
            request["cursor"] = cursor;
        }
        let before = request.clone();
        assert_eq!(search.apply(&mut request), Applied::No);
        assert_eq!(request, before, "an older bridge refuses extra fields");
        assert!(request.get("filter").is_none() && request.get("range").is_none());
    }
}

#[test]
fn with_the_capability_the_request_carries_the_parsed_filter_and_range() {
    let mut search = capable("app:firefox verdict:deny", RangeChoice::LastHour);
    let mut request = base();
    assert_eq!(search.apply(&mut request), Applied::Scoped);
    let Wire::Filter(expected) = parse_history_terms("app:firefox verdict:deny").wire() else {
        panic!("sendable")
    };
    assert_eq!(request["filter"], expected);
    assert_eq!(
        request["range"],
        json!({"fromMs": NOW_MS - 3_600_000, "toMs": NOW_MS + 1})
    );
}

#[test]
fn a_range_alone_is_scoped_and_a_filter_alone_has_no_range() {
    let mut search = capable("", RangeChoice::Last24Hours);
    let mut request = base();
    assert_eq!(search.apply(&mut request), Applied::Scoped);
    assert!(request.get("filter").is_none() && request["range"]["fromMs"].is_i64());
    let mut search = capable("host:example.org", RangeChoice::All);
    let mut request = base();
    assert_eq!(search.apply(&mut request), Applied::Scoped);
    assert!(request.get("range").is_none() && request["filter"]["hosts"][0] == "example.org");
}

#[test]
fn nothing_typed_sends_no_scope_even_with_the_capability() {
    let mut search = Search::default();
    search.set_capable(true);
    search.edit("", RangeChoice::All);
    search.commit(NOW_MS);
    let mut request = base();
    assert_eq!(search.apply(&mut request), Applied::No);
    assert_eq!(request, base());
}

#[test]
fn a_search_that_is_not_what_was_typed_is_not_sent() {
    let mut search = capable("app:\"firefox", RangeChoice::All);
    assert_eq!(search.apply(&mut base()), Applied::Blocked);
    assert_eq!(state(&search)["state"], "blocked");
    assert_eq!(state(&search)["text"], BLOCKED_TEXT);
    let mut search = Search::default();
    search.set_capable(true);
    search.edit(
        "",
        RangeChoice::Custom {
            from_ms: 10,
            to_ms: 5,
        },
    );
    assert!(search.commit(NOW_MS));
    assert_eq!(search.apply(&mut base()), Applied::Blocked, "bad range");
}

// ---- scope changes ----

#[test]
fn only_a_real_edit_arms_the_debounce_and_only_a_new_scope_re_queries() {
    let mut search = Search::default();
    search.set_capable(true);
    assert!(search.edit("app:a", RangeChoice::All));
    assert!(
        !search.edit("app:a", RangeChoice::All),
        "same text and range"
    );
    assert!(search.commit(NOW_MS));
    assert!(
        !search.commit(NOW_MS),
        "nothing changed since the last commit"
    );
    assert!(search.edit("app:b", RangeChoice::All));
    assert!(search.commit(NOW_MS));
    assert!(search.edit("app:b", RangeChoice::LastHour));
    assert!(search.commit(NOW_MS));
}

#[test]
fn an_edit_does_not_change_what_is_sent_until_it_is_committed() {
    let mut search = capable("app:a", RangeChoice::All);
    search.edit("app:b", RangeChoice::All);
    let mut request = base();
    search.apply(&mut request);
    assert_eq!(
        request["filter"]["apps"][0], "a",
        "the debounce has not fired"
    );
    assert_eq!(state(&search)["chips"][0]["value"], "b", "chips are live");
}

// ---- cursor ----

#[test]
fn the_bridges_cursor_and_digest_are_echoed_verbatim() {
    let mut search = capable("app:fox", RangeChoice::All);
    let next = cursor(8999, 7);
    let mut bridge = fake(vec![
        Reply::Page(page(vec![], Some("Scan"), "More", Some(next.clone()))),
        Reply::Page(found()),
    ]);
    act(&mut search, &mut bridge, None, Instant::now());
    assert_eq!(bridge.sent.len(), 2);
    assert!(bridge.sent[0].get("cursor").is_none(), "the first has none");
    assert_eq!(bridge.sent[1]["cursor"], next);
    assert_eq!(bridge.sent[1]["cursor"]["filterDigest"], "00ff00ff00ff00ff");
}

// ---- auto-continue ----

#[test]
fn eight_zero_match_pages_are_followed_and_then_the_user_is_asked() {
    let mut search = capable("app:fox", RangeChoice::All);
    let mut bridge = fake((0..12).map(|n| Reply::Page(empty(n))).collect());
    let done = act(&mut search, &mut bridge, None, Instant::now());
    assert_eq!(bridge.sent.len(), 1 + AUTO_CONTINUE_MAX as usize);
    assert_eq!(bridge.script.len(), 3, "it stopped, it did not drain");
    let Done::Shown(shown) = done else {
        panic!("{done:?}")
    };
    assert_eq!(
        shown["next_cursor"],
        cursor(9000 - 8, 7),
        "the user continues from here"
    );
    let json = state(&search);
    assert_eq!(json["state"], "noMatches");
    assert_eq!(json["canSearchOlder"], true);
    assert_eq!(json["examined"], 9 * 20000);
    // T2 from the first page's scannedToMs, T1 from the last page's scannedFromMs.
    assert_eq!(json["toMs"], 10_000);
    assert_eq!(json["fromMs"], 9_000 - 8 * 1000);
    assert_eq!(
        json["text"],
        format!(
            "No matches between t1000 and t10000 ({} events checked). Search older?",
            9 * 20000
        )
    );
}

#[test]
fn the_cap_starts_again_with_each_user_action() {
    let mut search = capable("app:fox", RangeChoice::All);
    let mut bridge = fake((0..9).map(|n| Reply::Page(empty(n))).collect());
    let Done::Shown(first) = act(&mut search, &mut bridge, None, Instant::now()) else {
        panic!()
    };
    // "Search older?": the next action follows another eight.
    let mut more = fake((0..9).map(|n| Reply::Page(empty(n))).collect());
    act(
        &mut search,
        &mut more,
        Some(first["next_cursor"].clone()),
        Instant::now(),
    );
    assert_eq!(more.sent.len(), 1 + AUTO_CONTINUE_MAX as usize);
    assert_eq!(more.sent[0]["cursor"], first["next_cursor"]);
    assert_eq!(
        state(&search)["examined"],
        9 * 20000,
        "checked counts this action"
    );
}

#[test]
fn a_page_with_matches_ends_the_run() {
    let mut search = capable("app:fox", RangeChoice::All);
    let mut bridge = fake(vec![
        Reply::Page(empty(0)),
        Reply::Page(empty(1)),
        Reply::Page(found()),
        Reply::Page(empty(2)),
    ]);
    let done = act(&mut search, &mut bridge, None, Instant::now());
    assert_eq!(bridge.sent.len(), 3);
    assert!(matches!(done, Done::Shown(p) if p["events"][0]["id"] == 3));
    let json = state(&search);
    assert_eq!(json["state"], "shown");
    assert_eq!(json["examined"], 3 * 20000);
    assert!(json["text"]
        .as_str()
        .unwrap()
        .starts_with("Showing matches between t"));
    assert!(json["text"].as_str().unwrap().ends_with("60000 checked"));
}

#[test]
fn the_range_start_stops_paging() {
    let mut search = capable("app:fox", RangeChoice::LastHour);
    let mut bridge = fake(vec![
        Reply::Page(empty(0)),
        Reply::Page(page(vec![], None, "RangeStart", None)),
        Reply::Page(found()),
    ]);
    act(&mut search, &mut bridge, None, Instant::now());
    assert_eq!(bridge.sent.len(), 2);
    let json = state(&search);
    assert_eq!(json["state"], "noMatches");
    assert_eq!(json["canSearchOlder"], false);
    assert!(!json["text"].as_str().unwrap().contains("Search older"));
    // A page that ends the range is final even if it also says it was cut.
    let mut search = capable("app:fox", RangeChoice::LastHour);
    let cut = page(vec![], Some("Scan"), "RangeStart", Some(cursor(1, 1)));
    assert_eq!(feed(&mut search, &cut), Next::Show);
}

#[test]
fn only_the_zero_match_cuts_are_followed() {
    for (partial, end) in [
        (Some("Bytes"), "More"),
        (Some("Gaps"), "More"),
        (None, "More"),
        (Some("Scan"), "OldestRecorded"),
        (Some("Scan"), "RetentionFloor"),
    ] {
        let mut search = capable("app:fox", RangeChoice::All);
        let p = page(vec![], partial, end, Some(cursor(1, 1)));
        assert_eq!(feed(&mut search, &p), Next::Show, "{partial:?} {end}");
    }
    for partial in ["Scan", "Time", "Busy"] {
        let mut search = capable("app:fox", RangeChoice::All);
        let p = page(vec![], Some(partial), "More", Some(cursor(1, 1)));
        assert_eq!(
            feed(&mut search, &p),
            Next::Continue(cursor(1, 1)),
            "{partial}"
        );
    }
    let mut search = capable("app:fox", RangeChoice::All);
    let no_cursor = page(vec![], Some("Scan"), "More", None);
    assert_eq!(
        feed(&mut search, &no_cursor),
        Next::Show,
        "nowhere to continue"
    );
}

#[test]
fn without_the_capability_a_page_is_shown_as_is_and_never_followed() {
    let mut search = Search::default();
    search.edit("app:fox", RangeChoice::All);
    search.commit(NOW_MS);
    let mut bridge = fake(vec![Reply::Page(empty(0)), Reply::Page(empty(1))]);
    let done = act(&mut search, &mut bridge, None, Instant::now());
    assert_eq!(bridge.sent.len(), 1);
    assert!(matches!(done, Done::Shown(_)));
    assert_eq!(
        state(&search),
        Value::Null,
        "the page's own search text rules"
    );
    // Capable but nothing typed: an unfiltered page is not a search either.
    let mut search = Search::default();
    search.set_capable(true);
    let mut bridge = fake(vec![Reply::Page(empty(0))]);
    act(&mut search, &mut bridge, None, Instant::now());
    assert_eq!(bridge.sent.len(), 1);
}

// ---- failures ----

#[test]
fn busy_is_retried_once_and_then_said() {
    let mut search = capable("app:fox", RangeChoice::All);
    let at = cursor(77, 7);
    let mut bridge = fake(vec![Reply::Outcome("busy"), Reply::Outcome("busy")]);
    let done = act(&mut search, &mut bridge, Some(at.clone()), Instant::now());
    assert!(
        matches!(done, Done::Failed(Failure::Notice(BUSY_TEXT))),
        "{done:?}"
    );
    assert_eq!(bridge.sent.len(), 2, "one retry, no more");
    assert_eq!(bridge.sent[0], bridge.sent[1], "the same request");
    assert_eq!(bridge.sent[1]["cursor"], at);
    assert_eq!(state(&search)["text"], BUSY_TEXT);
    // The first answer's delay is the spec's 100 ms.
    let mut search = capable("app:fox", RangeChoice::All);
    search.begin_action();
    search.apply(&mut base());
    assert_eq!(
        search.on_failure("busy", Instant::now()),
        Failure::Retry(Duration::from_millis(100))
    );
    // Busy then a page: shown, and the next action may retry again.
    let mut bridge = fake(vec![Reply::Outcome("busy"), Reply::Page(found())]);
    assert!(matches!(
        act(&mut search, &mut bridge, None, Instant::now()),
        Done::Shown(_)
    ));
    let mut bridge = fake(vec![Reply::Outcome("busy"), Reply::Page(found())]);
    assert!(matches!(
        act(&mut search, &mut bridge, None, Instant::now()),
        Done::Shown(_)
    ));
}

#[test]
fn too_expensive_says_so_and_backs_off_longer_each_time() {
    let mut search = capable("app:fox", RangeChoice::All);
    search.begin_action();
    search.apply(&mut base());
    let t0 = Instant::now();
    assert!(search.allowed(t0));
    assert_eq!(
        search.on_failure("tooExpensive", t0),
        Failure::Notice(TOO_SLOW_TEXT)
    );
    assert_eq!(state(&search)["state"], "tooSlow");
    assert!(!search.allowed(t0 + Duration::from_millis(1999)));
    assert!(search.allowed(t0 + Duration::from_secs(2)));
    // Again: twice as long.
    let t1 = t0 + Duration::from_secs(2);
    search.on_failure("tooExpensive", t1);
    assert!(!search.allowed(t1 + Duration::from_millis(3999)));
    assert!(search.allowed(t1 + Duration::from_secs(4)));
    // It never grows past the cap.
    let mut at = t1;
    for _ in 0..10 {
        search.on_failure("tooExpensive", at);
        at += Duration::from_secs(30);
        assert!(search.allowed(at));
    }
    // Any page forgets it.
    search.on_page(&found());
    search.on_failure("tooExpensive", at);
    assert!(search.allowed(at + Duration::from_secs(2)));
}

#[test]
fn an_invalid_filter_says_so() {
    let mut search = capable("app:fox", RangeChoice::All);
    let mut bridge = fake(vec![Reply::Outcome("invalidRequest")]);
    let done = act(&mut search, &mut bridge, None, Instant::now());
    assert!(matches!(done, Done::Failed(Failure::Notice(INVALID_TEXT))));
    assert_eq!(state(&search)["state"], "invalid");
}

#[test]
fn every_other_refusal_is_left_to_the_existing_text() {
    for outcome in [
        "superseded",
        "staleGeneration",
        "cancelled",
        "off",
        "unavailable",
        "failed",
        "somethingNew",
    ] {
        let mut search = capable("app:fox", RangeChoice::All);
        search.begin_action();
        search.apply(&mut base());
        assert_eq!(
            search.on_failure(outcome, Instant::now()),
            Failure::AsToday,
            "{outcome}"
        );
    }
}

#[test]
fn an_unscoped_request_keeps_todays_busy_and_invalid_text() {
    let mut search = Search::default();
    search.begin_action();
    search.apply(&mut base());
    for outcome in ["busy", "tooExpensive", "invalidRequest"] {
        assert_eq!(search.on_failure(outcome, Instant::now()), Failure::AsToday);
    }
    assert!(
        search.allowed(Instant::now()),
        "no back-off without a scope"
    );
}

// ---- evidence, gaps, parsing ----

#[test]
fn evidence_keys_come_from_the_event_rows_never_from_the_next_cursor() {
    let mut p = page(
        vec![
            json!({"ts_ms": 4000, "id": 3}),
            json!({"ts_ms": 3000, "id": 2}),
        ],
        None,
        "More",
        Some(cursor(1, 99)),
    );
    p["generation"] = json!(GEN);
    let keys = event_keys(&p);
    assert_eq!(
        keys,
        vec![
            json!({"generation": GEN, "tsMs": 4000, "id": 3}),
            json!({"generation": GEN, "tsMs": 3000, "id": 2}),
        ]
    );
    assert!(keys.iter().all(|k| k.get("filterDigest").is_none()));
    assert!(event_keys(&json!({})).is_empty());
}

#[test]
fn gaps_under_a_filter_are_labelled_by_the_span_never_the_filter() {
    let mut with = found();
    with["gaps"] = json!([{"cause": "bridge-down"}]);
    let mut search = capable("app:fox", RangeChoice::All);
    feed(&mut search, &with);
    assert_eq!(state(&search)["gapsNote"], GAPS_NOTE);
    let lower = GAPS_NOTE.to_lowercase();
    assert!(lower.contains("during this span, recording had gaps"));
    for word in ["filter", "match", "app", "search"] {
        assert!(!lower.contains(word), "{word}");
    }
    // No gap rows: no note. No scope on the page: no note.
    let mut search = capable("app:fox", RangeChoice::All);
    feed(&mut search, &found());
    assert_eq!(state(&search)["gapsNote"], Value::Null);
    let mut unscoped = with.clone();
    unscoped.as_object_mut().unwrap().remove("gapsScope");
    let mut search = capable("app:fox", RangeChoice::All);
    feed(&mut search, &unscoped);
    assert_eq!(state(&search)["gapsNote"], Value::Null);
}

#[test]
fn the_page_range_names_map_to_choices() {
    assert_eq!(choice_from("hour", 0, 0), RangeChoice::LastHour);
    assert_eq!(choice_from("day", 0, 0), RangeChoice::Last24Hours);
    assert_eq!(choice_from("week", 0, 0), RangeChoice::Last7Days);
    assert_eq!(choice_from("all", 0, 0), RangeChoice::All);
    assert_eq!(
        choice_from("custom", 5, 9),
        RangeChoice::Custom {
            from_ms: 5,
            to_ms: 9
        }
    );
    assert_eq!(choice_from("???", 5, 9), RangeChoice::All);
}

#[test]
fn clearing_the_result_keeps_the_chips() {
    let mut search = capable("app:fox", RangeChoice::All);
    feed(&mut search, &found());
    assert_eq!(state(&search)["state"], "shown");
    search.clear_result();
    assert_eq!(state(&search)["state"], "idle");
    assert_eq!(state(&search)["chips"][0]["kind"], "app");
}

#[test]
fn a_busy_retry_or_a_user_action_while_an_edit_is_pending_does_not_lose_the_edit() {
    let mut search = capable("app:fi", RangeChoice::All);
    search.edit("app:fire", RangeChoice::All);
    let debounce = search.arm_debounce();
    // The bridge answers busy to the earlier query: a retry is armed.
    let retry = search.arm_retry();
    assert!(
        search.debounce_due(debounce),
        "a retry must not cancel an edit"
    );
    // The user clicks Older while the edit waits.
    search.begin_action();
    assert!(
        search.debounce_due(debounce),
        "a user action must not either"
    );
    assert!(!search.retry_due(retry), "but it does cancel a stale retry");
    let retry = search.arm_retry();
    assert!(search.retry_due(retry));
    assert!(!search.retry_due(search.retry_epoch - 1));
    // A later edit supersedes an earlier timer.
    let later = search.arm_debounce();
    assert!(!search.debounce_due(debounce) && search.debounce_due(later));
}

#[test]
fn a_reset_never_lets_an_old_timer_fire_into_the_next_search() {
    let mut search = capable("app:fox", RangeChoice::All);
    let (debounce, retry) = (search.arm_debounce(), search.arm_retry());
    search.reset();
    assert!(!search.debounce_due(debounce) && !search.retry_due(retry));
    assert_ne!(search.arm_debounce(), debounce);
    assert_eq!(state(&search), Value::Null, "the search is forgotten");
}

#[test]
fn the_back_off_does_not_hold_back_an_unscoped_query() {
    let mut search = capable("app:fox", RangeChoice::All);
    search.begin_action();
    search.apply(&mut base());
    let t0 = Instant::now();
    search.on_failure("tooExpensive", t0);
    assert!(!search.allowed(t0), "a scoped query waits");
    // The filter is cleared: the plain read is not what was too slow.
    search.edit("", RangeChoice::All);
    assert!(search.commit(NOW_MS));
    assert!(search.allowed(t0), "an unscoped query does not");
    // Without the capability nothing is scoped either.
    let mut search = capable("app:fox", RangeChoice::All);
    search.begin_action();
    search.apply(&mut base());
    search.on_failure("tooExpensive", t0);
    search.set_capable(false);
    assert!(search.allowed(t0));
}
