//! What a client message is called and the `requestId` it carries (O04-1).
//!
//! One `match` with **no wildcard arm**: a new [`ClientMessage`] variant does
//! not compile until it names its action and says whether it carries a
//! `requestId`. The names are the wire's `action` discriminator
//! (`rename_all = "camelCase"`), static so a log line can carry one.

use super::ClientMessage;

impl ClientMessage {
    /// The wire `action` name. Static text: safe in a log line.
    pub fn action(&self) -> &'static str {
        self.name_and_request_id().0
    }

    /// The client's `requestId`, as sent (not yet checked with
    /// [`valid_request_id`](super::valid_request_id)); `None` for a message
    /// that has none or sent none.
    pub fn request_id(&self) -> Option<&str> {
        self.name_and_request_id().1
    }

    fn name_and_request_id(&self) -> (&'static str, Option<&str>) {
        match self {
            Self::ProcessDetails { request_id, .. } => ("processDetails", Some(request_id.as_str())),
            Self::ProcessDetailsSettings { request_id, .. } => ("processDetailsSettings", Some(request_id.as_str())),
            Self::ProcessDetailsEnable { request_id, .. } => ("processDetailsEnable", Some(request_id.as_str())),
            Self::ProcessDetailsDisable { request_id, .. } => ("processDetailsDisable", Some(request_id.as_str())),
            Self::SupportBundle { request_id, .. } => ("supportBundle", Some(request_id.as_str())),
            Self::ProfileAudit { request_id, .. } => ("profileAudit", Some(request_id.as_str())),
            Self::ProfileAuditClear { request_id, .. } => {
                ("profileAuditClear", Some(request_id.as_str()))
            }
            Self::ProfileAuditNetworks { request_id, .. } => {
                ("profileAuditNetworks", Some(request_id.as_str()))
            }
            Self::ThreatFeedsStatus { request_id } => {
                ("threatFeedsStatus", Some(request_id.as_str()))
            }
            Self::ThreatFeedsEnable { request_id, .. } => {
                ("threatFeedsEnable", Some(request_id.as_str()))
            }
            Self::ThreatFeedsDisable { request_id } => {
                ("threatFeedsDisable", Some(request_id.as_str()))
            }
            Self::ThreatFeedsFindings { request_id } => {
                ("threatFeedsFindings", Some(request_id.as_str()))
            }
            Self::HistoryStatus { request_id } => ("historyStatus", Some(request_id.as_str())),
            Self::HistoryQuery { request_id, .. } => ("historyQuery", Some(request_id.as_str())),
            Self::HistoryEvidence { request_id, .. } => {
                ("historyEvidence", Some(request_id.as_str()))
            }
            Self::HistoryEnable { request_id, .. } => ("historyEnable", Some(request_id.as_str())),
            Self::HistoryDisable { request_id } => ("historyDisable", Some(request_id.as_str())),
            Self::HistoryRetention { request_id, .. } => {
                ("historyRetention", Some(request_id.as_str()))
            }
            Self::HistoryPreview { request_id } => ("historyPreview", Some(request_id.as_str())),
            Self::HistoryClear { request_id, .. } => ("historyClear", Some(request_id.as_str())),
            Self::HistoryDelete { request_id, .. } => ("historyDelete", Some(request_id.as_str())),
            Self::HistoryRangePreview { request_id, .. } => {
                ("historyRangePreview", Some(request_id.as_str()))
            }
            Self::HistoryRangeDelete { request_id, .. } => {
                ("historyRangeDelete", Some(request_id.as_str()))
            }
            Self::HistoryRetentionPreview { request_id, .. } => {
                ("historyRetentionPreview", Some(request_id.as_str()))
            }
            Self::HistoryRetentionReduce { request_id, .. } => {
                ("historyRetentionReduce", Some(request_id.as_str()))
            }
            Self::RequestCacheSummaryExport { request_id, .. } => {
                ("requestCacheSummaryExport", Some(request_id.as_str()))
            }
            Self::CancelCacheSummaryExport { request_id, .. } => {
                ("cancelCacheSummaryExport", Some(request_id.as_str()))
            }
            Self::SetVerdict { .. } => ("setVerdict", None),
            Self::AddRule { request_id, .. } => ("addRule", request_id.as_deref()),
            Self::UpdateRule { request_id, .. } => ("updateRule", request_id.as_deref()),
            Self::DeleteRule { request_id, .. } => ("deleteRule", request_id.as_deref()),
            Self::GlobalSettings { .. } => ("globalSettings", None),
            Self::SubscribeBlocklist { .. } => ("subscribeBlocklist", None),
            Self::UnsubscribeBlocklist { .. } => ("unsubscribeBlocklist", None),
            Self::RemoveLeftoverBlocklistRules => ("removeLeftoverBlocklistRules", None),
            Self::RequestBlocklistEntries { request_id, .. } => {
                ("requestBlocklistEntries", request_id.as_deref())
            }
            Self::CreateProfile { request_id, .. } => ("createProfile", request_id.as_deref()),
            Self::UpdateProfile { request_id, .. } => ("updateProfile", request_id.as_deref()),
            Self::DeleteProfile { .. } => ("deleteProfile", None),
            Self::ActivateProfile { .. } => ("activateProfile", None),
            Self::DeactivateProfile { .. } => ("deactivateProfile", None),
            Self::AddProfileRule { request_id, .. } => ("addProfileRule", request_id.as_deref()),
            Self::RemoveProfileRule { .. } => ("removeProfileRule", None),
            Self::Undo => ("undo", None),
            Self::Redo => ("redo", None),
            Self::RequestSnapshot => ("requestSnapshot", None),
            Self::SetFilteringPaused { .. } => ("setFilteringPaused", None),
            Self::RecheckDiagnostics => ("recheckDiagnostics", None),
            Self::DecideLater { .. } => ("decideLater", None),
            Self::SetCuratedDefaults { request_id, .. } => {
                ("setCuratedDefaults", request_id.as_deref())
            }
            Self::PrepareCuratedBroadOptIn { request_id, .. } => {
                ("prepareCuratedBroadOptIn", Some(request_id.as_str()))
            }
            Self::EnableCuratedBroadDefault { request_id, .. } => {
                ("enableCuratedBroadDefault", Some(request_id.as_str()))
            }
            Self::KeepCuratedBroadDefault { request_id, .. } => {
                ("keepCuratedBroadDefault", Some(request_id.as_str()))
            }
            Self::CancelCuratedBroadOptIn { request_id, .. } => {
                ("cancelCuratedBroadOptIn", Some(request_id.as_str()))
            }
            Self::RemoveCuratedDefault { .. } => ("removeCuratedDefault", None),
            Self::RemoveCuratedOrphan { .. } => ("removeCuratedOrphan", None),
            Self::CheckRuleExecutables { request_id, .. } => {
                ("checkRuleExecutables", Some(request_id.as_str()))
            }
            Self::ExportRules { request_id, .. } => ("exportRules", Some(request_id.as_str())),
            Self::PreviewRulesImport { request_id, .. } => {
                ("previewRulesImport", Some(request_id.as_str()))
            }
            Self::ApplyRulesImport { request_id, .. } => {
                ("applyRulesImport", Some(request_id.as_str()))
            }
        }
    }
}

#[cfg(test)]
#[path = "request_id_tests.rs"]
mod tests;
