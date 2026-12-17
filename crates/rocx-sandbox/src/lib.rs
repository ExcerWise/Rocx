#![forbid(unsafe_code)]

//! Out-of-process sandboxed document loading supervisor, embedded element sanitizer, and binary IPC.

pub mod embedded;
pub mod error;
pub mod limits;
pub mod loader;
pub mod protocol;
pub mod worker_dispatch;

pub use embedded::{SanitizedEmbeddedArtifacts, sanitize_embedded_elements};
pub use error::{SandboxError, SandboxFailureKind};
pub use limits::{RetryTier, SandboxPolicy};
pub use loader::{
    SandboxWorkerTransport, SandboxedDocumentLoader, SandboxedImportResult,
    WorkerCapabilityProvider, WorkerSpawnAuth,
};
pub use protocol::{
    FrameKind, ValidatedEmbeddedFont, WorkerErrorPayload, WorkerImportPayload, WorkerPassword,
    WorkerRequest, WorkerResponse, read_frame, write_frame, write_postcard_frame,
};
pub use worker_dispatch::{handle_import_with_registry, handle_import_with_registry_resolver};

#[cfg(feature = "test-probes")]
pub use protocol::SelfTestKind;

#[cfg(test)]
mod tests;
