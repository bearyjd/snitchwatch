use super::*;
use crate::profiles::audit::AuditStore;
use crate::profiles::audit_writer::{build, system_clock};
use crate::ws_messages::ReplyTo;
use tokio::sync::mpsc;

fn read(request_id: &str, reply: &ReplyTo) -> ClientMessage {
    ClientMessage::ProfileAudit {
        request_id: request_id.into(),
        before_seq: None,
        limit: 50,
        reply: Some(reply.clone()),
    }
}

fn clear(request_id: &str, uid: u32, reply: &ReplyTo) -> ClientMessage {
    ClientMessage::ProfileAuditClear {
        request_id: request_id.into(),
        sender_uid: Some(uid),
        reply: Some(reply.clone()),
    }
}

#[tokio::test(start_paused = true)]
async fn audit_timeout_and_connection_limit() {
    let (handle, _writer, _receivers) = build(AuditStore::in_memory(), system_clock());
    let router = ProfileAuditRouter::new(handle);
    let corr = Corr::internal("test");
    let (tx, mut answers) = mpsc::channel(8);
    let reply = ReplyTo::new(tx);
    for n in 0..4 {
        assert!(router
            .try_route(read(&format!("pa-{n}"), &reply), &corr)
            .is_none());
    }
    router.try_route(read("over-limit", &reply), &corr);
    assert!(matches!(
        answers.try_recv().unwrap(),
        ServerMessage::ProfileAudit { request_id, outcome: Outcome::Busy }
            if request_id == "over-limit"
    ));
    assert!(router
        .try_route(ClientMessage::RequestSnapshot, &corr)
        .is_some());
    for _ in 0..4 {
        assert!(matches!(
            answers.recv().await.unwrap(),
            ServerMessage::ProfileAudit {
                outcome: Outcome::Unavailable,
                ..
            }
        ));
    }
    router.try_route(read("after-timeout", &reply), &corr);
    assert!(matches!(
        answers.recv().await.unwrap(),
        ServerMessage::ProfileAudit { request_id, outcome: Outcome::Unavailable }
            if request_id == "after-timeout"
    ));
}

#[tokio::test(start_paused = true)]
async fn audit_uid_limit_spans_connections_and_requires_a_reply_slot() {
    let (handle, _writer, _receivers) = build(AuditStore::in_memory(), system_clock());
    let router = ProfileAuditRouter::new(handle);
    let corr = Corr::internal("test");
    let (tx, mut first) = mpsc::channel(1);
    let reply = ReplyTo::new(tx);
    router.try_route(clear("first", 10, &reply), &corr);
    // No reply slot exists, so this clear must not acquire UID 20's slot.
    router.try_route(clear("no-room", 20, &reply), &corr);
    let (tx, mut second) = mpsc::channel(3);
    let other = ReplyTo::new(tx);
    router.try_route(clear("same-uid", 10, &other), &corr);
    router.try_route(clear("different-uid", 20, &other), &corr);
    assert!(matches!(
        second.try_recv().unwrap(),
        ServerMessage::ProfileAudit { request_id, outcome: Outcome::Busy }
            if request_id == "same-uid"
    ));
    assert!(matches!(
        first.recv().await.unwrap(),
        ServerMessage::ProfileAudit { request_id, outcome: Outcome::Unavailable }
            if request_id == "first"
    ));
    assert!(matches!(
        second.recv().await.unwrap(),
        ServerMessage::ProfileAudit { request_id, outcome: Outcome::Unavailable }
            if request_id == "different-uid"
    ));
}

#[tokio::test(start_paused = true)]
async fn audit_timeout_keeps_the_uid_slot_until_the_writer_finishes() {
    let (handle, writer, receivers) = build(AuditStore::in_memory(), system_clock());
    let router = ProfileAuditRouter::new(handle);
    let corr = Corr::internal("test");
    let (tx, mut answers) = mpsc::channel(4);
    let reply = ReplyTo::new(tx);

    router.try_route(clear("first", 10, &reply), &corr);
    assert!(matches!(
        answers.recv().await.unwrap(),
        ServerMessage::ProfileAudit { request_id, outcome: Outcome::Unavailable }
            if request_id == "first"
    ));
    let slots: Vec<_> = (0..4)
        .map(|_| reply.try_profile_audit_slot().unwrap())
        .collect();
    assert!(reply.try_profile_audit_slot().is_none());
    drop(slots);
    router.try_route(clear("still-queued", 10, &reply), &corr);
    assert!(matches!(
        answers.try_recv().unwrap(),
        ServerMessage::ProfileAudit { request_id, outcome: Outcome::Busy }
            if request_id == "still-queued"
    ));

    let writer = tokio::spawn(writer.run(receivers));
    tokio::time::timeout(Duration::from_secs(1), async {
        while router.mutating_uids.lock().unwrap().contains(&Some(10)) {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    })
    .await
    .expect("the writer completed the first clear");
    router.try_route(clear("after-writer", 10, &reply), &corr);
    assert!(matches!(
        answers.recv().await.unwrap(),
        ServerMessage::ProfileAudit { request_id, outcome: Outcome::Cleared { .. } }
            if request_id == "after-writer"
    ));
    writer.abort();
}
