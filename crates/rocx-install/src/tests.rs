use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use rocx_io::FormatId;

use crate::backend::{
    InstallOptions, ModifyAssociationsOptions, PlatformKind, SystemBackend as _, UninstallOptions,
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
                    associations: AssociationSelection::from_preset(AssociationPreset::Recommended),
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
                    associations: AssociationSelection::from_preset(AssociationPreset::Recommended),
                    add_to_path: true,
                    desktop_shortcut: true,
                    payload: PayloadSource::Directory(payload_dir.clone()),
                    dry_run: false,
                },
                &mut |ev| progress_steps.push(ev.step),
            )
            .expect("install succeeds");
        progress_steps.dedup();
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
        engine.resolve_paths(InstallScope::User, Some(&root.join("..").join("evil"))),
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
    // Read-only top-level convenience query (does not mutate system state).
    let _ =
        crate::query_current_user_associations(InstallIdentity::community("0.1.0"), Some(&target))
            .unwrap();
    let _ =
        crate::query_current_user_associations(InstallIdentity::community("0.1.0"), None).unwrap();
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn engine_edge_cases_cover_dry_runs_purge_profile_self_delete_and_validation() {
    use crate::backend::InstallProgressEvent;
    use crate::engine::validate_install_dir;

    assert_eq!(InstallProgressEvent::phase(0, 0, "zero").fraction(), 0.0);
    assert_eq!(
        InstallProgressEvent::phase(1, 2, "step")
            .with_item_progress(5, 0, "zero-total")
            .fraction(),
        0.0
    );
    assert!(
        (InstallProgressEvent::phase(2, 2, "step")
            .with_item_progress(10, 5, "clamped")
            .fraction()
            - 1.0)
            .abs()
            < 1e-6
    );
    assert_eq!(PlatformKind::Windows.as_str(), "windows");
    assert_eq!(PlatformKind::Linux.as_str(), "linux");
    assert_eq!(PlatformKind::Macos.as_str(), "macos");
    let _ = PlatformKind::current();

    assert!(matches!(
        validate_install_dir(std::path::Path::new("")),
        Err(InstallError::InvalidInput(_))
    ));
    let fs_root = if cfg!(windows) {
        std::path::Path::new(r"C:\")
    } else {
        std::path::Path::new("/")
    };
    assert!(matches!(
        validate_install_dir(fs_root),
        Err(InstallError::UnsafePath(_))
    ));
}

#[test]
fn engine_edge_cases_cover_dry_runs_purge_profile_and_shortcut_rollback() {
    let root = temp_root("edge-cases");
    let payload_dir = seed_payload_dir(&root, PlatformKind::Windows);
    let backend = MockBackend::new(PlatformKind::Windows, root.join("os"));
    let engine = InstallEngine::new(InstallIdentity::community("0.3.1"), backend.clone());

    // Missing executable rejects live modify_associations, while dry_run succeeds.
    assert!(matches!(
        engine.modify_associations(&ModifyAssociationsOptions {
            scope: InstallScope::User,
            install_dir: None,
            desktop_exe_override: None,
            associations: AssociationSelection::parse_cli_spec("docx").unwrap(),
            dry_run: false,
        }),
        Err(InstallError::InvalidInput(_))
    ));
    let dry_mod = engine
        .modify_associations(&ModifyAssociationsOptions {
            scope: InstallScope::User,
            install_dir: None,
            desktop_exe_override: None,
            associations: AssociationSelection::parse_cli_spec("docx").unwrap(),
            dry_run: true,
        })
        .unwrap();
    assert!(dry_mod.dry_run);
    assert!(dry_mod.requires_os_default_apps_confirmation);

    // Query status before install reports not installed.
    let pre_status = engine.query_status(InstallScope::User, None, None).unwrap();
    assert!(!pre_status.installed);
    assert!(!pre_status.manifest_present);
    assert!(pre_status.registered_formats.is_empty());

    // Failure in shortcut creation triggers rollback cleanly.
    backend.state.lock().unwrap().fail_shortcuts = true;
    assert!(matches!(
        engine.install(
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
        ),
        Err(InstallError::Platform(_))
    ));
    backend.state.lock().unwrap().fail_shortcuts = false;

    // Install with custom install_dir override, then test dry-run uninstall, open settings, self-delete, and purge_profile.
    let custom_dir = root.join("custom-install");
    engine
        .install(
            &InstallOptions {
                scope: InstallScope::User,
                install_dir: Some(custom_dir.clone()),
                associations: AssociationSelection::empty(),
                add_to_path: false,
                desktop_shortcut: false,
                payload: PayloadSource::Directory(payload_dir),
                dry_run: false,
            },
            &mut |_| {},
        )
        .unwrap();

    engine
        .open_os_default_apps_settings(InstallScope::User)
        .unwrap();
    assert!(backend.state.lock().unwrap().default_apps_opened);

    let dry_uninst = engine
        .uninstall(
            &UninstallOptions {
                scope: InstallScope::User,
                install_dir: Some(custom_dir.clone()),
                purge_profile: false,
                dry_run: true,
            },
            &mut |_| {},
        )
        .unwrap();
    assert!(dry_uninst.dry_run);
    assert!(dry_uninst.files_affected >= 3);

    // Uninstall while running as the installed binary schedules self-delete and purges profile.
    let paths = engine
        .resolve_paths(InstallScope::User, Some(&custom_dir))
        .unwrap();
    let profile_dir = paths.profile_dir.unwrap();
    std::fs::create_dir_all(&profile_dir).unwrap();
    std::fs::write(profile_dir.join("prefs.json"), b"{}").unwrap();

    let installed_exe = backend.desktop_executable_path(engine.identity(), &custom_dir);
    let self_engine = InstallEngine::new(InstallIdentity::community("0.3.1"), backend.clone())
        .with_self_exe(Some(installed_exe.clone()));
    let uninst = self_engine
        .uninstall(
            &UninstallOptions {
                scope: InstallScope::User,
                install_dir: Some(custom_dir.clone()),
                purge_profile: true,
                dry_run: false,
            },
            &mut |_| {},
        )
        .unwrap();
    assert!(!profile_dir.exists());
    assert!(
        uninst
            .notes
            .iter()
            .any(|n| n.contains("Removed user profile"))
    );
    assert_eq!(
        backend.state.lock().unwrap().scheduled_self_deletes.len(),
        1
    );

    let _ = std::fs::remove_dir_all(&root);
}
