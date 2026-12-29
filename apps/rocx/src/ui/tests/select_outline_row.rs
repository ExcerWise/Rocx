use super::*;

#[test]
fn select_outline_row_selects_table_first_paragraph_and_enables_move() {
    use rocx_commands::{EditorSession, SessionConfig, execute_slot};

    use crate::ui::outline_view::{
        OutlineViewState, build_outline_rows_localized, resolve_selected_outline_row_id,
    };

    let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
    session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.insertText").expect("cmd"),
            serde_json::json!({ "text": "Intro paragraph" }),
        ))
        .expect("insert text");
    session
        .execute_command(CommandRequest::new(
            CommandId::new("table.insert").expect("cmd"),
            serde_json::json!({ "rows": 2, "cols": 2 }),
        ))
        .expect("insert table");
    // Move caret back to first body paragraph so table is NOT initially selected.
    let body = session
        .package()
        .main_part()
        .root
        .children
        .iter()
        .find_map(|n| n.as_element().filter(|e| e.is_wml("body")))
        .expect("body");
    let first_para_id = body
        .children
        .iter()
        .find_map(|n| {
            n.as_element()
                .filter(|e| e.kind == rocx_store::NodeKind::Paragraph)
        })
        .expect("first para")
        .id;
    assert!(super::super::select_outline_row_in_session(
        &mut session,
        first_para_id
    ));
    assert!(!super::super::select_outline_row_in_session(
        &mut session,
        rocx_contracts::NodeId(999_999)
    ));

    let rows = build_outline_rows_localized(
        session.package(),
        &OutlineViewState::default(),
        session.locale(),
    );
    let tbl_row = rows.iter().find(|r| r.is_table).expect("table outline row");
    let tbl_id = tbl_row.node_id;

    // Selecting the <w:tbl> outline row must select its first cell paragraph and project back to tbl_id.
    assert!(
        super::super::select_outline_row_in_session(&mut session, tbl_id),
        "select_outline_row_in_session must accept NodeKind::Table"
    );
    assert_ne!(
        session.ordered_selection().start.paragraph_id,
        first_para_id
    );
    assert_eq!(
        resolve_selected_outline_row_id(&session, &rows),
        Some(tbl_id)
    );

    // Consecutive outline.moveUp and outline.moveDown must move <w:tbl> and keep tbl_id selected.
    let move_res = execute_slot(&mut session, "outline.moveUp", None).expect("moveUp table");
    assert!(move_res.changed);
    let rows_after = build_outline_rows_localized(
        session.package(),
        &OutlineViewState::default(),
        session.locale(),
    );
    assert!(rows_after[0].is_table);
    assert_eq!(rows_after[0].node_id, tbl_id);
    assert_eq!(
        resolve_selected_outline_row_id(&session, &rows_after),
        Some(tbl_id)
    );

    let down_res = execute_slot(&mut session, "outline.moveDown", None).expect("moveDown table");
    assert!(down_res.changed);
    let rows_restored = build_outline_rows_localized(
        session.package(),
        &OutlineViewState::default(),
        session.locale(),
    );
    assert!(rows_restored[1].is_table);
    assert_eq!(rows_restored[1].node_id, tbl_id);
    assert_eq!(
        resolve_selected_outline_row_id(&session, &rows_restored),
        Some(tbl_id)
    );
}

#[test]
fn ui_theme_preference_resolves_light_dark_and_contrast_dark_tokens() {
    use gpui_kit::component::Theme;
    use rocx_contracts::DocumentViewMode;

    use super::super::canvas_paint_options_for_package;
    use crate::ui::print_preview::print_preview_paint_options;
    use crate::ui::theme::{DocumentSurfaceTokens, euro_office_theme_palette};

    let (light, dark, contrast_dark) = euro_office_theme_palette();
    assert_eq!(light.name.as_ref(), "Euro-Office Light");
    assert_eq!(dark.name.as_ref(), "Euro-Office Dark");
    assert_eq!(contrast_dark.name.as_ref(), "Euro-Office Contrast Dark");
    assert!(!light.mode.is_dark());
    assert!(dark.mode.is_dark());
    assert!(contrast_dark.mode.is_dark());

    let mut hc_theme = Theme::default();
    hc_theme.apply_config(&contrast_dark);
    let mut soft_dark_theme = Theme::default();
    soft_dark_theme.apply_config(&dark);
    assert!(hc_theme.background.l < soft_dark_theme.background.l);
    assert!(hc_theme.foreground.l > soft_dark_theme.foreground.l);

    let light_surface = DocumentSurfaceTokens::for_surface(false, false);
    assert!(light_surface.paper_bg.l > 0.99);
    let dark_chrome_white_paper = DocumentSurfaceTokens::for_surface(true, false);
    assert!(dark_chrome_white_paper.paper_bg.l > 0.99);

    let dark_canvas_surface = DocumentSurfaceTokens::for_surface(true, true);
    let rgb_paper = dark_canvas_surface.paper_bg.to_rgb();
    assert!((rgb_paper.r - f32::from(0x1E_u8) / 255.0).abs() < 0.02);
    assert!((rgb_paper.g - f32::from(0x1E_u8) / 255.0).abs() < 0.02);
    assert!((rgb_paper.b - f32::from(0x1E_u8) / 255.0).abs() < 0.02);
    assert!(dark_canvas_surface.caret.l > 0.85);

    let mut state = DocumentWindowState::from_startup(
        EditorSession::new_blank(SessionConfig::default()).unwrap(),
        ProfilePaths::from_root(std::env::temp_dir().join("rocx-ui-theme-dark-canvas")),
        DesktopSettings::default(),
        TemplateUpdateOutcome::NoAttachedTemplate,
        false,
    );
    state.session.set_dark_canvas(true);
    state.sync_chrome_from_session();

    let canvas_opts = canvas_paint_options_for_package(&state, state.session.package());
    assert!(canvas_opts.dark_canvas);

    rocx_commands::execute_slot(&mut state.session, "view.printPreview", None).unwrap();
    assert_eq!(state.session.view_mode(), DocumentViewMode::PrintPreview);
    let preview_opts = canvas_paint_options_for_package(&state, state.session.package());
    assert!(!preview_opts.dark_canvas);
    assert!(!print_preview_paint_options(Rgba8::WHITE).dark_canvas);
}

#[test]
fn canvas_paint_options_forward_visual_aids_and_isolate_print_preview() {
    use rocx_contracts::{DocumentViewMode, GridConfig};
    use rocx_paint_ir::{Rgba8, VisualAidPaintConfig};
    use rocx_store::TemplateUpdateOutcome;

    use crate::profile::{DesktopSettings, ProfilePaths};
    use crate::state::DocumentWindowState;
    use crate::ui::canvas_paint_options_for_package;
    use crate::ui::print_preview::print_preview_paint_options;

    let mut state = DocumentWindowState::from_startup(
        EditorSession::new_blank(SessionConfig::default()).unwrap(),
        ProfilePaths::from_root(std::env::temp_dir().join("rocx-ui-visual-aids-isolation")),
        DesktopSettings::default(),
        TemplateUpdateOutcome::NoAttachedTemplate,
        false,
    );
    state.session.set_show_gridlines(true);
    state.session.set_show_baseline_grid(true);
    state.session.set_show_boundaries(true);
    state.session.set_show_style_spotlight(true);
    let _ = state
        .session
        .set_grid_config(GridConfig::new(24.0, 16.0).unwrap())
        .unwrap();
    state.sync_chrome_from_session();

    let canvas_opts = canvas_paint_options_for_package(&state, state.session.package());
    assert!(canvas_opts.visual_aids.show_gridlines);
    assert!(canvas_opts.visual_aids.show_baseline_grid);
    assert!(canvas_opts.visual_aids.show_text_boundaries);
    assert!(canvas_opts.visual_aids.show_table_boundaries);
    assert!(canvas_opts.visual_aids.show_break_labels);
    assert!(canvas_opts.visual_aids.show_style_spotlight);
    assert_eq!(canvas_opts.visual_aids.grid_spacing_pt, 24.0);
    assert_eq!(canvas_opts.visual_aids.baseline_step_pt, 16.0);

    rocx_commands::execute_slot(&mut state.session, "view.printPreview", None).unwrap();
    assert_eq!(state.session.view_mode(), DocumentViewMode::PrintPreview);
    let preview_opts = canvas_paint_options_for_package(&state, state.session.package());
    assert_eq!(preview_opts.visual_aids, VisualAidPaintConfig::default());
    assert_eq!(
        print_preview_paint_options(Rgba8::WHITE).visual_aids,
        VisualAidPaintConfig::default()
    );
}

#[test]
fn canvas_redaction_preview_injects_paint_options() {
    use rocx_contracts::CommandId;
    use rocx_paint_ir::{Rgba8, paint_document_layout};
    use rocx_store::TemplateUpdateOutcome;

    use crate::state::DocumentWindowState;
    use crate::ui::{apply_redaction_preview_to_paint_options, canvas_paint_options_for_package};

    let mut state = DocumentWindowState::from_startup(
        EditorSession::new_blank(SessionConfig::default()).unwrap(),
        ProfilePaths::from_root(std::env::temp_dir().join("rocx-ui-redact-preview")),
        DesktopSettings::default(),
        TemplateUpdateOutcome::NoAttachedTemplate,
        false,
    );
    state
        .session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.insertText").unwrap(),
            serde_json::json!({ "text": "Confidential salary $120,000" }),
        ))
        .unwrap();
    state
        .session
        .execute_command(CommandRequest::new(
            CommandId::new("redact.findAndMark").unwrap(),
            serde_json::json!({ "query": "$120,000", "style": "black" }),
        ))
        .unwrap();
    let layout = state.session.ensure_layout().unwrap().clone();
    let pkg = state.session.package().clone();

    state.chrome.show_redaction_preview = false;
    let mut opts_off = canvas_paint_options_for_package(&state, &pkg);
    apply_redaction_preview_to_paint_options(&mut opts_off, &state, &layout, &pkg);
    assert!(!opts_off.redaction_preview_mode);
    assert!(opts_off.redaction_rects.is_empty());

    state.chrome.show_redaction_preview = true;
    let mut opts_on = canvas_paint_options_for_package(&state, &pkg);
    apply_redaction_preview_to_paint_options(&mut opts_on, &state, &layout, &pkg);
    assert!(opts_on.redaction_preview_mode);
    assert_eq!(opts_on.redaction_rects.len(), 1);

    let base_pages = paint_document_layout(&layout, &pkg, state.session.fonts(), &opts_off)
        .expect("paint baseline");
    let redacted_pages = paint_document_layout(&layout, &pkg, state.session.fonts(), &opts_on)
        .expect("paint redacted preview");
    assert!(
        redacted_pages[0].commands.len() > base_pages[0].commands.len(),
        "redaction preview overlay should append reddish overlay display commands"
    );
    let _ = Rgba8::WHITE;

    // Style-redacted paragraphs must also paint in preview mode when manual marks are empty.
    state
        .session
        .execute_command(CommandRequest::new(
            CommandId::new("redact.clearMarks").unwrap(),
            serde_json::json!({}),
        ))
        .unwrap();
    state
        .session
        .execute_command(CommandRequest::new(
            CommandId::new("style.create").unwrap(),
            serde_json::json!({
                "styleId": "AutoSecret",
                "name": "Auto Secret",
                "kind": "paragraph",
                "basedOn": "Normal",
                "redact": true
            }),
        ))
        .unwrap();
    let p0 = state.session.store().body().index().paragraphs()[0];
    state
        .session
        .transact_story(
            rocx_store::StoryScope::Body,
            [rocx_store::TreeDocOp::SetParagraphProperties {
                paragraph_id: p0,
                properties: vec![rocx_store::OoxmlProperty::val("pStyle", "AutoSecret")],
                suppress_line_numbers: None,
                suppress_auto_hyphens: None,
            }],
            rocx_store::TransactionOptions::interactive(),
        )
        .unwrap();
    let style_layout = state.session.ensure_layout().unwrap().clone();
    let style_pkg = state.session.package().clone();
    let mut style_opts = canvas_paint_options_for_package(&state, &style_pkg);
    apply_redaction_preview_to_paint_options(&mut style_opts, &state, &style_layout, &style_pkg);
    assert!(state.session.redaction_marks().is_empty());
    assert!(style_opts.redaction_preview_mode);
    assert!(!style_opts.redaction_rects.is_empty());
}

#[test]
fn image_crop_mode_exits_on_escape_before_fullscreen_and_on_deselection_or_readonly() {
    use rocx_contracts::{CommandId, DocumentViewMode, NodeId};
    use rocx_store::TemplateUpdateOutcome;

    use crate::profile::{DesktopSettings, ProfilePaths};
    use crate::state::DocumentWindowState;

    let mut state = DocumentWindowState::from_startup(
        EditorSession::new_blank(SessionConfig::default()).unwrap(),
        ProfilePaths::from_root(std::env::temp_dir().join("rocx-ui-image-crop-mode")),
        DesktopSettings::default(),
        TemplateUpdateOutcome::NoAttachedTemplate,
        false,
    );
    let png_b64 = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNkYAAAAAYAAjCB0C8AAAAASUVORK5CYII=";
    let img = state
        .session
        .execute_command(CommandRequest::new(
            CommandId::new("image.insert").unwrap(),
            json!({
                "bytesBase64": png_b64,
                "contentType": "image/png",
                "widthEmu": 914_400,
                "heightEmu": 914_400,
            }),
        ))
        .unwrap();
    let did = NodeId(img.data["drawingId"].as_u64().unwrap());
    let mut sel = state.session.selection().clone();
    sel.set_selected_drawing(Some(did));
    state.session.set_selection(sel).unwrap();
    assert!(super::super::can_toggle_image_crop_mode(&state.session));

    // Escape exits image_crop_mode BEFORE Full-Screen and ReadMode.
    state.session.set_view_mode(DocumentViewMode::PrintLayout);
    state.session.set_full_screen(true);
    state.sync_chrome_from_session();
    state.chrome.image_crop_mode = true;
    let mut nav_tab = crate::ui::ribbon::NavigationTabKind::Headings;

    assert!(super::super::handle_workspace_escape_action(
        &mut state,
        &mut nav_tab
    ));
    assert!(!state.chrome.image_crop_mode);
    assert!(state.session.full_screen());

    assert!(super::super::handle_workspace_escape_action(
        &mut state,
        &mut nav_tab
    ));
    assert!(!state.session.full_screen());

    // Selection change or deselection clears image_crop_mode.
    state.chrome.image_crop_mode = true;
    super::super::reconcile_image_crop_mode(
        &mut state.chrome.image_crop_mode,
        Some(did),
        Some(NodeId(did.0 + 1)),
        &state.session,
    );
    assert!(!state.chrome.image_crop_mode);

    state.chrome.image_crop_mode = true;
    let mut cleared = state.session.selection().clone();
    cleared.set_selected_drawing(None);
    state.session.set_selection(cleared).unwrap();
    super::super::reconcile_image_crop_mode(
        &mut state.chrome.image_crop_mode,
        Some(did),
        None,
        &state.session,
    );
    assert!(!state.chrome.image_crop_mode);

    // ReadMode / PrintPreview / Outline / ReadOnly protection force-exit crop mode.
    let mut resel = state.session.selection().clone();
    resel.set_selected_drawing(Some(did));
    state.session.set_selection(resel).unwrap();
    for blocked in [
        DocumentViewMode::ReadMode,
        DocumentViewMode::PrintPreview,
        DocumentViewMode::Outline,
    ] {
        state.session.set_view_mode(blocked);
        assert!(
            super::super::should_exit_image_crop_mode(&state.session),
            "{blocked:?}"
        );
    }
    state.session.set_view_mode(DocumentViewMode::PrintLayout);
    assert!(!super::super::should_exit_image_crop_mode(&state.session));
    state
        .session
        .execute_command(CommandRequest::new(
            CommandId::new("review.setDocumentProtection").unwrap(),
            json!({ "edit": "readOnly", "enforced": true }),
        ))
        .unwrap();
    assert!(super::super::should_exit_image_crop_mode(&state.session));
}

#[test]
fn start_screen_escape_closes_settings_then_exits_to_canvas() {
    use crate::ui::start_screen::StartScreenCategory;

    let mut chrome = DesktopChromeState::from_settings(&DesktopSettings::default());
    chrome.start_screen.visible = true;
    chrome.start_screen.selected_category = StartScreenCategory::Settings;

    let (handled_settings, focus_settings) =
        super::super::handle_workspace_escape_state(&mut chrome);
    assert!(handled_settings);
    assert_eq!(
        focus_settings,
        Some(super::super::BackstageFocusTarget::WorkspaceRoot)
    );
    assert!(chrome.start_screen.visible);
    assert_eq!(
        chrome.start_screen.selected_category,
        StartScreenCategory::All
    );

    let (handled_exit, focus_exit) = super::super::handle_workspace_escape_state(&mut chrome);
    assert!(handled_exit);
    assert_eq!(focus_exit, Some(super::super::BackstageFocusTarget::Canvas));
    assert!(!chrome.start_screen.visible);
}

#[test]
fn start_screen_blocks_classic_f10_and_root_workspace_shortcuts() {
    use gpui_kit::{Keystroke, Modifiers};
    use rocx_commands::KeyPlatform;

    let mut chrome = DesktopChromeState::from_settings(&DesktopSettings::default());
    chrome.chrome_mode = rocx_commands::ChromeMode::ClassicMenus;
    chrome.backstage_open = false;
    chrome.active_dialog = ActiveDialog::None;
    chrome.start_screen.visible = false;

    let ctrl_shift = Modifiers {
        control: true,
        shift: true,
        ..Modifiers::default()
    };
    let ks_fullscreen = Keystroke {
        modifiers: ctrl_shift,
        key: "j".to_owned(),
        key_char: None,
    };
    let ks_print_preview = Keystroke {
        modifiers: ctrl_shift,
        key: "o".to_owned(),
        key_char: None,
    };

    assert!(super::super::should_activate_classic_f10(&chrome));
    assert_eq!(
        super::super::resolve_root_workspace_shortcut_slot(
            &chrome,
            &ks_fullscreen,
            KeyPlatform::Windows,
        ),
        Some("view.fullScreen")
    );
    assert_eq!(
        super::super::resolve_root_workspace_shortcut_slot(
            &chrome,
            &ks_print_preview,
            KeyPlatform::Windows,
        ),
        Some("view.printPreview")
    );

    chrome.start_screen.visible = true;
    assert!(!super::super::should_activate_classic_f10(&chrome));
    assert_eq!(
        super::super::resolve_root_workspace_shortcut_slot(
            &chrome,
            &ks_fullscreen,
            KeyPlatform::Windows,
        ),
        None
    );
    assert_eq!(
        super::super::resolve_root_workspace_shortcut_slot(
            &chrome,
            &ks_print_preview,
            KeyPlatform::Windows,
        ),
        None
    );
}

#[test]
fn start_screen_classic_menu_dismiss_focuses_workspace_root_not_canvas() {
    let mut chrome = DesktopChromeState::from_settings(&DesktopSettings::default());
    chrome.active_dialog = ActiveDialog::None;
    chrome.backstage_open = false;
    chrome.start_screen.visible = false;

    assert_eq!(
        super::super::classic_menu_dismiss_focus_target(&chrome, false, false),
        Some(super::super::BackstageFocusTarget::Canvas)
    );

    chrome.start_screen.visible = true;
    assert_eq!(
        super::super::classic_menu_dismiss_focus_target(&chrome, false, false),
        Some(super::super::BackstageFocusTarget::WorkspaceRoot)
    );
    assert_eq!(
        super::super::classic_menu_dismiss_focus_target(&chrome, false, true),
        None
    );
    assert_eq!(
        super::super::classic_menu_dismiss_focus_target(&chrome, true, false),
        None
    );
    chrome.active_dialog = ActiveDialog::About;
    assert_eq!(
        super::super::classic_menu_dismiss_focus_target(&chrome, false, false),
        None
    );
}

#[test]
fn ribbon_collapse_flyout_opens_toggles_and_dismisses_on_escape_and_ctrl_f1() {
    use gpui_kit::{Keystroke, Modifiers};
    use rocx_commands::KeyPlatform;

    let mut chrome = DesktopChromeState::from_settings(&DesktopSettings::default());
    chrome.start_screen.visible = false;
    chrome.ribbon_collapsed = true;
    let mut loaded = false;

    // Clicking a tab opens its transient flyout; clicking again toggles it closed.
    let _ = super::super::select_ribbon_tab_state(&mut chrome, "insert", &mut loaded);
    assert_eq!(chrome.active_ribbon_tab, "insert");
    assert_eq!(chrome.ribbon_flyout_tab, Some("insert"));

    let _ = super::super::select_ribbon_tab_state(&mut chrome, "insert", &mut loaded);
    assert_eq!(chrome.ribbon_flyout_tab, None);

    // Clicking another tab switches flyout, and Escape dismisses it to Canvas.
    let _ = super::super::select_ribbon_tab_state(&mut chrome, "layout", &mut loaded);
    assert_eq!(chrome.ribbon_flyout_tab, Some("layout"));
    let (handled, focus) = super::super::handle_workspace_escape_state(&mut chrome);
    assert!(handled);
    assert_eq!(focus, Some(super::super::BackstageFocusTarget::Canvas));
    assert_eq!(chrome.ribbon_flyout_tab, None);

    // Ctrl+F1 maps to view.ribbonCollapsed when Start Screen is closed, and is suppressed when open.
    let ctrl_f1 = Keystroke {
        modifiers: Modifiers {
            control: true,
            ..Modifiers::default()
        },
        key: "f1".to_owned(),
        key_char: None,
    };
    assert_eq!(
        super::super::resolve_root_workspace_shortcut_slot(&chrome, &ctrl_f1, KeyPlatform::Windows),
        Some("view.ribbonCollapsed")
    );
    chrome.start_screen.visible = true;
    assert_eq!(
        super::super::resolve_root_workspace_shortcut_slot(&chrome, &ctrl_f1, KeyPlatform::Windows),
        None
    );
}

#[test]
fn toggle_qat_slot_and_reset_persist_and_reject_unknown() {
    let root = std::env::temp_dir().join(format!("rocx-qat-toggle-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let profile = ProfilePaths::from_root(&root);
    let settings = profile.ensure_initialized().expect("init profile");
    let session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
    let mut state = DocumentWindowState::from_startup(
        session,
        profile.clone(),
        settings,
        TemplateUpdateOutcome::NoAttachedTemplate,
        false,
    );

    assert_eq!(state.chrome.qat_slots.len(), 5);
    assert!(!state.toggle_qat_slot("bogus.nonexistent"));
    assert!(state.toggle_qat_slot("text.bold"));
    assert!(state.chrome.qat_slots.iter().any(|s| s == "text.bold"));

    let reloaded = DesktopSettings::load(&profile.settings_path()).expect("reload");
    assert!(reloaded.qat_slots.iter().any(|s| s == "text.bold"));

    assert!(state.toggle_qat_slot("text.bold"));
    assert!(!state.chrome.qat_slots.iter().any(|s| s == "text.bold"));

    state.reset_qat_slots();
    assert_eq!(state.chrome.qat_slots, crate::profile::default_qat_slots());
    let reloaded_reset = DesktopSettings::load(&profile.settings_path()).expect("reload reset");
    assert_eq!(
        reloaded_reset.qat_slots,
        crate::profile::default_qat_slots()
    );

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn object_navigator_lists_all_categories_computes_heading_counts_and_jumps_accurately() {
    use rocx_contracts::ResourceLimits;
    use rocx_store::{
        CONTENT_TYPE_COMMENTS, CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_FOOTNOTES,
        CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS, CONTENT_TYPE_STYLES, OPC_CONTENT_TYPES_NS,
        OPC_RELS_NS, OoxmlPackage, REL_TYPE_COMMENTS, REL_TYPE_FOOTNOTES, REL_TYPE_HYPERLINK,
        REL_TYPE_IMAGE, REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_SETTINGS, REL_TYPE_STYLES, WML_NS,
        write_zip_deterministic,
    };

    use crate::ui::object_navigator::{
        NavigatorObjectKind, collect_object_navigator, jump_to_navigator_object,
    };

    let styles_xml = format!(
        r#"<w:styles xmlns:w="{WML_NS}">
              <w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style>
              <w:style w:type="paragraph" w:styleId="Heading1"><w:name w:val="heading 1"/><w:pPr><w:outlineLvl w:val="0"/></w:pPr></w:style>
              <w:style w:type="paragraph" w:styleId="Heading2"><w:name w:val="heading 2"/><w:pPr><w:outlineLvl w:val="1"/></w:pPr></w:style>
            </w:styles>"#
    );
    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships" xmlns:wp="http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:pic="http://schemas.openxmlformats.org/drawingml/2006/picture">
              <w:body>
                <w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:t>Intro</w:t></w:r></w:p>
                <w:p><w:r><w:t>Alpha beta gamma</w:t></w:r></w:p>
                <w:p><w:pPr><w:pStyle w:val="Heading2"/></w:pPr><w:r><w:t>Sub</w:t></w:r></w:p>
                <w:p><w:r><w:t>Delta epsilon</w:t></w:r></w:p>
                <w:p><w:bookmarkStart w:id="0" w:name="TargetMark"/><w:r><w:t>Marked text</w:t></w:r><w:bookmarkEnd w:id="0"/></w:p>
                <w:p><w:hyperlink r:id="rLink1"><w:r><w:t>Example Link</w:t></w:r></w:hyperlink></w:p>
                <w:p><w:r><w:drawing><wp:inline><wp:extent cx="914400" cy="914400"/><wp:docPr id="1" name="SamplePic" descr="Sample Alt"/><a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/picture"><pic:pic><pic:nvPicPr><pic:cNvPr id="1" name="SamplePic"/><pic:cNvPicPr/></pic:nvPicPr><pic:blipFill><a:blip r:embed="rImg1"/></pic:blipFill><pic:spPr/></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing></w:r></w:p>
                <w:tbl><w:tr><w:tc><w:p><w:r><w:t>Cell A</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>Cell B</w:t></w:r></w:p></w:tc></w:tr></w:tbl>
                <w:p><w:r><w:t>Note host</w:t></w:r><w:r><w:footnoteReference w:id="1"/></w:r></w:p>
                <w:p><w:commentRangeStart w:id="10"/><w:r><w:t>Commented text</w:t></w:r><w:commentRangeEnd w:id="10"/><w:r><w:commentReference w:id="10"/></w:r></w:p>
                <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
              </w:body>
            </w:document>"#
    );
    let footnotes_xml = format!(
        r#"<w:footnotes xmlns:w="{WML_NS}">
              <w:footnote w:id="1"><w:p><w:r><w:t>Footnote body text</w:t></w:r></w:p></w:footnote>
            </w:footnotes>"#
    );
    let comments_xml = format!(
        r#"<w:comments xmlns:w="{WML_NS}">
              <w:comment w:id="10" w:author="Reviewer"><w:p><w:r><w:t>Review note</w:t></w:r></w:p></w:comment>
            </w:comments>"#
    );
    let settings_xml = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let tiny_png: &[u8] = &[
        0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44,
        0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1F,
        0x15, 0xC4, 0x89, 0x00, 0x00, 0x00, 0x0A, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9C, 0x63, 0x00,
        0x01, 0x00, 0x00, 0x05, 0x00, 0x01, 0x0D, 0x0A, 0x2D, 0xB4, 0x00, 0x00, 0x00, 0x00, 0x49,
        0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
    ];
    let ct = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Default Extension="png" ContentType="image/png"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/><Override PartName="/word/footnotes.xml" ContentType="{CONTENT_TYPE_FOOTNOTES}"/><Override PartName="/word/comments.xml" ContentType="{CONTENT_TYPE_COMMENTS}"/></Types>"#
    );
    let root_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="r1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="r2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/><Relationship Id="r3" Type="{REL_TYPE_FOOTNOTES}" Target="footnotes.xml"/><Relationship Id="r4" Type="{REL_TYPE_COMMENTS}" Target="comments.xml"/><Relationship Id="rLink1" Type="{REL_TYPE_HYPERLINK}" Target="https://example.com" TargetMode="External"/><Relationship Id="rImg1" Type="{REL_TYPE_IMAGE}" Target="media/img1.png"/></Relationships>"#
    );
    let zip = write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), doc_xml.as_bytes()),
        ("word/styles.xml".to_owned(), styles_xml.as_bytes()),
        ("word/settings.xml".to_owned(), settings_xml.as_bytes()),
        ("word/footnotes.xml".to_owned(), footnotes_xml.as_bytes()),
        ("word/comments.xml".to_owned(), comments_xml.as_bytes()),
        ("word/media/img1.png".to_owned(), tiny_png),
    ])
    .unwrap();
    let (pkg, _) = OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT).unwrap();
    let mut session = EditorSession::from_package(pkg, None, SessionConfig::default()).unwrap();
    let layout = session.ensure_layout().unwrap().clone();

    let model = collect_object_navigator(&mut session, Some(&layout));

    assert_eq!(model.count(NavigatorObjectKind::Tables), 1);
    assert_eq!(model.count(NavigatorObjectKind::Images), 1);
    assert_eq!(model.count(NavigatorObjectKind::Bookmarks), 1);
    assert_eq!(model.count(NavigatorObjectKind::Sections), 1);
    assert_eq!(model.count(NavigatorObjectKind::Hyperlinks), 1);
    assert_eq!(model.count(NavigatorObjectKind::Footnotes), 1);
    assert_eq!(model.count(NavigatorObjectKind::Endnotes), 0);
    assert_eq!(model.count(NavigatorObjectKind::Comments), 1);
    assert_eq!(model.count(NavigatorObjectKind::Fields), 0);

    // Verify LibreOffice v25.8 per-heading word & char counts.
    assert_eq!(model.heading_stats.len(), 2);
    // Heading 1 ("Intro") spans until end of doc (since Heading 2 is a child level).
    assert!(model.heading_stats[0].word_count > model.heading_stats[1].word_count);
    assert!(model.heading_stats[1].word_count >= 3);
    assert!(model.heading_stats[1].char_count >= "SubDelta epsilon".len());

    // Verify one-click jump moves caret to exact target paragraph for each object category.
    for kind in [
        NavigatorObjectKind::Tables,
        NavigatorObjectKind::Images,
        NavigatorObjectKind::Bookmarks,
        NavigatorObjectKind::Hyperlinks,
        NavigatorObjectKind::Footnotes,
        NavigatorObjectKind::Comments,
    ] {
        let item = &model.items(kind)[0];
        let expected_pid = item
            .target_paragraph_id
            .expect("object item must resolve target paragraph");
        jump_to_navigator_object(&mut session, item).expect("jump must succeed");
        assert_eq!(
            session.selection().focus().paragraph_id,
            expected_pid,
            "caret paragraph mismatch after jumping to {kind:?}"
        );
    }
}

#[test]
fn root_workspace_shortcuts_route_ctrl_g_and_ctrl_comma_to_goto_and_settings() {
    use gpui_kit::{Keystroke, Modifiers};
    use rocx_commands::KeyPlatform;

    let mut chrome = DesktopChromeState::from_settings(&DesktopSettings::default());
    chrome.start_screen.visible = false;
    let ctrl = Modifiers {
        control: true,
        ..Modifiers::default()
    };
    let ctrl_g = Keystroke {
        modifiers: ctrl,
        key: "g".to_owned(),
        key_char: None,
    };
    let ctrl_comma = Keystroke {
        modifiers: ctrl,
        key: ",".to_owned(),
        key_char: Some(",".to_owned()),
    };
    assert_eq!(
        super::super::resolve_root_workspace_shortcut_slot(&chrome, &ctrl_g, KeyPlatform::Windows),
        Some("edit.goTo")
    );
    assert_eq!(
        super::super::resolve_root_workspace_shortcut_slot(
            &chrome,
            &ctrl_comma,
            KeyPlatform::Windows
        ),
        Some("app.settings")
    );
}

#[test]
fn root_workspace_shortcuts_route_f7_and_ctrl_f7_to_proofing_slots() {
    use gpui_kit::{Keystroke, Modifiers};
    use rocx_commands::KeyPlatform;

    let mut chrome = DesktopChromeState::from_settings(&DesktopSettings::default());
    chrome.start_screen.visible = false;
    let f7 = Keystroke {
        modifiers: Modifiers::default(),
        key: "f7".to_owned(),
        key_char: None,
    };
    let ctrl_f7 = Keystroke {
        modifiers: Modifiers {
            control: true,
            ..Modifiers::default()
        },
        key: "f7".to_owned(),
        key_char: None,
    };
    assert_eq!(
        super::super::resolve_root_workspace_shortcut_slot(&chrome, &f7, KeyPlatform::Windows),
        Some("tools.spelling")
    );
    assert_eq!(
        super::super::resolve_root_workspace_shortcut_slot(&chrome, &ctrl_f7, KeyPlatform::Windows),
        Some("tools.thesaurus")
    );
}
