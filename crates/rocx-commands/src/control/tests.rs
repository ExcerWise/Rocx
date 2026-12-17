use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use rocx_contracts::{CommandId, ControlErrorCode, ResourceLimits};
use serde_json::json;

use crate::commands::CommandRequest;
use crate::host::QueuedDocumentHost;
use crate::limits::{MAX_CONTROL_CONNECTIONS, MAX_SEEN_REQUEST_IDS};
use crate::session::{EditorSession, SessionConfig};

use super::{ControlClient, ControlServer, ControlServerConfig, SeenRequestIds};

static TEMP_SEQ: AtomicU64 = AtomicU64::new(1);

struct TempDirGuard(PathBuf);

impl TempDirGuard {
    fn new(prefix: &str) -> Self {
        let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "rust_docx_ctrl_{prefix}_{}_{}",
            std::process::id(),
            seq
        ));
        std::fs::create_dir_all(&dir).expect("create temp dir");
        Self(dir)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn spawn_session_pump(
    mut inbox: crate::host::HostInbox,
) -> (Arc<AtomicBool>, std::thread::JoinHandle<()>) {
    let running = Arc::new(AtomicBool::new(true));
    let running_pump = Arc::clone(&running);
    let handle = std::thread::spawn(move || {
        let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
        while running_pump.load(Ordering::Acquire) {
            if inbox.drain_on_main_thread(&mut session) == 0 {
                thread_sleep_short();
            }
        }
    });
    (running, handle)
}

fn thread_sleep_short() {
    std::thread::sleep(Duration::from_millis(2));
}

#[test]
fn control_server_enforces_127_0_0_1_auth_timeout_1mib_cap_and_non_replayed_mutations() {
    let profile = TempDirGuard::new("main");
    let (client, inbox) = QueuedDocumentHost::pair(16);

    // Non-loopback host and out-of-range limits rejected cleanly.
    for bad_host in ["0.0.0.0", "::1", "127.0.0.2", "192.168.1.5"] {
        let bad_cfg = ControlServerConfig {
            bind_host: bad_host.to_owned(),
            profile_dir: profile.path().to_path_buf(),
            ..ControlServerConfig::default()
        };
        assert!(
            ControlServer::start_with_client(bad_cfg, client.clone()).is_err(),
            "must reject bind_host `{bad_host}`"
        );
    }
    assert!(
        ControlServer::start_with_client(
            ControlServerConfig {
                max_line_bytes: ResourceLimits::DEFAULT.max_control_line_bytes + 1,
                profile_dir: profile.path().to_path_buf(),
                ..ControlServerConfig::default()
            },
            client.clone()
        )
        .is_err()
    );
    assert!(
        ControlServer::start_with_client(
            ControlServerConfig {
                max_connections: MAX_CONTROL_CONNECTIONS + 1,
                profile_dir: profile.path().to_path_buf(),
                ..ControlServerConfig::default()
            },
            client.clone()
        )
        .is_err()
    );

    let (running, pump_handle) = spawn_session_pump(inbox);

    let cfg = ControlServerConfig {
        bind_host: "127.0.0.1".to_owned(),
        bind_port: 0,
        profile_dir: profile.path().to_path_buf(),
        instance_id: "win-main".to_owned(),
        auth_timeout: Duration::from_millis(120),
        max_line_bytes: ResourceLimits::DEFAULT.max_control_line_bytes,
        max_connections: 8,
    };
    let key_path;
    {
        let server = ControlServer::start_with_client(cfg, client).expect("start server");
        key_path = server.key_path().to_path_buf();
        assert!(key_path.exists());
        let addr = server.local_addr();
        assert!(addr.ip().is_loopback());

        // Wrong key and unauthenticated command execution rejected with Unauthorized.
        let wrong_err = ControlClient::connect_with_key(addr, &"0".repeat(64))
            .expect_err("wrong key must fail");
        assert_eq!(
            wrong_err.control_error_code(),
            ControlErrorCode::Unauthorized
        );

        let mut unauthed = ControlClient::connect_unauthenticated(addr).expect("unauth connect");
        let unauth_exec = unauthed
            .execute(CommandRequest::new(
                CommandId::new("doc.wordCount").unwrap(),
                json!({}),
            ))
            .expect_err("unauthenticated execute must fail");
        assert_eq!(
            unauth_exec.control_error_code(),
            ControlErrorCode::Unauthorized
        );

        // Idle unauthenticated client closed after auth_timeout.
        let mut idle_client = ControlClient::connect_unauthenticated(addr).expect("raw connect");
        std::thread::sleep(Duration::from_millis(200));
        let idle_res = idle_client.raw_line(r#"{"op":"snapshot"}"#);
        assert!(
            idle_res.is_err()
                || idle_res
                    .as_ref()
                    .is_ok_and(|r| r.code == Some(ControlErrorCode::Unauthorized))
        );

        // Valid profile key authenticates and executes doc.wordCount / can_execute / snapshot / edit.insertText.
        let mut authed = ControlClient::connect_from_profile(addr, profile.path(), "win-main")
            .expect("profile auth");
        assert!(
            authed
                .can_execute(&CommandId::new("edit.insertText").unwrap())
                .unwrap()
                .enabled
        );
        assert_eq!(authed.snapshot().unwrap().word_count, 0);

        let wc_req = CommandRequest::new(CommandId::new("doc.wordCount").unwrap(), json!({}))
            .with_request_id("read-only-1");
        assert_eq!(authed.execute(wc_req.clone()).unwrap().data["words"], 0);
        // Read-only idempotent query may repeat the same request_id cleanly.
        assert_eq!(authed.execute(wc_req).unwrap().data["words"], 0);

        // Duplicate mutating request_id is rejected without double-applying edits.
        let ins_req = CommandRequest::new(
            CommandId::new("edit.insertText").unwrap(),
            json!({ "text": "One " }),
        )
        .with_request_id("req-ins-1");
        let first = authed.execute(ins_req.clone()).expect("first mutation");
        assert_eq!(first.snapshot.word_count, 1);

        let replay_err = authed
            .execute(ins_req)
            .expect_err("duplicate request_id must be rejected");
        assert_eq!(replay_err.control_error_code(), ControlErrorCode::Rejected);

        let wc_after = authed
            .execute(CommandRequest::new(
                CommandId::new("doc.wordCount").unwrap(),
                json!({}),
            ))
            .expect("wordCount after replay check");
        assert_eq!(wc_after.data["words"], 1);

        // > 1 MiB line rejected with PayloadTooLarge before unbounded allocation.
        let oversized = "x".repeat(ResourceLimits::DEFAULT.max_control_line_bytes + 64);
        let big_resp = authed
            .raw_line(&oversized)
            .expect("server returns PayloadTooLarge JSON frame");
        assert!(!big_resp.ok);
        assert_eq!(big_resp.code, Some(ControlErrorCode::PayloadTooLarge));
    }

    assert!(
        !key_path.exists(),
        "control-key file must be removed on Drop"
    );
    running.store(false, Ordering::Release);
    pump_handle.join().unwrap();
}

#[test]
fn control_server_bounds_connections_and_stops_promptly_with_idle_clients() {
    let profile = TempDirGuard::new("conn_limit");
    let (client, inbox) = QueuedDocumentHost::pair(16);
    let (running, pump_handle) = spawn_session_pump(inbox);

    let cfg = ControlServerConfig {
        bind_host: "localhost".to_owned(),
        bind_port: 0,
        profile_dir: profile.path().to_path_buf(),
        instance_id: "conn-cap".to_owned(),
        auth_timeout: Duration::from_secs(30),
        max_line_bytes: 4096,
        max_connections: 2,
    };
    let mut server = ControlServer::start_with_client(cfg, client).expect("start server");
    let addr = server.local_addr();
    let key_path = server.key_path().to_path_buf();

    let mut c1 = ControlClient::connect_from_profile(addr, profile.path(), "conn-cap").expect("c1");
    let c2 = ControlClient::connect_from_profile(addr, profile.path(), "conn-cap").expect("c2");

    // Verify c1 and c2 hold both slots, so c3 is rejected cleanly.
    assert_eq!(c1.snapshot().unwrap().word_count, 0);
    let mut c3 = ControlClient::connect_unauthenticated(addr).expect("c3 tcp connect");
    let sat_resp = c3.raw_line(r#"{"op":"snapshot"}"#);
    assert!(
        sat_resp.is_err()
            || sat_resp.is_ok_and(|r| !r.ok && r.code == Some(ControlErrorCode::Rejected))
    );
    drop(c3);

    // Dropping c2 frees a slot via RAII ConnectionSlotGuard so a fresh connection succeeds.
    drop(c2);
    let mut c4 = None;
    for _ in 0..25 {
        if let Ok(cli) = ControlClient::connect_from_profile(addr, profile.path(), "conn-cap") {
            c4 = Some(cli);
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    let mut c4 = c4.expect("slot released after c2 drop");
    assert_eq!(c4.snapshot().unwrap().word_count, 0);

    // stop() joins even with long-auth-timeout idle authenticated clients in < 250ms.
    let stop_start = Instant::now();
    server.stop();
    assert!(
        stop_start.elapsed() < Duration::from_millis(250),
        "stop() took too long: {:?}",
        stop_start.elapsed()
    );
    assert!(!key_path.exists());
    drop(c1);
    drop(c4);

    running.store(false, Ordering::Release);
    pump_handle.join().unwrap();
}

#[test]
fn concurrent_connections_and_atomic_replay_rejection_work_cleanly() {
    let profile = TempDirGuard::new("concurrent_replay");
    let (client, inbox) = QueuedDocumentHost::pair(32);
    let (running, pump_handle) = spawn_session_pump(inbox);

    let cfg = ControlServerConfig {
        bind_host: "127.0.0.1".to_owned(),
        bind_port: 0,
        profile_dir: profile.path().to_path_buf(),
        instance_id: "conc".to_owned(),
        auth_timeout: Duration::from_secs(5),
        max_line_bytes: ResourceLimits::DEFAULT.max_control_line_bytes,
        max_connections: 6,
    };
    let mut server = ControlServer::start_with_client(cfg, client).expect("start server");
    let addr = server.local_addr();

    let barrier = Arc::new(std::sync::Barrier::new(4));
    let mut handles = Vec::new();
    for _ in 0..4 {
        let p_dir = profile.path().to_path_buf();
        let b = Arc::clone(&barrier);
        handles.push(std::thread::spawn(move || {
            let mut cli = ControlClient::connect_from_profile(addr, &p_dir, "conc").unwrap();
            b.wait();
            cli.execute(
                CommandRequest::new(
                    CommandId::new("edit.insertText").unwrap(),
                    json!({ "text": "OnlyOnce " }),
                )
                .with_request_id("shared-race-id"),
            )
        }));
    }

    let mut ok_count = 0usize;
    let mut rejected_count = 0usize;
    for h in handles {
        match h.join().unwrap() {
            Ok(_) => ok_count += 1,
            Err(err) => {
                assert_eq!(err.control_error_code(), ControlErrorCode::Rejected);
                rejected_count += 1;
            }
        }
    }
    assert_eq!(ok_count, 1);
    assert_eq!(rejected_count, 3);

    let mut reader = ControlClient::connect_from_profile(addr, profile.path(), "conc").unwrap();
    let wc = reader
        .execute(CommandRequest::new(
            CommandId::new("doc.wordCount").unwrap(),
            json!({}),
        ))
        .unwrap();
    assert_eq!(wc.data["words"], 1);

    // Spare slot holds an idle unauthenticated client; stop() still completes in < 250ms.
    let unauth_idle =
        ControlClient::connect_unauthenticated(addr).expect("idle unauthenticated client");
    let stop_start = Instant::now();
    server.stop();
    assert!(
        stop_start.elapsed() < Duration::from_millis(250),
        "stop() with idle unauth client took too long: {:?}",
        stop_start.elapsed()
    );
    drop(unauth_idle);
    drop(reader);
    running.store(false, Ordering::Release);
    pump_handle.join().unwrap();
}

#[test]
fn seen_request_ids_evicts_oldest_at_max_cap() {
    let mut seen = SeenRequestIds::new(MAX_SEEN_REQUEST_IDS);
    for i in 0..MAX_SEEN_REQUEST_IDS {
        assert!(seen.check_and_insert(format!("id-{i}")));
    }
    assert!(!seen.check_and_insert("id-0".to_owned()));
    assert!(seen.check_and_insert("id-new".to_owned()));
    // id-0 was evicted when id-new entered at capacity.
    assert!(seen.check_and_insert("id-0".to_owned()));
}

#[test]
fn control_server_blocks_trickle_slowloris_pipelined_oversize_and_invalid_prequeue_params() {
    use std::io::{Read as _, Write as _};
    use std::net::TcpStream;

    let profile = TempDirGuard::new("edge_framing");
    let (client, inbox) = QueuedDocumentHost::pair(16);
    let (running, pump_handle) = spawn_session_pump(inbox);

    let cfg = ControlServerConfig {
        bind_host: "127.0.0.1".to_owned(),
        bind_port: 0,
        profile_dir: profile.path().to_path_buf(),
        instance_id: "edge".to_owned(),
        auth_timeout: Duration::from_millis(120),
        max_line_bytes: 512,
        max_connections: 6,
    };
    let mut server = ControlServer::start_with_client(cfg, client).expect("start server");
    let addr = server.local_addr();

    // 1) Trickle/slowloris 1-byte sends still hit the cumulative auth_timeout deadline.
    let mut trickle = TcpStream::connect(addr).expect("connect trickle");
    trickle
        .set_read_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    for chunk in [b"{".as_slice(), b"\"op\":", b"\"auth\""] {
        trickle.write_all(chunk).unwrap();
        trickle.flush().unwrap();
        std::thread::sleep(Duration::from_millis(45));
    }
    let mut trickle_out = Vec::new();
    let _ = trickle.read_to_end(&mut trickle_out);
    let trickle_str = String::from_utf8_lossy(&trickle_out);
    assert!(
        trickle_str.contains("Unauthorized"),
        "trickle unauthenticated client must hit Unauthorized timeout, got `{trickle_str}`"
    );

    // 2) Pipelined second frame after an oversized line is never executed, and socket closes.
    let key_hex = rocx_control_key::read_control_key(profile.path(), "edge").unwrap();
    let mut raw_pipe = TcpStream::connect(addr).expect("connect pipe");
    raw_pipe
        .set_read_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    let auth_frame = format!(r#"{{"op":"auth","key":"{key_hex}"}}"#);
    raw_pipe.write_all(auth_frame.as_bytes()).unwrap();
    raw_pipe.write_all(b"\n").unwrap();
    raw_pipe.flush().unwrap();
    let mut auth_buf = [0u8; 256];
    let n = raw_pipe.read(&mut auth_buf).unwrap();
    assert!(String::from_utf8_lossy(&auth_buf[..n]).contains(r#""ok":true"#));

    let mut pipelined = "x".repeat(600);
    pipelined.push('\n');
    pipelined.push_str(r#"{"op":"execute","command":"edit.insertText","params":{"text":"PWNED"}}"#);
    pipelined.push('\n');
    raw_pipe.write_all(pipelined.as_bytes()).unwrap();
    raw_pipe.flush().unwrap();
    let mut pipe_resp = Vec::new();
    let _ = raw_pipe.read_to_end(&mut pipe_resp);
    let pipe_str = String::from_utf8_lossy(&pipe_resp);
    assert!(
        pipe_str.contains("PayloadTooLarge"),
        "expected PayloadTooLarge, got `{pipe_str}`"
    );
    assert!(!pipe_str.contains("PWNED"));

    // 3) ControlClient closes itself cleanly after PayloadTooLarge / server response overflow.
    let mut verify_client =
        ControlClient::connect_from_profile(addr, profile.path(), "edge").unwrap();
    assert_eq!(verify_client.snapshot().unwrap().word_count, 0);

    let big_req = "y".repeat(600);
    let big_resp = verify_client.raw_line(&big_req).unwrap();
    assert_eq!(big_resp.code, Some(ControlErrorCode::PayloadTooLarge));
    assert!(
        verify_client.snapshot().is_err(),
        "client must refuse reuse after PayloadTooLarge closed the connection"
    );

    // 4) Malformed params (non-object or depth > 32) reject before recording request_id,
    // and read-only `doc.find` allows repeated request_id cleanly.
    let mut cli = ControlClient::connect_from_profile(addr, profile.path(), "edge").unwrap();
    let bad_shape = cli
            .raw_line(r#"{"op":"execute","command":"edit.insertText","params":[1,2,3],"request_id":"reuse-after-bad"}"#)
            .unwrap();
    assert_eq!(bad_shape.code, Some(ControlErrorCode::BadRequest));

    let mut deep = json!(1);
    for _ in 0..=crate::limits::MAX_COMMAND_PARAMS_DEPTH {
        deep = json!({ "n": deep });
    }
    let deep_err = cli
        .execute(
            CommandRequest::new(CommandId::new("edit.insertText").unwrap(), deep)
                .with_request_id("reuse-after-bad"),
        )
        .expect_err("deep params must fail pre-queue");
    assert_eq!(deep_err.control_error_code(), ControlErrorCode::BadRequest);

    let ok_after_bad = cli
        .execute(
            CommandRequest::new(
                CommandId::new("edit.insertText").unwrap(),
                json!({ "text": "Alpha" }),
            )
            .with_request_id("reuse-after-bad"),
        )
        .expect("request_id must still be unused after pre-queue BadRequest");
    assert_eq!(ok_after_bad.snapshot.word_count, 1);

    let find_req = CommandRequest::new(
        CommandId::new("doc.find").unwrap(),
        json!({ "query": "Alpha", "selectMatch": false }),
    )
    .with_request_id("find-idempotent-1");
    assert_eq!(
        cli.execute(find_req.clone()).unwrap().data["totalMatches"],
        1
    );
    assert_eq!(cli.execute(find_req).unwrap().data["totalMatches"], 1);

    drop(cli);
    server.stop();
    running.store(false, Ordering::Release);
    pump_handle.join().unwrap();
}

#[test]
fn control_server_routes_phase2_review_compare_and_version_commands_with_sandbox_and_idempotency() {
    use rocx_contracts::AuthorIdentity;
    use rocx_store::OoxmlPackage;
    use rocx_versioning::{VersionStore, VersionStoreConfig};

    let root = TempDirGuard::new("phase2_ctrl");
    let profile = root.path().join("profile");
    let read_dir = root.path().join("read");
    let write_dir = root.path().join("write");
    let outside_dir = root.path().join("outside");
    let versions_root = root.path().join("versions");
    std::fs::create_dir_all(&profile).unwrap();
    std::fs::create_dir_all(&read_dir).unwrap();
    std::fs::create_dir_all(&write_dir).unwrap();
    std::fs::create_dir_all(&outside_dir).unwrap();

    let orig_path = read_dir.join("orig.docx");
    let rev_path = read_dir.join("rev.docx");
    let outside_path = outside_dir.join("outside.docx");
    let blank_bytes = OoxmlPackage::new_blank().to_bytes().unwrap();
    std::fs::write(&orig_path, &blank_bytes).unwrap();
    std::fs::write(&rev_path, &blank_bytes).unwrap();
    std::fs::write(&outside_path, &blank_bytes).unwrap();

    let vstore = Arc::new(
        VersionStore::new(VersionStoreConfig::with_versions_root(&versions_root)).unwrap(),
    );
    let sandbox = crate::sandbox::PathSandbox::confined(vec![read_dir], vec![write_dir.clone()]);
    let (client, mut inbox) = QueuedDocumentHost::pair(32);
    let running = Arc::new(AtomicBool::new(true));
    let running_pump = Arc::clone(&running);
    let pump_handle = std::thread::spawn(move || {
        let mut session = EditorSession::new_blank(SessionConfig {
            sandbox,
            version_store: Some(vstore),
            author: AuthorIdentity::new("Alice", Some("A")).unwrap(),
            date_override: Some("2026-11-22T12:00:00Z".to_owned()),
            ..SessionConfig::default()
        })
        .unwrap();
        while running_pump.load(Ordering::Acquire) {
            if inbox.drain_on_main_thread(&mut session) == 0 {
                thread_sleep_short();
            }
        }
    });

    let cfg = ControlServerConfig {
        bind_host: "127.0.0.1".to_owned(),
        bind_port: 0,
        profile_dir: profile.clone(),
        instance_id: "phase2".to_owned(),
        auth_timeout: Duration::from_secs(5),
        max_line_bytes: ResourceLimits::DEFAULT.max_control_line_bytes,
        max_connections: 4,
    };
    let mut server = ControlServer::start_with_client(cfg, client).expect("start server");
    let mut cli =
        ControlClient::connect_from_profile(server.local_addr(), &profile, "phase2").unwrap();

    // Read-only Phase 2 & Phase 4 query commands are idempotent across identical request_id.
    for ro_cmd in [
        "review.listChanges",
        "comment.listThreads",
        "version.list",
        "headerFooter.state",
        "print.listPrinters",
        "print.planJob",
        "privacy.auditMetadata",
        "redact.listMarks",
    ] {
        let req = CommandRequest::new(CommandId::new(ro_cmd).unwrap(), json!({}))
            .with_request_id(format!("ro-{ro_cmd}"));
        cli.execute(req.clone()).expect("first read-only query");
        cli.execute(req).expect("replayed read-only query allowed");
    }
    let loss_req = CommandRequest::new(
        CommandId::new("file.inspectExportLoss").unwrap(),
        json!({ "format": "rtf" }),
    )
    .with_request_id("ro-file.inspectExportLoss");
    cli.execute(loss_req.clone())
        .expect("first export loss inspection");
    cli.execute(loss_req)
        .expect("replayed export loss inspection allowed");

    // Mutating comment.create rejects duplicate request_id without double-creating.
    let comment_req = CommandRequest::new(
        CommandId::new("comment.create").unwrap(),
        json!({ "text": "Control comment" }),
    )
    .with_request_id("mut-comment-1");
    let created = cli
        .execute(comment_req.clone())
        .expect("first comment.create");
    assert!(created.changed);
    let dup_comment = cli
        .execute(comment_req)
        .expect_err("duplicate comment.create request_id must fail");
    assert_eq!(dup_comment.control_error_code(), ControlErrorCode::Rejected);
    let threads = cli
        .execute(CommandRequest::new(
            CommandId::new("comment.listThreads").unwrap(),
            json!({}),
        ))
        .unwrap();
    assert_eq!(threads.data["threads"].as_array().unwrap().len(), 1);

    // compare.documents enforces PathSandbox and replay protection.
    let esc = cli
        .execute(
            CommandRequest::new(
                CommandId::new("compare.documents").unwrap(),
                json!({
                    "originalPath": outside_path.to_string_lossy(),
                    "revisedPath": rev_path.to_string_lossy(),
                }),
            )
            .with_request_id("cmp-esc-1"),
        )
        .expect_err("sandbox escape via control must fail");
    assert_eq!(esc.control_error_code(), ControlErrorCode::Rejected);

    let cmp_req = CommandRequest::new(
        CommandId::new("compare.documents").unwrap(),
        json!({
            "originalPath": orig_path.to_string_lossy(),
            "revisedPath": rev_path.to_string_lossy(),
            "outputPath": write_dir.join("out.docx").to_string_lossy(),
        }),
    )
    .with_request_id("cmp-ok-1");
    cli.execute(cmp_req.clone()).expect("first compare");
    let dup_cmp = cli
        .execute(cmp_req)
        .expect_err("duplicate compare request_id must fail");
    assert_eq!(dup_cmp.control_error_code(), ControlErrorCode::Rejected);

    // version.saveNamed + replay rejection.
    let ver_req = CommandRequest::new(
        CommandId::new("version.saveNamed").unwrap(),
        json!({ "label": "Control V1" }),
    )
    .with_request_id("ver-save-1");
    cli.execute(ver_req.clone()).expect("saveNamed");
    let dup_ver = cli
        .execute(ver_req)
        .expect_err("duplicate version.saveNamed request_id must fail");
    assert_eq!(dup_ver.control_error_code(), ControlErrorCode::Rejected);
    let vlist = cli
        .execute(CommandRequest::new(
            CommandId::new("version.list").unwrap(),
            json!({}),
        ))
        .unwrap();
    assert_eq!(vlist.data["versions"].as_array().unwrap().len(), 1);

    drop(cli);
    server.stop();
    running.store(false, Ordering::Release);
    pump_handle.join().unwrap();
}
