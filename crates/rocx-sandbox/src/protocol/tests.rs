use std::io::Cursor;

use super::{
    FrameKind, SandboxFailureKind, WorkerErrorPayload, WorkerResponse, read_frame, write_frame,
    write_postcard_frame,
};
use crate::limits::RetryTier;

#[test]
fn write_postcard_frame_matches_buffered_frame_and_enforces_limit() {
    let resp = WorkerResponse::Err(WorkerErrorPayload {
        message: "streaming test payload".repeat(32),
        panicked: true,
    });
    let raw_payload = postcard::to_allocvec(&resp).expect("serialize");

    let mut buffered = Vec::new();
    write_frame(
        &mut buffered,
        FrameKind::Response,
        &raw_payload,
        64 * 1024,
        RetryTier::Standard,
        false,
    )
    .expect("write buffered frame");

    let mut streamed = Vec::new();
    write_postcard_frame(
        &mut streamed,
        FrameKind::Response,
        &resp,
        64 * 1024,
        RetryTier::Standard,
        false,
    )
    .expect("write streamed frame");

    assert_eq!(streamed, buffered);
    let read_back = read_frame(
        &mut Cursor::new(&streamed),
        FrameKind::Response,
        64 * 1024,
        RetryTier::Standard,
        false,
    )
    .expect("read streamed frame");
    let decoded: WorkerResponse = postcard::from_bytes(&read_back).expect("decode");
    assert_eq!(decoded, resp);

    let mut too_small_out = Vec::new();
    let err = write_postcard_frame(
        &mut too_small_out,
        FrameKind::Response,
        &resp,
        16,
        RetryTier::Standard,
        false,
    )
    .expect_err("oversized payload must fail");
    assert_eq!(err.kind, SandboxFailureKind::ProtocolViolation);
    assert!(too_small_out.is_empty());
}
