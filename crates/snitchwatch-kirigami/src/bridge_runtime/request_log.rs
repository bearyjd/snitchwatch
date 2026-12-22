//! Debug correlation for requests sent on one authenticated connection.

use std::collections::VecDeque;

use snitchwatch_bridge::ws_messages::{ClientMessage, ServerMessage, valid_request_id};

const RECENT_IDS: usize = 256;

#[derive(Default)]
pub(super) struct RequestLog {
    requests: VecDeque<SentRequest>,
}

struct SentRequest {
    id: String,
    import_preview: Option<String>,
}

impl RequestLog {
    pub(super) fn sent(&mut self, message: &ClientMessage) {
        let Some(id) = message.request_id().filter(|id| valid_request_id(id)) else {
            return;
        };
        // Move repeated ids to the back. Some operations return multiple
        // pages, so receipt does not remove an id.
        if let Some(index) = self.requests.iter().position(|sent| sent.id == id) {
            self.requests.remove(index);
        }
        if self.requests.len() == RECENT_IDS {
            self.requests.pop_front();
        }
        let import_preview = match message {
            ClientMessage::ApplyRulesImport { preview_id, .. } if valid_request_id(preview_id) => {
                Some(preview_id.clone())
            }
            _ => None,
        };
        self.requests.push_back(SentRequest {
            id: id.to_owned(),
            import_preview,
        });
        tracing::debug!(corr = %id, action = message.action(), "sent a request to the bridge");
    }

    pub(super) fn received(&self, message: &ServerMessage) {
        if let Some(id) = self.reply_id(message) {
            tracing::debug!(corr = %id, "bridge answered a request");
        }
    }

    fn reply_id(&self, message: &ServerMessage) -> Option<&str> {
        let id = match message {
            ServerMessage::ProcessDetails { request_id, .. }
            | ServerMessage::ProfileAudit { request_id, .. }
            | ServerMessage::HistoryResult { request_id, .. }
            | ServerMessage::HistoryControlResult { request_id, .. }
            | ServerMessage::ThreatFeedsResult { request_id, .. }
            | ServerMessage::CacheSummaryExport { request_id, .. }
            | ServerMessage::CacheSummaryExportRefused { request_id, .. }
            | ServerMessage::CuratedBroadOptInPrepared { request_id, .. }
            | ServerMessage::RulesExport { request_id, .. }
            | ServerMessage::RulesExportUnavailable { request_id, .. }
            | ServerMessage::RuleExecutableEvidence { request_id, .. }
            | ServerMessage::RulesImportPreview { request_id, .. }
            | ServerMessage::RulesImportRefused { request_id, .. }
            | ServerMessage::RuleCommandResult { request_id, .. } => request_id.as_str(),
            ServerMessage::SetBlocklistEntries { request_id, .. }
            | ServerMessage::CuratedDefaultsRequestResult { request_id, .. } => {
                request_id.as_deref()?
            }
            ServerMessage::RulesImportResult { preview_id, .. } => {
                return self.requests.iter().rev().find_map(|sent| {
                    (sent.import_preview.as_deref() == Some(preview_id.as_str()))
                        .then_some(sent.id.as_str())
                });
            }
            _ => return None,
        };
        // The bridge still broadcasts some replies to every GUI.
        self.requests
            .iter()
            .find_map(|sent| (sent.id == id).then_some(sent.id.as_str()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use snitchwatch_bridge::ws_messages::HistoryOutcome;

    #[test]
    fn only_recent_ids_sent_on_this_connection_can_be_logged_from_replies() {
        let mut log = RequestLog::default();
        let reply = |id: &str| ServerMessage::HistoryResult {
            request_id: id.into(),
            outcome: HistoryOutcome::Unavailable,
        };
        assert_eq!(log.reply_id(&reply("history-1")), None);
        for id in ["history-1", "invalid id"] {
            log.sent(&ClientMessage::HistoryStatus {
                request_id: id.into(),
            });
        }
        assert_eq!(log.reply_id(&reply("history-1")), Some("history-1"));
        assert_eq!(log.reply_id(&reply("invalid id")), None);
        assert_eq!(log.reply_id(&reply("history-2")), None);
        for n in 0..RECENT_IDS {
            log.sent(&ClientMessage::HistoryStatus {
                request_id: format!("fresh-{n}"),
            });
        }
        assert_eq!(log.requests.len(), RECENT_IDS);
        assert_eq!(log.reply_id(&reply("history-1")), None);
    }
}
