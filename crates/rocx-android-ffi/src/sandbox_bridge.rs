//! Sandboxed worker IPC framing, callback transport adapter, and Android isolated-service bridge.

use std::io::Cursor;
use std::sync::Arc;

use rocx_io::{FormatRegistry, ImportOptions};
use rocx_sandbox::{
    FrameKind, RetryTier, SandboxError, SandboxFailureKind, SandboxPolicy, SandboxWorkerTransport,
    WorkerRequest, handle_import_with_registry, read_frame, write_frame, write_postcard_frame,
};

use crate::error::AndroidFfiError;

const MAX_WORKER_IPC_BYTES: usize = 512 * 1024 * 1024;

/// Callback interface implemented in Kotlin to route untrusted document decoding
/// to an Android `android:isolatedProcess="true"` service.
#[uniffi::export(callback_interface)]
pub trait AndroidSandboxTransport: Send + Sync {
    /// Executes one framed `RXSB` v1 [`FrameKind::Request`] buffer inside the isolated worker
    /// and returns one framed `RXSB` v1 [`FrameKind::Response`] buffer.
    fn execute_request(
        &self,
        request_frame: Vec<u8>,
        extra_args: Vec<String>,
        wall_timeout_ms: u64,
        max_memory_bytes: u64,
        max_response_bytes: u64,
    ) -> Result<Vec<u8>, AndroidFfiError>;
}

/// [`SandboxWorkerTransport`] adapter bridging [`rocx_sandbox::SandboxedDocumentLoader`] to Kotlin.
pub struct AndroidSandboxTransportAdapter {
    inner: Arc<dyn AndroidSandboxTransport>,
}

impl AndroidSandboxTransportAdapter {
    /// Wraps a Kotlin [`AndroidSandboxTransport`] callback.
    #[must_use]
    pub fn new(inner: Box<dyn AndroidSandboxTransport>) -> Self {
        Self {
            inner: Arc::from(inner),
        }
    }
}

impl SandboxWorkerTransport for AndroidSandboxTransportAdapter {
    fn execute_request(
        &self,
        encoded_request: &[u8],
        extra_args: &[String],
        _opts: &ImportOptions,
        policy: &SandboxPolicy,
    ) -> Result<Vec<u8>, SandboxError> {
        let mut request_frame = Vec::with_capacity(encoded_request.len().saturating_add(16));
        write_frame(
            &mut request_frame,
            FrameKind::Request,
            encoded_request,
            policy.max_ipc_request_bytes,
            policy.tier,
            policy.skip_embedded_media,
        )?;

        let wall_timeout_ms = u64::try_from(policy.wall_timeout.as_millis()).unwrap_or(u64::MAX);
        let max_response_bytes = u64::try_from(policy.max_ipc_response_bytes).unwrap_or(u64::MAX);
        let resp_frame = self
            .inner
            .execute_request(
                request_frame,
                extra_args.to_vec(),
                wall_timeout_ms,
                policy.os_limits.max_memory_bytes,
                max_response_bytes,
            )
            .map_err(|err| SandboxError {
                kind: SandboxFailureKind::WorkerIoError,
                detail: err.to_string(),
                exit_status: None,
                tier: policy.tier,
                skip_embedded_media: policy.skip_embedded_media,
            })?;

        let mut cursor = Cursor::new(&resp_frame);
        let payload = read_frame(
            &mut cursor,
            FrameKind::Response,
            policy.max_ipc_response_bytes,
            policy.tier,
            policy.skip_embedded_media,
        )?;
        let consumed = usize::try_from(cursor.position()).unwrap_or(usize::MAX);
        if consumed != resp_frame.len() {
            return Err(SandboxError {
                kind: SandboxFailureKind::ProtocolViolation,
                detail: format!(
                    "trailing {} bytes after sandbox response frame",
                    resp_frame.len().saturating_sub(consumed)
                ),
                exit_status: None,
                tier: policy.tier,
                skip_embedded_media: policy.skip_embedded_media,
            });
        }
        Ok(payload)
    }
}

/// Decodes one `RXSB` v1 [`FrameKind::Request`] frame, imports the untrusted document using
/// built-in codecs, and encodes the [`FrameKind::Response`] frame.
pub fn execute_worker_frame_bytes(frame_bytes: &[u8]) -> Result<Vec<u8>, String> {
    if frame_bytes.len() > MAX_WORKER_IPC_BYTES {
        return Err(format!(
            "worker request frame {} bytes exceeds maximum {MAX_WORKER_IPC_BYTES}",
            frame_bytes.len()
        ));
    }

    let mut cursor = Cursor::new(frame_bytes);
    let mut req_payload = read_frame(
        &mut cursor,
        FrameKind::Request,
        MAX_WORKER_IPC_BYTES,
        RetryTier::Standard,
        false,
    )
    .map_err(|err| err.to_string())?;

    let consumed = usize::try_from(cursor.position()).unwrap_or(usize::MAX);
    if consumed != frame_bytes.len() {
        req_payload.fill(0);
        return Err(format!(
            "unexpected {} trailing bytes after worker request frame",
            frame_bytes.len().saturating_sub(consumed)
        ));
    }

    let req_res = postcard::from_bytes::<WorkerRequest>(&req_payload);
    req_payload.fill(0);
    let req = req_res.map_err(|err| format!("failed to deserialize worker request: {err}"))?;

    let registry = FormatRegistry::with_builtin_codecs();
    let resp = handle_import_with_registry(req, &registry);

    let mut out = Vec::new();
    write_postcard_frame(
        &mut out,
        FrameKind::Response,
        &resp,
        MAX_WORKER_IPC_BYTES,
        RetryTier::Standard,
        false,
    )
    .map_err(|err| err.to_string())?;
    Ok(out)
}

#[cfg(target_os = "android")]
mod android_jni {
    use jni::EnvUnowned;
    use jni::errors::ThrowRuntimeExAndDefault;
    use jni::jni_str;
    use jni::objects::{JByteArray, JClass};
    use jni::strings::JNIString;

    use super::execute_worker_frame_bytes;

    /// JNI entry point invoked inside Android's `isolatedProcess` service to process one
    /// `RXSB` v1 request frame and return a framed `RXSB` v1 response.
    #[allow(unsafe_code)]
    #[unsafe(no_mangle)]
    pub extern "system" fn Java_dev_rocx_sandbox_IsolatedWorkerBridge_nativeProcessFrame<'local>(
        mut unowned_env: EnvUnowned<'local>,
        _class: JClass<'local>,
        request_frame: JByteArray<'local>,
    ) -> JByteArray<'local> {
        unowned_env
            .with_env(|env| -> Result<JByteArray<'local>, jni::errors::Error> {
                let req_bytes = env.convert_byte_array(&request_frame)?;
                let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    execute_worker_frame_bytes(&req_bytes)
                }));
                let resp_bytes = match result {
                    Ok(Ok(bytes)) => bytes,
                    Ok(Err(msg)) => {
                        let _ = env.throw_new(
                            jni_str!("java/lang/IllegalArgumentException"),
                            JNIString::from(msg),
                        );
                        return Ok(JByteArray::default());
                    }
                    Err(_) => {
                        let _ = env.throw_new(
                            jni_str!("java/lang/RuntimeException"),
                            jni_str!("isolated sandbox worker panicked while processing frame"),
                        );
                        return Ok(JByteArray::default());
                    }
                };
                env.byte_array_from_slice(&resp_bytes)
            })
            .resolve::<ThrowRuntimeExAndDefault>()
    }
}

#[cfg(test)]
mod tests {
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
}
