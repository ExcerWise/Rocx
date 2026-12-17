use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

use rocx_commands::{
    CommandError, ControlServer, ControlServerConfig, EditorSession, HostInbox,
    MAX_COMMAND_PARAMS_DEPTH, MAX_REQUEST_ID_BYTES, PathSandbox, QueuedDocumentHost, SessionConfig,
};
use rocx_contracts::{CommandId, ControlErrorCode, EngineError};
use rocx_versioning::{VersionStore, VersionStoreConfig};
use serde_json::{Value, json};

use super::{
    MAX_SCRIPT_BYTES, MAX_SCRIPT_STEPS, SCRIPT_SCHEMA_VERSION, load_script_file, parse_script_json,
    run_script,
};
use crate::{
    ApiConfig, ApiError, ConnectOptions, DocxClient, ScriptFile, ScriptRunOptions, ScriptStep,
    ScriptStepStatus, TextQueryOptions,
};

static TEMP_SEQ: AtomicU64 = AtomicU64::new(1);

struct TempDirGuard(PathBuf);

impl TempDirGuard {
    fn new(prefix: &str) -> Self {
        let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "rust_docx_api_script_{prefix}_{}_{}",
            std::process::id(),
            seq
        ));
        let _ = std::fs::remove_dir_all(&dir);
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

fn spawn_pump(inbox: HostInbox) -> (Arc<AtomicBool>, std::thread::JoinHandle<()>) {
    spawn_pump_with_config(inbox, SessionConfig::default())
}

fn spawn_pump_with_config(
    mut inbox: HostInbox,
    config: SessionConfig,
) -> (Arc<AtomicBool>, std::thread::JoinHandle<()>) {
    let running = Arc::new(AtomicBool::new(true));
    let flag = Arc::clone(&running);
    let handle = std::thread::spawn(move || {
        let mut session = EditorSession::new_blank(config).expect("blank");
        while flag.load(Ordering::Acquire) {
            if inbox.drain_on_main_thread(&mut session) == 0 {
                std::thread::sleep(Duration::from_millis(2));
            }
        }
    });
    (running, handle)
}

#[cfg(windows)]
fn create_dir_link(target_dir: &Path, link_dir: &Path) {
    let output = std::process::Command::new("cmd")
        .args([
            "/C",
            "mklink",
            "/J",
            &link_dir.to_string_lossy(),
            &target_dir.to_string_lossy(),
        ])
        .output()
        .expect("invoke mklink /J");
    assert!(
        output.status.success(),
        "mklink /J failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[cfg(unix)]
fn create_dir_link(target_dir: &Path, link_dir: &Path) {
    std::os::unix::fs::symlink(target_dir, link_dir).expect("create symlink");
}

#[cfg(unix)]
fn create_file_symlink_if_supported(target_file: &Path, link_file: &Path) -> bool {
    std::os::unix::fs::symlink(target_file, link_file).is_ok()
}

#[cfg(windows)]
fn create_file_symlink_if_supported(target_file: &Path, link_file: &Path) -> bool {
    std::os::windows::fs::symlink_file(target_file, link_file).is_ok()
}

fn nested_json_object(depth: usize) -> Value {
    let mut current = Value::Null;
    for _ in 0..depth {
        let mut map = serde_json::Map::new();
        map.insert("n".to_owned(), current);
        current = Value::Object(map);
    }
    current
}

fn assert_parse_rejects_script_variants() {
    let wrong_version = json!({
        "version": SCRIPT_SCHEMA_VERSION + 1,
        "steps": [{ "command": "doc.wordCount" }]
    });
    assert!(matches!(
        parse_script_json(wrong_version.to_string().as_bytes()),
        Err(ApiError::Script(_))
    ));

    let empty_steps = json!({
        "version": SCRIPT_SCHEMA_VERSION,
        "steps": []
    });
    assert!(matches!(
        parse_script_json(empty_steps.to_string().as_bytes()),
        Err(ApiError::Script(_))
    ));

    let too_many_steps: Vec<Value> = (0..=MAX_SCRIPT_STEPS)
        .map(|_| json!({ "command": "doc.wordCount", "params": {} }))
        .collect();
    let over_steps = json!({
        "version": SCRIPT_SCHEMA_VERSION,
        "steps": too_many_steps
    });
    assert!(matches!(
        parse_script_json(over_steps.to_string().as_bytes()),
        Err(ApiError::Script(_))
    ));

    let oversized_bytes = vec![b' '; MAX_SCRIPT_BYTES + 1];
    assert!(matches!(
        parse_script_json(&oversized_bytes),
        Err(ApiError::Script(_))
    ));

    let max_depth_ok = json!({
        "version": SCRIPT_SCHEMA_VERSION,
        "steps": [{ "command": "doc.wordCount", "params": nested_json_object(MAX_COMMAND_PARAMS_DEPTH) }]
    });
    assert!(parse_script_json(max_depth_ok.to_string().as_bytes()).is_ok());

    let too_deep = json!({
        "version": SCRIPT_SCHEMA_VERSION,
        "steps": [{ "command": "doc.wordCount", "params": nested_json_object(MAX_COMMAND_PARAMS_DEPTH + 1) }]
    });
    assert!(matches!(
        parse_script_json(too_deep.to_string().as_bytes()),
        Err(ApiError::Script(_))
    ));

    let mut deep_array = Value::Null;
    for _ in 0..=MAX_COMMAND_PARAMS_DEPTH {
        deep_array = Value::Array(vec![deep_array]);
    }
    let too_deep_arr = json!({
        "version": SCRIPT_SCHEMA_VERSION,
        "steps": [{ "command": "doc.wordCount", "params": deep_array }]
    });
    assert!(matches!(
        parse_script_json(too_deep_arr.to_string().as_bytes()),
        Err(ApiError::Script(_))
    ));
}

fn assert_parse_rejects_ids_and_unknown_fields() {
    for bad_cmd in ["", "edit insert", "edit\ninsert", "edit\tbold"] {
        let payload = json!({
            "version": SCRIPT_SCHEMA_VERSION,
            "steps": [{ "command": bad_cmd }]
        });
        assert!(
            matches!(
                parse_script_json(payload.to_string().as_bytes()),
                Err(ApiError::Script(_))
            ),
            "expected invalid command `{bad_cmd:?}` to fail"
        );
    }

    let long_step_id = "x".repeat(MAX_REQUEST_ID_BYTES + 1);
    for bad_step_id in ["", "   ", "step\n1", "step\x00one", long_step_id.as_str()] {
        let payload = json!({
            "version": SCRIPT_SCHEMA_VERSION,
            "steps": [{ "id": bad_step_id, "command": "doc.wordCount" }]
        });
        assert!(
            matches!(
                parse_script_json(payload.to_string().as_bytes()),
                Err(ApiError::Script(_))
            ),
            "expected invalid step id `{bad_step_id:?}` to fail"
        );
    }

    let unknown_root = br#"{"version":1,"extra":true,"steps":[{"command":"doc.wordCount"}]}"#;
    assert!(matches!(
        parse_script_json(unknown_root),
        Err(ApiError::Script(_))
    ));

    let unknown_step = br#"{"version":1,"steps":[{"command":"doc.wordCount","bogus":1}]}"#;
    assert!(matches!(
        parse_script_json(unknown_step),
        Err(ApiError::Script(_))
    ));
}

#[test]
fn parse_and_load_script_enforce_version_size_step_depth_and_sandbox() {
    assert_parse_rejects_script_variants();
    assert_parse_rejects_ids_and_unknown_fields();

    let valid_json = br#"{
            "version": 1,
            "description": "Insert heading and count words",
            "steps": [
                { "id": "s1", "command": "edit.insertText", "params": { "text": "Hello" } },
                { "command": "doc.wordCount" }
            ]
        }"#;
    let parsed = parse_script_json(valid_json).expect("valid script must parse");
    assert_eq!(parsed.version, SCRIPT_SCHEMA_VERSION);
    assert_eq!(
        parsed.description.as_deref(),
        Some("Insert heading and count words")
    );
    assert_eq!(parsed.steps.len(), 2);
    assert_eq!(parsed.steps[0].id.as_deref(), Some("s1"));
    assert_eq!(parsed.steps[0].command.as_str(), "edit.insertText");
    assert_eq!(parsed.steps[1].id, None);
    assert_eq!(parsed.steps[1].params, Value::Null);

    let temp = TempDirGuard::new("load");
    let allowed_dir = temp.path().join("allowed");
    let outside_dir = temp.path().join("outside");
    std::fs::create_dir_all(&allowed_dir).expect("create allowed");
    std::fs::create_dir_all(&outside_dir).expect("create outside");

    let allowed_file = allowed_dir.join("valid.json");
    let outside_file = outside_dir.join("secret.json");
    let huge_file = allowed_dir.join("huge.json");
    std::fs::write(&allowed_file, valid_json).expect("write allowed script");
    std::fs::write(&outside_file, valid_json).expect("write outside script");
    std::fs::write(&huge_file, vec![b' '; MAX_SCRIPT_BYTES + 1]).expect("write huge script");

    let sandbox = PathSandbox::confined(vec![allowed_dir.clone()], vec![]);
    let loaded = load_script_file(&allowed_file, &sandbox).expect("load inside sandbox");
    assert_eq!(loaded, parsed);

    let outside_err = load_script_file(&outside_file, &sandbox).expect_err("reject outside path");
    assert!(matches!(
        outside_err,
        ApiError::Command(CommandError::SandboxViolation(_))
    ));

    let traversal = allowed_dir.join("..").join("outside").join("secret.json");
    let trav_err = load_script_file(&traversal, &sandbox).expect_err("reject traversal");
    assert!(matches!(
        trav_err,
        ApiError::Command(CommandError::SandboxViolation(_))
    ));

    let junc_dir = allowed_dir.join("junc");
    create_dir_link(&outside_dir, &junc_dir);
    let junc_err =
        load_script_file(&junc_dir.join("secret.json"), &sandbox).expect_err("reject junction");
    assert!(matches!(
        junc_err,
        ApiError::Command(CommandError::SandboxViolation(_))
    ));

    let symlink_file = allowed_dir.join("sym.json");
    if create_file_symlink_if_supported(&allowed_file, &symlink_file) {
        let sym_err = load_script_file(&symlink_file, &sandbox).expect_err("reject leaf symlink");
        assert!(matches!(
            sym_err,
            ApiError::Command(CommandError::SandboxViolation(_))
        ));
    }

    let huge_err = load_script_file(&huge_file, &sandbox).expect_err("reject >1MiB file");
    assert!(matches!(
        huge_err,
        ApiError::Command(CommandError::Engine(EngineError::ResourceLimitExceeded(_)))
    ));
}

fn verify_dry_run_allowed_script() {
    let mut client = DocxClient::new_blank(ApiConfig::default()).expect("blank");
    let rev_before = client.snapshot().expect("snap before").revision;

    let valid_script = parse_script_json(
        br#"{
                "version": 1,
                "steps": [
                    { "id": "ins", "command": "edit.insertText", "params": { "text": "Dry" } },
                    { "id": "wc", "command": "doc.wordCount", "params": {} }
                ]
            }"#,
    )
    .expect("parse valid");
    let ok_report = run_script(
        &mut client,
        &valid_script,
        &ScriptRunOptions {
            dry_run: true,
            ..ScriptRunOptions::default()
        },
    )
    .expect("dry run valid");
    assert!(ok_report.dry_run);
    assert_eq!(ok_report.total_steps, 2);
    assert_eq!(ok_report.executed, 0);
    assert_eq!(ok_report.succeeded, 2);
    assert_eq!(ok_report.failed, 0);
    assert_eq!(ok_report.skipped, 0);
    assert_eq!(ok_report.results[0].status, ScriptStepStatus::DryRunAllowed);
    assert_eq!(ok_report.results[1].status, ScriptStepStatus::DryRunAllowed);
    assert_eq!(client.snapshot().expect("snap after").revision, rev_before);
    assert_eq!(
        client
            .get_text(TextQueryOptions::default())
            .expect("text")
            .text,
        ""
    );
}

fn verify_dry_run_blocked_and_unknown() {
    let mut client = DocxClient::new_blank(ApiConfig::default()).expect("blank");
    client.set_track_changes(true).expect("enable tracking");
    let rev_before = client.snapshot().expect("snap before").revision;

    let mixed_script = parse_script_json(
        br#"{
                "version": 1,
                "steps": [
                    { "command": "edit.insertText", "params": { "text": "Dry" } },
                    { "command": "edit.insertPageBreak", "params": {} },
                    { "command": "doc.doesNotExist", "params": {} },
                    { "command": "doc.wordCount", "params": 42 }
                ]
            }"#,
    )
    .expect("parse mixed");
    let stop_report = run_script(
        &mut client,
        &mixed_script,
        &ScriptRunOptions {
            stop_on_error: true,
            dry_run: true,
            ..ScriptRunOptions::default()
        },
    )
    .expect("dry run stop");
    assert_eq!(stop_report.executed, 0);
    assert_eq!(stop_report.succeeded, 1);
    assert_eq!(stop_report.failed, 1);
    assert_eq!(stop_report.skipped, 2);
    assert_eq!(
        stop_report.results[0].status,
        ScriptStepStatus::DryRunAllowed
    );
    assert_eq!(
        stop_report.results[1].status,
        ScriptStepStatus::DryRunBlocked
    );
    assert_eq!(
        stop_report.results[1].reason_key.as_deref(),
        Some("disabledReason.trackedOnly")
    );
    assert_eq!(stop_report.results[2].status, ScriptStepStatus::Skipped);
    assert_eq!(stop_report.results[3].status, ScriptStepStatus::Skipped);

    let cont_report = run_script(
        &mut client,
        &mixed_script,
        &ScriptRunOptions {
            stop_on_error: false,
            dry_run: true,
            ..ScriptRunOptions::default()
        },
    )
    .expect("dry run continue");
    assert_eq!(cont_report.executed, 0);
    assert_eq!(cont_report.succeeded, 1);
    assert_eq!(cont_report.failed, 3);
    assert_eq!(cont_report.skipped, 0);
    assert_eq!(
        cont_report.results[1].status,
        ScriptStepStatus::DryRunBlocked
    );
    assert_eq!(cont_report.results[2].status, ScriptStepStatus::Failed);
    assert_eq!(
        cont_report.results[2].error_code,
        Some(ControlErrorCode::UnknownCommand)
    );
    assert_eq!(cont_report.results[3].status, ScriptStepStatus::Failed);
    assert_eq!(
        cont_report.results[3].error_code,
        Some(ControlErrorCode::BadRequest)
    );
    assert_eq!(
        client.snapshot().expect("snap still unchanged").revision,
        rev_before
    );
}

fn verify_dry_run_mode() {
    verify_dry_run_allowed_script();
    verify_dry_run_blocked_and_unknown();
}

fn verify_stop_and_continue_modes() {
    let script = parse_script_json(
        br#"{
                "version": 1,
                "steps": [
                    { "id": "s1", "command": "edit.insertText", "params": { "text": "First " } },
                    { "id": "bad", "command": "edit.insertText", "params": {} },
                    { "id": "s3", "command": "edit.insertText", "params": { "text": "Second" } }
                ]
            }"#,
    )
    .expect("parse script");

    let mut stop_client = DocxClient::new_blank(ApiConfig::default()).expect("blank");
    let stop_report = run_script(
        &mut stop_client,
        &script,
        &ScriptRunOptions {
            stop_on_error: true,
            dry_run: false,
            request_id_prefix: Some("stop-run".to_owned()),
        },
    )
    .expect("run stop_on_error");
    assert!(!stop_report.dry_run);
    assert_eq!(stop_report.total_steps, 3);
    assert_eq!(stop_report.executed, 2);
    assert_eq!(stop_report.succeeded, 1);
    assert_eq!(stop_report.failed, 1);
    assert_eq!(stop_report.skipped, 1);
    assert_eq!(stop_report.results[0].status, ScriptStepStatus::Executed);
    assert_eq!(
        stop_report.results[0].request_id.as_deref(),
        Some("stop-run-step-0")
    );
    assert!(stop_report.results[0].changed);
    assert_eq!(stop_report.results[1].status, ScriptStepStatus::Failed);
    assert_eq!(
        stop_report.results[1].error_code,
        Some(ControlErrorCode::BadRequest)
    );
    assert_eq!(stop_report.results[2].status, ScriptStepStatus::Skipped);
    assert_eq!(stop_report.results[2].request_id, None);
    assert_eq!(
        stop_client
            .get_text(TextQueryOptions::default())
            .expect("text")
            .text,
        "First "
    );

    let mut cont_client = DocxClient::new_blank(ApiConfig::default()).expect("blank");
    let cont_report = run_script(
        &mut cont_client,
        &script,
        &ScriptRunOptions {
            stop_on_error: false,
            dry_run: false,
            request_id_prefix: Some("cont-run".to_owned()),
        },
    )
    .expect("run continue");
    assert_eq!(cont_report.total_steps, 3);
    assert_eq!(cont_report.executed, 3);
    assert_eq!(cont_report.succeeded, 2);
    assert_eq!(cont_report.failed, 1);
    assert_eq!(cont_report.skipped, 0);
    assert_eq!(cont_report.results[0].status, ScriptStepStatus::Executed);
    assert_eq!(cont_report.results[1].status, ScriptStepStatus::Failed);
    assert_eq!(cont_report.results[2].status, ScriptStepStatus::Executed);
    assert_eq!(
        cont_report.results[2].request_id.as_deref(),
        Some("cont-run-step-2")
    );
    assert_eq!(
        cont_client
            .get_text(TextQueryOptions::default())
            .expect("text")
            .text,
        "First Second"
    );
}

fn verify_live_control_request_ids_and_replay() {
    let temp = TempDirGuard::new("live");
    let (host_client, inbox) = QueuedDocumentHost::pair(16);
    let (running, pump) = spawn_pump(inbox);
    let mut server = ControlServer::start_with_client(
        ControlServerConfig {
            bind_host: "127.0.0.1".to_owned(),
            bind_port: 0,
            profile_dir: temp.path().to_path_buf(),
            instance_id: "script-live".to_owned(),
            ..ControlServerConfig::default()
        },
        host_client,
    )
    .expect("start server");

    let mut live = DocxClient::connect(ConnectOptions {
        host: "127.0.0.1".to_owned(),
        port: server.local_addr().port(),
        profile_dir: Some(temp.path().to_path_buf()),
        instance_id: Some("script-live".to_owned()),
        key_hex: None,
    })
    .expect("connect live");

    let script = parse_script_json(
        br#"{
                "version": 1,
                "steps": [
                    { "command": "edit.insertText", "params": { "text": "Alpha" } },
                    { "command": "doc.wordCount", "params": {} },
                    { "command": "edit.insertText", "params": { "text": " Beta" } }
                ]
            }"#,
    )
    .expect("parse live script");

    let default_a = ScriptRunOptions::default();
    let default_b = ScriptRunOptions::default();
    assert_ne!(default_a.request_id_prefix, default_b.request_id_prefix);

    let r1 = run_script(&mut live, &script, &default_a).expect("live run 1");
    let r2 = run_script(&mut live, &script, &default_b).expect("live run 2");
    assert_eq!(r1.succeeded, 3);
    assert_eq!(r2.succeeded, 3);
    assert!(r1.results[0].request_id.is_some());
    assert_eq!(r1.results[1].request_id, None);
    assert!(r1.results[2].request_id.is_some());
    assert_ne!(r1.results[0].request_id, r1.results[2].request_id);
    assert_ne!(r1.results[0].request_id, r2.results[0].request_id);

    // Sanitized prefix handles whitespace/control/long strings safely over ControlServer.
    let dirty_prefix_opts = ScriptRunOptions {
        stop_on_error: true,
        dry_run: false,
        request_id_prefix: Some(format!("my batch\n\x00{}", "a".repeat(200))),
    };
    let r3 = run_script(&mut live, &script, &dirty_prefix_opts).expect("sanitized prefix run");
    assert_eq!(r3.succeeded, 3);
    let req0 = r3.results[0].request_id.as_deref().expect("req 0");
    assert!(req0.len() <= MAX_REQUEST_ID_BYTES);
    assert!(!req0.chars().any(|c| c.is_control() || c.is_whitespace()));

    // Reusing an explicit prefix against the same ControlServer blocks replay of mutating step.
    let fixed_opts = ScriptRunOptions {
        stop_on_error: true,
        dry_run: false,
        request_id_prefix: Some("fixed-replay".to_owned()),
    };
    let first_fixed = run_script(&mut live, &script, &fixed_opts).expect("first fixed");
    assert_eq!(first_fixed.succeeded, 3);
    let replay = run_script(&mut live, &script, &fixed_opts).expect("replay fixed");
    assert_eq!(replay.results[0].status, ScriptStepStatus::Failed);
    assert_eq!(
        replay.results[0].error_code,
        Some(ControlErrorCode::Rejected)
    );
    assert_eq!(replay.results[1].status, ScriptStepStatus::Skipped);
    assert_eq!(replay.results[2].status, ScriptStepStatus::Skipped);

    drop(live);
    running.store(false, Ordering::Release);
    server.stop();
    pump.join().expect("join pump");
}

fn verify_live_control_non_package_replay_protection() {
    let temp = TempDirGuard::new("nonpkg_replay");
    let work_dir = temp.path().join("work");
    let versions_dir = temp.path().join("versions");
    std::fs::create_dir_all(&work_dir).expect("create work dir");

    let store = Arc::new(
        VersionStore::new(VersionStoreConfig {
            versions_root: versions_dir,
            ..VersionStoreConfig::default()
        })
        .expect("create version store"),
    );
    let session_cfg = SessionConfig {
        sandbox: PathSandbox::confined(vec![work_dir.clone()], vec![work_dir.clone()]),
        version_store: Some(store),
        ..SessionConfig::default()
    };

    let (host_client, inbox) = QueuedDocumentHost::pair(16);
    let (running, pump) = spawn_pump_with_config(inbox, session_cfg);
    let mut server = ControlServer::start_with_client(
        ControlServerConfig {
            bind_host: "127.0.0.1".to_owned(),
            bind_port: 0,
            profile_dir: temp.path().to_path_buf(),
            instance_id: "script-nonpkg".to_owned(),
            ..ControlServerConfig::default()
        },
        host_client,
    )
    .expect("start server");

    let mut live = DocxClient::connect(ConnectOptions {
        host: "127.0.0.1".to_owned(),
        port: server.local_addr().port(),
        profile_dir: Some(temp.path().to_path_buf()),
        instance_id: Some("script-nonpkg".to_owned()),
        key_hex: None,
    })
    .expect("connect live");

    live.insert_text("Alpha Beta").expect("seed text");
    let doc_path = work_dir.join("bound.docx");
    live.save_as(&doc_path).expect("bind source path");

    let script = parse_script_json(
            br#"{
                "version": 1,
                "steps": [
                    { "command": "doc.setSelection", "params": { "paragraphIndex": 0, "anchorOffset": 0, "focusOffset": 5 } },
                    { "command": "file.save", "params": {} },
                    { "command": "version.saveNamed", "params": { "label": "Checkpoint 1" } },
                    { "command": "doc.wordCount", "params": {} }
                ]
            }"#,
        )
        .expect("parse nonpkg script");

    let opts = ScriptRunOptions {
        stop_on_error: false,
        dry_run: false,
        request_id_prefix: Some("nonpkg-replay".to_owned()),
    };
    let first = run_script(&mut live, &script, &opts).expect("first nonpkg run");
    assert_eq!(first.succeeded, 4);
    assert_eq!(first.failed, 0);
    assert_eq!(
        first.results[0].request_id.as_deref(),
        Some("nonpkg-replay-step-0")
    );
    assert_eq!(
        first.results[1].request_id.as_deref(),
        Some("nonpkg-replay-step-1")
    );
    assert_eq!(
        first.results[2].request_id.as_deref(),
        Some("nonpkg-replay-step-2")
    );
    assert_eq!(first.results[3].request_id, None);
    let versions_before_replay = live.list_versions().expect("versions").versions.len();
    assert_eq!(versions_before_replay, 2);

    let replay = run_script(&mut live, &script, &opts).expect("replay nonpkg run");
    assert_eq!(replay.executed, 4);
    assert_eq!(replay.succeeded, 1);
    assert_eq!(replay.failed, 3);
    assert_eq!(replay.skipped, 0);
    for res in replay.results.iter().take(3) {
        assert_eq!(res.status, ScriptStepStatus::Failed);
        assert_eq!(res.error_code, Some(ControlErrorCode::Rejected));
    }
    assert_eq!(replay.results[3].status, ScriptStepStatus::Executed);
    assert_eq!(replay.results[3].request_id, None);
    assert_eq!(
        live.list_versions()
            .expect("versions after replay")
            .versions
            .len(),
        versions_before_replay
    );

    drop(live);
    running.store(false, Ordering::Release);
    server.stop();
    pump.join().expect("join pump");
}

#[test]
fn run_script_supports_dry_run_stop_on_error_continue_and_unique_live_request_ids() {
    verify_dry_run_mode();
    verify_stop_and_continue_modes();
    verify_live_control_request_ids_and_replay();
    verify_live_control_non_package_replay_protection();

    // Manually constructed invalid ScriptFile is also rejected by run_script.
    let mut client = DocxClient::new_blank(ApiConfig::default()).expect("blank");
    let bad_manual = ScriptFile {
        version: SCRIPT_SCHEMA_VERSION + 1,
        description: None,
        steps: vec![ScriptStep {
            id: None,
            command: CommandId::new("doc.wordCount").expect("cmd"),
            params: Value::Null,
        }],
    };
    assert!(matches!(
        run_script(&mut client, &bad_manual, &ScriptRunOptions::default()),
        Err(ApiError::Script(_))
    ));
}
