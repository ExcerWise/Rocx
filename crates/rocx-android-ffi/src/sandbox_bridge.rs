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
mod tests;
