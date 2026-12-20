//! The filtered read against a brute-force model: for random stores, filters,
//! ranges and tiny limits (so every window and page edge is crossed), the
//! pages concatenate to exactly the matching rows in `(ts_ms, id)` order, with
//! no duplicate and no omission. Row timestamps are random, so id order and
//! time order differ (a clock that jumps), and many rows tie.

use proptest::prelude::*;

use super::reader::{End, Page};
use super::reader_filter::Filter;
use super::reader_filter_tests::strs;
use super::reader_fixture::Fx;
use super::reader_frontier_tests::scope_with;
use rusqlite::params;

const PATHS: [&str; 3] = ["/usr/bin/curl", "/opt/Firefox/firefox", "/bin/ab"];
const HOSTS: [&str; 3] = ["example.org", "Example.NET", "a.b"];
const PORTS: [i64; 3] = [80, 443, 22];
const ACTIONS: [&str; 2] = ["allow", "deny"];
const IPS: [&str; 3] = ["10.0.0.1", "192.168.1.20", "2001:db8::a"];
const ANSWERERS: [&str; 2] = ["rule", "gui"];
const PROTOCOLS: [&str; 2] = ["tcp", "udp"];
const RULES: [&str; 2] = ["allow-dns", "block_ads"];
/// Pads a path so a few rows are several KiB: a small page is cut by its bytes.
const PAD: usize = 3_000;

#[derive(Debug, Clone)]
struct Row {
    ts: i64,
    path: Option<&'static str>,
    host: Option<&'static str>,
    port: Option<i64>,
    action: &'static str,
    ip: Option<&'static str>,
    answered_by: &'static str,
    protocol: Option<&'static str>,
    rule: Option<&'static str>,
    /// The path carries `PAD` more characters, none of them in any needle.
    big: bool,
}

fn opt<T: Clone + std::fmt::Debug + 'static>(all: &[T]) -> impl Strategy<Value = Option<T>> {
    prop::option::of(prop::sample::select(all.to_vec()))
}

fn row() -> impl Strategy<Value = Row> {
    (
        (0i64..24, opt(&PATHS), opt(&HOSTS), opt(&PORTS)),
        (prop::sample::select(ACTIONS.to_vec()), opt(&IPS)),
        (prop::sample::select(ANSWERERS.to_vec()), opt(&PROTOCOLS)),
        (opt(&RULES), prop::bool::weighted(0.5)),
    )
        .prop_map(
            |((ts, path, host, port), (action, ip), (answered_by, protocol), (rule, big))| Row {
                ts,
                path,
                host,
                port,
                action,
                ip,
                answered_by,
                protocol,
                rule,
                big,
            },
        )
}

fn some<T: Clone + std::fmt::Debug + 'static>(
    all: Vec<T>,
) -> impl Strategy<Value = Option<Vec<T>>> {
    let max = all.len();
    prop::option::of(prop::sample::subsequence(all, 1..=max))
}

fn filter() -> impl Strategy<Value = Filter> {
    (
        some(vec!["curl", "FIREFOX", "ab"]),
        some(vec!["example", "net", "."]),
        some(PORTS.to_vec()),
        some(ACTIONS.to_vec()),
        (
            some(ANSWERERS.to_vec()),
            some(PROTOCOLS.to_vec()),
            some(RULES.to_vec()),
        ),
    )
        .prop_map(
            |(apps, hosts, ports, actions, (by, protocols, rules))| Filter {
                apps: apps.and_then(|v| strs(&v)),
                hosts: hosts.and_then(|v| strs(&v)),
                ports,
                actions: actions.and_then(|v| strs(&v)),
                answered_by: by.and_then(|v| strs(&v)),
                protocols: protocols.and_then(|v| strs(&v)),
                rules: rules.and_then(|v| strs(&v)),
            },
        )
}

fn contains(value: Option<&str>, needle: &str) -> bool {
    value.is_some_and(|v| {
        v.to_ascii_lowercase()
            .contains(&needle.to_ascii_lowercase())
    })
}

fn matches(f: &Filter, r: &Row) -> bool {
    let any = |values: &Option<Vec<String>>, test: &dyn Fn(&str) -> bool| {
        values.as_ref().is_none_or(|v| v.iter().any(|s| test(s)))
    };
    any(&f.apps, &|v| contains(r.path, v))
        && any(&f.hosts, &|v| contains(r.host, v) || contains(r.ip, v))
        && f.ports
            .as_ref()
            .is_none_or(|p| r.port.is_some_and(|x| p.contains(&x)))
        && any(&f.actions, &|v| r.action == v)
        && any(&f.answered_by, &|v| r.answered_by == v)
        && any(&f.protocols, &|v| r.protocol == Some(v))
        && any(&f.rules, &|v| r.rule == Some(v))
}

#[derive(Debug, Clone)]
struct Case {
    rows: Vec<Row>,
    filter: Filter,
    range: Option<(i64, i64)>,
    window: usize,
    page: usize,
    cap: usize,
    /// A page's byte bound, small enough that the padded rows cut a page.
    page_bytes: Option<usize>,
    /// Gap rows (start, length): the ledger beside the events.
    gaps: Vec<(i64, i64)>,
}

fn case() -> impl Strategy<Value = Case> {
    (
        prop::collection::vec(row(), 0..40),
        filter(),
        prop::option::of((0i64..24, 1i64..26)),
        1usize..8,
        1usize..5,
        5usize..41,
        prop::option::of(8_192usize..12_288),
        prop::collection::vec((0i64..24, 1i64..6), 0..4),
    )
        .prop_map(
            |(rows, filter, range, window, page, cap, page_bytes, gaps)| Case {
                rows,
                filter,
                range: range.map(|(from, len)| (from, from + len)),
                window,
                page,
                cap,
                page_bytes,
                gaps,
            },
        )
}

fn run(c: &Case) -> Vec<Page> {
    let mut fx = Fx::new();
    fx.limits.scan_window = c.window;
    fx.limits.scan_rows_max = c.cap;
    if let Some(bytes) = c.page_bytes {
        fx.limits.page_bytes = bytes;
    }
    for r in &c.rows {
        let path = r.path.map(|p| {
            if r.big {
                format!("{p}{}", "x".repeat(PAD))
            } else {
                p.to_owned()
            }
        });
        fx.conn()
            .execute(
                "INSERT INTO events (ts_ms, process_path, dst_host, dst_ip, dst_port, protocol, \
                 action, answered_by, rule_name) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                params![
                    r.ts,
                    path,
                    r.host,
                    r.ip,
                    r.port,
                    r.protocol,
                    r.action,
                    r.answered_by,
                    r.rule
                ],
            )
            .unwrap();
    }
    for (start, len) in &c.gaps {
        fx.uncertain_gap(*start, start + len);
    }
    let scope = scope_with(c.filter.clone(), c.range);
    fx.all_pages_scoped(&scope, c.page)
}

fn expected(c: &Case) -> Vec<(i64, i64)> {
    let mut keys: Vec<(i64, i64)> = c
        .rows
        .iter()
        .enumerate()
        .filter(|(_, r)| matches(&c.filter, r))
        .filter(|(_, r)| c.range.is_none_or(|(from, to)| from <= r.ts && r.ts < to))
        .map(|(i, r)| (r.ts, i64::try_from(i).unwrap() + 1))
        .collect();
    keys.sort_unstable_by(|a, b| b.cmp(a));
    keys
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(96))]

    #[test]
    fn the_pages_are_exactly_the_matching_rows_in_order(c in case()) {
        let pages = run(&c);
        let got: Vec<(i64, i64)> = pages
            .iter()
            .flat_map(|p| p.events.iter().map(|e| (e.ts_ms, e.id)))
            .collect();
        prop_assert_eq!(got, expected(&c));
        // Only a ranged read ends at its range's start, and does so once, last.
        let range_ends = pages.iter().filter(|p| p.end == End::RangeStart).count();
        prop_assert_eq!(range_ends, usize::from(c.range.is_some()));
        let last = pages.last().unwrap();
        prop_assert!(last.next_cursor.is_none());
        prop_assert_eq!(last.end == End::RangeStart, c.range.is_some());
        // No page carries more than the limit, and the scan counts only grow
        // the request, never a page past the scan cap plus one window.
        for p in &pages {
            prop_assert!(p.events.len() <= c.page);
            // An empty filter with no range is the unfiltered path: no scan.
            if let Some(scan) = &p.scan {
                prop_assert!(scan.examined <= c.cap);
            }
        }
    }
}
