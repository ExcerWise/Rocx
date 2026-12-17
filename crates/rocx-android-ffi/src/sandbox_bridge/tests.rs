use std::io::Cursor;

use rocx_contracts::ResourceLimits;
use rocx_io::{FormatId, ImportOptions, TemplateOpenMode};
use rocx_sandbox::{
    FrameKind, RetryTier, SandboxPolicy, SandboxedDocumentLoader, WorkerRequest, WorkerResponse,
    read_frame, write_frame,
};

use super::{AndroidSandboxTransport, AndroidSandboxTransportAdapter, execute_worker_frame_bytes};
use crate::error::AndroidFfiError;

struct LoopbackWorkerTransport;

impl AndroidSandboxTransport for LoopbackWorkerTransport {
    fn execute_request(
        &self,
        request_frame: Vec<u8>,
        _extra_args: Vec<String>,
        _wall_timeout_ms: u64,
        _max_memory_bytes: u64,
        _max_response_bytes: u64,
    ) -> Result<Vec<u8>, AndroidFfiError> {
        execute_worker_frame_bytes(&request_frame).map_err(AndroidFfiError::invalid_input)
    }
}

#[test]
fn round_trips_framed_worker_request_through_adapter_and_loader() {
    let adapter = AndroidSandboxTransportAdapter::new(Box::new(LoopbackWorkerTransport));
    let loader = SandboxedDocumentLoader::with_transport(std::sync::Arc::new(adapter));

    let imported = loader
        .import_bytes(
            FormatId::PlainText,
            b"Android sandbox round-trip",
            &ImportOptions::default(),
            &SandboxPolicy::standard(),
        )
        .expect("loopback import succeeds");
    assert_eq!(imported.import.format, FormatId::PlainText);
}

#[test]
fn execute_worker_frame_bytes_rejects_malformed_and_trailing_frames() {
    let err = execute_worker_frame_bytes(b"not-a-frame").expect_err("reject invalid header");
    assert!(!err.is_empty());

    let req = WorkerRequest::ImportDocument {
        format: FormatId::PlainText,
        raw_bytes: b"hello".to_vec(),
        limits: Box::new(ResourceLimits::DEFAULT),
        template_open_mode: TemplateOpenMode::OpenAsNewDocument,
        is_global_normal: false,
        skip_embedded_media: false,
        source_file_name: Some("note.txt".to_owned()),
        password: None,
        capability_token: None,
    };
    let encoded = postcard::to_allocvec(&req).expect("serialize");
    let mut frame = Vec::new();
    write_frame(
        &mut frame,
        FrameKind::Request,
        &encoded,
        1024 * 1024,
        RetryTier::Standard,
        false,
    )
    .expect("write frame");

    let resp_frame = execute_worker_frame_bytes(&frame).expect("valid frame succeeds");
    let resp_payload = read_frame(
        &mut Cursor::new(&resp_frame),
        FrameKind::Response,
        1024 * 1024,
        RetryTier::Standard,
        false,
    )
    .expect("read response frame");
    let resp: WorkerResponse = postcard::from_bytes(&resp_payload).expect("deserialize resp");
    assert!(matches!(resp, WorkerResponse::Ok(_)));

    let mut trailing = frame;
    trailing.push(0xAA);
    let trailing_err =
        execute_worker_frame_bytes(&trailing).expect_err("reject trailing frame bytes");
    assert!(trailing_err.contains("trailing"));
}
