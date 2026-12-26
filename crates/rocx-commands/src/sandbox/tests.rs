use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use rocx_contracts::ControlErrorCode;
use rocx_store::{OoxmlPackage, StyleDefinition, StyleKind, StyleOp, embedded_default_normal_dotx};
use serde_json::json;

use crate::commands::CommandRequest;
use crate::error::CommandError;
use crate::session::{EditorSession, SessionConfig};

use super::PathSandbox;

static TEMP_SEQ: AtomicU64 = AtomicU64::new(1);

struct TempDirGuard(PathBuf);

impl TempDirGuard {
    fn new(prefix: &str) -> Self {
        let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "rust_docx_sandbox_{prefix}_{}_{}",
            std::process::id(),
            seq
        ));
        std::fs::create_dir_all(&dir).expect("create temp dir");
        Self(dir)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[cfg(windows)]
fn create_dir_link(target_dir: &Path, link_dir: &Path) {
    let output = std::process::Command::new("cmd")
        .args([
            "/C",
            "mklink",
            "/J",
            &link_dir.to_string_lossy(),
            &target_dir.to_string_lossy(),
        ])
        .output()
        .expect("invoke mklink /J");
    assert!(
        output.status.success(),
        "mklink /J failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[cfg(unix)]
fn create_dir_link(target_dir: &Path, link_dir: &Path) {
    std::os::unix::fs::symlink(target_dir, link_dir).expect("create symlink");
}

#[cfg(unix)]
fn create_file_symlink_if_supported(target_file: &Path, link_file: &Path) -> bool {
    std::os::unix::fs::symlink(target_file, link_file).is_ok()
}

#[cfg(windows)]
fn create_file_symlink_if_supported(target_file: &Path, link_file: &Path) -> bool {
    std::os::windows::fs::symlink_file(target_file, link_file).is_ok()
}

fn assert_reads_blocked(sandbox: &PathSandbox, paths: &[PathBuf]) {
    for path in paths {
        let err = sandbox
            .resolve_read_path(path)
            .expect_err("must reject read escape");
        assert!(
            matches!(err, CommandError::SandboxViolation(_)),
            "expected SandboxViolation for read `{}` got {err:?}",
            path.display()
        );
    }
}

fn assert_writes_blocked(sandbox: &PathSandbox, paths: &[PathBuf]) {
    for path in paths {
        let err = sandbox
            .resolve_write_path(path)
            .expect_err("must reject write escape");
        assert!(
            matches!(err, CommandError::SandboxViolation(_)),
            "expected SandboxViolation for write `{}` got {err:?}",
            path.display()
        );
    }
}

fn assert_missing_roots_and_unrestricted_defaults(
    missing_dir: PathBuf,
    readable: &Path,
    valid_new_write: &Path,
) {
    let empty_sandbox = PathSandbox::confined(vec![missing_dir.clone()], vec![missing_dir]);
    assert!(empty_sandbox.read_roots().is_empty());
    assert!(empty_sandbox.write_roots().is_empty());
    assert!(matches!(
        empty_sandbox.resolve_read_path(readable),
        Err(CommandError::SandboxViolation(_))
    ));
    assert!(matches!(
        empty_sandbox.resolve_write_path(valid_new_write),
        Err(CommandError::SandboxViolation(_))
    ));

    let unrestricted = PathSandbox::unrestricted();
    assert!(unrestricted.resolve_read_path(Path::new("")).is_err());
    assert!(
        unrestricted
            .resolve_read_path(Path::new("a\0b.docx"))
            .is_err()
    );
    assert!(matches!(
        unrestricted.resolve_read_path(Path::new(r"\\evil-smb\share\x.docx")),
        Err(CommandError::SandboxViolation(_))
    ));
    assert!(matches!(
        unrestricted.resolve_write_path(Path::new("//evil-smb/share/x.docx")),
        Err(CommandError::SandboxViolation(_))
    ));
}

#[test]
fn sandbox_blocks_traversal_unc_nul_and_symlink_escapes() {
    let root = TempDirGuard::new("main");
    let read_dir = root.path().join("read");
    let write_dir = root.path().join("write");
    let outside_dir = root.path().join("outside");
    let missing_dir = root.path().join("does_not_exist");
    std::fs::create_dir_all(&read_dir).unwrap();
    std::fs::create_dir_all(&write_dir).unwrap();
    std::fs::create_dir_all(&outside_dir).unwrap();

    let readable = read_dir.join("input.docx");
    std::fs::write(&readable, b"doc").unwrap();
    let existing_writable = write_dir.join("existing.docx");
    std::fs::write(&existing_writable, b"doc").unwrap();
    let outside_file = outside_dir.join("secret.docx");
    std::fs::write(&outside_file, b"secret").unwrap();

    let read_link = read_dir.join("escape_read");
    create_dir_link(&outside_dir, &read_link);
    let write_link = write_dir.join("escape_write");
    create_dir_link(&outside_dir, &write_link);
    let dangling_dir = write_dir.join("dangling_dir");
    create_dir_link(&missing_dir, &dangling_dir);

    let sandbox = PathSandbox::confined(vec![read_dir.clone()], vec![write_dir.clone()]);

    let canon_read = sandbox.resolve_read_path(&readable).unwrap();
    assert!(sandbox.resolve_read_path(&canon_read).is_ok());
    assert!(sandbox.resolve_read_dir(&read_dir).is_ok());
    assert!(sandbox.resolve_write_path(&existing_writable).is_ok());
    let valid_new_write = write_dir.join("nested/output.docx");
    assert!(sandbox.resolve_write_path(&valid_new_write).is_ok());

    let mut bad_read_paths = vec![
        PathBuf::from(""),
        PathBuf::from("."),
        PathBuf::from("./relative.docx"),
        PathBuf::from("relative.docx"),
        PathBuf::from("bad\0name.docx"),
        PathBuf::from(r"\\evil-smb\share\x.docx"),
        PathBuf::from("//evil-smb/share/x.docx"),
        PathBuf::from(r"/\evil-smb\share\x.docx"),
        read_dir.join("../outside/secret.docx"),
        read_link.join("secret.docx"),
        dangling_dir.join("ghost.docx"),
        outside_file,
        outside_dir.join("missing_outside.docx"),
        write_dir.join("existing.docx"),
        read_dir.join("NUL"),
        read_dir.join("NUL.docx"),
        read_dir.join("missing/nul.dotx"),
        read_dir.clone(),
    ];
    let dangling_read_leaf = read_dir.join("dangling_leaf.docx");
    if create_file_symlink_if_supported(
        &outside_dir.join("missing_secret.docx"),
        &dangling_read_leaf,
    ) {
        bad_read_paths.push(dangling_read_leaf);
    }
    #[cfg(windows)]
    {
        bad_read_paths.push(PathBuf::from("C:relative.docx"));
        bad_read_paths.push(PathBuf::from(r"\root_relative.docx"));
        bad_read_paths.push(PathBuf::from(r"\\?\UNC\evil-smb\share\x.docx"));
        bad_read_paths.push(PathBuf::from(r"\\.\PhysicalDrive0"));
    }
    assert_reads_blocked(&sandbox, &bad_read_paths);

    let mut bad_write_paths = vec![
        PathBuf::from(""),
        PathBuf::from("."),
        PathBuf::from("./relative_out.docx"),
        PathBuf::from("relative_out.docx"),
        PathBuf::from("bad\0out.docx"),
        PathBuf::from(r"\\evil-smb\share\out.docx"),
        PathBuf::from("//evil-smb/share/out.docx"),
        write_dir.join("../outside/pwned.docx"),
        write_link.join("new_dir/pwned.docx"),
        dangling_dir.join("pwned.docx"),
        outside_dir.join("brand_new_subdir/pwned.docx"),
        existing_writable.join("child.docx"),
        write_dir.clone(),
        write_dir.join("NUL"),
        write_dir.join("NUL.docx"),
        write_dir.join("missing/COM1.docx"),
        read_dir.join("should_not_write.docx"),
    ];
    let dangling_write_leaf = write_dir.join("dangling_leaf.docx");
    if create_file_symlink_if_supported(
        &outside_dir.join("missing_pwned.docx"),
        &dangling_write_leaf,
    ) {
        bad_write_paths.push(dangling_write_leaf);
    }
    let inside_write_leaf_link = write_dir.join("alias_inside.docx");
    if create_file_symlink_if_supported(&existing_writable, &inside_write_leaf_link) {
        bad_write_paths.push(inside_write_leaf_link);
    }
    #[cfg(windows)]
    {
        bad_write_paths.push(PathBuf::from("C:relative_out.docx"));
        bad_write_paths.push(PathBuf::from(r"\\?\UNC\evil-smb\share\out.docx"));
    }
    assert_writes_blocked(&sandbox, &bad_write_paths);

    assert_missing_roots_and_unrestricted_defaults(missing_dir, &readable, &valid_new_write);
}

#[test]
fn unrestricted_sandbox_blocks_dos_devices_without_false_positives() {
    let root = TempDirGuard::new("unrestricted_dos");
    let dir = root.path();
    let unrestricted = PathSandbox::unrestricted();

    for blocked in [dir.join("NUL"), dir.join("NUL.docx")] {
        assert!(
            matches!(
                unrestricted.resolve_read_path(&blocked),
                Err(CommandError::SandboxViolation(_))
            ),
            "unrestricted read should block `{}`",
            blocked.display()
        );
        assert!(
            matches!(
                unrestricted.resolve_write_path(&blocked),
                Err(CommandError::SandboxViolation(_))
            ),
            "unrestricted write should block `{}`",
            blocked.display()
        );
    }

    for allowed in [dir.join("nullifier.docx"), dir.join("concord.docx")] {
        assert_eq!(
            unrestricted.resolve_read_path(&allowed).unwrap(),
            allowed,
            "unrestricted read should allow `{}`",
            allowed.display()
        );
        assert_eq!(
            unrestricted.resolve_write_path(&allowed).unwrap(),
            allowed,
            "unrestricted write should allow `{}`",
            allowed.display()
        );
    }
}

#[test]
fn session_sandbox_gates_all_command_file_reads_and_writes() {
    let root = TempDirGuard::new("session_gate");
    let read_dir = root.path().join("read");
    let write_dir = root.path().join("write");
    let outside_dir = root.path().join("outside");
    std::fs::create_dir_all(&read_dir).unwrap();
    std::fs::create_dir_all(&write_dir).unwrap();
    std::fs::create_dir_all(&outside_dir).unwrap();

    let doc_bytes = OoxmlPackage::new_blank().to_bytes().unwrap();
    let read_doc = read_dir.join("doc.docx");
    let outside_doc = outside_dir.join("outside.docx");
    std::fs::write(&read_doc, &doc_bytes).unwrap();
    std::fs::write(&outside_doc, &doc_bytes).unwrap();

    let mut tpl_store = rocx_store::TreePackageStore::new(embedded_default_normal_dotx());
    tpl_store
        .apply_style_op(StyleOp::CreateStyle(StyleDefinition::new(
            StyleKind::Paragraph,
            "SandboxStyle",
            "Sandbox Style",
        )))
        .unwrap();
    let tpl_bytes = tpl_store.package().to_bytes().unwrap();
    let read_tpl = read_dir.join("tpl.dotx");
    let outside_tpl = outside_dir.join("outside.dotx");
    std::fs::write(&read_tpl, &tpl_bytes).unwrap();
    std::fs::write(&outside_tpl, &tpl_bytes).unwrap();

    let png_bytes = base64_decode_1x1_png();
    let read_png = read_dir.join("img.png");
    let outside_png = outside_dir.join("img.png");
    std::fs::write(&read_png, &png_bytes).unwrap();
    std::fs::write(&outside_png, &png_bytes).unwrap();

    let sandbox = PathSandbox::confined(vec![read_dir.clone()], vec![write_dir.clone()]);
    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    session.set_sandbox(sandbox.clone());

    // Preserved across failed/panicking protected mutations.
    let _ = session.execute_command(CommandRequest::new(
        rocx_contracts::CommandId::new("file.open").unwrap(),
        json!({ "path": outside_doc.to_string_lossy() }),
    ));
    assert_eq!(session.sandbox(), &sandbox);

    // Escapes blocked with SandboxViolation across file.*, style.*, and image.insert.
    for (cmd_id, params) in [
        (
            "file.open",
            json!({ "path": outside_doc.to_string_lossy() }),
        ),
        (
            "file.open",
            json!({ "path": read_doc.to_string_lossy(), "templatesDir": outside_dir.to_string_lossy() }),
        ),
        (
            "file.newFromTemplate",
            json!({ "path": outside_tpl.to_string_lossy() }),
        ),
        (
            "file.newFromTemplate",
            json!({ "templatesDir": outside_dir.to_string_lossy() }),
        ),
        (
            "file.saveAs",
            json!({ "path": outside_dir.join("out.docx").to_string_lossy() }),
        ),
        (
            "file.export",
            json!({ "path": outside_dir.join("out.md").to_string_lossy(), "format": "md" }),
        ),
        (
            "style.importFromTemplate",
            json!({ "path": outside_tpl.to_string_lossy() }),
        ),
        (
            "image.insert",
            json!({ "path": outside_png.to_string_lossy() }),
        ),
    ] {
        let err = session
            .execute_command(CommandRequest::new(
                rocx_contracts::CommandId::new(cmd_id).unwrap(),
                params,
            ))
            .expect_err("confined command must reject outside path");
        assert!(
            matches!(err, CommandError::SandboxViolation(_)),
            "expected SandboxViolation for {cmd_id}, got {err:?}"
        );
        assert_eq!(err.control_error_code(), ControlErrorCode::Rejected);
    }

    // Allowed read works, but saving back to read_dir (not in write_roots) fails!
    session
        .execute_command(CommandRequest::new(
            rocx_contracts::CommandId::new("file.open").unwrap(),
            json!({ "path": read_doc.to_string_lossy() }),
        ))
        .unwrap();
    let save_err = session
        .execute_command(CommandRequest::new(
            rocx_contracts::CommandId::new("file.save").unwrap(),
            json!({}),
        ))
        .expect_err("file.save onto read-only root must be rejected");
    assert!(matches!(save_err, CommandError::SandboxViolation(_)));

    // Allowed template style import, image insert, saveAs, save, and export inside confined roots.
    session
        .execute_command(CommandRequest::new(
            rocx_contracts::CommandId::new("style.importFromTemplate").unwrap(),
            json!({ "path": read_tpl.to_string_lossy() }),
        ))
        .unwrap();
    session
        .execute_command(CommandRequest::new(
            rocx_contracts::CommandId::new("image.insert").unwrap(),
            json!({ "path": read_png.to_string_lossy() }),
        ))
        .unwrap();
    let save_target = write_dir.join("sub/saved.docx");
    session
        .execute_command(CommandRequest::new(
            rocx_contracts::CommandId::new("file.saveAs").unwrap(),
            json!({ "path": save_target.to_string_lossy() }),
        ))
        .unwrap();
    assert!(save_target.exists());
    session
        .execute_command(CommandRequest::new(
            rocx_contracts::CommandId::new("file.save").unwrap(),
            json!({}),
        ))
        .unwrap();
    let export_md = write_dir.join("sub/out.md");
    session
        .execute_command(CommandRequest::new(
            rocx_contracts::CommandId::new("file.export").unwrap(),
            json!({ "path": export_md.to_string_lossy(), "format": "md" }),
        ))
        .unwrap();
    assert!(export_md.exists());

    // file.updateAttachedTemplate gates both templatesDir and confirm=true target template.
    let mut attached_pkg = rocx_io::FormatRegistry::with_builtin_codecs()
        .import_bytes(
            &rocx_io::FormatId::Dotx,
            &tpl_bytes,
            &rocx_io::ImportOptions {
                source_path: Some(outside_tpl.clone()),
                ..rocx_io::ImportOptions::default()
            },
        )
        .unwrap()
        .package;
    let mut att_store = rocx_store::TreePackageStore::new(attached_pkg);
    let _ = att_store.apply_style_op(StyleOp::DeleteStyle {
        style_id: "SandboxStyle".to_owned(),
    });
    attached_pkg = att_store.snapshot();
    let mut att_session = EditorSession::from_package(
        attached_pkg,
        None,
        SessionConfig {
            sandbox: sandbox.clone(),
            ..SessionConfig::default()
        },
    )
    .unwrap();
    let att_err = att_session
        .execute_command(CommandRequest::new(
            rocx_contracts::CommandId::new("file.updateAttachedTemplate").unwrap(),
            json!({ "confirm": true }),
        ))
        .expect_err("confirm=true cannot escape read sandbox");
    assert!(matches!(att_err, CommandError::SandboxViolation(_)));
    let dir_err = att_session
        .execute_command(CommandRequest::new(
            rocx_contracts::CommandId::new("file.updateAttachedTemplate").unwrap(),
            json!({ "templatesDir": outside_dir.to_string_lossy() }),
        ))
        .expect_err("outside templatesDir cannot escape read sandbox");
    assert!(matches!(dir_err, CommandError::SandboxViolation(_)));
}

#[test]
fn shared_bounded_read_and_atomic_write_guards_enforce_limits_and_symlinks() {
    let root = TempDirGuard::new("shared_io_guards");
    let read_dir = root.path().join("read");
    let write_dir = root.path().join("write");
    let outside_dir = root.path().join("outside");
    std::fs::create_dir_all(&read_dir).expect("create read_dir");
    std::fs::create_dir_all(&write_dir).expect("create write_dir");
    std::fs::create_dir_all(&outside_dir).expect("create outside_dir");

    let sandbox = PathSandbox::confined(vec![read_dir.clone()], vec![write_dir.clone()]);
    let valid_in = read_dir.join("input.txt");
    std::fs::write(&valid_in, b"0123456789").expect("write valid input");

    let (resolved, read_bytes) =
        super::read_sandboxed_regular_file(&sandbox, &valid_in, 10).expect("exact cap succeeds");
    assert_eq!(read_bytes, b"0123456789");
    assert!(resolved.ends_with("input.txt"));

    let over_err = super::read_sandboxed_regular_file(&sandbox, &valid_in, 9)
        .expect_err("oversized read must fail");
    assert!(matches!(
        over_err,
        CommandError::Engine(rocx_contracts::EngineError::ResourceLimitExceeded(_))
    ));

    let dir_err = super::read_sandboxed_regular_file(&sandbox, &read_dir, 100)
        .expect_err("root dir read must fail");
    assert!(matches!(dir_err, CommandError::SandboxViolation(_)));

    let sub_dir = read_dir.join("sub");
    std::fs::create_dir_all(&sub_dir).expect("create sub");
    let sub_err = super::read_bounded_regular_file(&sub_dir, 100)
        .expect_err("directory must fail non-regular check");
    assert!(matches!(
        sub_err,
        CommandError::Io(rocx_io::IoError::InvalidInput(_))
    ));

    let leaf_inside = read_dir.join("in_sandbox_link.txt");
    if create_file_symlink_if_supported(&valid_in, &leaf_inside) {
        let sym_err = super::read_sandboxed_regular_file(&sandbox, &leaf_inside, 100)
            .expect_err("in-sandbox leaf symlink must fail");
        assert!(matches!(sym_err, CommandError::SandboxViolation(_)));
    }

    let target = write_dir.join("nested/atomic.bin");
    let first = super::write_atomic_bytes(&sandbox, &target, b"v1").expect("atomic write v1");
    let second =
        super::write_atomic_bytes(&sandbox, &target, b"v2-longer").expect("atomic write v2");
    assert_eq!(first, second);
    assert_eq!(std::fs::read(&second).expect("read target"), b"v2-longer");
    let parent_entries: Vec<String> = std::fs::read_dir(second.parent().expect("parent"))
        .expect("read dir")
        .map(|e| e.expect("entry").file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(parent_entries, vec!["atomic.bin".to_owned()]);

    let junc_write = write_dir.join("escape");
    create_dir_link(&outside_dir, &junc_write);
    let junc_err = super::write_atomic_bytes(&sandbox, &junc_write.join("x.bin"), b"bad")
        .expect_err("junction write must fail");
    assert!(matches!(junc_err, CommandError::SandboxViolation(_)));
    assert!(!outside_dir.join("x.bin").exists());
}

fn base64_decode_1x1_png() -> Vec<u8> {
    vec![
        0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44,
        0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x04, 0x00, 0x00, 0x00, 0xB5,
        0x1C, 0x0C, 0x02, 0x00, 0x00, 0x00, 0x0B, 0x49, 0x44, 0x41, 0x54, 0x78, 0xDA, 0x63, 0x64,
        0x60, 0x00, 0x00, 0x00, 0x06, 0x00, 0x02, 0x30, 0x81, 0xD0, 0x2F, 0x00, 0x00, 0x00, 0x00,
        0x49, 0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
    ]
}

#[test]
fn dos_stem_and_verbatim_prefix_helpers_cover_boundaries() {
    for reserved in [
        "CON", "con", "Prn", "AUX", "nul", "COM1", "com9", "LPT1", "lpt9",
    ] {
        assert!(super::is_reserved_dos_stem(reserved), "{reserved}");
    }
    for ok in ["", "COM0", "LPT0", "COM10", "CONSOLE", "AUX1", "NULLED"] {
        assert!(!super::is_reserved_dos_stem(ok), "{ok}");
    }

    let plain = PathBuf::from("relative/doc.docx");
    assert_eq!(super::strip_verbatim_disk_prefix(plain.clone()), plain);

    #[cfg(windows)]
    {
        assert_eq!(
            super::strip_verbatim_disk_prefix(PathBuf::from(r"\\?\C:\docs\a.docx")),
            PathBuf::from(r"C:\docs\a.docx")
        );
        let long = PathBuf::from(format!(r"\\?\C:\{}\a.docx", "x".repeat(250)));
        assert_eq!(super::strip_verbatim_disk_prefix(long.clone()), long);
    }
}
