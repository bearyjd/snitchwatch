//! Profile messages from GUIs (issue #46): handled by the profile manager,
//! which only changes its store and asks for an enforcement pass, so the
//! pump never waits on the daemon here. An `AddProfileRule`, `CreateProfile`
//! or `UpdateProfile` with a valid `request_id` gets one `RuleCommandResult`
//! (P2.1's rule editor, in its profile mode; the Profiles page's form): ok
//! once it is saved to the profile (installing a rule is the enforcer's,
//! shown as its status), or refused with the profile policy's plain-text
//! problems.

use std::sync::Arc;

use snitchwatch_bridge::corr::Corr;
use snitchwatch_bridge::profiles::{ProfilesError, ProfilesManager};
use snitchwatch_bridge::rule_policy::RuleProblem;
use snitchwatch_bridge::translator::upstream::handle_profile_action;
use snitchwatch_bridge::ws_messages::{
    valid_request_id, ClientMessage, RuleCommandOutcome, ServerMessage,
};
use tokio::sync::broadcast;
use tracing::{error, info};

use crate::replier::Replier;

const GONE: &str = "This profile no longer exists.";
const NOT_SAVED: &str = "Snitchwatch couldn't save the rule to the profile.";
const PROFILE_NOT_SAVED: &str = "Snitchwatch couldn't save the profile.";

pub(crate) async fn handle(
    mgr: Arc<ProfilesManager>,
    msg: ClientMessage,
    broadcast: &broadcast::Sender<ServerMessage>,
    corr: &Corr,
) {
    // The one line that ties a profile request to its client: the profile
    // store changes follow, and enforcement tags its own commands
    // `i-enforce-<n>`. No profile name, id or rule (O04-1).
    info!(corr = %corr, conn = corr.conn(), action = msg.action(), "profile request");
    let (asked, not_saved) = match &msg {
        ClientMessage::AddProfileRule {
            request_id, reply, ..
        } => ((request_id, reply), NOT_SAVED),
        ClientMessage::CreateProfile {
            request_id, reply, ..
        }
        | ClientMessage::UpdateProfile {
            request_id, reply, ..
        } => ((request_id, reply), PROFILE_NOT_SAVED),
        _ => ((&None, &None), NOT_SAVED),
    };
    let answer = match asked {
        (Some(id), reply) if valid_request_id(id) => {
            Some((id.clone(), Replier::new(reply.clone(), broadcast.clone())))
        }
        _ => None,
    };
    let result = handle_profile_action(mgr, msg).await;
    if let Some((request_id, replier)) = answer {
        let outcome = match &result {
            Ok(_) => RuleCommandOutcome::Ok,
            Err(e) => refusal(e, not_saved),
        };
        // Answered at once, never by a task of its own.
        replier.send_now(ServerMessage::RuleCommandResult {
            request_id,
            outcome,
        });
    }
    if let Err(e) = result {
        error!(error = %e, "profile action failed");
    }
}

fn refusal(error: &anyhow::Error, not_saved: &str) -> RuleCommandOutcome {
    let problems = match error.downcast_ref::<ProfilesError>() {
        Some(ProfilesError::Refused(problems)) => problems.clone(),
        Some(ProfilesError::UnknownProfile(_)) => problem(GONE),
        _ => problem(not_saved),
    };
    RuleCommandOutcome::Refused { problems }
}

fn problem(reason: &str) -> Vec<RuleProblem> {
    vec![RuleProblem {
        path: "rule".into(),
        reason: reason.into(),
    }]
}

#[cfg(test)]
mod tests {
    use super::*;
    use snitchwatch_bridge::profiles::store::ProfileStore;
    use snitchwatch_bridge::ws_messages::ProfileRuleWire;

    fn add(host: &str, request_id: Option<&str>) -> ClientMessage {
        ClientMessage::AddProfileRule {
            profile_id: "home".into(),
            rule: ProfileRuleWire {
                id: "r1".into(),
                action: "deny".into(),
                operand: "dest.host".into(),
                data: host.into(),
                ..Default::default()
            },
            request_id: request_id.map(str::to_string),
            reply: None,
        }
    }

    fn result(rx: &mut broadcast::Receiver<ServerMessage>) -> Option<RuleCommandOutcome> {
        while let Ok(message) = rx.try_recv() {
            if let ServerMessage::RuleCommandResult { outcome, .. } = message {
                return Some(outcome);
            }
        }
        None
    }

    #[tokio::test]
    async fn an_added_profile_rule_is_answered_saved_or_refused() {
        let mgr = Arc::new(ProfilesManager::new(Arc::new(
            ProfileStore::open_in_memory().unwrap(),
        )));
        mgr.create_profile("home", "Home", vec![]).await.unwrap();
        let (tx, mut rx) = broadcast::channel(16);
        handle(mgr.clone(), add("x.example", Some("p1")), &tx, &snitchwatch_bridge::Corr::internal("test")).await;
        assert_eq!(result(&mut rx), Some(RuleCommandOutcome::Ok));
        handle(mgr.clone(), add("", Some("p2")), &tx, &snitchwatch_bridge::Corr::internal("test")).await;
        match result(&mut rx) {
            Some(RuleCommandOutcome::Refused { problems }) => {
                assert!(problems.iter().any(|p| p.reason.contains("blank host")))
            }
            other => panic!("{other:?}"),
        }
        handle(mgr.clone(), add("y.example", None), &tx, &snitchwatch_bridge::Corr::internal("test")).await;
        assert_eq!(result(&mut rx), None, "no id, no result");
        let rules = mgr.store().get_profile("home").unwrap().unwrap().rules;
        assert_eq!(rules.len(), 1);
        assert_eq!(rules[0].data, "y.example");
    }

    fn create(id: &str, request_id: Option<&str>) -> ClientMessage {
        ClientMessage::CreateProfile {
            id: id.into(),
            name: "Home".into(),
            network_matchers: vec![],
            request_id: request_id.map(str::to_string),
            reply: None,
        }
    }

    fn update(id: &str, request_id: Option<&str>) -> ClientMessage {
        ClientMessage::UpdateProfile {
            id: id.into(),
            name: "Renamed".into(),
            network_matchers: vec![],
            request_id: request_id.map(str::to_string),
            reply: None,
        }
    }

    fn refused_reasons(outcome: Option<RuleCommandOutcome>) -> Vec<String> {
        match outcome {
            Some(RuleCommandOutcome::Refused { problems }) => {
                problems.into_iter().map(|p| p.reason).collect()
            }
            other => panic!("{other:?}"),
        }
    }

    #[tokio::test]
    async fn a_refused_create_or_update_is_answered_with_the_reason() {
        let mgr = Arc::new(ProfilesManager::new(Arc::new(
            ProfileStore::open_in_memory().unwrap(),
        )));
        let (tx, mut rx) = broadcast::channel(16);
        handle(mgr.clone(), create("home", Some("c1")), &tx, &snitchwatch_bridge::Corr::internal("test")).await;
        assert_eq!(result(&mut rx), Some(RuleCommandOutcome::Ok));
        handle(mgr.clone(), create("home", Some("c2")), &tx, &snitchwatch_bridge::Corr::internal("test")).await;
        assert!(refused_reasons(result(&mut rx))[0].contains("already exists"));
        handle(mgr.clone(), create("bad id!", Some("c3")), &tx, &snitchwatch_bridge::Corr::internal("test")).await;
        assert!(refused_reasons(result(&mut rx))[0].contains("1 to 64"));
        handle(mgr.clone(), update("home", Some("u1")), &tx, &snitchwatch_bridge::Corr::internal("test")).await;
        assert_eq!(result(&mut rx), Some(RuleCommandOutcome::Ok));
        handle(mgr.clone(), update("gone", Some("u2")), &tx, &snitchwatch_bridge::Corr::internal("test")).await;
        assert_eq!(refused_reasons(result(&mut rx)), [GONE]);
        handle(mgr.clone(), create("work", None), &tx, &snitchwatch_bridge::Corr::internal("test")).await;
        handle(mgr.clone(), update("gone", Some("bad id")), &tx, &snitchwatch_bridge::Corr::internal("test")).await;
        assert_eq!(result(&mut rx), None, "no valid id, no result");
    }
}
