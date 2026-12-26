use super::{ControlKeyError, ControlKeyGuard, read_control_key, validate_control_target};

#[test]
fn creates_64_hex_key_reads_back_and_cleans_up_on_drop() {
    let dir = std::env::temp_dir().join(format!("rust-docx-key-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let key_path;
    {
        let guard = ControlKeyGuard::create(&dir, "local-7981").expect("create key");
        assert_eq!(guard.key_hex().len(), 64);
        assert!(guard.key_hex().bytes().all(|b| b.is_ascii_hexdigit()));
        key_path = guard.path().to_path_buf();
        let read_back = read_control_key(&dir, "local-7981").expect("read back");
        assert_eq!(read_back, guard.key_hex());
    }
    assert!(!key_path.exists(), "key file must be removed on drop");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn rejects_traversal_instance_and_non_v4_loopback_hosts() {
    let dir = std::env::temp_dir();
    assert!(matches!(
        ControlKeyGuard::create(&dir, "../escape"),
        Err(ControlKeyError::InvalidInstanceName(_))
    ));
    assert!(matches!(
        ControlKeyGuard::create(&dir, "a/b"),
        Err(ControlKeyError::InvalidInstanceName(_))
    ));
    assert!(matches!(
        ControlKeyGuard::create(&dir, "a\\b"),
        Err(ControlKeyError::InvalidInstanceName(_))
    ));
    assert!(matches!(
        ControlKeyGuard::create(&dir, ".."),
        Err(ControlKeyError::InvalidInstanceName(_))
    ));
    assert!(matches!(
        ControlKeyGuard::create(&dir, ""),
        Err(ControlKeyError::InvalidInstanceName(_))
    ));
    assert!(validate_control_target("127.0.0.1").is_ok());
    assert!(validate_control_target("localhost").is_ok());
    assert!(matches!(
        validate_control_target("::1"),
        Err(ControlKeyError::DisallowedHost(_))
    ));
    assert!(matches!(
        validate_control_target("127.0.0.2"),
        Err(ControlKeyError::DisallowedHost(_))
    ));
    assert!(matches!(
        validate_control_target("192.168.1.5"),
        Err(ControlKeyError::DisallowedHost(_))
    ));
}

#[test]
fn read_control_key_also_validates_instance_id_and_drop_ignores_missing_file() {
    let dir = std::env::temp_dir().join(format!("rust-docx-key-edge-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);

    assert!(matches!(
        read_control_key(&dir, "../escape"),
        Err(ControlKeyError::InvalidInstanceName(_))
    ));
    assert!(matches!(
        read_control_key(&dir, "."),
        Err(ControlKeyError::InvalidInstanceName(_))
    ));
    assert!(matches!(
        ControlKeyGuard::create(&dir, "bad host"),
        Err(ControlKeyError::InvalidInstanceName(_))
    ));
    assert!(matches!(
        validate_control_target("0.0.0.0"),
        Err(ControlKeyError::DisallowedHost(_))
    ));
    assert!(matches!(
        validate_control_target(""),
        Err(ControlKeyError::DisallowedHost(_))
    ));

    let guard = ControlKeyGuard::create(&dir, "win_1.main").expect("create key");
    assert!(guard.key_hex().bytes().all(|b| !b.is_ascii_uppercase()));
    std::fs::remove_file(guard.path()).expect("pre-remove key file");
    drop(guard);

    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(unix)]
#[test]
fn creates_key_file_with_0600_permissions_on_unix() {
    use std::os::unix::fs::PermissionsExt;

    let dir = std::env::temp_dir().join(format!("rust-docx-key-perm-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);

    let guard = ControlKeyGuard::create(&dir, "unix-perm").expect("create key");
    let mode = std::fs::metadata(guard.path())
        .expect("stat key file")
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(mode, 0o600);
    drop(guard);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn list_control_instances_sorts_valid_keys_and_rejects_symlinks_and_corrupt_files() {
    use super::list_control_instances;

    let dir = std::env::temp_dir().join(format!(
        "rust-docx-key-discovery-test-{}",
        std::process::id()
    ));
    let outside_dir =
        std::env::temp_dir().join(format!("rust-docx-key-outside-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::remove_dir_all(&outside_dir);
    std::fs::create_dir_all(&outside_dir).expect("create outside dir");

    // Missing profile directory yields empty instance list cleanly.
    assert_eq!(
        list_control_instances(&dir).expect("missing dir yields empty"),
        Vec::<String>::new()
    );

    let guard_z = ControlKeyGuard::create(&dir, "zeta-2").expect("create zeta");
    let guard_a = ControlKeyGuard::create(&dir, "alpha-1").expect("create alpha");

    // Corrupt, malformed, oversized, non-hex, uppercase, directory, and unrelated entries.
    std::fs::write(dir.join("other.txt"), guard_a.key_hex()).expect("write unrelated");
    std::fs::write(dir.join("control-key."), guard_a.key_hex()).expect("write empty id");
    std::fs::write(dir.join("control-key.."), guard_a.key_hex()).expect("write dot id");
    std::fs::write(dir.join("control-key.bad name"), guard_a.key_hex()).expect("write bad-name id");
    std::fs::write(dir.join("control-key.empty"), b"").expect("write empty key");
    std::fs::write(dir.join("control-key.nonhex"), b"not-hex-key-at-all").expect("write non-hex");
    std::fs::write(dir.join("control-key.upperhex"), "A".repeat(64)).expect("write upper hex");
    std::fs::write(dir.join("control-key.shorthex"), "a".repeat(63)).expect("write short hex");
    std::fs::write(
        dir.join("control-key.oversized"),
        format!("{}{}", "a".repeat(64), " ".repeat(100)),
    )
    .expect("write oversized");
    std::fs::create_dir_all(dir.join("control-key.dir_entry")).expect("create dir entry");

    // Directory junction/symlink must be rejected by both list_control_instances and read_control_key.
    let junc_link = dir.join("control-key.junc_entry");
    #[cfg(windows)]
    let junc_created = std::process::Command::new("cmd")
        .args([
            "/C",
            "mklink",
            "/J",
            &junc_link.to_string_lossy(),
            &outside_dir.to_string_lossy(),
        ])
        .output()
        .is_ok_and(|out| out.status.success());
    #[cfg(unix)]
    let junc_created = std::os::unix::fs::symlink(&outside_dir, &junc_link).is_ok();
    assert!(
        junc_created,
        "directory junction/symlink setup must succeed"
    );

    // File symlink pointing to a valid outside 64-hex key must also be rejected when supported.
    let outside_key = outside_dir.join("secret.key");
    let outside_hex = "0123456789abcdef".repeat(4);
    std::fs::write(&outside_key, &outside_hex).expect("write outside key");
    let file_sym_link = dir.join("control-key.sym_entry");
    #[cfg(unix)]
    let sym_created = {
        std::os::unix::fs::symlink(&outside_key, &file_sym_link).expect("create file symlink");
        true
    };
    #[cfg(windows)]
    let sym_created = match std::os::windows::fs::symlink_file(&outside_key, &file_sym_link) {
        Ok(()) => true,
        Err(err) if err.raw_os_error() == Some(1314) => false,
        Err(err) => panic!("unexpected windows symlink_file error: {err}"),
    };

    let listed = list_control_instances(&dir).expect("list valid instances");
    assert_eq!(listed, vec!["alpha-1".to_owned(), "zeta-2".to_owned()]);

    for bad_id in [
        "dir_entry",
        "junc_entry",
        "empty",
        "nonhex",
        "upperhex",
        "shorthex",
        "oversized",
    ] {
        assert!(
            read_control_key(&dir, bad_id).is_err(),
            "read_control_key must reject `{bad_id}`"
        );
    }
    assert!(matches!(
        read_control_key(&dir, "bad name"),
        Err(ControlKeyError::InvalidInstanceName(_))
    ));
    if sym_created {
        assert!(
            read_control_key(&dir, "sym_entry").is_err(),
            "read_control_key must reject symlinked key file"
        );
    }

    // Passing a regular file as profile_dir must fail cleanly.
    let file_as_dir = outside_dir.join("not_a_dir");
    std::fs::write(&file_as_dir, b"x").expect("write non-dir file");
    assert!(list_control_instances(&file_as_dir).is_err());

    drop(guard_a);
    drop(guard_z);
    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::remove_dir_all(&outside_dir);
}

#[test]
fn read_and_create_reject_symlinked_profile_dir_and_non_regular_key_target() {
    use super::list_control_instances;

    let base = std::env::temp_dir().join(format!(
        "rust-docx-key-profile-symlink-test-{}",
        std::process::id()
    ));
    let outside_dir = base.join("outside");
    let real_dir = base.join("real");
    let junc_profile = base.join("junc_profile");
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(&outside_dir).expect("create outside dir");
    std::fs::create_dir_all(&real_dir).expect("create real dir");

    let probe_hex = "0123456789abcdef".repeat(4);
    std::fs::write(outside_dir.join("control-key.probe"), &probe_hex).expect("write probe key");

    #[cfg(windows)]
    let link_created = std::process::Command::new("cmd")
        .args([
            "/C",
            "mklink",
            "/J",
            &junc_profile.to_string_lossy(),
            &outside_dir.to_string_lossy(),
        ])
        .output()
        .is_ok_and(|out| out.status.success());
    #[cfg(unix)]
    let link_created = std::os::unix::fs::symlink(&outside_dir, &junc_profile).is_ok();
    assert!(link_created, "profile symlink/junction setup must succeed");

    assert!(
        list_control_instances(&junc_profile).is_err(),
        "list_control_instances must reject symlinked/junctioned profile_dir"
    );
    assert!(
        read_control_key(&junc_profile, "probe").is_err(),
        "read_control_key must reject symlinked/junctioned profile_dir"
    );
    assert!(
        ControlKeyGuard::create(&junc_profile, "new-inst").is_err(),
        "ControlKeyGuard::create must reject symlinked/junctioned profile_dir"
    );
    assert!(
        ControlKeyGuard::create(&junc_profile.join("nested"), "new-inst").is_err(),
        "ControlKeyGuard::create must reject missing profile_dir under symlinked/junctioned ancestor"
    );

    // Pre-existing directory at the target key file path must be rejected by write_key_file.
    let dir_target = real_dir.join("control-key.dir-target");
    std::fs::create_dir_all(&dir_target).expect("create dir at key target");
    assert!(
        ControlKeyGuard::create(&real_dir, "dir-target").is_err(),
        "ControlKeyGuard::create must refuse overwriting a non-regular target"
    );

    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn read_and_list_handle_missing_dir_invalid_utf8_and_file_ancestor_edges() {
    use super::list_control_instances;

    let base =
        std::env::temp_dir().join(format!("rust-docx-key-edges-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(&base).expect("create base");

    // Non-existent profile dir: read fails with NotFound, list returns empty.
    let missing_dir = base.join("does-not-exist").join("nested");
    assert!(read_control_key(&missing_dir, "win1").is_err());
    assert!(
        list_control_instances(&missing_dir)
            .expect("missing lists empty")
            .is_empty()
    );

    // Missing profile dir whose nearest existing ancestor is a regular file must fail.
    let blocker = base.join("blocker_file");
    std::fs::write(&blocker, b"not a dir").expect("write blocker");
    let under_file = blocker.join("child").join("profile");
    assert!(list_control_instances(&under_file).is_err());
    assert!(ControlKeyGuard::create(&under_file, "win1").is_err());

    // Invalid UTF-8 bytes in key file must fail with InvalidData.
    let utf8_dir = base.join("utf8");
    std::fs::create_dir_all(&utf8_dir).expect("create utf8 dir");
    std::fs::write(utf8_dir.join("control-key.badutf8"), [0xFFu8; 64]).expect("write invalid utf8");
    assert!(read_control_key(&utf8_dir, "badutf8").is_err());
    assert!(
        list_control_instances(&utf8_dir)
            .expect("list skips bad utf8")
            .is_empty()
    );

    // Dropping a guard whose file was already removed must not panic.
    let guard = ControlKeyGuard::create(&utf8_dir, "manual-remove").expect("create guard");
    let path = guard.path().to_path_buf();
    std::fs::remove_file(&path).expect("pre-remove key file");
    drop(guard);

    let _ = std::fs::remove_dir_all(&base);
}
