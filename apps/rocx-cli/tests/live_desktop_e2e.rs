#![forbid(unsafe_code)]

//! Subprocess E2E tests verifying `rocx-cli` (`inspect`, `run`) against both an in-process
//! loopback `ControlServer` (`LivePump`) and (on Windows) a real running `rocx.exe` desktop window.

use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Output, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use rocx_api::{ScriptRunReport, ScriptStepStatus};
use rocx_commands::{
    ControlServer, ControlServerConfig, EditorSession, QueuedDocumentHost, SessionConfig,
};
use serde::Deserialize;
use serde_json::{Value, json};

static TEMP_SEQ: AtomicU64 = AtomicU64::new(1);

struct TempDirGuard(PathBuf);

impl TempDirGuard {
    fn new(prefix: &str) -> Self {
        let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "rust_docx_cli_live_{prefix}_{}_{}",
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

struct ChildProcessGuard {
    child: Option<Child>,
}

impl ChildProcessGuard {
    fn new(child: Child) -> Self {
        Self { child: Some(child) }
    }

    #[cfg(windows)]
    fn try_wait(&mut self) -> Option<ExitStatus> {
        self.child
            .as_mut()
            .and_then(|c| c.try_wait().expect("try_wait child"))
    }
}

impl Drop for ChildProcessGuard {
    fn drop(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

struct LivePump {
    running: Arc<AtomicBool>,
    server: ControlServer,
    pump: Option<std::thread::JoinHandle<()>>,
}

impl LivePump {
    fn start(profile_dir: &Path, instance_id: &str) -> (Self, u16) {
        let (host_client, mut inbox) = QueuedDocumentHost::pair(32);
        let server = ControlServer::start_with_client(
            ControlServerConfig {
                bind_host: "127.0.0.1".to_owned(),
                bind_port: 0,
                profile_dir: profile_dir.to_path_buf(),
                instance_id: instance_id.to_owned(),
                ..ControlServerConfig::default()
            },
            host_client,
        )
        .expect("start ControlServer");
        let port = server.local_addr().port();

        let running = Arc::new(AtomicBool::new(true));
        let flag = Arc::clone(&running);
        let pump = std::thread::spawn(move || {
            let mut session = EditorSession::new_blank(SessionConfig::default()).expect("session");
            while flag.load(Ordering::Acquire) {
                if inbox.drain_on_main_thread(&mut session) == 0 {
                    std::thread::sleep(Duration::from_millis(2));
                }
            }
            inbox.drain_on_main_thread(&mut session);
        });
        (
            Self {
                running,
                server,
                pump: Some(pump),
            },
            port,
        )
    }
}

impl Drop for LivePump {
    fn drop(&mut self) {
        self.server.stop();
        self.running.store(false, Ordering::Release);
        if let Some(handle) = self.pump.take() {
            let _ = handle.join();
        }
    }
}

fn cli_bin() -> &'static str {
    env!("CARGO_BIN_EXE_rocx-cli")
}

fn run_cli(args: &[&str]) -> Output {
    Command::new(cli_bin())
        .args(args)
        .stdin(Stdio::null())
        .output()
        .expect("spawn rocx-cli")
}

fn parse_single_json_object(stdout: &[u8], context: &str) -> Value {
    let raw = std::str::from_utf8(stdout)
        .unwrap_or_else(|err| panic!("{context}: non-UTF-8 stdout: {err}"));
    let trimmed = raw.trim();
    assert!(
        trimmed.starts_with('{') && trimmed.ends_with('}'),
        "{context}: expected single JSON object, got `{raw}`"
    );
    assert!(!trimmed.contains('\n'));
    let mut de = serde_json::Deserializer::from_str(trimmed);
    let value = Value::deserialize(&mut de)
        .unwrap_or_else(|err| panic!("{context}: invalid JSON: {err}\nraw: {raw}"));
    de.end()
        .unwrap_or_else(|err| panic!("{context}: trailing text on stdout: {err}"));
    assert!(value.is_object());
    value
}

fn inspect_connected_json(connect_arg: &str, prof: &str, instance: &str, mode: &str) -> Value {
    let out = run_cli(&[
        "inspect",
        "--connect",
        connect_arg,
        "--profile-dir",
        prof,
        "--instance",
        instance,
        mode,
        "--selection",
        "--json",
    ]);
    assert_eq!(
        out.status.code(),
        Some(0),
        "inspect --connect {mode} failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(out.stderr.is_empty());
    parse_single_json_object(&out.stdout, "inspect --connect")
}

fn verify_run_dry_and_live(connect_arg: &str, prof: &str, instance: &str, script: &Path) {
    let script_str = script.to_string_lossy().into_owned();
    let dry = run_cli(&[
        "run",
        "--script",
        &script_str,
        "--connect",
        connect_arg,
        "--profile-dir",
        prof,
        "--instance",
        instance,
        "--dry-run",
        "--json",
    ]);
    assert_eq!(dry.status.code(), Some(0));
    assert!(dry.stderr.is_empty());
    let dry_rep: ScriptRunReport =
        serde_json::from_value(parse_single_json_object(&dry.stdout, "dry-run"))
            .expect("dry report");
    assert!(dry_rep.dry_run);
    assert_eq!(dry_rep.executed, 0);
    assert_eq!(dry_rep.succeeded, 2);

    let after_dry = inspect_connected_json(connect_arg, prof, instance, "--text");
    assert_eq!(after_dry["text"]["text"], json!(""));

    let live = run_cli(&[
        "run",
        "--script",
        &script_str,
        "--connect",
        connect_arg,
        "--profile-dir",
        prof,
        "--instance",
        instance,
        "--json",
    ]);
    assert_eq!(live.status.code(), Some(0));
    assert!(live.stderr.is_empty());
    let live_rep: ScriptRunReport =
        serde_json::from_value(parse_single_json_object(&live.stdout, "live run"))
            .expect("live report");
    assert!(!live_rep.dry_run);
    assert_eq!(live_rep.executed, 2);
    assert_eq!(live_rep.succeeded, 2);
    assert_eq!(live_rep.failed, 0);
    assert_eq!(live_rep.results[0].status, ScriptStepStatus::Executed);
    assert!(live_rep.results[0].request_id.is_some());

    let after_live = inspect_connected_json(connect_arg, prof, instance, "--text");
    assert_eq!(after_live["text"]["text"], json!("Live Run Text"));
}

#[test]
fn rocx_cli_subprocesses_interoperate_with_live_control_server_via_inspect_and_run() {
    let temp = TempDirGuard::new("control_interop");
    let profile_dir = temp.path().join("control_profile");
    let read_dir = temp.path().join("read");
    fs_setup(&profile_dir, &read_dir);

    let instance = "live-interop";
    let (_pump, port) = LivePump::start(&profile_dir, instance);
    let connect_arg = format!("127.0.0.1:{port}");
    let prof = profile_dir.to_string_lossy().into_owned();

    let initial = inspect_connected_json(&connect_arg, &prof, instance, "--text");
    assert_eq!(initial["text"]["text"], json!(""));
    assert_eq!(initial["selection"]["isCollapsed"], json!(true));
    assert_eq!(initial["selection"]["anchorParagraphIndex"], json!(0));
    assert_eq!(initial["selection"]["anchorOffset"], json!(0));

    let script = read_dir.join("live_run.json");
    std::fs::write(
        &script,
        br#"{
            "version": 1,
            "steps": [
                { "id": "s1", "command": "edit.insertText", "params": { "text": "Live Run Text" } },
                { "id": "s2", "command": "doc.wordCount", "params": {} }
            ]
        }"#,
    )
    .expect("write live_run.json");
    verify_run_dry_and_live(&connect_arg, &prof, instance, &script);

    let converged = inspect_connected_json(&connect_arg, &prof, instance, "--text");
    assert_eq!(converged["text"]["text"], json!("Live Run Text"));
}

fn fs_setup(profile_dir: &Path, read_dir: &Path) {
    for dir in [profile_dir, read_dir] {
        std::fs::create_dir_all(dir).expect("create test dir");
    }
}

#[cfg(windows)]
fn resolve_or_build_rocx_exe() -> PathBuf {
    let cli_dir = Path::new(cli_bin()).parent().expect("rocx-cli bin dir");
    let exe_from_bin_dir = cli_dir.join("rocx.exe");
    if exe_from_bin_dir.is_file() {
        return exe_from_bin_dir;
    }

    let current = std::env::current_exe().expect("current_exe");
    if let Some(exe_from_current) = current
        .parent()
        .and_then(Path::parent)
        .map(|dir| dir.join("rocx.exe"))
        && exe_from_current.is_file()
    {
        return exe_from_current;
    }

    let workspace_root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .expect("workspace root");
    let build = Command::new("cargo")
        .current_dir(workspace_root)
        .args(["build", "--locked", "-p", "rocx", "--bin", "rocx"])
        .output()
        .expect("invoke cargo build for rocx.exe");
    assert!(
        build.status.success() && exe_from_bin_dir.is_file(),
        "failed to build rocx.exe at `{}`: {}",
        exe_from_bin_dir.display(),
        String::from_utf8_lossy(&build.stderr)
    );
    exe_from_bin_dir
}

#[cfg(windows)]
fn reserve_ephemeral_loopback_port() -> u16 {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind 127.0.0.1:0");
    listener.local_addr().expect("local_addr").port()
}

#[cfg(windows)]
fn wait_for_desktop_control_ready(
    guard: &mut ChildProcessGuard,
    key_path: &Path,
    connect_arg: &str,
    prof: &str,
    instance: &str,
    stderr_log: &Path,
) {
    let deadline = Instant::now() + Duration::from_secs(15);
    while Instant::now() < deadline {
        if let Some(status) = guard.try_wait() {
            let log = std::fs::read_to_string(stderr_log).unwrap_or_default();
            panic!("rocx.exe exited prematurely with {status}: {log}");
        }
        if key_path.is_file() {
            let out = run_cli(&[
                "inspect",
                "--connect",
                connect_arg,
                "--profile-dir",
                prof,
                "--instance",
                instance,
                "--summary",
                "--json",
            ]);
            if out.status.code() == Some(0) {
                let _ = parse_single_json_object(&out.stdout, "desktop initial inspect");
                return;
            }
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let log = std::fs::read_to_string(stderr_log).unwrap_or_default();
    panic!(
        "timed out waiting for rocx.exe control server at `{}` (stderr: {log})",
        key_path.display()
    );
}

#[cfg(windows)]
#[test]
fn windows_rocx_desktop_process_serves_live_control_port_for_rocx_cli() {
    let rocx_exe = resolve_or_build_rocx_exe();
    // Keep `temp` declared before `desktop` so ChildProcessGuard kills `rocx.exe` before temp cleanup.
    let temp = TempDirGuard::new("win_desktop");
    let profile_dir = temp.path().join("profile");
    std::fs::create_dir_all(&profile_dir).expect("create profile dir");

    let stdout_log = temp.path().join("rocx.stdout.log");
    let stderr_log = temp.path().join("rocx.stderr.log");
    let out_file = std::fs::File::create(&stdout_log).expect("create stdout log");
    let err_file = std::fs::File::create(&stderr_log).expect("create stderr log");

    let instance = "cli-e2e";
    let port = reserve_ephemeral_loopback_port();
    let prof = profile_dir.to_string_lossy().into_owned();
    let port_str = port.to_string();

    let desktop_child = Command::new(&rocx_exe)
        .args([
            "--no-splash",
            "--profile-dir",
            &prof,
            "--control",
            &port_str,
            "--control-instance",
            instance,
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::from(out_file))
        .stderr(Stdio::from(err_file))
        .spawn()
        .unwrap_or_else(|err| panic!("spawn `{}`: {err}", rocx_exe.display()));
    let mut desktop = ChildProcessGuard::new(desktop_child);

    let connect_arg = format!("127.0.0.1:{port}");
    let key_path = profile_dir.join(format!("control-key.{instance}"));
    wait_for_desktop_control_ready(
        &mut desktop,
        &key_path,
        &connect_arg,
        &prof,
        instance,
        &stderr_log,
    );

    let script = temp.path().join("desktop_script.json");
    std::fs::write(
        &script,
        br#"{
            "version": 1,
            "steps": [
                { "id": "d1", "command": "edit.insertText", "params": { "text": "Desktop E2E" } },
                { "id": "d2", "command": "doc.wordCount", "params": {} }
            ]
        }"#,
    )
    .expect("write desktop_script.json");

    let run_out = run_cli(&[
        "run",
        "--script",
        &script.to_string_lossy(),
        "--connect",
        &connect_arg,
        "--profile-dir",
        &prof,
        "--instance",
        instance,
        "--json",
    ]);
    assert_eq!(
        run_out.status.code(),
        Some(0),
        "run against desktop failed: {}",
        String::from_utf8_lossy(&run_out.stderr)
    );
    let rep: ScriptRunReport =
        serde_json::from_value(parse_single_json_object(&run_out.stdout, "desktop run"))
            .expect("desktop run report");
    assert_eq!(rep.executed, 2);
    assert_eq!(rep.failed, 0);
    assert_eq!(rep.results[0].status, ScriptStepStatus::Executed);

    let after_run = inspect_connected_json(&connect_arg, &prof, instance, "--text");
    assert_eq!(after_run["text"]["text"], json!("Desktop E2E"));
}
