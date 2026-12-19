use super::consent::*;
use super::feeds::FEEDS;

#[test]
fn the_digest_is_stable_hex_and_follows_the_feed_table() {
    let now = current_digest();
    assert!(is_digest(&now), "{now}");
    assert_eq!(now, current_digest());
    assert_eq!(
        now,
        feeds_digest(FEEDS.iter().map(|f| (f.id, f.url))),
        "the GUI computes it from what it rendered"
    );
}

#[test]
fn changing_adding_or_removing_a_feed_changes_the_digest() {
    let base = [("a", "https://a.example/x"), ("b", "https://b.example/y")];
    let digest = feeds_digest(base);
    assert_ne!(
        digest,
        feeds_digest([base[0], ("b", "https://b.example/z")])
    );
    assert_ne!(
        digest,
        feeds_digest([base[0], ("c", "https://b.example/y")])
    );
    assert_ne!(digest, feeds_digest([base[0]]));
    assert_ne!(
        digest,
        feeds_digest([base[0], base[1], ("c", "https://c.example/")])
    );
    // Reordering the rows fetches the same hosts: not a new consent.
    assert_eq!(digest, feeds_digest([base[1], base[0]]));
}

#[test]
fn an_id_and_a_url_cannot_be_shifted_into_each_other() {
    assert_ne!(
        feeds_digest([("ab", "c")]),
        feeds_digest([("a", "bc")]),
        "length-prefixed"
    );
    assert_ne!(feeds_digest([("a", "")]), feeds_digest([("", "a")]));
}

#[test]
fn only_sixty_four_lower_case_hex_digits_are_a_digest() {
    assert!(is_digest(&"0".repeat(64)));
    assert!(is_digest(&"abcdef0123456789".repeat(4)));
    for bad in [
        "",
        "0",
        &"0".repeat(63),
        &"0".repeat(65),
        &"A".repeat(64),
        &"g".repeat(64),
    ] {
        assert!(!is_digest(bad), "{bad}");
    }
}
