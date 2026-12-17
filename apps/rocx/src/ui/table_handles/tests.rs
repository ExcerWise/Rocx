use super::*;
use rocx_commands::{CommandRequest, DocumentSelection, EditorSession, SessionConfig};
use rocx_contracts::{CommandId, DocumentViewMode, NodeId};
use rocx_layout::{BlockBox, CaretPosition, TableBox};
use rocx_store::{OoxmlNode, StoryScope, ops::find_element_in_part};
use serde_json::json;

fn first_table_box(layout: &DocumentLayout, page_index: usize) -> &TableBox {
    layout.pages[page_index]
        .columns
        .iter()
        .flat_map(|c| c.blocks.iter())
        .find_map(|b| match b {
            BlockBox::Table(t) => Some(t.as_ref()),
            BlockBox::Paragraph(_) | BlockBox::SubDocument(_) => None,
        })
        .expect("expected laid-out TableBox")
}

fn setup_table_session(rows: usize, cols: usize) -> EditorSession {
    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.insertText").unwrap(),
            json!({ "text": "Above table" }),
        ))
        .unwrap();
    session
        .execute_command(CommandRequest::new(
            CommandId::new("table.insert").unwrap(),
            json!({ "rows": rows, "cols": cols }),
        ))
        .unwrap();
    session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.insertText").unwrap(),
            json!({ "text": "CellA" }),
        ))
        .unwrap();
    let _ = session.ensure_layout().unwrap();
    session
}

fn xml_tbl_grid_widths_pt(session: &EditorSession, table_id: NodeId) -> Vec<f64> {
    let part = session.package().main_part();
    let tbl = find_element_in_part(part, table_id).expect("tbl");
    let grid = tbl
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("tblGrid"))
        .expect("tblGrid");
    grid.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .filter(|e| e.is_wml("gridCol"))
        .map(|gc| gc.wml_attr("w").unwrap().parse::<f64>().unwrap() / 20.0)
        .collect()
}

fn xml_row_count(session: &EditorSession, table_id: NodeId) -> usize {
    let part = session.package().main_part();
    let tbl = find_element_in_part(part, table_id).expect("tbl");
    tbl.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .filter(|e| e.is_wml("tr"))
        .count()
}

fn xml_col_count(session: &EditorSession, table_id: NodeId) -> usize {
    xml_tbl_grid_widths_pt(session, table_id).len()
}

fn assert_basic_handle_hits(handles: &[TableOverlayHandles], tbl_id: NodeId, zoom: f64) {
    let h = &handles[0];
    let col0_x = h.col_borders[0].x_pt;
    let row0_mid_y = (h.row_borders[0].top_pt + h.row_borders[0].bottom_pt) * 0.5;
    let hit_col0 = hit_test_table_handle(handles, 0, (col0_x + 3.5, row0_mid_y), zoom, false);
    assert_eq!(
        hit_col0,
        Some(TableHandleKind::ColumnBorder {
            table_id: tbl_id,
            col_index: 0,
        })
    );
    assert_eq!(hit_col0.unwrap().cursor_style(), CursorStyle::ResizeColumn);
    assert_eq!(
        hit_test_table_handle(handles, 0, (col0_x + 6.0, row0_mid_y), zoom, false),
        None
    );

    let outer_x = h.col_borders[2].x_pt;
    assert_eq!(
        hit_test_table_handle(handles, 0, (outer_x - 3.0, row0_mid_y), zoom, false),
        Some(TableHandleKind::ColumnBorder {
            table_id: tbl_id,
            col_index: 2,
        })
    );

    let row0_y = h.row_borders[0].bottom_pt;
    let col0_mid_x = h.table_rect.x0 + h.col_widths_pt[0] * 0.5;
    let hit_row0 = hit_test_table_handle(handles, 0, (col0_mid_x, row0_y - 3.5), zoom, false);
    assert_eq!(
        hit_row0,
        Some(TableHandleKind::RowBorder {
            table_id: tbl_id,
            row_id: h.row_borders[0].row_id,
            row_index: 0,
        })
    );
    assert_eq!(hit_row0.unwrap().cursor_style(), CursorStyle::ResizeRow);

    let grip_c = (
        (h.select_all_rect_pt.x0 + h.select_all_rect_pt.x1) * 0.5,
        (h.select_all_rect_pt.y0 + h.select_all_rect_pt.y1) * 0.5,
    );
    assert_eq!(
        hit_test_table_handle(handles, 0, grip_c, zoom, false),
        Some(TableHandleKind::SelectAll { table_id: tbl_id })
    );

    let row_pill = &h.row_inserters[1];
    assert_eq!(
        hit_test_table_handle(
            handles,
            0,
            (row_pill.center_pt.0 - 3.0, row_pill.center_pt.1),
            zoom,
            false
        ),
        Some(TableHandleKind::InsertRow {
            table_id: tbl_id,
            row_index: 1,
        })
    );
    let col_pill = &h.col_inserters[1];
    assert_eq!(
        hit_test_table_handle(
            handles,
            0,
            (col_pill.center_pt.0, col_pill.center_pt.1 - 3.0),
            zoom,
            false
        ),
        Some(TableHandleKind::InsertColumn {
            table_id: tbl_id,
            col_index: 1,
        })
    );
}

fn assert_suppressed_modes(
    session: &mut EditorSession,
    layout: &DocumentLayout,
    handles: &[TableOverlayHandles],
    page_h: f64,
) {
    let h = &handles[0];
    let row0_mid_y = (h.row_borders[0].top_pt + h.row_borders[0].bottom_pt) * 0.5;
    assert_eq!(
        hit_test_table_handle(handles, 0, (h.col_borders[0].x_pt, row0_mid_y), 1.0, true),
        None
    );
    for mode in [
        DocumentViewMode::ReadMode,
        DocumentViewMode::PrintPreview,
        DocumentViewMode::Outline,
    ] {
        session.set_view_mode(mode);
        assert!(
            TableOverlayHandles::from_session_page(session, layout, 0, (0.0, page_h), 1.0, None)
                .is_empty()
        );
    }
    session.set_view_mode(DocumentViewMode::PrintLayout);
    for edit in ["readOnly", "comments"] {
        session
            .execute_command(CommandRequest::new(
                CommandId::new("review.setDocumentProtection").unwrap(),
                json!({ "edit": edit, "enforced": true }),
            ))
            .unwrap();
        assert!(
            TableOverlayHandles::from_session_page(session, layout, 0, (0.0, page_h), 1.0, None)
                .is_empty()
        );
    }
    session
        .execute_command(CommandRequest::new(
            CommandId::new("review.setDocumentProtection").unwrap(),
            json!({ "edit": "none", "enforced": false }),
        ))
        .unwrap();
    session
        .execute_command(CommandRequest::new(
            CommandId::new("review.toggleTrackChanges").unwrap(),
            json!({ "enabled": true }),
        ))
        .unwrap();
    assert!(
        TableOverlayHandles::from_session_page(session, layout, 0, (0.0, page_h), 1.0, None)
            .is_empty()
    );
    session
        .execute_command(CommandRequest::new(
            CommandId::new("review.toggleTrackChanges").unwrap(),
            json!({ "enabled": false }),
        ))
        .unwrap();
}

fn assert_col_and_row_resize_with_undo(session: &mut EditorSession, tbl_id: NodeId, page_h: f64) {
    let layout = session.ensure_layout().unwrap().clone();
    let handles =
        TableOverlayHandles::from_session_page(session, &layout, 0, (0.0, page_h), 1.0, None);
    let h = &handles[0];
    let orig_widths = xml_tbl_grid_widths_pt(session, tbl_id);
    let row0_mid_y = (h.row_borders[0].top_pt + h.row_borders[0].bottom_pt) * 0.5;
    let col_preview = preview_table_resize(
        h,
        TableHandleKind::ColumnBorder {
            table_id: tbl_id,
            col_index: 0,
        },
        (h.table_rect.x0 + 4.0, row0_mid_y),
        false,
        18.0,
        false,
    )
    .expect("col preview");
    if let TableResizePreview::Column { widths_pt, .. } = &col_preview {
        assert!((widths_pt[0] - 18.0).abs() < 0.05);
        assert!(((widths_pt[0] + widths_pt[1]) - (orig_widths[0] + orig_widths[1])).abs() < 0.1);
    } else {
        panic!("expected Column preview");
    }
    assert!(commit_table_resize(session, h, &col_preview).unwrap());
    let resized_widths = xml_tbl_grid_widths_pt(session, tbl_id);
    assert!((resized_widths[0] - 18.0).abs() < 0.1);
    assert!((resized_widths[2] - orig_widths[2]).abs() < 0.1);
    assert!(session.undo().is_some());
    let restored = xml_tbl_grid_widths_pt(session, tbl_id);
    assert!((restored[0] - orig_widths[0]).abs() < 0.1);

    let layout2 = session.ensure_layout().unwrap().clone();
    let handles2 =
        TableOverlayHandles::from_session_page(session, &layout2, 0, (0.0, page_h), 1.0, None);
    let h2 = &handles2[0];
    let orig_row0_h = h2.row_borders[0].bottom_pt - h2.row_borders[0].top_pt;
    let col0_mid_x = h2.table_rect.x0 + h2.col_widths_pt[0] * 0.5;
    let min_preview = preview_table_resize(
        h2,
        TableHandleKind::RowBorder {
            table_id: tbl_id,
            row_id: h2.row_borders[0].row_id,
            row_index: 0,
        },
        (col0_mid_x, h2.row_borders[0].top_pt + 3.0),
        false,
        18.0,
        false,
    )
    .expect("min row preview");
    assert!(
        matches!(min_preview, TableResizePreview::Row { height_pt, .. } if (height_pt - 12.0).abs() < 0.05)
    );
    let grow_preview = preview_table_resize(
        h2,
        TableHandleKind::RowBorder {
            table_id: tbl_id,
            row_id: h2.row_borders[0].row_id,
            row_index: 0,
        },
        (col0_mid_x, h2.row_borders[0].top_pt + 54.0),
        false,
        18.0,
        false,
    )
    .expect("grow row preview");
    assert!(commit_table_resize(session, h2, &grow_preview).unwrap());
    let grown = session.ensure_layout().unwrap().clone();
    assert!((first_table_box(&grown, 0).rows[0].rect.height() - 54.0).abs() < 0.25);
    assert!(session.undo().is_some());
    let undone = session.ensure_layout().unwrap().clone();
    assert!((first_table_box(&undone, 0).rows[0].rect.height() - orig_row0_h).abs() < 0.25);
}

fn assert_select_all_and_inline_inserts(session: &mut EditorSession, tbl_id: NodeId, page_h: f64) {
    let layout = session.ensure_layout().unwrap().clone();
    let handles =
        TableOverlayHandles::from_session_page(session, &layout, 0, (0.0, page_h), 1.0, None);
    let h = &handles[0];
    let doc_first_para = session.store().body().index().paragraphs()[0];
    session
        .set_selection(DocumentSelection::collapsed(
            StoryScope::Body,
            CaretPosition {
                part_id: session.package().main_part_id().clone(),
                paragraph_id: doc_first_para,
                utf16_offset: 0,
            },
        ))
        .unwrap();
    assert!(commit_table_select_all(session, h).unwrap());
    let ordered = session.ordered_selection();
    assert_eq!(Some(ordered.start.paragraph_id), h.first_para_id);
    assert_eq!(ordered.start.utf16_offset, 0);
    assert_eq!(Some(ordered.end.paragraph_id), h.last_para_id);
    assert_eq!(ordered.end.utf16_offset, h.last_para_utf16_len);
    assert_eq!(session.selection().table_cells().len(), 6);

    session
        .set_selection(DocumentSelection::collapsed(
            StoryScope::Body,
            CaretPosition {
                part_id: session.package().main_part_id().clone(),
                paragraph_id: doc_first_para,
                utf16_offset: 0,
            },
        ))
        .unwrap();
    let prev_rows = xml_row_count(session, tbl_id);
    let prev_cols = xml_col_count(session, tbl_id);
    assert!(
        commit_table_insert(
            session,
            h,
            TableHandleKind::InsertRow {
                table_id: tbl_id,
                row_index: 1,
            }
        )
        .unwrap()
    );
    assert_eq!(xml_row_count(session, tbl_id), prev_rows + 1);
    assert!(session.undo().is_some());
    assert_eq!(xml_row_count(session, tbl_id), prev_rows);

    assert!(
        commit_table_insert(
            session,
            h,
            TableHandleKind::InsertColumn {
                table_id: tbl_id,
                col_index: 1,
            }
        )
        .unwrap()
    );
    assert_eq!(xml_col_count(session, tbl_id), prev_cols + 1);
    assert!(session.undo().is_some());
    assert_eq!(xml_col_count(session, tbl_id), prev_cols);
}

#[test]
fn table_canvas_handles_hit_test_resize_columns_rows_select_all_and_insert_inline() {
    let mut session = setup_table_session(2, 3);
    let layout = session.ensure_layout().unwrap().clone();
    let page_h = layout.pages[0].height_pt;
    let tbl_id = first_table_box(&layout, 0).node_id;
    let handles =
        TableOverlayHandles::from_session_page(&session, &layout, 0, (0.0, page_h), 1.0, None);
    assert_eq!(handles.len(), 1);
    assert_eq!(handles[0].col_borders.len(), 3);
    assert_eq!(handles[0].row_borders.len(), 2);

    assert_basic_handle_hits(&handles, tbl_id, 1.0);
    assert_suppressed_modes(&mut session, &layout, &handles, page_h);
    assert_col_and_row_resize_with_undo(&mut session, tbl_id, page_h);
    assert_select_all_and_inline_inserts(&mut session, tbl_id, page_h);
}

#[test]
fn table_canvas_handles_outer_border_locked_sdt_forms_header_and_nested() {
    // 1. Outer right border resize + single undo + nested table priority.
    let mut session = setup_table_session(2, 2);
    let layout0 = session.ensure_layout().unwrap().clone();
    let page_h = layout0.pages[0].height_pt;
    let outer_tbl_id = first_table_box(&layout0, 0).node_id;
    let handles0 =
        TableOverlayHandles::from_session_page(&session, &layout0, 0, (0.0, page_h), 1.0, None);
    let orig_w = xml_tbl_grid_widths_pt(&session, outer_tbl_id);
    let outer_preview = preview_table_resize(
        &handles0[0],
        TableHandleKind::ColumnBorder {
            table_id: outer_tbl_id,
            col_index: 1,
        },
        (
            handles0[0].col_borders[1].x_pt - 36.0,
            handles0[0].table_rect.y0 + 10.0,
        ),
        false,
        18.0,
        false,
    )
    .expect("outer preview");
    assert!(commit_table_resize(&mut session, &handles0[0], &outer_preview).unwrap());
    let after_outer = xml_tbl_grid_widths_pt(&session, outer_tbl_id);
    assert!((after_outer[0] - orig_w[0]).abs() < 0.1);
    assert!(after_outer[1] < orig_w[1] - 10.0 && after_outer[1] >= 18.0);
    assert!(session.undo().is_some());

    // Insert nested table inside cell 0 and verify nested table handles are emitted before outer table.
    session
        .execute_command(CommandRequest::new(
            CommandId::new("table.insert").unwrap(),
            json!({ "rows": 2, "cols": 2 }),
        ))
        .unwrap();
    let nested_layout = session.ensure_layout().unwrap().clone();
    let nested_handles = TableOverlayHandles::from_session_page(
        &session,
        &nested_layout,
        0,
        (0.0, page_h),
        1.0,
        None,
    );
    assert_eq!(nested_handles.len(), 2);
    assert_ne!(nested_handles[0].table_id, outer_tbl_id);
    assert_eq!(nested_handles[1].table_id, outer_tbl_id);

    // 2. Header/Footer story scoping: header table active only when in HeaderFooter story.
    let mut hf_session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    hf_session
        .execute_command(CommandRequest::new(
            CommandId::new("table.insert").unwrap(),
            json!({ "rows": 2, "cols": 2 }),
        ))
        .unwrap();
    let body_tbl_id = first_table_box(hf_session.ensure_layout().unwrap(), 0).node_id;
    hf_session
        .execute_command(CommandRequest::new(
            CommandId::new("insert.headerFooter").unwrap(),
            json!({ "action": "create", "kind": "header", "type": "default" }),
        ))
        .unwrap();
    let main_id = hf_session.package().main_part_id().clone();
    let header_rel_id = hf_session
        .package()
        .relationships()
        .for_owner(Some(&main_id))
        .iter()
        .find(|r| r.rel_type == rocx_store::REL_TYPE_HEADER)
        .expect("header rel")
        .id
        .clone();
    let header_story = StoryScope::HeaderFooter {
        rel_id: header_rel_id,
    };
    hf_session
        .set_story_and_collapse(header_story.clone())
        .unwrap();
    hf_session
        .execute_command(CommandRequest::new(
            CommandId::new("table.insert").unwrap(),
            json!({ "rows": 2, "cols": 2 }),
        ))
        .unwrap();
    let hf_layout = hf_session.ensure_layout().unwrap().clone();
    let hf_handles = TableOverlayHandles::from_session_page(
        &hf_session,
        &hf_layout,
        0,
        (0.0, hf_layout.pages[0].height_pt),
        1.0,
        None,
    );
    assert_eq!(hf_handles.len(), 1);
    assert_ne!(hf_handles[0].table_id, body_tbl_id);

    // Back in Body -> only body table gets handles.
    hf_session.set_story_and_collapse(StoryScope::Body).unwrap();
    let body_only = TableOverlayHandles::from_session_page(
        &hf_session,
        &hf_layout,
        0,
        (0.0, hf_layout.pages[0].height_pt),
        1.0,
        None,
    );
    assert_eq!(body_only.len(), 1);
    assert_eq!(body_only[0].table_id, body_tbl_id);

    // 3. Forms protection & locked SDT suppress target table handles.
    hf_session
        .execute_command(CommandRequest::new(
            CommandId::new("review.setDocumentProtection").unwrap(),
            json!({ "edit": "forms", "enforced": true }),
        ))
        .unwrap();
    assert!(
        TableOverlayHandles::from_session_page(
            &hf_session,
            &hf_layout,
            0,
            (0.0, hf_layout.pages[0].height_pt),
            1.0,
            None
        )
        .is_empty()
    );

    let mut sdt_session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    sdt_session
        .execute_command(CommandRequest::new(
            CommandId::new("insert.contentControl").unwrap(),
            json!({ "kind": "richText", "lock": "contentLocked" }),
        ))
        .unwrap();
    let sdt_id = sdt_session.selection().selected_sdt().expect("sdt");
    // Inject a table inside the locked SDT via store directly to verify lock suppression.
    let sdt_elem = find_element_in_part(sdt_session.package().main_part(), sdt_id).unwrap();
    let mut sdt_inner_p = None;
    let sdt_content = sdt_elem
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("sdtContent"))
        .unwrap();
    for ch in &sdt_content.children {
        if let Some(el) = ch.as_element().filter(|e| e.kind == NodeKind::Paragraph) {
            sdt_inner_p = Some(el.id);
        }
    }
    if let Some(anchor_p) = sdt_inner_p {
        sdt_session
            .store_mut()
            .transact_story(
                StoryScope::Body,
                [rocx_store::TreeDocOp::InsertTable {
                    anchor_block_id: anchor_p,
                    insert_after: true,
                    rows: 2,
                    cols: 2,
                    column_widths_twips: None,
                    style_id: None,
                }],
                rocx_store::TransactionOptions::interactive(),
            )
            .unwrap();
        let sdt_layout = sdt_session.ensure_layout().unwrap().clone();
        assert!(
            TableOverlayHandles::from_session_page(
                &sdt_session,
                &sdt_layout,
                0,
                (0.0, sdt_layout.pages[0].height_pt),
                1.0,
                None
            )
            .is_empty()
        );
    }
}

#[test]
fn table_canvas_handles_respect_merged_cell_dividers_snap_crop_and_hide_whitespace() {
    let mut session = setup_table_session(2, 3);
    let layout0 = session.ensure_layout().unwrap().clone();
    let tbl0 = first_table_box(&layout0, 0);
    let tbl_id = tbl0.node_id;
    // Horizontally merge (0, 0) & (0, 1).
    let c00 = tbl0.rows[0].cells[0].node_id;
    let c01 = tbl0.rows[0].cells[1].node_id;
    session
        .execute_command(CommandRequest::new(
            CommandId::new("table.mergeCells").unwrap(),
            json!({ "tableId": tbl_id.0, "cellIds": [c00.0, c01.0] }),
        ))
        .unwrap();
    // Vertically merge (0, 2) & (1, 2).
    let layout1 = session.ensure_layout().unwrap().clone();
    let tbl1 = first_table_box(&layout1, 0);
    let c02 = tbl1.rows[0].cells[1].node_id;
    let c12 = tbl1.rows[1].cells[2].node_id;
    session
        .execute_command(CommandRequest::new(
            CommandId::new("table.mergeCells").unwrap(),
            json!({ "tableId": tbl_id.0, "cellIds": [c02.0, c12.0] }),
        ))
        .unwrap();

    let layout = session.ensure_layout().unwrap().clone();
    let page = &layout.pages[0];
    let handles = TableOverlayHandles::from_session_page(
        &session,
        &layout,
        0,
        (0.0, page.height_pt),
        1.0,
        None,
    );
    let h = &handles[0];

    // Divider between col 0 and col 1 must NOT hit in Row 0 (merged horizontally), MUST hit in Row 1!
    let col0_x = h.col_borders[0].x_pt;
    let row0_mid_y = (h.row_borders[0].top_pt + h.row_borders[0].bottom_pt) * 0.5;
    let row1_mid_y = (h.row_borders[1].top_pt + h.row_borders[1].bottom_pt) * 0.5;
    assert_eq!(
        hit_test_table_handle(&handles, 0, (col0_x, row0_mid_y), 1.0, false),
        None
    );
    assert_eq!(
        hit_test_table_handle(&handles, 0, (col0_x, row1_mid_y), 1.0, false),
        Some(TableHandleKind::ColumnBorder {
            table_id: tbl_id,
            col_index: 0,
        })
    );

    // Row 0 bottom border must NOT hit inside col 2 (merged vertically), MUST hit inside col 0!
    let row0_y = h.row_borders[0].bottom_pt;
    let col2_mid_x = h.col_borders[1].x_pt + h.col_widths_pt[2] * 0.5;
    let col0_mid_x = h.table_rect.x0 + h.col_widths_pt[0] * 0.5;
    assert_eq!(
        hit_test_table_handle(&handles, 0, (col2_mid_x, row0_y), 1.0, false),
        None
    );
    assert_eq!(
        hit_test_table_handle(&handles, 0, (col0_mid_x, row0_y), 1.0, false),
        Some(TableHandleKind::RowBorder {
            table_id: tbl_id,
            row_id: h.row_borders[0].row_id,
            row_index: 0,
        })
    );

    // Snap-to-Grid & Alt bypass.
    let snapped = preview_table_resize(
        h,
        TableHandleKind::ColumnBorder {
            table_id: tbl_id,
            col_index: 0,
        },
        (h.grid_origin_pt.0 + 47.0, row1_mid_y),
        true,
        18.0,
        false,
    )
    .expect("snapped");
    match snapped {
        TableResizePreview::Column { guide_x_pt, .. } => {
            assert!((guide_x_pt - (h.grid_origin_pt.0 + 54.0)).abs() < 0.05);
        }
        TableResizePreview::Row { .. } => panic!("expected Column"),
    }
    let alt_unsnapped = preview_table_resize(
        h,
        TableHandleKind::ColumnBorder {
            table_id: tbl_id,
            col_index: 0,
        },
        (h.grid_origin_pt.0 + 47.0, row1_mid_y),
        true,
        18.0,
        true,
    )
    .expect("alt unsnapped");
    match alt_unsnapped {
        TableResizePreview::Column { guide_x_pt, .. } => {
            assert!((guide_x_pt - (h.grid_origin_pt.0 + 47.0)).abs() < 0.05);
        }
        TableResizePreview::Row { .. } => panic!("expected Column"),
    }

    // Overlapping image crop mode suppression.
    let suppressed = TableOverlayHandles::from_session_page(
        &session,
        &layout,
        0,
        (0.0, page.height_pt),
        1.0,
        Some((0, h.table_rect)),
    );
    assert!(suppressed.is_empty());

    // Hide Whitespace band clamping keeps Select-All grip & top '+' inside visible band.
    let tbl_top = h.table_rect.y0;
    let hw_handles = TableOverlayHandles::from_session_page(
        &session,
        &layout,
        0,
        (tbl_top, h.table_rect.y1),
        1.0,
        None,
    );
    assert_eq!(hw_handles.len(), 1);
    assert!(hw_handles[0].select_all_rect_pt.y0 >= tbl_top - 1e-6);
    assert!(hw_handles[0].col_inserters[0].rect_pt.y0 >= tbl_top - 1e-6);
}

#[test]
fn table_canvas_handles_edge_hover_away_from_corner_and_multipage_pill_page() {
    let mut session = setup_table_session(4, 4);
    let layout = session.ensure_layout().unwrap().clone();
    let page_h = layout.pages[0].height_pt;
    let tbl_id = first_table_box(&layout, 0).node_id;
    for r in 0..4 {
        let row_id = first_table_box(&layout, 0).rows[r].node_id;
        session
            .execute_command(CommandRequest::new(
                CommandId::new("table.rowHeight").unwrap(),
                json!({ "rowId": row_id.0, "heightPt": 36.0, "rule": "exact" }),
            ))
            .unwrap();
    }
    let layout = session.ensure_layout().unwrap().clone();
    let handles =
        TableOverlayHandles::from_session_page(&session, &layout, 0, (0.0, page_h), 1.0, None);
    let h = &handles[0];

    // Hover inside left edge at row 3 boundary (x = x0 + 8 -> outside pill circle, near_top == false).
    let row3_y = h.row_borders[2].bottom_pt;
    assert!(row3_y - h.table_rect.y0 > TABLE_HOVER_MARGIN_PX + 10.0);
    assert_eq!(
        hovered_table_and_inserter(&handles, 0, (h.table_rect.x0 + 8.0, row3_y), 1.0),
        Some((
            tbl_id,
            Some(TableHandleKind::InsertRow {
                table_id: tbl_id,
                row_index: 3,
            })
        ))
    );

    // Hover inside top edge at col 3 boundary (y = y0 + 8 -> outside pill circle, near_left == false).
    let col3_x = h.col_borders[2].x_pt;
    assert!(col3_x - h.table_rect.x0 > TABLE_HOVER_MARGIN_PX + 10.0);
    assert_eq!(
        hovered_table_and_inserter(&handles, 0, (col3_x, h.table_rect.y0 + 8.0), 1.0),
        Some((
            tbl_id,
            Some(TableHandleKind::InsertColumn {
                table_id: tbl_id,
                col_index: 3,
            })
        ))
    );

    // Multi-page split table: hovering a pill on page 1 must resolve page 1's pill, not page 0's.
    let mut mp_session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    mp_session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.insertText").unwrap(),
            json!({ "text": "Intro above split table" }),
        ))
        .unwrap();
    mp_session
        .execute_command(CommandRequest::new(
            CommandId::new("table.insert").unwrap(),
            json!({ "rows": 24, "cols": 2 }),
        ))
        .unwrap();
    let mp_layout0 = mp_session.ensure_layout().unwrap().clone();
    let mp_tbl_id = first_table_box(&mp_layout0, 0).node_id;
    for row in first_table_box(&mp_layout0, 0).rows.iter() {
        mp_session
            .execute_command(CommandRequest::new(
                CommandId::new("table.rowHeight").unwrap(),
                json!({ "rowId": row.node_id.0, "heightPt": 48.0, "rule": "exact" }),
            ))
            .unwrap();
    }
    let mp_layout = mp_session.ensure_layout().unwrap().clone();
    assert!(
        mp_layout.pages.len() >= 2,
        "expected multi-page split table"
    );
    let band_map: BTreeMap<usize, (f64, f64)> = mp_layout
        .pages
        .iter()
        .map(|p| (p.page_index, (0.0, p.height_pt)))
        .collect();
    let mp_handles =
        extract_visible_table_handles(&mp_session, &mp_layout, &[0, 1], &band_map, 1.0, None);
    assert_eq!(mp_handles.len(), 2);
    assert!((mp_handles[0].table_rect.y0 - mp_handles[1].table_rect.y0).abs() > 5.0);

    let col_kind = TableHandleKind::InsertColumn {
        table_id: mp_tbl_id,
        col_index: 1,
    };
    let p1_expected_pill = mp_handles[1].col_inserters[1];
    let p1_resolved = hovered_pill_for_table_handle(&mp_handles, 1, col_kind)
        .expect("page 1 column inserter pill");
    assert!(
        (p1_resolved.center_pt.1 - p1_expected_pill.center_pt.1).abs() < 1e-6,
        "expected page 1 pill y={}, got y={}",
        p1_expected_pill.center_pt.1,
        p1_resolved.center_pt.1
    );
}
