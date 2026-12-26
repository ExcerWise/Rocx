use std::io::{Cursor, Write};
use std::process::{Command, Stdio};

use rocx_contracts::ResourceLimits;
use rocx_io::{FormatId, TemplateOpenMode};
use rocx_sandbox::{
    FrameKind, RetryTier, WorkerRequest, WorkerResponse, read_frame, write_postcard_frame,
};

const MAX_IPC_BYTES: usize = 64 * 1024 * 1024;

#[test]
fn worker_binary_processes_valid_request_and_rejects_empty_stdin() {
    let exe = env!("CARGO_BIN_EXE_rocx-sandbox-worker");

    let req = WorkerRequest::ImportDocument {
        format: FormatId::PlainText,
        raw_bytes: b"End-to-end worker process check".to_vec(),
        limits: Box::new(ResourceLimits::DEFAULT),
        template_open_mode: TemplateOpenMode::OpenAsNewDocument,
        is_global_normal: false,
        skip_embedded_media: false,
        source_file_name: Some("e2e.txt".to_owned()),
        password: None,
        capability_token: None,
    };
    let mut framed_req = Vec::new();
    write_postcard_frame(
        &mut framed_req,
        FrameKind::Request,
        &req,
        MAX_IPC_BYTES,
        RetryTier::Standard,
        false,
    )
    .expect("encode request");

    let mut child = Command::new(exe)
        .args(["--max-memory", "268435456", "--max-cpu", "10"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn worker binary");
    child
        .stdin
        .take()
        .expect("stdin pipe")
        .write_all(&framed_req)
        .expect("write framed request");
    let output = child.wait_with_output().expect("wait for worker");
    assert!(
        output.status.success(),
        "worker failed with status {:?}, stderr: {}",
        output.status,
        String::from_utf8_lossy(&output.stderr)
    );
    let resp_bytes = read_frame(
        &mut Cursor::new(output.stdout),
        FrameKind::Response,
        MAX_IPC_BYTES,
        RetryTier::Standard,
        false,
    )
    .expect("read response frame");
    let resp: WorkerResponse = postcard::from_bytes(&resp_bytes).expect("decode response");
    match resp {
        WorkerResponse::Ok(payload) => assert_eq!(payload.format, FormatId::PlainText),
        other => panic!("expected Ok response, got {other:?}"),
    }

    // Empty stdin triggers EXIT_PROTOCOL_ERROR (79).
    let mut bad_child = Command::new(exe)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn worker binary for empty stdin");
    drop(bad_child.stdin.take());
    let bad_output = bad_child.wait_with_output().expect("wait for worker");
    assert_eq!(bad_output.status.code(), Some(79));
}
