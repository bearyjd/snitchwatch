use super::*;
use snitchwatch_bridge::history::reader_scope::Filter;
use snitchwatch_bridge::history::reader_scope::{Range, ReadScope};

const NOW: i64 = 1_766_080_800_000;
const HOUR: i64 = 3_600_000;
const DAY: i64 = 24 * HOUR;

fn range(from_ms: i64, to_ms: i64) -> Range {
    Range { from_ms, to_ms }
}

/// The bridge's own bounds, at the same clock.
fn bridge_accepts(r: Range, now: i64) -> bool {
    ReadScope::new(Filter::default(), Some(r), None, now).is_ok()
}

#[test]
fn all_is_no_range_at_all() {
    let out = resolve(RangeChoice::All, NOW).unwrap();
    assert_eq!(out.range, None);
    assert!(!out.clamped);
}

#[test]
fn presets_end_just_after_now_so_an_event_at_now_is_inside() {
    for (choice, span) in [
        (RangeChoice::LastHour, HOUR),
        (RangeChoice::Last24Hours, DAY),
        (RangeChoice::Last7Days, 7 * DAY),
    ] {
        let r = resolve(choice, NOW).unwrap().range.unwrap();
        assert_eq!(r, range(NOW - span, NOW + 1), "{choice:?}");
        // from inclusive, to exclusive: an event at `now` and one at `from`
        // are in, one a millisecond older than `from` is out.
        assert!(r.from_ms <= NOW && NOW < r.to_ms);
        assert!(bridge_accepts(r, NOW));
    }
}

#[test]
fn a_preset_near_the_epoch_starts_at_zero_not_below() {
    let r = resolve(RangeChoice::Last7Days, 1_000)
        .unwrap()
        .range
        .unwrap();
    assert_eq!(r, range(0, 1_001));
    assert!(bridge_accepts(r, 1_000));
}

#[test]
fn a_clock_before_the_epoch_gives_an_error_not_a_bad_range() {
    for choice in [
        RangeChoice::LastHour,
        RangeChoice::Last24Hours,
        RangeChoice::Last7Days,
    ] {
        assert_eq!(resolve(choice, -5), Err(RangeProblem::Order), "{choice:?}");
    }
    assert_eq!(
        resolve(RangeChoice::LastHour, 0),
        Ok(Resolved {
            range: Some(range(0, 1)),
            clamped: false
        })
    );
}

#[test]
fn custom_passes_through_when_valid() {
    let out = resolve(
        RangeChoice::Custom {
            from_ms: NOW - DAY,
            to_ms: NOW - HOUR,
        },
        NOW,
    )
    .unwrap();
    assert_eq!(out.range, Some(range(NOW - DAY, NOW - HOUR)));
    assert!(!out.clamped);
}

#[test]
fn custom_needs_from_strictly_below_to() {
    for (from_ms, to_ms) in [(NOW, NOW), (NOW, NOW - 1), (10, 5)] {
        assert_eq!(
            resolve(RangeChoice::Custom { from_ms, to_ms }, NOW),
            Err(RangeProblem::Order),
            "{from_ms}..{to_ms}"
        );
    }
}

#[test]
fn custom_end_is_clamped_to_one_day_past_now_and_says_so() {
    let latest = NOW + DAY - MARGIN_MS;
    let at = resolve(
        RangeChoice::Custom {
            from_ms: NOW,
            to_ms: latest,
        },
        NOW,
    )
    .unwrap();
    assert_eq!(at.range, Some(range(NOW, latest)));
    assert!(!at.clamped, "the latest end is allowed as it is");
    let past = resolve(
        RangeChoice::Custom {
            from_ms: NOW,
            to_ms: latest + 1,
        },
        NOW,
    )
    .unwrap();
    assert_eq!(past.range, Some(range(NOW, latest)));
    assert!(past.clamped);
    assert!(bridge_accepts(past.range.unwrap(), NOW));
}

#[test]
fn a_clamped_end_survives_the_clock_stepping_back_a_little() {
    // The range is resolved once and reused for every page; the bridge checks
    // `to <= now + 1 day` against its own clock each time.
    let out = resolve(
        RangeChoice::Custom {
            from_ms: NOW,
            to_ms: NOW + 5 * DAY,
        },
        NOW,
    )
    .unwrap();
    let r = out.range.unwrap();
    assert!(out.clamped);
    assert!(bridge_accepts(r, NOW - MARGIN_MS / 2), "clock stepped back");
    assert!(
        !bridge_accepts(r, NOW - 2 * MARGIN_MS),
        "the margin is finite"
    );
}

#[test]
fn custom_start_below_zero_is_clamped_to_zero() {
    let out = resolve(
        RangeChoice::Custom {
            from_ms: -50,
            to_ms: 10,
        },
        NOW,
    )
    .unwrap();
    assert_eq!(out.range, Some(range(0, 10)));
    assert!(out.clamped);
}

#[test]
fn custom_entirely_beyond_the_limit_is_an_error_after_clamping() {
    let latest = NOW + DAY - MARGIN_MS;
    assert_eq!(
        resolve(
            RangeChoice::Custom {
                from_ms: latest + 10,
                to_ms: latest + 20
            },
            NOW
        ),
        Err(RangeProblem::TooFarAhead)
    );
    assert_eq!(
        resolve(
            RangeChoice::Custom {
                from_ms: latest,
                to_ms: latest + 20
            },
            NOW
        ),
        Err(RangeProblem::TooFarAhead)
    );
    // Backwards as typed stays an order problem, wherever it sits.
    assert_eq!(
        resolve(
            RangeChoice::Custom {
                from_ms: latest + 20,
                to_ms: latest + 10
            },
            NOW
        ),
        Err(RangeProblem::Order)
    );
}

#[test]
fn extreme_values_neither_panic_nor_pass_the_bridge_bounds_unclamped() {
    let out = resolve(
        RangeChoice::Custom {
            from_ms: i64::MIN,
            to_ms: i64::MAX,
        },
        NOW,
    )
    .unwrap();
    assert_eq!(out.range, Some(range(0, NOW + DAY - MARGIN_MS)));
    assert!(out.clamped);
    assert!(resolve(RangeChoice::LastHour, i64::MAX)
        .is_ok_and(|o| o.range.is_some_and(|r| r.from_ms < r.to_ms)));
    let near_max = resolve(RangeChoice::LastHour, i64::MAX)
        .unwrap()
        .range
        .unwrap();
    assert!(bridge_accepts(near_max, i64::MAX));
}

#[test]
fn every_resolved_range_agrees_with_the_bridge() {
    let choices = [
        RangeChoice::LastHour,
        RangeChoice::Last24Hours,
        RangeChoice::Last7Days,
        RangeChoice::All,
        RangeChoice::Custom {
            from_ms: 0,
            to_ms: 1,
        },
        RangeChoice::Custom {
            from_ms: NOW - 5,
            to_ms: NOW + 5 * DAY,
        },
        RangeChoice::Custom {
            from_ms: -9,
            to_ms: NOW,
        },
    ];
    for now in [0, 1, 1_000, NOW, i64::MAX / 2] {
        for choice in choices {
            if let Ok(out) = resolve(choice, now) {
                if let Some(r) = out.range {
                    assert!(bridge_accepts(r, now), "{choice:?} at {now}");
                }
            }
        }
    }
}

#[test]
fn the_ahead_limit_matches_the_bridges_by_probing_it() {
    // One millisecond past our limit is refused by the bridge too, so the two
    // cannot drift apart unnoticed.
    assert!(bridge_accepts(range(0, NOW + AHEAD_MS), NOW));
    assert!(!bridge_accepts(range(0, NOW + AHEAD_MS + 1), NOW));
}

#[test]
fn the_error_text_names_no_value() {
    for p in [RangeProblem::Order, RangeProblem::TooFarAhead] {
        let text = p.to_string();
        assert!(!text.chars().any(|c| c.is_ascii_digit()), "{text}");
    }
    assert_ne!(
        RangeProblem::Order.to_string(),
        RangeProblem::TooFarAhead.to_string()
    );
}
