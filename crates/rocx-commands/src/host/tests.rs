use std::time::Duration;

use rocx_contracts::CommandId;
use serde_json::json;

use crate::commands::CommandRequest;
use crate::error::CommandError;
use crate::limits::MAX_DRAIN_PER_TICK;
use crate::session::{EditorSession, SessionConfig};

use super::{DocumentHost, HeadlessDocumentHost, HostClient, QueuedDocumentHost};

#[test]
fn host_client_is_send_and_sync() {
    fn assert_send_sync<T: Send + Sync + Clone>() {}
    assert_send_sync::<HostClient>();
}

#[test]
fn headless_document_host_executes_synchronously() {
    let session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    let mut host = HeadlessDocumentHost::new(session);
    let insert_cmd = CommandId::new("edit.insertText").unwrap();
    assert!(host.can_execute(&insert_cmd).unwrap().enabled);
    let outcome = host
        .execute(CommandRequest::new(
            insert_cmd,
            json!({ "text": "Sync ok" }),
        ))
        .unwrap();
    assert_eq!(outcome.snapshot.word_count, 2);
    assert_eq!(host.snapshot().word_count, 2);
    assert_eq!(host.session().snapshot().word_count, 2);
}

#[test]
fn queued_document_host_executes_from_worker_thread_into_session() {
    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    let (client, mut inbox) = QueuedDocumentHost::pair(8);

    let worker_client = client.clone();
    let handle = std::thread::spawn(move || {
        let cmd = CommandId::new("edit.insertText").unwrap();
        let out = worker_client
            .send_command(CommandRequest::new(cmd, json!({ "text": "Hello host" })))?;
        let can = worker_client.can_execute(&CommandId::new("text.bold").unwrap())?;
        let snap = worker_client.snapshot()?;
        Ok::<_, CommandError>((out, can, snap))
    });

    let mut drained = 0usize;
    for _ in 0..100 {
        drained += inbox.drain_on_main_thread(&mut session);
        if drained >= 3 {
            break;
        }
        std::thread::sleep(Duration::from_millis(2));
    }

    let (outcome, can_bold, snap) = handle.join().unwrap().expect("worker replies");
    assert!(outcome.changed);
    assert_eq!(outcome.snapshot.word_count, 2);
    assert!(can_bold.enabled);
    assert_eq!(snap.word_count, 2);
    assert_eq!(session.snapshot().word_count, 2);
}

#[test]
fn queued_host_enforces_tick_cap_timeout_and_closed_inbox() {
    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    let (client, mut inbox) = QueuedDocumentHost::with_timeout(128, Duration::from_millis(40));

    // Queue MAX_DRAIN_PER_TICK + 5 requests across worker threads and verify bounded tick drain.
    let total = MAX_DRAIN_PER_TICK + 5;
    let mut handles = Vec::with_capacity(total);
    for _ in 0..total {
        let c = client.clone();
        handles.push(std::thread::spawn(move || {
            c.can_execute(&CommandId::new("doc.wordCount").unwrap())
        }));
    }

    // Wait briefly for worker threads to enqueue into bounded channel.
    let mut first_tick = 0usize;
    for _ in 0..50 {
        first_tick = inbox.drain_on_main_thread(&mut session);
        if first_tick > 0 {
            break;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    assert!(first_tick <= MAX_DRAIN_PER_TICK);

    let mut total_drained = first_tick;
    for _ in 0..100 {
        if total_drained >= total {
            break;
        }
        total_drained += inbox.drain_on_main_thread(&mut session);
        std::thread::sleep(Duration::from_millis(2));
    }
    assert_eq!(total_drained, total);
    for h in handles {
        assert!(h.join().unwrap().unwrap().enabled);
    }

    // Unpumped inbox times out cleanly without hanging.
    let timeout_err = client
        .snapshot()
        .expect_err("unpumped inbox must time out cleanly");
    assert!(matches!(timeout_err, CommandError::InternalError(_)));

    // Dropped inbox fails immediately with channel-closed error.
    drop(inbox);
    let closed_err = client
        .send_command(CommandRequest::new(
            CommandId::new("doc.wordCount").unwrap(),
            json!({}),
        ))
        .expect_err("dropped inbox must fail cleanly");
    assert!(matches!(closed_err, CommandError::InternalError(_)));
}
