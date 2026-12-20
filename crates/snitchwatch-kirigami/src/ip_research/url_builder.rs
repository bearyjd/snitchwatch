//! Prepare the exact byte string that a later consent preview and launch share.

use std::fmt;

use super::providers::{validate_custom_template, Availability, ProviderDefinition, TemplateError};
use super::target::CanonicalIp;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PreparedLookup {
    pub provider_id: String,
    pub exact_url: String,
    pub initial_origin: String,
    /// Canonical, unencoded value disclosed as "what is sent" in the preview.
    pub indicator: String,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BuildError {
    UnsupportedIpv4,
    UnsupportedIpv6,
    Unavailable,
    InvalidTemplate(TemplateError),
    OriginMismatch,
}

impl fmt::Display for BuildError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnsupportedIpv4 => f.write_str("Research unavailable: this provider does not support IPv4."),
            Self::UnsupportedIpv6 => f.write_str("Research unavailable: this provider's IPv6 browser route is unverified."),
            Self::Unavailable => f.write_str("Research unavailable: this provider is unavailable."),
            Self::InvalidTemplate(error) => error.fmt(f),
            Self::OriginMismatch => f.write_str("Research unavailable: template origin differs from the provider's allowed initial origin."),
        }
    }
}

impl std::error::Error for BuildError {}

/// Preparation sends nothing and grants no consent. The UI must preview
/// `initial_origin`, `indicator` and `exact_url`, then launch this same URL
/// byte-for-byte after explicit confirmation and snapshot/settings validation.
/// `NeedsAcceptance` permits preparation for browser acceptance testing;
/// it is not a claim that interactive browser verification has passed.
pub fn build_lookup(
    provider: &ProviderDefinition<'_>,
    ip: CanonicalIp,
) -> Result<PreparedLookup, BuildError> {
    if provider.availability == Availability::Unavailable {
        return Err(BuildError::Unavailable);
    }
    if ip.is_ipv4() && !provider.supports_ipv4 {
        return Err(BuildError::UnsupportedIpv4);
    }
    if !ip.is_ipv4() && !provider.supports_ipv6 {
        return Err(BuildError::UnsupportedIpv6);
    }
    let validated =
        validate_custom_template(provider.template).map_err(BuildError::InvalidTemplate)?;
    if validated.initial_origin != provider.allowed_initial_origin {
        return Err(BuildError::OriginMismatch);
    }
    let indicator = ip.to_string();
    let encoded = encode_component(&indicator);
    Ok(PreparedLookup {
        provider_id: provider.id.to_owned(),
        exact_url: provider.template.replacen("{ip}", &encoded, 1),
        initial_origin: validated.initial_origin,
        indicator,
    })
}

fn encode_component(value: &str) -> String {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut encoded = String::with_capacity(value.len());
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            encoded.push(char::from(byte));
        } else {
            encoded.push('%');
            encoded.push(char::from(HEX[usize::from(byte >> 4)]));
            encoded.push(char::from(HEX[usize::from(byte & 15)]));
        }
    }
    encoded
}

#[cfg(test)]
mod tests {
    use super::super::providers::PROVIDERS;
    use super::super::target::classify_ip;
    use super::*;

    #[test]
    fn catalog_is_default_off_and_builds_exact_ipv4_urls() {
        let expected = [
            "https://bgp.he.net/ip/8.8.8.8",
            "https://www.abuseipdb.com/check/8.8.8.8",
            "https://rdap.org/ip/8.8.8.8",
        ];
        assert_eq!(PROVIDERS.len(), 3);
        for (provider, expected_url) in PROVIDERS.iter().zip(expected) {
            assert!(!provider.default_enabled);
            let prepared = build_lookup(provider, classify_ip("8.8.8.8").unwrap()).unwrap();
            assert_eq!(prepared.exact_url, expected_url);
            assert_eq!(prepared.indicator, "8.8.8.8");
            assert_eq!(prepared.initial_origin, provider.allowed_initial_origin);
            // No separate preview serialization: copy/preview/launch share it.
            let preview_url = &prepared.exact_url;
            let later_launch_url = &prepared.exact_url;
            assert_eq!(preview_url.as_bytes(), later_launch_url.as_bytes());
            assert_eq!(
                build_lookup(provider, classify_ip("2606:4700::1111").unwrap()),
                Err(BuildError::UnsupportedIpv6)
            );
        }
        assert!(PROVIDERS[2].is_intermediary);
        assert!(PROVIDERS[2].display_name.contains("intermediary"));
    }

    #[test]
    fn component_encoding_once_and_origin_invariance() {
        for template in [
            "https://bgp.he.net/ip/{ip}",
            "https://bgp.he.net/?ip={ip}",
            "https://bgp.he.net/#{ip}",
        ] {
            let provider = ProviderDefinition {
                template,
                supports_ipv6: true,
                ..PROVIDERS[0].clone()
            };
            for literal in [
                "8.8.8.8",
                "1.1.1.1",
                "2606:4700::1111",
                "2001:4860:4860::8888",
            ] {
                let result = build_lookup(&provider, classify_ip(literal).unwrap()).unwrap();
                assert!(result.exact_url.starts_with("https://bgp.he.net/"));
                assert_eq!(result.initial_origin, "https://bgp.he.net");
                assert!(!result.exact_url.contains("%25"));
                assert_eq!(result.indicator, literal);
            }
            let result = build_lookup(&provider, classify_ip("2606:4700::1111").unwrap()).unwrap();
            assert_eq!(
                result.exact_url,
                template.replace("{ip}", "2606%3A4700%3A%3A1111")
            );
        }
    }

    #[test]
    fn edited_definitions_are_validated_again() {
        let ip = classify_ip("1.1.1.1").unwrap();
        let mut provider = PROVIDERS[0].clone();
        provider.template = "https://evil.com/{ip}";
        assert_eq!(build_lookup(&provider, ip), Err(BuildError::OriginMismatch));
        provider.template = "http://bgp.he.net/{ip}";
        assert_eq!(
            build_lookup(&provider, ip),
            Err(BuildError::InvalidTemplate(TemplateError::Scheme))
        );
        provider = PROVIDERS[0].clone();
        provider.supports_ipv4 = false;
        assert_eq!(
            build_lookup(&provider, ip),
            Err(BuildError::UnsupportedIpv4)
        );
        provider.availability = Availability::Unavailable;
        assert_eq!(build_lookup(&provider, ip), Err(BuildError::Unavailable));
    }
}
