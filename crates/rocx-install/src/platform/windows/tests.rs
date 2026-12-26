use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use windows_sys::Win32::System::Registry::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, REG_EXPAND_SZ};
use windows_sys::Win32::UI::Shell::{FOLDERID_Desktop, FOLDERID_Programs};

use super::windows_lnk::{
    create_windows_lnk, from_wide_slice, process_image_path, reg_delete_tree, reg_delete_value,
    reg_query_string, reg_set_dword, reg_set_empty_none, reg_set_string_typed, reg_set_sz,
    resolve_user_known_folder, root_hkey, to_wide,
};
use super::{
    WindowsBackend, apply_associations_under, create_shortcuts_in_dirs,
    query_registered_associations_under, register_uninstall_entry_under, remove_associations_under,
    remove_shortcuts_in_dirs, remove_uninstall_entry_under, update_path_under,
};
use crate::backend::{PlatformKind, SystemBackend as _};
use crate::catalog::{AssociationSelection, ExtraFileAssociation, InstallIdentity};
use crate::manifest::InstallScope;

struct EphemeralRegGuard {
    subkey: String,
}

impl Drop for EphemeralRegGuard {
    fn drop(&mut self) {
        let _ = reg_delete_tree(HKEY_CURRENT_USER, &self.subkey);
    }
}

#[test]
fn create_windows_lnk_emits_valid_shell_link_header() {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = std::env::temp_dir().join(format!("rocx-win-lnk-{nanos}"));
    std::fs::create_dir_all(&root).unwrap();
    let target = root.join("rocx.exe");
    let lnk = root.join("Rocx.lnk");
    std::fs::write(&target, b"MZ").unwrap();

    create_windows_lnk(
        &lnk,
        &target,
        Some("--workspace \"C:\\test.workspace\""),
        &root,
        "Rocx Document Editor",
        "dev.hefaistos68.rocx",
    )
    .expect("create COM shell link");
    let bytes = std::fs::read(&lnk).expect("read generated .lnk");
    assert!(bytes.len() > 76);
    assert_eq!(&bytes[0..4], &[0x4C, 0x00, 0x00, 0x00]);

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn windows_backend_paths_process_probe_and_known_folders_work() {
    let backend = WindowsBackend;
    assert_eq!(backend.platform(), PlatformKind::Windows);
    assert_eq!(root_hkey(InstallScope::User), HKEY_CURRENT_USER);
    assert_eq!(root_hkey(InstallScope::System), HKEY_LOCAL_MACHINE);

    let id = InstallIdentity::community("0.3.1");
    let user_paths = backend.default_paths(&id, InstallScope::User).unwrap();
    let sys_paths = backend.default_paths(&id, InstallScope::System).unwrap();
    assert!(user_paths.install_dir.ends_with(&id.app_folder_name));
    assert!(sys_paths.install_dir.ends_with(&id.app_folder_name));
    assert_eq!(
        backend.desktop_executable_path(&id, &user_paths.install_dir),
        user_paths.install_dir.join("rocx.exe")
    );
    assert_eq!(
        backend.cli_executable_path(&id, &user_paths.install_dir),
        user_paths.install_dir.join("rocx-cli.exe")
    );

    let empty_dir = PathBuf::from(r"C:\RocxNonexistentDirForProcessProbe");
    assert!(
        backend
            .running_processes_in_dir(&id, &empty_dir)
            .unwrap()
            .is_empty()
    );

    assert!(process_image_path(std::process::id()).is_some());
    assert!(process_image_path(0).is_none());
    assert!(resolve_user_known_folder(&FOLDERID_Desktop).is_some());
    assert!(resolve_user_known_folder(&FOLDERID_Programs).is_some());

    let w = to_wide("hello");
    assert_eq!(from_wide_slice(&w), "hello");
    assert_eq!(from_wide_slice(&[b'a' as u16, b'b' as u16]), "ab");
}

#[test]
fn windows_registry_helpers_associations_and_uninstall_work_under_isolated_key() {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let prefix = format!("Software\\RocxUnitTestTemp-{}-{nanos}", std::process::id());
    let _guard = EphemeralRegGuard {
        subkey: prefix.clone(),
    };

    // Low-level registry CRUD helpers.
    let kv_key = format!("{prefix}\\KvTest");
    reg_set_sz(HKEY_CURRENT_USER, &kv_key, None, "default-val").unwrap();
    reg_set_string_typed(
        HKEY_CURRENT_USER,
        &kv_key,
        Some("Expand"),
        r"%TEMP%\rocx",
        REG_EXPAND_SZ,
    )
    .unwrap();
    reg_set_dword(HKEY_CURRENT_USER, &kv_key, "Count", 42).unwrap();
    reg_set_empty_none(HKEY_CURRENT_USER, &kv_key, "EmptyFlag").unwrap();

    assert_eq!(
        reg_query_string(HKEY_CURRENT_USER, &kv_key, None).as_deref(),
        Some("default-val")
    );
    assert_eq!(
        reg_query_string(HKEY_CURRENT_USER, &kv_key, Some("Expand")).as_deref(),
        Some(r"%TEMP%\rocx")
    );
    // Non-string DWORD returns None from reg_query_string.
    assert_eq!(
        reg_query_string(HKEY_CURRENT_USER, &kv_key, Some("Count")),
        None
    );
    assert_eq!(
        reg_query_string(HKEY_CURRENT_USER, &format!("{prefix}\\Missing"), None),
        None
    );
    reg_delete_value(HKEY_CURRENT_USER, &kv_key, "Expand");
    assert_eq!(
        reg_query_string(HKEY_CURRENT_USER, &kv_key, Some("Expand")),
        None
    );
    reg_delete_tree(HKEY_CURRENT_USER, &kv_key).unwrap();
    // Deleting already-missing tree is idempotent.
    reg_delete_tree(HKEY_CURRENT_USER, &kv_key).unwrap();

    // Isolated association apply/query/clear/remove with both document, template, and extra specs.
    let mut id = InstallIdentity::community("0.3.1");
    id.extra_associations.push(ExtraFileAssociation {
        extension: "rocxws",
        prog_id_suffix: "Workspace",
        display_name: "Rocx Workspace",
        mime_type: "application/x-rocx-workspace",
        open_arg_prefix: "--workspace",
    });
    id.extra_associations.push(ExtraFileAssociation {
        extension: "rocxplain",
        prog_id_suffix: "Plain",
        display_name: "Rocx Plain",
        mime_type: "application/x-rocx-plain",
        open_arg_prefix: "",
    });
    let install_dir = PathBuf::from(r"C:\RocxTestInstall");
    let desktop_exe = install_dir.join("rocx.exe");
    let sel = AssociationSelection::parse_cli_spec("docx,dotx,pdf").unwrap();

    let outcome = apply_associations_under(
        HKEY_CURRENT_USER,
        &prefix,
        &id,
        &desktop_exe,
        &sel,
        &BTreeMap::new(),
        false,
    )
    .expect("apply isolated associations");
    assert!(outcome.requires_os_default_apps_confirmation);

    let queried = query_registered_associations_under(HKEY_CURRENT_USER, &prefix, &id).unwrap();
    assert_eq!(queried, sel);

    // Clearing associations via empty selection removes capabilities and returns confirmation=false.
    let cleared = apply_associations_under(
        HKEY_CURRENT_USER,
        &prefix,
        &id,
        &desktop_exe,
        &AssociationSelection::empty(),
        &BTreeMap::new(),
        false,
    )
    .unwrap();
    assert!(!cleared.requires_os_default_apps_confirmation);
    assert!(
        query_registered_associations_under(HKEY_CURRENT_USER, &prefix, &id)
            .unwrap()
            .is_empty()
    );

    // Re-apply then remove_associations_under cleans up extra + standard registrations.
    apply_associations_under(
        HKEY_CURRENT_USER,
        &prefix,
        &id,
        &desktop_exe,
        &sel,
        &BTreeMap::new(),
        false,
    )
    .unwrap();
    remove_associations_under(HKEY_CURRENT_USER, &prefix, &id, false).unwrap();
    assert!(
        query_registered_associations_under(HKEY_CURRENT_USER, &prefix, &id)
            .unwrap()
            .is_empty()
    );

    // Isolated Add/Remove Programs entry registration and removal.
    register_uninstall_entry_under(
        HKEY_CURRENT_USER,
        &prefix,
        &id,
        InstallScope::User,
        &install_dir,
        &desktop_exe,
        4096,
    )
    .unwrap();
    let uninst_key = format!(
        "{prefix}\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\{}",
        id.bundle_id
    );
    assert_eq!(
        reg_query_string(HKEY_CURRENT_USER, &uninst_key, Some("DisplayVersion")).as_deref(),
        Some("0.3.1")
    );
    remove_uninstall_entry_under(HKEY_CURRENT_USER, &prefix, &id).unwrap();
    assert_eq!(
        reg_query_string(HKEY_CURRENT_USER, &uninst_key, Some("DisplayVersion")),
        None
    );

    // Isolated PATH add/remove under temp HKCU subkey without broadcasting WM_SETTINGCHANGE.
    let env_key = format!("{prefix}\\Environment");
    assert!(update_path_under(HKEY_CURRENT_USER, &env_key, &install_dir, true, false).unwrap());
    let path_after_add =
        reg_query_string(HKEY_CURRENT_USER, &env_key, Some("Path")).expect("Path written");
    assert!(path_after_add.contains(r"C:\RocxTestInstall"));
    assert!(!update_path_under(HKEY_CURRENT_USER, &env_key, &install_dir, false, false).unwrap());
    let path_after_rm =
        reg_query_string(HKEY_CURRENT_USER, &env_key, Some("Path")).unwrap_or_default();
    assert!(!path_after_rm.contains(r"C:\RocxTestInstall"));

    // Isolated Windows Start Menu + Desktop .lnk creation and removal in temp directories.
    let tmp_root = std::env::temp_dir().join(format!("rocx-win-shortcuts-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp_root);
    let start_dir = tmp_root.join("start");
    let desk_dir = tmp_root.join("desk");
    let fake_exe = tmp_root.join("rocx.exe");
    std::fs::create_dir_all(&tmp_root).unwrap();
    std::fs::write(&fake_exe, b"MZ").unwrap();
    let created = create_shortcuts_in_dirs(
        &id,
        &tmp_root,
        &fake_exe,
        Some(&start_dir),
        Some(&desk_dir),
        true,
    )
    .expect("create windows shortcuts");
    assert_eq!(created.len(), 2);
    assert!(created.iter().all(|p| p.is_file()));
    remove_shortcuts_in_dirs(&id, Some(&start_dir), Some(&desk_dir), &created);
    assert!(created.iter().all(|p| !p.exists()));
    let _ = std::fs::remove_dir_all(&tmp_root);
}
