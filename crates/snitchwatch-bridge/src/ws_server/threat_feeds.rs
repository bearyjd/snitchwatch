//! `threatFeeds*` requests on an authenticated GUI socket (capability
//! `threatFeedsV1`). Answered straight to the asking connection: findings are
//! private to it and never travel on the broadcast.

use std::sync::Arc;

use crate::threat_feeds::service::ThreatFeeds;
use crate::ws_messages::{ClientMessage, ReplyTo, ServerMessage, ThreatFeedsOutcome};

pub(super) fn is_request(message: &ClientMessage) -> bool {
    request_id(message).is_some()
}

fn request_id(message: &ClientMessage) -> Option<&str> {
    match message {
        ClientMessage::ThreatFeedsStatus { request_id }
        | ClientMessage::ThreatFeedsEnable { request_id, .. }
        | ClientMessage::ThreatFeedsDisable { request_id }
        | ClientMessage::ThreatFeedsFindings { request_id } => Some(request_id),
        _ => None,
    }
}

/// `false` when the connection is gone.
pub(super) async fn answer(
    service: Option<&Arc<ThreatFeeds>>,
    message: &ClientMessage,
    reply_to: &ReplyTo,
) -> bool {
    let Some(request_id) = request_id(message) else {
        return true;
    };
    let result = match service {
        Some(service) => service.handle(message).await,
        // A bridge without the service never advertised it; a client that
        // asks anyway is told so rather than left waiting.
        None => ServerMessage::ThreatFeedsResult {
            request_id: request_id.to_owned(),
            outcome: ThreatFeedsOutcome::Unavailable,
        },
    };
    reply_to.send(result).await
}
