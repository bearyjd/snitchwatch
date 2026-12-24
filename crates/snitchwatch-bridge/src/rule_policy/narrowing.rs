//! Which conditions actually narrow a rule, and which tie it to programs
//! (rule import, P2.7 review H1).
//!
//! A shape `validate_operator` accepts can still match every connection:
//! `true`, a `/0` network, or a regexp that matches every realistic subject
//! (`/` on a path, `.+` on a host). The daemon searches a regexp unanchored
//! and lowercases both pattern and subject unless `sensitive`
//! (`operator.go` `reCmp`), so a pattern is probed the same way against a
//! few representative subjects of its operand; one that matches them all
//! is treated as not narrowing. That is a heuristic, not a proof: the
//! probes are what a reviewer would try first.
//!
//! A rule is tied to programs only by a `simple` `process.path` that names a
//! real program file, or a non-empty `simple` `process.command`. A
//! `process.id` (reused after a reboot), a `process.parent.path` (the
//! daemon walks every ancestor, up to PID 1), a `process.env.*` value or a
//! path regexp can't be shown to name particular programs.

use super::regexp::go_lowercase;
use snitchwatch_proto::protocol::Operator;

const PATHS: &[&str] = &[
    "/usr/bin/curl",
    "/usr/lib64/firefox/firefox",
    "/home/user/.local/bin/tool",
    "/opt/app name/bin/app",
    "/tmp/x",
];
const COMMANDS: &[&str] = &[
    "curl https://example.com",
    "/usr/bin/python3 -m http.server 8000",
    "bash",
];
const HOSTS: &[&str] = &[
    "example.com",
    "github.com",
    "a.b.example.org",
    "localhost",
    "xn--bcher-kva.example",
];
const IPS: &[&str] = &[
    "10.0.0.1",
    "192.168.1.20",
    "93.184.216.34",
    "::1",
    "2001:db8::1",
];
const PORTS: &[&str] = &["22", "53", "443", "8080", "65535"];
const PROTOCOLS: &[&str] = &["tcp", "udp", "icmp", "tcp6", "udp6"];
const IDS: &[&str] = &["0", "1", "1000", "4242", "65534"];
const INTERFACES: &[&str] = &["eth0", "wlan0", "lo", "enp3s0"];
const ENV_VALUES: &[&str] = &["", "1", "/home/user", "en_US.UTF-8"];
/// Compiled-size cap for a probe, as `regexp.rs` uses.
const SIZE_LIMIT: usize = 1 << 20;

fn probes(operand: &str) -> &'static [&'static str] {
    match operand {
        "process.path" | "process.parent.path" => PATHS,
        "process.command" => COMMANDS,
        "dest.host" => HOSTS,
        "dest.ip" | "source.ip" => IPS,
        "dest.port" | "source.port" => PORTS,
        "protocol" => PROTOCOLS,
        "process.id" | "user.id" => IDS,
        "iface.in" | "iface.out" => INTERFACES,
        _ if operand.starts_with("process.env.") => ENV_VALUES,
        _ => &[],
    }
}

/// Whether a leaf condition limits what its rule matches.
pub fn narrows(leaf: &Operator) -> bool {
    if leaf.operand == "true" {
        return false;
    }
    match leaf.r#type.as_str() {
        "network" => !is_zero_prefix(&leaf.data),
        "regexp" => !matches_every_probe(leaf),
        _ => true,
    }
}

/// A `/0` network: every address of its family. An IPv4-mapped IPv6
/// network counts as the IPv4 `/(prefix - 96)` the daemon reads it as.
fn is_zero_prefix(cidr: &str) -> bool {
    let Some((addr, prefix)) = cidr.split_once('/') else {
        return false;
    };
    let Ok(prefix) = prefix.parse::<u8>() else {
        return false;
    };
    let mapped = addr
        .parse::<std::net::Ipv6Addr>()
        .is_ok_and(|v6| v6.to_ipv4_mapped().is_some());
    if mapped {
        prefix <= 96
    } else {
        prefix == 0
    }
}

fn matches_every_probe(leaf: &Operator) -> bool {
    let subjects = probes(&leaf.operand);
    !subjects.is_empty()
        && compiled(leaf).is_some_and(|pattern| {
            subjects.iter().all(|subject| {
                if leaf.sensitive {
                    pattern.is_match(subject)
                } else {
                    pattern.is_match(&go_lowercase(subject))
                }
            })
        })
}

/// A regexp leaf's pattern as the daemon compiles it.
fn compiled(leaf: &Operator) -> Option<regex::Regex> {
    let pattern = if leaf.sensitive {
        leaf.data.clone()
    } else {
        go_lowercase(&leaf.data)
    };
    regex::RegexBuilder::new(&pattern)
        .size_limit(SIZE_LIMIT)
        .build()
        .ok()
}

/// Lowercase destinations nobody writes a rule for, and the empty host of a
/// connection by address. A pattern that matches one was not written for
/// particular destinations.
const UNRELATED_HOSTS: &[&str] = &[
    "",
    "zz9-canary.invalid",
    "alpha-canary.test",
    "mid-canary-host.com",
    "kq7-canary.net",
    "h2-canary.org",
    "tw-canary.io",
    "www.bjqux-canary.com",
    "canary-host.co.uk",
    "midcanary",
    "quxcanary.com",
];
const UNRELATED_IPS: &[&str] = &[
    "203.0.113.7",
    "198.51.100.249",
    "98.76.54.32",
    "2001:db8:5:6::7",
];

/// Endings tried from one pattern; one with more gets the caution.
const MAX_WORDS: usize = 64;

/// Whether a host pattern matches an unrelated name under an ending it spells
/// out itself, as `\.edu$`, `\.(de|ru)$` and `\.com\.au$` do.
fn covers_an_ending(leaf: &Operator, pattern: &regex::Regex) -> bool {
    let data = leaf.data.replace("\\.", ".").replace("[.]", ".");
    let mut words: Vec<&str> = data
        .split(|c: char| !(c.is_ascii_alphanumeric() || c == '-' || c == '.'))
        .map(|word| word.trim_matches('.'))
        .filter(|word| is_ending(word))
        .collect();
    words.sort_unstable();
    words.dedup();
    words.len() > MAX_WORDS
        || words.iter().any(|word| {
            let name = format!("midcanaryhost.{word}");
            pattern.is_match(&name) || pattern.is_match(&name.to_ascii_lowercase())
        })
}

/// Whether anyone can register a name under `word`, by the Public Suffix List
/// (which has some endings only as `*.np`). `home.arpa` is for home networks.
fn is_ending(word: &str) -> bool {
    let word = word.to_ascii_lowercase();
    let listed = |name: &str| {
        addr::parse_dns_name(name)
            .is_ok_and(|parsed| parsed.has_known_suffix() && parsed.suffix() == Some(name))
    };
    !word.is_empty() && word != "home.arpa" && (listed(&word) || listed(&format!("zz.{word}")))
}

/// Whether a destination leaf names particular destinations. Stricter than
/// [`narrows`], for a caution only: nearly everything, one address family
/// or every unnamed host doesn't count.
pub(crate) fn names_destinations(leaf: &Operator) -> bool {
    let unrelated = match leaf.operand.as_str() {
        "dest.host" => UNRELATED_HOSTS,
        "dest.ip" => UNRELATED_IPS,
        "dest.network" => &[],
        _ => return false,
    };
    match leaf.r#type.as_str() {
        "network" => narrows(leaf) && !is_wide(&leaf.data),
        "regexp" => compiled(leaf).is_some_and(|p| {
            !unrelated.iter().any(|subject| p.is_match(subject))
                && !(leaf.operand == "dest.host" && covers_an_ending(leaf, &p))
        }),
        _ => !leaf.data.is_empty(),
    }
}

/// Wider than any one organisation's network: under `/8`, or `/16` for IPv6.
fn is_wide(cidr: &str) -> bool {
    cidr.split_once('/').is_some_and(|(addr, prefix)| {
        let least = if addr.contains(':') { 16 } else { 8 };
        prefix.parse::<u8>().is_ok_and(|prefix| prefix < least)
    })
}

/// Whether a leaf names particular programs (see the module doc): a real
/// program file's path (not the daemon's "Kernel connection" placeholder)
/// or a command line. A pid names whatever process gets it next.
fn binds_programs(leaf: &Operator) -> bool {
    if leaf.r#type != "simple" || leaf.data.is_empty() {
        return false;
    }
    match leaf.operand.as_str() {
        "process.path" => crate::translator::process_binding::is_bindable_process_path(&leaf.data),
        "process.command" => true,
        _ => false,
    }
}

/// Whether an operator (a leaf, or a list ANDing leaves) ties its rule to
/// particular programs. Otherwise the rule applies to every app.
pub fn binds_to_programs(op: &Operator) -> bool {
    if op.r#type == "list" {
        op.list.iter().any(binds_programs)
    } else {
        binds_programs(op)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pattern_for_one_site_names_its_destination() {
        for pattern in [
            r"^(.*\.)?github\.com$",
            r"\.pypi\.org$",
            r"^(api|www)\.example\.edu$",
            r"\.(github|gitlab)\.com$",
            r"\.bbc\.co\.uk$",
            r"^mirror[0-9]+\.example\.de$",
            r"\.mycorp\.de$",
            // A home or office network.
            r"\.(local|lan)$",
            r"\.internal$",
            r"\.localdomain$",
            r"\.home\.arpa$",
        ] {
            let leaf = leaf("regexp", "dest.host", pattern);
            assert!(names_destinations(&leaf), "{pattern}");
        }
    }

    #[test]
    fn a_pattern_for_a_whole_ending_names_no_destination() {
        for pattern in [
            r"\.edu$",
            r"\.com\.au$",
            r"\.(co\.jp|org\.uk)$",
            r"\.com[.]au$",
            r"\.me\.uk$",
            // On the list only as `*.np`.
            r"\.np$",
            r"\.github\.io$",
            "^[^.]+$",
            "^[a-z0-9.]+$",
            "^[^-]+$",
            r"^[a-z]+\.de$",
        ] {
            let leaf = leaf("regexp", "dest.host", pattern);
            assert!(!names_destinations(&leaf), "{pattern}");
        }
        let mut upper = leaf("regexp", "dest.host", r"\.EDU$");
        assert!(!names_destinations(&upper));
        upper.sensitive = true;
        assert!(!names_destinations(&upper), "case-sensitive");
        // More endings than are tried (`*.ck` is on the list).
        let many: Vec<String> = (0..=MAX_WORDS).map(|i| format!("w{i}.ck")).collect();
        let many = format!(r"^({})\.example\.com$", many.join("|"));
        assert!(!names_destinations(&leaf("regexp", "dest.host", &many)));
    }

    fn leaf(r#type: &str, operand: &str, data: &str) -> Operator {
        Operator {
            r#type: r#type.into(),
            operand: operand.into(),
            data: data.into(),
            ..Default::default()
        }
    }

    /// An IPv4-mapped network the daemon reads as `/(prefix - 96)` of IPv4
    /// doesn't narrow when that is `/0` (re-review, defence in depth:
    /// `validate_operator` refuses these anyway).
    #[test]
    fn a_mapped_network_wider_than_ipv4_does_not_narrow() {
        for data in ["::ffff:0:0/96", "::ffff:0.0.0.0/90", "0.0.0.0/0", "::/0"] {
            assert!(!narrows(&leaf("network", "dest.network", data)), "{data}");
        }
        for data in ["::ffff:10.0.0.0/104", "10.0.0.0/8", "2001:db8::/32"] {
            assert!(narrows(&leaf("network", "dest.network", data)), "{data}");
        }
    }

    /// Re-review: a pid names an arbitrary process after a reboot, and the
    /// daemon's "Kernel connection" placeholder names none.
    #[test]
    fn only_a_real_program_identity_ties_a_rule_to_programs() {
        assert!(binds_to_programs(&leaf(
            "simple",
            "process.path",
            "/usr/bin/curl"
        )));
        assert!(binds_to_programs(&leaf(
            "simple",
            "process.command",
            "curl x"
        )));
        for (operand, data) in [
            ("process.id", "4242"),
            ("process.path", "Kernel connection"),
            ("process.path", "/proc/self/exe"),
        ] {
            assert!(
                !binds_to_programs(&leaf("simple", operand, data)),
                "{operand}={data}"
            );
        }
    }
}
