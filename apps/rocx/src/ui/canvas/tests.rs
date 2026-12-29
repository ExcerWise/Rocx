use rocx_commands::{CommandRequest, EditorSession, SessionConfig};
use rocx_contracts::{CommandId, NodeId};
use rocx_fonts::FontRegistry;
use rocx_i18n::Locale;
use rocx_layout::{BlockBox, CaretPosition, LayoutOptions, TabStopAlignment, layout_document_full};
use serde_json::json;

use super::{
    DocumentViewportGeometry, PAGE_GAP_PT, PAGE_PADDING_TOP_PT, PageDirection, RulerState,
    RulerUnit, page_navigation_key,
};
use crate::profile::{DesktopSettings, ProfilePaths, ProfilePathsDesktopExt as _};
use crate::state::DocumentWindowState;
use crate::ui::canvas_interaction::find_hyperlink_in_element_for_test;

fn verify_ruler_margins_drag_and_clamp(state: &mut DocumentWindowState) {
    let layout = state.session.ensure_layout().unwrap().clone();
    let ruler = RulerState::from_state(state, &layout).expect("ruler present");

    assert_eq!(
        ruler.hit_test_horizontal_handle(ruler.left_margin_pt, 11.0, 1.0),
        Some(super::RulerDragHandle::LeftMargin)
    );
    let right_edge = ruler.page_width_pt - ruler.right_margin_pt;
    assert_eq!(
        ruler.hit_test_horizontal_handle(right_edge, 11.0, 1.0),
        Some(super::RulerDragHandle::RightMargin)
    );
    assert_eq!(
        ruler.hit_test_vertical_handle(ruler.top_margin_pt, 1.0),
        Some(super::RulerDragHandle::TopMargin)
    );
    let bottom_edge = ruler.page_height_pt - ruler.bottom_margin_pt;
    assert_eq!(
        ruler.hit_test_vertical_handle(bottom_edge, 1.0),
        Some(super::RulerDragHandle::BottomMargin)
    );

    let extreme_left = ruler
        .margin_command_for_drag(super::RulerDragHandle::LeftMargin, ruler.page_width_pt)
        .expect("left margin command");
    let max_left_twips =
        ((ruler.page_width_pt - ruler.right_margin_pt - 72.0) * 20.0).round() as i64;
    assert_eq!(extreme_left["leftTwips"].as_i64(), Some(max_left_twips));

    let extreme_right = ruler
        .margin_command_for_drag(super::RulerDragHandle::RightMargin, 0.0)
        .expect("right margin command");
    let max_right_twips =
        ((ruler.page_width_pt - ruler.left_margin_pt - 72.0) * 20.0).round() as i64;
    assert_eq!(extreme_right["rightTwips"].as_i64(), Some(max_right_twips));

    let extreme_top = ruler
        .margin_command_for_drag(super::RulerDragHandle::TopMargin, ruler.page_height_pt)
        .expect("top margin command");
    let max_top_twips =
        ((ruler.page_height_pt - ruler.bottom_margin_pt - 72.0) * 20.0).round() as i64;
    assert_eq!(extreme_top["topTwips"].as_i64(), Some(max_top_twips));

    let extreme_bottom = ruler
        .margin_command_for_drag(super::RulerDragHandle::BottomMargin, 0.0)
        .expect("bottom margin command");
    let max_bottom_twips =
        ((ruler.page_height_pt - ruler.top_margin_pt - 72.0) * 20.0).round() as i64;
    assert_eq!(
        extreme_bottom["bottomTwips"].as_i64(),
        Some(max_bottom_twips)
    );

    let left_cmd = ruler
        .margin_command_for_drag(super::RulerDragHandle::LeftMargin, 108.0)
        .unwrap();
    state
        .session
        .execute_command(CommandRequest::new(
            CommandId::new("section.margins").unwrap(),
            left_cmd,
        ))
        .unwrap();
    let top_cmd = ruler
        .margin_command_for_drag(super::RulerDragHandle::TopMargin, 54.0)
        .unwrap();
    state
        .session
        .execute_command(CommandRequest::new(
            CommandId::new("section.margins").unwrap(),
            top_cmd,
        ))
        .unwrap();
    let after_layout = state.session.ensure_layout().unwrap().clone();
    let after_ruler = RulerState::from_state(state, &after_layout).unwrap();
    assert!((after_ruler.left_margin_pt - 108.0).abs() < 0.2);
    assert!((after_ruler.top_margin_pt - 54.0).abs() < 0.2);
}

fn verify_ruler_columns_drag(state: &mut DocumentWindowState) {
    state
        .session
        .execute_command(CommandRequest::new(
            CommandId::new("section.columns").unwrap(),
            json!({ "count": 2, "spaceTwips": 720, "equalWidth": true, "separator": true }),
        ))
        .unwrap();
    let col_layout = state.session.ensure_layout().unwrap().clone();
    let col_ruler = RulerState::from_state(state, &col_layout).unwrap();
    let cols_info = col_ruler
        .columns
        .as_ref()
        .expect("multi-column info extracted");
    assert_eq!(cols_info.cols.len(), 2);
    let gap_center_pt = (cols_info.cols[0].x1_pt + cols_info.cols[1].x0_pt) * 0.5;
    assert_eq!(
        col_ruler.hit_test_horizontal_handle(gap_center_pt, 11.0, 1.0),
        Some(super::RulerDragHandle::ColumnBoundary { col_index: 0 })
    );
    let col_cmd = col_ruler
        .column_command_for_drag(0, gap_center_pt - 36.0)
        .expect("column command");
    assert_eq!(col_cmd["count"].as_u64(), Some(2));
    assert_eq!(col_cmd["separator"].as_bool(), Some(true));
    state
        .session
        .execute_command(CommandRequest::new(
            CommandId::new("section.columns").unwrap(),
            col_cmd,
        ))
        .unwrap();
    let updated_layout = state.session.ensure_layout().unwrap().clone();
    let updated_ruler = RulerState::from_state(state, &updated_layout).unwrap();
    let updated_cols = updated_ruler.columns.as_ref().unwrap();
    assert!(
        (updated_cols.cols[0].x1_pt - updated_cols.cols[0].x0_pt)
            < (updated_cols.cols[1].x1_pt - updated_cols.cols[1].x0_pt)
    );
}

fn verify_ruler_table_and_tabs_drag(state: &mut DocumentWindowState) {
    state
        .session
        .execute_command(CommandRequest::new(
            CommandId::new("section.columns").unwrap(),
            json!({ "count": 1, "equalWidth": true }),
        ))
        .unwrap();
    state
        .session
        .execute_command(CommandRequest::new(
            CommandId::new("table.insert").unwrap(),
            json!({ "rows": 2, "cols": 2 }),
        ))
        .unwrap();
    let tbl_layout = state.session.ensure_layout().unwrap().clone();
    let tbl_ruler = RulerState::from_state(state, &tbl_layout).unwrap();
    let tbl_cols = tbl_ruler
        .table_columns
        .as_ref()
        .expect("table columns extracted when caret inside table");
    assert_eq!(tbl_cols.col_widths_pt.len(), 2);
    assert_eq!(tbl_ruler.table_rows.len(), 2);
    let tbl_div_x = tbl_cols.left_pt + tbl_cols.col_widths_pt[0];
    assert_eq!(
        tbl_ruler.hit_test_horizontal_handle(tbl_div_x, 11.0, 1.0),
        Some(super::RulerDragHandle::TableColumnBoundary {
            table_id: tbl_cols.table_id,
            col_index: 0,
        })
    );
    let row0 = tbl_ruler.table_rows[0];
    assert_eq!(
        tbl_ruler.hit_test_vertical_handle(row0.bottom_pt, 1.0),
        Some(super::RulerDragHandle::TableRowBoundary {
            row_id: row0.row_id,
        })
    );
    let row_cmd = tbl_ruler
        .table_row_command_for_drag(row0.row_id, row0.top_pt + 4.0)
        .expect("row height command clamps >= 12 pt");
    assert_eq!(row_cmd["heightTwips"].as_i64(), Some(240));
    assert_eq!(row_cmd["rule"].as_str(), Some("exact"));
    let row_cmd_48 = tbl_ruler
        .table_row_command_for_drag(row0.row_id, row0.top_pt + 48.0)
        .unwrap();
    state
        .session
        .execute_command(CommandRequest::new(
            CommandId::new("table.rowHeight").unwrap(),
            row_cmd_48,
        ))
        .unwrap();
    let col_w_cmd = tbl_ruler
        .table_column_command_for_drag(tbl_cols.table_id, 0, tbl_div_x - 36.0)
        .unwrap();
    state
        .session
        .execute_command(CommandRequest::new(
            CommandId::new("table.columnWidths").unwrap(),
            col_w_cmd,
        ))
        .unwrap();

    state
        .session
        .execute_command(CommandRequest::new(
            CommandId::new("paragraph.tabs").unwrap(),
            json!({
                "stops": [{ "positionTwips": 1440, "alignment": "decimal", "leader": "dot" }]
            }),
        ))
        .unwrap();
    let tab_layout = state.session.ensure_layout().unwrap().clone();
    let tab_ruler = RulerState::from_state(state, &tab_layout).unwrap();
    let tab_x = tab_ruler.left_margin_pt + 72.0;
    assert_eq!(
        tab_ruler.hit_test_horizontal_handle(tab_x, 16.0, 1.0),
        Some(super::RulerDragHandle::TabStop { index: 0 })
    );
    let snapped_x = tab_ruler.snap_pointer_x_for_handle(
        super::RulerDragHandle::TabStop { index: 0 },
        tab_ruler.left_margin_pt + 100.0,
        18.0,
        true,
        false,
    );
    assert!((snapped_x - (tab_ruler.left_margin_pt + 108.0)).abs() < 1e-6);
    let moved_tab_cmd = tab_ruler
        .tab_command_for_drag(0, snapped_x, false)
        .expect("tab move command");
    let moved_stops = moved_tab_cmd["stops"].as_array().unwrap();
    assert_eq!(moved_stops.len(), 1);
    assert_eq!(moved_stops[0]["positionTwips"].as_i64(), Some(2160));
    assert_eq!(moved_stops[0]["alignment"].as_str(), Some("decimal"));
    assert_eq!(moved_stops[0]["leader"].as_str(), Some("dot"));
}

fn build_canvas_test_session_xml(body_inner: &str, settings_inner: &str) -> EditorSession {
    let ct = format!(
        r#"<Types xmlns="{}"><Default Extension="rels" ContentType="{}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{}"/><Override PartName="/word/styles.xml" ContentType="{}"/><Override PartName="/word/settings.xml" ContentType="{}"/></Types>"#,
        rocx_store::OPC_CONTENT_TYPES_NS,
        rocx_store::CONTENT_TYPE_RELS,
        rocx_store::CONTENT_TYPE_DOCUMENT_MAIN,
        rocx_store::CONTENT_TYPE_STYLES,
        rocx_store::CONTENT_TYPE_SETTINGS,
    );
    let root_rels = format!(
        r#"<Relationships xmlns="{}"><Relationship Id="rId1" Type="{}" Target="word/document.xml"/></Relationships>"#,
        rocx_store::OPC_RELS_NS,
        rocx_store::REL_TYPE_OFFICE_DOCUMENT,
    );
    let doc_rels = format!(
        r#"<Relationships xmlns="{}"><Relationship Id="rId1" Type="{}" Target="styles.xml"/><Relationship Id="rId2" Type="{}" Target="settings.xml"/></Relationships>"#,
        rocx_store::OPC_RELS_NS,
        rocx_store::REL_TYPE_STYLES,
        rocx_store::REL_TYPE_SETTINGS,
    );
    let doc_xml = format!(
        r#"<w:document xmlns:w="{}"><w:body>{body_inner}</w:body></w:document>"#,
        rocx_store::WML_NS,
    );
    let styles = format!(r#"<w:styles xmlns:w="{}"/>"#, rocx_store::WML_NS);
    let settings = format!(
        r#"<w:settings xmlns:w="{}">{settings_inner}</w:settings>"#,
        rocx_store::WML_NS,
    );
    let bytes = rocx_store::write_zip_deterministic(&[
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
    .unwrap();
    let (pkg, _) =
        rocx_store::OoxmlPackage::from_bytes(&bytes, &rocx_contracts::ResourceLimits::DEFAULT)
            .unwrap();
    EditorSession::from_package(pkg, None, SessionConfig::default()).unwrap()
}

fn assert_alt_shift_f9_route(
    modifiers: gpui_kit::Modifiers,
    key: &str,
    expected_route: super::CanvasShortcutRoute,
) -> CommandRequest {
    let ks = gpui_kit::Keystroke {
        modifiers,
        key: key.to_owned(),
        key_char: None,
    };
    let super::CanvasKeyDownHandling::Handle(dispatch) =
        super::classify_canvas_keydown(&ks, rocx_commands::KeyPlatform::Windows, false)
    else {
        panic!("expected shortcut dispatch for `{key}`");
    };
    assert!(!crate::keymap_bridge::is_allowed_read_only_dispatch(
        &dispatch
    ));
    let crate::keymap_bridge::KeyDispatch::Shortcut(req) = dispatch else {
        panic!("expected Shortcut for `{key}`");
    };
    assert_eq!(super::classify_canvas_shortcut_route(&req), expected_route);
    req
}

struct FailingClipboard {
    kind: u8,
}

impl crate::native_io::OsClipboardBackend for FailingClipboard {
    fn read_payload(
        &mut self,
    ) -> Result<rocx_commands::ClipboardPayload, crate::native_io::NativeIoError> {
        match self.kind {
            0 => Err(crate::native_io::NativeIoError::PayloadTooLarge(
                "too big".to_owned(),
            )),
            1 => Err(crate::native_io::NativeIoError::InvalidImage(
                "corrupt png".to_owned(),
            )),
            _ => Err(crate::native_io::NativeIoError::ClipboardUnavailable(
                "no display".to_owned(),
            )),
        }
    }

    fn write_payload(
        &mut self,
        _payload: &rocx_commands::ClipboardPayload,
    ) -> Result<(), crate::native_io::NativeIoError> {
        Ok(())
    }
}

fn build_n_page_letter_layout(page_count: usize) -> rocx_layout::DocumentLayout {
    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    for idx in 1..page_count {
        session
            .execute_command(CommandRequest::new(
                CommandId::new("edit.insertText").unwrap(),
                json!({ "text": format!("Page {idx}") }),
            ))
            .unwrap();
        session
            .execute_command(CommandRequest::new(
                CommandId::new("edit.insertPageBreak").unwrap(),
                json!({}),
            ))
            .unwrap();
    }
    session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.insertText").unwrap(),
            json!({ "text": format!("Page {page_count}") }),
        ))
        .unwrap();
    session.ensure_layout().unwrap().clone()
}

fn select_first_paragraph_span(
    session: &mut EditorSession,
    main_id: &rocx_contracts::PartId,
    pid: NodeId,
    start: u32,
    end: u32,
) {
    let sel = rocx_commands::DocumentSelection::new(
        rocx_store::StoryScope::Body,
        CaretPosition {
            part_id: main_id.clone(),
            paragraph_id: pid,
            utf16_offset: start,
        },
        CaretPosition {
            part_id: main_id.clone(),
            paragraph_id: pid,
            utf16_offset: end,
        },
    )
    .unwrap();
    session.set_selection(sel).unwrap();
}

fn first_paragraph_text(session: &EditorSession, pid: NodeId) -> String {
    let part = session.package().main_part();
    let elem = rocx_store::ops::find_element_in_part(part, pid).unwrap();
    session.project_paragraph_text(elem)
}

fn run_text_move_drag_step(
    session: &mut EditorSession,
    geom: &super::DocumentViewportGeometry,
    start_page_pt: (f64, f64),
    start_win_pt: (f64, f64),
    end_win_pt: (f64, f64),
    copy_mode: bool,
) -> super::TextMoveOutcome {
    let mut drag = super::try_arm_text_move_drag(session, 0, start_page_pt, start_win_pt, false)
        .expect("arm text drag");
    super::update_text_move_drag(&mut drag, session, geom, (0.0, 0.0), end_win_pt, copy_mode);
    assert!(drag.activated);
    assert_eq!(drag.copy_mode, copy_mode);
    super::finish_text_move_drag(drag, session, geom, (0.0, 0.0), Some(end_win_pt), copy_mode)
        .unwrap()
}

fn assert_text_move_blocked_in_read_only(
    session: &mut EditorSession,
    main_id: &rocx_contracts::PartId,
    pid: NodeId,
    inside_pt: (f64, f64),
    inside_win: (f64, f64),
) {
    for mode in [
        rocx_contracts::DocumentViewMode::ReadMode,
        rocx_contracts::DocumentViewMode::PrintPreview,
    ] {
        session.set_view_mode(mode);
        select_first_paragraph_span(session, main_id, pid, 0, 6);
        assert!(super::try_arm_text_move_drag(session, 0, inside_pt, inside_win, false).is_none());
    }
    session.set_view_mode(rocx_contracts::DocumentViewMode::PrintLayout);
    session
        .execute_command(CommandRequest::new(
            CommandId::new("review.setDocumentProtection").unwrap(),
            json!({ "edit": "readOnly", "enforced": true }),
        ))
        .unwrap();
    select_first_paragraph_span(session, main_id, pid, 0, 6);
    assert!(super::try_arm_text_move_drag(session, 0, inside_pt, inside_win, false).is_none());
}

fn create_drop_test_fixtures(
    read_dir: &std::path::Path,
    outside_dir: &std::path::Path,
) -> (Vec<std::path::PathBuf>, bool) {
    let png_bytes: &[u8] = &[
        0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44,
        0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x04, 0x00, 0x00, 0x00, 0xB5,
        0x1C, 0x0C, 0x02, 0x00, 0x00, 0x00, 0x0B, 0x49, 0x44, 0x41, 0x54, 0x78, 0xDA, 0x63, 0x64,
        0x60, 0x00, 0x00, 0x00, 0x06, 0x00, 0x02, 0x30, 0x81, 0xD0, 0x2F, 0x00, 0x00, 0x00, 0x00,
        0x49, 0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
    ];
    let sub_dir = read_dir.join("folder");
    std::fs::create_dir_all(&sub_dir).unwrap();
    let png_path = read_dir.join("pic.png");
    let svg_path = read_dir.join("icon.svg");
    let tiff_path = read_dir.join("scan.TIFF");
    let docx_path = read_dir.join("doc.docx");
    let md_path = read_dir.join("notes.md");
    let odt_path = read_dir.join("report.odt");
    let pdf_path = read_dir.join("paper.pdf");
    let bad_ext_path = read_dir.join("unknown.xyz");
    let huge_path = read_dir.join("huge.png");
    let outside_doc = outside_dir.join("secret.docx");

    std::fs::write(&png_path, png_bytes).unwrap();
    std::fs::write(
        &svg_path,
        br#"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16"/>"#,
    )
    .unwrap();
    std::fs::write(&tiff_path, b"II*\x00").unwrap();
    std::fs::write(
        &docx_path,
        rocx_store::OoxmlPackage::new_blank().to_bytes().unwrap(),
    )
    .unwrap();
    std::fs::write(&md_path, b"# Title\n").unwrap();
    std::fs::write(&odt_path, b"odt-stub").unwrap();
    std::fs::write(&pdf_path, b"%PDF-1.4\n").unwrap();
    std::fs::write(&bad_ext_path, b"not-supported").unwrap();
    let huge_file = std::fs::File::create(&huge_path).unwrap();
    huge_file
        .set_len(super::MAX_EXTERNAL_DROP_FILE_BYTES + 1)
        .unwrap();
    drop(huge_file);
    std::fs::write(&outside_doc, b"outside").unwrap();

    let mut inputs = vec![
        png_path.clone(),
        svg_path,
        tiff_path,
        docx_path,
        md_path,
        odt_path,
        pdf_path,
        bad_ext_path,
        sub_dir,
        huge_path,
        outside_doc,
    ];
    let symlink_path = read_dir.join("link.png");
    #[cfg(unix)]
    let symlink_created = std::os::unix::fs::symlink(&png_path, &symlink_path).is_ok();
    #[cfg(windows)]
    let symlink_created = std::os::windows::fs::symlink_file(&png_path, &symlink_path).is_ok();
    if symlink_created {
        inputs.push(symlink_path);
    }
    (inputs, symlink_created)
}

fn assert_drop_execution_paths(
    root: &std::path::Path,
    read_dir: &std::path::Path,
    outside_dir: &std::path::Path,
    sandbox: rocx_commands::PathSandbox,
) {
    let profile = ProfilePaths::from_root(root.join("profile"));
    let settings = profile.ensure_initialized().unwrap();
    let mut session = EditorSession::new_blank(SessionConfig {
        sandbox,
        ..SessionConfig::default()
    })
    .unwrap();
    session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.insertText").unwrap(),
            json!({ "text": "Keep me intact" }),
        ))
        .unwrap();
    let mut state = DocumentWindowState::from_startup(
        session,
        profile,
        settings,
        rocx_store::TemplateUpdateOutcome::NoAttachedTemplate,
        true,
    );
    let rev_before = state.session.snapshot().revision;
    let rej_outcome = crate::ui::execute_dropped_paths_on_state(
        &mut state,
        &[
            read_dir.join("unknown.xyz"),
            outside_dir.join("secret.docx"),
        ],
        None,
    );
    assert_eq!(rej_outcome, crate::ui::DroppedPathsExecOutcome::NoOp);
    assert_eq!(state.session.snapshot().revision, rev_before);
    assert!(state.chrome.last_status_banner.is_some());

    let png_path = read_dir.join("pic.png");
    for blocked_mode in [
        rocx_contracts::DocumentViewMode::ReadMode,
        rocx_contracts::DocumentViewMode::PrintPreview,
        rocx_contracts::DocumentViewMode::Outline,
    ] {
        state.session.set_view_mode(blocked_mode);
        let ro_outcome = crate::ui::execute_dropped_paths_on_state(
            &mut state,
            std::slice::from_ref(&png_path),
            None,
        );
        assert_eq!(ro_outcome, crate::ui::DroppedPathsExecOutcome::NoOp);
        assert_eq!(state.session.snapshot().revision, rev_before);
        assert!(state.chrome.last_status_banner.is_some());
    }

    state
        .session
        .set_view_mode(rocx_contracts::DocumentViewMode::PrintLayout);
    let lay_drop = state.session.ensure_layout().unwrap().clone();
    let drop_caret = state.session.selection().caret_rect(&lay_drop).unwrap();
    let drop_hit = Some((
        drop_caret.page_index,
        (
            drop_caret.x_pt,
            drop_caret.top_pt + drop_caret.height_pt * 0.5,
        ),
    ));
    let img_outcome = crate::ui::execute_dropped_paths_on_state(
        &mut state,
        &[png_path, read_dir.join("icon.svg")],
        drop_hit,
    );
    assert_eq!(
        img_outcome,
        crate::ui::DroppedPathsExecOutcome::InsertedImages
    );
    assert!(state.session.snapshot().revision > rev_before);
    assert!(state.chrome.last_status_banner.is_none());

    state.chrome.last_status_banner = Some("stale pre-drop notice".to_owned());
    let doc_only = crate::ui::execute_dropped_paths_on_state(
        &mut state,
        std::slice::from_ref(&read_dir.join("doc.docx")),
        None,
    );
    assert!(matches!(
        doc_only,
        crate::ui::DroppedPathsExecOutcome::OpenDocument {
            rejected_banner: None,
            ..
        }
    ));
    assert!(state.chrome.last_status_banner.is_none());

    let doc_mixed = crate::ui::execute_dropped_paths_on_state(
        &mut state,
        &[read_dir.join("doc.docx"), read_dir.join("unknown.xyz")],
        None,
    );
    assert!(matches!(
        doc_mixed,
        crate::ui::DroppedPathsExecOutcome::OpenDocument {
            rejected_banner: Some(_),
            ..
        }
    ));
    assert!(state.is_dirty());

    // Blocked / failed image drop preserves existing non-collapsed selection rather than moving caret.
    let pid = state.session.store().body().index().paragraphs()[0];
    let main_id = state.session.package().main_part_id().clone();
    select_first_paragraph_span(&mut state.session, &main_id, pid, 0, 4);
    let before_sel = state.session.selection().clone();
    let limited_sandbox = state.session.sandbox().clone();
    let mut tc_state = state;
    tc_state
        .session
        .execute_command(CommandRequest::new(
            CommandId::new("review.toggleTrackChanges").unwrap(),
            json!({ "enabled": true }),
        ))
        .unwrap();
    let tc_outcome = crate::ui::execute_dropped_paths_on_state(
        &mut tc_state,
        std::slice::from_ref(&read_dir.join("pic.png")),
        drop_hit,
    );
    assert_eq!(tc_outcome, crate::ui::DroppedPathsExecOutcome::NoOp);
    assert_eq!(tc_state.session.selection(), &before_sel);
    assert!(tc_state.chrome.last_status_banner.is_some());

    let limited_profile = ProfilePaths::from_root(root.join("limited-profile"));
    let limited_settings = limited_profile.ensure_initialized().unwrap();
    let mut limited_session = EditorSession::new_blank(SessionConfig {
        sandbox: limited_sandbox,
        resource_limits: rocx_contracts::ResourceLimits {
            max_part_bytes: 4096,
            ..rocx_contracts::ResourceLimits::DEFAULT
        },
        ..SessionConfig::default()
    })
    .unwrap();
    limited_session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.insertText").unwrap(),
            json!({ "text": "Keep selection intact" }),
        ))
        .unwrap();
    let lim_pid = limited_session.store().body().index().paragraphs()[0];
    let lim_main = limited_session.package().main_part_id().clone();
    select_first_paragraph_span(&mut limited_session, &lim_main, lim_pid, 0, 4);
    let lim_before_sel = limited_session.selection().clone();
    let mut limited_state = DocumentWindowState::from_startup(
        limited_session,
        limited_profile,
        limited_settings,
        rocx_store::TemplateUpdateOutcome::NoAttachedTemplate,
        true,
    );
    let oversized_png = read_dir.join("oversized.png");
    std::fs::write(&oversized_png, vec![0u8; 5000]).unwrap();
    let oversized_outcome = crate::ui::execute_dropped_paths_on_state(
        &mut limited_state,
        std::slice::from_ref(&oversized_png),
        drop_hit,
    );
    assert_eq!(oversized_outcome, crate::ui::DroppedPathsExecOutcome::NoOp);
    assert_eq!(limited_state.session.selection(), &lim_before_sel);
    assert!(limited_state.chrome.last_status_banner.is_some());
}

fn build_forms_protected_test_session() -> EditorSession {
    let wml_ns = rocx_store::WML_NS;
    let opc_ns = rocx_store::OPC_RELS_NS;
    let doc_rel = rocx_store::REL_TYPE_OFFICE_DOCUMENT;
    let set_rel = rocx_store::REL_TYPE_SETTINGS;
    let sty_rel = rocx_store::REL_TYPE_STYLES;
    let doc_xml = format!(
        r#"<w:document xmlns:w="{wml_ns}"><w:body>
                <w:p><w:pPr><w:sectPr><w:formProt w:val="0"/></w:sectPr></w:pPr><w:r><w:t>Open</w:t></w:r></w:p>
                <w:p><w:pPr><w:sectPr/></w:pPr><w:r><w:t>LockedForm</w:t></w:r></w:p>
                <w:p><w:r><w:t>TailOpen</w:t></w:r></w:p>
                <w:sectPr><w:formProt w:val="0"/></w:sectPr>
            </w:body></w:document>"#
    );
    let settings_xml = format!(
        r#"<w:settings xmlns:w="{wml_ns}"><w:documentProtection w:edit="forms" w:enforcement="1"/></w:settings>"#
    );
    let ct_xml = r#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/><Override PartName="/word/styles.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.styles+xml"/><Override PartName="/word/settings.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.settings+xml"/></Types>"#;
    let root_rels = format!(
        r#"<Relationships xmlns="{opc_ns}"><Relationship Id="rId1" Type="{doc_rel}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<Relationships xmlns="{opc_ns}"><Relationship Id="r1" Type="{sty_rel}" Target="styles.xml"/><Relationship Id="r2" Type="{set_rel}" Target="settings.xml"/></Relationships>"#
    );
    let forms_zip = rocx_store::write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct_xml.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), doc_xml.as_bytes()),
        (
            "word/styles.xml".to_owned(),
            format!(r#"<w:styles xmlns:w="{wml_ns}"/>"#).as_bytes(),
        ),
        ("word/settings.xml".to_owned(), settings_xml.as_bytes()),
    ])
    .unwrap();
    let pkg =
        rocx_store::OoxmlPackage::from_bytes(&forms_zip, &rocx_contracts::ResourceLimits::DEFAULT)
            .unwrap()
            .0;
    EditorSession::from_package(pkg, None, SessionConfig::default()).unwrap()
}

fn build_commented_test_session(
    body_inner: &str,
    settings_inner: &str,
    comments_inner: &str,
    author: &str,
) -> EditorSession {
    let ct = format!(
        r#"<Types xmlns="{}"><Default Extension="rels" ContentType="{}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{}"/><Override PartName="/word/styles.xml" ContentType="{}"/><Override PartName="/word/settings.xml" ContentType="{}"/><Override PartName="/word/comments.xml" ContentType="{}"/></Types>"#,
        rocx_store::OPC_CONTENT_TYPES_NS,
        rocx_store::CONTENT_TYPE_RELS,
        rocx_store::CONTENT_TYPE_DOCUMENT_MAIN,
        rocx_store::CONTENT_TYPE_STYLES,
        rocx_store::CONTENT_TYPE_SETTINGS,
        rocx_store::CONTENT_TYPE_COMMENTS,
    );
    let root_rels = format!(
        r#"<Relationships xmlns="{}"><Relationship Id="rId1" Type="{}" Target="word/document.xml"/></Relationships>"#,
        rocx_store::OPC_RELS_NS,
        rocx_store::REL_TYPE_OFFICE_DOCUMENT,
    );
    let doc_rels = format!(
        r#"<Relationships xmlns="{}"><Relationship Id="rId1" Type="{}" Target="styles.xml"/><Relationship Id="rId2" Type="{}" Target="settings.xml"/><Relationship Id="rId3" Type="{}" Target="comments.xml"/></Relationships>"#,
        rocx_store::OPC_RELS_NS,
        rocx_store::REL_TYPE_STYLES,
        rocx_store::REL_TYPE_SETTINGS,
        rocx_store::REL_TYPE_COMMENTS,
    );
    let doc_xml = format!(
        r#"<w:document xmlns:w="{}"><w:body>{body_inner}</w:body></w:document>"#,
        rocx_store::WML_NS,
    );
    let styles = format!(r#"<w:styles xmlns:w="{}"/>"#, rocx_store::WML_NS);
    let settings = format!(
        r#"<w:settings xmlns:w="{}">{settings_inner}</w:settings>"#,
        rocx_store::WML_NS,
    );
    let comments = format!(
        r#"<w:comments xmlns:w="{}">{comments_inner}</w:comments>"#,
        rocx_store::WML_NS,
    );
    let bytes = rocx_store::write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), doc_xml.as_bytes()),
        ("word/styles.xml".to_owned(), styles.as_bytes()),
        ("word/settings.xml".to_owned(), settings.as_bytes()),
        ("word/comments.xml".to_owned(), comments.as_bytes()),
    ])
    .unwrap();
    let (pkg, _) =
        rocx_store::OoxmlPackage::from_bytes(&bytes, &rocx_contracts::ResourceLimits::DEFAULT)
            .unwrap();
    EditorSession::from_package(
        pkg,
        None,
        SessionConfig {
            author: rocx_contracts::AuthorIdentity::new(author, None).unwrap(),
            markup_mode: rocx_contracts::MarkupViewMode::SimpleMarkup,
            ..SessionConfig::default()
        },
    )
    .unwrap()
}

fn snapshot_at_para_offset(
    session: &mut EditorSession,
    para_idx: usize,
    utf16_offset: u32,
) -> super::CanvasContextMenuSnapshot {
    let part_id = session.package().main_part_id().clone();
    let para_id = session.store().body().index().paragraphs()[para_idx];
    session
        .set_selection(rocx_commands::DocumentSelection::collapsed(
            rocx_store::StoryScope::Body,
            rocx_layout::CaretPosition {
                part_id,
                paragraph_id: para_id,
                utf16_offset,
            },
        ))
        .unwrap();
    super::build_context_menu_snapshot(session)
}

fn assert_comment_snap(
    snap: &super::CanvasContextMenuSnapshot,
    expected_id: Option<&str>,
    is_own: bool,
    can_edit: bool,
    can_remove: bool,
) {
    assert_eq!(snap.active_comment_id.as_deref(), expected_id);
    assert_eq!(snap.active_comment_is_current_user, is_own);
    assert_eq!(snap.can_edit_comment, can_edit);
    assert_eq!(snap.can_remove_comment, can_remove);
}

mod click_header_switches;
mod crop_other_edges;
mod drawing_context_menu;
mod inspector_callout;
mod page_navigation_key;
mod point_window_coordinate;
mod resize_constrain_modifier;
mod split_view_document;
