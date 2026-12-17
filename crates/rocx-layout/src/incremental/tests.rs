use std::collections::BTreeSet;
use std::sync::Arc;

use rocx_contracts::{MarkupFilter, MarkupViewMode, ResourceLimits};
use rocx_fonts::{DiscoveryMode, FontRegistry, ShapedTextMeasurer};
use rocx_store::{
    CONTENT_TYPE_COMMENTS, CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, CONTENT_TYPE_STYLES,
    OPC_CONTENT_TYPES_NS, OPC_RELS_NS, OoxmlPackage, REL_TYPE_COMMENTS, REL_TYPE_OFFICE_DOCUMENT,
    REL_TYPE_STYLES, WML_NS, write_zip_deterministic,
};

use super::{IncrementalLayoutCache, layout_document_incremental};
use crate::line_break::{LayoutOptions, layout_document_full};

fn bundled_measurer() -> ShapedTextMeasurer {
    let reg = Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly));
    ShapedTextMeasurer::new(reg)
}

fn build_markup_pkg() -> OoxmlPackage {
    let ct = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/comments.xml" ContentType="{CONTENT_TYPE_COMMENTS}"/></Types>"#
    );
    let root_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rId2" Type="{REL_TYPE_COMMENTS}" Target="comments.xml"/></Relationships>"#
    );
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p>
                    <w:commentRangeStart w:id="1"/>
                    <w:r><w:t xml:space="preserve">Alpha </w:t></w:r>
                    <w:ins w:id="10" w:author="Alice"><w:r><w:t xml:space="preserve">inserted </w:t></w:r></w:ins>
                    <w:del w:id="11" w:author="Bob"><w:r><w:delText xml:space="preserve">deleted </w:delText></w:r></w:del>
                    <w:commentRangeEnd w:id="1"/>
                    <w:r><w:commentReference w:id="1"/></w:r>
                </w:p>
                <w:p>
                    <w:pPr><w:jc w:val="center"/><w:pPrChange w:id="12" w:author="Alice"><w:pPr><w:jc w:val="left"/></w:pPr></w:pPrChange></w:pPr>
                    <w:r><w:rPr><w:b/><w:rPrChange w:id="13" w:author="Bob"><w:rPr/></w:rPrChange></w:rPr><w:t>Formatted paragraph</w:t></w:r>
                </w:p>
            </w:body></w:document>"#
    );
    let comments = format!(
        r#"<w:comments xmlns:w="{WML_NS}"><w:comment w:id="1" w:author="Alice"><w:p><w:r><w:t>Note</w:t></w:r></w:p></w:comment></w:comments>"#
    );
    let styles = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
    let zip = write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), doc.as_bytes()),
        ("word/comments.xml".to_owned(), comments.as_bytes()),
        ("word/styles.xml".to_owned(), styles.as_bytes()),
    ])
    .expect("zip");
    OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT)
        .expect("pkg")
        .0
}

fn make_bib_source(tag: &str, last: &str, year: &str) -> rocx_store::BibSource {
    rocx_store::BibSource {
        tag: tag.to_owned(),
        source_type: rocx_store::BibSourceType::Book,
        title: format!("{tag} Title"),
        authors: vec![rocx_store::BibAuthor {
            first: "Test".to_owned(),
            middle: String::new(),
            last: last.to_owned(),
            corporate: None,
        }],
        year: year.to_owned(),
        publisher: "Pub".to_owned(),
        ..rocx_store::BibSource::default()
    }
}

fn m18_test_png_bytes(width: u32, height: u32) -> Vec<u8> {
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
    img.write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png)
        .expect("encode m18 test png");
    out
}

fn find_created_drawing_id(
    store: &rocx_store::TreePackageStore,
    change: &rocx_store::ModelChange,
) -> rocx_contracts::NodeId {
    let part = store.package().main_part();
    change
        .created_nodes
        .iter()
        .copied()
        .find(|&id| {
            rocx_store::ops::find_element_in_part(part, id)
                .is_some_and(|e| e.kind == rocx_store::NodeKind::Drawing)
        })
        .expect("created drawing id")
}

fn find_created_sdt_id(
    part: &rocx_store::tree::node::OoxmlPart,
    change: &rocx_store::ModelChange,
) -> rocx_contracts::NodeId {
    change
        .created_nodes
        .iter()
        .copied()
        .find(|&id| {
            rocx_store::ops::find_element_in_part(part, id).is_some_and(|e| e.is_wml("sdt"))
        })
        .expect("created sdt id")
}

fn collect_table_cell_paragraphs(
    elem: &rocx_store::OoxmlElement,
    out: &mut Vec<rocx_contracts::NodeId>,
) {
    if elem.kind == rocx_store::NodeKind::TableCell {
        for ch in &elem.children {
            if let Some(ce) = ch.as_element()
                && ce.kind == rocx_store::NodeKind::Paragraph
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

fn seed_m18_images_shapes_and_diagrams(
    store: &mut rocx_store::TreePackageStore,
    p0: rocx_contracts::NodeId,
) -> (rocx_contracts::NodeId, rocx_contracts::NodeId) {
    let png_big = m18_test_png_bytes(32, 32);
    let png_small = m18_test_png_bytes(4, 4);
    let chg_img1 = store
        .transact_story(
            rocx_store::StoryScope::Body,
            [rocx_store::TreeDocOp::InsertDrawing {
                paragraph_id: p0,
                offset: 0,
                width_emu: 457_200,
                height_emu: 457_200,
                content_type: "image/png".to_owned(),
                bytes: png_big.clone(),
                name: "FilteredImg".to_owned(),
                alt_text: Some("Filtered".to_owned()),
                anchor: None,
            }],
            rocx_store::TransactionOptions::interactive(),
        )
        .expect("insert filtered img");
    let img1_id = find_created_drawing_id(store, &chg_img1);
    store
        .transact_story(
            rocx_store::StoryScope::Body,
            [rocx_store::TreeDocOp::SetDrawingEffects {
                drawing_id: img1_id,
                effects: rocx_contracts::ImageEffectsSpec {
                    color_mode: rocx_contracts::ImageColorMode::Sepia,
                    brightness: 12,
                    contrast: 8,
                    saturation: -10,
                    gamma: 1.25,
                    ..rocx_contracts::ImageEffectsSpec::default()
                },
            }],
            rocx_store::TransactionOptions::interactive(),
        )
        .expect("apply image effects");

    let chg_img2 = store
        .transact_story(
            rocx_store::StoryScope::Body,
            [rocx_store::TreeDocOp::InsertDrawing {
                paragraph_id: p0,
                offset: 0,
                width_emu: 228_600,
                height_emu: 228_600,
                content_type: "image/png".to_owned(),
                bytes: png_big,
                name: "CompressedImg".to_owned(),
                alt_text: None,
                anchor: None,
            }],
            rocx_store::TransactionOptions::interactive(),
        )
        .expect("insert compressed img");
    let img2_id = find_created_drawing_id(store, &chg_img2);
    store
        .transact_story(
            rocx_store::StoryScope::Body,
            [rocx_store::TreeDocOp::CompressDrawingImages {
                targets: vec![rocx_store::CompressedImageTarget {
                    part_id: None,
                    drawing_id: img2_id,
                    content_type: "image/png".to_owned(),
                    bytes: png_small,
                    reset_crop: false,
                }],
            }],
            rocx_store::TransactionOptions::interactive(),
        )
        .expect("compress drawing image");

    for preset in rocx_contracts::ShapePresetKind::ALL {
        store
            .transact_story(
                rocx_store::StoryScope::Body,
                [rocx_store::TreeDocOp::InsertShape {
                    paragraph_id: p0,
                    offset: 0,
                    spec: rocx_store::ShapeInsertSpec {
                        preset,
                        width_emu: 182_880,
                        height_emu: 182_880,
                        name: format!("Shape_{}", preset.as_prst_str()),
                        alt_text: None,
                        fill_hex: Some("4F81BD".to_owned()),
                        stroke_hex: Some("1F4E79".to_owned()),
                        stroke_width_emu: 12_700,
                        stroke_dash: rocx_contracts::ShapeStrokeDash::Solid,
                        is_textbox: false,
                        body_text: None,
                        vertical_anchor: rocx_store::ShapeVerticalAnchor::Center,
                        text_insets: None,
                        head_end: None,
                        tail_end: None,
                    },
                    anchor: None,
                }],
                rocx_store::TransactionOptions::interactive(),
            )
            .expect("insert preset shape");
    }

    let tbx1_chg = store
        .transact_story(
            rocx_store::StoryScope::Body,
            [rocx_store::TreeDocOp::InsertShape {
                paragraph_id: p0,
                offset: 0,
                spec: rocx_store::ShapeInsertSpec {
                    preset: rocx_contracts::ShapePresetKind::Rect,
                    width_emu: 914_400,
                    height_emu: 228_600,
                    name: "Box1".to_owned(),
                    alt_text: None,
                    fill_hex: Some("FFFFFF".to_owned()),
                    stroke_hex: Some("000000".to_owned()),
                    stroke_width_emu: 9_525,
                    stroke_dash: rocx_contracts::ShapeStrokeDash::Solid,
                    is_textbox: true,
                    body_text: Some(
                        "Linked textbox overflow sentence one two three four five six.".to_owned(),
                    ),
                    vertical_anchor: rocx_store::ShapeVerticalAnchor::Top,
                    text_insets: None,
                    head_end: None,
                    tail_end: None,
                },
                anchor: None,
            }],
            rocx_store::TransactionOptions::interactive(),
        )
        .expect("insert tbx1");
    let tbx1_id = find_created_drawing_id(store, &tbx1_chg);
    let tbx2_chg = store
        .transact_story(
            rocx_store::StoryScope::Body,
            [rocx_store::TreeDocOp::InsertShape {
                paragraph_id: p0,
                offset: 0,
                spec: rocx_store::ShapeInsertSpec {
                    preset: rocx_contracts::ShapePresetKind::Rect,
                    width_emu: 914_400,
                    height_emu: 228_600,
                    name: "Box2".to_owned(),
                    alt_text: None,
                    fill_hex: Some("FFFFFF".to_owned()),
                    stroke_hex: Some("000000".to_owned()),
                    stroke_width_emu: 9_525,
                    stroke_dash: rocx_contracts::ShapeStrokeDash::Dash,
                    is_textbox: true,
                    body_text: Some(String::new()),
                    vertical_anchor: rocx_store::ShapeVerticalAnchor::Top,
                    text_insets: None,
                    head_end: None,
                    tail_end: None,
                },
                anchor: None,
            }],
            rocx_store::TransactionOptions::interactive(),
        )
        .expect("insert tbx2");
    let tbx2_id = find_created_drawing_id(store, &tbx2_chg);
    store
        .transact_story(
            rocx_store::StoryScope::Body,
            [rocx_store::TreeDocOp::LinkTextBoxes {
                source_drawing_id: tbx1_id,
                target_drawing_id: tbx2_id,
            }],
            rocx_store::TransactionOptions::interactive(),
        )
        .expect("link textboxes");

    store
        .transact_story(
            rocx_store::StoryScope::Body,
            [rocx_store::TreeDocOp::InsertSmartArt {
                paragraph_id: p0,
                offset: 0,
                spec: rocx_store::SmartArtSpec {
                    layout: rocx_contracts::SmartArtLayoutKind::BasicProcess,
                    palette: rocx_contracts::SmartArtColorPalette::Colorful,
                    width_emu: 1_828_800,
                    height_emu: 685_800,
                    nodes: vec![
                        rocx_store::SmartArtNode {
                            id: "n1".to_owned(),
                            label: "Design".to_owned(),
                            role: rocx_store::SmartArtNodeRole::Subordinate,
                            children: Vec::new(),
                        },
                        rocx_store::SmartArtNode {
                            id: "n2".to_owned(),
                            label: "Verify".to_owned(),
                            role: rocx_store::SmartArtNodeRole::Subordinate,
                            children: Vec::new(),
                        },
                    ],
                },
                anchor: None,
            }],
            rocx_store::TransactionOptions::interactive(),
        )
        .expect("insert smartart");

    let eq_chg = store
        .transact_story(
            rocx_store::StoryScope::Body,
            [rocx_store::TreeDocOp::InsertEquation {
                paragraph_id: p0,
                offset: 0,
                equation: rocx_store::EquationInput::Latex {
                    source: r"\frac{a^2 + b^2}{\sqrt{c}} + \sum_{i=1}^{n} x_i".to_owned(),
                    display: true,
                },
            }],
            rocx_store::TransactionOptions::interactive(),
        )
        .expect("insert equation");
    let eq_id = eq_chg
        .created_nodes
        .iter()
        .copied()
        .find(|&id| {
            rocx_store::ops::find_element_in_part(store.package().main_part(), id).is_some_and(
                |e| {
                    e.namespace == rocx_store::XmlNamespace::Omml
                        && matches!(e.local_name.as_ref(), "oMath" | "oMathPara")
                },
            )
        })
        .expect("created equation id");
    (tbx1_id, eq_id)
}

fn seed_m18_barcodes_media_and_controls(
    store: &mut rocx_store::TreePackageStore,
    p0: rocx_contracts::NodeId,
) {
    for spec in [
        rocx_store::BarcodeSpec {
            symbology: rocx_contracts::BarcodeSymbology::QrCode,
            payload: "https://rocx.example/m18".to_owned(),
            ec_level: rocx_contracts::QrErrorCorrection::M,
            fg_hex: "000000".to_owned(),
            bg_hex: Some("FFFFFF".to_owned()),
            show_human_text: false,
            width_emu: 457_200,
            height_emu: 457_200,
        },
        rocx_store::BarcodeSpec {
            symbology: rocx_contracts::BarcodeSymbology::Code128,
            payload: "ROCX-M18-01".to_owned(),
            ec_level: rocx_contracts::QrErrorCorrection::M,
            fg_hex: "111827".to_owned(),
            bg_hex: Some("FFFFFF".to_owned()),
            show_human_text: true,
            width_emu: 914_400,
            height_emu: 304_800,
        },
    ] {
        store
            .transact_story(
                rocx_store::StoryScope::Body,
                [rocx_store::TreeDocOp::InsertBarcode {
                    paragraph_id: p0,
                    offset: 0,
                    spec,
                    anchor: None,
                }],
                rocx_store::TransactionOptions::interactive(),
            )
            .expect("insert barcode");
    }

    store
        .transact_story(
            rocx_store::StoryScope::Body,
            [
                rocx_store::TreeDocOp::InsertOleObject {
                    paragraph_id: p0,
                    offset: 0,
                    filename: "report.pdf".to_owned(),
                    bytes: b"%PDF-1.7\n1 0 obj\n<<>>\nendobj\n".to_vec(),
                    prog_id: None,
                    display_as_icon: true,
                },
                rocx_store::TreeDocOp::InsertEmbeddedMedia {
                    paragraph_id: p0,
                    offset: 0,
                    spec: rocx_store::EmbeddedMediaSpec::LocalMedia {
                        filename: "clip.mp4".to_owned(),
                        bytes: b"\x00\x00\x00\x18ftypmp42\x00\x00\x00\x00mp42isom".to_vec(),
                        label: Some("Demo Clip".to_owned()),
                        width_emu: Some(685_800),
                        height_emu: Some(457_200),
                        poster_image: None,
                        anchor: None,
                    },
                },
                rocx_store::TreeDocOp::InsertEmbeddedMedia {
                    paragraph_id: p0,
                    offset: 0,
                    spec: rocx_store::EmbeddedMediaSpec::OnlineMedia {
                        url: "https://media.example.org/demo.mp4".to_owned(),
                        title: Some("Online Stream".to_owned()),
                        width_emu: Some(685_800),
                        height_emu: Some(457_200),
                        anchor: None,
                    },
                },
            ],
            rocx_store::TransactionOptions::interactive(),
        )
        .expect("insert ole and media");

    let email_chg = store
        .transact_story(
            rocx_store::StoryScope::Body,
            [rocx_store::TreeDocOp::InsertContentControl {
                anchor_id: p0,
                range: Some((0, 0)),
                kind: rocx_store::ContentControlKind::PlainText,
                alias: Some("Email".to_owned()),
                tag: Some("email".to_owned()),
                lock: None,
                insert_after: true,
                placeholder: Some("name@example.org".to_owned()),
                tab_index: Some(1),
                required: true,
                validation: Some(rocx_contracts::FormValidationRule::Email),
            }],
            rocx_store::TransactionOptions::interactive(),
        )
        .expect("insert email sdt");
    let email_id = find_created_sdt_id(store.package().main_part(), &email_chg);
    let pic_chg = store
        .transact_story(
            rocx_store::StoryScope::Body,
            [rocx_store::TreeDocOp::InsertContentControl {
                anchor_id: p0,
                range: None,
                kind: rocx_store::ContentControlKind::Picture,
                alias: Some("Avatar".to_owned()),
                tag: Some("avatar".to_owned()),
                lock: None,
                insert_after: true,
                placeholder: None,
                tab_index: Some(2),
                required: false,
                validation: None,
            }],
            rocx_store::TransactionOptions::interactive(),
        )
        .expect("insert picture sdt");
    let pic_id = find_created_sdt_id(store.package().main_part(), &pic_chg);
    store
        .transact_story(
            rocx_store::StoryScope::Body,
            [
                rocx_store::TreeDocOp::SetContentControlValue {
                    sdt_id: email_id,
                    value: rocx_store::ContentControlValue::Text("ada@lovelace.org".to_owned()),
                },
                rocx_store::TreeDocOp::SetContentControlValue {
                    sdt_id: pic_id,
                    value: rocx_store::ContentControlValue::Picture {
                        image_bytes: m18_test_png_bytes(8, 8),
                        content_type: "image/png".to_owned(),
                        alt_text: Some("Badge".to_owned()),
                    },
                },
            ],
            rocx_store::TransactionOptions::interactive(),
        )
        .expect("set sdt values");

    let tbl_chg = store
        .transact_story(
            rocx_store::StoryScope::Body,
            [rocx_store::TreeDocOp::InsertTable {
                anchor_block_id: p0,
                insert_after: true,
                rows: 1,
                cols: 2,
                column_widths_twips: Some(vec![3600, 3600]),
                style_id: None,
            }],
            rocx_store::TransactionOptions::interactive(),
        )
        .expect("insert table");
    let tbl_id = tbl_chg
        .created_nodes
        .iter()
        .copied()
        .find(|&id| {
            rocx_store::ops::find_element_in_part(store.package().main_part(), id)
                .is_some_and(|e| e.kind == rocx_store::NodeKind::Table)
        })
        .expect("table id");
    let mut cell_paras = Vec::new();
    let tbl_elem =
        rocx_store::ops::find_element_in_part(store.package().main_part(), tbl_id).unwrap();
    collect_table_cell_paragraphs(tbl_elem, &mut cell_paras);
    store
        .transact_story(
            rocx_store::StoryScope::Body,
            [
                rocx_store::TreeDocOp::InsertContentControl {
                    anchor_id: cell_paras[0],
                    range: Some((0, 0)),
                    kind: rocx_store::ContentControlKind::Checkbox { checked: true },
                    alias: Some("Agree".to_owned()),
                    tag: Some("agree".to_owned()),
                    lock: None,
                    insert_after: true,
                    placeholder: None,
                    tab_index: Some(3),
                    required: false,
                    validation: None,
                },
                rocx_store::TreeDocOp::InsertContentControl {
                    anchor_id: cell_paras[1],
                    range: Some((0, 0)),
                    kind: rocx_store::ContentControlKind::Dropdown {
                        items: vec![
                            rocx_store::ContentControlListItem {
                                display_text: "Starter".to_owned(),
                                value: "starter".to_owned(),
                            },
                            rocx_store::ContentControlListItem {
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
                    tab_index: Some(4),
                    required: false,
                    validation: None,
                },
            ],
            rocx_store::TransactionOptions::interactive(),
        )
        .expect("insert table cell sdts");
}

fn collect_part_paragraphs(elem: &rocx_store::OoxmlElement, out: &mut Vec<rocx_contracts::NodeId>) {
    if elem.kind == rocx_store::NodeKind::Paragraph {
        out.push(elem.id);
        return;
    }
    for ch in &elem.children {
        if let Some(ce) = ch.as_element() {
            collect_part_paragraphs(ce, out);
        }
    }
}

fn seed_m18_hf_and_notes_controls(
    store: &mut rocx_store::TreePackageStore,
    p0: rocx_contracts::NodeId,
) {
    for kind in [
        rocx_store::HeaderFooterKind::Header,
        rocx_store::HeaderFooterKind::Footer,
    ] {
        store
            .apply_lifecycle_op(
                &rocx_store::LifecycleOp::CreateHeaderFooter {
                    section_index: 0,
                    kind,
                    hf_type: rocx_store::HeaderFooterType::Default,
                },
                rocx_store::TransactionOptions::interactive(),
            )
            .expect("create hf");
    }
    let hf_rels: Vec<(String, String, rocx_contracts::PartId)> = store
        .package()
        .relationships()
        .for_owner(Some(store.package().main_part_id()))
        .iter()
        .filter_map(|r| {
            if r.rel_type == rocx_store::REL_TYPE_HEADER
                || r.rel_type == rocx_store::REL_TYPE_FOOTER
            {
                r.resolved_target
                    .clone()
                    .map(|pid| (r.id.clone(), r.rel_type.clone(), pid))
            } else {
                None
            }
        })
        .collect();
    for (rel_id, rel_type, part_id) in hf_rels {
        let scope = rocx_store::StoryScope::HeaderFooter { rel_id };
        let mut paras = Vec::new();
        collect_part_paragraphs(
            &store.package().part(&part_id).expect("hf part").root,
            &mut paras,
        );
        let p_hf = paras[0];
        let sdt_kind = if rel_type == rocx_store::REL_TYPE_HEADER {
            rocx_store::ContentControlKind::PlainText
        } else {
            rocx_store::ContentControlKind::Checkbox { checked: false }
        };
        store
            .transact_story(
                scope,
                [rocx_store::TreeDocOp::InsertContentControl {
                    anchor_id: p_hf,
                    range: Some((0, 0)),
                    kind: sdt_kind,
                    alias: Some("HfCtl".to_owned()),
                    tag: Some("hf_ctl".to_owned()),
                    lock: None,
                    insert_after: true,
                    placeholder: None,
                    tab_index: Some(5),
                    required: false,
                    validation: None,
                }],
                rocx_store::TransactionOptions::interactive(),
            )
            .expect("insert hf sdt");
    }

    for (note_kind, part_name) in [
        (rocx_store::NoteKind::Footnote, "word/footnotes.xml"),
        (rocx_store::NoteKind::Endnote, "word/endnotes.xml"),
    ] {
        store
            .apply_lifecycle_op(
                &rocx_store::LifecycleOp::InsertNote {
                    note_kind,
                    paragraph_id: p0,
                    offset: 0,
                    text: "Note ".to_owned(),
                },
                rocx_store::TransactionOptions::interactive(),
            )
            .expect("insert note");
        let scope = rocx_store::StoryScope::NotesPart { note_kind };
        let part_id = rocx_contracts::PartId::new(part_name).expect("note part id");
        let mut paras = Vec::new();
        collect_part_paragraphs(
            &store.package().part(&part_id).expect("note part").root,
            &mut paras,
        );
        let note_para = *paras.last().expect("note para");
        store
            .transact_story(
                scope,
                [rocx_store::TreeDocOp::InsertContentControl {
                    anchor_id: note_para,
                    range: Some((0, 0)),
                    kind: rocx_store::ContentControlKind::PlainText,
                    alias: Some("NoteCtl".to_owned()),
                    tag: Some("note_ctl".to_owned()),
                    lock: None,
                    insert_after: true,
                    placeholder: None,
                    tab_index: Some(6),
                    required: false,
                    validation: None,
                }],
                rocx_store::TransactionOptions::interactive(),
            )
            .expect("insert note sdt");
    }
}

mod incremental_relayout_full;
mod scan_hf_elem;
