use std::collections::BTreeMap;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::backend::SystemBackend as _;
use crate::catalog::{AssociationPreset, AssociationSelection, InstallIdentity};
use crate::manifest::InstallScope;

use super::LinuxBackend;

#[test]
fn linux_backend_applies_queries_and_restores_xdg_registrations() {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = std::env::temp_dir().join(format!("rocx-linux-backend-{nanos}"));
    let backend = LinuxBackend::with_test_root(root.clone());
    let id = InstallIdentity::community("0.1.0");
    let paths = backend.default_paths(&id, InstallScope::User).unwrap();
    std::fs::create_dir_all(&paths.install_dir).unwrap();
    let exe = backend.desktop_executable_path(&id, &paths.install_dir);
    std::fs::write(&exe, b"elf").unwrap();
    std::fs::write(backend.cli_executable_path(&id, &paths.install_dir), b"cli").unwrap();

    let icons_src = paths.install_dir.join("icons");
    std::fs::create_dir_all(&icons_src).unwrap();
    std::fs::write(icons_src.join("rocx-32.png"), b"png32").unwrap();
    std::fs::write(icons_src.join("rocx.svg"), b"<svg/>").unwrap();

    let shortcuts = backend
        .create_shortcuts_and_links(&id, InstallScope::User, &paths.install_dir, true)
        .unwrap();
    assert!(
        shortcuts
            .iter()
            .any(|p| p.ends_with("dev.hefaistos68.rocx.desktop"))
    );

    assert!(
        backend
            .update_path(InstallScope::User, &paths.cli_link_dir, true)
            .unwrap()
    );
    let profile_txt =
        std::fs::read_to_string(root.join("user").join("home").join(".profile")).unwrap();
    assert!(profile_txt.contains(&paths.cli_link_dir.to_string_lossy().to_string()));

    // Seed an existing default handler for PDF to test preservation & restore.
    let mimeapps_path = root.join("user").join("config").join("mimeapps.list");
    std::fs::create_dir_all(mimeapps_path.parent().unwrap()).unwrap();
    std::fs::write(
        &mimeapps_path,
        "[Default Applications]\napplication/pdf=org.gnome.Evince.desktop\n",
    )
    .unwrap();

    let sel = AssociationSelection::parse_cli_spec("docx,pdf").unwrap();
    let outcome = backend
        .apply_associations(
            &id,
            InstallScope::User,
            &paths.install_dir,
            &exe,
            &sel,
            &BTreeMap::new(),
        )
        .unwrap();
    let queried = backend
        .query_registered_associations(&id, InstallScope::User, &exe)
        .unwrap();
    assert_eq!(queried, sel);

    backend
        .remove_associations(
            &id,
            InstallScope::User,
            &paths.install_dir,
            &outcome.previous_handlers,
        )
        .unwrap();
    let restored = std::fs::read_to_string(&mimeapps_path).unwrap();
    assert!(restored.contains("application/pdf=org.gnome.Evince.desktop"));
    assert!(!restored.contains("dev.hefaistos68.rocx.desktop"));

    let after_remove = backend
        .query_registered_associations(&id, InstallScope::User, &exe)
        .unwrap();
    assert_eq!(
        after_remove,
        AssociationSelection::from_preset(AssociationPreset::None)
    );

    backend
        .remove_shortcuts_and_links(&id, InstallScope::User, &paths.install_dir, &shortcuts)
        .unwrap();
    assert!(
        !backend
            .update_path(InstallScope::User, &paths.cli_link_dir, false)
            .unwrap()
    );

    // Additional LinuxBackend edge cases: empty selection, system scope, running_processes, uninstall no-ops.
    assert!(
        backend
            .running_processes_in_dir(&id, &paths.install_dir)
            .unwrap()
            .is_empty()
    );
    let empty_out = backend
        .apply_associations(
            &id,
            InstallScope::User,
            &paths.install_dir,
            &exe,
            &AssociationSelection::empty(),
            &BTreeMap::new(),
        )
        .unwrap();
    assert!(!empty_out.requires_os_default_apps_confirmation);
    backend
        .register_uninstall_entry(&id, InstallScope::User, &paths.install_dir, 100)
        .unwrap();
    backend
        .remove_uninstall_entry(&id, InstallScope::User)
        .unwrap();
    assert!(
        backend
            .open_os_default_apps_settings(&id, InstallScope::User)
            .is_err()
    );
    assert!(backend.schedule_self_delete(&exe).is_ok());
    let sys_paths = backend.default_paths(&id, InstallScope::System).unwrap();
    assert!(sys_paths.install_dir.to_string_lossy().contains("system"));
    assert!(
        !backend
            .update_path(InstallScope::System, &sys_paths.cli_link_dir, true)
            .unwrap()
    );
    assert!(
        backend
            .update_path(InstallScope::User, &paths.cli_link_dir, true)
            .unwrap()
    );
    assert!(
        !backend
            .update_path(InstallScope::User, &paths.cli_link_dir, false)
            .unwrap()
    );

    // Cover hicolor PNG/SVG staging and desktop shortcut creation/removal.
    let icons_dir = paths.install_dir.join("icons");
    std::fs::create_dir_all(&icons_dir).unwrap();
    std::fs::write(icons_dir.join("rocx-16.png"), b"png16").unwrap();
    std::fs::write(icons_dir.join("rocx.svg"), b"<svg/>").unwrap();
    std::fs::write(paths.install_dir.join(id.desktop_exe_name(false)), b"bin").unwrap();
    let created = backend
        .create_shortcuts_and_links(&id, InstallScope::User, &paths.install_dir, true)
        .unwrap();
    let expected_png = format!("{}.png", id.bundle_id);
    let expected_svg = format!("{}.svg", id.bundle_id);
    assert!(created.iter().any(|p| p.ends_with(&expected_png)));
    assert!(created.iter().any(|p| p.ends_with(&expected_svg)));
    backend
        .remove_shortcuts_and_links(&id, InstallScope::User, &paths.install_dir, &created)
        .unwrap();

    let _ = std::fs::remove_dir_all(&root);
}
