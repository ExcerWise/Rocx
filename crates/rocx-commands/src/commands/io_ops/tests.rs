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

mod confined_templates_omit;
mod view_editor_mode;
