//! Reusable worker request dispatch and document import execution.

use std::path::PathBuf;

use rocx_contracts::ResourceLimits;
use rocx_io::{
    FormatId, FormatRegistry, ImportOptions, IoError, SecretCredential, TemplateOpenMode,
};

use crate::embedded::sanitize_embedded_elements;
#[cfg(feature = "test-probes")]
use crate::protocol::SelfTestKind;
use crate::protocol::{
    WorkerErrorPayload, WorkerImportPayload, WorkerPassword, WorkerRequest, WorkerResponse,
};

struct ImportDocumentParams {
    format: FormatId,
    raw_bytes: Vec<u8>,
    limits: ResourceLimits,
    template_open_mode: TemplateOpenMode,
    is_global_normal: bool,
    skip_embedded_media: bool,
    source_file_name: Option<String>,
    password: Option<WorkerPassword>,
}

fn import_document_with_registry(
    params: ImportDocumentParams,
    registry: &FormatRegistry,
) -> WorkerResponse {
    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let opts = ImportOptions {
            limits: params.limits,
            template_open_mode: params.template_open_mode,
            source_path: params.source_file_name.map(PathBuf::from),
            is_global_normal: params.is_global_normal,
            password: params
                .password
                .map(|pw| SecretCredential::new(pw.as_str())),
            ..ImportOptions::default()
        };
        let mut imported = registry.import_bytes(&params.format, &params.raw_bytes, &opts)?;
        drop(params.raw_bytes);
        let sanitized = sanitize_embedded_elements(
            &mut imported.package,
            params.skip_embedded_media,
            &mut imported.warnings,
        );
        Ok::<_, IoError>(WorkerImportPayload {
            package: imported.package,
            format: imported.format,
            warnings: imported.warnings,
            lossy_source: imported.lossy_source,
            predecoded_media: sanitized.predecoded_media,
            preprobed_media: sanitized.preprobed_media,
            validated_embedded_fonts: sanitized.validated_embedded_fonts,
        })
    }));
    match outcome {
        Ok(Ok(payload)) => WorkerResponse::Ok(Box::new(payload)),
        Ok(Err(err)) => WorkerResponse::Err(WorkerErrorPayload {
            message: err.to_string(),
            panicked: false,
        }),
        Err(_) => WorkerResponse::Err(WorkerErrorPayload {
            message: "sandbox failed while decoding document".to_owned(),
            panicked: true,
        }),
    }
}

/// Executes one [`WorkerRequest`] against the provided [`FormatRegistry`].
#[must_use]
pub fn handle_import_with_registry(
    req: WorkerRequest,
    registry: &FormatRegistry,
) -> WorkerResponse {
    match req {
        WorkerRequest::ImportDocument {
            format,
            raw_bytes,
            limits,
            template_open_mode,
            is_global_normal,
            skip_embedded_media,
            source_file_name,
            password,
            capability_token: _,
        } => import_document_with_registry(
            ImportDocumentParams {
                format,
                raw_bytes,
                limits: *limits,
                template_open_mode,
                is_global_normal,
                skip_embedded_media,
                source_file_name,
                password,
            },
            registry,
        ),
        #[cfg(feature = "test-probes")]
        WorkerRequest::SelfTest(probe) => run_self_test_probe(probe),
    }
}

/// Executes one [`WorkerRequest`], resolving the [`FormatRegistry`] from the capability token and
/// password presence before importing.
#[must_use]
pub fn handle_import_with_registry_resolver<F>(
    req: WorkerRequest,
    resolve_registry: F,
) -> WorkerResponse
where
    F: FnOnce(Option<&[u8]>, bool) -> Result<FormatRegistry, String>,
{
    match req {
        WorkerRequest::ImportDocument {
            format,
            raw_bytes,
            limits,
            template_open_mode,
            is_global_normal,
            skip_embedded_media,
            source_file_name,
            password,
            mut capability_token,
        } => {
            let resolved = resolve_registry(capability_token.as_deref(), password.is_some());
            if let Some(tok) = capability_token.as_mut() {
                tok.fill(0);
            }
            match resolved {
                Ok(registry) => import_document_with_registry(
                    ImportDocumentParams {
                        format,
                        raw_bytes,
                        limits: *limits,
                        template_open_mode,
                        is_global_normal,
                        skip_embedded_media,
                        source_file_name,
                        password,
                    },
                    &registry,
                ),
                Err(message) => WorkerResponse::Err(WorkerErrorPayload {
                    message,
                    panicked: false,
                }),
            }
        }
        #[cfg(feature = "test-probes")]
        WorkerRequest::SelfTest(probe) => run_self_test_probe(probe),
    }
}

#[cfg(feature = "test-probes")]
fn run_self_test_probe(probe: SelfTestKind) -> WorkerResponse {
    match probe {
        SelfTestKind::AttemptFileRead(path) => match std::fs::read(&path) {
            Ok(bytes) => WorkerResponse::SelfTestResult {
                blocked: false,
                detail: format!("unexpectedly read {} bytes", bytes.len()),
            },
            Err(err) => WorkerResponse::SelfTestResult {
                blocked: true,
                detail: err.to_string(),
            },
        },
        SelfTestKind::AttemptFileMetadata(path) => match std::fs::metadata(&path) {
            Ok(meta) => WorkerResponse::SelfTestResult {
                blocked: false,
                detail: format!("unexpectedly read metadata (len={})", meta.len()),
            },
            Err(err) => WorkerResponse::SelfTestResult {
                blocked: true,
                detail: err.to_string(),
            },
        },
        SelfTestKind::AttemptReadEnvVar(name) => match std::env::var_os(&name) {
            Some(val) => WorkerResponse::SelfTestResult {
                blocked: false,
                detail: format!("unexpectedly observed env var ({} bytes)", val.len()),
            },
            None => WorkerResponse::SelfTestResult {
                blocked: true,
                detail: "environment variable absent".to_owned(),
            },
        },
        SelfTestKind::AttemptFileWrite(path) => match std::fs::write(&path, b"sandbox-escape") {
            Ok(()) => WorkerResponse::SelfTestResult {
                blocked: false,
                detail: "unexpectedly wrote file".to_owned(),
            },
            Err(err) => WorkerResponse::SelfTestResult {
                blocked: true,
                detail: err.to_string(),
            },
        },
        SelfTestKind::AttemptTcpConnect(port) => {
            let addr = std::net::SocketAddr::from(([127, 0, 0, 1], port));
            match std::net::TcpStream::connect_timeout(&addr, std::time::Duration::from_millis(500))
            {
                Ok(_) => WorkerResponse::SelfTestResult {
                    blocked: false,
                    detail: "unexpectedly connected to loopback TCP listener".to_owned(),
                },
                Err(err) => WorkerResponse::SelfTestResult {
                    blocked: true,
                    detail: err.to_string(),
                },
            }
        }
        SelfTestKind::AttemptSpawnChild => {
            let cmd = if cfg!(windows) { "cmd.exe" } else { "/bin/sh" };
            match std::process::Command::new(cmd).arg("--help").output() {
                Ok(out) => WorkerResponse::SelfTestResult {
                    blocked: false,
                    detail: format!("unexpectedly spawned child: {:?}", out.status),
                },
                Err(err) => WorkerResponse::SelfTestResult {
                    blocked: true,
                    detail: err.to_string(),
                },
            }
        }
        SelfTestKind::InfiniteLoop => loop {
            std::hint::spin_loop();
        },
        SelfTestKind::StackOverflow => {
            #[allow(unconditional_recursion)]
            fn recurse(depth: usize) -> usize {
                let buf = std::hint::black_box([depth as u8; 4096]);
                usize::from(buf[0]).wrapping_add(recurse(depth.wrapping_add(1)))
            }
            let _ = std::hint::black_box(recurse(1));
            WorkerResponse::SelfTestResult {
                blocked: false,
                detail: "recursion returned".to_owned(),
            }
        }
        SelfTestKind::RunawayAllocation(chunk_bytes) => {
            let mut slabs: Vec<Vec<u8>> = Vec::new();
            let size = chunk_bytes.max(1024 * 1024);
            loop {
                let mut slab = vec![0xA5u8; size];
                slab[0] = 1;
                slab[size - 1] = 2;
                slabs.push(std::hint::black_box(slab));
            }
        }
    }
}

#[cfg(test)]
mod tests;
