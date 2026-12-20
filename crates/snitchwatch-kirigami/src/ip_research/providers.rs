//! Shipped, default-off browser providers and a conservative template grammar.

use std::fmt;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ProviderCategory {
    Network,
    Reputation,
    Registration,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Availability {
    /// Route evidence exists; interactive browser/terms acceptance is pending.
    NeedsAcceptance,
    Verified,
    Unavailable,
}

#[derive(Clone, Debug)]
pub struct ProviderDefinition<'a> {
    pub id: &'a str,
    pub display_name: &'a str,
    pub category: ProviderCategory,
    pub template: &'a str,
    pub allowed_initial_origin: &'a str,
    pub default_enabled: bool,
    pub supports_ipv4: bool,
    pub supports_ipv6: bool,
    pub homepage_url: &'a str,
    pub terms_url: Option<&'a str>,
    pub privacy_url: Option<&'a str>,
    pub evidence_urls: &'a [&'a str],
    /// Date of the documented evidence review, not interactive acceptance.
    pub verified_at: &'a str,
    pub auth_note: &'a str,
    pub availability: Availability,
    pub disclosure_note: &'a str,
    pub is_intermediary: bool,
}

// Flip individually only after the corresponding IPv6 browser route is tested.
pub const HURRICANE_ELECTRIC_SUPPORTS_IPV6: bool = false;
pub const ABUSEIPDB_SUPPORTS_IPV6: bool = false;
pub const RDAP_ORG_SUPPORTS_IPV6: bool = false;

/// Evidence/notes are from docs/prp/ip-research-actions.md.
/// This catalog makes no requests and does not change pending-dialog RDAP.
pub static PROVIDERS: [ProviderDefinition<'static>; 3] = [
    ProviderDefinition {
        id: "hurricane-electric",
        display_name: "Hurricane Electric",
        category: ProviderCategory::Network,
        template: "https://bgp.he.net/ip/{ip}",
        allowed_initial_origin: "https://bgp.he.net",
        default_enabled: false,
        supports_ipv4: true,
        supports_ipv6: HURRICANE_ELECTRIC_SUPPORTS_IPV6,
        homepage_url: "https://bgp.he.net/",
        terms_url: None,
        privacy_url: None,
        evidence_urls: &["https://bgp.he.net/ip/8.8.8.8", "https://bgp.he.net/"],
        verified_at: "2026-12-20",
        auth_note: "No key or login needed for the retrieved basic IPv4 report. IPv6 browser route unverified.",
        availability: Availability::Verified,
        disclosure_note: "Sends this IP to Hurricane Electric in your browser. Existing network/BGP data only; no looking-glass action. Browser quota and explicit deep-link/automation terms are unverified. Your browser may identify you and the site may contact other services.",
        is_intermediary: false,
    },
    ProviderDefinition {
        id: "abuseipdb",
        display_name: "AbuseIPDB",
        category: ProviderCategory::Reputation,
        template: "https://www.abuseipdb.com/check/{ip}",
        allowed_initial_origin: "https://www.abuseipdb.com",
        default_enabled: false,
        supports_ipv4: true,
        supports_ipv6: ABUSEIPDB_SUPPORTS_IPV6,
        homepage_url: "https://www.abuseipdb.com/",
        terms_url: Some("https://www.abuseipdb.com/legal"),
        privacy_url: None,
        evidence_urls: &["https://www.abuseipdb.com/check/8.8.8.8", "https://www.abuseipdb.com/legal", "https://docs.abuseipdb.com/api/v2"],
        verified_at: "2026-12-19",
        auth_note: "No key or login for the retrieved basic report; enhanced functions require an account. API keys are not used. IPv6 browser route unverified.",
        availability: Availability::NeedsAcceptance,
        disclosure_note: "Sends this IP to AbuseIPDB in your browser. Automated website access/scraping is restricted; Free/Individual plans exclude commercial use and Basic+ is required. Intended-use review is pending; no numeric browser allowance established. Your browser may identify you and the site may contact other services.",
        is_intermediary: false,
    },
    ProviderDefinition {
        id: "rdap-org",
        display_name: "rdap.org (intermediary)",
        category: ProviderCategory::Registration,
        template: "https://rdap.org/ip/{ip}",
        allowed_initial_origin: "https://rdap.org",
        default_enabled: false,
        supports_ipv4: true,
        supports_ipv6: RDAP_ORG_SUPPORTS_IPV6,
        homepage_url: "https://about.rdap.org/",
        terms_url: None,
        privacy_url: Some("https://about.rdap.org/"),
        evidence_urls: &["https://rdap.org/ip/8.8.8.8", "https://rdap.arin.net/registry/ip/8.8.8.8", "https://about.rdap.org/"],
        verified_at: "2026-12-20",
        auth_note: "No configured key; redirects to the responsible RDAP service, typically JSON. IPv6 browser route unverified.",
        availability: Availability::Verified,
        disclosure_note: "Sends this IP to rdap.org, an additional intermediary recipient, then to the responsible RDAP service through a browser redirect. The operator reports aggregate network/user-agent statistics and Cloudflare IP-based rate limiting; no fixed allowance established. Your browser may identify you and contact other services.",
        is_intermediary: true,
    },
];

pub const MAX_TEMPLATE_LENGTH: usize = 2048;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TemplateError {
    Length,
    Characters,
    Scheme,
    Authority,
    Placeholder,
    NestedUrl,
    Path,
}

impl fmt::Display for TemplateError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Length => "Template must be between 1 and 2048 bytes.",
            Self::Characters => "Template must use plain ASCII URL characters without controls or pre-encoding.",
            Self::Scheme => "Template must start with https://.",
            Self::Authority => "Template needs a fixed public DNS host, no credentials, and only the default HTTPS port.",
            Self::Placeholder => "Template needs exactly one {ip} in its path, query, or fragment.",
            Self::NestedUrl => "Nested URLs and embedded schemes are not allowed.",
            Self::Path => "Ambiguous path components are not allowed.",
        })
    }
}

impl std::error::Error for TemplateError {}

/// Validated origin, normalized to HTTPS without an explicit default port.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ValidatedTemplate {
    pub initial_origin: String,
}

/// Validate a deliberately restricted URL subset without a URL-library or
/// transport dependency. ASCII DNS authorities only; Unicode/IDNA, pre-encoded
/// input, dot segments and nested URLs fail closed instead of being repaired.
/// Validation cannot constrain browser redirects or DNS results.
pub fn validate_custom_template(template: &str) -> Result<ValidatedTemplate, TemplateError> {
    if template.is_empty() || template.len() > MAX_TEMPLATE_LENGTH {
        return Err(TemplateError::Length);
    }
    if !template.bytes().all(|b| b.is_ascii_graphic())
        || template.bytes().any(|b| {
            matches!(
                b,
                b'%' | b'\\' | b'"' | b'\'' | b'<' | b'>' | b'`' | b'|' | b'^'
            )
        })
    {
        return Err(TemplateError::Characters);
    }
    let rest = template
        .strip_prefix("https://")
        .ok_or(TemplateError::Scheme)?;
    let end = rest
        .find(['/', '?', '#'])
        .ok_or(TemplateError::Placeholder)?;
    let authority = &rest[..end];
    let tail = &rest[end..];
    if authority.contains(['{', '}', '@']) {
        return Err(TemplateError::Authority);
    }
    let host = authority.strip_suffix(":443").unwrap_or(authority);
    if host.len() > 253 || host.contains(':') || !public_dns_host(host) {
        return Err(TemplateError::Authority);
    }
    if tail.matches("{ip}").count() != 1 || tail.replace("{ip}", "").contains(['{', '}']) {
        return Err(TemplateError::Placeholder);
    }
    // Colon rules out every embedded scheme, not just a short denylist.
    // // also rejects scheme-relative nested destinations.
    if tail.contains(':') || tail.contains("//") {
        return Err(TemplateError::NestedUrl);
    }
    if tail.matches('#').count() > 1
        || tail.contains(['[', ']'])
        || tail
            .split(['?', '#'])
            .next()
            .unwrap_or("")
            .split('/')
            .any(|part| matches!(part, "." | ".."))
    {
        return Err(TemplateError::Path);
    }
    Ok(ValidatedTemplate {
        initial_origin: format!("https://{host}"),
    })
}

fn public_dns_host(host: &str) -> bool {
    let labels: Vec<_> = host.split('.').collect();
    if labels.len() < 2 {
        return false;
    }
    if labels.iter().any(|label| {
        label.is_empty()
            || label.len() > 63
            || label.starts_with('-')
            || label.ends_with('-')
            || label.starts_with("xn--")
            || !label
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
    }) {
        return false;
    }
    let tld = labels.last().unwrap();
    if tld.len() < 2 || !tld.bytes().all(|b| b.is_ascii_lowercase()) {
        return false;
    }
    ![
        "localhost",
        "local",
        "localdomain",
        "internal",
        "intranet",
        "lan",
        "home",
        "corp",
        "test",
        "invalid",
        "example",
        "onion",
        "alt",
        "arpa",
    ]
    .iter()
    .any(|suffix| host == *suffix || host.ends_with(&format!(".{suffix}")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn templates_accept_path_query_fragment_and_default_port() {
        for template in [
            "https://example.com/ip/{ip}",
            "https://example.com:443/?ip={ip}",
            "https://example.com/#ip={ip}",
            "https://example.com?ip={ip}",
        ] {
            assert_eq!(
                validate_custom_template(template).unwrap().initial_origin,
                "https://example.com"
            );
        }
    }

    #[test]
    fn templates_reject_every_unsafe_class() {
        for template in [
            "http://example.com/{ip}",
            "javascript:alert({ip})",
            "file:///tmp/{ip}",
            "//example.com/{ip}",
            "https://user:pass@example.com/{ip}",
            "https://example.com:444/{ip}",
            "https://example.com:0443/{ip}",
            "https://{ip}.example.com/",
            "https://example.com/",
            "https://example.com/{ip}/{ip}",
            "https://example.com/{host}",
            "https://example.com/{{ip}}",
            "https://example.com/\n{ip}",
            "https://example.com/\0{ip}",
            "https://example.com/ {ip}",
            "https://example.com/?next=https://evil.com/{ip}",
            "https://example.com/?next=//evil.com/{ip}",
            "https://example.com/?next=javascript:alert({ip})",
            "https://example.com/%7Bip%7D",
            "https://example.com/%2f{ip}",
            "https://example.com/\\{ip}",
            "https://127.0.0.1/{ip}",
            "https://8.8.8.8/{ip}",
            "https://[2606:4700::1111]/{ip}",
            "https://2130706433/{ip}",
            "https://0x7f000001/{ip}",
            "https://localhost/{ip}",
            "https://foo.local/{ip}",
            "https://foo.home.arpa/{ip}",
            "https://foo.internal/{ip}",
            "https://foo.onion/{ip}",
            "https://éxample.com/{ip}",
            "https://xn--xample-9ua.com/{ip}",
            "https://example.com./{ip}",
            "https://EXAMPLE.com/{ip}",
            "https://-foo.com/{ip}",
            "https://example.com/../{ip}",
            "https://example.com/./{ip}",
            "https://example.com/#{ip}#again",
            "https://example.com/[{ip}]",
        ] {
            assert!(validate_custom_template(template).is_err(), "{template:?}");
        }
        assert_eq!(
            validate_custom_template(&format!(
                "https://example.com/{}{{ip}}",
                "a".repeat(MAX_TEMPLATE_LENGTH)
            )),
            Err(TemplateError::Length)
        );
    }
}
