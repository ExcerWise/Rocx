use super::*;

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
    assert_eq!(Locale::ALL.len(), 34);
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
    let payload_unrestricted =
        super::super::backstage_update_template_payload(&profile, &unrestricted);
    assert_eq!(payload_unrestricted["confirm"], json!(true));
    assert!(payload_unrestricted.get("templatesDir").is_some());

    let confined = PathSandbox::confined(vec![allowed_root], Vec::new());
    let payload_confined = super::super::backstage_update_template_payload(&profile, &confined);
    assert_eq!(payload_confined["confirm"], json!(true));
    assert!(payload_confined.get("templatesDir").is_none());

    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn side_pane_logical_divider_edges_mirror_cleanly_for_rtl() {
    assert_eq!(
        super::super::SidePaneLogicalDividerEdge::for_panel(crate::state::ActivePanel::None),
        None
    );
    assert_eq!(
        super::super::SidePaneLogicalDividerEdge::for_panel(crate::state::ActivePanel::Navigation),
        Some(super::super::SidePaneLogicalDividerEdge::End)
    );
    assert_eq!(
        super::super::SidePaneLogicalDividerEdge::for_panel(crate::state::ActivePanel::Styles),
        Some(super::super::SidePaneLogicalDividerEdge::Start)
    );
    assert_eq!(
        super::super::SidePaneLogicalDividerEdge::for_panel(
            crate::state::ActivePanel::StyleInspector
        ),
        Some(super::super::SidePaneLogicalDividerEdge::Start)
    );
    assert_eq!(
        super::super::SidePaneLogicalDividerEdge::for_panel(crate::state::ActivePanel::Comments),
        Some(super::super::SidePaneLogicalDividerEdge::Start)
    );
    assert_eq!(
        super::super::SidePaneLogicalDividerEdge::for_panel(crate::state::ActivePanel::Reviewing),
        Some(super::super::SidePaneLogicalDividerEdge::Start)
    );
    assert_eq!(
        super::super::SidePaneLogicalDividerEdge::for_panel(
            crate::state::ActivePanel::VersionHistory
        ),
        Some(super::super::SidePaneLogicalDividerEdge::Start)
    );
    assert_eq!(
        super::super::SidePaneLogicalDividerEdge::for_panel(
            crate::state::ActivePanel::ImageSettings
        ),
        Some(super::super::SidePaneLogicalDividerEdge::Start)
    );
    assert_eq!(
        super::super::SidePaneLogicalDividerEdge::for_panel(
            crate::state::ActivePanel::TableSettings
        ),
        Some(super::super::SidePaneLogicalDividerEdge::Start)
    );
}

struct MockEditionToolsHooks;

impl crate::launcher::EditionHooks for MockEditionToolsHooks {
    fn ui_actions(
        &self,
        _session: &EditorSession,
        _profile: &ProfilePaths,
    ) -> Vec<crate::launcher::EditionActionDescriptor> {
        vec![
            crate::launcher::EditionActionDescriptor {
                id: "pro.exportPdfA".to_owned(),
                label: "Export PDF/A".to_owned(),
                description: "Archival PDF/A export".to_owned(),
                category: crate::launcher::EditionActionCategory::Export,
                submit_label: "Export".to_owned(),
                fields: Vec::new(),
            },
            crate::launcher::EditionActionDescriptor {
                id: "pro.signDocument".to_owned(),
                label: "Digital Signature".to_owned(),
                description: "Sign document".to_owned(),
                category: crate::launcher::EditionActionCategory::Security,
                submit_label: "Sign".to_owned(),
                fields: Vec::new(),
            },
            crate::launcher::EditionActionDescriptor {
                id: "pro.classifyDocument".to_owned(),
                label: "Sensitivity Label".to_owned(),
                description: "Apply label".to_owned(),
                category: crate::launcher::EditionActionCategory::Governance,
                submit_label: "Apply".to_owned(),
                fields: Vec::new(),
            },
        ]
    }

    fn tools_menu_actions(
        &self,
        _session: &EditorSession,
    ) -> Vec<crate::launcher::EditionActionDescriptor> {
        vec![
            crate::launcher::EditionActionDescriptor {
                id: "pro.signDocument".to_owned(),
                label: "Digital Signature (duplicate)".to_owned(),
                description: String::new(),
                category: crate::launcher::EditionActionCategory::Security,
                submit_label: "Sign".to_owned(),
                fields: Vec::new(),
            },
            crate::launcher::EditionActionDescriptor {
                id: "pro.smartAssembly".to_owned(),
                label: "Smart Document Assembly".to_owned(),
                description: "Assemble from clauses".to_owned(),
                category: crate::launcher::EditionActionCategory::Governance,
                submit_label: "Open".to_owned(),
                fields: Vec::new(),
            },
        ]
    }
}

#[test]
fn tools_ribbon_tab_edition_actions_and_backstage_export_partitioning() {
    use std::sync::Arc;

    use crate::launcher::EditionActionCategory;
    use crate::state::DocumentWindowState;

    let session = test_session_with_doc();
    let profile = ProfilePaths::from_root(std::env::temp_dir().join("rocx-edition-split-test"));
    let mut state = DocumentWindowState::from_startup(
        session,
        profile,
        DesktopSettings::default(),
        rocx_store::TemplateUpdateOutcome::NoAttachedTemplate,
        false,
    );

    // Community hooks expose neither backstage exports nor tools ribbon edition actions.
    assert!(super::super::collect_backstage_export_edition_actions(&state).is_empty());
    assert!(super::super::collect_ribbon_tools_edition_actions(&state).is_empty());

    state.edition_hooks = Arc::new(MockEditionToolsHooks);

    let export_actions = super::super::collect_backstage_export_edition_actions(&state);
    let export_ids: Vec<&str> = export_actions.iter().map(|a| a.id.as_str()).collect();
    assert_eq!(export_ids, vec!["pro.exportPdfA"]);

    let tools_actions = super::super::collect_ribbon_tools_edition_actions(&state);
    let tools_ids: Vec<&str> = tools_actions.iter().map(|a| a.id.as_str()).collect();
    assert_eq!(
        tools_ids,
        vec![
            "pro.signDocument",
            "pro.classifyDocument",
            "pro.smartAssembly",
        ]
    );
    assert_eq!(tools_actions[0].label, "Digital Signature");

    let export_icon = super::super::edition_action_icon(EditionActionCategory::Export);
    let sec_icon = super::super::edition_action_icon(EditionActionCategory::Security);
    let gov_icon = super::super::edition_action_icon(EditionActionCategory::Governance);
    assert_ne!(export_icon, sec_icon);
    assert_ne!(sec_icon, gov_icon);
    assert_ne!(export_icon, gov_icon);
}

#[test]
fn backstage_export_format_slots_section_toggles_gutters_and_tools_launchers() {
    use crate::chrome_router::ribbon_group_dialog_launcher;
    use crate::state::BackstageSection;

    let pdf_only = super::super::collect_backstage_export_format_slots(false);
    assert_eq!(pdf_only, vec![("file.exportPdf", "toolbar.exportPdf")]);

    let all_formats = super::super::collect_backstage_export_format_slots(true);
    assert_eq!(all_formats.len(), 9);
    assert_eq!(all_formats[0], ("file.exportPdf", "toolbar.exportPdf"));
    for &(slot_id, label_key) in &all_formats {
        assert!(
            rocx_commands::slot_descriptor(slot_id).is_some(),
            "missing slot descriptor for `{slot_id}`"
        );
        for locale in Locale::ALL {
            let label = catalog(locale).translate(label_key);
            assert!(
                !label.starts_with("??") && !label.trim().is_empty(),
                "missing translation `{label_key}` in `{}`",
                locale.bcp47_tag()
            );
        }
    }

    assert_eq!(
        super::super::toggle_backstage_export_section(BackstageSection::Overview),
        BackstageSection::Export
    );
    assert_eq!(
        super::super::toggle_backstage_export_section(BackstageSection::Export),
        BackstageSection::Overview
    );

    const {
        assert!(super::super::BACKSTAGE_RAIL_WIDTH_PX >= 240.0);
    }
    assert!(
        super::super::nav_scroll_content_padding_right_px(super::super::BACKSTAGE_RAIL_PAD_X_PX)
            >= super::super::BACKSTAGE_RAIL_PAD_X_PX + super::super::NAV_SCROLLBAR_GUTTER_PX
    );
    assert!(
        super::super::nav_scroll_content_padding_right_px(super::super::BACKSTAGE_PANEL_PAD_X_PX)
            >= super::super::BACKSTAGE_PANEL_PAD_X_PX + super::super::NAV_SCROLLBAR_GUTTER_PX
    );

    let session = test_session_with_doc();
    let chrome = DesktopChromeState::from_settings(&DesktopSettings::default());
    let tabs = visible_ribbon_tabs(&session, &chrome);
    let ids: Vec<&str> = tabs.iter().map(|t| t.id).collect();
    let rev_idx = ids.iter().position(|id| *id == "review").unwrap();
    let tools_idx = ids.iter().position(|id| *id == "tools").unwrap();
    let view_idx = ids.iter().position(|id| *id == "view").unwrap();
    assert_eq!(tools_idx, rev_idx + 1);
    assert_eq!(view_idx, tools_idx + 1);

    assert!(ribbon_group_dialog_launcher("review.proofing").is_none());
    assert_eq!(
        ribbon_group_dialog_launcher("tools.proofing").map(|t| t.slot_id),
        Some("tools.spelling")
    );
    assert_eq!(
        ribbon_group_dialog_launcher("tools.master").map(|t| t.slot_id),
        Some("master.manage")
    );
    assert_eq!(
        ribbon_group_dialog_launcher("tools.settings").map(|t| t.slot_id),
        Some("app.settings")
    );
}
