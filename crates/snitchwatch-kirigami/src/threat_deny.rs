//! Slice 2 of the threat feeds: the "Deny this destination" draft, the
//! choices a finding offers, and the cleaning of untrusted text. Qt-free.
//!
//! Everything here treats its input as hostile: a finding's text comes from
//! a feed and from the connection, via a bridge. An address or range is
//! parsed before it can reach a rule condition; text is stripped of control
//! and direction characters and capped before it can reach a label.

use std::net::IpAddr;
use std::str::FromStr;

use serde_json::{json, Value};
use snitchwatch_bridge::threat_feeds::findings::FINDINGS_CAP;
use snitchwatch_bridge::threat_feeds::parse::public_entry;
use snitchwatch_bridge::translator::verdict::strip_display_hazards;

use crate::rules::editor::{new_draft, suggest_name, Condition, MatchKind, RuleDraft};

const ELLIPSIS: char = '…';

/// `text` without control characters or look-alike ones (the bridge's
/// `strip_display_hazards`: line and paragraph separators, zero-width and
/// direction characters, every format character), at most `max_chars`
/// characters long (the last one is `…` when it was cut). One definition of
/// "hazard" for the bridge and the GUI.
pub(crate) fn clean(text: &str, max_chars: usize) -> String {
    let plain = strip_display_hazards(text);
    if plain.chars().count() <= max_chars {
        return plain;
    }
    let mut out: String = plain.chars().take(max_chars.saturating_sub(1)).collect();
    out.push(ELLIPSIS);
    out
}

/// How long a field of a finding may be shown; anything else gets the
/// caller's default.
fn field_cap(key: &str) -> Option<usize> {
    Some(match key {
        "feedId" | "matchedEntry" | "dstIp" => 64,
        "feedName" => 80,
        "process" => 128,
        "processPath" => 256,
        "dstHost" => 255,
        "protocol" => 16,
        "action" => 32,
        _ => return None,
    })
}

/// [`clean`] on every string in `value`, at any depth.
pub(crate) fn clean_value(value: &mut Value, default_cap: usize) {
    clean_with(value, default_cap, default_cap);
}

fn clean_with(value: &mut Value, default_cap: usize, cap: usize) {
    match value {
        Value::String(text) => *text = clean(text, cap),
        Value::Array(items) => items
            .iter_mut()
            .for_each(|item| clean_with(item, default_cap, cap)),
        Value::Object(map) => {
            for (key, item) in map.iter_mut() {
                clean_with(item, default_cap, field_cap(key).unwrap_or(default_cap));
            }
        }
        _ => {}
    }
}

/// An IPv4-mapped IPv6 address as IPv4 (the matcher and the daemon both do).
fn normalise(ip: IpAddr) -> IpAddr {
    match ip {
        IpAddr::V6(v6) => v6.to_ipv4_mapped().map_or(IpAddr::V6(v6), IpAddr::V4),
        v4 => v4,
    }
}

fn parse_ip(text: &str) -> Option<IpAddr> {
    IpAddr::from_str(text).ok().map(normalise)
}

/// A range: a network address and a prefix shorter than the whole address,
/// with no host bits set.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Range {
    network: IpAddr,
    prefix: u8,
}

fn bits(ip: IpAddr) -> (u128, u8) {
    match ip {
        IpAddr::V4(v4) => (u128::from(u32::from(v4)), 32),
        IpAddr::V6(v6) => (u128::from(v6), 128),
    }
}

impl Range {
    /// A range the bridge itself would match: its own check
    /// (`threat_feeds::parse::public_entry`: prefix floors, no host bits,
    /// nothing non-public), so the GUI cannot offer to deny a range the
    /// bridge would never have listed (`10.0.0.0/8`, `/1`...). A range is
    /// also shorter than the whole address and written canonically.
    fn parse(text: &str) -> Option<Self> {
        let (address, prefix) = text.split_once('/')?;
        let entry = public_entry(text)?;
        let (_, width) = bits(entry.addr);
        if entry.prefix >= width || entry.prefix.to_string() != prefix || address.is_empty() {
            return None;
        }
        Some(Self {
            network: entry.addr,
            prefix: entry.prefix,
        })
    }

    fn text(&self) -> String {
        format!("{}/{}", self.network, self.prefix)
    }

    fn contains(&self, ip: IpAddr) -> bool {
        let (net, width) = bits(self.network);
        let (value, other_width) = bits(ip);
        width == other_width && (value ^ net) >> (width - self.prefix) == 0
    }

    /// How many addresses the range covers, as text: exact for IPv4, a
    /// power of two for IPv6 (which does not fit a number).
    fn address_count(&self) -> String {
        let (_, width) = bits(self.network);
        let host_bits = width - self.prefix;
        if width == 32 {
            (1u64 << host_bits).to_string()
        } else {
            format!("2^{host_bits}")
        }
    }
}

/// The rule draft for denying `text`: an address (`as_network` false) or a
/// listed range (true). `None` for anything else, so free text never becomes
/// a rule condition. Nothing is sent: the caller opens the editor on it.
pub(crate) fn draft_for(text: &str, as_network: bool) -> Option<RuleDraft> {
    let condition = if as_network {
        let range = Range::parse(text)?;
        Condition {
            operand: "dest.network".into(),
            kind: MatchKind::Network,
            value: range.text(),
            case_sensitive: false,
        }
    } else {
        let ip = parse_ip(text)?;
        Condition {
            operand: "dest.ip".into(),
            kind: MatchKind::Exact,
            value: ip.to_string(),
            case_sensitive: false,
        }
    };
    let draft = RuleDraft {
        conditions: vec![condition],
        ..new_draft()
    };
    Some(RuleDraft {
        name: suggest_name(&draft),
        ..draft
    })
}

fn finding_ip(finding: &Value) -> Option<IpAddr> {
    parse_ip(finding["connection"]["dstIp"].as_str()?)
}

/// What a finding offers: the exact address to deny (always, when it is an
/// address), and the listed range only when the feed entry is one, with what
/// it would cover. `all` is the addresses of the findings shown, parsed once
/// by the caller. All empty for hostile or missing fields.
pub(crate) fn choices(finding: &Value, all: &[Option<IpAddr>]) -> Value {
    let address = finding_ip(finding)
        .map(|ip| ip.to_string())
        .unwrap_or_default();
    let range = finding["matchedEntry"].as_str().and_then(Range::parse);
    let Some(range) = range else {
        return json!({"address": address, "network": "", "networkAddresses": "",
            "networkFindings": 0, "networkText": ""});
    };
    let inside = all
        .iter()
        .filter(|ip| ip.is_some_and(|ip| range.contains(ip)))
        .count();
    let covered = range.address_count();
    let text = format!(
        "{} covers {covered} addresses. {inside} of the findings listed here fall inside it. \
         Nothing is blocked until you save the rule in the editor.",
        range.text()
    );
    json!({"address": address, "network": range.text(), "networkAddresses": covered,
        "networkFindings": inside, "networkText": text})
}

/// Keeps at most [`FINDINGS_CAP`] findings (the bridge's own cap: more can
/// only come from a hostile bridge) and gives each its `choices`, once, so
/// the page never calls back per row. The work is bounded by the cap, not by
/// what a bridge sends.
pub(crate) fn attach_choices(findings: &mut Vec<Value>) {
    // A finding that is not an object cannot be one (and cannot take a key).
    findings.retain(Value::is_object);
    findings.truncate(FINDINGS_CAP);
    let addresses: Vec<Option<IpAddr>> = findings.iter().map(finding_ip).collect();
    for finding in findings.iter_mut() {
        let offered = choices(finding, &addresses);
        finding["choices"] = offered;
    }
}

#[cfg(test)]
#[path = "threat_deny/tests.rs"]
mod tests;
