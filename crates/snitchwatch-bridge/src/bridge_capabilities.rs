//! Optional bridge features a client may rely on, advertised in the
//! `authenticated` acknowledgement (`ServerMessage::Authenticated`).
//!
//! A client must treat a missing or empty list as "none of these": every
//! bridge before this list existed (v0.1.1 and the #39 system-bridge head)
//! sends a bare `{"action":"authenticated"}`. Unknown strings are ignored, so
//! a newer bridge can add features without breaking an older client.

/// "This host" verdicts with a remembered duration are bound to the asking
/// program (`process.path` AND `dest.host` / `dest.ip`, issue #44 / #50 / #71)
/// instead of covering every app. Older bridges built host-only rules, so a
/// client must not offer "block just this program" without it (plan
/// `docs/superpowers/plans/2026-10-08-inline-deny-until-restart.md`).
pub const APP_BOUND_RULES: &str = "appBoundRules";

/// The bridge sends `PromptSlot` messages: who holds the daemon's single
/// prompt slot (`crate::prompt_slot`). Without it a client falls back to its
/// own estimate from pending rows.
pub const PROMPT_SLOT: &str = "promptSlot";

/// A filtering pause also answers Allow once the prompts already waiting
/// (issue #78, `crate::pause_answers`). Bridges before that leave them
/// waiting, so a client must not promise the pause lets them through unless
/// this is advertised.
pub const PAUSE_ANSWERS_WAITING: &str = "pauseAnswersWaiting";

/// The bridge sends `RuleHits` messages: per-rule hit counts derived from
/// the daemon's pings (`crate::cache::rule_hits`). Without it a client shows
/// no counts at all.
pub const RULE_HITS: &str = "ruleHits";

/// The bridge answers a prompt nobody answers after
/// `deferred_answers::ANSWER_TIMEOUT` (pending rows carry
/// `answerDeadlineMs`), and accepts `ClientMessage::DecideLater`
/// (prompt-slot plan Part C). Implies [`APP_BOUND_RULES`].
pub const DECIDE_LATER: &str = "decideLater";

/// The bridge offers the curated default rules for background services
/// (`ServerMessage::SetCuratedDefaults`, `ClientMessage::SetCuratedDefaults`;
/// prompt-slot plan Part D).
pub const CURATED_DEFAULTS: &str = "curatedDefaults";
/// Ticketed deliberate consent for the curated any-destination resolver rule.
/// Feature negotiation only; never authorization.
pub const CURATED_BROAD_OPT_IN_V1: &str = "curatedBroadOptInV1";

/// `SetCuratedDefaults` carries `groups` and each entry a `group`: a GUI can
/// offer the defaults by trust boundary (first run). Without it a client
/// lists the entries flat, as before.
pub const CURATED_GROUPS_V1: &str = "curatedGroupsV1";

/// The bridge sends `SetBlocklistLeftovers` (issue #73). A bridge without it
/// never says "none left", so a client must not keep a count an earlier
/// bridge sent.
pub const BLOCKLIST_LEFTOVERS: &str = "blocklistLeftovers";

/// Private bounded cache summary protocol; advertised only after service hookup.
pub const AI_CACHE_SUMMARY_EXPORT_V1: &str = "aiCacheSummaryExportV1";

/// Private preview, clear, and delete requests on an authenticated GUI socket.
pub const HISTORY_V1: &str = "historyV1";

pub const HISTORY_CONTROL_V1: &str = "historyControlV1";

/// Scoped history removal (PR 10b): `historyRangePreview`/`historyRangeDelete`
/// and `historyRetentionPreview`/`historyRetentionReduce`, answered with the
/// `removed`, `partiallyRemoved` and `removedNotResumed` outcomes. Advertised
/// with [`HISTORY_CONTROL_V1`]; a bridge without it ignores the four actions,
/// so a client sends them only after seeing this string.
pub const HISTORY_SCOPED_DELETE_V1: &str = "historyScopedDeleteV1";

/// Server-side history filters (H03): `historyQuery` accepts `filter` and
/// `range`, answers filtered pages with `filter`, `range`, `examined`,
/// `matched`, `scannedFromMs`, `scannedToMs`, `gapsScope` and a `next_cursor`
/// carrying `filterDigest`, and may end a ranged read with `RangeStart`.
/// Pushed per connection by `ws_server` with [`HISTORY_V1`] and never in
/// [`advertised`]. A bridge without it rejects the extra fields as
/// `invalidRequest`, so a client sends them only after seeing this string.
pub const HISTORY_FILTER_V1: &str = "historyFilterV1";

/// The bridge sends `ServerMessage::DaemonPolicy` right after the
/// acknowledgement and again whenever the daemon's version changes: what the
/// connected daemon refuses (`crate::rule_policy::PolicyContext`). Without it
/// a client assumes v1.8.0's rules.
pub const DAEMON_POLICY_V1: &str = "daemonPolicyV1";

/// Known-malware-IP matching (`threatFeeds*` requests and
/// `ServerMessage::ThreatFeedsResult`). Pushed per connection by `ws_server`
/// only when the bridge was built with the service, never in [`advertised`]:
/// a bridge without it (no state folder) must not claim it. A client sends
/// none of the requests unless it sees this string.
pub const THREAT_FEEDS_V1: &str = "threatFeedsV1";

/// Threat feed consent bound to the feed list (#488). Pushed with
/// [`THREAT_FEEDS_V1`] and only then. It means: `threatFeedsEnable` accepts
/// `feedsDigest` (refused with `consentStale` when it is not this bridge's
/// list), and the status carries `feedsDigest`, `reconsentRequired`,
/// `maxListAgeSecs` and per-feed `expired`. A client that does not see this
/// string sends no digest (an older bridge would reject the field).
pub const THREAT_FEEDS_CONSENT_V2: &str = "threatFeedsConsentV2";

/// Private profile transition audit pages and controls (P07).
pub const PROFILE_AUDIT_V1: &str = "profileAuditV1";

/// Private, owner-scoped process details and consent settings.
pub const PROCESS_DETAILS_V1: &str = "processDetailsV1";

/// Private bridge support section with bounded, redacted diagnostic data.
pub const SUPPORT_BUNDLE_V1: &str = "supportBundleV1";

/// Host executable evidence from a bounded set of current rules.
pub const RULE_EXECUTABLE_EVIDENCE_V1: &str = "ruleExecutableEvidenceV1";

/// Connection-local executable identity baselines.
pub const RULE_EXECUTABLE_IDENTITY_V1: &str = "ruleExecutableIdentityV1";

pub fn for_services(history_controls: bool, threat_feeds: bool) -> Vec<String> {
    let mut capabilities = advertised();
    if history_controls {
        capabilities.extend([HISTORY_CONTROL_V1, HISTORY_V1, HISTORY_FILTER_V1, HISTORY_SCOPED_DELETE_V1].map(str::to_owned));
    }
    if threat_feeds {
        capabilities.extend([THREAT_FEEDS_V1, THREAT_FEEDS_CONSENT_V2].map(str::to_owned));
    }
    capabilities
}

/// What this bridge advertises to every authenticated client.
pub fn advertised() -> Vec<String> {
    vec![
        RULE_EXECUTABLE_EVIDENCE_V1.to_string(),
        RULE_EXECUTABLE_IDENTITY_V1.to_string(),
        APP_BOUND_RULES.to_string(),
        PROMPT_SLOT.to_string(),
        PAUSE_ANSWERS_WAITING.to_string(),
        RULE_HITS.to_string(),
        DECIDE_LATER.to_string(),
        CURATED_DEFAULTS.to_string(),
        CURATED_BROAD_OPT_IN_V1.to_string(),
        CURATED_GROUPS_V1.to_string(),
        BLOCKLIST_LEFTOVERS.to_string(),
        AI_CACHE_SUMMARY_EXPORT_V1.to_string(),
        DAEMON_POLICY_V1.to_string(),
        PROFILE_AUDIT_V1.to_string(),
        SUPPORT_BUNDLE_V1.to_string(),
        PROCESS_DETAILS_V1.to_string(),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ws_messages::ServerMessage;
    use serde::Deserialize;

    /// The `ServerMessage` decoder of a v0.1.1 client (Kirigami's
    /// `await_authentication_ack`): same serde attributes, `Authenticated` a
    /// unit variant. It must keep accepting the acknowledgement.
    #[derive(Debug, PartialEq, Deserialize)]
    #[serde(
        tag = "action",
        rename_all = "camelCase",
        rename_all_fields = "camelCase"
    )]
    enum V011ServerMessage {
        Authenticated,
        RemoveConnectionRows {
            #[allow(dead_code)]
            ids: Vec<String>,
        },
    }

    fn current_ack() -> String {
        serde_json::to_string(&ServerMessage::Authenticated {
            capabilities: advertised(),
        })
        .unwrap()
    }

    #[test]
    fn this_bridge_advertises_its_capabilities() {
        let ack: serde_json::Value = serde_json::from_str(&current_ack()).unwrap();
        assert_eq!(
            ack,
            serde_json::json!({
                "action": "authenticated",
                "capabilities": [
                    "ruleExecutableEvidenceV1",
                    "ruleExecutableIdentityV1",
                    "appBoundRules",
                    "promptSlot",
                    "pauseAnswersWaiting",
                    "ruleHits",
                    "decideLater",
                    "curatedDefaults",
                    "curatedBroadOptInV1",
                    "curatedGroupsV1",
                    "blocklistLeftovers",
                    "aiCacheSummaryExportV1",
                    "daemonPolicyV1",
                    "profileAuditV1",
                    "supportBundleV1",
                    "processDetailsV1"
                ],
            })
        );
    }

    /// `historyFilterV1` rides with `historyV1` (pushed by `ws_server` when the
    /// history service is connected), so a bridge without history never says
    /// it can filter it.
    #[test]
    fn the_history_filter_capability_is_pushed_per_connection_not_advertised() {
        assert_eq!(HISTORY_FILTER_V1, "historyFilterV1");
        assert!(!advertised().contains(&HISTORY_FILTER_V1.to_owned()));
        assert!(!advertised().contains(&HISTORY_V1.to_owned()));
    }

    #[test]
    fn a_v0_1_1_client_still_accepts_the_acknowledgement() {
        assert_eq!(
            serde_json::from_str::<V011ServerMessage>(&current_ack()).unwrap(),
            V011ServerMessage::Authenticated
        );
    }

    #[test]
    fn an_old_bridges_bare_acknowledgement_advertises_nothing() {
        assert_eq!(
            serde_json::from_str::<ServerMessage>(r#"{"action":"authenticated"}"#).unwrap(),
            ServerMessage::Authenticated {
                capabilities: Vec::new()
            }
        );
    }

    /// A client from before `DaemonPolicy` fails to decode it, which its
    /// dispatcher already treats as an action to ignore; the frame never
    /// precedes the acknowledgement it does decode.
    #[test]
    fn a_v0_1_1_client_cannot_mistake_a_daemon_policy_for_anything_else() {
        let policy = ServerMessage::DaemonPolicy(crate::ws_messages::DaemonPolicy::for_daemon(
            Some(crate::daemon_config::DaemonVersion::new(1, 9)),
        ));
        let wire = serde_json::to_string(&policy).unwrap();
        assert!(serde_json::from_str::<V011ServerMessage>(&wire).is_err());
    }
}
