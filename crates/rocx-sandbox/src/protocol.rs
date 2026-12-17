//! Length-prefixed binary IPC protocol between parent supervisor and confined worker.

use std::collections::BTreeMap;
use std::io::{BufWriter, Read, Write};

use rocx_contracts::{ImportWarning, PartId, ResourceLimits};
use rocx_io::{FormatId, TemplateOpenMode};
use rocx_layout::MediaProbeMap;
use rocx_paint_ir::PredecodedMediaCache;
use rocx_store::OoxmlPackage;
use serde::{Deserialize, Serialize};

use crate::error::{SandboxError, SandboxFailureKind};
use crate::limits::RetryTier;

const FRAME_MAGIC: [u8; 4] = *b"RXSB";
const FRAME_VERSION: u16 = 1;
const FRAME_HEADER_BYTES: usize = 12;

/// Frame tag identifying the payload type.
#[repr(u16)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FrameKind {
    /// Parent -> worker import or test-probe request.
    Request = 1,
    /// Worker -> parent import response.
    Response = 2,
}

impl FrameKind {
    fn from_u16(raw: u16) -> Option<Self> {
        match raw {
            1 => Some(Self::Request),
            2 => Some(Self::Response),
            _ => None,
        }
    }
}

/// Validated embedded font face de-obfuscated and checked inside the sandbox worker.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ValidatedEmbeddedFont {
    /// Optional family name declared in `word/fontTable.xml`.
    pub family_name: Option<String>,
    /// De-obfuscated, SFNT-validated OpenType/TrueType bytes.
    pub sfnt_bytes: Vec<u8>,
}

/// Optional security/confinement probes compiled ONLY under the `test-probes` feature.
#[cfg(feature = "test-probes")]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum SelfTestKind {
    /// Attempt to open and read a host file by path (must fail inside OS sandbox).
    AttemptFileRead(String),
    /// Attempt to stat/query metadata of a host file by path (must fail inside OS sandbox).
    AttemptFileMetadata(String),
    /// Attempt to read an environment variable from the worker environment (must be absent).
    AttemptReadEnvVar(String),
    /// Attempt to create and write a host file by path (must fail inside OS sandbox).
    AttemptFileWrite(String),
    /// Attempt to bind or connect to a TCP loopback socket (must fail inside OS sandbox).
    AttemptTcpConnect(u16),
    /// Attempt to spawn a child process (must fail inside OS sandbox).
    AttemptSpawnChild,
    /// Spin forever until supervisor hard-kills on timeout.
    InfiniteLoop,
    /// Trigger unbounded recursion until OS stack overflow terminates the worker.
    StackOverflow,
    /// Allocate memory chunks until OS memory limit / RSS watcher hard-kills the worker.
    RunawayAllocation(usize),
}

/// Redacting and zero-on-drop UTF-8 credential forwarded to the confined sandbox worker.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkerPassword {
    bytes: Vec<u8>,
}

impl WorkerPassword {
    /// Wraps a UTF-8 credential string.
    #[must_use]
    pub fn new(password: impl Into<String>) -> Self {
        Self {
            bytes: password.into().into_bytes(),
        }
    }

    /// Returns the credential as a UTF-8 string slice.
    #[must_use]
    pub fn as_str(&self) -> &str {
        std::str::from_utf8(&self.bytes).unwrap_or("")
    }
}

impl std::fmt::Debug for WorkerPassword {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("WorkerPassword(<redacted>)")
    }
}

impl Drop for WorkerPassword {
    fn drop(&mut self) {
        self.bytes.fill(0);
    }
}

/// Request sent from the parent process to `rocx-sandbox-worker` over stdin.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum WorkerRequest {
    /// Standard document import + embedded media sanitization request.
    ImportDocument {
        /// Detected or requested document format.
        format: FormatId,
        /// Raw untrusted document bytes.
        raw_bytes: Vec<u8>,
        /// Resource limits enforced inside the worker.
        limits: Box<ResourceLimits>,
        /// How `.dotx` templates open.
        template_open_mode: TemplateOpenMode,
        /// `true` when source is global `Normal.dotm`/`Normal.dotx`.
        is_global_normal: bool,
        /// `true` to skip decoding embedded images/SVGs/fonts for safe text recovery.
        skip_embedded_media: bool,
        /// Basename of source file if available (never host directory paths).
        source_file_name: Option<String>,
        /// Optional password/credential passed to encrypted document importers.
        #[serde(default)]
        password: Option<WorkerPassword>,
        /// Optional edition-supplied capability token bound to this worker spawn.
        #[serde(default)]
        capability_token: Option<Vec<u8>>,
    },
    /// Feature-gated confinement/crash probe for integration tests.
    #[cfg(feature = "test-probes")]
    SelfTest(SelfTestKind),
}

/// Successful import result returned from the confined worker.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WorkerImportPayload {
    /// Canonical OOXML package tree (ready for direct in-memory adoption without re-parsing).
    pub package: OoxmlPackage,
    /// Format decoded by the importer.
    pub format: FormatId,
    /// Non-fatal import and sanitization warnings.
    pub warnings: Vec<ImportWarning>,
    /// `true` when the source format is lossy relative to OOXML.
    pub lossy_source: bool,
    /// Pre-decoded raster images and pre-translated SVG commands.
    pub predecoded_media: PredecodedMediaCache,
    /// Pre-probed raster/SVG natural dimensions for layout.
    pub preprobed_media: MediaProbeMap,
    /// De-obfuscated, SFNT-validated embedded fonts keyed by OPC part ID.
    pub validated_embedded_fonts: BTreeMap<PartId, ValidatedEmbeddedFont>,
}

/// Structured worker codec/validation error returned over stdout.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkerErrorPayload {
    /// Human-readable error message.
    pub message: String,
    /// `true` when the worker caught a panic rather than returning a normal `IoError`.
    pub panicked: bool,
}

/// Response sent from `rocx-sandbox-worker` to parent over stdout.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum WorkerResponse {
    /// Import and embedded-element sanitization succeeded.
    Ok(Box<WorkerImportPayload>),
    /// Import failed cleanly with an application-level error.
    Err(WorkerErrorPayload),
    /// Feature-gated self-test probe outcome (`Ok(())` means probe unexpectedly succeeded!).
    #[cfg(feature = "test-probes")]
    SelfTestResult {
        /// `true` if the forbidden operation was blocked by the OS sandbox.
        blocked: bool,
        /// Diagnostic note from the probe.
        detail: String,
    },
}

fn write_frame_header<W: Write>(
    writer: &mut W,
    kind: FrameKind,
    payload_len: usize,
    max_bytes: usize,
    tier: RetryTier,
    skip_embedded_media: bool,
) -> Result<(), SandboxError> {
    if payload_len > max_bytes {
        return Err(SandboxError {
            kind: SandboxFailureKind::ProtocolViolation,
            detail: format!("IPC frame size {payload_len} bytes exceeds maximum {max_bytes}"),
            exit_status: None,
            tier,
            skip_embedded_media,
        });
    }
    let len_u32 = u32::try_from(payload_len).map_err(|_| SandboxError {
        kind: SandboxFailureKind::ProtocolViolation,
        detail: "IPC frame length overflows u32".to_owned(),
        exit_status: None,
        tier,
        skip_embedded_media,
    })?;
    let mut header = [0u8; FRAME_HEADER_BYTES];
    header[0..4].copy_from_slice(&FRAME_MAGIC);
    header[4..6].copy_from_slice(&FRAME_VERSION.to_le_bytes());
    header[6..8].copy_from_slice(&(kind as u16).to_le_bytes());
    header[8..12].copy_from_slice(&len_u32.to_le_bytes());
    writer.write_all(&header).map_err(|err| SandboxError {
        kind: SandboxFailureKind::WorkerCrashed,
        detail: format!("failed writing IPC frame header: {err}"),
        exit_status: None,
        tier,
        skip_embedded_media,
    })
}

#[derive(Default)]
struct CountingFlavor {
    len: usize,
}

impl postcard::ser_flavors::Flavor for CountingFlavor {
    type Output = usize;

    fn try_push(&mut self, _data: u8) -> postcard::Result<()> {
        self.len = self
            .len
            .checked_add(1)
            .ok_or(postcard::Error::SerializeBufferFull)?;
        Ok(())
    }

    fn try_extend(&mut self, data: &[u8]) -> postcard::Result<()> {
        self.len = self
            .len
            .checked_add(data.len())
            .ok_or(postcard::Error::SerializeBufferFull)?;
        Ok(())
    }

    fn finalize(self) -> postcard::Result<Self::Output> {
        Ok(self.len)
    }
}

struct IoFlavor<'a, W: Write> {
    writer: &'a mut W,
    io_err: &'a mut Option<std::io::Error>,
}

impl<'a, W: Write> IoFlavor<'a, W> {
    fn new(writer: &'a mut W, io_err: &'a mut Option<std::io::Error>) -> Self {
        Self { writer, io_err }
    }
}

impl<W: Write> postcard::ser_flavors::Flavor for IoFlavor<'_, W> {
    type Output = ();

    fn try_push(&mut self, data: u8) -> postcard::Result<()> {
        if let Err(err) = self.writer.write_all(&[data]) {
            *self.io_err = Some(err);
            return Err(postcard::Error::SerializeBufferFull);
        }
        Ok(())
    }

    fn try_extend(&mut self, data: &[u8]) -> postcard::Result<()> {
        if let Err(err) = self.writer.write_all(data) {
            *self.io_err = Some(err);
            return Err(postcard::Error::SerializeBufferFull);
        }
        Ok(())
    }

    fn finalize(self) -> postcard::Result<Self::Output> {
        Ok(())
    }
}

/// Encodes and writes a length-prefixed `RXSB` v1 frame with strict pre-write size enforcement.
pub fn write_frame<W: Write>(
    writer: &mut W,
    kind: FrameKind,
    payload: &[u8],
    max_bytes: usize,
    tier: RetryTier,
    skip_embedded_media: bool,
) -> Result<(), SandboxError> {
    write_frame_header(
        writer,
        kind,
        payload.len(),
        max_bytes,
        tier,
        skip_embedded_media,
    )?;
    writer.write_all(payload).map_err(|err| SandboxError {
        kind: SandboxFailureKind::WorkerCrashed,
        detail: format!("failed writing IPC frame payload: {err}"),
        exit_status: None,
        tier,
        skip_embedded_media,
    })?;
    writer.flush().map_err(|err| SandboxError {
        kind: SandboxFailureKind::WorkerCrashed,
        detail: format!("failed flushing IPC stream: {err}"),
        exit_status: None,
        tier,
        skip_embedded_media,
    })
}

/// Streams a `postcard`-serialized value as a length-prefixed `RXSB` v1 frame without intermediate payload allocation.
pub fn write_postcard_frame<W: Write, T: Serialize>(
    writer: &mut W,
    kind: FrameKind,
    value: &T,
    max_bytes: usize,
    tier: RetryTier,
    skip_embedded_media: bool,
) -> Result<(), SandboxError> {
    let payload_len =
        postcard::serialize_with_flavor(value, CountingFlavor::default()).map_err(|err| {
            SandboxError {
                kind: SandboxFailureKind::ProtocolViolation,
                detail: format!("failed measuring IPC frame payload: {err}"),
                exit_status: None,
                tier,
                skip_embedded_media,
            }
        })?;
    write_frame_header(
        writer,
        kind,
        payload_len,
        max_bytes,
        tier,
        skip_embedded_media,
    )?;
    let mut buf_writer = BufWriter::with_capacity(64 * 1024, writer);
    let mut io_err: Option<std::io::Error> = None;
    let io_flavor = IoFlavor::new(&mut buf_writer, &mut io_err);
    if let Err(err) = postcard::serialize_with_flavor(value, io_flavor) {
        let detail = if let Some(captured) = io_err.take() {
            format!("failed writing streaming IPC frame payload: {captured}")
        } else {
            format!("failed streaming IPC frame payload: {err}")
        };
        return Err(SandboxError {
            kind: SandboxFailureKind::WorkerCrashed,
            detail,
            exit_status: None,
            tier,
            skip_embedded_media,
        });
    }
    buf_writer.flush().map_err(|err| SandboxError {
        kind: SandboxFailureKind::WorkerCrashed,
        detail: format!("failed flushing streaming IPC stream: {err}"),
        exit_status: None,
        tier,
        skip_embedded_media,
    })
}

/// Reads and validates a length-prefixed `RXSB` v1 frame BEFORE allocating the payload buffer.
pub fn read_frame<R: Read>(
    reader: &mut R,
    expected_kind: FrameKind,
    max_bytes: usize,
    tier: RetryTier,
    skip_embedded_media: bool,
) -> Result<Vec<u8>, SandboxError> {
    let mut header = [0u8; FRAME_HEADER_BYTES];
    reader.read_exact(&mut header).map_err(|err| SandboxError {
        kind: SandboxFailureKind::ProtocolViolation,
        detail: format!("failed reading IPC frame header: {err}"),
        exit_status: None,
        tier,
        skip_embedded_media,
    })?;

    if header[0..4] != FRAME_MAGIC {
        return Err(SandboxError {
            kind: SandboxFailureKind::ProtocolViolation,
            detail: "invalid IPC frame magic".to_owned(),
            exit_status: None,
            tier,
            skip_embedded_media,
        });
    }
    let version = u16::from_le_bytes([header[4], header[5]]);
    if version != FRAME_VERSION {
        return Err(SandboxError {
            kind: SandboxFailureKind::ProtocolViolation,
            detail: format!("unsupported IPC frame version {version}"),
            exit_status: None,
            tier,
            skip_embedded_media,
        });
    }
    let kind_raw = u16::from_le_bytes([header[6], header[7]]);
    if FrameKind::from_u16(kind_raw) != Some(expected_kind) {
        return Err(SandboxError {
            kind: SandboxFailureKind::ProtocolViolation,
            detail: format!("unexpected IPC frame kind {kind_raw}"),
            exit_status: None,
            tier,
            skip_embedded_media,
        });
    }
    let payload_len = usize::try_from(u32::from_le_bytes([
        header[8], header[9], header[10], header[11],
    ]))
    .unwrap_or(usize::MAX);
    if payload_len > max_bytes {
        return Err(SandboxError {
            kind: SandboxFailureKind::ProtocolViolation,
            detail: format!("IPC payload length {payload_len} exceeds limit {max_bytes}"),
            exit_status: None,
            tier,
            skip_embedded_media,
        });
    }

    let mut payload = vec![0u8; payload_len];
    reader
        .read_exact(&mut payload)
        .map_err(|err| SandboxError {
            kind: SandboxFailureKind::ProtocolViolation,
            detail: format!("truncated IPC frame payload: {err}"),
            exit_status: None,
            tier,
            skip_embedded_media,
        })?;
    Ok(payload)
}

#[cfg(test)]
mod tests {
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
}
