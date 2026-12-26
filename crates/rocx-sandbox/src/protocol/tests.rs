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

#[test]
fn frame_codec_rejects_bad_headers_truncated_streams_and_write_failures() {
    struct FailWriter {
        allow_bytes: usize,
        fail_flush: bool,
    }
    impl std::io::Write for FailWriter {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            if self.allow_bytes == 0 {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::BrokenPipe,
                    "broken pipe",
                ));
            }
            let take = buf.len().min(self.allow_bytes);
            self.allow_bytes -= take;
            Ok(take)
        }
        fn flush(&mut self) -> std::io::Result<()> {
            if self.fail_flush {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::BrokenPipe,
                    "flush failed",
                ));
            }
            Ok(())
        }
    }

    // Truncated header -> ProtocolViolation.
    let err = read_frame(
        &mut Cursor::new(&[0u8; 4]),
        FrameKind::Request,
        1024,
        RetryTier::Standard,
        false,
    )
    .expect_err("short header");
    assert_eq!(err.kind, SandboxFailureKind::ProtocolViolation);

    // Bad magic -> ProtocolViolation.
    let mut bad_magic = [0u8; 12];
    bad_magic[0..4].copy_from_slice(b"NOPE");
    let err = read_frame(
        &mut Cursor::new(&bad_magic),
        FrameKind::Request,
        1024,
        RetryTier::Standard,
        false,
    )
    .expect_err("bad magic");
    assert_eq!(err.kind, SandboxFailureKind::ProtocolViolation);

    // Bad version -> ProtocolViolation.
    let mut bad_ver = [0u8; 12];
    bad_ver[0..4].copy_from_slice(b"RXSB");
    bad_ver[4..6].copy_from_slice(&99u16.to_le_bytes());
    let err = read_frame(
        &mut Cursor::new(&bad_ver),
        FrameKind::Request,
        1024,
        RetryTier::Standard,
        false,
    )
    .expect_err("bad version");
    assert_eq!(err.kind, SandboxFailureKind::ProtocolViolation);

    // Mismatched FrameKind -> ProtocolViolation.
    let mut wrong_kind = Vec::new();
    write_frame(
        &mut wrong_kind,
        FrameKind::Response,
        b"hi",
        1024,
        RetryTier::Standard,
        false,
    )
    .expect("write");
    let err = read_frame(
        &mut Cursor::new(&wrong_kind),
        FrameKind::Request,
        1024,
        RetryTier::Standard,
        false,
    )
    .expect_err("wrong kind");
    assert_eq!(err.kind, SandboxFailureKind::ProtocolViolation);

    // Declared length > max_bytes -> ProtocolViolation before allocating.
    let err = read_frame(
        &mut Cursor::new(&wrong_kind),
        FrameKind::Response,
        1,
        RetryTier::Standard,
        false,
    )
    .expect_err("oversized read");
    assert_eq!(err.kind, SandboxFailureKind::ProtocolViolation);

    // Truncated payload -> ProtocolViolation.
    let err = read_frame(
        &mut Cursor::new(&wrong_kind[..wrong_kind.len() - 1]),
        FrameKind::Response,
        1024,
        RetryTier::Standard,
        false,
    )
    .expect_err("truncated payload");
    assert_eq!(err.kind, SandboxFailureKind::ProtocolViolation);

    // Write failures during header, payload, flush, and streaming postcard write.
    let mut fail_hdr = FailWriter {
        allow_bytes: 0,
        fail_flush: false,
    };
    assert_eq!(
        write_frame(
            &mut fail_hdr,
            FrameKind::Request,
            b"abc",
            1024,
            RetryTier::Standard,
            false
        )
        .expect_err("header write fail")
        .kind,
        SandboxFailureKind::WorkerCrashed
    );
    let mut fail_body = FailWriter {
        allow_bytes: 12,
        fail_flush: false,
    };
    assert_eq!(
        write_frame(
            &mut fail_body,
            FrameKind::Request,
            b"abc",
            1024,
            RetryTier::Standard,
            false
        )
        .expect_err("payload write fail")
        .kind,
        SandboxFailureKind::WorkerCrashed
    );
    let mut fail_flush = FailWriter {
        allow_bytes: 64,
        fail_flush: true,
    };
    assert_eq!(
        write_frame(
            &mut fail_flush,
            FrameKind::Request,
            b"abc",
            1024,
            RetryTier::Standard,
            false
        )
        .expect_err("flush fail")
        .kind,
        SandboxFailureKind::WorkerCrashed
    );

    let big_resp = WorkerResponse::Err(WorkerErrorPayload {
        message: "x".repeat(70_000),
        panicked: false,
    });
    let mut fail_stream = FailWriter {
        allow_bytes: 12,
        fail_flush: false,
    };
    assert_eq!(
        write_postcard_frame(
            &mut fail_stream,
            FrameKind::Response,
            &big_resp,
            256_000,
            RetryTier::Standard,
            false
        )
        .expect_err("stream write fail")
        .kind,
        SandboxFailureKind::WorkerCrashed
    );
    let mut fail_stream_flush = FailWriter {
        allow_bytes: 128,
        fail_flush: true,
    };
    let small_resp = WorkerResponse::Err(WorkerErrorPayload {
        message: "ok".to_owned(),
        panicked: false,
    });
    assert_eq!(
        write_postcard_frame(
            &mut fail_stream_flush,
            FrameKind::Response,
            &small_resp,
            1024,
            RetryTier::Standard,
            false
        )
        .expect_err("stream flush fail")
        .kind,
        SandboxFailureKind::WorkerCrashed
    );
}

#[test]
fn truncated_huge_ipc_header_fails_immediately_without_eager_allocation() {
    // 12-byte header claiming a 512 MiB payload followed immediately by EOF.
    let mut header = Vec::with_capacity(12);
    header.extend_from_slice(&super::FRAME_MAGIC);
    header.extend_from_slice(&super::FRAME_VERSION.to_le_bytes());
    header.extend_from_slice(&(FrameKind::Response as u16).to_le_bytes());
    header.extend_from_slice(&(512u32 * 1024 * 1024).to_le_bytes());

    let mut cur = std::io::Cursor::new(header);
    let err = super::read_frame(
        &mut cur,
        FrameKind::Response,
        512 * 1024 * 1024,
        RetryTier::Elevated,
        false,
    )
    .expect_err("truncated 512 MiB frame must error cleanly");
    assert_eq!(err.kind, SandboxFailureKind::ProtocolViolation);
    assert!(err.detail.contains("truncated IPC frame payload"));
}
