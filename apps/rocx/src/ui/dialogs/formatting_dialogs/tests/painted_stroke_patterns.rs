use super::*;

#[test]
fn painted_stroke_patterns_and_dialog_preset_helpers_are_distinct() {
    use super::super::{
        InsertTableBorderPreset, border_style_stroke_pattern, insert_table_border_preset_icon,
        line_stroke_geometry, shape_dash_stroke_pattern, tab_leader_stroke_pattern,
        underline_stroke_pattern,
    };
    use gpui_kit::assets::IconName;
    use rocx_contracts::ShapeStrokeDash;
    use std::collections::BTreeSet;

    // Underline styles: "none" is None (uses Ban icon), the 5 line styles map to 5 distinct patterns.
    assert_eq!(underline_stroke_pattern("none"), None);
    let ul_patterns: Vec<_> = ["single", "double", "thick", "dotted", "dash"]
        .into_iter()
        .map(|s| underline_stroke_pattern(s).expect("line pattern"))
        .collect();
    let ul_set: BTreeSet<_> = ul_patterns.iter().copied().collect();
    assert_eq!(ul_set.len(), 5);

    // Border styles: all 5 map to 5 distinct patterns.
    let bdr_patterns: Vec<_> = ["single", "double", "dashed", "dotted", "thick"]
        .into_iter()
        .map(border_style_stroke_pattern)
        .collect();
    let bdr_set: BTreeSet<_> = bdr_patterns.iter().copied().collect();
    assert_eq!(bdr_set.len(), 5);

    // Tab leaders: "none" is None, dot/hyphen/underscore map to 3 distinct patterns.
    assert_eq!(tab_leader_stroke_pattern("none"), None);
    let ldr_patterns: Vec<_> = ["dot", "hyphen", "underscore"]
        .into_iter()
        .map(|s| tab_leader_stroke_pattern(s).expect("leader pattern"))
        .collect();
    let ldr_set: BTreeSet<_> = ldr_patterns.iter().copied().collect();
    assert_eq!(ldr_set.len(), 3);

    // Shape stroke dashes: all 4 map to 4 distinct patterns.
    let shp_patterns: Vec<_> = [
        ShapeStrokeDash::Solid,
        ShapeStrokeDash::Dash,
        ShapeStrokeDash::Dot,
        ShapeStrokeDash::DashDot,
    ]
    .into_iter()
    .map(shape_dash_stroke_pattern)
    .collect();
    let shp_set: BTreeSet<_> = shp_patterns.iter().copied().collect();
    assert_eq!(shp_set.len(), 4);

    // Every LineStrokePattern variant produces distinct visual geometry.
    let all_patterns = [
        border_style_stroke_pattern("single"),
        border_style_stroke_pattern("double"),
        border_style_stroke_pattern("thick"),
        border_style_stroke_pattern("dashed"),
        border_style_stroke_pattern("dotted"),
        shape_dash_stroke_pattern(ShapeStrokeDash::DashDot),
        tab_leader_stroke_pattern("underscore").unwrap(),
    ];
    let geom_set: BTreeSet<_> = all_patterns
        .into_iter()
        .map(|p| {
            let g = line_stroke_geometry(p);
            format!("{g:?}")
        })
        .collect();
    assert_eq!(geom_set.len(), 7);

    // Insert table border presets map to distinct icons.
    let i_all = insert_table_border_preset_icon(InsertTableBorderPreset::All);
    let i_box = insert_table_border_preset_icon(InsertTableBorderPreset::Box);
    let i_none = insert_table_border_preset_icon(InsertTableBorderPreset::None);
    assert_eq!(i_all, IconName::Grid2x2);
    assert_eq!(i_box, IconName::Square);
    assert_eq!(i_none, IconName::Ban);
    assert_ne!(i_all, i_box);
    assert_ne!(i_box, i_none);
}

#[test]
fn table_sort_and_convert_dialog_states_hydrate_validate_and_emit_commands() {
    use rocx_contracts::{TableSortDirection, TableSortType};
    use rocx_store::{StoryScope, TransactionOptions, TreeDocOp};

    use super::super::{ConvertSeparatorKind, ConvertTextTableDialogState, TableSortDialogState};

    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    let part_id = session.package().main_part_id().clone();
    let p0 = session.store().body().index().paragraphs()[0];
    session
        .transact_story(
            StoryScope::Body,
            [
                TreeDocOp::InsertText {
                    paragraph_id: p0,
                    offset: 0,
                    text: "Item\tQty".to_owned(),
                },
                TreeDocOp::SplitParagraph {
                    paragraph_id: p0,
                    offset: "Item\tQty".len(),
                    tail_style_id: None,
                },
            ],
            TransactionOptions::interactive(),
        )
        .unwrap();
    let p1 = session.store().body().index().paragraphs()[1];
    session
        .transact_story(
            StoryScope::Body,
            [TreeDocOp::InsertText {
                paragraph_id: p1,
                offset: 0,
                text: "Book\t3\tExtra".to_owned(),
            }],
            TransactionOptions::interactive(),
        )
        .unwrap();
    session
        .set_selection(
            rocx_commands::DocumentSelection::new(
                StoryScope::Body,
                rocx_layout::CaretPosition {
                    part_id: part_id.clone(),
                    paragraph_id: p0,
                    utf16_offset: 0,
                },
                rocx_layout::CaretPosition {
                    part_id,
                    paragraph_id: p1,
                    utf16_offset: 12,
                },
            )
            .unwrap(),
        )
        .unwrap();

    let cat = rocx_i18n::catalog(rocx_i18n::Locale::En);
    let mut ctt = ConvertTextTableDialogState::from_session(&session, false);
    assert_eq!(ctt.separator_kind, ConvertSeparatorKind::Tab);
    assert_eq!(ctt.detected_rows, 2);
    assert_eq!(ctt.detected_cols, 3);
    ctt.separator_kind = ConvertSeparatorKind::Paragraph;
    ctt.sync_auto_columns_and_preview();
    assert_eq!(ctt.detected_rows, 2);
    assert_eq!(ctt.detected_cols, 1);
    ctt.column_count_text = "2".to_owned();
    ctt.recompute_preview();
    assert_eq!(ctt.detected_rows, 1);
    assert_eq!(ctt.detected_cols, 2);

    ctt.separator_kind = ConvertSeparatorKind::Other;
    ctt.custom_char_text = String::new();
    assert!(ctt.to_command(cat).is_err());
    ctt.custom_char_text = ";".to_owned();
    ctt.separator_kind = ConvertSeparatorKind::Tab;
    ctt.sync_auto_columns_and_preview();
    let conv_cmd = ctt.to_command(cat).expect("valid convertTextToTable cmd");
    assert_eq!(conv_cmd.command.as_str(), "table.convertTextToTable");
    session.execute_command(conv_cmd).expect("convert runs");

    let mut sort_st = TableSortDialogState::from_session(&session);
    assert_eq!(sort_st.column_count, 3);
    sort_st.has_header_row = true;
    sort_st.case_sensitive = true;
    assert_eq!(sort_st.column_label(0, cat), "Item");
    sort_st.add_level();
    sort_st.add_level();
    assert_eq!(sort_st.active_levels, 3);
    sort_st.remove_level();
    assert_eq!(sort_st.active_levels, 2);
    sort_st.keys[1].sort_type = TableSortType::Number;
    sort_st.keys[1].direction = TableSortDirection::Descending;
    let sort_cmd = sort_st.to_command(cat).expect("valid table.sort cmd");
    assert_eq!(sort_cmd.command.as_str(), "table.sort");
    session.execute_command(sort_cmd).expect("sort runs");

    let to_text_st = ConvertTextTableDialogState::from_session(&session, true);
    let to_text_cmd = to_text_st
        .to_command(cat)
        .expect("valid convertTableToText cmd");
    assert_eq!(to_text_cmd.command.as_str(), "table.convertTableToText");
    session
        .execute_command(to_text_cmd)
        .expect("convert back runs");
}

#[test]
fn multilevel_list_dialog_state_presets_levels_preview_and_routing() {
    use gpui_kit::assets::IconName;

    use crate::chrome_router::dialog_for_slot;
    use crate::state::ActiveDialog;
    use crate::ui::dialogs::formatting_dialogs::MultilevelListDialogState;
    use crate::ui::dialogs::steppers_previews::build_multilevel_list_preview_spec;
    use crate::ui::slot_widgets::slot_icon;

    assert_eq!(
        dialog_for_slot("paragraph.multilevelList"),
        Some(ActiveDialog::MultilevelList)
    );
    assert_eq!(slot_icon("paragraph.multilevelList"), IconName::ListTree);
    assert_eq!(
        slot_icon("paragraph.chapterNumbering"),
        IconName::BookOpenText
    );
    assert_eq!(
        slot_icon("paragraph.restartNumbering"),
        IconName::ListRestart
    );
    assert_eq!(slot_icon("paragraph.continueNumbering"), IconName::ListEnd);

    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    let cat = rocx_i18n::catalog(rocx_i18n::Locale::En);
    let mut st = MultilevelListDialogState::from_session(&session);
    st.apply_preset("headingChapter");
    assert!(!st.apply_to_selection);
    assert_eq!(st.levels[0].linked_style_id.as_deref(), Some("Heading1"));
    assert_eq!(st.levels[1].linked_style_id.as_deref(), Some("Heading2"));

    st.select_level(1);
    assert_eq!(st.active_level, 1);
    assert_eq!(st.lvl_text_input, "%1.%2");
    st.start_at_text = "3".to_owned();
    st.list_style_name = "My Chapter List".to_owned();

    let preview = build_multilevel_list_preview_spec(&st);
    assert_eq!(preview.active_level, 1);
    assert_eq!(preview.rows[0].marker, "1");
    assert_eq!(preview.rows[1].marker, "1.3");

    let cmd = st.to_command(cat).expect("valid multilevel command");
    assert_eq!(cmd.command.as_str(), "list.multilevel");
    assert_eq!(cmd.params["styleId"], "MyChapterList");
    session.execute_command(cmd).expect("executes cleanly");
}

#[test]
fn multilevel_dialog_reopen_anonymous_vs_named_list_style() {
    use crate::ui::dialogs::formatting_dialogs::MultilevelListDialogState;
    use rocx_store::{StyleKind, list_styles};

    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    let cat = rocx_i18n::catalog(rocx_i18n::Locale::En);

    // 1. Apply an anonymous preset (decimalOutline with w:name="Decimal Outline" and no styleId).
    session
        .execute_command(CommandRequest::new(
            CommandId::new("list.multilevel").unwrap(),
            json!({ "preset": "decimalOutline", "applyToSelection": true }),
        ))
        .expect("apply anonymous preset");

    // Reopening on that anonymous list must NOT populate list_style_name or synthesize a numbering style.
    let reopened_anon = MultilevelListDialogState::from_session(&session);
    assert!(
        reopened_anon.list_style_name.is_empty(),
        "anonymous preset reopen must leave list_style_name empty, got {:?}",
        reopened_anon.list_style_name
    );
    let reconfirm_cmd = reopened_anon.to_command(cat).expect("reconfirm anon");
    assert!(
        reconfirm_cmd.params.get("styleId").is_none(),
        "reconfirming anonymous list must not emit styleId"
    );
    session
        .execute_command(reconfirm_cmd)
        .expect("reconfirm executes");
    assert!(
        !list_styles(session.package())
            .iter()
            .any(|s| s.kind == StyleKind::Numbering),
        "reconfirming anonymous list must not create any <w:style w:type=\"numbering\">"
    );

    // 2. Apply a named list style and reopen -> must preserve name and styleId.
    let mut named_st = MultilevelListDialogState::from_session(&session);
    named_st.apply_preset("legal");
    named_st.list_style_name = "Corporate Legal".to_owned();
    let named_cmd = named_st.to_command(cat).expect("named cmd");
    assert_eq!(named_cmd.params["styleId"], "CorporateLegal");
    session
        .execute_command(named_cmd)
        .expect("apply named list");

    let reopened_named = MultilevelListDialogState::from_session(&session);
    assert_eq!(reopened_named.list_style_name, "Corporate Legal");
    let reconfirm_named = reopened_named.to_command(cat).expect("reconfirm named");
    assert_eq!(reconfirm_named.params["styleId"], "CorporateLegal");
}

#[test]
fn caption_tof_and_cross_reference_dialog_states_preview_validate_and_route() {
    use gpui_kit::assets::IconName;

    use crate::chrome_router::dialog_for_slot;
    use crate::state::ActiveDialog;
    use crate::ui::dialogs::formatting_dialogs::{
        CaptionDialogState, CaptionLabelKind, CrossReferenceDialogState, TableOfFiguresDialogState,
    };
    use crate::ui::keytips::ribbon_slot_keytip;
    use crate::ui::slot_widgets::slot_icon;

    assert_eq!(
        dialog_for_slot("insert.caption"),
        Some(ActiveDialog::Caption)
    );
    assert_eq!(
        dialog_for_slot("insert.tableOfFigures"),
        Some(ActiveDialog::TableOfFigures)
    );
    assert_eq!(
        dialog_for_slot("insert.crossReference"),
        Some(ActiveDialog::CrossReference)
    );
    assert_eq!(slot_icon("insert.caption"), IconName::Tag);
    assert_eq!(
        slot_icon("insert.tableOfFigures"),
        IconName::TableOfContents
    );
    assert_eq!(slot_icon("insert.crossReference"), IconName::Link2);
    assert_eq!(slot_icon("fields.updateAll"), IconName::RotateCw);
    assert_eq!(
        ribbon_slot_keytip("references", "insert.caption"),
        Some("C")
    );
    assert_eq!(
        ribbon_slot_keytip("references", "insert.tableOfFigures"),
        Some("G")
    );
    assert_eq!(
        ribbon_slot_keytip("references", "insert.crossReference"),
        Some("R")
    );
    assert_eq!(
        ribbon_slot_keytip("references", "fields.updateAll"),
        Some("U")
    );

    let cat = rocx_i18n::catalog(rocx_i18n::Locale::En);
    let tpl = rocx_store::embedded_default_normal_dotx();
    let pkg = rocx_store::new_document_from_template(&tpl, None, true).unwrap();
    let mut session = EditorSession::from_package(pkg, None, SessionConfig::default()).unwrap();

    let mut cap = CaptionDialogState::from_session(&mut session);
    cap.caption_text = "Architecture".to_owned();
    assert_eq!(cap.preview_text(), "Figure 1: Architecture");
    cap.include_chapter_number = true;
    assert_eq!(cap.preview_text(), "Figure 1-1: Architecture");
    cap.label_kind = CaptionLabelKind::Custom;
    cap.custom_label = String::new();
    assert!(cap.to_command(cat).is_err());
    cap.custom_label = "Chart".to_owned();
    let cap_cmd = cap.to_command(cat).expect("valid custom caption");
    session.execute_command(cap_cmd).expect("insert caption");

    let mut tof = TableOfFiguresDialogState::from_session(&mut session);
    assert!(tof.available_labels.contains(&"Chart".to_owned()));
    tof.selected_label = "Chart".to_owned();
    tof.include_label_and_number = false;
    let tof_cmd = tof.to_command().expect("valid tof cmd");
    session.execute_command(tof_cmd).expect("insert tof");

    let mut xref = CrossReferenceDialogState::from_session(&mut session);
    xref.set_target_kind("caption", &mut session);
    assert_eq!(xref.targets.len(), 1);
    assert_eq!(xref.selected_index, Some(0));
    assert!(
        xref.valid_insert_as_options()
            .iter()
            .any(|(id, _)| *id == "labelAndNumber")
    );
    xref.insert_as = "labelAndNumber".to_owned();
    let xref_cmd = xref.to_command(cat).expect("valid xref cmd");
    session.execute_command(xref_cmd).expect("insert xref");
    xref.selected_index = None;
    assert!(xref.to_command(cat).is_err());
}

#[test]
fn mark_index_entry_dialog_prefills_validates_and_builds_commands() {
    use crate::ui::dialogs::formatting_dialogs::{IndexEntryOptionMode, MarkIndexEntryDialogState};

    let cat = rocx_i18n::catalog(rocx_i18n::Locale::En);
    let tpl = rocx_store::embedded_default_normal_dotx();
    let pkg = rocx_store::new_document_from_template(&tpl, None, true).unwrap();
    let mut session = EditorSession::from_package(pkg, None, SessionConfig::default()).unwrap();

    session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.insertText").unwrap(),
            json!({ "text": "Lexical Analysis" }),
        ))
        .unwrap();
    let p0 = session.ordered_selection().start.paragraph_id;
    let part_id = session.package().main_part_id().clone();
    session
        .execute_command(CommandRequest::new(
            CommandId::new("insert.bookmark").unwrap(),
            json!({ "name": "LexRange" }),
        ))
        .unwrap();
    session
        .set_selection(
            rocx_commands::DocumentSelection::new(
                rocx_store::StoryScope::Body,
                rocx_layout::CaretPosition {
                    part_id: part_id.clone(),
                    paragraph_id: p0,
                    utf16_offset: 0,
                },
                rocx_layout::CaretPosition {
                    part_id,
                    paragraph_id: p0,
                    utf16_offset: 7,
                },
            )
            .unwrap(),
        )
        .unwrap();

    let mut xe = MarkIndexEntryDialogState::from_session(&session);
    assert_eq!(xe.main_entry, "Lexical");
    assert!(xe.available_bookmarks.contains(&"LexRange".to_owned()));
    xe.bold_page = true;
    xe.italic_page = true;
    let mark_one = xe.to_command(false, cat).expect("valid single XE cmd");
    assert_eq!(mark_one.command.as_str(), "insert.markIndexEntry");
    assert_eq!(mark_one.params["markAll"], false);
    assert_eq!(mark_one.params["bold"], true);
    session.execute_command(mark_one).expect("execute XE");

    xe.option_mode = IndexEntryOptionMode::CrossReference;
    xe.cross_ref_text = "See ".to_owned();
    assert!(xe.to_command(false, cat).is_err());
    xe.cross_ref_text = "See Tokenizer".to_owned();
    let mark_all_cmd = xe.to_command(true, cat).expect("valid Mark All cmd");
    assert_eq!(mark_all_cmd.params["markAll"], true);
    assert_eq!(mark_all_cmd.params["crossRef"], "See Tokenizer");

    xe.option_mode = IndexEntryOptionMode::BookmarkRange;
    xe.selected_bookmark = None;
    assert!(xe.to_command(false, cat).is_err());
    xe.main_entry = String::new();
    assert!(xe.to_command(false, cat).is_err());
}

#[test]
fn mark_toc_entry_dialog_prefills_validates_and_dispatches_with_undo() {
    use rocx_commands::slot_state;
    use rocx_layout::fields::{FieldKind, parse_field_instruction};

    use crate::chrome_router::dialog_for_slot;
    use crate::state::ActiveDialog;
    use crate::ui::dialogs::formatting_dialogs::MarkTocEntryDialogState;
    use crate::ui::object_navigator::scan_body_field_instructions;

    assert_eq!(
        dialog_for_slot("insert.markTcEntry"),
        Some(ActiveDialog::MarkTocEntry)
    );

    let cat = rocx_i18n::catalog(rocx_i18n::Locale::En);
    let tpl = rocx_store::embedded_default_normal_dotx();
    let pkg = rocx_store::new_document_from_template(&tpl, None, true).unwrap();
    let mut session = EditorSession::from_package(pkg, None, SessionConfig::default()).unwrap();

    assert!(slot_state(&session, "insert.markTcEntry").enabled);

    // Collapsed caret prefills empty entry_text with identifier "C" and level 1.
    let collapsed = MarkTocEntryDialogState::from_session(&session);
    assert_eq!(collapsed.entry_text, "");
    assert_eq!(collapsed.identifier, "C");
    assert_eq!(collapsed.level, 1);
    assert!(collapsed.to_command(cat).is_err());

    session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.insertText").unwrap(),
            json!({ "text": "Executive Summary" }),
        ))
        .unwrap();
    let p0 = session.ordered_selection().start.paragraph_id;
    let part_id = session.package().main_part_id().clone();
    session
        .set_selection(
            rocx_commands::DocumentSelection::new(
                rocx_store::StoryScope::Body,
                rocx_layout::CaretPosition {
                    part_id: part_id.clone(),
                    paragraph_id: p0,
                    utf16_offset: 0,
                },
                rocx_layout::CaretPosition {
                    part_id,
                    paragraph_id: p0,
                    utf16_offset: 9,
                },
            )
            .unwrap(),
        )
        .unwrap();

    let mut tc = MarkTocEntryDialogState::from_session(&session);
    assert_eq!(tc.entry_text, "Executive");
    tc.step_level(false);
    assert_eq!(tc.level, 1);
    tc.set_level(3);
    assert_eq!(tc.level, 3);
    tc.step_level(true);
    assert_eq!(tc.level, 4);
    tc.set_level(99);
    assert_eq!(tc.level, 9);
    tc.set_level(2);

    tc.identifier = "12".to_owned();
    assert!(tc.to_command(cat).is_err());
    tc.identifier = String::new();
    assert!(tc.to_command(cat).is_err());
    tc.identifier = "f".to_owned();

    let cmd = tc.to_command(cat).expect("valid TC command");
    assert_eq!(cmd.command.as_str(), "insert.markTcEntry");
    assert_eq!(cmd.params["text"], "Executive");
    assert_eq!(cmd.params["level"], 2);
    assert_eq!(cmd.params["identifier"], "F");

    session.execute_command(cmd).expect("execute markTcEntry");
    let instrs = scan_body_field_instructions(session.package().main_part());
    assert!(instrs.iter().any(|(_, i)| matches!(
        parse_field_instruction(i),
        FieldKind::Tc { ref text, level: 2, identifier: Some(ref id), .. }
        if text == "Executive" && id == "F"
    )));

    let undo_change = session.undo().unwrap();
    assert!(undo_change.to_revision > undo_change.from_revision);
    let instrs_after_undo = scan_body_field_instructions(session.package().main_part());
    assert!(instrs_after_undo.is_empty());
}

#[test]
fn insert_index_dialog_routes_icons_keytips_previews_and_validates() {
    use gpui_kit::assets::IconName;

    use crate::chrome_router::dialog_for_slot;
    use crate::native_io::{FileDialogKind, file_filters_for_kind};
    use crate::state::ActiveDialog;
    use crate::ui::dialogs::formatting_dialogs::InsertIndexDialogState;
    use crate::ui::keytips::ribbon_slot_keytip;
    use crate::ui::slot_widgets::slot_icon;

    assert_eq!(
        dialog_for_slot("insert.markIndexEntry"),
        Some(ActiveDialog::MarkIndexEntry)
    );
    assert_eq!(
        dialog_for_slot("insert.index"),
        Some(ActiveDialog::InsertIndex)
    );
    assert_eq!(slot_icon("insert.markIndexEntry"), IconName::BookMarked);
    assert_eq!(slot_icon("insert.index"), IconName::ListTree);
    assert_eq!(slot_icon("index.applyConcordance"), IconName::ScanSearch);
    assert_eq!(
        ribbon_slot_keytip("references", "insert.markIndexEntry"),
        Some("M")
    );
    assert_eq!(ribbon_slot_keytip("references", "insert.index"), Some("X"));
    assert_eq!(
        ribbon_slot_keytip("references", "index.applyConcordance"),
        Some("A")
    );
    assert_eq!(
        file_filters_for_kind(FileDialogKind::Concordance)[0].extensions,
        &["txt", "tsv"]
    );

    let cat = rocx_i18n::catalog(rocx_i18n::Locale::En);
    let tpl = rocx_store::embedded_default_normal_dotx();
    let pkg = rocx_store::new_document_from_template(&tpl, None, true).unwrap();
    let mut session = EditorSession::from_package(pkg, None, SessionConfig::default()).unwrap();
    session
        .execute_command(CommandRequest::new(
            CommandId::new("insert.markIndexEntry").unwrap(),
            json!({ "mainEntry": "Lexical" }),
        ))
        .unwrap();

    let mut idx = InsertIndexDialogState::from_session(&mut session);
    assert_eq!(idx.columns_clamped(), 2);
    assert!(idx.preview_rows.iter().any(|r| r.is_heading));
    idx.heading_letter = false;
    idx.run_in = true;
    idx.columns_text = "3".to_owned();
    idx.recompute_preview();
    assert!(!idx.preview_rows.iter().any(|r| r.is_heading));
    assert!(idx.preview_rows.iter().any(|r| r.text.contains("Lexical")));

    idx.columns_text = "5".to_owned();
    assert!(idx.to_command(cat).is_err());
    idx.columns_text = "0".to_owned();
    assert!(idx.to_command(cat).is_err());
    idx.columns_text = "3".to_owned();
    let idx_cmd = idx.to_command(cat).expect("valid insert.index");
    assert_eq!(idx_cmd.command.as_str(), "insert.index");
    assert_eq!(idx_cmd.params["columns"], 3);
    assert_eq!(idx_cmd.params["runIn"], true);
    assert_eq!(idx_cmd.params["headingLetter"], false);
    session
        .execute_command(idx_cmd)
        .expect("execute insert.index");
}

#[test]
fn bibliography_dialogs_manage_sources_insert_citation_and_style_dropdown_roundtrip() {
    use gpui_kit::assets::IconName;

    use crate::chrome_router::dialog_for_slot;
    use crate::state::ActiveDialog;
    use crate::ui::dialogs::formatting_dialogs::{
        InsertCitationDialogState, ManageSourcesDialogState,
    };
    use crate::ui::keytips::ribbon_slot_keytip;
    use crate::ui::slot_widgets::slot_icon;

    assert_eq!(
        dialog_for_slot("bibliography.manageSources"),
        Some(ActiveDialog::ManageSources)
    );
    assert_eq!(
        dialog_for_slot("bibliography.insertCitation"),
        Some(ActiveDialog::InsertCitation)
    );
    assert_eq!(
        slot_icon("bibliography.insertCitation"),
        IconName::BookOpenText
    );
    assert_eq!(slot_icon("bibliography.manageSources"), IconName::BookOpen);
    assert_eq!(slot_icon("bibliography.style"), IconName::SwatchBook);
    assert_eq!(
        slot_icon("bibliography.insertBibliography"),
        IconName::TextQuote
    );
    assert_eq!(
        ribbon_slot_keytip("references", "bibliography.insertCitation"),
        Some("I")
    );
    assert_eq!(
        ribbon_slot_keytip("references", "bibliography.manageSources"),
        Some("S")
    );
    assert_eq!(
        ribbon_slot_keytip("references", "bibliography.style"),
        Some("Y")
    );
    assert_eq!(
        ribbon_slot_keytip("references", "bibliography.insertBibliography"),
        Some("B")
    );

    let cat = rocx_i18n::catalog(rocx_i18n::Locale::En);
    let tpl = rocx_store::embedded_default_normal_dotx();
    let pkg = rocx_store::new_document_from_template(&tpl, None, true).unwrap();
    let mut session = EditorSession::from_package(pkg, None, SessionConfig::default()).unwrap();

    let mut mgr = ManageSourcesDialogState::from_session(&session);
    assert!(mgr.upsert_command(cat).is_err(), "empty tag rejected");

    mgr.tag = "Knuth97".to_owned();
    mgr.source_type = rocx_store::BibSourceType::Book;
    mgr.title = "The Art of Computer Programming".to_owned();
    mgr.author_first = "Donald".to_owned();
    mgr.author_last = "Knuth".to_owned();
    mgr.year = "1997".to_owned();
    mgr.publisher = "Addison-Wesley".to_owned();
    mgr.url = "javascript:alert(1)".to_owned();
    assert!(mgr.upsert_command(cat).is_err(), "unsafe URL rejected");
    mgr.url = "https://example.org/taocp".to_owned();

    let (inline_apa, bib_apa) = mgr.live_previews();
    assert_eq!(inline_apa, "(Knuth, 1997)");
    assert!(bib_apa.contains("Knuth"));

    let up_cmd = mgr.upsert_command(cat).expect("valid upsert");
    session.execute_command(up_cmd).expect("upsert source");
    session
        .execute_command(ManageSourcesDialogState::set_style_command(
            rocx_contracts::CitationStyle::Ieee,
        ))
        .expect("set IEEE style");

    let mut cite = InsertCitationDialogState::from_session(&mut session);
    assert_eq!(cite.sources.len(), 1);
    assert_eq!(cite.selected_tag.as_deref(), Some("Knuth97"));
    cite.pages = "42".to_owned();
    assert_eq!(cite.live_preview(), "[1, p. 42]");

    let cite_cmd = cite.to_command(cat).expect("valid insertCitation");
    session
        .execute_command(cite_cmd)
        .expect("exec insertCitation");

    // Deleting from ManageSources removes the source cleanly.
    mgr.refresh_from_session(&session, Some("Knuth97"));
    assert_eq!(mgr.selected_style, rocx_contracts::CitationStyle::Ieee);
    let del_cmd = mgr.delete_selected_command().expect("delete cmd");
    session.execute_command(del_cmd).expect("exec delete");
    mgr.refresh_from_session(&session, None);
    assert!(mgr.sources.is_empty());
}

#[test]
fn manage_sources_preserves_multi_authors_and_insert_preview_skips_unknown_ieee_tags() {
    use crate::ui::dialogs::cmd_req;
    use crate::ui::dialogs::formatting_dialogs::{
        InsertCitationDialogState, ManageSourcesDialogState,
    };

    let cat = rocx_i18n::catalog(rocx_i18n::Locale::En);
    let tpl = rocx_store::embedded_default_normal_dotx();
    let pkg = rocx_store::new_document_from_template(&tpl, None, true).unwrap();
    let mut session = EditorSession::from_package(pkg, None, SessionConfig::default()).unwrap();

    let multi_src = rocx_store::BibSource {
        tag: "Team24".to_owned(),
        source_type: rocx_store::BibSourceType::JournalArticle,
        title: "Original Title".to_owned(),
        authors: vec![
            rocx_store::BibAuthor {
                first: "Alice".to_owned(),
                middle: String::new(),
                last: "One".to_owned(),
                corporate: None,
            },
            rocx_store::BibAuthor {
                first: "Bob".to_owned(),
                middle: "M.".to_owned(),
                last: "Two".to_owned(),
                corporate: None,
            },
            rocx_store::BibAuthor {
                first: "Carol".to_owned(),
                middle: String::new(),
                last: "Three".to_owned(),
                corporate: None,
            },
        ],
        year: "2024".to_owned(),
        journal_name: "J. Systems".to_owned(),
        ..rocx_store::BibSource::default()
    };
    session
        .execute_command(cmd_req(
            "bibliography.upsertSource",
            json!({
                "tag": multi_src.tag,
                "sourceType": multi_src.source_type.as_ooxml_str(),
                "title": multi_src.title,
                "authors": [
                    { "first": "Alice", "middle": "", "last": "One" },
                    { "first": "Bob", "middle": "M.", "last": "Two" },
                    { "first": "Carol", "middle": "", "last": "Three" },
                ],
                "year": multi_src.year,
                "journalName": multi_src.journal_name,
            }),
        ))
        .expect("upsert 3-author source");

    let mut mgr = ManageSourcesDialogState::from_session(&session);
    assert_eq!(mgr.selected_tag.as_deref(), Some("Team24"));
    mgr.title = "Edited Title".to_owned();
    mgr.year = "2025".to_owned();
    let save_cmd = mgr.upsert_command(cat).expect("upsert edited source");
    session
        .execute_command(save_cmd)
        .expect("exec edited upsert");

    let bib = rocx_store::read_bibliography_from_package(session.package());
    let saved = bib.sources.get("Team24").expect("Team24 present");
    assert_eq!(saved.title, "Edited Title");
    assert_eq!(saved.year, "2025");
    assert_eq!(
        saved.authors, multi_src.authors,
        "all 3 authors must survive edit in ManageSourcesDialogState"
    );

    // New source form reset must clear any cached trailing authors.
    mgr.clear_form_for_new();
    mgr.tag = "Solo25".to_owned();
    mgr.title = "Solo Paper".to_owned();
    mgr.author_first = "Dan".to_owned();
    mgr.author_last = "Solo".to_owned();
    mgr.year = "2025".to_owned();
    let solo_cmd = mgr.upsert_command(cat).expect("upsert solo");
    session.execute_command(solo_cmd).expect("exec solo");
    let bib2 = rocx_store::read_bibliography_from_package(session.package());
    assert_eq!(bib2.sources["Solo25"].authors.len(), 1);

    // InsertCitationDialogState preview must skip deleted/unknown tags when computing IEEE indices.
    let solo_src = bib2.sources["Solo25"].clone();
    let preview_state = InsertCitationDialogState {
        sources: vec![saved.clone(), solo_src],
        selected_style: rocx_contracts::CitationStyle::Ieee,
        cited_tags: vec!["DeletedTag".to_owned(), "Team24".to_owned()],
        search_query: String::new(),
        selected_tag: Some("Team24".to_owned()),
        pages: String::new(),
        suppress_author: false,
        suppress_year: false,
        suppress_title: false,
        validation_error: None,
    };
    assert_eq!(preview_state.live_preview(), "[1]");
    let mut next_cite = preview_state;
    next_cite.selected_tag = Some("Solo25".to_owned());
    assert_eq!(next_cite.live_preview(), "[2]");
}
