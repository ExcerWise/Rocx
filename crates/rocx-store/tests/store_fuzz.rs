#![forbid(unsafe_code)]

mod common;

use std::collections::BTreeMap;

use rocx_contracts::{NodeId, PartId};
use rocx_store::{
    BorderEdgeName, BorderEdgeWrite, ContentControlKind, ContentControlLock, ContentControlValue,
    DrawingCrop, DrawingWrap, DrawingWrapText, EquationInput, HeaderFooterKind, HeaderFooterType,
    LifecycleOp, ListKind, NodeKind, NoteKind, NoteNumberFormat, NotePosition, NoteRestartRule,
    OoxmlNode, OoxmlProperty, PageFieldKind, PageOrientation, PartIndex, StoreRejection,
    StoryScope, StyleDefinition, StyleKind, StyleOp, StylePatch, TabAlignment, TabLeader,
    TabStopWrite, TableAlignment, TableBorderEdge, TableBorderWrite, TableCellVerticalAlignment,
    TableRowHeightRule, TransactionOptions, TreeDocOp, TreePackageStore, WatermarkSpec,
    canonical_ooxml_hash, get_style, project_final_paragraph_text, validate_package_invariants,
    validate_part,
};

use common::{
    TINY_PNG_BYTES, WML_NS, assert_d9_round_trip, find_element_ref, find_elements_by_kind,
    open_docx,
};

struct Xorshift64(u64);

impl Xorshift64 {
    fn new(seed: u64) -> Self {
        Self(if seed == 0 {
            0x9E37_79B9_7F4A_7C15
        } else {
            seed
        })
    }

    fn next_u64(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }

    fn gen_range(&mut self, upper: usize) -> usize {
        if upper == 0 {
            0
        } else {
            (self.next_u64() as usize) % upper
        }
    }
}

fn verify_store_invariants(store: &TreePackageStore) {
    let pkg = store.snapshot();
    validate_package_invariants(&pkg).expect("package invariants hold");
    for part in pkg.parts().values() {
        validate_part(part).expect("part tree invariants hold");
    }

    let rebuilt = PartIndex::build(pkg.main_part());
    let live = store.body().index();
    assert_eq!(rebuilt.paragraphs(), live.paragraphs());
    assert_eq!(rebuilt.tables(), live.tables());
    assert_eq!(rebuilt.drawings(), live.drawings());
    assert_eq!(rebuilt.content_controls(), live.content_controls());
    assert_eq!(rebuilt.bookmarks(), live.bookmarks());
    assert_eq!(rebuilt.node_count(), live.node_count());
}

fn build_seed_store() -> TreePackageStore {
    let doc_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:document xmlns:w="{WML_NS}">
        <w:body>
            <w:p><w:r><w:t>Seed alpha</w:t></w:r></w:p>
            <w:p><w:r><w:t>a😀b</w:t></w:r></w:p>
            <w:tbl><w:tblGrid><w:gridCol w:w="2400"/><w:gridCol w:w="2400"/></w:tblGrid>
                <w:tr><w:tc><w:p><w:r><w:t>C00</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>C01</w:t></w:r></w:p></w:tc></w:tr>
                <w:tr><w:tc><w:p><w:r><w:t>C10</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>C11</w:t></w:r></w:p></w:tc></w:tr>
            </w:tbl>
            <w:p><w:r><w:t>Tail paragraph</w:t></w:r></w:p>
            <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
        </w:body></w:document>"#
    );
    TreePackageStore::new(open_docx(&doc_xml, None, None))
}

fn paragraph_utf16_len(store: &TreePackageStore, pid: NodeId) -> usize {
    let part = store.package().main_part();
    let Some(elem) = find_element_ref(&part.root, pid) else {
        return 0;
    };
    project_final_paragraph_text(elem).encode_utf16().count()
}

fn pick_paragraph(store: &TreePackageStore, rng: &mut Xorshift64) -> Option<NodeId> {
    let paras = store.body().index().paragraphs();
    if paras.is_empty() {
        None
    } else {
        Some(paras[rng.gen_range(paras.len())])
    }
}

fn all_part_hashes(store: &TreePackageStore) -> BTreeMap<PartId, String> {
    store
        .snapshot()
        .parts()
        .iter()
        .map(|(id, part)| (id.clone(), canonical_ooxml_hash(part)))
        .collect()
}

fn assert_recoverable_rejection(err: &StoreRejection) {
    match err {
        StoreRejection::TreeInvariant(code) => {
            panic!("unexpected tree invariant rejection: {code}")
        }
        StoreRejection::PackageInvariant(code) => {
            panic!("unexpected package invariant rejection: {code}")
        }
        StoreRejection::InvalidOperation(msg) if msg.contains("panicked") => {
            panic!("transaction panicked inside store: {msg}")
        }
        _ => {}
    }
}

fn apply_checked_body_op(store: &mut TreePackageStore, op: TreeDocOp) -> bool {
    let rev_before = store.revision();
    let hashes_before = all_part_hashes(store);

    match store.transact_story(StoryScope::Body, [op], TransactionOptions::interactive()) {
        Ok(_) => {
            verify_store_invariants(store);
            true
        }
        Err(ref err) => {
            assert_recoverable_rejection(err);
            assert_eq!(store.revision(), rev_before);
            assert_eq!(all_part_hashes(store), hashes_before);
            verify_store_invariants(store);
            false
        }
    }
}

fn step_text_and_formatting(
    store: &mut TreePackageStore,
    rng: &mut Xorshift64,
    seq: usize,
) -> bool {
    let Some(pid) = pick_paragraph(store, rng) else {
        return false;
    };
    let len = paragraph_utf16_len(store, pid);
    let offset = rng.gen_range(len.saturating_add(1));
    let op = match rng.gen_range(12) {
        0 => TreeDocOp::InsertText {
            paragraph_id: pid,
            offset,
            text: format!("w{seq}"),
        },
        1 => {
            let end = offset + rng.gen_range(len.saturating_sub(offset).saturating_add(1));
            TreeDocOp::DeleteText {
                paragraph_id: pid,
                start: offset,
                end,
            }
        }
        2 => TreeDocOp::InsertTab {
            paragraph_id: pid,
            offset,
        },
        3 => TreeDocOp::InsertHardBreak {
            paragraph_id: pid,
            offset,
        },
        4 => TreeDocOp::InsertPageBreak {
            paragraph_id: pid,
            offset,
        },
        5 => TreeDocOp::SplitParagraph {
            paragraph_id: pid,
            offset,
            tail_style_id: None,
        },
        6 => {
            let paras = store.body().index().paragraphs();
            if paras.len() >= 2 {
                let idx = rng.gen_range(paras.len() - 1);
                TreeDocOp::JoinParagraphs {
                    first_id: paras[idx],
                    second_id: paras[idx + 1],
                }
            } else {
                TreeDocOp::DeleteBlock { block_id: pid }
            }
        }
        7 => TreeDocOp::SetRunProperties {
            paragraph_id: pid,
            start: 0,
            end: len.max(1),
            properties: vec![OoxmlProperty::flag("b"), OoxmlProperty::val("sz", "24")],
        },
        8 => TreeDocOp::SetParagraphProperties {
            paragraph_id: pid,
            properties: vec![OoxmlProperty::val("jc", "left")],
            suppress_line_numbers: None,
            suppress_auto_hyphens: None,
        },
        9 => TreeDocOp::SetParagraphMarkProperties {
            paragraph_id: pid,
            properties: vec![OoxmlProperty::flag("i")],
        },
        10 => TreeDocOp::SetParagraphTabStops {
            paragraph_id: pid,
            stops: vec![TabStopWrite {
                position_twips: 1440,
                alignment: TabAlignment::Left,
                leader: TabLeader::Dot,
            }],
            in_force_positions_twips: Vec::new(),
        },
        _ => TreeDocOp::SetParagraphBorders {
            paragraph_id: pid,
            edges: vec![BorderEdgeWrite::new(BorderEdgeName::Bottom, "single")],
        },
    };
    apply_checked_body_op(store, op)
}

fn step_lists_sections_and_tables(store: &mut TreePackageStore, rng: &mut Xorshift64) -> bool {
    let choice = rng.gen_range(12);
    if choice < 3 {
        let Some(pid) = pick_paragraph(store, rng) else {
            return false;
        };
        let op = match choice {
            0 => TreeDocOp::SetListNumbering {
                paragraph_id: pid,
                num_id: Some("1".to_owned()),
                level: Some(0),
                list_kind: Some(ListKind::Bullet),
            },
            1 => TreeDocOp::SetListLevel {
                paragraph_id: pid,
                level: (rng.gen_range(4)) as u8,
            },
            _ => TreeDocOp::SetSectionProperties {
                page_width_twips: Some(12_240),
                page_height_twips: Some(15_840),
                orientation: Some(if rng.gen_range(2) == 0 {
                    PageOrientation::Portrait
                } else {
                    PageOrientation::Landscape
                }),
                margin_top_twips: Some(1440),
                margin_right_twips: None,
                margin_bottom_twips: None,
                margin_left_twips: None,
                anchor_paragraph_id: Some(pid),
            },
        };
        return apply_checked_body_op(store, op);
    }

    let tables = store.body().index().tables().to_vec();
    if tables.is_empty() || choice == 3 {
        if let Some(pid) = pick_paragraph(store, rng) {
            return apply_checked_body_op(
                store,
                TreeDocOp::InsertTable {
                    anchor_block_id: pid,
                    insert_after: true,
                    rows: 2,
                    cols: 2,
                    column_widths_twips: Some(vec![2400, 2400]),
                    style_id: Some("TableGrid".to_owned()),
                },
            );
        }
        return false;
    }

    let table_id = tables[rng.gen_range(tables.len())];
    let Some(tbl) = find_element_ref(&store.package().main_part().root, table_id) else {
        return false;
    };
    let rows: Vec<_> = tbl
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .filter(|e| e.kind == NodeKind::TableRow)
        .collect();
    if rows.is_empty() {
        return false;
    }
    let row = rows[rng.gen_range(rows.len())];
    let cells: Vec<_> = row
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .filter(|e| e.kind == NodeKind::TableCell)
        .collect();

    let op = match choice {
        4 => TreeDocOp::InsertTableRow {
            table_id,
            row_index: rng.gen_range(rows.len() + 1),
        },
        5 => TreeDocOp::DeleteTableRow { row_id: row.id },
        6 => TreeDocOp::InsertTableColumn {
            table_id,
            col_index: 0,
            width_twips: Some(1800),
        },
        7 => TreeDocOp::DeleteTableColumn {
            table_id,
            col_index: 0,
        },
        8 => TreeDocOp::SetTableRowHeight {
            row_id: row.id,
            height_twips: Some(360),
            rule: Some(TableRowHeightRule::AtLeast),
        },
        9 => TreeDocOp::SetTableProperties {
            table_id,
            style_id: None,
            alignment: Some(Some(TableAlignment::Center)),
            width_twips: None,
            borders: Some(vec![TableBorderWrite::new(TableBorderEdge::Top, "single")]),
            header_row_count: None,
        },
        10 if !cells.is_empty() => TreeDocOp::SetTableCellFill {
            cell_ids: vec![cells[0].id],
            fill_hex: Some("F2F2F2".to_owned()),
        },
        _ if !cells.is_empty() => TreeDocOp::SetTableCellVerticalAlignment {
            cell_ids: vec![cells[0].id],
            alignment: Some(TableCellVerticalAlignment::Center),
        },
        _ => return false,
    };
    apply_checked_body_op(store, op)
}

fn step_links_fields_sdt_drawing(
    store: &mut TreePackageStore,
    rng: &mut Xorshift64,
    seq: usize,
) -> bool {
    let Some(pid) = pick_paragraph(store, rng) else {
        return false;
    };
    let len = paragraph_utf16_len(store, pid);
    match rng.gen_range(12) {
        0 => apply_checked_body_op(
            store,
            TreeDocOp::InsertBookmark {
                paragraph_id: pid,
                start: 0,
                end: len.min(2),
                name: format!("bm_{seq}"),
            },
        ),
        1 => {
            if let Some((bm_name, _)) = store.body().index().bookmarks().iter().next() {
                let name = bm_name.clone();
                apply_checked_body_op(store, TreeDocOp::DeleteBookmark { name })
            } else {
                false
            }
        }
        2 if len >= 2 => apply_checked_body_op(
            store,
            TreeDocOp::InsertHyperlink {
                paragraph_id: pid,
                start: 0,
                end: 1,
                url: Some("https://example.org".to_owned()),
                anchor: None,
                tooltip: None,
            },
        ),
        3 => {
            let links = find_elements_by_kind(store.package().main_part(), NodeKind::Hyperlink);
            if let Some(&link_id) = links.first() {
                apply_checked_body_op(
                    store,
                    TreeDocOp::RemoveHyperlink {
                        hyperlink_id: link_id,
                    },
                )
            } else {
                false
            }
        }
        4 => apply_checked_body_op(
            store,
            TreeDocOp::InsertPageField {
                paragraph_id: pid,
                offset: 0,
                kind: PageFieldKind::Page,
                placeholder: Some("1".to_owned()),
            },
        ),
        5 => apply_checked_body_op(
            store,
            TreeDocOp::RefreshFieldResults {
                overrides: BTreeMap::new(),
            },
        ),
        6 => apply_checked_body_op(
            store,
            TreeDocOp::InsertContentControl {
                anchor_id: pid,
                range: None,
                kind: ContentControlKind::Checkbox { checked: false },
                alias: Some(format!("cb_{seq}")),
                tag: None,
                lock: Some(ContentControlLock::Unlocked),
                placeholder: None,
                tab_index: None,
                required: false,
                validation: None,
                insert_after: true,
            },
        ),
        7 => {
            let sdts = store.body().index().content_controls().to_vec();
            if let Some(&sdt_id) = sdts.first() {
                apply_checked_body_op(
                    store,
                    TreeDocOp::SetContentControlValue {
                        sdt_id,
                        value: ContentControlValue::Checkbox(rng.gen_range(2) == 0),
                    },
                )
            } else {
                false
            }
        }
        8 => apply_checked_body_op(
            store,
            TreeDocOp::InsertEquation {
                paragraph_id: pid,
                offset: 0,
                equation: EquationInput::LinearText("x + y = z".to_owned()),
            },
        ),
        9 => apply_checked_body_op(
            store,
            TreeDocOp::InsertDrawing {
                paragraph_id: pid,
                offset: 0,
                width_emu: 914_400,
                height_emu: 914_400,
                content_type: "image/png".to_owned(),
                bytes: TINY_PNG_BYTES.to_vec(),
                name: format!("Pic{seq}"),
                alt_text: None,
                anchor: None,
            },
        ),
        10 => {
            let drawings = store.body().index().drawings().to_vec();
            if let Some(&drawing_id) = drawings.first() {
                apply_checked_body_op(
                    store,
                    TreeDocOp::CropDrawing {
                        drawing_id,
                        crop: DrawingCrop {
                            left: 1_000,
                            top: 1_000,
                            right: 1_000,
                            bottom: 1_000,
                        },
                    },
                )
            } else {
                false
            }
        }
        _ => {
            let drawings = store.body().index().drawings().to_vec();
            if let Some(&drawing_id) = drawings.first() {
                apply_checked_body_op(
                    store,
                    TreeDocOp::SetDrawingWrap {
                        drawing_id,
                        wrap: DrawingWrap::Square {
                            wrap_text: DrawingWrapText::BothSides,
                        },
                    },
                )
            } else {
                false
            }
        }
    }
}

fn apply_fallible_lifecycle_op(store: &mut TreePackageStore, op: &LifecycleOp) -> bool {
    let rev_before = store.revision();
    let hashes_before = all_part_hashes(store);
    match store.apply_lifecycle_op(op, TransactionOptions::interactive()) {
        Ok(_) => {
            verify_store_invariants(store);
            true
        }
        Err(ref err) => {
            assert_recoverable_rejection(err);
            assert_eq!(store.revision(), rev_before);
            assert_eq!(all_part_hashes(store), hashes_before);
            verify_store_invariants(store);
            false
        }
    }
}

fn step_lifecycle_and_styles(
    store: &mut TreePackageStore,
    rng: &mut Xorshift64,
    seq: usize,
) -> bool {
    let succeeded = match rng.gen_range(6) {
        0 => apply_fallible_lifecycle_op(
            store,
            &LifecycleOp::CreateHeaderFooter {
                section_index: 0,
                kind: HeaderFooterKind::Header,
                hf_type: HeaderFooterType::Default,
            },
        ),
        1 => {
            store
                .apply_lifecycle_op(
                    &LifecycleOp::SetWatermark {
                        spec: WatermarkSpec::Text {
                            text: "DRAFT".to_owned(),
                            font_family: None,
                            color_hex: None,
                            diagonal: true,
                            semitransparent: true,
                        },
                        section_index: Some(0),
                    },
                    TransactionOptions::interactive(),
                )
                .expect("SetWatermark must succeed in fuzz harness");
            true
        }
        2 => {
            if let Some(pid) = pick_paragraph(store, rng) {
                apply_fallible_lifecycle_op(
                    store,
                    &LifecycleOp::InsertNote {
                        note_kind: NoteKind::Footnote,
                        paragraph_id: pid,
                        offset: 0,
                        text: format!("Note {seq}"),
                    },
                )
            } else {
                false
            }
        }
        3 => {
            store
                .apply_lifecycle_op(
                    &LifecycleOp::SetNoteProperties {
                        note_kind: NoteKind::Footnote,
                        section_index: None,
                        position: Some(NotePosition::PageBottom),
                        number_format: Some(NoteNumberFormat::Decimal),
                        start_at: Some(1),
                        restart: Some(NoteRestartRule::Continuous),
                    },
                    TransactionOptions::interactive(),
                )
                .expect("SetNoteProperties must succeed in fuzz harness");
            true
        }
        4 => {
            let sid = format!("FuzzStyle{seq}");
            let mut def = StyleDefinition::new(StyleKind::Paragraph, sid.clone(), sid);
            def.based_on = Some("Normal".to_owned());
            def.r_pr = vec![OoxmlProperty::flag("b")];
            store
                .apply_style_op(StyleOp::CreateStyle(def))
                .expect("CreateStyle for unique FuzzStyle{seq} must succeed");
            true
        }
        _ => {
            if get_style(store.package(), "Heading1").is_some() {
                store
                    .apply_style_op(StyleOp::ModifyStyle {
                        style_id: "Heading1".to_owned(),
                        patch: StylePatch {
                            r_pr: Some(vec![
                                OoxmlProperty::flag("b"),
                                OoxmlProperty::val("sz", "30"),
                            ]),
                            ..StylePatch::default()
                        },
                    })
                    .expect("ModifyStyle on Heading1 must succeed");
                true
            } else {
                false
            }
        }
    };
    verify_store_invariants(store);
    succeeded
}

fn step_hostile_ops(store: &mut TreePackageStore, rng: &mut Xorshift64) {
    let rev0 = store.revision();
    let pkg_before = store.snapshot();
    let hashes0 = all_part_hashes(store);

    let res = match rng.gen_range(6) {
        0 => store.transact_story(
            StoryScope::Body,
            [TreeDocOp::InsertText {
                paragraph_id: NodeId(999_999),
                offset: 0,
                text: "nope".to_owned(),
            }],
            TransactionOptions::interactive(),
        ),
        1 => {
            let pid = pick_paragraph(store, rng).unwrap_or(NodeId(1));
            store.transact_story(
                StoryScope::Body,
                [TreeDocOp::InsertComplexField {
                    paragraph_id: pid,
                    offset: 0,
                    instruction: "DDEAUTO evil".to_owned(),
                    result: None,
                }],
                TransactionOptions::interactive(),
            )
        }
        2 => {
            let pid = pick_paragraph(store, rng).unwrap_or(NodeId(1));
            store.transact_story(
                StoryScope::Body,
                [TreeDocOp::InsertHyperlink {
                    paragraph_id: pid,
                    start: 0,
                    end: 1,
                    url: Some("javascript:alert(1)".to_owned()),
                    anchor: None,
                    tooltip: None,
                }],
                TransactionOptions::interactive(),
            )
        }
        3 => {
            let pid = pick_paragraph(store, rng).unwrap_or(NodeId(1));
            store.transact_story(
                StoryScope::Body,
                [TreeDocOp::InsertText {
                    paragraph_id: pid,
                    offset: 100_000,
                    text: "oob".to_owned(),
                }],
                TransactionOptions::interactive(),
            )
        }
        4 => {
            let res = store.apply_style_op(StyleOp::ModifyStyle {
                style_id: "Normal".to_owned(),
                patch: StylePatch {
                    based_on: Some(Some("Normal".to_owned())),
                    ..StylePatch::default()
                },
            });
            assert_eq!(res, Err(StoreRejection::CircularStyleBase));
            res
        }
        _ => {
            // Hostile surrogate split if emoji paragraph exists; otherwise cross-cell join.
            let emoji_p = store
                .body()
                .index()
                .paragraphs()
                .iter()
                .copied()
                .find(|pid| {
                    find_element_ref(&store.package().main_part().root, *pid)
                        .is_some_and(|e| project_final_paragraph_text(e).contains('😀'))
                });
            if let Some(pid) = emoji_p {
                let char_pos = find_element_ref(&store.package().main_part().root, pid)
                    .map(project_final_paragraph_text)
                    .and_then(|t| t.find('😀').map(|b| t[..b].encode_utf16().count() + 1))
                    .unwrap_or(2);
                store.transact_story(
                    StoryScope::Body,
                    [TreeDocOp::InsertText {
                        paragraph_id: pid,
                        offset: char_pos,
                        text: "X".to_owned(),
                    }],
                    TransactionOptions::interactive(),
                )
            } else {
                store.transact_story(
                    StoryScope::Body,
                    [TreeDocOp::DeleteText {
                        paragraph_id: NodeId(888_888),
                        start: 0,
                        end: 1,
                    }],
                    TransactionOptions::interactive(),
                )
            }
        }
    };

    let err = res.expect_err("hostile op must be rejected");
    assert_recoverable_rejection(&err);
    assert_eq!(store.revision(), rev0);
    assert_eq!(store.snapshot(), pkg_before);
    assert_eq!(all_part_hashes(store), hashes0);
    verify_store_invariants(store);
}

fn step_undo_redo_symmetry(store: &mut TreePackageStore) {
    if !store.can_undo() {
        return;
    }
    let before_undo_hashes = all_part_hashes(store);
    store
        .undo()
        .expect("undo must succeed when can_undo() is true");
    verify_store_invariants(store);
    assert!(
        store.can_redo(),
        "can_redo() must be true immediately after undo()"
    );
    store.redo().expect("redo after undo must succeed");
    verify_store_invariants(store);
    assert_eq!(
        all_part_hashes(store),
        before_undo_hashes,
        "undo -> redo must restore identical canonical hashes across all modeled parts"
    );
}

#[test]
fn seeded_store_fuzz_preserves_invariants_index_parity_undo_redo_and_d9_round_trip() {
    let seeds = [
        0x1337_CAFE_BABE_0001u64,
        0xDEAD_BEEF_1234_5678u64,
        0x9E37_79B9_7F4A_7C15u64,
        0x0123_4567_89AB_CDEFu64,
    ];

    for seed in seeds {
        let mut rng = Xorshift64::new(seed);
        let mut store = build_seed_store();
        let mut success_count = 0usize;
        verify_store_invariants(&store);

        for step in 0..275usize {
            match rng.gen_range(10) {
                0..=3 => {
                    success_count +=
                        usize::from(step_text_and_formatting(&mut store, &mut rng, step));
                }
                4..=5 => {
                    success_count +=
                        usize::from(step_lists_sections_and_tables(&mut store, &mut rng));
                }
                6..=7 => {
                    success_count +=
                        usize::from(step_links_fields_sdt_drawing(&mut store, &mut rng, step));
                }
                8 => {
                    success_count +=
                        usize::from(step_lifecycle_and_styles(&mut store, &mut rng, step));
                }
                _ => {
                    if step % 2 == 0 {
                        step_hostile_ops(&mut store, &mut rng);
                    } else {
                        step_undo_redo_symmetry(&mut store);
                    }
                }
            }

            if (step + 1) % 69 == 0 {
                assert_d9_round_trip(&store.snapshot());
            }
        }

        assert!(
            success_count > 0,
            "seed {seed:#x} executed zero successful mutations"
        );
        assert_d9_round_trip(&store.snapshot());
    }
}
