#![deny(unsafe_code)]

//! UniFFI + JNI FFI bridge exposing the pure-Rust `Rocx` L0–L6 engine to Android Kotlin apps.

uniffi::setup_scaffolding!();

pub mod bitmap_jni;
pub mod chrome_bridge;
pub mod document;
pub mod edition_bridge;
pub mod error;
pub mod input_bridge;
pub mod policy_bridge;
pub mod proofing_recovery_bridge;
pub mod runtime;
pub mod sandbox_bridge;

pub use chrome_bridge::{
    AndroidChromeSlot, AndroidClassicMenu, AndroidClassicMenuEntry, AndroidClassicToolbar,
    AndroidRibbonGroup, AndroidRibbonTab,
};
pub use document::{
    AndroidDocumentHandle, AndroidDocumentSummary, AndroidHitTestResult, AndroidPageMetrics,
    AndroidSlotSnapshot, AndroidTileRequest, AndroidTileResult,
};
pub use edition_bridge::{
    AndroidEditionActionDescriptor, AndroidEditionActionField, AndroidEditionActionOutcome,
    AndroidEditionLicensePrompt, AndroidEditionSelectOption,
};
pub use error::AndroidFfiError;
pub use input_bridge::{AndroidClipboardData, AndroidPageRect, AndroidSelectionState};
pub use policy_bridge::{AndroidAuditRecord, AndroidAuditSink, AndroidPolicyConfig};
pub use proofing_recovery_bridge::{
    AndroidProofPackFile, AndroidProofPackSpec, AndroidRecoverableDraft,
};
pub use runtime::{AndroidAppRuntime, AndroidEditionBadge, AndroidEditionInfo};
pub use sandbox_bridge::AndroidSandboxTransport;

/// Processes one framed `RXSB` v1 sandbox worker request and returns a framed `RXSB` v1 response.
#[uniffi::export]
pub fn process_worker_frame(request_frame: Vec<u8>) -> Result<Vec<u8>, AndroidFfiError> {
    sandbox_bridge::execute_worker_frame_bytes(&request_frame)
        .map_err(AndroidFfiError::invalid_input)
}

#[cfg(test)]
mod tests;
