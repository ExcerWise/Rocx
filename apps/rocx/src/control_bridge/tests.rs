use std::time::{SystemTime, UNIX_EPOCH};

use rocx_commands::{
    CommandError, CommandRequest, ControlClient, EditorSession, PathSandbox, SessionConfig,
};
use rocx_contracts::CommandId;
use rocx_control_key::read_control_key;
use serde_json::json;

use super::{ControlBridge, resolve_control_instance_id};

#[test]
fn control_pump_drains_queued_requests_from_tcp_client_into_session_without_key_leak() {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("rocx-ctrl-{nanos}"));
    std::fs::create_dir_all(&dir).unwrap();

    let mut bridge = ControlBridge::start(dir.clone(), 0, "red-inst".to_owned()).unwrap();
    let hex_key = read_control_key(&dir, "red-inst").unwrap();
    assert!(!hex_key.is_empty());
    let badge = bridge.control_badge_text();
    let dbg = format!("{bridge:?}");
    assert!(!badge.contains(&hex_key), "badge must never leak secret");
    assert!(!dbg.contains(&hex_key), "Debug impl must never leak secret");
    assert!(badge.contains("127.0.0.1:"));
    assert!(badge.contains("red-inst"));

    let addr = bridge.local_addr();
    let key_dir = dir.clone();
    let client_handle = std::thread::spawn(move || {
        let mut client = ControlClient::connect_from_profile(addr, &key_dir, "red-inst").unwrap();
        let exec = client
            .execute(
                CommandRequest::new(
                    CommandId::new("edit.insertText").unwrap(),
                    json!({ "text": "Remote" }),
                )
                .with_request_id("req-1"),
            )
            .unwrap();
        let snap = client.snapshot().unwrap();
        (exec, snap)
    });

    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    let mut drained = 0usize;
    for _ in 0..80 {
        drained += bridge.drain_pending(&mut session);
        if drained >= 2 {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let (outcome, snap) = client_handle.join().unwrap();
    assert!(outcome.changed);
    assert_eq!(snap.word_count, 1);
    assert_eq!(session.snapshot().word_count, 1);

    let key_path = bridge.key_path().to_path_buf();
    assert!(key_path.exists());
    drop(bridge);
    assert!(!key_path.exists(), "Drop must remove control key file");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn control_pump_enforces_session_sandbox_over_tcp() {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("rocx-ctrl-sbx-{nanos}"));
    let allowed = dir.join("allowed");
    let outside = dir.join("outside");
    std::fs::create_dir_all(&allowed).unwrap();
    std::fs::create_dir_all(&outside).unwrap();
    let outside_file = outside.join("blocked.docx");
    std::fs::write(&outside_file, b"blocked").unwrap();

    let inst = resolve_control_instance_id(None).unwrap();
    let mut bridge = ControlBridge::start(dir.clone(), 0, inst.clone()).unwrap();
    let addr = bridge.local_addr();
    let key_dir = dir.clone();
    let inst_client = inst.clone();
    let target = outside_file.to_string_lossy().into_owned();

    let client_handle = std::thread::spawn(move || {
        let mut client = ControlClient::connect_from_profile(addr, &key_dir, &inst_client).unwrap();
        client.execute(
            CommandRequest::new(
                CommandId::new("file.open").unwrap(),
                json!({ "path": target }),
            )
            .with_request_id("sbx-1"),
        )
    });

    let mut session = EditorSession::new_blank(SessionConfig {
        sandbox: PathSandbox::confined(vec![allowed.clone()], vec![allowed]),
        ..SessionConfig::default()
    })
    .unwrap();
    for _ in 0..50 {
        if bridge.drain_pending(&mut session) > 0 {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }

    let err = client_handle.join().unwrap().unwrap_err();
    assert!(
        matches!(
            err,
            CommandError::SandboxViolation(_) | CommandError::Io(_) | CommandError::Rejected(_)
        ),
        "unexpected sandbox error shape: {err:?}"
    );

    drop(bridge);
    let _ = std::fs::remove_dir_all(&dir);
}
