use std::net::IpAddr;

use proptest::prelude::*;

use super::feeds::FeedFormat::{DropNdjson, IpText};
use super::parse::*;

fn fixture(name: &str) -> Vec<u8> {
    std::fs::read(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/fixtures/threat_feeds")
            .join(name),
    )
    .unwrap()
}

fn cidr(text: &str) -> Cidr {
    let (addr, prefix) = match text.split_once('/') {
        Some((a, p)) => (a, p.parse().unwrap()),
        None => (text, if text.contains(':') { 128 } else { 32 }),
    };
    Cidr {
        addr: addr.parse().unwrap(),
        prefix,
    }
}

#[test]
fn the_feodo_fixture_parses_comments_crlf_and_both_families() {
    let entries = parse(IpText, &fixture("feodo-tiny.txt")).unwrap();
    assert_eq!(
        entries,
        vec![
            cidr("50.16.16.211"),
            cidr("198.51.100.7"),
            cidr("2001:db8:dead::1")
        ]
    );
}

#[test]
fn the_drop_fixture_skips_the_metadata_footer() {
    let entries = parse(DropNdjson, &fixture("drop-v4-tiny.ndjson")).unwrap();
    assert_eq!(
        entries,
        vec![
            cidr("1.10.16.0/20"),
            cidr("1.19.0.0/16"),
            cidr("203.0.113.0/24")
        ]
    );
}

#[test]
fn text_lines_accept_cidr_and_trailing_comments_of_either_kind() {
    let body = b"11.0.0.0/8 ; SBL1\n  192.0.2.0/24 # note \n; whole line\n\n#x\n";
    assert_eq!(
        parse(IpText, body).unwrap(),
        vec![cidr("11.0.0.0/8"), cidr("192.0.2.0/24")]
    );
}

#[test]
fn duplicates_collapse_and_the_result_is_sorted() {
    let body = b"198.51.100.7\n50.16.16.211\n198.51.100.7\n";
    assert_eq!(
        parse(IpText, body).unwrap(),
        vec![cidr("50.16.16.211"), cidr("198.51.100.7")]
    );
}

#[test]
fn a_cidr_with_host_bits_set_is_rejected_not_widened() {
    assert_eq!(
        parse(IpText, b"10.0.0.1/8\n"),
        Err(ParseError::BadLine { line: 1 })
    );
    assert_eq!(
        parse(IpText, b"192.0.2.0/24\n2001:db8::1/32\n"),
        Err(ParseError::BadLine { line: 2 })
    );
}

#[test]
fn prefix_lengths_out_of_range_or_too_broad_are_rejected() {
    for bad in [
        "10.0.0.0/33",
        "10.0.0.0/-1",
        "10.0.0.0/",
        "10.0.0.0/+8",
        "10.0.0.0/08x",
        "2001:db8::/129",
        "0.0.0.0/0",
        "0.0.0.0/7",
        "::/0",
        "2000::/15",
    ] {
        assert!(
            parse(IpText, format!("{bad}\n").as_bytes()).is_err(),
            "{bad} must be rejected"
        );
    }
    assert!(parse(IpText, b"1.0.0.0/8\n").is_ok());
    assert!(parse(IpText, b"2000::/16\n").is_ok());
}

#[test]
fn junk_lines_fail_the_whole_feed_with_the_line_number() {
    for (body, line) in [
        (&b"1.2.3.4\nnot an ip\n"[..], 2),
        (b"1.2.3.4\n1.2.3\n", 2),
        (b"1.2.3.4\n1.2.3.4.5\n", 2),
        (b"1.2.3.4 5.6.7.8\n", 1),
        (b"fe80::1%eth0\n", 1),
        (b"example.com\n", 1),
        (b"1.2.3.4/24/8\n", 1),
        (b"0x7f000001\n", 1),
    ] {
        assert_eq!(
            parse(IpText, body),
            Err(ParseError::BadLine { line }),
            "{:?}",
            String::from_utf8_lossy(body)
        );
    }
}

#[test]
fn ndjson_rejects_lines_that_are_not_cidr_objects() {
    for body in [
        &b"{\"cidr\":\"1.10.16.0/20\"}\nnot json\n"[..],
        b"{\"nocidr\":1}\n",
        b"{\"cidr\":5}\n",
        b"[\"1.10.16.0/20\"]\n",
        b"{\"cidr\":\"1.10.16.1/20\"}\n",
        b"{\"cidr\":\"1.10.16.0/20\"\n",
    ] {
        assert!(
            matches!(parse(DropNdjson, body), Err(ParseError::BadLine { .. })),
            "{:?}",
            String::from_utf8_lossy(body)
        );
    }
}

#[test]
fn ndjson_does_not_treat_semicolons_or_hashes_as_comments() {
    assert!(parse(DropNdjson, b"# 1.2.3.0/24\n").is_err());
}

#[test]
fn a_feed_with_only_comments_or_a_footer_is_a_valid_empty_list() {
    // A real feed that has delisted everything still has its header comments
    // or its metadata footer: that is an empty list, not a format error.
    for body in [
        &b"# only comments\n"[..],
        b"# Feodo\r\n; none today\r\n",
        b"# x\n\n",
        b";",
    ] {
        assert_eq!(parse(IpText, body), Ok(vec![]), "{body:?}");
    }
    assert_eq!(
        parse(DropNdjson, b"{\"type\":\"metadata\",\"records\":0}\n"),
        Ok(vec![])
    );
}

#[test]
fn a_zero_byte_or_blank_body_is_still_a_failed_transfer() {
    for body in [&b""[..], b"\n\n", b"\r\n", b"   \n\t\n"] {
        assert_eq!(parse(IpText, body), Err(ParseError::Empty), "{body:?}");
        assert_eq!(parse(DropNdjson, body), Err(ParseError::Empty), "{body:?}");
    }
}

#[test]
fn ranges_reserved_by_iana_for_special_use_are_not_public() {
    for bad in [
        "192.0.0.0/24",
        "192.0.0.170",
        "198.18.0.0/15",
        "198.19.255.255",
        "198.18.0.0/16",
    ] {
        assert_eq!(
            parse(IpText, format!("50.16.16.211\n{bad}\n").as_bytes()),
            Err(ParseError::BadLine { line: 2 }),
            "{bad} must be rejected"
        );
    }
    // Their neighbours are ordinary.
    assert!(parse(IpText, b"192.0.1.0/24\n198.17.0.0/16\n198.20.0.0/16\n").is_ok());
}

#[test]
fn public_entry_is_the_one_check_the_gui_shares() {
    use super::parse::public_entry;
    assert_eq!(public_entry("1.10.16.0/20"), Some(cidr("1.10.16.0/20")));
    assert_eq!(public_entry("50.16.16.211"), Some(cidr("50.16.16.211")));
    for bad in [
        "10.0.0.0/8",
        "1.0.0.0/7",
        "0.0.0.0/0",
        "2000::/15",
        "fd00::/8",
        "192.0.0.0/24",
        "198.18.0.0/15",
        "1.2.3.4/24",
        "1.2.3.0/033",
        "garbage",
        "",
    ] {
        assert_eq!(public_entry(bad), None, "{bad}");
    }
}

#[test]
fn non_utf8_and_binary_garbage_is_rejected_for_every_format() {
    assert_eq!(
        parse(IpText, b"1.2.3.4\n\xff\xfe\n"),
        Err(ParseError::NotUtf8)
    );
    let garbage = fixture_garbage();
    for format in [IpText, DropNdjson] {
        assert!(parse(format, &garbage).is_err());
    }
}

fn fixture_garbage() -> Vec<u8> {
    fixture("garbage.bin")
}

#[test]
fn size_and_entry_and_line_caps_hold() {
    let big = vec![b'#'; MAX_FEED_BODY_BYTES + 1];
    assert_eq!(parse(IpText, &big), Err(ParseError::TooLarge));

    let long = format!("1.2.3.4 #{}\n", "x".repeat(MAX_LINE_BYTES));
    assert_eq!(
        parse(IpText, long.as_bytes()),
        Err(ParseError::LineTooLong { line: 1 })
    );

    let many: String = (0..=MAX_ENTRIES_PER_FEED as u32)
        .map(|i| {
            format!(
                "{}.{}.{}.{}\n",
                11 + (i >> 24),
                (i >> 16) & 255,
                (i >> 8) & 255,
                i & 255
            )
        })
        .collect();
    assert_eq!(
        parse(IpText, many.as_bytes()),
        Err(ParseError::TooManyEntries)
    );
}

#[test]
fn display_names_a_single_host_by_its_address_only() {
    assert_eq!(cidr("50.16.16.211").to_string(), "50.16.16.211");
    assert_eq!(cidr("1.10.16.0/20").to_string(), "1.10.16.0/20");
    assert_eq!(cidr("2001:db8::/32").to_string(), "2001:db8::/32");
    assert_eq!(cidr("2001:db8::1").to_string(), "2001:db8::1");
    let _: IpAddr = cidr("1.2.3.4").addr;
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(512))]

    /// Arbitrary bytes never panic, and a success only ever holds bounded,
    /// well-formed network addresses.
    #[test]
    fn arbitrary_bytes_never_panic(body in proptest::collection::vec(any::<u8>(), 0..2048)) {
        for format in [IpText, DropNdjson] {
            if let Ok(entries) = parse(format, &body) {
                // A body of comments or a footer only (`;`) is a valid empty
                // list (`a_feed_with_only_comments_or_a_footer_is_a_valid_empty_list`).
                prop_assert!(entries.len() <= MAX_ENTRIES_PER_FEED);
                for e in entries {
                    let max = if e.addr.is_ipv4() { 32 } else { 128 };
                    prop_assert!(e.prefix <= max);
                }
            }
        }
    }

    /// Texty garbage built from list-ish tokens, which gets much deeper
    /// into the line parser than random bytes do.
    #[test]
    fn list_shaped_noise_never_panics(
        lines in proptest::collection::vec("[0-9a-f:./# ;%{}\"cidr,]{0,40}", 0..20)
    ) {
        let body = lines.join("\n");
        for format in [IpText, DropNdjson] {
            let _ = parse(format, body.as_bytes());
        }
    }

    /// What `Display` prints parses back to the same entry.
    #[test]
    fn display_round_trips_v4(a in any::<u32>(), p in MIN_PREFIX_V4..=32u8) {
        let mask = if p == 0 { 0 } else { u32::MAX << (32 - p) };
        let entry = Cidr { addr: IpAddr::from((a & mask).to_be_bytes()), prefix: p };
        let parsed = parse(IpText, format!("{entry}\n").as_bytes());
        // Entries in non-public ranges are refused (tested on their own).
        prop_assume!(parsed.is_ok());
        prop_assert_eq!(parsed.unwrap(), vec![entry]);
    }
}

/// A feed must not be able to flag LAN, loopback or other non-public
/// traffic: such an entry fails the whole feed, whatever its prefix.
#[test]
fn entries_that_overlap_non_public_ranges_are_rejected() {
    for bad in [
        "0.0.0.0/8",
        "10.0.0.0/8",
        "10.1.2.0/24",
        "10.1.2.3",
        "100.64.0.0/10",
        "100.64.1.0/24",
        "127.0.0.0/8",
        "127.0.0.1",
        "169.254.0.0/16",
        "172.16.0.0/12",
        "172.20.1.0/24",
        "192.168.0.0/16",
        "192.168.1.1",
        "224.0.0.0/4",
        "239.1.1.1",
        "240.0.0.0/8",
        "255.255.255.255",
        "::1",
        "::/16",
        "fc00::/16",
        "fd12:3456::/32",
        "fe80::/16",
        "fe80::1",
        "ff00::/16",
        "ff02::1",
    ] {
        assert_eq!(
            parse(IpText, format!("50.16.16.211\n{bad}\n").as_bytes()),
            Err(ParseError::BadLine { line: 2 }),
            "{bad} must be rejected"
        );
    }
    // A /8 that only touches a private block through a wider one is also out.
    assert!(parse(IpText, b"11.0.0.0/8\n172.32.0.0/12\n100.128.0.0/10\n").is_ok());
    // Documentation ranges are not LAN traffic; they stay usable.
    assert!(parse(IpText, b"198.51.100.0/24\n2001:db8::/32\n").is_ok());
}

#[test]
fn a_feed_that_covers_a_large_share_of_the_internet_is_refused() {
    // 256 lines of /8: the first is this-network and is refused on its own.
    let all: String = (0..=255).map(|a| format!("{a}.0.0.0/8\n")).collect();
    assert!(parse(IpText, all.as_bytes()).is_err());
    // Public /8s only, but far too many of them.
    let many: String = (11..=99).map(|a| format!("{a}.0.0.0/8\n")).collect();
    assert_eq!(parse(IpText, many.as_bytes()), Err(ParseError::TooBroad));
    // A handful of /8s is still within the cap.
    let few: String = (11..=13).map(|a| format!("{a}.0.0.0/8\n")).collect();
    assert!(parse(IpText, few.as_bytes()).is_ok());
    // Many /16s of IPv6 space.
    let v6: String = (0x2000..0x2000 + 1100)
        .map(|a| format!("{a:x}::/16\n"))
        .collect();
    assert_eq!(parse(IpText, v6.as_bytes()), Err(ParseError::TooBroad));
    let v6_ok: String = (0x2000..0x2000 + 100)
        .map(|a| format!("{a:x}::/16\n"))
        .collect();
    assert!(parse(IpText, v6_ok.as_bytes()).is_ok());
    // Plenty of single addresses and /24s stay far below the cap.
    let hosts: String = (0..40_000u32)
        .map(|n| format!("{}.{}.{}.1\n", 11 + n / 65_536, (n / 256) % 256, n % 256))
        .collect();
    assert!(parse(IpText, hosts.as_bytes()).is_ok());
}
