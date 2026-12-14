use std::io::Cursor;

use rocx_contracts::{
    BarcodeSymbology, FormValidationRule, ImageColorMode, ImageEffectsSpec, NodeId, PartId,
    QrErrorCorrection, ShapePresetKind, ShapeStrokeDash, SmartArtColorPalette, SmartArtLayoutKind,
};
use rocx_store::{
    BarcodeSpec, CompressedImageTarget, ContentControlKind, ContentControlListItem,
    ContentControlValue, EmbeddedMediaSpec, EquationInput, HeaderFooterKind, HeaderFooterType,
    LifecycleOp, ModelChange, NodeKind, NoteKind, OoxmlElement, REL_TYPE_FOOTER, REL_TYPE_HEADER,
    ShapeInsertSpec, ShapeVerticalAnchor, SmartArtNode, SmartArtNodeRole, SmartArtSpec, StoryScope,
    TransactionOptions, TreeDocOp, TreePackageStore, embedded_default_normal_dotx,
    new_document_from_template, ops::find_element_in_part, project_final_paragraph_text,
    tree::node::OoxmlPart,
};

fn build_png_bytes(width: u32, height: u32) -> Vec<u8> {
    let mut img = image::RgbaImage::new(width, height);
    for y in 0..height {
        for x in 0..width {
            let r = ((x.wrapping_mul(17) ^ y.wrapping_mul(31)) & 0xFF) as u8;
            let g = ((x.wrapping_mul(29) + y.wrapping_mul(13)) & 0xFF) as u8;
            let b = ((x ^ y).wrapping_mul(19) & 0xFF) as u8;
            img.put_pixel(x, y, image::Rgba([r, g, b, 255]));
        }
    }
    let mut out = Vec::new();
    img.write_to(&mut Cursor::new(&mut out), image::ImageFormat::Png)
        .expect("encode m18 corpus png");
    out
}

fn find_created_drawing_id(store: &TreePackageStore, change: &ModelChange) -> NodeId {
    let part = store.package().main_part();
    change
        .created_nodes
        .iter()
        .copied()
        .find(|&id| find_element_in_part(part, id).is_some_and(|e| e.kind == NodeKind::Drawing))
        .expect("created drawing id")
}

fn find_created_sdt_id(part: &OoxmlPart, change: &ModelChange) -> NodeId {
    change
        .created_nodes
        .iter()
        .copied()
        .find(|&id| find_element_in_part(part, id).is_some_and(|e| e.is_wml("sdt")))
        .expect("created sdt id")
}

fn collect_part_paragraphs(elem: &OoxmlElement, out: &mut Vec<NodeId>) {
    if elem.kind == NodeKind::Paragraph {
        out.push(elem.id);
        return;
    }
    for ch in &elem.children {
        if let Some(ce) = ch.as_element() {
            collect_part_paragraphs(ce, out);
        }
    }
}

fn collect_table_cell_paragraphs(elem: &OoxmlElement, out: &mut Vec<NodeId>) {
    if elem.kind == NodeKind::TableCell {
        for ch in &elem.children {
            if let Some(ce) = ch.as_element()
                && ce.kind == NodeKind::Paragraph
            {
                out.push(ce.id);
            }
        }
        return;
    }
    for ch in &elem.children {
        if let Some(ce) = ch.as_element() {
            collect_table_cell_paragraphs(ce, out);
        }
    }
}

fn seed_images_and_shapes(store: &mut TreePackageStore, p0: NodeId, apply_image_effects: bool) {
    let png_big = build_png_bytes(32, 32);
    let png_small = build_png_bytes(4, 4);
    let chg1 = store
        .transact_story(
            StoryScope::Body,
            [TreeDocOp::InsertDrawing {
                paragraph_id: p0,
                offset: 0,
                width_emu: 457_200,
                height_emu: 457_200,
                content_type: "image/png".to_owned(),
                bytes: png_big.clone(),
                name: "CorpusFilteredImg".to_owned(),
                alt_text: Some("Filtered raster".to_owned()),
                anchor: None,
            }],
            TransactionOptions::interactive(),
        )
        .expect("insert img1");
    let img1_id = find_created_drawing_id(store, &chg1);
    if apply_image_effects {
        store
            .transact_story(
                StoryScope::Body,
                [TreeDocOp::SetDrawingEffects {
                    drawing_id: img1_id,
                    effects: ImageEffectsSpec {
                        color_mode: ImageColorMode::Sepia,
                        brightness: 15,
                        contrast: 10,
                        saturation: -20,
                        gamma: 1.3,
                        ..ImageEffectsSpec::default()
                    },
                }],
                TransactionOptions::interactive(),
            )
            .expect("apply effects");
    }

    let chg2 = store
        .transact_story(
            StoryScope::Body,
            [TreeDocOp::InsertDrawing {
                paragraph_id: p0,
                offset: 0,
                width_emu: 228_600,
                height_emu: 228_600,
                content_type: "image/png".to_owned(),
                bytes: png_big,
                name: "CorpusCompressedImg".to_owned(),
                alt_text: None,
                anchor: None,
            }],
            TransactionOptions::interactive(),
        )
        .expect("insert img2");
    let img2_id = find_created_drawing_id(store, &chg2);
    store
        .transact_story(
            StoryScope::Body,
            [TreeDocOp::CompressDrawingImages {
                targets: vec![CompressedImageTarget {
                    part_id: None,
                    drawing_id: img2_id,
                    content_type: "image/png".to_owned(),
                    bytes: png_small,
                    reset_crop: false,
                }],
            }],
            TransactionOptions::interactive(),
        )
        .expect("compress img2");

    for preset in ShapePresetKind::ALL {
        store
            .transact_story(
                StoryScope::Body,
                [TreeDocOp::InsertShape {
                    paragraph_id: p0,
                    offset: 0,
                    spec: ShapeInsertSpec {
                        preset,
                        width_emu: 182_880,
                        height_emu: 182_880,
                        name: format!("Shape_{}", preset.as_prst_str()),
                        alt_text: None,
                        fill_hex: Some("4F81BD".to_owned()),
                        stroke_hex: Some("1F4E79".to_owned()),
                        stroke_width_emu: 12_700,
                        stroke_dash: ShapeStrokeDash::Solid,
                        is_textbox: false,
                        body_text: None,
                        vertical_anchor: ShapeVerticalAnchor::Center,
                        text_insets: None,
                        head_end: None,
                        tail_end: None,
                    },
                    anchor: None,
                }],
                TransactionOptions::interactive(),
            )
            .expect("insert shape");
    }

    let tbx1_chg = store
        .transact_story(
            StoryScope::Body,
            [TreeDocOp::InsertShape {
                paragraph_id: p0,
                offset: 0,
                spec: ShapeInsertSpec {
                    preset: ShapePresetKind::Rect,
                    width_emu: 914_400,
                    height_emu: 228_600,
                    name: "LinkedBox1".to_owned(),
                    alt_text: None,
                    fill_hex: Some("FFFFFF".to_owned()),
                    stroke_hex: Some("000000".to_owned()),
                    stroke_width_emu: 9_525,
                    stroke_dash: ShapeStrokeDash::Solid,
                    is_textbox: true,
                    body_text: Some(
                        "Overflowing text inside linked textbox chain alpha beta gamma delta."
                            .to_owned(),
                    ),
                    vertical_anchor: ShapeVerticalAnchor::Top,
                    text_insets: None,
                    head_end: None,
                    tail_end: None,
                },
                anchor: None,
            }],
            TransactionOptions::interactive(),
        )
        .expect("tbx1");
    let tbx1 = find_created_drawing_id(store, &tbx1_chg);
    let tbx2_chg = store
        .transact_story(
            StoryScope::Body,
            [TreeDocOp::InsertShape {
                paragraph_id: p0,
                offset: 0,
                spec: ShapeInsertSpec {
                    preset: ShapePresetKind::Rect,
                    width_emu: 914_400,
                    height_emu: 228_600,
                    name: "LinkedBox2".to_owned(),
                    alt_text: None,
                    fill_hex: Some("FFFFFF".to_owned()),
                    stroke_hex: Some("000000".to_owned()),
                    stroke_width_emu: 9_525,
                    stroke_dash: ShapeStrokeDash::Dash,
                    is_textbox: true,
                    body_text: Some(String::new()),
                    vertical_anchor: ShapeVerticalAnchor::Top,
                    text_insets: None,
                    head_end: None,
                    tail_end: None,
                },
                anchor: None,
            }],
            TransactionOptions::interactive(),
        )
        .expect("tbx2");
    let tbx2 = find_created_drawing_id(store, &tbx2_chg);
    store
        .transact_story(
            StoryScope::Body,
            [TreeDocOp::LinkTextBoxes {
                source_drawing_id: tbx1,
                target_drawing_id: tbx2,
            }],
            TransactionOptions::interactive(),
        )
        .expect("link textboxes");
}

fn seed_diagrams_equations_barcodes_media(store: &mut TreePackageStore, p0: NodeId) {
    store
        .transact_story(
            StoryScope::Body,
            [
                TreeDocOp::InsertSmartArt {
                    paragraph_id: p0,
                    offset: 0,
                    spec: SmartArtSpec {
                        layout: SmartArtLayoutKind::BasicProcess,
                        palette: SmartArtColorPalette::Colorful,
                        width_emu: 1_828_800,
                        height_emu: 685_800,
                        nodes: vec![
                            SmartArtNode {
                                id: "n1".to_owned(),
                                label: "Plan".to_owned(),
                                role: SmartArtNodeRole::Subordinate,
                                children: Vec::new(),
                            },
                            SmartArtNode {
                                id: "n2".to_owned(),
                                label: "Ship".to_owned(),
                                role: SmartArtNodeRole::Subordinate,
                                children: Vec::new(),
                            },
                        ],
                    },
                    anchor: None,
                },
                TreeDocOp::InsertEquation {
                    paragraph_id: p0,
                    offset: 0,
                    equation: EquationInput::Latex {
                        source: r"\frac{a^2 + b^2}{\sqrt{c}} + \sum_{i=1}^{n} x_i".to_owned(),
                        display: true,
                    },
                },
                TreeDocOp::InsertBarcode {
                    paragraph_id: p0,
                    offset: 0,
                    spec: BarcodeSpec {
                        symbology: BarcodeSymbology::QrCode,
                        payload: "https://rocx.example/m18".to_owned(),
                        ec_level: QrErrorCorrection::M,
                        fg_hex: "000000".to_owned(),
                        bg_hex: Some("FFFFFF".to_owned()),
                        show_human_text: false,
                        width_emu: 457_200,
                        height_emu: 457_200,
                    },
                    anchor: None,
                },
                TreeDocOp::InsertBarcode {
                    paragraph_id: p0,
                    offset: 0,
                    spec: BarcodeSpec {
                        symbology: BarcodeSymbology::Code128,
                        payload: "ROCX-M18-01".to_owned(),
                        ec_level: QrErrorCorrection::M,
                        fg_hex: "111827".to_owned(),
                        bg_hex: Some("FFFFFF".to_owned()),
                        show_human_text: true,
                        width_emu: 914_400,
                        height_emu: 304_800,
                    },
                    anchor: None,
                },
                TreeDocOp::InsertOleObject {
                    paragraph_id: p0,
                    offset: 0,
                    filename: "report.pdf".to_owned(),
                    bytes: b"%PDF-1.7\n1 0 obj\n<<>>\nendobj\n".to_vec(),
                    prog_id: None,
                    display_as_icon: true,
                },
                TreeDocOp::InsertEmbeddedMedia {
                    paragraph_id: p0,
                    offset: 0,
                    spec: EmbeddedMediaSpec::LocalMedia {
                        filename: "clip.mp4".to_owned(),
                        bytes: b"\x00\x00\x00\x18ftypmp42\x00\x00\x00\x00mp42isom".to_vec(),
                        label: Some("Demo Clip".to_owned()),
                        width_emu: Some(685_800),
                        height_emu: Some(457_200),
                        poster_image: None,
                        anchor: None,
                    },
                },
                TreeDocOp::InsertEmbeddedMedia {
                    paragraph_id: p0,
                    offset: 0,
                    spec: EmbeddedMediaSpec::OnlineMedia {
                        url: "https://media.example.org/demo.mp4".to_owned(),
                        title: Some("Online Stream".to_owned()),
                        width_emu: Some(685_800),
                        height_emu: Some(457_200),
                        anchor: None,
                    },
                },
            ],
            TransactionOptions::interactive(),
        )
        .expect("insert diagrams equations barcodes media");
}

fn seed_content_controls_everywhere(store: &mut TreePackageStore, p0: NodeId) {
    let email_chg = store
        .transact_story(
            StoryScope::Body,
            [TreeDocOp::InsertContentControl {
                anchor_id: p0,
                range: Some((0, 0)),
                kind: ContentControlKind::PlainText,
                alias: Some("Email".to_owned()),
                tag: Some("email".to_owned()),
                lock: None,
                insert_after: true,
                placeholder: Some("name@example.org".to_owned()),
                tab_index: Some(1),
                required: true,
                validation: Some(FormValidationRule::Email),
            }],
            TransactionOptions::interactive(),
        )
        .expect("email sdt");
    let email_id = find_created_sdt_id(store.package().main_part(), &email_chg);
    let combo_chg = store
        .transact_story(
            StoryScope::Body,
            [TreeDocOp::InsertContentControl {
                anchor_id: p0,
                range: Some((0, 0)),
                kind: ContentControlKind::Dropdown {
                    items: vec![
                        ContentControlListItem {
                            display_text: "Gold".to_owned(),
                            value: "gold".to_owned(),
                        },
                        ContentControlListItem {
                            display_text: "Silver".to_owned(),
                            value: "silver".to_owned(),
                        },
                    ],
                    combo_box: true,
                },
                alias: Some("Tier".to_owned()),
                tag: Some("tier_combo".to_owned()),
                lock: None,
                insert_after: true,
                placeholder: None,
                tab_index: Some(2),
                required: false,
                validation: None,
            }],
            TransactionOptions::interactive(),
        )
        .expect("combo sdt");
    let combo_id = find_created_sdt_id(store.package().main_part(), &combo_chg);
    let pic_chg = store
        .transact_story(
            StoryScope::Body,
            [TreeDocOp::InsertContentControl {
                anchor_id: p0,
                range: Some((0, 0)),
                kind: ContentControlKind::Picture,
                alias: Some("Avatar".to_owned()),
                tag: Some("avatar".to_owned()),
                lock: None,
                insert_after: true,
                placeholder: None,
                tab_index: Some(3),
                required: false,
                validation: None,
            }],
            TransactionOptions::interactive(),
        )
        .expect("pic sdt");
    let pic_id = find_created_sdt_id(store.package().main_part(), &pic_chg);
    store
        .transact_story(
            StoryScope::Body,
            [
                TreeDocOp::SetContentControlValue {
                    sdt_id: email_id,
                    value: ContentControlValue::Text("ada@lovelace.org".to_owned()),
                },
                TreeDocOp::SetContentControlValue {
                    sdt_id: combo_id,
                    value: ContentControlValue::ListValue("gold".to_owned()),
                },
                TreeDocOp::SetContentControlValue {
                    sdt_id: pic_id,
                    value: ContentControlValue::Picture {
                        image_bytes: build_png_bytes(8, 8),
                        content_type: "image/png".to_owned(),
                        alt_text: Some("Avatar".to_owned()),
                    },
                },
            ],
            TransactionOptions::interactive(),
        )
        .expect("set body sdt values");

    let tbl_chg = store
        .transact_story(
            StoryScope::Body,
            [TreeDocOp::InsertTable {
                anchor_block_id: p0,
                insert_after: true,
                rows: 1,
                cols: 2,
                column_widths_twips: Some(vec![3600, 3600]),
                style_id: None,
            }],
            TransactionOptions::interactive(),
        )
        .expect("insert table");
    let tbl_id = tbl_chg
        .created_nodes
        .iter()
        .copied()
        .find(|&id| {
            find_element_in_part(store.package().main_part(), id)
                .is_some_and(|e| e.kind == NodeKind::Table)
        })
        .expect("tbl id");
    let mut cell_paras = Vec::new();
    let tbl_elem = find_element_in_part(store.package().main_part(), tbl_id).unwrap();
    collect_table_cell_paragraphs(tbl_elem, &mut cell_paras);
    store
        .transact_story(
            StoryScope::Body,
            [
                TreeDocOp::InsertContentControl {
                    anchor_id: cell_paras[0],
                    range: Some((0, 0)),
                    kind: ContentControlKind::Checkbox { checked: true },
                    alias: Some("Agree".to_owned()),
                    tag: Some("agree".to_owned()),
                    lock: None,
                    insert_after: true,
                    placeholder: None,
                    tab_index: Some(4),
                    required: false,
                    validation: None,
                },
                TreeDocOp::InsertContentControl {
                    anchor_id: cell_paras[1],
                    range: Some((0, 0)),
                    kind: ContentControlKind::Dropdown {
                        items: vec![
                            ContentControlListItem {
                                display_text: "Starter".to_owned(),
                                value: "starter".to_owned(),
                            },
                            ContentControlListItem {
                                display_text: "Pro".to_owned(),
                                value: "pro".to_owned(),
                            },
                        ],
                        combo_box: false,
                    },
                    alias: Some("Plan".to_owned()),
                    tag: Some("plan".to_owned()),
                    lock: None,
                    insert_after: true,
                    placeholder: None,
                    tab_index: Some(5),
                    required: false,
                    validation: None,
                },
            ],
            TransactionOptions::interactive(),
        )
        .expect("insert table cell sdts");

    for kind in [HeaderFooterKind::Header, HeaderFooterKind::Footer] {
        store
            .apply_lifecycle_op(
                &LifecycleOp::CreateHeaderFooter {
                    section_index: 0,
                    kind,
                    hf_type: HeaderFooterType::Default,
                },
                TransactionOptions::interactive(),
            )
            .expect("create hf");
    }
    let hf_rels: Vec<(String, String, PartId)> = store
        .package()
        .relationships()
        .for_owner(Some(store.package().main_part_id()))
        .iter()
        .filter_map(|r| {
            if r.rel_type == REL_TYPE_HEADER || r.rel_type == REL_TYPE_FOOTER {
                r.resolved_target
                    .clone()
                    .map(|pid| (r.id.clone(), r.rel_type.clone(), pid))
            } else {
                None
            }
        })
        .collect();
    for (rel_id, rel_type, part_id) in hf_rels {
        let scope = StoryScope::HeaderFooter { rel_id };
        let mut paras = Vec::new();
        collect_part_paragraphs(
            &store.package().part(&part_id).expect("hf part").root,
            &mut paras,
        );
        let p_hf = paras[0];
        let (sdt_kind, tag) = if rel_type == REL_TYPE_HEADER {
            (ContentControlKind::PlainText, "hdr_field")
        } else {
            (ContentControlKind::Checkbox { checked: true }, "ftr_chk")
        };
        store
            .transact_story(
                scope,
                [TreeDocOp::InsertContentControl {
                    anchor_id: p_hf,
                    range: Some((0, 0)),
                    kind: sdt_kind,
                    alias: Some(tag.to_owned()),
                    tag: Some(tag.to_owned()),
                    lock: None,
                    insert_after: true,
                    placeholder: None,
                    tab_index: Some(6),
                    required: false,
                    validation: None,
                }],
                TransactionOptions::interactive(),
            )
            .expect("insert hf sdt");
    }

    for (note_kind, part_name, tag) in [
        (NoteKind::Footnote, "word/footnotes.xml", "fn_field"),
        (NoteKind::Endnote, "word/endnotes.xml", "en_field"),
    ] {
        store
            .apply_lifecycle_op(
                &LifecycleOp::InsertNote {
                    note_kind,
                    paragraph_id: p0,
                    offset: 0,
                    text: "Note ".to_owned(),
                },
                TransactionOptions::interactive(),
            )
            .expect("insert note");
        let scope = StoryScope::NotesPart { note_kind };
        let part_id = PartId::new(part_name).expect("note part id");
        let mut paras = Vec::new();
        collect_part_paragraphs(
            &store.package().part(&part_id).expect("note part").root,
            &mut paras,
        );
        let note_p = *paras.last().expect("note p");
        store
            .transact_story(
                scope,
                [TreeDocOp::InsertContentControl {
                    anchor_id: note_p,
                    range: Some((0, 0)),
                    kind: ContentControlKind::PlainText,
                    alias: Some(tag.to_owned()),
                    tag: Some(tag.to_owned()),
                    lock: None,
                    insert_after: true,
                    placeholder: None,
                    tab_index: Some(7),
                    required: false,
                    validation: None,
                }],
                TransactionOptions::interactive(),
            )
            .expect("insert note sdt");
    }
}

pub fn build_m18_corpus_docx_bytes(apply_image_effects: bool) -> Vec<u8> {
    let pkg = new_document_from_template(&embedded_default_normal_dotx(), None, true)
        .expect("normal template");
    let mut store = TreePackageStore::new(pkg);
    let p0 = store.body().index().paragraphs()[0];
    store
        .transact_story(
            StoryScope::Body,
            [TreeDocOp::InsertText {
                paragraph_id: p0,
                offset: 0,
                text: "M18 End-to-End Corpus ".to_owned(),
            }],
            TransactionOptions::interactive(),
        )
        .expect("seed text");

    seed_images_and_shapes(&mut store, p0, apply_image_effects);
    seed_diagrams_equations_barcodes_media(&mut store, p0);
    seed_content_controls_everywhere(&mut store, p0);

    let last_p = *store.body().index().paragraphs().last().unwrap();
    let split_off = project_final_paragraph_text(
        find_element_in_part(store.package().main_part(), last_p).unwrap(),
    )
    .encode_utf16()
    .count();
    store
        .transact_story(
            StoryScope::Body,
            [TreeDocOp::InsertPageBreak {
                paragraph_id: last_p,
                offset: split_off,
            }],
            TransactionOptions::interactive(),
        )
        .expect("page break");
    let tail_p = *store.body().index().paragraphs().last().unwrap();
    let date_chg = store
        .transact_story(
            StoryScope::Body,
            [
                TreeDocOp::InsertText {
                    paragraph_id: tail_p,
                    offset: 0,
                    text: "Page Two Tail ".to_owned(),
                },
                TreeDocOp::InsertContentControl {
                    anchor_id: tail_p,
                    range: Some((0, 0)),
                    kind: ContentControlKind::Date {
                        format: Some("yyyy-MM-dd".to_owned()),
                        locale: Some("en-US".to_owned()),
                    },
                    alias: Some("DueDate".to_owned()),
                    tag: Some("due_date".to_owned()),
                    lock: None,
                    insert_after: true,
                    placeholder: None,
                    tab_index: Some(8),
                    required: false,
                    validation: None,
                },
            ],
            TransactionOptions::interactive(),
        )
        .expect("tail date sdt");
    let date_id = find_created_sdt_id(store.package().main_part(), &date_chg);
    store
        .transact_story(
            StoryScope::Body,
            [TreeDocOp::SetContentControlValue {
                sdt_id: date_id,
                value: ContentControlValue::Date {
                    full_date: Some("2026-11-27T00:00:00Z".to_owned()),
                    display_text: "2026-11-27".to_owned(),
                },
            }],
            TransactionOptions::interactive(),
        )
        .expect("set date sdt");

    store
        .package()
        .to_bytes()
        .expect("serialize m18 corpus docx")
}
