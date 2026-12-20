use super::matcher::*;
use super::parse::Cidr;

fn c(text: &str) -> Cidr {
    let (addr, prefix) = match text.split_once('/') {
        Some((a, p)) => (a, p.parse().unwrap()),
        None => (text, if text.contains(':') { 128 } else { 32 }),
    };
    Cidr {
        addr: addr.parse().unwrap(),
        prefix,
    }
}

fn build(feeds: &[(usize, &[&str])]) -> Matcher {
    let owned: Vec<(usize, Vec<Cidr>)> = feeds
        .iter()
        .map(|(f, e)| (*f, e.iter().map(|t| c(t)).collect()))
        .collect();
    let borrowed: Vec<(usize, &[Cidr])> = owned.iter().map(|(f, e)| (*f, e.as_slice())).collect();
    Matcher::build(&borrowed)
}

#[test]
fn an_empty_matcher_matches_nothing() {
    let m = Matcher::default();
    assert!(m.is_empty());
    assert_eq!(m.lookup_str("1.2.3.4"), None);
}

#[test]
fn single_hosts_match_exactly_and_neighbours_do_not() {
    let m = build(&[(0, &["50.16.16.211", "2001:db8::1"])]);
    assert_eq!(
        m.lookup_str("50.16.16.211").unwrap().entry,
        c("50.16.16.211")
    );
    assert_eq!(m.lookup_str("50.16.16.210"), None);
    assert_eq!(m.lookup_str("50.16.16.212"), None);
    assert!(m.lookup_str("2001:db8::1").is_some());
    assert_eq!(m.lookup_str("2001:db8::2"), None);
}

#[test]
fn cidr_boundaries_are_inclusive_at_both_ends() {
    let m = build(&[(1, &["1.10.16.0/20"])]);
    assert!(m.lookup_str("1.10.16.0").is_some());
    assert!(m.lookup_str("1.10.31.255").is_some());
    assert_eq!(m.lookup_str("1.10.15.255"), None);
    assert_eq!(m.lookup_str("1.10.32.0"), None);
    assert_eq!(m.lookup_str("1.10.16.0").unwrap().feed, 1);
}

#[test]
fn the_most_specific_entry_wins_across_feeds_and_ties_go_to_the_lower_feed() {
    let m = build(&[
        (2, &["10.0.0.0/8", "192.0.2.0/24"]),
        (0, &["10.1.0.0/16", "192.0.2.0/24"]),
    ]);
    let hit = m.lookup_str("10.1.2.3").unwrap();
    assert_eq!((hit.feed, hit.entry), (0, c("10.1.0.0/16")));
    let hit = m.lookup_str("10.2.2.3").unwrap();
    assert_eq!((hit.feed, hit.entry), (2, c("10.0.0.0/8")));
    assert_eq!(m.lookup_str("192.0.2.9").unwrap().feed, 0);
}

#[test]
fn extreme_prefixes_work() {
    let m = build(&[(0, &["0.0.0.0/8", "255.255.255.255", "2000::/16"])]);
    assert!(m.lookup_str("0.255.255.255").is_some());
    assert_eq!(m.lookup_str("1.0.0.0"), None);
    assert!(m.lookup_str("255.255.255.255").is_some());
    assert!(m.lookup_str("2000:ffff::1").is_some());
    assert_eq!(m.lookup_str("2001::1"), None);
}

#[test]
fn a_v4_mapped_v6_destination_is_looked_up_as_v4() {
    let m = build(&[(0, &["198.51.100.7", "203.0.113.0/24"])]);
    assert!(m.lookup_str("::ffff:198.51.100.7").is_some());
    assert!(m.lookup_str("::ffff:203.0.113.9").is_some());
    assert_eq!(m.lookup_str("::ffff:198.51.100.8"), None);
}

#[test]
fn v4_and_v6_tables_never_cross() {
    let m = build(&[(0, &["0.0.0.0/8", "::/16"])]);
    assert_eq!(m.lookup_str("1:2:3:4:5:6:7:8"), None);
    assert!(m.lookup_str("0.1.2.3").is_some());
    assert!(m.lookup_str("::1").is_some());
}

#[test]
fn unusable_destinations_are_skipped_not_matched() {
    let m = build(&[(0, &["0.0.0.0/8"])]);
    for text in [
        "",
        " ",
        "example.com",
        "1.2.3",
        "1.2.3.4.5",
        "[::1]",
        "1.2.3.4/24",
        "fe80::1%eth0",
        "999.1.1.1",
    ] {
        assert_eq!(m.lookup_str(text), None, "{text:?}");
    }
}

#[test]
fn len_counts_distinct_entries() {
    let m = build(&[(0, &["1.2.3.4", "5.6.7.0/24"]), (1, &["1.2.3.4"])]);
    assert_eq!(m.len(), 3);
}

#[test]
fn nat64_and_6to4_addresses_are_looked_up_as_their_embedded_ipv4() {
    let m = build(&[(0, &["50.16.16.211", "1.10.16.0/20"])]);
    // 64:ff9b::/96 carries the IPv4 in the low 32 bits.
    let hit = m.lookup_str("64:ff9b::3210:10d3").unwrap();
    assert_eq!(hit.entry, c("50.16.16.211"));
    assert_eq!(m.lookup_str("64:ff9b::10.20.30.40"), None);
    assert!(m.lookup_str("64:ff9b::10a:1405").is_some());
    // 2002::/16 carries it in bits 16..48.
    let hit = m.lookup_str("2002:3210:10d3::1").unwrap();
    assert_eq!(hit.entry, c("50.16.16.211"));
    assert_eq!(m.lookup_str("2002:0a14:1e28::1"), None);
    // Other v6 addresses next to those prefixes are not rewritten.
    assert_eq!(m.lookup_str("64:ff9c::3210:10d3"), None);
    assert_eq!(m.lookup_str("2003:3210:10d3::1"), None);
    // A longer NAT64 prefix (RFC 6052) is a different network: not rewritten.
    assert_eq!(m.lookup_str("64:ff9b:1::3210:10d3"), None);
}

#[test]
fn a_6to4_or_nat64_address_a_v6_entry_names_still_matches() {
    // Normalisation must not hide an IPv6 entry the list really has.
    let m = build(&[(0, &["2002:c633:6400::/48", "64:ff9b::/96"])]);
    assert!(m.lookup_str("2002:c633:6400::1").is_some());
    assert!(m.lookup_str("64:ff9b::1.2.3.4").is_some());
    // The embedded IPv4 is still tried first.
    let m = build(&[(0, &["198.51.100.0/24", "2002::/16"])]);
    assert_eq!(
        m.lookup_str("2002:c633:6407::1").unwrap().entry,
        c("198.51.100.0/24")
    );
}
