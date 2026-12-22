#![deny(unsafe_code)]

//! Cross-platform installation, payload verification, and optional OS document-type registration
//! for `Rocx` (Windows, Linux, and macOS).

pub mod backend;
pub mod catalog;
pub mod engine;
pub mod error;
pub mod manifest;
pub mod payload;
pub mod platform;
pub mod shortcuts;
pub mod templates;

use std::path::Path;

pub use backend::{
    AssociationApplyOutcome, InstallOptions, InstallPaths, InstallProgressEvent, InstallReport,
    InstallStatus, ModifyAssociationsOptions, PlatformKind, SystemBackend, UninstallOptions,
};
pub use catalog::{
    ASSOCIATION_CATALOG, AssociationGroup, AssociationPreset, AssociationSelection,
    DocumentAssociationSpec, ExtraFileAssociation, InstallIdentity, MACOS_IMPORTED_UTIS,
    MacosImportedUtiSpec, MacosTypeRole, spec_for_format, spec_for_token,
};
pub use engine::{InstallEngine, validate_install_dir};
pub use error::InstallError;
pub use manifest::{
    INSTALL_MANIFEST_FILENAME, InstallManifest, InstallScope, InstalledFileRecord,
    MANIFEST_SCHEMA_VERSION,
};
pub use payload::{
    MAX_PAYLOAD_FILES, MAX_PAYLOAD_ZIP_BYTES, MAX_SINGLE_FILE_BYTES, PAYLOAD_FOOTER_LEN,
    PAYLOAD_TRAILER_MAGIC, PayloadPackEntry, PayloadSource, append_embedded_payload,
    extract_payload_verified, pack_payload_zip, read_embedded_payload_zip,
    resolve_default_payload_source, sha256_hex_of_file, validate_relative_payload_path,
};
pub use platform::NativeBackend;

/// Queries the currently registered per-user OS document associations for the running Rocx binary.
pub fn query_current_user_associations(
    identity: InstallIdentity,
    desktop_exe_override: Option<&Path>,
) -> Result<AssociationSelection, InstallError> {
    let engine = InstallEngine::new(identity, NativeBackend::default());
    let paths = engine.resolve_paths(InstallScope::User, None)?;
    let desktop_exe = match desktop_exe_override {
        Some(p) => p.to_path_buf(),
        None => engine
            .backend()
            .desktop_executable_path(engine.identity(), &paths.install_dir),
    };
    engine.backend().query_registered_associations(
        engine.identity(),
        InstallScope::User,
        &desktop_exe,
    )
}

/// Applies per-user OS document associations for `desktop_exe_override` (used by Rocx Settings).
pub fn apply_current_user_associations(
    identity: InstallIdentity,
    desktop_exe_override: Option<&Path>,
    selection: AssociationSelection,
) -> Result<InstallReport, InstallError> {
    let engine = InstallEngine::new(identity, NativeBackend::default());
    engine.modify_associations(&ModifyAssociationsOptions {
        scope: InstallScope::User,
        install_dir: None,
        desktop_exe_override: desktop_exe_override.map(Path::to_path_buf),
        associations: selection,
        dry_run: false,
    })
}

/// Opens the OS Default Apps settings UI for per-user associations (Windows only).
pub fn open_current_user_default_apps_settings(
    identity: InstallIdentity,
) -> Result<(), InstallError> {
    let engine = InstallEngine::new(identity, NativeBackend::default());
    engine.open_os_default_apps_settings(InstallScope::User)
}

#[cfg(test)]
mod tests;
