//! The consent text the user accepts is pinned to its id. The text lives in
//! QML and the bridge enforces only the id, so without this a wording change
//! could leave an old consent covering new words.
//!
//! To change the wording: give the new text a NEW `THREAT_FEEDS_CONSENT_TEXT_ID`
//! (in `threat_feed_wire.rs`) and add a row here; never edit an old row.

use snitchwatch_bridge::ws_messages::THREAT_FEEDS_CONSENT_TEXT_ID;

const PAGE: &str = include_str!("../qml/ThreatFeedsPage.qml");

/// `(id, fnv1a-64 of the consent text with all whitespace removed)`.
const KNOWN: [(&str, u64); 1] = [("threat-feeds-v1", 0x6e9b_9aef_4d45_82cf)];

fn consent_source() -> String {
    let begin = PAGE
        .find("// consent-text-begin")
        .expect("begin marker in ThreatFeedsPage.qml");
    let end = PAGE
        .find("// consent-text-end")
        .expect("end marker in ThreatFeedsPage.qml");
    assert!(begin < end);
    // Skip the marker line itself: its note may change without the words.
    let body = &PAGE[begin..end];
    let body = body.split_once('\n').map_or("", |(_, rest)| rest);
    body.chars().filter(|c| !c.is_whitespace()).collect()
}

fn fnv1a(text: &str) -> u64 {
    text.bytes().fold(0xcbf2_9ce4_8422_2325, |hash, byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
    })
}

#[test]
fn the_consent_text_is_pinned_to_its_id() {
    let text = consent_source();
    assert!(
        text.contains("yourIPaddress") && text.contains("HTTPSrequest"),
        "the consent text lost its disclosure of what the list operators see: {text}"
    );
    let hash = fnv1a(&text);
    let row = KNOWN
        .iter()
        .find(|(id, _)| *id == THREAT_FEEDS_CONSENT_TEXT_ID)
        .unwrap_or_else(|| panic!("no pinned text for id {THREAT_FEEDS_CONSENT_TEXT_ID}"));
    assert_eq!(
        row.1, hash,
        "the consent text changed (hash {hash:#018x}) but its id {THREAT_FEEDS_CONSENT_TEXT_ID} \
         did not: use a new id and add a row; do not edit an old one"
    );
}

#[test]
fn every_id_and_every_text_appears_once() {
    for (i, (id, hash)) in KNOWN.iter().enumerate() {
        for (other_id, other_hash) in &KNOWN[i + 1..] {
            assert_ne!(id, other_id, "an id was reused for new words");
            assert_ne!(hash, other_hash, "one text under two ids");
        }
    }
}
