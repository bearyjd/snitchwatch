//! The send point's rule policy (issue #45 PR B): nothing built from a GUI
//! may carry a `lists` operator or a blocklist rule name, and only a
//! [`BlocklistCommand`] (which only the bridge's blocklist code can build)
//! may.

use crate::corr::Corr;
use super::*;
use crate::blocklists::list_dir::{IdComponent, ListDir};
use crate::blocklists::materializer::ListKind;
use snitchwatch_proto::protocol::{Action, Operator, Rule};
use std::path::Path;
use tokio::sync::broadcast;

fn current_stream(commands: &DaemonCommands) -> (StreamRegistration, mpsc::Receiver<Notification>) {
    let (stream, rx) = commands.open_stream(None);
    commands.on_reply(
        stream.id(),
        &NotificationReply {
            id: 0,
            code: NotificationReplyCode::Ok as i32,
            data: String::new(),
        },
    );
    (stream, rx)
}

fn fixture() -> (DaemonCommands, RulesSync) {
    let rules = RulesSync::new(broadcast::channel(16).0);
    (
        DaemonCommands::new(DaemonTransport::Unix, rules.clone()),
        rules,
    )
}

fn change(name: &str, operator: Option<Operator>) -> Notification {
    Notification {
        r#type: Action::ChangeRule as i32,
        rules: vec![Rule {
            name: name.into(),
            enabled: true,
            action: "allow".into(),
            duration: "always".into(),
            operator,
            ..Default::default()
        }],
        ..Default::default()
    }
}

fn delete(name: &str) -> Notification {
    Notification {
        r#type: Action::DeleteRule as i32,
        rules: vec![Rule {
            name: name.into(),
            ..Default::default()
        }],
        ..Default::default()
    }
}

fn lists_operator(data: &str) -> Operator {
    Operator {
        r#type: "lists".into(),
        operand: "lists.domains".into(),
        data: data.into(),
        ..Default::default()
    }
}

fn host(data: &str) -> Operator {
    Operator {
        r#type: "simple".into(),
        operand: "dest.host".into(),
        data: data.into(),
        ..Default::default()
    }
}

#[tokio::test]
async fn a_lists_rule_built_outside_the_blocklists_is_refused_at_send() {
    let (commands, _rules) = fixture();
    let (_stream, mut rx) = current_stream(&commands);
    for operator in [
        lists_operator("/etc"),
        lists_operator("/var/lib/snitchwatch/blocklists/ads/domains"),
        Operator {
            r#type: "list".into(),
            list: vec![lists_operator("/etc"), host("x.example")],
            ..Default::default()
        },
    ] {
        assert_eq!(
            commands.send(change("899-x", Some(operator)), &Corr::internal("test")).err(),
            Some(SendError::RefusedOperator)
        );
    }
    assert_eq!(
        commands.send(change("899-x", None), &Corr::internal("test")).err(),
        Some(SendError::RefusedOperator),
        "the daemon rejects a missing operator and applies its default action"
    );
    assert!(rx.try_recv().is_err(), "nothing reached the daemon");
    assert!(commands
        .send(change("899-x", Some(host("x.example"))), &Corr::internal("test"))
        .is_ok());
}

#[tokio::test]
async fn a_blocklist_rule_name_is_refused_at_send_whatever_the_command() {
    let (commands, _rules) = fixture();
    let (_stream, mut rx) = current_stream(&commands);
    for name in [
        "z00-blocklist:ads:domains",
        "z00-blocklist:ads-0123456789abcdef:ips",
        "900-blocklist:ads:0001-x.example",
    ] {
        assert_eq!(
            commands.send(change(name, Some(host("x.example"))), &Corr::internal("test")).err(),
            Some(SendError::ReservedName),
            "an allow could replace a blocklist deny: {name}"
        );
        assert_eq!(
            commands.send(delete(name), &Corr::internal("test")).err(),
            Some(SendError::ReservedName),
            "{name}"
        );
    }
    assert!(rx.try_recv().is_err(), "nothing reached the daemon");
}

/// Profile rules go through `send_profile` only (issue #46 Part 2): a GUI
/// command under the prefix could replace a profile's deny.
#[tokio::test]
async fn a_profile_rule_name_is_refused_at_send_whatever_the_command() {
    let (commands, _rules) = fixture();
    let (_stream, mut rx) = current_stream(&commands);
    let name = "850-profile:home:r1";
    assert_eq!(
        commands.send(change(name, Some(host("x.example"))), &Corr::internal("test")).err(),
        Some(SendError::ReservedName)
    );
    assert_eq!(
        commands.send(delete(name), &Corr::internal("test")).err(),
        Some(SendError::ReservedName)
    );
    assert!(rx.try_recv().is_err(), "nothing reached the daemon");
}

/// The rules Snitchwatch ships are never sent: an allow swapped for a deny,
/// a temporary duration or a delete would all break list downloads.
#[tokio::test]
async fn a_packaged_rule_name_is_refused_at_send_whatever_the_command() {
    let (commands, _rules) = fixture();
    let (_stream, mut rx) = current_stream(&commands);
    for name in [
        crate::rule_name::PACKAGED_FETCH_RULE_NAME,
        "000-snitchwatch-other",
    ] {
        assert_eq!(
            commands.send(change(name, Some(host("x.example"))), &Corr::internal("test")).err(),
            Some(SendError::ReservedName),
            "{name}"
        );
        assert_eq!(
            commands.send(delete(name), &Corr::internal("test")).err(),
            Some(SendError::ReservedName),
            "{name}"
        );
    }
    assert!(rx.try_recv().is_err(), "nothing reached the daemon");
}

#[tokio::test]
async fn an_internal_blocklist_command_is_sent_and_its_ok_reaches_the_rules_cache() {
    let state = tempfile::tempdir().unwrap();
    let dir = ListDir::open(&state.path().canonicalize().unwrap()).unwrap();
    let (commands, rules) = fixture();
    rules.stage(None, Vec::new());
    let (stream, mut rx) = current_stream(&commands);
    let list = IdComponent::from_id("ads-0123456789abcdef");
    // Review L1: nothing is sent before the sink pins its list root.
    assert_eq!(
        commands
            .send_blocklist(BlocklistCommand::install(&list, ListKind::Domains, &dir), &Corr::internal("test"))
            .err(),
        Some(SendError::RefusedOperator)
    );
    commands.pin_blocklist_root(dir.root()).unwrap();
    assert!(
        commands
            .pin_blocklist_root(Path::new("/elsewhere/blocklists"))
            .is_err(),
        "the root is pinned once"
    );

    let pending = commands
        .send_blocklist(BlocklistCommand::install(&list, ListKind::Domains, &dir), &Corr::internal("test"))
        .unwrap();
    let sent = rx.try_recv().unwrap();
    assert_eq!(sent.r#type, Action::ChangeRule as i32);
    let op = sent.rules[0].operator.clone().unwrap();
    assert_eq!(
        (op.r#type.as_str(), op.operand.as_str()),
        ("lists", "lists.domains")
    );
    assert_eq!(
        op.data,
        dir.kind_dir(&list, ListKind::Domains).to_str().unwrap()
    );
    commands.on_reply(
        stream.id(),
        &NotificationReply {
            id: sent.id,
            code: NotificationReplyCode::Ok as i32,
            data: String::new(),
        },
    );
    pending.wait(Duration::from_secs(5)).await.unwrap();
    match rules.cache().lock().unwrap().rules() {
        Some(cached) => {
            assert!(cached.contains_key("z00-blocklist:ads-0123456789abcdef:domains"))
        }
        None => panic!("cache Unknown"),
    }

    let delete = BlocklistCommand::delete("z00-blocklist:ads-0123456789abcdef:domains").unwrap();
    assert!(commands.send_blocklist(delete, &Corr::internal("test")).is_ok());
    assert_eq!(rx.try_recv().unwrap().r#type, Action::DeleteRule as i32);
}

/// Issue #73: a bridge with no state directory (or an unreadable store) has no
/// list root to pin, but must still be able to delete the blocklist rules it
/// once made. A delete names no path, so it needs no root; an install does.
#[tokio::test]
async fn a_blocklist_delete_needs_no_pinned_root_but_an_install_does() {
    let state = tempfile::tempdir().unwrap();
    let dir = ListDir::open(&state.path().canonicalize().unwrap()).unwrap();
    let (commands, rules) = fixture();
    rules.stage(None, Vec::new());
    let (_stream, mut rx) = current_stream(&commands);
    let list = IdComponent::from_id("ads-0123456789abcdef");

    assert_eq!(
        commands
            .send_blocklist(BlocklistCommand::install(&list, ListKind::Domains, &dir), &Corr::internal("test"))
            .err(),
        Some(SendError::RefusedOperator),
        "no root pinned"
    );
    assert!(rx.try_recv().is_err());

    let delete = BlocklistCommand::delete("z00-blocklist:ads-0123456789abcdef:domains").unwrap();
    assert!(commands.send_blocklist(delete, &Corr::internal("test")).is_ok());
    let sent = rx.try_recv().unwrap();
    assert_eq!(sent.r#type, Action::DeleteRule as i32);
    assert_eq!(
        sent.rules[0].name,
        "z00-blocklist:ads-0123456789abcdef:domains"
    );
}

/// Curated default rules (`snitchwatch-default-`) are Snitchwatch's own:
/// no GUI command and no import may add, change or delete one (P2.7 review).
#[tokio::test]
async fn a_curated_default_name_is_refused_at_send() {
    let (commands, _rules) = fixture();
    let (_stream, mut rx) = current_stream(&commands);
    for notification in [
        change("snitchwatch-default-steam", Some(host("steam.example"))),
        delete("snitchwatch-default-steam"),
    ] {
        assert_eq!(
            commands.send(notification, &Corr::internal("test")).err(),
            Some(SendError::ReservedName)
        );
    }
    assert!(rx.try_recv().is_err(), "nothing reached the daemon");
}

/// Profile rules have their own send path (issue #46 Part 2), and it checks
/// what it sends: a rule the profile policy refuses never leaves.
#[tokio::test]
async fn send_profile_checks_what_it_sends() {
    use crate::daemon_commands::ProfileCommand;
    use crate::profiles::materializer::materialize_rule;
    use crate::profiles::store::ProfileRule;
    let (commands, _rules) = fixture();
    let (_stream, mut rx) = current_stream(&commands);
    let rule = materialize_rule(
        "home",
        &ProfileRule {
            id: "r1".into(),
            action: "deny".into(),
            operand: "dest.host".into(),
            data: "x.example".into(),
            operator: None,
        },
    )
    .unwrap();
    let decides_first = snitchwatch_proto::protocol::Rule {
        precedence: true,
        ..rule.clone()
    };
    assert_eq!(
        commands
            .send_profile(ProfileCommand::install(decides_first), &Corr::internal("test"))
            .err(),
        Some(SendError::RefusedOperator)
    );
    assert!(rx.try_recv().is_err(), "a refused rule reached the daemon");
    assert!(commands.send_profile(ProfileCommand::install(rule), &Corr::internal("test")).is_ok());
    assert!(rx.try_recv().is_ok());
}
