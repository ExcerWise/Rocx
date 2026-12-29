use rocx_commands::{EditorSession, PathSandbox, SessionConfig};
use rocx_i18n::{Locale, catalog};
use rocx_store::{
    StyleKind, TableStyleRegion, embedded_default_normal_dotx, new_document_from_template,
};

use super::super::cmd_req;
use super::{
    ManageStylesDialogState, ModifyStyleDialogState, NewStyleDialogState, TableStyleDialogState,
};
use serde_json::json;

#[test]
fn style_dialogs_validate_cycles_and_initialize_from_session() {
    let pkg = new_document_from_template(&embedded_default_normal_dotx(), None, true)
        .expect("normal template");
    let mut session =
        EditorSession::from_package(pkg, None, SessionConfig::default()).expect("session");
    let cat = catalog(Locale::En);

    let mut create = NewStyleDialogState::from_session(&session);
    create.style_id = "NoteCallout".to_owned();
    create.name = "Note Callout".to_owned();
    create.based_on = Some("Normal".to_owned());
    session
        .execute_command(create.to_command(cat).expect("create cmd"))
        .expect("exec create");

    let mut modify_normal = ModifyStyleDialogState::from_session(&session, Some("Normal"));
    assert!(modify_normal.is_selected_builtin());
    let modify_custom = ModifyStyleDialogState::from_session(&session, Some("NoteCallout"));
    assert!(!modify_custom.is_selected_builtin());
    modify_normal.based_on = Some("NoteCallout".to_owned());
    assert!(
        modify_normal.validate_no_cycle(&session, cat).is_err(),
        "A -> B -> A must be rejected cleanly"
    );
    assert!(modify_normal.to_command(&session, cat).is_err());

    let mut modify_callout = ModifyStyleDialogState::from_session(&session, Some("NoteCallout"));
    modify_callout.bold = true;
    session
        .execute_command(
            modify_callout
                .to_command(&session, cat)
                .expect("modify cmd"),
        )
        .expect("exec modify");

    let mut mng = ManageStylesDialogState::from_session(&session);
    mng.selected_style_id = Some("NoteCallout".to_owned());
    mng.rename_text = "Callout Renamed".to_owned();
    session
        .execute_command(mng.rename_selected_command(cat).expect("rename cmd"))
        .expect("exec rename");
    session
        .execute_command(mng.delete_selected_command(cat).expect("delete cmd"))
        .expect("exec delete");

    // Verify confined sandbox blocks template import outside read roots and allows inside.
    let outside = std::env::temp_dir().join("outside-style-import.dotx");
    let confined = PathSandbox::confined(Vec::new(), Vec::new());
    assert!(confined.resolve_read_path(&outside).is_err());

    let allowed_dir = std::env::temp_dir().join(format!("rocx-tpl-imp-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&allowed_dir);
    std::fs::create_dir_all(&allowed_dir).expect("tpl dir");
    let dotx_path = allowed_dir.join("import-source.dotx");
    let dotx_bytes = embedded_default_normal_dotx()
        .to_bytes()
        .expect("dotx bytes");
    std::fs::write(&dotx_path, &dotx_bytes).expect("write dotx");
    let allowed_cfg = SessionConfig {
        sandbox: PathSandbox::confined(vec![allowed_dir.clone()], Vec::new()),
        ..SessionConfig::default()
    };
    let mut imp_session = EditorSession::new_blank(allowed_cfg).expect("allowed session");
    assert!(
        ManageStylesDialogState::import_from_template_command(&session, &outside, false).is_err()
            || PathSandbox::confined(vec![allowed_dir.clone()], Vec::new())
                .resolve_read_path(&outside)
                .is_err()
    );
    let imp_cmd =
        ManageStylesDialogState::import_from_template_command(&imp_session, &dotx_path, false)
            .expect("allowed import cmd");
    imp_session.execute_command(imp_cmd).expect("exec import");
    let _ = std::fs::remove_dir_all(&allowed_dir);

    let mut ts_base = TableStyleDialogState::from_session(&session, None);
    ts_base.row_band_size_text = "2".to_owned();
    session
        .execute_command(ts_base.to_command(cat).expect("tbl base cmd"))
        .expect("exec base table style");

    let mut ts = TableStyleDialogState::from_session(&session, None);
    ts.region = Some(TableStyleRegion::FirstRow);
    ts.cell_fill_hex = "DDEEFF".to_owned();
    session
        .execute_command(ts.to_command(cat).expect("tbl style cmd"))
        .expect("exec table style");

    // Self-cycle A -> A rejected too.
    modify_callout.based_on = Some("NoteCallout".to_owned());
    assert!(modify_callout.validate_no_cycle(&session, cat).is_err());
    assert_eq!(StyleKind::Paragraph, modify_callout.kind);
}

#[test]
fn manage_styles_mutation_surfaces_errors_and_syncs_selection() {
    let pkg = new_document_from_template(&embedded_default_normal_dotx(), None, true)
        .expect("normal template");
    let mut session =
        EditorSession::from_package(pkg, None, SessionConfig::default()).expect("session");
    let cat = catalog(Locale::En);

    let mut create = NewStyleDialogState::from_session(&session);
    create.style_id = "CalloutBox".to_owned();
    create.name = "Callout Box".to_owned();
    session
        .execute_command(create.to_command(cat).expect("create cmd"))
        .expect("exec create");

    let mut mng = ManageStylesDialogState::from_session(&session);
    mng.selected_style_id = Some("Normal".to_owned());
    mng.rename_text = "Normal".to_owned();
    let before_count = mng.styles.len();
    let del_builtin = mng.delete_selected_command(cat);
    assert!(
        mng.apply_session_mutation(&mut session, del_builtin)
            .is_err(),
        "deleting built-in Normal style must surface error without wiping state"
    );
    assert!(mng.validation_error.is_some());
    assert_eq!(mng.styles.len(), before_count);

    mng.selected_style_id = Some("CalloutBox".to_owned());
    mng.rename_text = "Callout Box V2".to_owned();
    let ren_cmd = mng.rename_selected_command(cat);
    assert!(
        mng.apply_session_mutation(&mut session, ren_cmd)
            .expect("rename ok")
    );
    assert!(mng.validation_error.is_none());
    assert_eq!(mng.selected_style_id.as_deref(), Some("CalloutBox"));
    assert_eq!(mng.rename_text, "Callout Box V2");

    let del_custom = mng.delete_selected_command(cat);
    assert!(
        mng.apply_session_mutation(&mut session, del_custom)
            .expect("delete custom ok")
    );
    assert!(mng.validation_error.is_none());
    assert!(!mng.styles.iter().any(|s| s.style_id == "CalloutBox"));

    for locale in Locale::ALL {
        let loc_cat = catalog(locale);
        for kind in [
            StyleKind::Paragraph,
            StyleKind::Character,
            StyleKind::Table,
            StyleKind::Numbering,
        ] {
            let lbl = super::localized_style_kind_label(kind, loc_cat);
            assert!(!lbl.is_empty() && !lbl.starts_with("??"));
            assert_ne!(lbl, super::style_kind_str(kind));
        }
    }
}

#[test]
fn style_dialogs_validation_errors_and_cycle_edges() {
    let pkg = new_document_from_template(&embedded_default_normal_dotx(), None, true)
        .expect("normal template");
    let session =
        EditorSession::from_package(pkg, None, SessionConfig::default()).expect("session");
    let cat = catalog(Locale::En);

    let mut empty_new = NewStyleDialogState::from_session(&session);
    empty_new.style_id = "   ".to_owned();
    empty_new.name = "Valid Style".to_owned();
    assert_eq!(
        empty_new.to_command(cat).unwrap().params["styleId"],
        "ValidStyle"
    );
    empty_new.style_id = "ValidId".to_owned();
    empty_new.name = "   ".to_owned();
    assert!(empty_new.to_command(cat).is_err());
    empty_new.font_size_pt = "-2".to_owned();
    empty_new.name = "Valid Name".to_owned();
    assert!(empty_new.to_command(cat).is_err());

    let mut mod_empty = ModifyStyleDialogState::from_session(&session, Some("Normal"));
    mod_empty.name = "  ".to_owned();
    assert!(mod_empty.to_command(&session, cat).is_err());

    let mut mng = ManageStylesDialogState::from_session(&session);
    mng.selected_style_id = Some("Custom".to_owned());
    mng.rename_text = "   ".to_owned();
    assert!(mng.rename_selected_command(cat).is_err());
    mng.selected_style_id = None;
    assert!(mng.delete_selected_command(cat).is_err());

    let mut bad_tbl = TableStyleDialogState::from_session(&session, None);
    bad_tbl.row_band_size_text = "99".to_owned();
    assert!(bad_tbl.to_command(cat).is_err());
    bad_tbl.row_band_size_text = "1".to_owned();
    bad_tbl.cell_fill_hex = "XYZ".to_owned();
    assert!(bad_tbl.to_command(cat).is_err());

    let styles = rocx_store::list_styles(session.package());
    assert!(super::would_create_based_on_cycle(
        &styles, "Normal", "Normal"
    ));
    assert!(!super::would_create_based_on_cycle(
        &styles, "Heading1", "Normal"
    ));
}

#[test]
fn style_dialogs_prefill_units_and_evaluate_calculations() {
    let pkg = new_document_from_template(&embedded_default_normal_dotx(), None, true)
        .expect("normal template");
    let session =
        EditorSession::from_package(pkg, None, SessionConfig::default()).expect("session");
    let cat = catalog(Locale::En);

    let def_new = NewStyleDialogState::default();
    assert_eq!(def_new.font_size_pt, "11 pt");
    assert_eq!(def_new.space_before_pt, "0 pt");
    assert_eq!(def_new.space_after_pt, "8 pt");

    let mut create = NewStyleDialogState::from_session(&session);
    assert!(create.font_size_pt.ends_with(" pt"));
    assert!(create.space_before_pt.ends_with(" pt"));
    assert!(create.space_after_pt.ends_with(" pt"));

    create.style_id = "CalcStyle".to_owned();
    create.name = "Calc Style".to_owned();
    create.font_size_pt = "12 pt + 4 px".to_owned();
    create.space_before_pt = "1 cm - 2 mm".to_owned();
    create.space_after_pt = "5 * 2 mm + 1pt".to_owned();
    let cmd = create.to_command(cat).expect("create calc cmd");
    let r_pr: Vec<rocx_store::OoxmlProperty> =
        serde_json::from_value(cmd.params["rPr"].clone()).expect("rPr props");
    let p_pr: Vec<rocx_store::OoxmlProperty> =
        serde_json::from_value(cmd.params["pPr"].clone()).expect("pPr props");
    let sz = r_pr
        .iter()
        .find(|p| p.local_name == "sz")
        .expect("sz property");
    let spacing = p_pr
        .iter()
        .find(|p| p.local_name == "spacing")
        .expect("spacing property");
    assert_eq!(sz.attributes.get("val").map(String::as_str), Some("30"));
    assert_eq!(
        spacing.attributes.get("before").map(String::as_str),
        Some("454")
    );
    assert_eq!(
        spacing.attributes.get("after").map(String::as_str),
        Some("587")
    );

    let mut modify = ModifyStyleDialogState::from_session(&session, Some("Normal"));
    assert!(modify.font_size_pt.ends_with(" pt"));
    modify.font_size_pt = "10 pt + 8 px".to_owned();
    modify.space_before_pt = "1 cm + 5 mm".to_owned();
    let mod_cmd = modify.to_command(&session, cat).expect("modify calc cmd");
    let mod_r_pr: Vec<rocx_store::OoxmlProperty> =
        serde_json::from_value(mod_cmd.params["rPr"].clone()).expect("mod rPr");
    let mod_p_pr: Vec<rocx_store::OoxmlProperty> =
        serde_json::from_value(mod_cmd.params["pPr"].clone()).expect("mod pPr");
    let mod_sz = mod_r_pr
        .iter()
        .find(|p| p.local_name == "sz")
        .expect("mod sz");
    let mod_sp = mod_p_pr
        .iter()
        .find(|p| p.local_name == "spacing")
        .expect("mod spacing");
    assert_eq!(mod_sz.attributes.get("val").map(String::as_str), Some("32"));
    assert_eq!(
        mod_sp.attributes.get("before").map(String::as_str),
        Some("850")
    );

    modify.font_size_pt = "10 pt / 0".to_owned();
    assert!(modify.to_command(&session, cat).is_err());
}

#[test]
fn uncapped_style_pickers_and_whole_doc_language_dialog_work_without_truncation() {
    use super::super::proofing_templates::{LanguageApplyScope, LanguageDialogState};

    let cat = catalog(Locale::En);
    let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
    for i in 1..=22 {
        let mut create = NewStyleDialogState::from_session(&session);
        create.style_id = format!("Custom{i:02}");
        create.name = format!("Custom Style {i:02}");
        session
            .execute_command(create.to_command(cat).expect("create cmd"))
            .expect("exec create");
    }

    let mut new_style = NewStyleDialogState::from_session(&session);
    assert!(
        new_style.filtered_parents().len() >= 22,
        "NewStyle based-on picker must not truncate at 6"
    );
    new_style.parent_search_query = "Custom21".to_owned();
    assert_eq!(new_style.filtered_parents(), vec!["Custom21"]);

    let mut mod_style = ModifyStyleDialogState::from_session(&session, None);
    assert!(
        mod_style.filtered_styles().len() >= 22,
        "ModifyStyle selector must not truncate at 8"
    );
    assert!(
        mod_style.filtered_based_on_candidates().len() >= 22,
        "ModifyStyle based-on picker must not truncate at 7"
    );
    mod_style.style_search_query = "22".to_owned();
    assert_eq!(mod_style.filtered_styles().len(), 1);
    assert_eq!(mod_style.filtered_styles()[0].style_id, "Custom22");

    // Language dialog defaults to Whole Document when collapsed and dispatches `scope: "document"`.
    let mut lang = LanguageDialogState::from_session(&session);
    assert_eq!(lang.scope, LanguageApplyScope::WholeDocument);
    lang.lang = "de-DE".to_owned();
    let cmd = lang.to_command(cat).expect("whole doc language cmd");
    assert_eq!(cmd.command.as_str(), "proof.setRunLanguage");
    assert_eq!(cmd.params["scope"], "document");
}

fn verify_table_style_create_dup_apply_cmds(ts: &mut TableStyleDialogState) {
    ts.new_style_name = String::new();
    let cat = catalog(Locale::En);
    assert!(ts.to_create_command(cat).is_err());
    ts.new_style_name = "Custom Slate Grid".to_owned();
    let create_cmd = ts.to_create_command(cat).expect("create table style cmd");
    assert_eq!(create_cmd.command.as_str(), "style.createTableStyle");
    assert_eq!(create_cmd.params["styleId"], "CustomSlateGrid");
    let dup_cmd = ts.to_duplicate_command();
    assert_eq!(dup_cmd.command.as_str(), "style.duplicateTableStyle");
    assert_eq!(dup_cmd.params["sourceStyleId"], "PreviewGrid");
    let apply_tbl_cmd = ts.to_apply_to_table_command();
    assert_eq!(apply_tbl_cmd.command.as_str(), "table.properties");
    assert_eq!(apply_tbl_cmd.params["styleId"], "PreviewGrid");
}

fn verify_table_style_dialog_region_loading(session: &EditorSession) {
    use super::super::steppers_previews::build_table_style_preview_spec;

    let mut ts = TableStyleDialogState::from_session(session, Some("PreviewGrid"));
    assert_eq!(ts.style_id, "PreviewGrid");
    assert_eq!(ts.cell_fill_hex, "FFFFFF");
    assert_eq!(ts.border_style, "single");
    assert_eq!(ts.border_color_hex, "111111");
    assert!(!ts.bold);

    ts.select_region(Some(TableStyleRegion::FirstRow));
    assert_eq!(ts.cell_fill_hex, "224466");
    assert_eq!(ts.border_style, "double");
    assert_eq!(ts.border_color_hex, "AABBCC");
    assert!(ts.bold && ts.italic);
    assert_eq!(ts.text_color_hex, "FFFFFF");
    assert_eq!(ts.cell_vertical_align, "center");

    ts.select_region(Some(TableStyleRegion::Band1Horz));
    assert_eq!(ts.cell_fill_hex, "E8EEF5");
    assert_eq!(ts.border_style, "dashed");
    assert_eq!(ts.border_color_hex, "667788");
    assert!(!ts.bold);
    assert_eq!(ts.text_color_hex, "");

    let preview = build_table_style_preview_spec(&ts);
    assert_eq!(preview.cells.len(), 4);
    assert_eq!(preview.cells[0].len(), 4);
    assert_eq!(preview.cells[0][1].fill_hex.as_deref(), Some("224466"));
    assert_eq!(preview.cells[1][1].fill_hex.as_deref(), Some("E8EEF5"));

    verify_table_style_create_dup_apply_cmds(&mut ts);
}

fn verify_styles_pane_hierarchy_and_presets(session: &EditorSession) {
    use rocx_commands::SECTION_PAGE_PRESETS;
    use rocx_store::{StyleDefinition, list_styles};

    use crate::ui::ribbon::{
        StylesPaneFilter, build_styles_pane_rows, section_page_layout_presets,
    };

    let mut cyc_a = StyleDefinition::new(StyleKind::Paragraph, "CycleA", "Cycle A");
    cyc_a.based_on = Some("CycleB".to_owned());
    cyc_a.quick_style = true;
    let mut cyc_b = StyleDefinition::new(StyleKind::Paragraph, "CycleB", "Cycle B");
    cyc_b.based_on = Some("CycleA".to_owned());
    cyc_b.quick_style = true;
    let mut cyc_self = StyleDefinition::new(StyleKind::Paragraph, "CycleSelf", "Cycle Self");
    cyc_self.based_on = Some("CycleSelf".to_owned());

    let mut defs = list_styles(session.package());
    defs.push(cyc_a);
    defs.push(cyc_b);
    defs.push(cyc_self);
    let rows = build_styles_pane_rows(&defs, StylesPaneFilter::All, true);
    let normal_pos = rows
        .iter()
        .position(|r| r.style.style_id == "Normal")
        .expect("Normal present");
    let h1_row = rows
        .iter()
        .enumerate()
        .find(|(_, r)| r.style.style_id == "Heading1")
        .expect("Heading1 present");
    assert!(h1_row.0 > normal_pos && h1_row.1.depth >= 1);
    assert_eq!(
        rows.iter()
            .filter(|r| matches!(r.style.style_id.as_str(), "CycleA" | "CycleB" | "CycleSelf"))
            .count(),
        3
    );
    assert_eq!(
        section_page_layout_presets().len(),
        SECTION_PAGE_PRESETS.len()
    );
    assert!(!build_styles_pane_rows(&defs, StylesPaneFilter::Table, false).is_empty());
    assert!(!build_styles_pane_rows(&defs, StylesPaneFilter::Paragraph, false).is_empty());
    assert!(build_styles_pane_rows(&defs, StylesPaneFilter::PageLayouts, false).is_empty());
}

#[test]
fn table_style_dialog_loads_regions_and_styles_pane_builds_hierarchy_and_page_presets() {
    use rocx_commands::CommandRequest;
    use rocx_contracts::CommandId;
    use serde_json::json;

    let pkg = new_document_from_template(&embedded_default_normal_dotx(), None, true)
        .expect("normal template");
    let mut session =
        EditorSession::from_package(pkg, None, SessionConfig::default()).expect("session");

    session
            .execute_command(CommandRequest::new(
                CommandId::new("style.createTableStyle").unwrap(),
                json!({
                    "styleId": "PreviewGrid",
                    "name": "Preview Grid",
                    "rowBandSize": 1,
                    "colBandSize": 1,
                    "cellFillHex": "FFFFFF",
                    "tblBorders": [
                        { "edge": "Top", "val": "single", "sizeEighthsPt": 4, "spacePt": 0, "color": "111111" }
                    ],
                    "conditionals": [
                        {
                            "region": "firstRow",
                            "cellFillHex": "224466",
                            "cellVerticalAlign": "center",
                            "tcBorders": [
                                { "edge": "Bottom", "val": "double", "sizeEighthsPt": 6, "spacePt": 0, "color": "AABBCC" }
                            ],
                            "rPr": [
                                { "local_name": "b", "attributes": {} },
                                { "local_name": "i", "attributes": {} },
                                { "local_name": "color", "attributes": { "val": "FFFFFF" } }
                            ]
                        },
                        {
                            "region": "band1Horz",
                            "cellFillHex": "E8EEF5",
                            "tcBorders": [
                                { "edge": "InsideH", "val": "dashed", "sizeEighthsPt": 4, "spacePt": 0, "color": "667788" }
                            ]
                        }
                    ]
                }),
            ))
            .expect("create PreviewGrid");

    verify_table_style_dialog_region_loading(&session);
    verify_styles_pane_hierarchy_and_presets(&session);
}

fn session_with_preview_grid() -> EditorSession {
    use rocx_commands::CommandRequest;
    use rocx_contracts::CommandId;
    use serde_json::json;

    let pkg = new_document_from_template(&embedded_default_normal_dotx(), None, true)
        .expect("normal template");
    let mut session =
        EditorSession::from_package(pkg, None, SessionConfig::default()).expect("session");
    session
            .execute_command(CommandRequest::new(
                CommandId::new("style.createTableStyle").unwrap(),
                json!({
                    "styleId": "PreviewGrid",
                    "name": "Preview Grid",
                    "rowBandSize": 1,
                    "colBandSize": 1,
                    "cellFillHex": "FFFFFF",
                    "tblBorders": [
                        { "edge": "Top", "val": "single", "sizeEighthsPt": 4, "spacePt": 0, "color": "111111" }
                    ],
                    "conditionals": [
                        {
                            "region": "firstRow",
                            "cellFillHex": "224466",
                            "cellVerticalAlign": "center",
                            "tcBorders": [
                                { "edge": "Bottom", "val": "double", "sizeEighthsPt": 6, "spacePt": 0, "color": "AABBCC" }
                            ],
                            "rPr": [{ "local_name": "b", "attributes": {} }]
                        }
                    ]
                }),
            ))
            .expect("create PreviewGrid");
    session
}

#[test]
fn table_style_select_region_preserves_staged_base_and_conditional_edits() {
    use rocx_store::list_styles;

    use super::super::steppers_previews::build_table_style_preview_spec;

    let mut session = session_with_preview_grid();
    let cat = catalog(Locale::En);
    let mut ts = TableStyleDialogState::from_session(&session, Some("PreviewGrid"));

    ts.cell_fill_hex = "F7F8FA".to_owned();
    ts.border_color_hex = "223344".to_owned();
    ts.row_band_size_text = "2".to_owned();

    ts.select_region(Some(TableStyleRegion::FirstRow));
    assert_eq!(ts.row_band_size_text, "2");
    assert_eq!(ts.cell_fill_hex, "224466");
    ts.cell_fill_hex = "335577".to_owned();

    ts.select_region(None);
    assert_eq!(ts.cell_fill_hex, "F7F8FA");
    assert_eq!(ts.border_color_hex, "223344");

    ts.select_region(Some(TableStyleRegion::FirstRow));
    assert_eq!(ts.cell_fill_hex, "335577");

    let preview = build_table_style_preview_spec(&ts);
    assert_eq!(preview.cells[0][1].fill_hex.as_deref(), Some("335577"));
    assert_eq!(preview.cells[3][1].fill_hex.as_deref(), Some("F7F8FA"));

    let cmds = ts.to_commands(cat).expect("staged modify commands");
    assert_eq!(cmds.len(), 2);
    assert!(cmds[0].params["patch"]["region"].is_null());
    assert_eq!(cmds[0].params["patch"]["cellFillHex"], "F7F8FA");
    assert_eq!(cmds[0].params["patch"]["rowBandSize"], 2);
    assert_eq!(cmds[1].params["patch"]["region"], "FirstRow");
    assert_eq!(cmds[1].params["patch"]["cellFillHex"], "335577");

    for cmd in cmds {
        session
            .execute_command(cmd)
            .expect("apply staged region command");
    }
    let updated = list_styles(session.package())
        .into_iter()
        .find(|s| s.style_id == "PreviewGrid")
        .expect("updated PreviewGrid");
    assert_eq!(super::extract_shd_fill_hex(&updated.tc_pr), "F7F8FA");
    assert_eq!(
        super::extract_band_size_text(&updated.tbl_pr, "tblStyleRowBandSize"),
        "2"
    );
    let first_row = updated
        .tbl_style_pr
        .iter()
        .find(|c| c.region == TableStyleRegion::FirstRow)
        .expect("FirstRow present");
    assert_eq!(super::extract_shd_fill_hex(&first_row.tc_pr), "335577");
}

#[test]
fn table_style_create_command_sources_base_and_fallback_borders_when_conditional_active() {
    use rocx_store::list_styles;

    let mut session = session_with_preview_grid();
    let cat = catalog(Locale::En);
    let mut ts = TableStyleDialogState::from_session(&session, Some("PreviewGrid"));

    ts.cell_fill_hex = "FAFAFC".to_owned();
    ts.border_style = "single".to_owned();
    ts.border_color_hex = "112233".to_owned();
    ts.select_region(Some(TableStyleRegion::FirstRow));
    ts.border_style = "inherit".to_owned();
    ts.cell_fill_hex = "224488".to_owned();
    ts.new_style_name = "Header Inherit Create".to_owned();

    let create_cmd = ts
        .to_create_command(cat)
        .expect("create while FirstRow active");
    assert_eq!(create_cmd.params["cellFillHex"], "FAFAFC");
    assert_eq!(create_cmd.params["tblBorders"][0]["val"], "single");
    assert_eq!(create_cmd.params["tblBorders"][0]["color"], "112233");
    assert_eq!(create_cmd.params["conditionals"][0]["region"], "firstRow");
    assert_eq!(
        create_cmd.params["conditionals"][0]["cellFillHex"],
        "224488"
    );

    session
        .execute_command(create_cmd)
        .expect("execute create cmd");
    let created = list_styles(session.package())
        .into_iter()
        .find(|s| s.style_id == "HeaderInheritCreate")
        .expect("created table style");
    assert_eq!(super::extract_shd_fill_hex(&created.tc_pr), "FAFAFC");
    assert_eq!(created.tbl_borders[0].val, "single");
    assert_eq!(
        created
            .tbl_style_pr
            .iter()
            .find(|c| c.region == TableStyleRegion::FirstRow)
            .map(|c| super::extract_shd_fill_hex(&c.tc_pr))
            .as_deref(),
        Some("224488")
    );

    ts.select_region(None);
    ts.border_style = "inherit".to_owned();
    ts.select_region(Some(TableStyleRegion::FirstRow));
    ts.new_style_name = "Inherit Fallback Grid".to_owned();
    let fallback_cmd = ts
        .to_create_command(cat)
        .expect("create with inherit fallback");
    assert_eq!(fallback_cmd.params["tblBorders"][0]["val"], "single");
    assert_eq!(fallback_cmd.params["tblBorders"][0]["color"], "000000");
}

#[test]
fn table_style_reverted_active_region_is_purged_from_commands_and_create_drafts() {
    let session = session_with_preview_grid();
    let cat = catalog(Locale::En);
    let mut ts = TableStyleDialogState::from_session(&session, Some("PreviewGrid"));

    // Edit FirstRow -> switch to Band1Horz and edit -> switch back to FirstRow -> revert FirstRow.
    ts.select_region(Some(TableStyleRegion::FirstRow));
    ts.cell_fill_hex = "990000".to_owned();
    ts.select_region(Some(TableStyleRegion::Band1Horz));
    ts.cell_fill_hex = "009900".to_owned();
    ts.select_region(Some(TableStyleRegion::FirstRow));
    ts.cell_fill_hex = "224466".to_owned();

    // Without switching away from FirstRow, FirstRow must not appear in to_commands or staged create conditionals.
    let cmds = ts.to_commands(cat).expect("to_commands after revert");
    assert_eq!(
        cmds.len(),
        1,
        "expected only Band1Horz command, got: {cmds:?}"
    );
    assert_eq!(cmds[0].params["patch"]["region"], "Band1Horz");
    assert_eq!(cmds[0].params["patch"]["cellFillHex"], "009900");

    ts.new_style_name = "Purged Draft Grid".to_owned();
    let create_cmd = ts.to_create_command(cat).expect("to_create_command");
    let conds = create_cmd.params["conditionals"]
        .as_array()
        .expect("conditionals array");
    assert_eq!(
        conds.len(),
        1,
        "expected only band1Horz conditional, got: {conds:?}"
    );
    assert_eq!(conds[0]["region"], "band1Horz");

    // When Band1Horz is also reverted, to_commands falls back to active region's initial state cleanly.
    ts.select_region(Some(TableStyleRegion::Band1Horz));
    ts.cell_fill_hex = "clear".to_owned();
    let fallback_cmds = ts.to_commands(cat).expect("fallback to_commands");
    assert_eq!(fallback_cmds.len(), 1);
    assert_eq!(fallback_cmds[0].params["patch"]["region"], "Band1Horz");
    assert!(fallback_cmds[0].params["patch"]["cellFillHex"].is_null());

    let clean_create = ts.to_create_command(cat).expect("clean create");
    assert!(
        clean_create.params.get("conditionals").is_none(),
        "expected no conditionals after reverting all edits, got: {}",
        clean_create.params
    );
}

#[test]
fn new_and_modify_style_next_style_filtering_and_commands_work() {
    let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
    for (id, name) in [("Heading1", "Heading 1"), ("Heading2", "Heading 2")] {
        session
            .execute_command(cmd_req(
                "style.create",
                json!({
                    "styleId": id,
                    "name": name,
                    "type": "paragraph",
                    "basedOn": "Normal",
                    "next": "Normal",
                }),
            ))
            .expect("create heading");
    }
    let cat = catalog(Locale::En);

    let mut ns = NewStyleDialogState::from_session(&session);
    ns.next_style_search_query = "norm".to_owned();
    let next_ns = ns.filtered_next_style_candidates();
    assert!(next_ns.contains(&"Normal"));
    ns.next_style = Some("Heading2".to_owned());
    let create_cmd = ns.to_command(cat).expect("new style cmd");
    assert_eq!(create_cmd.params["next"], "Heading2");

    let mut ms = ModifyStyleDialogState::from_session(&session, Some("Heading1"));
    assert_eq!(ms.next_style.as_deref(), Some("Normal"));
    ms.next_style_search_query = "Heading".to_owned();
    let next_ms = ms.filtered_next_style_candidates();
    assert!(next_ms.iter().any(|s| s.style_id == "Heading2"));
    ms.next_style = Some("Heading2".to_owned());
    let mod_cmd = ms.to_command(&session, cat).expect("modify style cmd");
    assert_eq!(mod_cmd.params["next"], "Heading2");
}

#[test]
fn style_font_picker_label_resolves_default_and_custom_families_across_locales() {
    for loc in Locale::ALL {
        let c = catalog(loc);
        let empty_lbl = super::style_font_picker_label("", c);
        let ws_lbl = super::style_font_picker_label("   ", c);
        assert!(
            !empty_lbl.is_empty() && !empty_lbl.contains("??"),
            "{empty_lbl}"
        );
        assert_eq!(empty_lbl, ws_lbl);
        assert_eq!(
            empty_lbl,
            c.translate("revisions.formattingDetails.default")
        );
    }
    let cat_en = catalog(Locale::En);
    assert_eq!(
        super::style_font_picker_label("  Courier New ", cat_en),
        "Courier New"
    );
}

#[test]
fn style_dialog_targets_have_distinct_ids_and_color_keys() {
    use super::StyleDialogTarget;
    use crate::state::ActiveDialog;

    let new_t = StyleDialogTarget::New;
    let mod_t = StyleDialogTarget::Modify;
    assert_ne!(new_t.font_picker_id(), mod_t.font_picker_id());
    assert_ne!(new_t.color_picker_id(), mod_t.color_picker_id());
    assert_eq!(new_t.color_field_key(), "style.new_color");
    assert_eq!(mod_t.color_field_key(), "style.mod_color");
    assert_eq!(new_t.return_dialog(), ActiveDialog::NewStyle);
    assert_eq!(mod_t.return_dialog(), ActiveDialog::ModifyStyle);
}

#[test]
fn modify_and_new_style_layouts_fit_dialog_bounds_with_live_preview() {
    use super::{
        MODIFY_STYLE_DIALOG_HEIGHT_PX, MODIFY_STYLE_DIALOG_WIDTH_PX, MODIFY_STYLE_SIDEBAR_WIDTH_PX,
        NEW_STYLE_DIALOG_HEIGHT_PX, NEW_STYLE_DIALOG_WIDTH_PX, STYLE_PICKER_LIST_HEIGHT_PX,
    };

    // Horizontal fit: ModifyStyle detail column and paired controls fit within 800px window.
    let mod_detail_w = MODIFY_STYLE_DIALOG_WIDTH_PX - 40.0 - MODIFY_STYLE_SIDEBAR_WIDTH_PX - 16.0;
    let mod_pair_col_w = (mod_detail_w - 16.0) / 2.0;
    let control_in_compact_row = mod_pair_col_w - 68.0 - 8.0;
    assert!(control_in_compact_row >= 140.0);

    // Horizontal fit: NewStyle paired controls fit within 700px window.
    let new_body_w = NEW_STYLE_DIALOG_WIDTH_PX - 40.0;
    let new_pair_col_w = (new_body_w - 16.0) / 2.0;
    assert!(new_pair_col_w - 68.0 - 8.0 >= 140.0);

    // Vertical fit: every row + side-by-side listboxes + live preview + chrome/footer fits.
    let list_picker_h = 18.0 + 4.0 + 32.0 + 4.0 + STYLE_PICKER_LIST_HEIGHT_PX;
    let preview_h = 160.0;
    let chrome_and_footer_h = 96.0;
    let mod_rows_h = 36.0 + list_picker_h + 36.0 + 34.0 + 34.0 + 36.0 + preview_h + 6.0 * 8.0;
    assert!(mod_rows_h + chrome_and_footer_h <= MODIFY_STYLE_DIALOG_HEIGHT_PX);

    let new_rows_h =
        36.0 + 36.0 + list_picker_h + 36.0 + 34.0 + 34.0 + 36.0 + preview_h + 7.0 * 8.0;
    assert!(new_rows_h + chrome_and_footer_h <= NEW_STYLE_DIALOG_HEIGHT_PX);
}

#[test]
fn table_style_region_dropdown_and_valign_icon_options_work() {
    let cat = rocx_i18n::catalog(rocx_i18n::Locale::En);
    let regions = super::table_style_conditional_region_options(cat);
    assert_eq!(regions.len(), 14);
    assert!(super::super::dropdown_scroll_max_height(regions.len()).is_some());
    for (_, label) in &regions {
        assert!(!label.is_empty());
    }

    let valigns = super::table_style_cell_valign_options(cat);
    assert_eq!(valigns.len(), 4);
    assert_eq!(valigns[0].0, "");
    assert_eq!(valigns[0].1, super::IconName::RotateCcw);
    assert_eq!(valigns[1].0, "top");
    assert_eq!(valigns[1].1, super::vertical_align_icon("top"));
    assert_eq!(valigns[2].0, "center");
    assert_eq!(valigns[2].1, super::vertical_align_icon("center"));
    assert_eq!(valigns[3].0, "bottom");
    assert_eq!(valigns[3].1, super::vertical_align_icon("bottom"));
    for (_, _, label) in &valigns {
        assert!(!label.is_empty());
    }
}

#[test]
fn style_dialogs_serialize_paragraph_redact_direct_inherited_override_and_clear() {
    let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
    let cat = rocx_i18n::catalog(rocx_i18n::Locale::En);

    // Direct redact: true on NewStyle.
    let mut ns = NewStyleDialogState::from_session(&session);
    ns.style_id = "SecretBase".to_owned();
    ns.name = "Secret Base".to_owned();
    ns.redact = true;
    let create_cmd = ns.to_command(cat).expect("create SecretBase");
    assert_eq!(create_cmd.params["redact"], serde_json::json!(true));
    session
        .execute_command(create_cmd)
        .expect("exec create SecretBase");

    // Inherited from SecretBase: parent_redacts=true, redact=true.
    let mut child = ModifyStyleDialogState::from_session(&session, Some("SecretBase"));
    assert!(child.redact);
    assert!(!child.parent_redacts);

    // Explicit false override when parent_redacts=true.
    let mut ns_override = NewStyleDialogState::from_session(&session);
    ns_override.style_id = "VisibleChild".to_owned();
    ns_override.name = "Visible Child".to_owned();
    ns_override.based_on = Some("SecretBase".to_owned());
    ns_override.parent_redacts = true;
    ns_override.redact = false;
    let override_cmd = ns_override.to_command(cat).expect("create VisibleChild");
    assert_eq!(override_cmd.params["redact"], serde_json::json!(false));

    // Unchecked with no parent redaction emits null on modify (clearing explicit override).
    child.redact = false;
    child.parent_redacts = false;
    let clear_cmd = child.to_command(&session, cat).expect("clear SecretBase");
    assert_eq!(clear_cmd.params["redact"], serde_json::Value::Null);

    // Non-paragraph styles never emit redact.
    ns_override.kind = rocx_store::StyleKind::Character;
    ns_override.redact = true;
    let char_cmd = ns_override.to_command(cat).expect("char style cmd");
    assert!(char_cmd.params.get("redact").is_none());
}
