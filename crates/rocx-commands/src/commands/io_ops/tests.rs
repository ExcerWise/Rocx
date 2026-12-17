use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use rocx_contracts::{
    CommandId, ControlErrorCode, DocumentViewMode, PageSpreadMode, PrintPreviewGrid, ResourceLimits,
};
use rocx_io::{FormatId, FormatRegistry, ImportOptions};
use rocx_store::{
    OoxmlAttribute, OoxmlElement, OoxmlPackage, PrefixTag, StyleDefinition, StyleKind, StyleOp,
    TreePackageStore, WML_NS, XmlNamespace, add_relationship, default_templates_dir,
    embedded_default_normal_dotx, ensure_settings_part, get_style, upsert_settings_element,
};
use serde_json::{Map, json};

use crate::commands::CommandRequest;
use crate::error::CommandError;
use crate::sandbox::PathSandbox;
use crate::session::{EditorSession, SessionConfig};

use super::{strip_verbatim_disk_prefix, templates_config_from_map, write_document_bytes};

static TEMP_SEQ: AtomicU64 = AtomicU64::new(1);

struct TempDirGuard(PathBuf);

impl TempDirGuard {
    fn new(prefix: &str) -> Self {
        let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "rust_docx_io_ops_{prefix}_{}_{}",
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

fn attach_external_template(pkg: &mut OoxmlPackage, target: &str) {
    let mut alloc = rocx_store::NodeIdAllocator::new();
    let settings_id = ensure_settings_part(pkg).unwrap();
    let rel_id = add_relationship(
        pkg,
        Some(&settings_id),
        rocx_store::REL_TYPE_ATTACHED_TEMPLATE,
        target,
        rocx_store::TargetMode::External,
    )
    .unwrap();
    let att_elem = OoxmlElement {
        id: alloc.alloc(),
        kind: rocx_store::NodeKind::Generic,
        prefix_tag: PrefixTag::W,
        namespace: XmlNamespace::Wml,
        local_name: std::sync::Arc::from("attachedTemplate"),
        meta: None,
        attributes: Box::new([OoxmlAttribute::new(
            XmlNamespace::Rels,
            "id",
            Some(std::sync::Arc::from("r")),
            rel_id,
        )]),
        children: Box::new([]),
    };
    let upd_elem = OoxmlElement {
        id: alloc.alloc(),
        kind: rocx_store::NodeKind::Generic,
        prefix_tag: PrefixTag::W,
        namespace: XmlNamespace::Wml,
        local_name: std::sync::Arc::from("updateStylesOnOpen"),
        meta: None,
        attributes: Box::new([]),
        children: Box::new([]),
    };
    upsert_settings_element(pkg, "attachedTemplate", Some(att_elem)).unwrap();
    upsert_settings_element(pkg, "updateStylesOnOpen", Some(upd_elem)).unwrap();
}

fn write_styled_dotx(path: &Path, style_id: &str) -> Vec<u8> {
    let mut tpl = TreePackageStore::new(embedded_default_normal_dotx());
    let mut style = StyleDefinition::new(StyleKind::Paragraph, style_id, style_id);
    style.based_on = Some("Normal".to_owned());
    tpl.apply_style_op(StyleOp::CreateStyle(style)).unwrap();
    let bytes = tpl.package().to_bytes().unwrap();
    std::fs::write(path, &bytes).unwrap();
    bytes
}

#[test]
fn confined_templates_omit_default_dir_and_prevent_escape_and_oracle() {
    let root = TempDirGuard::new("tpl_sandbox");
    let read_dir = root.path().join("read");
    let templates_dir = read_dir.join("Templates");
    let outside_dir = root.path().join("outside");
    std::fs::create_dir_all(&templates_dir).unwrap();
    std::fs::create_dir_all(&outside_dir).unwrap();

    let trusted_tpl = templates_dir.join("Trusted.dotx");
    let trusted_bytes = write_styled_dotx(&trusted_tpl, "TrustedStyle");
    let outside_missing_tpl = outside_dir.join("NonExistentOutside.dotx");

    let host_default_target = default_templates_dir()
        .unwrap_or_else(|| outside_dir.clone())
        .join("HostOnly.dotx");

    // Build a .docx inside read_dir with <w:updateStylesOnOpen/> targeting host default_templates_dir().
    let mut host_doc_pkg = OoxmlPackage::new_blank();
    attach_external_template(&mut host_doc_pkg, &host_default_target.to_string_lossy());
    let host_doc_path = read_dir.join("host_target.docx");
    std::fs::write(&host_doc_path, host_doc_pkg.to_bytes().unwrap()).unwrap();

    // Build a .docx inside read_dir targeting read_dir/Templates/Trusted.dotx.
    let mut trusted_doc_pkg = FormatRegistry::with_builtin_codecs()
        .import_bytes(
            &FormatId::Dotx,
            &trusted_bytes,
            &ImportOptions {
                source_path: Some(trusted_tpl),
                ..ImportOptions::default()
            },
        )
        .unwrap()
        .package;
    let mut t_store = TreePackageStore::new(trusted_doc_pkg);
    let _ = t_store.apply_style_op(StyleOp::DeleteStyle {
        style_id: "TrustedStyle".to_owned(),
    });
    trusted_doc_pkg = t_store.snapshot();
    let mut alloc = rocx_store::NodeIdAllocator::new();
    let upd = OoxmlElement {
        id: alloc.alloc(),
        kind: rocx_store::NodeKind::Generic,
        prefix_tag: PrefixTag::W,
        namespace: XmlNamespace::Wml,
        local_name: std::sync::Arc::from("updateStylesOnOpen"),
        meta: None,
        attributes: Box::new([]),
        children: Box::new([]),
    };
    upsert_settings_element(&mut trusted_doc_pkg, "updateStylesOnOpen", Some(upd)).unwrap();
    let trusted_doc_path = read_dir.join("trusted_target.docx");
    std::fs::write(&trusted_doc_path, trusted_doc_pkg.to_bytes().unwrap()).unwrap();

    let sandbox = PathSandbox::confined(vec![read_dir.clone()], vec![]);
    let unrestricted = EditorSession::new_blank(SessionConfig::default()).unwrap();
    assert_eq!(
        templates_config_from_map(&unrestricted, &Map::new())
            .unwrap()
            .templates_dir,
        default_templates_dir()
    );

    let mut session = EditorSession::new_blank(SessionConfig {
        sandbox,
        ..SessionConfig::default()
    })
    .unwrap();

    // When templatesDir is omitted under confinement, host default_templates_dir() is cleared.
    assert_eq!(
        templates_config_from_map(&session, &Map::new())
            .unwrap()
            .templates_dir,
        None
    );

    // Passing a symlinked templatesDir inside read_roots stores its canonicalized directory path.
    let alias_dir = read_dir.join("AliasTemplates");
    create_dir_link(&templates_dir, &alias_dir);
    let mut alias_map = Map::new();
    alias_map.insert(
        "templatesDir".to_owned(),
        json!(alias_dir.to_string_lossy().into_owned()),
    );
    let resolved_cfg = templates_config_from_map(&session, &alias_map).unwrap();
    let expected_canon = strip_verbatim_disk_prefix(std::fs::canonicalize(&templates_dir).unwrap());
    assert_eq!(resolved_cfg.templates_dir, Some(expected_canon));

    // file.newFromTemplate({}) uses embedded default cleanly without touching host templates dir.
    session
        .execute_command(CommandRequest::new(
            CommandId::new("file.newFromTemplate").unwrap(),
            json!({}),
        ))
        .unwrap();
    assert!(session.requires_save_as());

    // file.open with omitted templatesDir never auto-updates from default_templates_dir().
    let open_host = session
        .execute_command(CommandRequest::new(
            CommandId::new("file.open").unwrap(),
            json!({ "path": host_doc_path.to_string_lossy() }),
        ))
        .unwrap();
    assert_eq!(
        open_host.data["templateUpdate"]["status"],
        "requiresConsent"
    );

    // file.open with confined templatesDir auto-updates from canonicalized Templates dir inside read_roots.
    let open_trusted = session
        .execute_command(CommandRequest::new(
            CommandId::new("file.open").unwrap(),
            json!({
                "path": trusted_doc_path.to_string_lossy(),
                "templatesDir": templates_dir.to_string_lossy()
            }),
        ))
        .unwrap();
    assert_eq!(open_trusted.data["templateUpdate"]["status"], "updated");
    assert!(get_style(session.package(), "TrustedStyle").is_some());

    // file.updateAttachedTemplate with omitted templatesDir and missing outside target leaks no oracle.
    let mut oracle_pkg = OoxmlPackage::new_blank();
    attach_external_template(&mut oracle_pkg, &outside_missing_tpl.to_string_lossy());
    let mut oracle_session = EditorSession::from_package(
        oracle_pkg,
        None,
        SessionConfig {
            sandbox: session.sandbox().clone(),
            ..SessionConfig::default()
        },
    )
    .unwrap();
    let unconfirmed = oracle_session
        .execute_command(CommandRequest::new(
            CommandId::new("file.updateAttachedTemplate").unwrap(),
            json!({}),
        ))
        .expect_err("unconfirmed must fail without touching disk");
    assert!(unconfirmed.to_string().contains("explicit confirmation"));

    let confirmed_missing = oracle_session
        .execute_command(CommandRequest::new(
            CommandId::new("file.updateAttachedTemplate").unwrap(),
            json!({ "confirm": true }),
        ))
        .expect_err("confirm=true outside read_roots must return SandboxViolation");
    assert!(
        matches!(confirmed_missing, CommandError::SandboxViolation(_)),
        "expected SandboxViolation, got {confirmed_missing:?}"
    );

    // Symlink inside confined templatesDir pointing outside read_roots fails as SandboxViolation.
    let link_tpl_dir = templates_dir.join("escape_link");
    create_dir_link(&outside_dir, &link_tpl_dir);
    let escape_tpl = link_tpl_dir.join("Secret.dotx");
    let _ = write_styled_dotx(&outside_dir.join("Secret.dotx"), "EscapeStyle");
    let mut link_pkg = OoxmlPackage::new_blank();
    attach_external_template(&mut link_pkg, &escape_tpl.to_string_lossy());
    let mut link_session = EditorSession::from_package(
        link_pkg,
        None,
        SessionConfig {
            sandbox: session.sandbox().clone(),
            ..SessionConfig::default()
        },
    )
    .unwrap();
    let escape_err = link_session
        .execute_command(CommandRequest::new(
            CommandId::new("file.updateAttachedTemplate").unwrap(),
            json!({ "templatesDir": templates_dir.to_string_lossy() }),
        ))
        .expect_err("symlink escape inside templatesDir must reject");
    assert!(
        matches!(escape_err, CommandError::SandboxViolation(_)),
        "expected SandboxViolation, got {escape_err:?}"
    );

    let _ = (WML_NS, ResourceLimits::DEFAULT);
}

#[test]
fn write_document_bytes_revalidates_and_writes_atomically() {
    let root = TempDirGuard::new("atomic_write");
    let write_dir = root.path().join("write");
    let outside_dir = root.path().join("outside");
    std::fs::create_dir_all(&write_dir).unwrap();
    std::fs::create_dir_all(&outside_dir).unwrap();

    let sandbox = PathSandbox::confined(vec![], vec![write_dir.clone()]);
    let nested_out = write_dir.join("sub/doc.docx");

    let written_1 = write_document_bytes(&sandbox, &nested_out, b"v1").unwrap();
    assert_eq!(std::fs::read(&written_1).unwrap(), b"v1");

    // Second write replaces atomically without leaving sibling .tmp artifacts behind.
    let written_2 = write_document_bytes(&sandbox, &nested_out, b"v2-longer").unwrap();
    assert_eq!(written_1, written_2);
    assert_eq!(std::fs::read(&written_2).unwrap(), b"v2-longer");
    let entries: Vec<_> = std::fs::read_dir(written_2.parent().unwrap())
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(entries, vec!["doc.docx".to_owned()]);

    // Directory junction escape inside write_dir rejected.
    let link_dir = write_dir.join("escape_out");
    create_dir_link(&outside_dir, &link_dir);
    let escape_err = write_document_bytes(&sandbox, &link_dir.join("evil.docx"), b"x").unwrap_err();
    assert!(matches!(escape_err, CommandError::SandboxViolation(_)));

    // Leaf symlink inside write_dir (when OS permits file symlinks) rejected cleanly.
    let real_inside = write_dir.join("real.docx");
    std::fs::write(&real_inside, b"keep").unwrap();
    let leaf_link = write_dir.join("leaf_link.docx");
    #[cfg(unix)]
    let linked = std::os::unix::fs::symlink(&real_inside, &leaf_link).is_ok();
    #[cfg(windows)]
    let linked = std::os::windows::fs::symlink_file(&real_inside, &leaf_link).is_ok();
    if linked {
        let err = write_document_bytes(&sandbox, &leaf_link, b"overwrite").unwrap_err();
        assert!(matches!(err, CommandError::SandboxViolation(_)));
        assert_eq!(std::fs::read(&real_inside).unwrap(), b"keep");
    }
}

fn assert_view_modes(session: &mut EditorSession) {
    for (raw, expected) in [
        ("printLayout", DocumentViewMode::PrintLayout),
        ("webLayout", DocumentViewMode::WebLayout),
        ("draft", DocumentViewMode::Draft),
        ("outline", DocumentViewMode::Outline),
        ("readMode", DocumentViewMode::ReadMode),
        ("printPreview", DocumentViewMode::PrintPreview),
    ] {
        let out = session
            .execute_command(CommandRequest::new(
                CommandId::new("view.setViewMode").unwrap(),
                json!({ "mode": raw }),
            ))
            .unwrap();
        assert_eq!(session.view_mode(), expected);
        assert_eq!(out.snapshot.view_mode, expected);
    }
}

fn assert_spread_and_hide_whitespace(session: &mut EditorSession) {
    session
        .execute_command(CommandRequest::new(
            CommandId::new("view.setViewMode").unwrap(),
            json!({ "mode": "printLayout" }),
        ))
        .unwrap();
    let hide_cmd = CommandId::new("view.toggleHideWhitespace").unwrap();
    assert!(session.can_execute(&hide_cmd).enabled);

    let hide_on = session
        .execute_command(CommandRequest::new(hide_cmd.clone(), json!({})))
        .unwrap();
    assert!(hide_on.changed);
    assert!(session.hide_whitespace());

    let hide_off = session
        .execute_command(CommandRequest::new(
            hide_cmd.clone(),
            json!({ "hide": false }),
        ))
        .unwrap();
    assert!(hide_off.changed);
    assert!(!session.hide_whitespace());

    for (raw, expected) in [
        ("multiPage", PageSpreadMode::MultiPage),
        ("bookView", PageSpreadMode::BookView),
        ("singlePage", PageSpreadMode::SinglePage),
    ] {
        let out = session
            .execute_command(CommandRequest::new(
                CommandId::new("view.setPageSpread").unwrap(),
                json!({ "spread": raw }),
            ))
            .unwrap();
        assert_eq!(session.page_spread_mode(), expected);
        assert_eq!(out.snapshot.page_spread_mode, expected);
        if expected != PageSpreadMode::SinglePage {
            let state = session.can_execute(&hide_cmd);
            assert!(!state.enabled);
            assert_eq!(
                state.reason_key,
                Some("disabledReason.hideWhitespacePrintSingleOnly")
            );
            assert!(!state.reason.is_empty() && !state.reason.starts_with("??"));
            let err = session
                .execute_command(CommandRequest::new(hide_cmd.clone(), json!({})))
                .unwrap_err();
            assert_eq!(err.control_error_code(), ControlErrorCode::BadRequest);
        }
    }
}

fn assert_preview_split_and_rejections(session: &mut EditorSession) {
    for (raw, expected) in [
        ("single", PrintPreviewGrid::Single),
        ("twoUp", PrintPreviewGrid::TwoUp),
        ("fourUp", PrintPreviewGrid::FourUp),
        ("sixUp", PrintPreviewGrid::SixUp),
        ("bookSpread", PrintPreviewGrid::BookSpread),
    ] {
        let out = session
            .execute_command(CommandRequest::new(
                CommandId::new("view.setPrintPreviewGrid").unwrap(),
                json!({ "grid": raw }),
            ))
            .unwrap();
        assert_eq!(session.print_preview_grid(), expected);
        assert_eq!(out.snapshot.print_preview_grid, expected);
    }

    let fs_on = session
        .execute_command(CommandRequest::new(
            CommandId::new("view.toggleFullScreen").unwrap(),
            json!({}),
        ))
        .unwrap();
    assert!(fs_on.changed && fs_on.snapshot.full_screen && session.full_screen());
    let fs_off = session
        .execute_command(CommandRequest::new(
            CommandId::new("view.toggleFullScreen").unwrap(),
            json!({ "fullScreen": false }),
        ))
        .unwrap();
    assert!(fs_off.changed && !session.full_screen());

    let split_on = session
        .execute_command(CommandRequest::new(
            CommandId::new("view.toggleSplitView").unwrap(),
            json!({}),
        ))
        .unwrap();
    assert!(split_on.changed && session.split_view());
    assert_eq!(
        session.split_view_mode(),
        rocx_contracts::SplitViewMode::TopBottom
    );

    let sbs_on = session
        .execute_command(CommandRequest::new(
            CommandId::new("view.toggleSplitSideBySide").unwrap(),
            json!({}),
        ))
        .unwrap();
    assert!(sbs_on.changed && session.split_view());
    assert_eq!(
        session.split_view_mode(),
        rocx_contracts::SplitViewMode::SideBySide
    );
    assert!(!super::can_toggle_split_view(session).active);
    assert!(super::can_toggle_split_side_by_side(session).active);
    assert_eq!(
        sbs_on.snapshot.split_view_mode,
        rocx_contracts::SplitViewMode::SideBySide
    );

    let sbs_off = session
        .execute_command(CommandRequest::new(
            CommandId::new("view.toggleSplitSideBySide").unwrap(),
            json!({ "split": false }),
        ))
        .unwrap();
    assert!(sbs_off.changed && !session.split_view());
    assert_eq!(
        session.split_view_mode(),
        rocx_contracts::SplitViewMode::None
    );

    let low = session
        .execute_command(CommandRequest::new(
            CommandId::new("view.setSplitRatio").unwrap(),
            json!({ "ratio": 0.05 }),
        ))
        .unwrap();
    assert!((low.snapshot.split_view_ratio - 0.20).abs() < f64::EPSILON);

    let high = session
        .execute_command(CommandRequest::new(
            CommandId::new("view.setSplitRatio").unwrap(),
            json!({ "ratio": 0.99 }),
        ))
        .unwrap();
    assert!((high.snapshot.split_view_ratio - 0.80).abs() < f64::EPSILON);

    for bad in [
        ("view.setViewMode", json!({ "mode": "bogusView" })),
        ("view.setPageSpread", json!({ "spread": "bogusSpread" })),
        (
            "view.setPageSpread",
            json!({ "spread": "singlePage", "mode": "multiPage" }),
        ),
        ("view.setPrintPreviewGrid", json!({ "grid": "bogusGrid" })),
        ("view.setSplitRatio", json!({ "ratio": f64::NAN })),
        ("view.setSplitRatio", json!({ "ratio": 0.3, "value": 0.6 })),
        ("view.toggleSplitSideBySide", json!({ "bogus": true })),
    ] {
        let err = session
            .execute_command(CommandRequest::new(CommandId::new(bad.0).unwrap(), bad.1))
            .unwrap_err();
        assert_eq!(err.control_error_code(), ControlErrorCode::BadRequest);
    }
    assert!(session.set_split_view_ratio(f64::NAN).is_err());
    assert!(session.set_split_view_ratio(f64::INFINITY).is_err());
}

#[test]
fn view_mode_spread_split_and_preview_commands_validate_and_update_session() {
    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    assert_eq!(session.view_mode(), DocumentViewMode::PrintLayout);
    assert_eq!(session.page_spread_mode(), PageSpreadMode::SinglePage);
    assert!(!session.hide_whitespace());
    assert!(!session.full_screen());
    assert!(!session.split_view());
    assert!((session.split_view_ratio() - 0.5).abs() < f64::EPSILON);
    assert_eq!(session.print_preview_grid(), PrintPreviewGrid::Single);

    assert_view_modes(&mut session);
    assert_spread_and_hide_whitespace(&mut session);
    assert_preview_split_and_rejections(&mut session);
}

#[test]
fn session_view_mode_layout_and_pdf_print_isolation() {
    let dir = TempDirGuard::new("view_mode_pdf");
    let sandbox = PathSandbox::confined(
        vec![dir.path().to_path_buf()],
        vec![dir.path().to_path_buf()],
    );
    let mut session = EditorSession::new_blank(SessionConfig {
        sandbox,
        ..SessionConfig::default()
    })
    .unwrap();

    session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.insertText").unwrap(),
            json!({ "text": "Page one text" }),
        ))
        .unwrap();
    session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.insertPageBreak").unwrap(),
            json!({}),
        ))
        .unwrap();
    session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.insertText").unwrap(),
            json!({ "text": "Page two text" }),
        ))
        .unwrap();

    let print_pdf_path = dir.path().join("print.pdf");
    session
        .execute_command(CommandRequest::new(
            CommandId::new("file.export").unwrap(),
            json!({ "path": print_pdf_path.to_string_lossy(), "format": "pdf" }),
        ))
        .unwrap();
    let print_pdf_bytes = std::fs::read(&print_pdf_path).unwrap();
    assert_eq!(session.ensure_layout().unwrap().total_pages(), 2);

    // Switch to WebLayout and apply viewport width + float jitter guard.
    session
        .execute_command(CommandRequest::new(
            CommandId::new("view.setViewMode").unwrap(),
            json!({ "mode": "webLayout" }),
        ))
        .unwrap();
    assert!(session.cached_layout().is_none());
    session.set_viewport_width_pt(Some(450.0));
    let web_layout = session.ensure_layout().unwrap();
    assert_eq!(web_layout.view_mode, DocumentViewMode::WebLayout);
    assert_eq!(web_layout.viewport_width_pt, Some(450));
    assert_eq!(web_layout.total_pages(), 1);

    // Jitter within integer rounding preserves cached layout; real resize invalidates it.
    session.set_viewport_width_pt(Some(450.4));
    assert!(session.cached_layout().is_some());
    session.set_viewport_width_pt(Some(800.0));
    assert!(session.cached_layout().is_none());
    assert_eq!(
        session.ensure_layout().unwrap().viewport_width_pt,
        Some(800)
    );

    // PDF export in WebLayout produces identical PrintLayout PDF bytes and preserves WebLayout.
    let web_pdf_path = dir.path().join("web_mode.pdf");
    session
        .execute_command(CommandRequest::new(
            CommandId::new("file.export").unwrap(),
            json!({ "path": web_pdf_path.to_string_lossy(), "format": "pdf" }),
        ))
        .unwrap();
    assert_eq!(std::fs::read(&web_pdf_path).unwrap(), print_pdf_bytes);
    assert_eq!(session.view_mode(), DocumentViewMode::WebLayout);
    assert_eq!(session.ensure_layout().unwrap().total_pages(), 1);

    // Switch to Draft and verify single-sheet layout while print layout stays 2 pages.
    session
        .execute_command(CommandRequest::new(
            CommandId::new("view.setViewMode").unwrap(),
            json!({ "mode": "draft" }),
        ))
        .unwrap();
    assert!(session.cached_layout().is_none());
    let draft_layout = session.ensure_layout().unwrap();
    assert_eq!(draft_layout.view_mode, DocumentViewMode::Draft);
    assert_eq!(draft_layout.total_pages(), 1);
    let print_snap = session.ensure_print_layout_arc().unwrap();
    assert_eq!(print_snap.view_mode, DocumentViewMode::PrintLayout);
    assert_eq!(print_snap.total_pages(), 2);
}

#[test]
fn view_print_preview_command_enters_preview_with_print_layout_even_from_web_or_draft() {
    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.insertText").unwrap(),
            json!({ "text": "Page one" }),
        ))
        .unwrap();
    session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.insertPageBreak").unwrap(),
            json!({}),
        ))
        .unwrap();
    session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.insertText").unwrap(),
            json!({ "text": "Page two" }),
        ))
        .unwrap();

    // Enter WebLayout (continuous 1-page flow), then enter PrintPreview via view.printPreview.
    session
        .execute_command(CommandRequest::new(
            CommandId::new("view.setViewMode").unwrap(),
            json!({ "mode": "webLayout" }),
        ))
        .unwrap();
    session.set_viewport_width_pt(Some(800.0));
    assert_eq!(session.ensure_layout().unwrap().total_pages(), 1);

    let cmd = CommandId::new("view.printPreview").unwrap();
    let avail_before = session.can_execute(&cmd);
    assert!(avail_before.enabled);
    assert!(!avail_before.active);

    let res = session
        .execute_command(CommandRequest::new(cmd.clone(), json!({})))
        .unwrap();
    assert!(res.changed);
    assert_eq!(session.view_mode(), DocumentViewMode::PrintPreview);
    assert!(session.can_execute(&cmd).active);

    let preview_layout = session.ensure_layout().unwrap();
    assert_eq!(preview_layout.view_mode, DocumentViewMode::PrintLayout);
    assert_eq!(preview_layout.total_pages(), 2);
    assert_eq!(preview_layout.viewport_width_pt, None);

    let err = session
        .execute_command(CommandRequest::new(cmd, json!({ "unexpected": 1 })))
        .expect_err("unknown params must fail");
    assert_eq!(
        err.control_error_code(),
        rocx_contracts::ControlErrorCode::BadRequest
    );
}

#[test]
fn m14_visual_aid_and_theme_commands_roundtrip_and_validate_inputs() {
    use rocx_contracts::{GridConfig, UiThemePreference};

    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    assert_eq!(session.ui_theme_preference(), UiThemePreference::System);
    assert!(!session.dark_canvas());
    assert!(!session.show_gridlines());
    assert!(!session.snap_to_grid());
    assert!(!session.show_baseline_grid());
    assert!(!session.show_boundaries());
    assert_eq!(session.grid_config(), GridConfig::default());

    for (raw, expected) in [
        ("light", UiThemePreference::Light),
        ("dark", UiThemePreference::Dark),
        ("highContrastDark", UiThemePreference::HighContrastDark),
        ("system", UiThemePreference::System),
    ] {
        let outcome = session
            .execute_command(CommandRequest::new(
                CommandId::new("view.setTheme").unwrap(),
                json!({ "theme": raw }),
            ))
            .unwrap();
        assert_eq!(session.ui_theme_preference(), expected);
        assert_eq!(outcome.snapshot.ui_theme_preference, expected);
    }

    for (cmd_name, key, get_flag) in [
        (
            "view.toggleDarkCanvas",
            "darkCanvas",
            EditorSession::dark_canvas as fn(&EditorSession) -> bool,
        ),
        (
            "view.toggleGridlines",
            "showGridlines",
            EditorSession::show_gridlines as fn(&EditorSession) -> bool,
        ),
        (
            "view.toggleSnapToGrid",
            "snapToGrid",
            EditorSession::snap_to_grid as fn(&EditorSession) -> bool,
        ),
        (
            "view.toggleBaselineGrid",
            "showBaselineGrid",
            EditorSession::show_baseline_grid as fn(&EditorSession) -> bool,
        ),
        (
            "view.toggleBoundaries",
            "showBoundaries",
            EditorSession::show_boundaries as fn(&EditorSession) -> bool,
        ),
    ] {
        let cmd = CommandId::new(cmd_name).unwrap();
        assert!(!session.can_execute(&cmd).active);
        let toggled = session
            .execute_command(CommandRequest::new(cmd.clone(), json!({})))
            .unwrap();
        assert!(toggled.changed);
        assert!(get_flag(&session));
        assert!(session.can_execute(&cmd).active);
        assert_eq!(toggled.data[key], json!(true));

        let explicit_off = session
            .execute_command(CommandRequest::new(cmd.clone(), json!({ key: false })))
            .unwrap();
        assert!(explicit_off.changed);
        assert!(!get_flag(&session));
        assert!(!session.can_execute(&cmd).active);
    }

    let grid_res = session
        .execute_command(CommandRequest::new(
            CommandId::new("view.setGridConfig").unwrap(),
            json!({ "gridSpacingPt": 24.0, "baselineStepPt": 16.0 }),
        ))
        .unwrap();
    assert!(grid_res.changed);
    assert_eq!(
        session.grid_config(),
        GridConfig {
            grid_spacing_pt: 24.0,
            baseline_step_pt: 16.0,
        }
    );
    assert_eq!(grid_res.snapshot.grid_config, session.grid_config());

    for bad in [
        ("view.setTheme", json!({ "theme": "neon" })),
        ("view.setTheme", json!({ "theme": "dark", "mode": "light" })),
        ("view.setTheme", json!({ "theme": "dark", "extra": true })),
        ("view.toggleDarkCanvas", json!({ "unknown": true })),
        ("view.toggleGridlines", json!({ "unknown": true })),
        ("view.toggleSnapToGrid", json!({ "unknown": true })),
        ("view.toggleBaselineGrid", json!({ "unknown": true })),
        ("view.toggleBoundaries", json!({ "unknown": true })),
        ("view.setGridConfig", json!({})),
        ("view.setGridConfig", json!({ "gridSpacingPt": 3.9 })),
        ("view.setGridConfig", json!({ "gridSpacingPt": 144.1 })),
        ("view.setGridConfig", json!({ "baselineStepPt": -1.0 })),
        ("view.setGridConfig", json!({ "baselineStepPt": f64::NAN })),
        (
            "view.setGridConfig",
            json!({ "gridSpacingPt": 18.0, "extra": 1 }),
        ),
    ] {
        let err = session
            .execute_command(CommandRequest::new(
                CommandId::new(bad.0).unwrap(),
                bad.1.clone(),
            ))
            .expect_err("invalid M14 view params must reject");
        assert_eq!(
            err.control_error_code(),
            rocx_contracts::ControlErrorCode::BadRequest,
            "expected BadRequest for {bad:?}"
        );
    }
}

#[test]
fn m20_codec_export_open_loss_and_print_commands_round_trip() {
    let dir = TempDirGuard::new("m20_codecs_print");
    let work_dir = dir.path().join("work");
    std::fs::create_dir_all(&work_dir).expect("create work dir");

    assert_eq!(
        EditorSession::infer_format_from_path(Path::new("a.rtf")),
        Some(FormatId::Rtf)
    );
    assert_eq!(
        EditorSession::infer_format_from_path(Path::new("a.txt")),
        Some(FormatId::PlainText)
    );
    assert_eq!(
        EditorSession::infer_format_from_path(Path::new("a.html")),
        Some(FormatId::Html)
    );
    assert_eq!(
        EditorSession::infer_format_from_path(Path::new("a.htm")),
        Some(FormatId::Html)
    );
    assert_eq!(
        EditorSession::infer_format_from_path(Path::new("a.epub")),
        Some(FormatId::Epub)
    );

    let mut session = EditorSession::new_blank(SessionConfig {
        sandbox: PathSandbox::confined(vec![work_dir.clone()], vec![work_dir.clone()]),
        ..SessionConfig::default()
    })
    .expect("sandboxed session");
    session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.insertText").unwrap(),
            json!({ "text": "Interoperability sample" }),
        ))
        .expect("insert text");

    let loss = session.inspect_export_loss(&FormatId::PlainText);
    assert_eq!(loss.format, FormatId::PlainText);

    for (ext, expected_fmt) in [
        ("rtf", FormatId::Rtf),
        ("txt", FormatId::PlainText),
        ("html", FormatId::Html),
        ("htm", FormatId::Html),
        ("epub", FormatId::Epub),
    ] {
        let out_path = work_dir.join(format!("sample.{ext}"));
        let exp = session
            .execute_command(CommandRequest::new(
                CommandId::new("file.export").unwrap(),
                json!({ "path": out_path.to_string_lossy() }),
            ))
            .expect("file.export by extension");
        assert!(exp.data["bytes"].as_u64().unwrap_or(0) > 0);
        assert!(out_path.exists());

        session
            .execute_command(CommandRequest::new(
                CommandId::new("redact.addRect").unwrap(),
                json!({
                    "pageIndex": 0,
                    "xPt": 10.0,
                    "yPt": 10.0,
                    "widthPt": 20.0,
                    "heightPt": 10.0
                }),
            ))
            .expect("add mark before open");
        assert!(!session.redaction_marks().is_empty());

        session
            .execute_command(CommandRequest::new(
                CommandId::new("file.open").unwrap(),
                json!({ "path": out_path.to_string_lossy() }),
            ))
            .expect("file.open lossy codec");
        assert!(session.redaction_marks().is_empty());
        assert!(session.lifecycle().source_path.is_none());
        assert!(session.lifecycle().lossy_source);
        assert!(session.requires_save_as());
        assert_eq!(session.lifecycle().opened_format, expected_fmt);
    }

    let printers = session
        .execute_command(CommandRequest::new(
            CommandId::new("print.listPrinters").unwrap(),
            json!({}),
        ))
        .expect("print.listPrinters");
    let list = printers.data["printers"]
        .as_array()
        .expect("printers array");
    assert!(!list.is_empty());
    assert!(!list[0]["name"].as_str().unwrap_or("").is_empty());

    let plan = session
        .execute_command(CommandRequest::new(
            CommandId::new("print.planJob").unwrap(),
            json!({
                "printerName": "Office LaserJet",
                "tray": "Tray1",
                "duplex": "longEdge",
                "colorMode": "grayscale",
                "commentsMode": "inMargins",
                "rangeSpec": "1",
                "parity": "all",
                "copies": 2,
                "collate": true,
                "imposition": "single"
            }),
        ))
        .expect("print.planJob");
    assert_eq!(plan.data["valid"], json!(true));
    assert_eq!(plan.data["plannedPageCount"], json!(2));

    for bad_print in [
        json!({ "printerName": "Evil; rm -rf /" }),
        json!({ "tray": "-oPageSize=A4" }),
        json!({ "printerName": "P`whoami`" }),
        json!({ "duplex": "quad" }),
        json!({ "colorMode": "neon" }),
        json!({ "commentsMode": "floating" }),
        json!({ "copies": 0 }),
    ] {
        let err = session
            .execute_command(CommandRequest::new(
                CommandId::new("print.planJob").unwrap(),
                bad_print,
            ))
            .expect_err("hostile or invalid print config must reject");
        assert_eq!(err.control_error_code(), ControlErrorCode::BadRequest);
    }
}

#[test]
fn m20_edge_cases_direct_session_io_sandbox_and_print_imposition() {
    let dir = TempDirGuard::new("m20_io_edge");
    let allowed_dir = dir.path().join("allowed");
    let outside_dir = dir.path().join("outside");
    std::fs::create_dir_all(&allowed_dir).expect("create allowed");
    std::fs::create_dir_all(&outside_dir).expect("create outside");

    let mut session = EditorSession::new_blank(SessionConfig {
        sandbox: PathSandbox::confined(vec![allowed_dir.clone()], vec![allowed_dir.clone()]),
        ..SessionConfig::default()
    })
    .expect("sandboxed session");
    session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.insertText").unwrap(),
            json!({ "text": "Edge case export text" }),
        ))
        .expect("insert text");

    let direct_rtf = allowed_dir.join("direct.rtf");
    let written = session
        .export_to_path_with_format(&direct_rtf, FormatId::Rtf)
        .expect("direct export_to_path_with_format");
    assert!(written.exists());
    let warnings = session.open_file(&direct_rtf).expect("direct open_file");
    let _ = warnings;
    assert!(session.lifecycle().lossy_source);
    assert!(session.lifecycle().source_path.is_none());
    assert_eq!(session.lifecycle().opened_format, FormatId::Rtf);

    let escape_out = outside_dir.join("escape.html");
    let exp_err = session
        .execute_command(CommandRequest::new(
            CommandId::new("file.export").unwrap(),
            json!({ "path": escape_out.to_string_lossy(), "format": "html" }),
        ))
        .expect_err("sandbox must reject escape export");
    assert_eq!(exp_err.control_error_code(), ControlErrorCode::Rejected);

    std::fs::write(&escape_out, b"<p>outside</p>").expect("write outside html");
    let open_err = session
        .execute_command(CommandRequest::new(
            CommandId::new("file.open").unwrap(),
            json!({ "path": escape_out.to_string_lossy() }),
        ))
        .expect_err("sandbox must reject escape open");
    assert_eq!(open_err.control_error_code(), ControlErrorCode::Rejected);

    let refreshed = session
        .execute_command(CommandRequest::new(
            CommandId::new("print.listPrinters").unwrap(),
            json!({ "refresh": true }),
        ))
        .expect("print.listPrinters refresh");
    assert!(refreshed.data["printers"].is_array());

    let one_page_even_err = session
        .execute_command(CommandRequest::new(
            CommandId::new("print.planJob").unwrap(),
            json!({ "parity": "evenOnly" }),
        ))
        .expect_err("evenOnly on 1-page document must reject");
    assert_eq!(
        one_page_even_err.control_error_code(),
        ControlErrorCode::BadRequest
    );

    session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.insertPageBreak").unwrap(),
            json!({}),
        ))
        .expect("insert page break");
    session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.insertText").unwrap(),
            json!({ "text": "Second page body" }),
        ))
        .expect("insert page 2 text");

    for req in [
        json!({ "parity": "oddOnly", "imposition": "4up" }),
        json!({
            "parity": "evenOnly",
            "imposition": { "mode": "nUp", "pagesPerSheet": 6, "order": "topToBottomLeftToRight", "drawBorders": true }
        }),
        json!({ "imposition": "booklet" }),
        json!({ "imposition": { "mode": "booklet", "binding": "right", "drawFoldMarks": false } }),
    ] {
        let ok = session
            .execute_command(CommandRequest::new(
                CommandId::new("print.planJob").unwrap(),
                req,
            ))
            .expect("valid print imposition/parity");
        assert_eq!(ok.data["valid"], json!(true));
    }

    for bad in [
        json!({ "parity": "diagonal" }),
        json!({ "imposition": "99up" }),
        json!({ "imposition": { "mode": "nUp", "pagesPerSheet": 3 } }),
        json!({ "imposition": { "mode": "booklet", "binding": "top" } }),
    ] {
        let err = session
            .execute_command(CommandRequest::new(
                CommandId::new("print.planJob").unwrap(),
                bad,
            ))
            .expect_err("invalid imposition/parity rejected");
        assert_eq!(err.control_error_code(), ControlErrorCode::BadRequest);
    }
}

fn set_editor_mode_test_cmd(
    session: &mut EditorSession,
    mode: &str,
) -> Result<bool, crate::error::CommandError> {
    session
        .execute_command(CommandRequest::new(
            CommandId::new("view.setEditorMode").unwrap(),
            json!({ "mode": mode }),
        ))
        .map(|out| out.changed)
}

#[test]
fn view_set_editor_mode_viewing_blocks_mutations_without_dirtying() {
    use rocx_contracts::EditorMode;
    use rocx_store::read_document_protection;

    use crate::session::SessionConfig;

    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    assert_eq!(session.editor_mode(), EditorMode::Editing);
    assert!(!session.snapshot().dirty);

    assert!(set_editor_mode_test_cmd(&mut session, "viewing").expect("switch to viewing"));
    assert_eq!(session.editor_mode(), EditorMode::Viewing);
    assert_eq!(session.snapshot().editor_mode, EditorMode::Viewing);
    assert!(!session.snapshot().dirty);
    assert!(!read_document_protection(session.package()).enforced);

    for blocked_cmd in [
        "edit.insertText",
        "text.bold",
        "doc.replace",
        "comment.create",
        "review.toggleTrackChanges",
    ] {
        let can = session.can_execute(&CommandId::new(blocked_cmd).unwrap());
        assert!(!can.enabled, "{blocked_cmd} must be disabled in Viewing");
        assert_eq!(can.reason_key, Some("disabledReason.viewing"));
        let err = session
            .execute_command(CommandRequest::new(
                CommandId::new(blocked_cmd).unwrap(),
                json!({}),
            ))
            .expect_err("mutation rejected in Viewing");
        assert_eq!(err.control_error_code(), ControlErrorCode::Rejected);
    }

    assert!(
        session
            .can_execute(&CommandId::new("doc.find").unwrap())
            .enabled
    );
    assert!(set_editor_mode_test_cmd(&mut session, "editing").expect("back to editing"));
    assert_eq!(session.editor_mode(), EditorMode::Editing);
    assert!(!session.snapshot().dirty);
    assert!(
        session
            .can_execute(&CommandId::new("edit.insertText").unwrap())
            .enabled
    );

    session
        .execute_command(CommandRequest::new(
            CommandId::new("view.setViewMode").unwrap(),
            json!({ "mode": "readMode" }),
        ))
        .unwrap();
    set_editor_mode_test_cmd(&mut session, "editing").unwrap();
    assert_eq!(session.view_mode(), DocumentViewMode::PrintLayout);
}

#[test]
fn view_set_editor_mode_reviewing_toggles_tracking_and_preserves_across_viewing() {
    use rocx_contracts::{EditorMode, MarkupViewMode};

    use crate::session::SessionConfig;

    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    session.set_markup_mode(MarkupViewMode::NoMarkup);
    session
        .execute_command(CommandRequest::new(
            CommandId::new("view.setViewMode").unwrap(),
            json!({ "mode": "readMode" }),
        ))
        .unwrap();

    assert!(set_editor_mode_test_cmd(&mut session, "reviewing").expect("switch to reviewing"));
    assert_eq!(session.editor_mode(), EditorMode::Reviewing);
    assert!(session.snapshot().track_revisions);
    assert_eq!(session.markup_mode(), MarkupViewMode::SimpleMarkup);
    assert_eq!(session.view_mode(), DocumentViewMode::PrintLayout);

    let rev_before = session.snapshot().revision;
    set_editor_mode_test_cmd(&mut session, "viewing").unwrap();
    assert_eq!(session.snapshot().revision, rev_before);
    assert_eq!(session.editor_mode(), EditorMode::Viewing);

    set_editor_mode_test_cmd(&mut session, "reviewing").unwrap();
    assert_eq!(session.snapshot().revision, rev_before);
    assert_eq!(session.editor_mode(), EditorMode::Reviewing);
    assert!(session.snapshot().track_revisions);

    set_editor_mode_test_cmd(&mut session, "editing").unwrap();
    assert_eq!(session.editor_mode(), EditorMode::Editing);
    assert!(!session.snapshot().track_revisions);
}

#[test]
fn view_set_editor_mode_respects_document_protection_and_rejects_bad_requests() {
    use rocx_contracts::EditorMode;

    use crate::session::SessionConfig;

    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    session
        .execute_command(CommandRequest::new(
            CommandId::new("review.setDocumentProtection").unwrap(),
            json!({ "edit": "readOnly", "enforcement": true }),
        ))
        .unwrap();
    assert_eq!(session.editor_mode(), EditorMode::Viewing);
    for target in ["editing", "reviewing"] {
        let err = set_editor_mode_test_cmd(&mut session, target)
            .expect_err("readOnly rejects Editing/Reviewing");
        assert_eq!(err.control_error_code(), ControlErrorCode::Rejected);
    }

    session
        .execute_command(CommandRequest::new(
            CommandId::new("review.setDocumentProtection").unwrap(),
            json!({ "edit": "none", "enforcement": false }),
        ))
        .unwrap();
    assert_eq!(session.editor_mode(), EditorMode::Editing);
    assert!(!session.is_viewing_mode());

    session
        .execute_command(CommandRequest::new(
            CommandId::new("review.setDocumentProtection").unwrap(),
            json!({ "edit": "trackedChanges", "enforcement": true }),
        ))
        .unwrap();
    assert_eq!(session.editor_mode(), EditorMode::Reviewing);
    let err_edit = set_editor_mode_test_cmd(&mut session, "editing")
        .expect_err("trackedChanges rejects Editing");
    assert_eq!(err_edit.control_error_code(), ControlErrorCode::Rejected);
    set_editor_mode_test_cmd(&mut session, "viewing").unwrap();
    assert_eq!(session.editor_mode(), EditorMode::Viewing);
    set_editor_mode_test_cmd(&mut session, "reviewing").unwrap();
    assert_eq!(session.editor_mode(), EditorMode::Reviewing);

    for bad in [
        json!({}),
        json!({ "mode": "bogus" }),
        json!({ "mode": "editing", "extra": true }),
        json!({ "mode": 123 }),
    ] {
        let err = session
            .execute_command(CommandRequest::new(
                CommandId::new("view.setEditorMode").unwrap(),
                bad,
            ))
            .expect_err("invalid mode payload rejected");
        assert_eq!(err.control_error_code(), ControlErrorCode::BadRequest);
    }
}

#[test]
fn doc_set_default_tab_stop_updates_settings_and_rejects_invalid() {
    let pkg = OoxmlPackage::new_blank();
    let mut session =
        EditorSession::from_package(pkg, None, SessionConfig::default()).expect("session");
    let cmd_id = CommandId::new("doc.setDefaultTabStop").unwrap();

    let res = session
        .execute_command(CommandRequest::new(cmd_id.clone(), json!({ "pt": 18.0 })))
        .expect("set default tab stop in pt");
    assert_eq!(res.data["twips"], 360);
    assert_eq!(
        rocx_store::read_default_tab_stop_twips(session.package()),
        Some(360)
    );

    let res_tw = session
        .execute_command(CommandRequest::new(cmd_id.clone(), json!({ "twips": 720 })))
        .expect("set default tab stop in twips");
    assert_eq!(res_tw.data["twips"], 720);
    assert_eq!(
        rocx_store::read_default_tab_stop_twips(session.package()),
        Some(720)
    );

    for bad in [
        json!({}),
        json!({ "twips": 0 }),
        json!({ "pt": 2000.0 }),
        json!({ "twips": 360, "pt": 18.0 }),
    ] {
        assert!(
            session
                .execute_command(CommandRequest::new(cmd_id.clone(), bad))
                .is_err()
        );
    }
}

#[test]
fn doc_properties_supports_first_page_number_and_custom_properties_roundtrip() {
    let pkg = OoxmlPackage::new_blank();
    let mut session =
        EditorSession::from_package(pkg, None, SessionConfig::default()).expect("session");
    let get_id = CommandId::new("doc.getProperties").unwrap();
    let set_id = CommandId::new("doc.setProperties").unwrap();

    let initial = session
        .execute_command(CommandRequest::new(get_id.clone(), json!({})))
        .expect("get initial");
    assert!(initial.data["firstPageNumber"].is_null());
    assert_eq!(initial.data["custom"].as_array().unwrap().len(), 0);

    let updated = session
        .execute_command(CommandRequest::new(
            set_id.clone(),
            json!({
                "firstPageNumber": 6,
                "custom": [
                    { "name": "Owner", "propType": "text", "value": "Ada" },
                    { "name": "Build", "propType": "number", "value": "7" },
                    { "name": "Approved", "propType": "boolean", "value": "true" },
                    { "name": "ReleaseDate", "propType": "date", "value": "2026-04-12" }
                ]
            }),
        ))
        .expect("set custom + firstPageNumber");
    assert_eq!(updated.data["firstPageNumber"], 6);
    assert_eq!(updated.data["custom"].as_array().unwrap().len(), 4);

    let reread = session
        .execute_command(CommandRequest::new(get_id.clone(), json!({})))
        .expect("get updated");
    assert_eq!(reread.data["firstPageNumber"], 6);
    assert_eq!(reread.data["custom"][0]["name"], "Owner");

    let cleared = session
        .execute_command(CommandRequest::new(
            set_id.clone(),
            json!({ "firstPageNumber": null, "custom": [] }),
        ))
        .expect("clear firstPageNumber and custom");
    assert!(cleared.data["firstPageNumber"].is_null());
    assert_eq!(cleared.data["custom"].as_array().unwrap().len(), 0);

    for bad in [
        json!({ "firstPageNumber": 0 }),
        json!({ "firstPageNumber": 10001 }),
        json!({ "firstPageNumber": "six" }),
        json!({ "custom": [{ "name": "Dup", "propType": "text", "value": "1" }, { "name": "dup", "propType": "text", "value": "2" }] }),
    ] {
        assert!(
            session
                .execute_command(CommandRequest::new(set_id.clone(), bad))
                .is_err()
        );
    }
}

#[test]
fn file_open_elevated_sandbox_tier_applies_elevated_xml_node_limit() {
    let root = TempDirGuard::new("elevated_open");
    let docx_path = root.path().join("sample.docx");
    let blank_bytes = EditorSession::new_blank(SessionConfig::default())
        .unwrap()
        .package()
        .to_bytes()
        .unwrap();
    std::fs::write(&docx_path, &blank_bytes).unwrap();

    let tight_limits = rocx_contracts::ResourceLimits {
        max_xml_nodes: 5,
        ..rocx_contracts::ResourceLimits::DEFAULT
    };
    let mut session = EditorSession::new_blank(SessionConfig {
        resource_limits: tight_limits,
        sandbox: crate::sandbox::PathSandbox::confined(
            vec![root.path().to_path_buf()],
            vec![root.path().to_path_buf()],
        ),
        ..SessionConfig::default()
    })
    .unwrap();

    let open_id = CommandId::new("file.open").unwrap();
    let std_err = session
        .execute_command(CommandRequest::new(
            open_id.clone(),
            json!({ "path": docx_path.to_string_lossy(), "sandboxTier": "standard" }),
        ))
        .expect_err("standard tier with tight max_xml_nodes must fail");
    assert!(matches!(
        std_err,
        CommandError::Io(rocx_io::IoError::LimitExceeded(_))
            | CommandError::Engine(rocx_contracts::EngineError::ResourceLimitExceeded(_))
    ));

    let ok = session
        .execute_command(CommandRequest::new(
            open_id,
            json!({ "path": docx_path.to_string_lossy(), "sandboxTier": "elevated" }),
        ))
        .expect("elevated tier must apply ResourceLimits::ELEVATED.max_xml_nodes");
    assert!(ok.changed);
}

#[test]
fn hwpx_save_as_export_open_and_loss_commands_round_trip() {
    assert_eq!(
        EditorSession::infer_format_from_path(Path::new("report.hwpx")),
        Some(FormatId::Hwpx)
    );
    assert_eq!(super::parse_import_format("HWPX").unwrap(), FormatId::Hwpx);
    assert_eq!(super::parse_export_format("hwpx").unwrap(), FormatId::Hwpx);

    let dir = TempDirGuard::new("hwpx_io_ops");
    let work_dir = dir.path().join("work");
    std::fs::create_dir_all(&work_dir).expect("create work dir");

    let mut session = EditorSession::new_blank(SessionConfig {
        sandbox: PathSandbox::confined(vec![work_dir.clone()], vec![work_dir.clone()]),
        ..SessionConfig::default()
    })
    .expect("sandboxed session");
    session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.insertText").unwrap(),
            json!({ "text": "한컴 한글 HWPX 테스트" }),
        ))
        .expect("insert Korean text");

    let exported_path = work_dir.join("export.hwpx");
    let exp = session
        .execute_command(CommandRequest::new(
            CommandId::new("file.export").unwrap(),
            json!({ "path": exported_path.to_string_lossy() }),
        ))
        .expect("file.export hwpx");
    assert!(exp.data["bytes"].as_u64().unwrap_or(0) > 0);
    assert!(exported_path.exists());

    let loss = session
        .execute_command(CommandRequest::new(
            CommandId::new("file.inspectExportLoss").unwrap(),
            json!({ "format": "hwpx" }),
        ))
        .expect("file.inspectExportLoss hwpx");
    assert_eq!(loss.data["format"], "hwpx");

    let saved_path = work_dir.join("saved.hwpx");
    let saved = session
        .execute_command(CommandRequest::new(
            CommandId::new("file.saveAs").unwrap(),
            json!({ "path": saved_path.to_string_lossy() }),
        ))
        .expect("file.saveAs hwpx");
    assert!(
        saved.data["path"]
            .as_str()
            .is_some_and(|p| p.ends_with("saved.hwpx"))
    );
    assert!(saved_path.exists());
    assert!(!session.requires_save_as());
    assert_eq!(session.lifecycle().opened_format, FormatId::Hwpx);

    session
        .execute_command(CommandRequest::new(
            CommandId::new("file.open").unwrap(),
            json!({ "path": exported_path.to_string_lossy() }),
        ))
        .expect("file.open hwpx");
    assert_eq!(session.lifecycle().opened_format, FormatId::Hwpx);
    assert!(!session.requires_save_as());
}

#[test]
fn file_open_as_copy_leaves_document_untitled_and_unbound_across_formats() {
    let dir = TempDirGuard::new("open_as_copy_ops");
    let work_dir = dir.path().join("work");
    std::fs::create_dir_all(&work_dir).expect("create work dir");

    let mut writer = EditorSession::new_blank(SessionConfig {
        sandbox: PathSandbox::confined(vec![work_dir.clone()], vec![work_dir.clone()]),
        ..SessionConfig::default()
    })
    .expect("writer session");
    writer
        .execute_command(CommandRequest::new(
            CommandId::new("edit.insertText").unwrap(),
            json!({ "text": "Copy source body text" }),
        ))
        .expect("insert text");

    let docx_path = work_dir.join("source.docx");
    writer
        .execute_command(CommandRequest::new(
            CommandId::new("file.saveAs").unwrap(),
            json!({ "path": docx_path.to_string_lossy() }),
        ))
        .expect("save docx");

    let odt_path = work_dir.join("source.odt");
    writer
        .execute_command(CommandRequest::new(
            CommandId::new("file.export").unwrap(),
            json!({ "path": odt_path.to_string_lossy() }),
        ))
        .expect("export odt");

    let md_path = work_dir.join("source.md");
    std::fs::write(&md_path, "# Copy Heading\n\nMarkdown copy text\n").expect("write md");

    let mut reader = EditorSession::new_blank(SessionConfig {
        sandbox: PathSandbox::confined(vec![work_dir.clone()], vec![work_dir.clone()]),
        ..SessionConfig::default()
    })
    .expect("reader session");

    for path in [&docx_path, &odt_path, &md_path] {
        reader
            .execute_command(CommandRequest::new(
                CommandId::new("file.open").unwrap(),
                json!({
                    "path": path.to_string_lossy(),
                    "openAsCopy": true
                }),
            ))
            .expect("open as copy");
        assert_eq!(reader.lifecycle().source_path, None);
        assert_eq!(reader.lifecycle().display_name, None);
        assert!(reader.requires_save_as());

        let save_err = reader
            .execute_command(CommandRequest::new(
                CommandId::new("file.save").unwrap(),
                json!({}),
            ))
            .expect_err("direct save on untitled copy must be rejected");
        assert!(matches!(save_err, CommandError::Rejected(_)));
    }

    let summary = crate::session::compute_package_text_summary(reader.package());
    assert!(summary.word_count >= 3);
}
