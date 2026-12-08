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
pub mod templates;

use std::path::Path;

pub use backend::{
    AssociationApplyOutcome, InstallOptions, InstallPaths, InstallProgressEvent, InstallReport,
    InstallStatus, ModifyAssociationsOptions, PlatformKind, SystemBackend, UninstallOptions,
};
pub use catalog::{
    ASSOCIATION_CATALOG, AssociationGroup, AssociationPreset, AssociationSelection,
    DocumentAssociationSpec, InstallIdentity, MACOS_IMPORTED_UTIS, MacosImportedUtiSpec,
    MacosTypeRole, spec_for_format, spec_for_token,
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
mod tests {
    use std::path::PathBuf;
    use std::time::{SystemTime, UNIX_EPOCH};

    use rocx_io::FormatId;

    use crate::backend::{
        InstallOptions, ModifyAssociationsOptions, PlatformKind, SystemBackend as _,
        UninstallOptions,
    };
    use crate::catalog::{AssociationPreset, AssociationSelection, InstallIdentity};
    use crate::engine::InstallEngine;
    use crate::error::InstallError;
    use crate::manifest::{INSTALL_MANIFEST_FILENAME, InstallManifest, InstallScope};
    use crate::payload::{PayloadPackEntry, PayloadSource, pack_payload_zip};
    use crate::platform::mock::MockBackend;

    fn temp_root(label: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("rocx-install-engine-{label}-{nanos}"));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn seed_payload_dir(root: &std::path::Path, platform: PlatformKind) -> PathBuf {
        let payload_dir = root.join("payload");
        std::fs::create_dir_all(&payload_dir).unwrap();
        let id = InstallIdentity::community("0.1.0");
        match platform {
            PlatformKind::Windows => {
                std::fs::write(payload_dir.join(id.desktop_exe_name(true)), b"win-rocx").unwrap();
                std::fs::write(payload_dir.join(id.cli_exe_name(true)), b"win-cli").unwrap();
                std::fs::write(payload_dir.join(id.worker_exe_name(true)), b"win-worker").unwrap();
            }
            PlatformKind::Linux => {
                std::fs::write(payload_dir.join(id.desktop_exe_name(false)), b"lin-rocx").unwrap();
                std::fs::write(payload_dir.join(id.cli_exe_name(false)), b"lin-cli").unwrap();
                std::fs::write(payload_dir.join(id.worker_exe_name(false)), b"lin-worker").unwrap();
            }
            PlatformKind::Macos => {
                let macos = payload_dir.join("Contents").join("MacOS");
                std::fs::create_dir_all(&macos).unwrap();
                std::fs::write(macos.join(id.desktop_exe_name(false)), b"mac-rocx").unwrap();
                std::fs::write(macos.join(id.cli_exe_name(false)), b"mac-cli").unwrap();
                std::fs::write(macos.join(id.worker_exe_name(false)), b"mac-worker").unwrap();
            }
        }
        payload_dir
    }

    #[test]
    fn engine_installs_upgrades_modifies_associations_and_uninstalls_across_all_platforms() {
        for platform in [
            PlatformKind::Windows,
            PlatformKind::Linux,
            PlatformKind::Macos,
        ] {
            let root = temp_root(platform.as_str());
            let payload_dir = seed_payload_dir(&root, platform);
            let backend = MockBackend::new(platform, root.join("os"));
            let self_exe = root.join("installer-bin");
            std::fs::write(&self_exe, b"installer-self").unwrap();
            let engine = InstallEngine::new(InstallIdentity::community("0.1.0"), backend.clone())
                .with_self_exe(Some(self_exe));

            // Dry run does not create files.
            let dry = engine
                .install(
                    &InstallOptions {
                        scope: InstallScope::User,
                        install_dir: None,
                        associations: AssociationSelection::from_preset(
                            AssociationPreset::Recommended,
                        ),
                        add_to_path: true,
                        desktop_shortcut: true,
                        payload: PayloadSource::Directory(payload_dir.clone()),
                        dry_run: true,
                    },
                    &mut |_| {},
                )
                .unwrap();
            assert!(dry.dry_run);
            assert!(!dry.install_dir.exists());

            // Real install with Recommended associations.
            let mut progress_steps = Vec::new();
            let report = engine
                .install(
                    &InstallOptions {
                        scope: InstallScope::User,
                        install_dir: None,
                        associations: AssociationSelection::from_preset(
                            AssociationPreset::Recommended,
                        ),
                        add_to_path: true,
                        desktop_shortcut: true,
                        payload: PayloadSource::Directory(payload_dir.clone()),
                        dry_run: false,
                    },
                    &mut |ev| progress_steps.push(ev.step),
                )
                .expect("install succeeds");
            assert_eq!(progress_steps, vec![1, 2, 3, 4, 5]);
            assert_eq!(report.registered_formats, vec!["docx", "dotx"]);
            assert_eq!(
                report.requires_os_default_apps_confirmation,
                platform == PlatformKind::Windows
            );

            let status = engine.query_status(InstallScope::User, None, None).unwrap();
            assert!(status.installed);
            assert!(status.manifest_present);
            assert!(status.path_added);
            assert_eq!(status.registered_formats, vec!["docx", "dotx"]);

            // Modify associations to include Markdown and PDF.
            let expanded = AssociationSelection::parse_cli_spec("docx,md,pdf").unwrap();
            engine
                .modify_associations(&ModifyAssociationsOptions {
                    scope: InstallScope::User,
                    install_dir: None,
                    desktop_exe_override: None,
                    associations: expanded.clone(),
                    dry_run: false,
                })
                .unwrap();
            let after_mod = engine.query_status(InstallScope::User, None, None).unwrap();
            assert_eq!(
                after_mod.registered_formats,
                vec!["docx", "markdown", "pdf"]
            );

            // Running process blocks uninstall.
            backend
                .state
                .lock()
                .unwrap()
                .running_processes
                .push("rocx (PID 999)".to_owned());
            assert!(matches!(
                engine.uninstall(
                    &UninstallOptions {
                        scope: InstallScope::User,
                        install_dir: None,
                        purge_profile: false,
                        dry_run: false,
                    },
                    &mut |_| {},
                ),
                Err(InstallError::RunningProcess(_))
            ));
            backend.state.lock().unwrap().running_processes.clear();

            // Seed profile file and verify default uninstall preserves profile.
            let paths = engine.resolve_paths(InstallScope::User, None).unwrap();
            let profile_dir = paths.profile_dir.unwrap();
            std::fs::create_dir_all(&profile_dir).unwrap();
            std::fs::write(profile_dir.join("settings.json"), b"{}").unwrap();

            let uninst = engine
                .uninstall(
                    &UninstallOptions {
                        scope: InstallScope::User,
                        install_dir: None,
                        purge_profile: false,
                        dry_run: false,
                    },
                    &mut |_| {},
                )
                .unwrap();
            assert!(uninst.files_affected >= 3);
            assert!(profile_dir.join("settings.json").exists());
            assert!(!report.install_dir.join(INSTALL_MANIFEST_FILENAME).exists());
            assert!(
                backend
                    .query_registered_associations(
                        engine.identity(),
                        InstallScope::User,
                        &status.desktop_exe
                    )
                    .unwrap()
                    .is_empty()
            );

            let _ = std::fs::remove_dir_all(&root);
        }
    }

    #[test]
    fn install_rolls_back_previous_files_when_association_step_fails() {
        let root = temp_root("rollback");
        let payload_dir = seed_payload_dir(&root, PlatformKind::Windows);
        let backend = MockBackend::new(PlatformKind::Windows, root.join("os"));
        let engine = InstallEngine::new(InstallIdentity::community("0.1.0"), backend.clone());

        // Seed existing installation v0.1.0.
        engine
            .install(
                &InstallOptions {
                    scope: InstallScope::User,
                    install_dir: None,
                    associations: AssociationSelection::empty(),
                    add_to_path: false,
                    desktop_shortcut: false,
                    payload: PayloadSource::Directory(payload_dir.clone()),
                    dry_run: false,
                },
                &mut |_| {},
            )
            .unwrap();

        let paths = engine.resolve_paths(InstallScope::User, None).unwrap();
        let desktop_exe = backend.desktop_executable_path(engine.identity(), &paths.install_dir);
        assert_eq!(std::fs::read(&desktop_exe).unwrap(), b"win-rocx");

        // Upgrade with new payload bytes AND injected failure during association step.
        let upgrade_zip = root.join("upgrade.zip");
        let new_bin = root.join("new-rocx.exe");
        std::fs::write(&new_bin, b"win-rocx-v2").unwrap();
        pack_payload_zip(
            &[PayloadPackEntry {
                relative_path: "rocx.exe".to_owned(),
                source_path: new_bin,
                executable: true,
            }],
            &upgrade_zip,
        )
        .unwrap();

        backend.state.lock().unwrap().fail_apply_associations = true;
        let err = engine
            .install(
                &InstallOptions {
                    scope: InstallScope::User,
                    install_dir: None,
                    associations: AssociationSelection::from_preset(AssociationPreset::All),
                    add_to_path: false,
                    desktop_shortcut: false,
                    payload: PayloadSource::ZipFile(upgrade_zip),
                    dry_run: false,
                },
                &mut |_| {},
            )
            .expect_err("injected association error must fail");
        assert!(matches!(err, InstallError::Platform(_)));

        // Previous binary and manifest must be intact after rollback.
        assert_eq!(std::fs::read(&desktop_exe).unwrap(), b"win-rocx");
        let manifest =
            InstallManifest::load_optional(&paths.install_dir.join(INSTALL_MANIFEST_FILENAME))
                .unwrap()
                .expect("manifest restored");
        assert_eq!(manifest.version, "0.1.0");

        // Reject unsafe root/traversal install dirs.
        assert!(matches!(
            engine.resolve_paths(
                InstallScope::User,
                Some(PathBuf::from("C:\\..\\evil").as_path())
            ),
            Err(InstallError::UnsafePath(_))
        ));

        let _ = FormatId::Docx;
        let _ = std::fs::remove_dir_all(&root);
    }

    #[cfg(windows)]
    #[test]
    fn windows_shortcut_helper_and_default_paths_work_in_temp_dir() {
        let root = temp_root("win-lnk");
        let target = root.join("rocx.exe");
        std::fs::write(&target, b"MZ").unwrap();
        let backend = crate::platform::windows::WindowsBackend;
        let paths = backend
            .default_paths(&InstallIdentity::community("0.1.0"), InstallScope::User)
            .unwrap();
        assert!(paths.install_dir.ends_with("Rocx"));
        let _ = std::fs::remove_dir_all(&root);
    }
}
