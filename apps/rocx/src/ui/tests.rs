use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use gpui_kit::RenderImage;
use rocx_commands::{CommandRequest, EditorSession, SessionConfig};
use rocx_contracts::CommandId;
use rocx_paint_ir::Rgba8;
use rocx_paint_ir::painter::PaintOptions;
use rocx_render::{FontRegistryGlyphProvider, TileRequest, rasterize_page_tile};
use rocx_store::TemplateUpdateOutcome;
use serde_json::json;

use super::{
    BackstageFocusTarget, ControlPollMarker, PageDirection, ReviewUiCache,
    THUMBNAIL_ITEM_HEIGHT_PX, THUMBNAIL_OVERSCAN_ROWS, ThumbnailRasterPlan,
    apply_chrome_activation_outcome, build_thumbnail_items_with_hashes,
    handle_workspace_escape_state, navigation_pane_inner_width_px, page_scroll_offset,
    plan_missing_thumbnails, reveal_axis_offset, select_ribbon_tab_state,
    should_invalidate_after_control_drain, thumbnail_overscan_rows_for_columns,
};
use crate::chrome_router::{
    ChromeActivationResult, HostChromeRouter, NoopChromeCallbacks, localized_command_error,
};
use crate::profile::{DesktopSettings, ProfilePaths, ProfilePathsDesktopExt as _};
use crate::state::{ActiveDialog, DesktopChromeState, DocumentWindowState};
use crate::tile_cache::{
    MAX_CACHED_THUMBNAILS, PagePaintCache, ThumbnailCache, ThumbnailKey,
    rgba_tile_into_render_image, visible_thumbnail_grid_range, visible_thumbnail_range,
};
use crate::ui::ribbon::{
    THUMBNAIL_ROW_GAP_PX, backstage_update_template_payload, thumbnail_columns_for_width,
    virtual_thumbnail_grid_spacers, virtual_thumbnail_spacers,
};

fn make_synthetic_thumb(fill: u8) -> Arc<RenderImage> {
    let bytes = vec![fill; 16 * 16 * 4];
    let buffer = image::RgbaImage::from_raw(16, 16, bytes).expect("rgba buffer");
    Arc::new(RenderImage::new(vec![image::Frame::new(buffer)]))
}

fn assert_initial_review_marker(marker: &ControlPollMarker) {
    use rocx_contracts::MarkupViewMode;

    assert!(!marker.track_revisions);
    assert_eq!(marker.markup_mode, MarkupViewMode::NoMarkup);
    assert_eq!(marker.active_change_id, None);
    assert_eq!(marker.active_comment_id, None);
    assert!(!marker.reviewing_pane_open);
    assert!(!marker.comments_pane_open);
    assert!(!marker.version_history_pane_open);
    assert!(!marker.has_pending_compare);
}

fn assert_pane_toggle_syncs_panel(
    session: &mut EditorSession,
    chrome: &mut DesktopChromeState,
    prev: &ControlPollMarker,
    command: &str,
    params: serde_json::Value,
    expected_panel: crate::state::ActivePanel,
) -> ControlPollMarker {
    use crate::state::ActivePanel;

    session
        .execute_command(CommandRequest::new(
            CommandId::new(command).unwrap(),
            params,
        ))
        .unwrap();
    let next = ControlPollMarker::capture(session);
    super::sync_active_panel_after_control_drain(prev, &next, chrome, session);
    assert!(should_invalidate_after_control_drain(prev, session));
    assert_eq!(chrome.active_panel, expected_panel);
    assert_eq!(
        session.comments_pane_open(),
        expected_panel == ActivePanel::Comments
    );
    assert_eq!(
        session.reviewing_pane_open(),
        expected_panel == ActivePanel::Reviewing
    );
    assert_eq!(
        session.version_history_pane_open(),
        expected_panel == ActivePanel::VersionHistory
    );
    ControlPollMarker::capture(session)
}

struct ControlPaneHarness {
    bridge: crate::control_bridge::ControlBridge,
    state: DocumentWindowState,
    cmd_tx: Option<std::sync::mpsc::Sender<(String, serde_json::Value)>>,
    done_rx: std::sync::mpsc::Receiver<bool>,
    worker: Option<std::thread::JoinHandle<()>>,
}

impl ControlPaneHarness {
    fn send_and_drain(
        &mut self,
        command: &str,
        params: serde_json::Value,
        expected_panel: crate::state::ActivePanel,
    ) {
        use crate::state::ActivePanel;

        self.cmd_tx
            .as_ref()
            .unwrap()
            .send((command.to_owned(), params))
            .unwrap();
        let mut last_effects = super::ControlDrainEffects::default();
        let mut completed = None;
        for _ in 0..80 {
            let eff = super::drain_control_bridge_into_state(&mut self.bridge, &mut self.state);
            if eff.processed_change {
                last_effects = eff;
            }
            if let Ok(changed) = self.done_rx.try_recv() {
                completed = Some(changed);
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert_eq!(
            completed,
            Some(true),
            "control command {command} should change state"
        );
        assert!(last_effects.processed_change);
        assert!(last_effects.invalidate_caches);
        assert_eq!(self.state.chrome.active_panel, expected_panel);
        assert_eq!(
            self.state.session.comments_pane_open(),
            expected_panel == ActivePanel::Comments
        );
        assert_eq!(
            self.state.session.reviewing_pane_open(),
            expected_panel == ActivePanel::Reviewing
        );
        assert_eq!(
            self.state.session.version_history_pane_open(),
            expected_panel == ActivePanel::VersionHistory
        );
    }

    fn shutdown(mut self) {
        self.cmd_tx.take();
        if let Some(worker) = self.worker.take() {
            worker.join().unwrap();
        }
        self.bridge.shutdown();
    }
}

fn build_paired_move_package() -> rocx_store::OoxmlPackage {
    use rocx_contracts::ResourceLimits;
    use rocx_store::{
        CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS, CONTENT_TYPE_STYLES,
        OPC_CONTENT_TYPES_NS, OPC_RELS_NS, OoxmlPackage, REL_TYPE_OFFICE_DOCUMENT,
        REL_TYPE_SETTINGS, REL_TYPE_STYLES, WML_NS, write_zip_deterministic,
    };

    let body_xml = r#"
            <w:p><w:moveFromRangeStart w:id="2" w:name="mv1" w:author="Alice"/><w:moveFrom w:id="3" w:author="Alice"><w:r><w:delText>moved</w:delText></w:r></w:moveFrom><w:moveFromRangeEnd w:id="2"/></w:p>
            <w:p><w:moveToRangeStart w:id="4" w:name="mv1" w:author="Bob"/><w:moveTo w:id="5" w:author="Bob"><w:r><w:t>moved</w:t></w:r></w:moveTo><w:moveToRangeEnd w:id="4"/></w:p>
        "#;
    let ct = format!(
        r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/></Types>"#
    );
    let root_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/></Relationships>"#
    );
    let doc_xml =
        format!(r#"<w:document xmlns:w="{WML_NS}"><w:body>{body_xml}</w:body></w:document>"#);
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style></w:styles>"#
    );
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let bytes = write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), doc_xml.as_bytes()),
        ("word/styles.xml".to_owned(), styles.as_bytes()),
        ("word/settings.xml".to_owned(), settings.as_bytes()),
    ])
    .expect("zip");
    OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT)
        .expect("parse paired move pkg")
        .0
}

fn drain_remote_command(
    bridge: &mut crate::control_bridge::ControlBridge,
    state: &mut DocumentWindowState,
    cmd_tx: &std::sync::mpsc::Sender<(String, serde_json::Value)>,
    done_rx: &std::sync::mpsc::Receiver<serde_json::Value>,
    command: &str,
    params: serde_json::Value,
) -> (super::ControlDrainEffects, serde_json::Value) {
    cmd_tx.send((command.to_owned(), params)).unwrap();
    let mut combined = super::ControlDrainEffects::default();
    let mut data = None;
    for _ in 0..80 {
        let eff = super::drain_control_bridge_into_state(bridge, state);
        combined.processed_change |= eff.processed_change;
        combined.clear_classic_popup |= eff.clear_classic_popup;
        combined.direction_changed |= eff.direction_changed;
        combined.invalidate_caches |= eff.invalidate_caches;
        combined.version_history_changed |= eff.version_history_changed;
        combined.document_replaced |= eff.document_replaced;
        if let Ok(payload) = done_rx.try_recv() {
            data = Some(payload);
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    (
        combined,
        data.unwrap_or_else(|| panic!("timed out waiting for `{command}`")),
    )
}

fn dummy_version_pane_key(
    state: &DocumentWindowState,
    epoch: u64,
) -> Option<super::VersionPaneKey> {
    Some(super::VersionPaneKey {
        doc_id: state.session.document_id().clone(),
        source_path: state.session.lifecycle().source_path.clone(),
        locale: state.session.locale(),
        can_save_named: true,
        can_restore: true,
        epoch,
    })
}

fn write_sample_switch_docs(
    doc_a: &std::path::Path,
    doc_b: &std::path::Path,
    tpl_c: &std::path::Path,
) {
    let mut w = EditorSession::new_blank(SessionConfig::default()).unwrap();
    w.execute_command(CommandRequest::new(
        CommandId::new("edit.insertText").unwrap(),
        json!({ "text": "Doc A" }),
    ))
    .unwrap();
    w.execute_command(CommandRequest::new(
        CommandId::new("file.saveAs").unwrap(),
        json!({ "path": doc_a.to_string_lossy(), "format": "docx" }),
    ))
    .unwrap();
    w.execute_command(CommandRequest::new(
        CommandId::new("file.newBlank").unwrap(),
        json!({}),
    ))
    .unwrap();
    w.execute_command(CommandRequest::new(
        CommandId::new("edit.insertText").unwrap(),
        json!({ "text": "Doc B" }),
    ))
    .unwrap();
    w.execute_command(CommandRequest::new(
        CommandId::new("file.saveAs").unwrap(),
        json!({ "path": doc_b.to_string_lossy(), "format": "docx" }),
    ))
    .unwrap();
    w.execute_command(CommandRequest::new(
        CommandId::new("file.newBlank").unwrap(),
        json!({}),
    ))
    .unwrap();
    w.execute_command(CommandRequest::new(
        CommandId::new("edit.insertText").unwrap(),
        json!({ "text": "Template C" }),
    ))
    .unwrap();
    w.execute_command(CommandRequest::new(
        CommandId::new("file.saveAs").unwrap(),
        json!({ "path": tpl_c.to_string_lossy(), "format": "dotx" }),
    ))
    .unwrap();
}

struct VersionInlineTestHarness {
    bridge: crate::control_bridge::ControlBridge,
    state: DocumentWindowState,
    cmd_tx: Option<std::sync::mpsc::Sender<(String, serde_json::Value)>>,
    done_rx: std::sync::mpsc::Receiver<serde_json::Value>,
    worker: Option<std::thread::JoinHandle<()>>,
    epoch: u64,
    pane_key: Option<super::VersionPaneKey>,
    renaming_id: Option<String>,
    focus_rename: bool,
    status_notice: Option<String>,
}

impl VersionInlineTestHarness {
    fn run_and_apply(
        &mut self,
        command: &str,
        params: serde_json::Value,
    ) -> (super::ControlDrainEffects, serde_json::Value) {
        let tx = self.cmd_tx.as_ref().unwrap();
        let (eff, data) = drain_remote_command(
            &mut self.bridge,
            &mut self.state,
            tx,
            &self.done_rx,
            command,
            params,
        );
        super::apply_version_pane_control_effects(
            eff,
            &mut self.epoch,
            &mut self.pane_key,
            &mut self.renaming_id,
            &mut self.focus_rename,
            &mut self.status_notice,
        );
        (eff, data)
    }

    fn seed_inline_state(&mut self, rename_id: &str, notice: &str) {
        self.pane_key = dummy_version_pane_key(&self.state, self.epoch);
        self.renaming_id = Some(rename_id.to_owned());
        self.focus_rename = true;
        self.status_notice = Some(notice.to_owned());
    }

    fn assert_inline_preserved(&self, expected_rename: &str, expected_notice: &str) {
        assert_eq!(self.renaming_id.as_deref(), Some(expected_rename));
        assert!(self.focus_rename);
        assert_eq!(self.status_notice.as_deref(), Some(expected_notice));
    }

    fn assert_inline_cleared(&self) {
        assert!(self.pane_key.is_none());
        assert!(self.renaming_id.is_none());
        assert!(!self.focus_rename);
        assert!(self.status_notice.is_none());
    }

    fn assert_same_doc_flows(&mut self, doc_a: &std::path::Path) {
        self.seed_inline_state("v1", "Restored snapshot");
        let (edit_eff, _) = self.run_and_apply("edit.insertText", json!({ "text": "Hello" }));
        assert!(!edit_eff.document_replaced);
        assert_eq!(self.epoch, 1);
        assert!(self.pane_key.is_none());
        self.assert_inline_preserved("v1", "Restored snapshot");

        self.pane_key = dummy_version_pane_key(&self.state, self.epoch);
        let (save_as_eff, _) = self.run_and_apply(
            "file.saveAs",
            json!({ "path": doc_a.to_string_lossy(), "format": "docx" }),
        );
        assert!(!save_as_eff.document_replaced && save_as_eff.version_history_changed);
        assert_eq!(self.epoch, 2);
        assert!(self.pane_key.is_none());
        self.assert_inline_preserved("v1", "Restored snapshot");

        let (edit2_eff, _) = self.run_and_apply("edit.insertText", json!({ "text": " world" }));
        assert!(!edit2_eff.document_replaced);
        let (save_eff, _) = self.run_and_apply("file.save", json!({}));
        assert!(!save_eff.document_replaced && save_eff.version_history_changed);
        self.assert_inline_preserved("v1", "Restored snapshot");

        let (_, ver_data) =
            self.run_and_apply("version.saveNamed", json!({ "label": "Checkpoint" }));
        let ver_id = ver_data["version"]["versionId"]
            .as_str()
            .unwrap()
            .to_owned();
        self.renaming_id = Some(ver_id.clone());
        let (ren_eff, _) = self.run_and_apply(
            "version.rename",
            json!({ "versionId": ver_id, "label": "Checkpoint Renamed" }),
        );
        assert!(!ren_eff.document_replaced && ren_eff.version_history_changed);
        self.assert_inline_preserved(&ver_id, "Restored snapshot");

        let (mode_eff, _) =
            self.run_and_apply("review.setMarkupMode", json!({ "mode": "allMarkup" }));
        assert!(!mode_eff.document_replaced);
        self.assert_inline_preserved(&ver_id, "Restored snapshot");
    }

    fn assert_doc_switch_flows(&mut self, doc_b: &std::path::Path, tpl_c: &std::path::Path) {
        self.pane_key = dummy_version_pane_key(&self.state, self.epoch);
        let prev_epoch = self.epoch;
        let (open_eff, _) =
            self.run_and_apply("file.open", json!({ "path": doc_b.to_string_lossy() }));
        assert!(open_eff.processed_change && open_eff.document_replaced);
        assert!(open_eff.invalidate_caches);
        assert_eq!(self.epoch, prev_epoch + 1);
        self.assert_inline_cleared();

        let _ = self.state.session.ensure_layout().unwrap();
        self.seed_inline_state("stale", "Documents are identical");
        let (blank_eff, _) = self.run_and_apply("file.newBlank", json!({}));
        assert!(blank_eff.document_replaced);
        self.assert_inline_cleared();

        self.seed_inline_state("stale-2", "Restored snapshot");
        let (tpl_eff, _) = self.run_and_apply(
            "file.newFromTemplate",
            json!({ "path": tpl_c.to_string_lossy() }),
        );
        assert!(tpl_eff.document_replaced);
        self.assert_inline_cleared();
    }

    fn shutdown(mut self) {
        self.cmd_tx.take();
        if let Some(worker) = self.worker.take() {
            worker.join().unwrap();
        }
        self.bridge.shutdown();
    }
}

mod canvas_comment_shortcut;
mod control_drain_invalidates;
mod control_poll_marker;
mod keytips_classic_mnemonics;
mod select_outline_row;
mod split_view_heights;
