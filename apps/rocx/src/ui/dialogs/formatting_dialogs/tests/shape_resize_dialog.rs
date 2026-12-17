use super::*;

#[test]
fn shape_resize_dialog_uses_shape_title_hides_crop_alt_tabs_and_omits_picture_commands() {
    use crate::state::ActiveDialog;
    use crate::ui::dialogs::dialog_title_for_kind;

    use super::super::{ImageDialogState, ImageDialogTab, image_dialog_visible_tabs};

    let cat_en = catalog(Locale::En);
    assert_ne!(
        dialog_title_for_kind(&ActiveDialog::ShapeResize, cat_en),
        dialog_title_for_kind(&ActiveDialog::ImageResize, cat_en)
    );
    assert_eq!(
        image_dialog_visible_tabs(true),
        &[ImageDialogTab::SizeAndWrap]
    );
    assert_eq!(
        image_dialog_visible_tabs(false),
        &[
            ImageDialogTab::SizeAndWrap,
            ImageDialogTab::Crop,
            ImageDialogTab::Metadata,
        ]
    );

    let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
    let res = session
        .execute_command(CommandRequest::new(
            CommandId::new("insert.shape").expect("id"),
            json!({ "preset": "rect", "widthEmu": 914_400, "heightEmu": 457_200 }),
        ))
        .expect("insert shape");
    let shape_id = NodeId(res.data["drawingId"].as_u64().expect("shape id"));
    let mut sel = session.selection().clone();
    sel.set_selected_drawing(Some(shape_id));
    session.set_selection(sel).expect("select shape");

    let mut st = ImageDialogState::from_session(&session);
    assert!(st.is_shape);
    st.width_pt_text = "144 pt".to_owned();
    st.height_pt_text = "72 pt".to_owned();
    st.rotation_deg_text = "30°".to_owned();
    st.crop_left_pct_text = "bad-crop".to_owned();
    st.hyperlink = "javascript:alert(1)".to_owned();

    let cmds = st
        .validate_and_commands(cat_en)
        .expect("shape resize ignores picture-only crop/alt fields");
    let cmd_names: Vec<&str> = cmds.iter().map(|c| c.command.as_str()).collect();
    assert_eq!(
        cmd_names,
        vec!["image.resize", "image.wrap", "image.transform"]
    );
    for cmd in cmds {
        session.execute_command(cmd).expect("exec shape resize cmd");
    }
}

#[test]
fn linked_follower_shape_properties_displays_chain_head_text_and_preserves_head_on_style_edit() {
    use super::super::ShapePropertiesDialogState;

    let cat = catalog(Locale::En);
    let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
    let tb1 = session
        .execute_command(CommandRequest::new(
            CommandId::new("insert.textBox").expect("id"),
            json!({
                "widthEmu": 1_828_800,
                "heightEmu": 457_200,
                "text": "Chain line one\nChain line two"
            }),
        ))
        .expect("insert tb1");
    let tb1_id = NodeId(tb1.data["drawingId"].as_u64().expect("tb1 id"));

    let tb2 = session
        .execute_command(CommandRequest::new(
            CommandId::new("insert.textBox").expect("id"),
            json!({
                "widthEmu": 1_828_800,
                "heightEmu": 457_200
            }),
        ))
        .expect("insert tb2");
    let tb2_id = NodeId(tb2.data["drawingId"].as_u64().expect("tb2 id"));

    session
        .execute_command(CommandRequest::new(
            CommandId::new("shape.linkTextBox").expect("id"),
            json!({ "sourceDrawingId": tb1_id.0, "targetDrawingId": tb2_id.0 }),
        ))
        .expect("link tb1 -> tb2");

    let mut sel = session.selection().clone();
    sel.set_selected_drawing(Some(tb2_id));
    session.set_selection(sel).expect("select follower tb2");

    let mut st = ShapePropertiesDialogState::from_session(&session);
    assert_eq!(st.linked_txbx_seq, Some(1));
    assert_eq!(st.body_text, "Chain line one\nChain line two");
    assert_eq!(st.initial_body_text, "Chain line one\nChain line two");

    st.fill_hex_text = "DDEBF7".to_owned();
    let cmds = st.validate_and_commands(cat).expect("style cmds");
    assert!(cmds[0].params.get("bodyText").is_none());
    for cmd in cmds {
        session.execute_command(cmd).expect("exec style edit");
    }
    let head_after_style = session
        .execute_command(CommandRequest::new(
            CommandId::new("shape.inspect").expect("id"),
            json!({ "drawingId": tb1_id.0 }),
        ))
        .expect("inspect tb1");
    assert_eq!(
        head_after_style.data["bodyText"].as_str(),
        Some("Chain line one\nChain line two")
    );

    let mut st2 = ShapePropertiesDialogState::from_session(&session);
    st2.body_text = "Updated chain text".to_owned();
    for cmd in st2.validate_and_commands(cat).expect("text edit cmds") {
        session.execute_command(cmd).expect("exec text edit");
    }
    let head_after_text = session
        .execute_command(CommandRequest::new(
            CommandId::new("shape.inspect").expect("id"),
            json!({ "drawingId": tb1_id.0 }),
        ))
        .expect("inspect tb1 after edit");
    assert_eq!(
        head_after_text.data["bodyText"].as_str(),
        Some("Updated chain text")
    );
}

#[test]
fn smartart_commands_and_dialog_tree_ops_round_trip() {
    use rocx_commands::{CommandRequest, EditorSession, SessionConfig};
    use rocx_contracts::{CommandId, SmartArtColorPalette, SmartArtLayoutKind};
    use rocx_i18n::{Locale, catalog};

    use super::super::{SmartArtDialogState, smartart_layout_card_descriptors};
    use crate::chrome_router::dialog_for_slot;
    use crate::state::ActiveDialog;

    assert_eq!(
        dialog_for_slot("insert.smartArt"),
        Some(ActiveDialog::SmartArt)
    );
    let cat = catalog(Locale::En);
    let descriptors = smartart_layout_card_descriptors(cat);
    assert_eq!(descriptors.len(), 11);
    assert!(descriptors.iter().all(|d| !d.label.trim().is_empty()));
    let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank");

    let mut st = SmartArtDialogState::default();
    assert_eq!(st.nodes.len(), 3);
    let first_id = st.nodes[0].id.clone();
    let second_id = st.nodes[1].id.clone();

    // Demote second node under first node, add child, promote, reorder, and delete.
    st.select_node(&second_id);
    assert!(st.demote());
    assert!(st.add_child());
    let grandchild_id = st.nodes[0].children[0].children[0].id.clone();
    assert!(st.promote());
    assert!(st.move_up());
    assert_eq!(st.nodes[0].children[0].id, grandchild_id);
    assert!(st.move_down());
    assert_eq!(st.nodes[0].children[1].id, grandchild_id);

    st.select_node(&first_id);
    assert!(st.add_sibling());
    assert_eq!(st.nodes.len(), 3);
    assert!(st.delete_selected());
    assert_eq!(st.nodes.len(), 2);

    st.layout = SmartArtLayoutKind::BasicPyramid;
    st.palette = SmartArtColorPalette::Accent3;
    let preview = st
        .render_preview_tile(session.package(), session.fonts(), false, 240, 150)
        .expect("vello_cpu live preview");
    assert_eq!(preview.width_px, 240);
    assert_eq!(preview.height_px, 150);
    let (chunks, _) = preview.pixels.as_chunks::<4>();
    assert!(chunks.iter().any(|&px| px != [255, 255, 255, 255]));

    let cmd = st.to_command(cat).expect("valid smartart command");
    assert_eq!(cmd.command.as_str(), "insert.smartArt");
    let out = session.execute_command(cmd).expect("exec insert.smartArt");
    let did = out.data["drawingId"].as_u64().expect("drawingId");

    // Re-open in edit mode from selected drawing and update via smartArt.update.
    let mut edit_st = SmartArtDialogState::from_session(&session);
    assert_eq!(edit_st.editing_drawing_id, Some(did));
    assert_eq!(edit_st.layout, SmartArtLayoutKind::BasicPyramid);
    edit_st.layout = SmartArtLayoutKind::BasicCycle;
    let update_cmd = edit_st.to_command(cat).expect("valid smartart update cmd");
    assert_eq!(update_cmd.command.as_str(), "smartArt.update");
    session.execute_command(update_cmd).expect("exec update");

    let insp = session
        .execute_command(CommandRequest::new(
            CommandId::new("smartArt.inspect").expect("id"),
            json!({ "drawingId": did }),
        ))
        .expect("inspect");
    assert_eq!(insp.data["layout"].as_str(), Some("basicCycle"));
}

#[test]
fn smartart_dialog_state_bounds_and_edge_cases() {
    use rocx_i18n::{Locale, catalog};
    use rocx_store::{MAX_SMARTART_DEPTH, MAX_SMARTART_LABEL_CHARS, MAX_SMARTART_NODES};

    use super::super::SmartArtDialogState;

    let cat = catalog(Locale::En);
    let mut st = SmartArtDialogState::default();
    // Root node cannot promote or demote from index 0.
    assert!(!st.promote());
    assert!(!st.demote());
    assert!(!st.move_up());

    // Label editing updates selected node text.
    assert!(st.set_selected_label("Updated Root"));
    assert_eq!(st.nodes[0].label, "Updated Root");
    assert!(!st.set_selected_label("Updated Root"));

    // Hierarchy respects MAX_SMARTART_DEPTH.
    for _ in 1..MAX_SMARTART_DEPTH {
        assert!(st.add_child());
    }
    assert!(!st.add_child());

    // Cannot delete down to 0 root nodes.
    while st.nodes.len() > 1 {
        let last_id = st.nodes.last().expect("root").id.clone();
        st.select_node(&last_id);
        assert!(st.delete_selected());
    }
    let first_id = st.nodes[0].id.clone();
    st.select_node(&first_id);
    assert!(!st.delete_selected());

    // Label length above MAX_SMARTART_LABEL_CHARS fails validation cleanly.
    assert!(st.set_selected_label(&"x".repeat(MAX_SMARTART_LABEL_CHARS + 1)));
    assert!(st.to_command(cat).is_err());

    // Node cap at MAX_SMARTART_NODES.
    let mut capped = SmartArtDialogState::default();
    while capped.add_sibling() {}
    assert_eq!(
        super::super::smartart_total_nodes(&capped.nodes),
        MAX_SMARTART_NODES
    );
    assert!(!capped.add_child());
}

#[test]
fn equation_editor_dialog_palettes_preview_and_edit_round_trip() {
    use rocx_commands::{CommandRequest, EditorSession, SessionConfig};
    use rocx_contracts::CommandId;
    use rocx_i18n::{Locale, catalog};

    use super::super::{
        EquationDialogState, EquationInputMode, EquationStructureCategory, EquationSymbolCategory,
    };
    use crate::chrome_router::dialog_for_slot;
    use crate::state::ActiveDialog;

    assert_eq!(
        dialog_for_slot("insert.equation"),
        Some(ActiveDialog::Equation)
    );
    assert_eq!(
        dialog_for_slot("equation.edit"),
        Some(ActiveDialog::Equation)
    );
    assert_all_equation_palette_items_compile_and_localize();

    let cat = catalog(Locale::En);
    let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank");

    let mut st = EquationDialogState::default();
    assert_eq!(st.mode, EquationInputMode::Latex);
    assert!(!st.display);

    let frac_snip = EquationStructureCategory::Fractions.templates()[0].latex;
    st.insert_structure_template(frac_snip);
    assert!(st.source_text.contains(frac_snip));

    let alpha_sym = &EquationSymbolCategory::Greek.items()[0];
    st.insert_symbol(alpha_sym.latex, alpha_sym.glyph);
    assert!(st.source_text.contains(alpha_sym.latex));

    assert_equation_preview_diagnostics(&mut st, &session, cat);

    let ins_cmd = st.to_command(cat).expect("insert command");
    assert_eq!(ins_cmd.command.as_str(), "insert.equation");
    let ins_out = session
        .execute_command(ins_cmd)
        .expect("exec insert.equation");
    let eq_id = ins_out.data["equationId"].as_u64().expect("equationId");

    let mut edit_st =
        EquationDialogState::from_session(&mut session, Some(eq_id), Some("equation.edit"));
    assert_eq!(edit_st.editing_equation_id, Some(eq_id));
    assert!(edit_st.display);
    assert!(!edit_st.source_text.trim().is_empty());

    let tpl_st = EquationDialogState::from_session(&mut session, None, Some("equation.integral"));
    assert_eq!(tpl_st.editing_equation_id, Some(eq_id));
    assert_eq!(
        tpl_st.active_structure_cat,
        EquationStructureCategory::Integrals
    );
    assert!(tpl_st.source_text.contains(r"\int_{a}^{b}"));

    let fresh_st = EquationDialogState::from_session(&mut session, None, Some("insert.equation"));
    assert_eq!(fresh_st.editing_equation_id, None);
    assert!(fresh_st.source_text.is_empty());

    edit_st.source_text = r"\int_{0}^{1} x^{2}\,dx".to_owned();
    edit_st.display = false;
    let upd_cmd = edit_st.to_command(cat).expect("update command");
    assert_eq!(upd_cmd.command.as_str(), "equation.update");
    assert_eq!(upd_cmd.params["equationId"].as_u64(), Some(eq_id));
    session
        .execute_command(upd_cmd)
        .expect("exec equation.update");

    let insp = session
        .execute_command(CommandRequest::new(
            CommandId::new("equation.inspect").expect("id"),
            json!({ "equationId": eq_id }),
        ))
        .expect("inspect updated equation");
    assert_eq!(insp.data["display"].as_bool(), Some(false));
    assert!(
        insp.data["latex"]
            .as_str()
            .is_some_and(|l| l.contains("int"))
    );

    edit_st.mode = EquationInputMode::Linear;
    edit_st.source_text = "a+b=c".to_owned();
    let lin_tile = edit_st
        .render_preview_tile(session.package(), session.fonts(), false, 320, 110)
        .expect("linear preview tile");
    assert_eq!(lin_tile.width_px, 320);
    let lin_cmd = edit_st.to_command(cat).expect("linear update command");
    assert_eq!(lin_cmd.command.as_str(), "equation.update");
    assert_eq!(lin_cmd.params["linearText"].as_str(), Some("a+b=c"));
}

#[test]
fn linear_mode_preserves_display_placement_in_preview_and_commands() {
    use rocx_i18n::{Locale, catalog};

    use super::super::{EquationDialogState, EquationInputMode};

    let cat = catalog(Locale::En);
    let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
    let mut alloc = rocx_store::NodeIdAllocator::new();

    let mut st = EquationDialogState {
        mode: EquationInputMode::Linear,
        display: true,
        source_text: "a+b=c".to_owned(),
        ..Default::default()
    };
    let para_omml = st
        .compile_preview_omml(&mut alloc)
        .expect("display linear omml");
    assert_eq!(para_omml.local_name.as_ref(), "oMathPara");
    let tile = st
        .render_preview_tile(session.package(), session.fonts(), false, 320, 110)
        .expect("display linear tile");
    assert_eq!(tile.width_px, 320);
    assert!(tile.pixels.iter().skip(3).step_by(4).any(|&a| a > 0));

    st.display = false;
    let inline_omml = st
        .compile_preview_omml(&mut alloc)
        .expect("inline linear omml");
    assert_eq!(inline_omml.local_name.as_ref(), "oMath");
    st.display = true;

    let ins_cmd = st.to_command(cat).expect("linear insert cmd");
    assert_eq!(ins_cmd.command.as_str(), "insert.equation");
    assert_eq!(ins_cmd.params["linearText"].as_str(), Some("a+b=c"));
    assert_eq!(ins_cmd.params["display"].as_bool(), Some(true));

    let eq_id = session
        .execute_command(ins_cmd)
        .expect("exec linear insert")
        .data["equationId"]
        .as_u64()
        .expect("eq_id");
    let insp = eq_test_exec(
        &mut session,
        "equation.inspect",
        json!({ "equationId": eq_id }),
    );
    assert_eq!(insp["display"].as_bool(), Some(true));
    assert!(
        insp["ommlXml"]
            .as_str()
            .is_some_and(|x| x.contains("oMathPara"))
    );

    let mut edit_st =
        EquationDialogState::from_session(&mut session, Some(eq_id), Some("equation.edit"));
    assert_eq!(edit_st.editing_equation_id, Some(eq_id));
    assert!(edit_st.display);

    edit_st.mode = EquationInputMode::Linear;
    edit_st.source_text = "x^2+y^2=r^2".to_owned();
    let upd_cmd = edit_st.to_command(cat).expect("linear display update cmd");
    assert_eq!(upd_cmd.command.as_str(), "equation.update");
    assert_eq!(upd_cmd.params["display"].as_bool(), Some(true));
    session
        .execute_command(upd_cmd)
        .expect("exec linear display update");

    let insp_after = eq_test_exec(
        &mut session,
        "equation.inspect",
        json!({ "equationId": eq_id }),
    );
    assert_eq!(insp_after["display"].as_bool(), Some(true));
    assert!(
        insp_after["ommlXml"]
            .as_str()
            .is_some_and(|x| x.contains("oMathPara"))
    );

    edit_st.display = false;
    let inline_upd = edit_st.to_command(cat).expect("linear inline update cmd");
    assert_eq!(inline_upd.params["display"].as_bool(), Some(false));
    session
        .execute_command(inline_upd)
        .expect("exec linear inline update");

    let insp_inline = eq_test_exec(
        &mut session,
        "equation.inspect",
        json!({ "equationId": eq_id }),
    );
    assert_eq!(insp_inline["display"].as_bool(), Some(false));
    assert!(
        insp_inline["ommlXml"]
            .as_str()
            .is_some_and(|x| !x.contains("oMathPara"))
    );
}

#[test]
fn equation_id_near_caret_resolves_second_equation_in_nested_blocks() {
    use rocx_commands::DocumentSelection;
    use rocx_contracts::{NodeId, PartId};
    use rocx_layout::CaretPosition;
    use rocx_store::{NoteKind, StoryScope};

    // 1. Table cell in main body
    let mut s_tbl = EditorSession::new_blank(SessionConfig::default()).expect("blank");
    let tbl = eq_test_exec(&mut s_tbl, "table.insert", json!({ "rows": 2, "cols": 2 }));
    let tbl_id = NodeId(tbl["tableId"].as_u64().expect("tableId"));
    let tbl_elem = rocx_store::ops::find_element_in_part(s_tbl.package().main_part(), tbl_id)
        .expect("tbl elem");
    let mut cell_ps = Vec::new();
    collect_eq_test_p_ids(tbl_elem, &mut cell_ps);
    s_tbl
        .set_selection(DocumentSelection::collapsed(
            StoryScope::Body,
            CaretPosition {
                part_id: s_tbl.package().main_part_id().clone(),
                paragraph_id: cell_ps[0],
                utf16_offset: 0,
            },
        ))
        .expect("select cell p");
    assert_second_equation_selected_at_caret(&mut s_tbl);

    // 2. Header and footer stories
    for kind in ["header", "footer"] {
        let mut s_hf = EditorSession::new_blank(SessionConfig::default()).expect("blank");
        let _ = eq_test_exec(
            &mut s_hf,
            "insert.headerFooter",
            json!({
                "action": "enter",
                "kind": kind,
                "type": "default",
                "sectionIndex": 0,
                "createIfMissing": true
            }),
        );
        assert_second_equation_selected_at_caret(&mut s_hf);
    }

    // 3. Footnote and endnote stories
    for (cmd_id, part_path, note_kind) in [
        ("insert.footnote", "word/footnotes.xml", NoteKind::Footnote),
        ("insert.endnote", "word/endnotes.xml", NoteKind::Endnote),
    ] {
        let mut s_note = EditorSession::new_blank(SessionConfig::default()).expect("blank");
        let _ = eq_test_exec(&mut s_note, cmd_id, json!({ "text": "Note: " }));
        let part_id = PartId::new(part_path).expect("part id");
        let part = s_note.package().part(&part_id).expect("notes part");
        let mut note_ps = Vec::new();
        collect_eq_test_p_ids(&part.root, &mut note_ps);
        let note_p = *note_ps.last().expect("user note paragraph");
        s_note
            .set_selection(DocumentSelection::collapsed(
                StoryScope::NotesPart { note_kind },
                CaretPosition {
                    part_id,
                    paragraph_id: note_p,
                    utf16_offset: 0,
                },
            ))
            .expect("select note p");
        assert_second_equation_selected_at_caret(&mut s_note);
    }
}
