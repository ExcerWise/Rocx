use rocx_commands::{
    CommandRequest, EditorSession, FindOptions, PathSandbox, RIBBON_TABS, SessionConfig,
    execute_slot, find_all,
};
use rocx_contracts::CommandId;
use rocx_i18n::{Locale, catalog};
use rocx_store::{
    OoxmlProperty, PackageKind, StyleDefinition, StyleKind, StyleOp, TemplateUpdateOutcome,
    TransactionOptions, embedded_default_normal_dotx, get_style, new_document_from_template,
};
use serde_json::json;

use crate::chrome_router::{ChromeActivationResult, NoopChromeCallbacks};
use crate::profile::{DesktopSettings, ProfilePaths};
use crate::state::{DesktopChromeState, DocumentWindowState};

use super::{
    QuickFindRequest, apply_clear_direct_formatting, apply_style_gallery_chip,
    build_style_inspector_summary, collect_navigation_outline, compute_quick_find_matches,
    filter_recent_files_for_sandbox, jump_caret_to_heading, jump_selection_to_find_match,
    load_backstage_personal_templates, visible_ribbon_tabs,
};

fn test_session_with_doc() -> EditorSession {
    let tpl = embedded_default_normal_dotx();
    let pkg = new_document_from_template(&tpl, None, false).expect("new doc from default template");
    assert_eq!(pkg.package_kind(), PackageKind::Document);
    EditorSession::from_package(pkg, None, SessionConfig::default()).expect("session")
}

fn test_window_state(session: EditorSession, root: std::path::PathBuf) -> DocumentWindowState {
    DocumentWindowState::from_startup(
        session,
        ProfilePaths::from_root(root),
        DesktopSettings::default(),
        TemplateUpdateOutcome::NoAttachedTemplate,
        false,
    )
}

fn exec(session: &mut EditorSession, cmd: &str, params: serde_json::Value) {
    session
        .execute_command(CommandRequest::new(CommandId::new(cmd).unwrap(), params))
        .expect(cmd);
}

fn ensure_heading_style(session: &mut EditorSession, level: u8) {
    let style_id = format!("Heading{level}");
    if get_style(session.package(), &style_id).is_some() {
        return;
    }
    let mut def = StyleDefinition::new(StyleKind::Paragraph, style_id, format!("Heading {level}"));
    def.based_on = Some("Normal".to_owned());
    def.p_pr = vec![OoxmlProperty::val("outlineLvl", (level - 1).to_string())];
    def.r_pr = vec![OoxmlProperty::flag("b")];
    session
        .apply_style_op(StyleOp::CreateStyle(def), TransactionOptions::interactive())
        .expect("create heading style");
}

#[test]
fn visible_ribbon_tabs_hide_contextual_tabs_by_default_and_reveal_table_and_picture_tabs_on_selection()
 {
    let mut session = test_session_with_doc();
    let chrome = DesktopChromeState::from_settings(&DesktopSettings::default());

    let plain_tabs = visible_ribbon_tabs(&session, &chrome);
    assert!(plain_tabs.iter().any(|t| t.id == "home"));
    assert!(!plain_tabs.iter().any(|t| t.id == "table"));
    assert!(!plain_tabs.iter().any(|t| t.id == "picture"));
    assert!(plain_tabs.iter().any(|t| t.id == "review"));

    execute_slot(&mut session, "insert.table", None).expect("insert table");
    let table_tabs = visible_ribbon_tabs(&session, &chrome);
    assert!(table_tabs.iter().any(|t| t.id == "table"));
    assert!(table_tabs.iter().any(|t| t.id == "review"));

    let mut pic_session = test_session_with_doc();
    let png_b64 = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNkYAAAAAYAAjCB0C8AAAAASUVORK5CYII=";
    execute_slot(
        &mut pic_session,
        "insert.image",
        Some(json!({ "bytesBase64": png_b64, "contentType": "image/png" })),
    )
    .expect("insert image");
    let pic_tabs = visible_ribbon_tabs(&pic_session, &chrome);
    assert!(pic_tabs.iter().any(|t| t.id == "picture"));
    assert!(pic_tabs.iter().any(|t| t.id == "review"));
}

#[test]
fn ribbon_groups_project_every_slot_from_ribbon_tabs_with_localized_labels_across_all_15_locales() {
    assert_eq!(Locale::ALL.len(), 15);
    let mut chrome = DesktopChromeState::from_settings(&DesktopSettings::default());

    for locale in Locale::ALL {
        let mut session = test_session_with_doc();
        execute_slot(
            &mut session,
            "view.setLocale",
            Some(json!(locale.bcp47_tag())),
        )
        .expect("set locale");
        execute_slot(&mut session, "insert.table", None).expect("insert table");

        chrome.active_ribbon_tab = "home";
        let projected = visible_ribbon_tabs(&session, &chrome);
        assert!(
            !projected.is_empty(),
            "projected ribbon tabs must not be empty"
        );

        let cat = catalog(locale);
        for tab_def in RIBBON_TABS {
            let tab_label = cat.translate(tab_def.label_key);
            assert!(
                !tab_label.starts_with("??"),
                "missing tab label `{}` for locale `{}`",
                tab_def.label_key,
                locale.bcp47_tag()
            );

            if let Some(proj_tab) = projected.iter().find(|t| t.id == tab_def.id) {
                assert_eq!(proj_tab.label, tab_label);
                assert_eq!(proj_tab.groups.len(), tab_def.groups.len());
                for (proj_group, group_def) in proj_tab.groups.iter().zip(tab_def.groups) {
                    assert_eq!(proj_group.id, group_def.id);
                    let expected_slots: Vec<&str> = group_def.slots.to_vec();
                    let actual_slots: Vec<&str> =
                        proj_group.slots.iter().map(|s| s.descriptor.id).collect();
                    assert_eq!(actual_slots, expected_slots);
                    for slot in &proj_group.slots {
                        assert!(
                            !slot.label.starts_with("??"),
                            "missing slot label `{}` in locale `{}`",
                            slot.descriptor.id,
                            locale.bcp47_tag()
                        );
                    }
                }
            }
        }
    }
}

#[test]
fn navigation_outline_collects_headings_and_pages_and_jumps_caret_cleanly() {
    let mut session = test_session_with_doc();
    for level in 1u8..=6u8 {
        ensure_heading_style(&mut session, level);
    }

    let mut heading_para_ids = Vec::new();
    for level in 1u8..=6u8 {
        let para_id = session.selection().focus().paragraph_id;
        heading_para_ids.push((level, para_id));
        exec(
            &mut session,
            "style.apply",
            json!({ "styleId": format!("Heading{level}") }),
        );
        exec(
            &mut session,
            "edit.insertText",
            json!({ "text": format!("Section {level}") }),
        );
        if level < 6 {
            exec(&mut session, "edit.splitParagraph", json!({}));
        }
    }

    let layout = session.ensure_layout().expect("layout").clone();
    let outline = collect_navigation_outline(&layout);
    assert_eq!(outline.total_pages, layout.pages.len().max(1));
    assert_eq!(outline.headings.len(), 6);
    for (idx, item) in outline.headings.iter().enumerate() {
        let expected_level = u8::try_from(idx + 1).expect("1..=6");
        assert_eq!(item.level, expected_level);
        assert_eq!(item.title, format!("Section {expected_level}"));
        assert!(!item.page_number.is_empty());
    }

    let target = outline.headings[3].target_paragraph_id;
    jump_caret_to_heading(&mut session, target).expect("jump to Heading 4");
    assert_eq!(session.selection().focus().paragraph_id, target);
}

#[test]
fn reversed_partial_gallery_selection_styles_the_whole_paragraph_in_one_undo() {
    let mut session = test_session_with_doc();
    let character = StyleDefinition::new(StyleKind::Character, "WholeRun", "Whole Run");
    session
        .apply_style_op(
            StyleOp::CreateStyle(character),
            TransactionOptions::interactive(),
        )
        .unwrap();
    exec(
        &mut session,
        "edit.insertText",
        json!({"text":"first line"}),
    );
    let mut anchor = session.ordered_selection().start;
    let mut focus = anchor.clone();
    anchor.utf16_offset = 7;
    focus.utf16_offset = 2;
    session
        .set_selection(
            rocx_commands::DocumentSelection::new(rocx_store::StoryScope::Body, anchor, focus)
                .unwrap(),
        )
        .unwrap();
    execute_slot(&mut session, "styles.gallery", Some(json!("WholeRun"))).unwrap();
    exec(&mut session, "edit.selectAll", json!({}));
    assert_eq!(
        build_style_inspector_summary(&session)
            .character_style_id
            .as_deref(),
        Some("WholeRun")
    );
    assert!(session.undo().is_some());
    assert_ne!(
        build_style_inspector_summary(&session)
            .character_style_id
            .as_deref(),
        Some("WholeRun")
    );
    assert!(session.redo().is_some());
    let bytes = session.package().to_bytes().unwrap();
    let (pkg, _) =
        rocx_store::OoxmlPackage::from_bytes(&bytes, &rocx_contracts::ResourceLimits::DEFAULT)
            .unwrap();
    let mut reopened = EditorSession::from_package(pkg, None, SessionConfig::default()).unwrap();
    exec(&mut reopened, "edit.selectAll", json!({}));
    assert_eq!(
        build_style_inspector_summary(&reopened)
            .character_style_id
            .as_deref(),
        Some("WholeRun")
    );
}

#[test]
fn gallery_styles_whole_caret_paragraph_and_inspector_reports_mixed_selection() {
    let mut session = test_session_with_doc();
    ensure_heading_style(&mut session, 1);
    let mut character = StyleDefinition::new(StyleKind::Character, "WholeRun", "Whole Run");
    character.r_pr = vec![OoxmlProperty::flag("i")];
    session
        .apply_style_op(
            StyleOp::CreateStyle(character),
            TransactionOptions::interactive(),
        )
        .unwrap();
    exec(
        &mut session,
        "edit.insertText",
        json!({"text":"first line"}),
    );
    execute_slot(&mut session, "styles.gallery", Some(json!("WholeRun"))).unwrap();
    exec(&mut session, "edit.selectAll", json!({}));
    let summary = build_style_inspector_summary(&session);
    assert_eq!(summary.character_style_name.as_deref(), Some("Whole Run"));
    let start = session.ordered_selection().start;
    session
        .set_selection(rocx_commands::DocumentSelection::collapsed(
            rocx_store::StoryScope::Body,
            start,
        ))
        .unwrap();
    execute_slot(&mut session, "styles.gallery", Some(json!("Heading1"))).unwrap();
    assert_eq!(
        build_style_inspector_summary(&session)
            .paragraph_style_id
            .as_deref(),
        Some("Heading1")
    );
    exec(&mut session, "edit.splitParagraph", json!({}));
    execute_slot(&mut session, "styles.gallery", Some(json!("Normal"))).unwrap();
    exec(&mut session, "edit.selectAll", json!({}));
    let mixed = build_style_inspector_summary(&session);
    assert!(mixed.paragraph_style_id.is_none());
    assert_eq!(
        mixed.paragraph_style_name,
        Some(catalog(session.locale()).translate("dialogs.paragraph.mixed"))
    );
}

#[test]
fn style_inspector_summarizes_applied_style_plus_direct_run_and_paragraph_overrides() {
    let mut session = test_session_with_doc();
    ensure_heading_style(&mut session, 1);
    exec(
        &mut session,
        "style.apply",
        json!({ "styleId": "Heading1" }),
    );
    exec(
        &mut session,
        "edit.insertText",
        json!({ "text": "Styled Header" }),
    );
    exec(&mut session, "edit.selectAll", json!({}));
    execute_slot(&mut session, "paragraph.alignCenter", None).expect("align center");
    execute_slot(&mut session, "text.bold", Some(json!(true))).expect("bold");

    let summary = build_style_inspector_summary(&session);
    assert_eq!(summary.paragraph_style_id.as_deref(), Some("Heading1"));
    assert!(summary.has_direct_formatting);
    assert!(
        !summary.direct_paragraph_overrides.is_empty(),
        "expected paragraph override summary (center alignment)"
    );
    assert!(
        !summary.direct_run_overrides.is_empty(),
        "expected run override summary (bold)"
    );
}

#[test]
fn style_gallery_chip_dispatches_style_apply_and_clear_direct_formatting_clears_run_overrides() {
    let mut session = test_session_with_doc();
    ensure_heading_style(&mut session, 2);
    exec(
        &mut session,
        "edit.insertText",
        json!({ "text": "Formatted Run" }),
    );
    exec(&mut session, "edit.selectAll", json!({}));
    execute_slot(&mut session, "text.italic", Some(json!(true))).expect("italic");
    execute_slot(&mut session, "font.size", Some(json!(18.0))).expect("18pt");

    let root = std::env::temp_dir().join("rocx-style-chip-test");
    let mut state = test_window_state(session, root);
    let mut callbacks = NoopChromeCallbacks;

    let apply_res = apply_style_gallery_chip(&mut state, "Heading2", &mut callbacks);
    assert!(matches!(apply_res, ChromeActivationResult::Executed { .. }));
    let summary_before = build_style_inspector_summary(&state.session);
    assert_eq!(
        summary_before.paragraph_style_id.as_deref(),
        Some("Heading2")
    );
    assert!(!summary_before.direct_run_overrides.is_empty());

    let clear_res = apply_clear_direct_formatting(&mut state, &mut callbacks);
    assert!(matches!(clear_res, ChromeActivationResult::Executed { .. }));
    let summary_after = build_style_inspector_summary(&state.session);
    assert!(
        summary_after.direct_run_overrides.is_empty(),
        "direct run overrides must clear: {:?}",
        summary_after.direct_run_overrides
    );
}

#[test]
fn find_jump_navigation_selects_match_range_and_moves_caret() {
    let mut session = test_session_with_doc();
    exec(
        &mut session,
        "edit.insertText",
        json!({ "text": "First line target here" }),
    );
    exec(&mut session, "edit.splitParagraph", json!({}));
    exec(
        &mut session,
        "edit.insertText",
        json!({ "text": "Second line alpha" }),
    );

    let hits = find_all(
        &session,
        "alpha",
        &FindOptions {
            match_case: false,
            whole_word: true,
            wrap: true,
            story: None,
            ..Default::default()
        },
    )
    .expect("find_all");
    assert_eq!(hits.len(), 1);
    jump_selection_to_find_match(&mut session, &hits[0]).expect("jump to match");
    let ordered = session.ordered_selection();
    assert_eq!(ordered.start.paragraph_id, hits[0].paragraph_id);
    assert_eq!(
        ordered.start.utf16_offset,
        u32::try_from(hits[0].start_utf16).expect("u32")
    );
    assert_eq!(
        ordered.end.utf16_offset,
        u32::try_from(hits[0].end_utf16).expect("u32")
    );
}

#[test]
fn quick_find_and_jump_handle_regex_wildcard_comments_and_clear_stale_comment_id() {
    use rocx_contracts::FindMatchMode;
    use rocx_store::{StoryScope, TransactionOptions, TreeDocOp};

    let mut session = test_session_with_doc();
    let p0 = session.store().body().index().paragraphs()[0];
    session
        .transact_story(
            StoryScope::Body,
            vec![
                TreeDocOp::InsertText {
                    paragraph_id: p0,
                    offset: 0,
                    text: "Order 99 targetWord".to_owned(),
                },
                TreeDocOp::CreateComment {
                    comment_id: "7".to_owned(),
                    para_id: "00000095".to_owned(),
                    author: "Clara".to_owned(),
                    initials: "CL".to_owned(),
                    date: "2026-11-26T00:00:00Z".to_owned(),
                    text: "Comment targetWord note".to_owned(),
                    anchor_paragraph_id: p0,
                    start: 0,
                    end: 5,
                },
            ],
            TransactionOptions::interactive(),
        )
        .expect("setup story and comment");

    let re_hits = compute_quick_find_matches(
        &session,
        &QuickFindRequest {
            query: r"\d+",
            match_case: false,
            whole_word: false,
            match_mode: FindMatchMode::Regex,
            search_comments: false,
        },
    )
    .expect("regex quick find");
    assert_eq!(re_hits.len(), 1);
    assert_eq!(re_hits[0].matched_text, "99");

    let wc_hits = compute_quick_find_matches(
        &session,
        &QuickFindRequest {
            query: "target*",
            match_case: false,
            whole_word: false,
            match_mode: FindMatchMode::Wildcard,
            search_comments: true,
        },
    )
    .expect("wildcard + comments quick find");
    assert_eq!(wc_hits.len(), 2);
    assert!(wc_hits[0].comment_id.is_none());
    assert_eq!(wc_hits[1].comment_id.as_deref(), Some("7"));
    assert_eq!(wc_hits[1].comment_author.as_deref(), Some("Clara"));

    // Jumping to comment hit selects comment_id and anchor paragraph; jumping to story hit clears it.
    jump_selection_to_find_match(&mut session, &wc_hits[1]).expect("jump to comment hit");
    assert_eq!(session.active_comment_id(), Some("7"));
    assert_eq!(session.ordered_selection().start.paragraph_id, p0);

    jump_selection_to_find_match(&mut session, &wc_hits[0]).expect("jump to story hit");
    assert_eq!(session.active_comment_id(), None);
    assert_eq!(
        session.ordered_selection().start.utf16_offset,
        u32::try_from(wc_hits[0].start_utf16).unwrap()
    );

    let bad_re = compute_quick_find_matches(
        &session,
        &QuickFindRequest {
            query: "[unclosed",
            match_case: false,
            whole_word: false,
            match_mode: FindMatchMode::Regex,
            search_comments: true,
        },
    );
    assert!(bad_re.is_err());
}

#[test]
fn backstage_personal_template_scan_and_recent_files_respect_path_sandbox() {
    let base = std::env::temp_dir().join("rocx-backstage-sandbox-test");
    let _ = std::fs::remove_dir_all(&base);
    let allowed_root = base.join("allowed");
    let blocked_root = base.join("blocked");
    let profile = ProfilePaths::from_root(base.join("profile"));
    let templates_dir = profile.templates_dir();
    std::fs::create_dir_all(&allowed_root).expect("mkdir allowed");
    std::fs::create_dir_all(&blocked_root).expect("mkdir blocked");
    std::fs::create_dir_all(&templates_dir).expect("mkdir templates");

    let dotx_bytes = embedded_default_normal_dotx().to_bytes().expect("bytes");
    let personal_tpl = templates_dir.join("CustomMemo.dotx");
    std::fs::write(&personal_tpl, &dotx_bytes).expect("write dotx");

    let allowed_doc = allowed_root.join("ok.docx");
    let blocked_doc = blocked_root.join("secret.docx");
    std::fs::write(&allowed_doc, b"dummy").expect("write allowed");
    std::fs::write(&blocked_doc, b"dummy").expect("write blocked");

    let unconfined = PathSandbox::unrestricted();
    assert!(load_backstage_personal_templates(&profile, &unconfined).contains(&personal_tpl));
    assert_eq!(
        filter_recent_files_for_sandbox(&[allowed_doc.clone(), blocked_doc.clone()], &unconfined)
            .len(),
        2
    );

    let confined = PathSandbox::confined(vec![allowed_root], Vec::new());
    assert!(
        load_backstage_personal_templates(&profile, &confined).is_empty(),
        "templates dir outside confined read root must be hidden"
    );
    let filtered = filter_recent_files_for_sandbox(&[allowed_doc.clone(), blocked_doc], &confined);
    assert_eq!(filtered, vec![allowed_doc]);

    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn all_backstage_and_pane_i18n_keys_resolve_across_all_14_locales() {
    let keys = [
        "common.close",
        "contentControl.inspectorPanel.no",
        "contentControl.inspectorPanel.yes",
        "desktop.about",
        "desktop.browse",
        "desktop.fileNew",
        "desktop.fileNewFromTemplate",
        "desktop.fileSaveAs",
        "desktop.newWindow",
        "desktop.paragraphShading",
        "desktop.recentFiles",
        "desktop.saveAsTemplate",
        "desktop.templateBadge",
        "desktop.updateTemplate",
        "dialogs.paragraph.contextualSpacing",
        "dialogs.paragraph.keepLines",
        "dialogs.paragraph.keepNext",
        "file.startScreen",
        "dialogs.paragraph.lineSpacing",
        "dialogs.paragraph.pageBreakBefore",
        "dialogs.paragraph.tabStops",
        "dialogs.paragraph.title",
        "dialogs.paragraph.widowControl",
        "file.exit",
        "editor.documentViewport",
        "formattingBar.clearFormatting",
        "formattingBar.groups.font",
        "formattingBar.groups.listFormatting",
        "formattingBar.groups.script",
        "formattingBar.groups.styles",
        "formattingBar.groups.textFormatting",
        "formattingBar.subscript",
        "formattingBar.superscript",
        "layout.marginModerate",
        "layout.marginNarrow",
        "layout.marginWide",
        "navigation.closeTitle",
        "navigation.find.matchCase",
        "navigation.find.nextAriaLabel",
        "navigation.find.noResults",
        "navigation.find.previousAriaLabel",
        "navigation.find.wholeWord",
        "navigation.headings.noHeadings",
        "navigation.tabs.find",
        "navigation.tabs.headings",
        "navigation.title",
        "revisions.formattingDetails.alignment",
        "revisions.formattingDetails.auto",
        "revisions.formattingDetails.bold",
        "revisions.formattingDetails.both",
        "revisions.formattingDetails.center",
        "revisions.formattingDetails.color",
        "revisions.formattingDetails.default",
        "revisions.formattingDetails.direction",
        "revisions.formattingDetails.double",
        "revisions.formattingDetails.firstLineIndent",
        "revisions.formattingDetails.fontFamily",
        "revisions.formattingDetails.fontSize",
        "revisions.formattingDetails.hangingIndent",
        "revisions.formattingDetails.highlight",
        "revisions.formattingDetails.italic",
        "revisions.formattingDetails.left",
        "revisions.formattingDetails.leftIndent",
        "revisions.formattingDetails.ltr",
        "revisions.formattingDetails.none",
        "revisions.formattingDetails.points",
        "revisions.formattingDetails.right",
        "revisions.formattingDetails.rightIndent",
        "revisions.formattingDetails.rtl",
        "revisions.formattingDetails.single",
        "revisions.formattingDetails.spaceAfter",
        "revisions.formattingDetails.spaceBefore",
        "revisions.formattingDetails.strike",
        "revisions.formattingDetails.underline",
        "revisionMarkup.values.doubleStrikethrough",
        "revisionMarkup.values.hidden",
        "shape.pane.outline",
        "styleInspector.alignDistribute",
        "styleInspector.alignKashidaHigh",
        "styleInspector.alignKashidaLow",
        "styleInspector.alignKashidaMedium",
        "styleInspector.alignThaiDistribute",
        "styleInspector.allCaps",
        "styleInspector.baselineShift",
        "styleInspector.characterSpacing",
        "styleInspector.emboss",
        "styleInspector.horizontalScale",
        "styleInspector.imprint",
        "styleInspector.kerning",
        "styleInspector.language",
        "styleInspector.outlineLevel",
        "styleInspector.shadow",
        "styleInspector.smallCaps",
        "styles.normal",
        "styles.normalText",
        "stylesDialog.manageStyles",
        "stylesDialog.modifyStyle",
        "stylesDialog.newStyle",
        "stylesDialog.styleInspector",
        "table.borders.all",
        "table.borders.bottom",
        "table.borders.none",
        "table.borders.outside",
        "table.borders.top",
        "toolbar.exportMarkdown",
        "toolbar.exportOdt",
        "toolbar.exportFodt",
        "toolbar.exportHwpx",
        "toolbar.exportRtf",
        "toolbar.exportTxt",
        "toolbar.exportHtml",
        "toolbar.exportEpub",
        "toolbar.exportPdf",
        "ribbon.slots.merge",
        "ribbon.slots.privacy",
        "ribbon.slots.redact",
        "toolbar.open",
        "toolbar.print",
        "toolbar.save",
    ];

    for loc in Locale::ALL {
        let cat = catalog(loc);
        for key in keys {
            let text = cat.translate(key);
            assert!(
                !text.starts_with("??"),
                "missing key `{key}` in locale `{}`",
                loc.bcp47_tag()
            );
        }
    }
}

#[test]
fn backstage_update_template_payload_sets_confirm_true_and_sandboxed_templates_dir() {
    let base = std::env::temp_dir().join("rocx-backstage-update-tpl-payload");
    let _ = std::fs::remove_dir_all(&base);
    let profile = ProfilePaths::from_root(base.join("profile"));
    let allowed_root = base.join("allowed");
    std::fs::create_dir_all(profile.templates_dir()).expect("mkdir templates");
    std::fs::create_dir_all(&allowed_root).expect("mkdir allowed");

    let unrestricted = PathSandbox::unrestricted();
    let payload_unrestricted = super::backstage_update_template_payload(&profile, &unrestricted);
    assert_eq!(payload_unrestricted["confirm"], json!(true));
    assert!(payload_unrestricted.get("templatesDir").is_some());

    let confined = PathSandbox::confined(vec![allowed_root], Vec::new());
    let payload_confined = super::backstage_update_template_payload(&profile, &confined);
    assert_eq!(payload_confined["confirm"], json!(true));
    assert!(payload_confined.get("templatesDir").is_none());

    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn side_pane_logical_divider_edges_mirror_cleanly_for_rtl() {
    assert_eq!(
        super::SidePaneLogicalDividerEdge::for_panel(crate::state::ActivePanel::None),
        None
    );
    assert_eq!(
        super::SidePaneLogicalDividerEdge::for_panel(crate::state::ActivePanel::Navigation),
        Some(super::SidePaneLogicalDividerEdge::End)
    );
    assert_eq!(
        super::SidePaneLogicalDividerEdge::for_panel(crate::state::ActivePanel::Styles),
        Some(super::SidePaneLogicalDividerEdge::Start)
    );
    assert_eq!(
        super::SidePaneLogicalDividerEdge::for_panel(crate::state::ActivePanel::StyleInspector),
        Some(super::SidePaneLogicalDividerEdge::Start)
    );
    assert_eq!(
        super::SidePaneLogicalDividerEdge::for_panel(crate::state::ActivePanel::Comments),
        Some(super::SidePaneLogicalDividerEdge::Start)
    );
    assert_eq!(
        super::SidePaneLogicalDividerEdge::for_panel(crate::state::ActivePanel::Reviewing),
        Some(super::SidePaneLogicalDividerEdge::Start)
    );
    assert_eq!(
        super::SidePaneLogicalDividerEdge::for_panel(crate::state::ActivePanel::VersionHistory),
        Some(super::SidePaneLogicalDividerEdge::Start)
    );
    assert_eq!(
        super::SidePaneLogicalDividerEdge::for_panel(crate::state::ActivePanel::ImageSettings),
        Some(super::SidePaneLogicalDividerEdge::Start)
    );
    assert_eq!(
        super::SidePaneLogicalDividerEdge::for_panel(crate::state::ActivePanel::TableSettings),
        Some(super::SidePaneLogicalDividerEdge::Start)
    );
}

#[test]
fn style_inspector_formats_nested_runs_pending_props_empty_mark_and_paragraph_overrides() {
    use rocx_contracts::ResourceLimits;
    use rocx_store::{
        CONTENT_TYPE_DOCUMENT_MAIN, OoxmlPackage, WarningCollector, build_ooxml_part, ensure_part,
        read_xml_bounded,
    };

    let mut session = test_session_with_doc();
    let mut pkg = session.package().clone();
    let doc_xml = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
            <w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
              <w:body>
                <w:p>
                  <w:pPr>
                    <w:jc w:val="both"/>
                    <w:spacing w:before="120" w:after="240" w:line="360" w:lineRule="auto"/>
                    <w:ind w:left="360" w:right="180" w:firstLine="240"/>
                  </w:pPr>
                  <w:sdt>
                    <w:sdtContent>
                      <w:r>
                        <w:rPr><w:rFonts w:ascii="Georgia"/><w:sz w:val="28"/><w:b/></w:rPr>
                        <w:t>NestedSdtText</w:t>
                      </w:r>
                    </w:sdtContent>
                  </w:sdt>
                </w:p>
                <w:p>
                  <w:pPr>
                    <w:ind w:hanging="360"/>
                    <w:rPr><w:rFonts w:ascii="Courier New"/><w:sz w:val="24"/><w:i/></w:rPr>
                  </w:pPr>
                </w:p>
              </w:body>
            </w:document>"#;
    let mut warnings = WarningCollector::new(16);
    let raw_doc = read_xml_bounded(doc_xml.as_bytes(), &ResourceLimits::default()).unwrap();
    let part = build_ooxml_part(
        pkg.main_part_id().clone(),
        CONTENT_TYPE_DOCUMENT_MAIN,
        &raw_doc,
        &mut warnings,
    )
    .unwrap();
    ensure_part(&mut pkg, part).unwrap();
    let bytes = pkg.to_bytes().unwrap();
    let (reloaded, _) = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).unwrap();
    session = EditorSession::from_package(reloaded, None, SessionConfig::default()).unwrap();

    let paras = session.store().body().index().paragraphs().to_vec();
    assert_eq!(paras.len(), 2);

    // Paragraph 0: nested SDT run + multi-attribute spacing & indents + human-readable labels/units.
    session
        .set_selection(rocx_commands::DocumentSelection::collapsed(
            rocx_store::StoryScope::Body,
            rocx_layout::CaretPosition {
                part_id: session.package().main_part_id().clone(),
                paragraph_id: paras[0],
                utf16_offset: 3,
            },
        ))
        .unwrap();
    let sum_nested = build_style_inspector_summary(&session);
    assert!(
        sum_nested
            .direct_paragraph_overrides
            .contains(&("Alignment".to_owned(), "Justified".to_owned()))
    );
    assert!(
        sum_nested
            .direct_paragraph_overrides
            .contains(&("Space before".to_owned(), "6.0 pt".to_owned()))
    );
    assert!(
        sum_nested
            .direct_paragraph_overrides
            .contains(&("Space after".to_owned(), "12.0 pt".to_owned()))
    );
    assert!(
        sum_nested
            .direct_paragraph_overrides
            .contains(&("Line spacing".to_owned(), "1.50x".to_owned()))
    );
    assert!(
        sum_nested
            .direct_paragraph_overrides
            .contains(&("Left indent".to_owned(), "18.0 pt".to_owned()))
    );
    assert!(
        sum_nested
            .direct_paragraph_overrides
            .contains(&("Right indent".to_owned(), "9.0 pt".to_owned()))
    );
    assert!(
        sum_nested
            .direct_paragraph_overrides
            .contains(&("First line indent".to_owned(), "12.0 pt".to_owned()))
    );
    assert!(
        sum_nested
            .direct_run_overrides
            .contains(&("Font".to_owned(), "Georgia".to_owned()))
    );
    assert!(
        sum_nested
            .direct_run_overrides
            .contains(&("Font size".to_owned(), "14.0 pt".to_owned()))
    );
    assert!(
        sum_nested
            .direct_run_overrides
            .contains(&("Bold".to_owned(), "Yes".to_owned()))
    );
    assert!(
        sum_nested
            .effective_paragraph_summary
            .contains(&("Alignment".to_owned(), "Justified".to_owned()))
    );
    assert!(
        sum_nested
            .effective_run_summary
            .contains(&("Bold".to_owned(), "Yes".to_owned()))
    );
    assert!(
        sum_nested
            .effective_run_summary
            .contains(&("Italic".to_owned(), "No".to_owned()))
    );

    // Collapsed pending_run_props() updates direct & effective run summary immediately.
    execute_slot(&mut session, "font.size", Some(json!(22.0))).expect("pending size");
    let sum_pending = build_style_inspector_summary(&session);
    assert!(
        sum_pending
            .direct_run_overrides
            .contains(&("Font size".to_owned(), "22.0 pt".to_owned()))
    );
    assert!(
        sum_pending
            .effective_run_summary
            .contains(&("Font size".to_owned(), "22.0 pt".to_owned()))
    );

    // Paragraph 1: empty paragraph pPr/rPr + hanging indent.
    session
        .set_selection(rocx_commands::DocumentSelection::collapsed(
            rocx_store::StoryScope::Body,
            rocx_layout::CaretPosition {
                part_id: session.package().main_part_id().clone(),
                paragraph_id: paras[1],
                utf16_offset: 0,
            },
        ))
        .unwrap();
    let sum_empty = build_style_inspector_summary(&session);
    assert!(
        sum_empty
            .direct_paragraph_overrides
            .contains(&("Hanging indent".to_owned(), "18.0 pt".to_owned()))
    );
    assert!(
        sum_empty
            .direct_run_overrides
            .contains(&("Font".to_owned(), "Courier New".to_owned()))
    );
    assert!(
        sum_empty
            .direct_run_overrides
            .contains(&("Font size".to_owned(), "12.0 pt".to_owned()))
    );
    assert!(
        sum_empty
            .direct_run_overrides
            .contains(&("Italic".to_owned(), "Yes".to_owned()))
    );

    // `<w:outlineLvl w:val="255"/>` (`u8::MAX`) must not overflow in debug or wrap to "0".
    let mut ol_pkg = session.package().clone();
    let ol_xml = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
            <w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
              <w:body>
                <w:p>
                  <w:pPr><w:outlineLvl w:val="255"/></w:pPr>
                  <w:r><w:t>BodyTextOutline255</w:t></w:r>
                </w:p>
              </w:body>
            </w:document>"#;
    let mut ol_warnings = WarningCollector::new(16);
    let ol_raw = read_xml_bounded(ol_xml.as_bytes(), &ResourceLimits::default()).unwrap();
    let ol_part = build_ooxml_part(
        ol_pkg.main_part_id().clone(),
        CONTENT_TYPE_DOCUMENT_MAIN,
        &ol_raw,
        &mut ol_warnings,
    )
    .unwrap();
    ensure_part(&mut ol_pkg, ol_part).unwrap();
    let ol_bytes = ol_pkg.to_bytes().unwrap();
    let (ol_reloaded, _) = OoxmlPackage::from_bytes(&ol_bytes, &ResourceLimits::DEFAULT).unwrap();
    let ol_session =
        EditorSession::from_package(ol_reloaded, None, SessionConfig::default()).unwrap();
    let sum_ol = build_style_inspector_summary(&ol_session);
    assert!(
        sum_ol
            .direct_paragraph_overrides
            .contains(&("Outline level".to_owned(), "256".to_owned()))
    );
}

#[test]
fn navigation_headings_format_word_char_stats_and_spotlight_swatches() {
    use rocx_contracts::NodeId;
    use rocx_i18n::{Locale, catalog};

    use super::{
        NavigationHeadingItem, NavigationTabKind, format_heading_stats, spotlight_rgb_hex,
    };

    assert_ne!(NavigationTabKind::Objects, NavigationTabKind::Headings);
    assert_ne!(NavigationTabKind::Objects, NavigationTabKind::Pages);
    assert_ne!(NavigationTabKind::Objects, NavigationTabKind::Find);

    let item = NavigationHeadingItem {
        title: "Chapter 1".to_owned(),
        level: 1,
        page_index: 0,
        page_number: "1".to_owned(),
        target_paragraph_id: NodeId(42),
        word_count: 15,
        char_count: 98,
    };
    let cat = catalog(Locale::En);
    let (badge, tip) = format_heading_stats(&item, cat);
    assert_eq!(badge, "15 w");
    assert_eq!(tip, "15 words, 98 chars");

    let hex_normal = spotlight_rgb_hex("Normal");
    let hex_h1 = spotlight_rgb_hex("Heading1");
    assert_eq!(hex_normal, spotlight_rgb_hex("Normal"));
    assert_ne!(hex_normal, hex_h1);
}

#[test]
fn format_recent_menu_entry_shows_parent_directory_without_filename() {
    let win_path = std::path::Path::new(r"C:\Users\andreas\Docs\report.docx");
    assert_eq!(
        super::format_recent_menu_entry(win_path),
        (
            "report.docx".to_owned(),
            r"C:\Users\andreas\Docs".to_owned()
        )
    );
    let matching = std::path::Path::new(r"C:\report\report.docx");
    assert_eq!(
        super::format_recent_menu_entry(matching),
        ("report.docx".to_owned(), r"C:\report".to_owned())
    );
    let bare = std::path::Path::new("report.docx");
    assert_eq!(
        super::format_recent_menu_entry(bare),
        ("report.docx".to_owned(), String::new())
    );
}

#[test]
fn thumbnail_columns_for_width_computes_responsive_breakpoints_and_handles_edge_inputs() {
    use super::{
        NAV_SCROLLBAR_GUTTER_PX, THUMBNAIL_COL_GAP_PX, THUMBNAIL_TILE_WIDTH_PX,
        THUMBNAIL_VIEWPORT_PAD_X_PX, thumbnail_columns_for_width, thumbnail_grid_width_px,
    };

    assert_eq!(thumbnail_columns_for_width(f32::NAN), 1);
    assert_eq!(thumbnail_columns_for_width(f32::INFINITY), 1);
    assert_eq!(thumbnail_columns_for_width(0.0), 1);
    assert_eq!(thumbnail_columns_for_width(-120.0), 1);

    // Min pane inner width (200 - 1 = 199) fits 1 column.
    assert_eq!(thumbnail_columns_for_width(199.0), 1);

    // Exact boundary for 2 columns: 2 * 116 + 8 + 2 * 6 + 16 = 268.0.
    assert_eq!(thumbnail_columns_for_width(267.5), 1);
    assert_eq!(thumbnail_columns_for_width(268.0), 2);
    // Default pane inner width (280 - 1 = 279) fits 2 columns including 16px scrollbar.
    assert_eq!(thumbnail_columns_for_width(279.0), 2);

    // Exact boundary for 3 columns: 3 * 116 + 16 + 12 + 16 = 392.0.
    assert_eq!(thumbnail_columns_for_width(391.5), 2);
    assert_eq!(thumbnail_columns_for_width(392.0), 3);

    // Exact boundary for 4 columns: 4 * 116 + 24 + 12 + 16 = 516.0; max docked pane (519) fits 4.
    assert_eq!(thumbnail_columns_for_width(515.5), 3);
    assert_eq!(thumbnail_columns_for_width(516.0), 4);
    assert_eq!(thumbnail_columns_for_width(519.0), 4);

    // Wider detached/custom widths continue scaling beyond 4 columns.
    let five_col_min = 5.0 * THUMBNAIL_TILE_WIDTH_PX
        + 4.0 * THUMBNAIL_COL_GAP_PX
        + 2.0 * THUMBNAIL_VIEWPORT_PAD_X_PX
        + NAV_SCROLLBAR_GUTTER_PX;
    assert_eq!(thumbnail_columns_for_width(five_col_min - 0.5), 4);
    assert_eq!(thumbnail_columns_for_width(five_col_min), 5);

    assert!((thumbnail_grid_width_px(0, 116.0, 8.0) - 116.0).abs() < 0.01);
    assert!((thumbnail_grid_width_px(1, 116.0, 8.0) - 116.0).abs() < 0.01);
    assert!((thumbnail_grid_width_px(2, 116.0, 8.0) - 240.0).abs() < 0.01);
    assert!((thumbnail_grid_width_px(4, 116.0, 8.0) - 488.0).abs() < 0.01);
}

#[test]
fn nav_scrollbar_viewport_sizing_matches_scrollbar_width_and_handles_edge_inputs() {
    use gpui_kit::component::scroll::Scrollbar;

    use super::{
        NAV_SCROLLBAR_GUTTER_PX, nav_scroll_content_padding_right_px, nav_scroll_content_width_px,
    };

    assert!((NAV_SCROLLBAR_GUTTER_PX - f32::from(Scrollbar::width())).abs() < 0.01);

    assert_eq!(nav_scroll_content_width_px(f32::NAN), 0.0);
    assert_eq!(nav_scroll_content_width_px(f32::INFINITY), 0.0);
    assert_eq!(nav_scroll_content_width_px(-10.0), 0.0);
    assert_eq!(nav_scroll_content_width_px(0.0), 0.0);
    assert_eq!(nav_scroll_content_width_px(12.0), 0.0);
    assert_eq!(nav_scroll_content_width_px(16.0), 0.0);
    assert!((nav_scroll_content_width_px(279.0) - 263.0).abs() < 0.01);

    assert!((nav_scroll_content_padding_right_px(f32::NAN) - 16.0).abs() < 0.01);
    assert!((nav_scroll_content_padding_right_px(-4.0) - 16.0).abs() < 0.01);
    assert!((nav_scroll_content_padding_right_px(0.0) - 16.0).abs() < 0.01);
    assert!((nav_scroll_content_padding_right_px(8.0) - 24.0).abs() < 0.01);
}

#[test]
fn virtual_thumbnail_grid_spacers_preserve_exact_total_row_height_across_columns() {
    use super::virtual_thumbnail_grid_spacers;

    let stride = 192.0_f32;
    for cols in 1..=4 {
        for total_pages in [1_usize, 7, 10, 200] {
            let total_rows = total_pages.div_ceil(cols);
            let expected_total_h = (total_rows as f32) * stride;

            let start_row = total_rows / 3;
            let end_row = ((start_row + 3).min(total_rows)).max(start_row + 1);
            let visible = (start_row * cols)..(end_row * cols).min(total_pages);
            let (top, bottom) = virtual_thumbnail_grid_spacers(total_pages, &visible, stride, cols);
            let rendered_h = ((end_row - start_row) as f32) * stride;
            assert!(
                (top + rendered_h + bottom - expected_total_h).abs() < 0.1,
                "cols={cols}, total_pages={total_pages}: top={top}, rendered={rendered_h}, bottom={bottom}, expected={expected_total_h}"
            );
        }
    }

    // Empty range at row 2 leaves top + bottom == total height.
    let (top_empty, bottom_empty) = virtual_thumbnail_grid_spacers(10, &(6..6), stride, 3);
    assert!((top_empty - 2.0 * stride).abs() < 0.01);
    assert!((bottom_empty - 2.0 * stride).abs() < 0.01);

    // Edge cases: zero pages, non-positive/NaN stride, and zero columns.
    assert_eq!(
        virtual_thumbnail_grid_spacers(0, &(0..0), stride, 3),
        (0.0, 0.0)
    );
    assert_eq!(
        virtual_thumbnail_grid_spacers(10, &(0..3), 0.0, 3),
        (0.0, 0.0)
    );
    assert_eq!(
        virtual_thumbnail_grid_spacers(10, &(0..3), f32::NAN, 3),
        (0.0, 0.0)
    );
    assert_eq!(
        virtual_thumbnail_grid_spacers(5, &(2..4), stride, 0),
        (2.0 * stride, stride)
    );
}

#[test]
fn ribbon_layout_specs_cover_every_non_backstage_group_and_slot_across_all_14_locales() {
    use std::collections::BTreeSet;

    use rocx_commands::{RIBBON_TABS, slot_descriptor};
    use rocx_i18n::{Locale, catalog};

    use super::{RibbonItemSpec, collect_spec_referenced_slots, ribbon_group_layout_spec};
    use crate::chrome_router::ribbon_group_dialog_launcher;

    fn collect_dropdown_label_keys(specs: &[RibbonItemSpec], keys: &mut Vec<&'static str>) {
        for spec in specs {
            match spec {
                RibbonItemSpec::Slot(_) => {}
                RibbonItemSpec::Dropdown { label_key, .. }
                | RibbonItemSpec::CompactDropdown { label_key, .. } => {
                    keys.push(*label_key);
                }
                RibbonItemSpec::TwoRows { top, bottom } => {
                    collect_dropdown_label_keys(top, keys);
                    collect_dropdown_label_keys(bottom, keys);
                }
            }
        }
    }

    let mut dropdown_label_keys = Vec::new();
    for tab in RIBBON_TABS {
        if tab.is_backstage {
            continue;
        }
        for grp in tab.groups {
            let specs = ribbon_group_layout_spec(grp.id)
                .unwrap_or_else(|| panic!("missing layout spec for group `{}`", grp.id));
            let mut covered = BTreeSet::new();
            collect_spec_referenced_slots(specs, &mut covered);

            for &sid in &covered {
                assert!(
                    slot_descriptor(sid).is_some(),
                    "layout spec for `{}` references unknown slot `{sid}`",
                    grp.id
                );
            }

            if let Some(launcher) = ribbon_group_dialog_launcher(grp.id) {
                covered.insert(launcher.slot_id);
            }

            for &slot_id in grp.slots {
                assert!(
                    covered.contains(slot_id),
                    "slot `{slot_id}` in group `{}` is neither in its layout spec nor its dialog launcher",
                    grp.id
                );
            }
            collect_dropdown_label_keys(specs, &mut dropdown_label_keys);
        }
    }

    assert!(!dropdown_label_keys.is_empty());
    for loc in Locale::ALL {
        let cat = catalog(loc);
        for &key in &dropdown_label_keys {
            let translated = cat.translate(key);
            assert!(
                !translated.trim().is_empty() && !translated.starts_with("??"),
                "missing translation for `{key}` in locale `{loc:?}`: `{translated}`"
            );
        }
    }
}

#[test]
fn grouped_dropdown_state_two_row_split_and_launcher_icon_handle_edge_cases() {
    use gpui_kit::assets::IconName;
    use rocx_commands::{SlotState, slot_descriptor};

    use super::{
        ProjectedSlot, RibbonMenuEntry, grouped_dropdown_state, ribbon_launcher_icon,
        split_slots_into_two_rows,
    };

    let make_slot = |id: &'static str, enabled: bool, active: bool| ProjectedSlot {
        descriptor: slot_descriptor(id).expect("valid slot"),
        label: id.to_owned(),
        tooltip: None,
        state: SlotState {
            enabled,
            active,
            reason_key: None,
            disabled_reason: String::new(),
        },
    };

    assert_eq!(grouped_dropdown_state(&[], &[]), (false, false));

    let entries = [
        RibbonMenuEntry::Slot("insert.pageBreak"),
        RibbonMenuEntry::Separator,
        RibbonMenuEntry::Slot("insert.sectionBreakNextPage"),
    ];
    let all_disabled = vec![
        make_slot("insert.pageBreak", false, false),
        make_slot("insert.sectionBreakNextPage", false, false),
    ];
    assert_eq!(
        grouped_dropdown_state(&entries, &all_disabled),
        (false, false)
    );

    let mixed = vec![
        make_slot("insert.pageBreak", false, false),
        make_slot("insert.sectionBreakNextPage", true, true),
    ];
    assert_eq!(grouped_dropdown_state(&entries, &mixed), (true, true));

    let missing = vec![make_slot("edit.copy", true, true)];
    assert_eq!(grouped_dropdown_state(&entries, &missing), (false, false));

    assert_eq!(split_slots_into_two_rows(0), (0, 0));
    assert_eq!(split_slots_into_two_rows(1), (1, 0));
    assert_eq!(split_slots_into_two_rows(2), (1, 1));
    assert_eq!(split_slots_into_two_rows(3), (2, 1));
    assert_eq!(split_slots_into_two_rows(4), (2, 2));
    assert_eq!(split_slots_into_two_rows(5), (3, 2));

    assert_eq!(
        ribbon_launcher_icon(false),
        IconName::SquareArrowOutDownRight
    );
    assert_eq!(ribbon_launcher_icon(true), IconName::SquareArrowOutDownLeft);
}

#[test]
fn selected_ribbon_tab_index_only_selects_file_when_backstage_is_open() {
    use crate::chrome_router::{HostChromeRouter, RibbonTabHeader};
    use crate::state::DesktopChromeState;

    let session = test_session_with_doc();
    let chrome = DesktopChromeState::from_settings(&DesktopSettings::default());
    let headers = HostChromeRouter::visible_ribbon_tab_headers_for_chrome(&session, &chrome);

    let file_ix = headers
        .iter()
        .position(|t| t.id == "file")
        .expect("file tab");
    let home_ix = headers
        .iter()
        .position(|t| t.id == "home")
        .expect("home tab");
    let view_ix = headers
        .iter()
        .position(|t| t.id == "view")
        .expect("view tab");
    assert_eq!(file_ix, 0);
    assert!(headers[file_ix].is_backstage);

    // Normal editing on Home: Home is selected, File is not.
    assert_eq!(
        super::selected_ribbon_tab_index(&headers, "home", false),
        Some(home_ix)
    );
    assert_eq!(super::active_strip_tab_id(&headers, "home"), Some("home"));

    // Clicking File opens Backstage: File becomes the selected tab while active strip tab stays intact.
    assert_eq!(
        super::selected_ribbon_tab_index(&headers, "view", true),
        Some(file_ix)
    );
    assert_eq!(super::active_strip_tab_id(&headers, "view"), Some("view"));

    // Closing Backstage restores selection to View.
    assert_eq!(
        super::selected_ribbon_tab_index(&headers, "view", false),
        Some(view_ix)
    );

    // Even if active_ribbon_tab is "file" while Backstage is closed, File must not be selected.
    assert_eq!(
        super::selected_ribbon_tab_index(&headers, "file", false),
        Some(home_ix)
    );
    assert_eq!(super::active_strip_tab_id(&headers, "file"), Some("home"));

    // Hidden/unknown contextual tab falls back to the first non-backstage tab ("home").
    assert_eq!(
        super::selected_ribbon_tab_index(&headers, "table", false),
        Some(home_ix)
    );
    assert_eq!(super::active_strip_tab_id(&headers, "table"), Some("home"));

    // Edge case: backstage-only headers.
    let backstage_only = [RibbonTabHeader {
        id: "file",
        label: "File".to_owned(),
        is_backstage: true,
    }];
    assert_eq!(
        super::selected_ribbon_tab_index(&backstage_only, "home", false),
        None
    );
    assert_eq!(
        super::selected_ribbon_tab_index(&backstage_only, "home", true),
        Some(0)
    );
    assert_eq!(super::active_strip_tab_id(&backstage_only, "home"), None);

    // Edge case: empty headers.
    assert_eq!(super::selected_ribbon_tab_index(&[], "home", false), None);
    assert_eq!(super::selected_ribbon_tab_index(&[], "home", true), None);
    assert_eq!(super::active_strip_tab_id(&[], "home"), None);
}
