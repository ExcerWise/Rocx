//! Task 9 TDD tests: incremental layout checkpoints, `Arc::ptr_eq` suffix reuse,
//! caret geometry, hit-testing, selection rectangles, and D12 full-vs-incremental differential oracle.

#![forbid(unsafe_code)]

use std::collections::BTreeMap;
use std::sync::Arc;

use kurbo::Point;
use rocx_contracts::{NodeId, PartId, ResourceLimits};
use rocx_fonts::{DiscoveryMode, FontRegistry, ShapedTextMeasurer};
use rocx_layout::{
    BlockBox, CaretPosition, CompatibilityProfile, DocumentLayout, HitTargetKind, HitTestScope,
    IncrementalLayoutCache, LayoutOptions, PageLayout, ParagraphBox, StyleCascade, TableBox,
    ThemeCatalog, caret_at, hit_test, layout_document_full, layout_document_incremental,
    selection_rects,
};
use rocx_proof::ProofEngine;
use rocx_store::{
    CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_ENDNOTES, CONTENT_TYPE_FOOTNOTES, CONTENT_TYPE_HEADER,
    CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS, CONTENT_TYPE_STYLES, DrawingAnchorSpec,
    DrawingPositionSpec, DrawingWrap, DrawingWrapText, HorizontalAlign, HorizontalPlacement,
    HorizontalRelativeFrom, ImpactClass, OPC_CONTENT_TYPES_NS, OPC_RELS_NS, OoxmlPackage,
    OoxmlProperty, REL_TYPE_ENDNOTES, REL_TYPE_FOOTNOTES, REL_TYPE_HEADER,
    REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_SETTINGS, REL_TYPE_STYLES, SectionBreakType, StoryScope,
    StyleOp, StylePatch, TransactionOptions, TreeDocOp, TreePackageStore, VerticalPlacement,
    VerticalRelativeFrom, WML_NS, write_zip_deterministic,
};

const R_NS: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const WP_NS: &str = "http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing";
const A_NS: &str = "http://schemas.openxmlformats.org/drawingml/2006/main";
const PIC_NS: &str = "http://schemas.openxmlformats.org/drawingml/2006/picture";
const W14_NS: &str = "http://schemas.microsoft.com/office/word/2010/wordml";
const WPS_NS: &str = "http://schemas.microsoft.com/office/word/2010/wordprocessingShape";

struct ExtraXmlPart<'a> {
    path: &'a str,
    rel_id: Option<&'a str>,
    rel_type: Option<&'a str>,
    target: Option<&'a str>,
    content_type: &'a str,
    bytes: Vec<u8>,
}

fn build_pkg_with_extras(
    doc_xml: &str,
    styles_xml: &str,
    settings_xml: &str,
    extras: &[ExtraXmlPart<'_>],
) -> OoxmlPackage {
    let mut ct_overrides = String::new();
    let mut doc_rels = format!(
        r#"<Relationship Id="rIdStyles" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rIdSettings" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/>"#
    );
    let mut entries: Vec<(String, Vec<u8>)> = Vec::new();
    for extra in extras {
        ct_overrides.push_str(&format!(
            r#"<Override PartName="/{}" ContentType="{}"/>"#,
            extra.path, extra.content_type
        ));
        if let (Some(rid), Some(rtype), Some(target)) = (extra.rel_id, extra.rel_type, extra.target)
        {
            doc_rels.push_str(&format!(
                r#"<Relationship Id="{rid}" Type="{rtype}" Target="{target}"/>"#
            ));
        }
        entries.push((extra.path.to_owned(), extra.bytes.clone()));
    }
    let ct = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Default Extension="png" ContentType="image/png"/>{ct_overrides}<Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/></Types>"#
    );
    let root_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}">{doc_rels}</Relationships>"#
    );

    entries.push(("[Content_Types].xml".to_owned(), ct.into_bytes()));
    entries.push(("_rels/.rels".to_owned(), root_rels.into_bytes()));
    entries.push((
        "word/_rels/document.xml.rels".to_owned(),
        doc_rels_xml.into_bytes(),
    ));
    entries.push(("word/document.xml".to_owned(), doc_xml.as_bytes().to_vec()));
    entries.push(("word/styles.xml".to_owned(), styles_xml.as_bytes().to_vec()));
    entries.push((
        "word/settings.xml".to_owned(),
        settings_xml.as_bytes().to_vec(),
    ));

    let borrowed: Vec<(String, &[u8])> = entries
        .iter()
        .map(|(k, v)| (k.clone(), v.as_slice()))
        .collect();
    let zip = write_zip_deterministic(&borrowed).expect("zip");
    OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT)
        .expect("open pkg")
        .0
}

fn bundled_measurer() -> ShapedTextMeasurer {
    let reg = Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly));
    ShapedTextMeasurer::new(reg)
}

fn tiny_png_bytes() -> Vec<u8> {
    // 1x1 valid RGBA PNG
    vec![
        0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44,
        0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1F,
        0x15, 0xC4, 0x89, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9C, 0x63, 0x00,
        0x01, 0x00, 0x00, 0x05, 0x00, 0x01, 0x0D, 0x0A, 0x2D, 0xB4, 0x00, 0x00, 0x00, 0x00, 0x49,
        0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
    ]
}

fn collect_paragraphs_recursive<'a>(blocks: &'a [BlockBox], out: &mut Vec<&'a ParagraphBox>) {
    for blk in blocks {
        match blk {
            BlockBox::Paragraph(p) => out.push(p.as_ref()),
            BlockBox::Table(t) => {
                for row in t.rows.iter() {
                    for cell in row.cells.iter() {
                        collect_paragraphs_recursive(&cell.blocks, out);
                    }
                }
            }
            BlockBox::SubDocument(_) => {}
        }
    }
}

fn page_all_body_paragraphs(page: &PageLayout) -> Vec<&ParagraphBox> {
    let mut out = Vec::new();
    for col in page.columns.iter() {
        collect_paragraphs_recursive(&col.blocks, &mut out);
    }
    out
}

fn collect_tables_recursive<'a>(blocks: &'a [BlockBox], out: &mut Vec<&'a TableBox>) {
    for blk in blocks {
        if let BlockBox::Table(t) = blk {
            out.push(t.as_ref());
            for row in t.rows.iter() {
                for cell in row.cells.iter() {
                    collect_tables_recursive(&cell.blocks, out);
                }
            }
        }
    }
}

fn assert_d12_exact_equivalence(
    step_label: &str,
    inc: &DocumentLayout,
    full: &DocumentLayout,
    sample_positions: &[CaretPosition],
) {
    assert_eq!(
        inc.total_pages(),
        full.total_pages(),
        "[{step_label}] page count mismatch: inc={} vs full={}",
        inc.total_pages(),
        full.total_pages()
    );
    assert_eq!(
        inc.section_count, full.section_count,
        "[{step_label}] section_count mismatch"
    );
    assert_eq!(
        inc.bookmarks, full.bookmarks,
        "[{step_label}] bookmarks mismatch"
    );
    assert_eq!(
        inc.toc_entries, full.toc_entries,
        "[{step_label}] toc_entries mismatch"
    );
    assert_eq!(
        inc.index_entries, full.index_entries,
        "[{step_label}] index_entries mismatch"
    );
    for (idx, (ip, fp)) in inc.pages.iter().zip(full.pages.iter()).enumerate() {
        assert_eq!(
            ip.headers, fp.headers,
            "[{step_label}] PageLayout[{idx}] headers mismatch"
        );
        assert_eq!(
            ip.footers, fp.footers,
            "[{step_label}] PageLayout[{idx}] footers mismatch"
        );
        for (ci, (ic, fc)) in ip.columns.iter().zip(fp.columns.iter()).enumerate() {
            assert_eq!(
                ic.blocks.len(),
                fc.blocks.len(),
                "[{step_label}] PageLayout[{idx}].columns[{ci}] block count mismatch"
            );
            for (bi, (ib, fb)) in ic.blocks.iter().zip(fc.blocks.iter()).enumerate() {
                assert_eq!(
                    ib, fb,
                    "[{step_label}] PageLayout[{idx}].columns[{ci}].blocks[{bi}] mismatch"
                );
            }
        }
        assert_eq!(
            ip.as_ref(),
            fp.as_ref(),
            "[{step_label}] PageLayout[{idx}] struct equality mismatch"
        );
        assert_eq!(
            ip.content_hash(),
            fp.content_hash(),
            "[{step_label}] PageLayout[{idx}] content_hash mismatch"
        );
    }
    assert_eq!(
        inc.layout_hash(),
        full.layout_hash(),
        "[{step_label}] DocumentLayout::layout_hash mismatch"
    );
    assert_eq!(
        inc, full,
        "[{step_label}] DocumentLayout full equality mismatch"
    );
    for pos in sample_positions {
        assert_eq!(
            caret_at(inc, pos),
            caret_at(full, pos),
            "[{step_label}] caret_at mismatch for {pos:?}"
        );
    }
}

fn base_styles_xml() -> String {
    format!(
        r#"<w:styles xmlns:w="{WML_NS}">
            <w:style w:type="paragraph" w:default="1" w:styleId="Normal">
                <w:name w:val="Normal"/>
                <w:pPr><w:spacing w:after="120" w:line="240" w:lineRule="auto"/></w:pPr>
                <w:rPr><w:rFonts w:ascii="Calibri" w:hAnsi="Calibri" w:cs="Arial"/><w:sz w:val="22"/></w:rPr>
            </w:style>
            <w:style w:type="paragraph" w:styleId="Heading1">
                <w:name w:val="heading 1"/>
                <w:basedOn w:val="Normal"/>
                <w:pPr><w:outlineLvl w:val="0"/><w:spacing w:before="160" w:after="80"/></w:pPr>
                <w:rPr><w:b/><w:sz w:val="28"/></w:rPr>
            </w:style>
            <w:style w:type="paragraph" w:styleId="TOC1">
                <w:name w:val="toc 1"/>
                <w:basedOn w:val="Normal"/>
            </w:style>
            <w:style w:type="table" w:styleId="GridCustom">
                <w:name w:val="Grid Custom"/>
                <w:tblPr>
                    <w:tblCellMar>
                        <w:top w:w="60" w:type="dxa"/>
                        <w:left w:w="100" w:type="dxa"/>
                        <w:bottom w:w="60" w:type="dxa"/>
                        <w:right w:w="100" w:type="dxa"/>
                    </w:tblCellMar>
                </w:tblPr>
                <w:tblStylePr w:type="firstRow">
                    <w:tcPr>
                        <w:tcMar>
                            <w:top w:w="120" w:type="dxa"/>
                            <w:left w:w="140" w:type="dxa"/>
                            <w:bottom w:w="120" w:type="dxa"/>
                            <w:right w:w="140" w:type="dxa"/>
                        </w:tcMar>
                    </w:tcPr>
                </w:tblStylePr>
            </w:style>
        </w:styles>"#
    )
}

#[test]
fn empty_paragraph_bidi_and_table_cell_caret_and_hit_test() {
    let header_xml = format!(
        r#"<w:hdr xmlns:w="{WML_NS}"><w:p><w:r><w:t>Document Header</w:t></w:r></w:p></w:hdr>"#
    );
    let footnotes_xml = format!(
        r#"<w:footnotes xmlns:w="{WML_NS}">
            <w:footnote w:id="1"><w:p><w:r><w:footnoteRef/><w:t> Footnote body</w:t></w:r></w:p></w:footnote>
        </w:footnotes>"#
    );
    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:r="{R_NS}" xmlns:wp="{WP_NS}" xmlns:a="{A_NS}" xmlns:pic="{PIC_NS}" xmlns:w14="{W14_NS}">
            <w:body>
                <w:p><w:pPr><w:jc w:val="left"/><w:ind w:left="720" w:firstLine="360"/></w:pPr></w:p>
                <w:p><w:pPr><w:jc w:val="center"/></w:pPr></w:p>
                <w:p><w:pPr><w:jc w:val="right"/></w:pPr></w:p>
                <w:p><w:pPr><w:bidi/></w:pPr></w:p>
                <w:p>
                    <w:pPr><w:bidi/><w:jc w:val="right"/></w:pPr>
                    <w:r><w:t>שלום Hello עולם</w:t></w:r>
                </w:p>
                <w:p>
                    <w:r><w:t>Pic </w:t></w:r>
                    <w:r>
                        <w:drawing>
                            <wp:inline><wp:extent cx="457200" cy="228600"/><wp:docPr id="1" name="Pic1"/>
                                <a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/picture">
                                    <pic:pic><pic:nvPicPr><pic:cNvPr id="1" name="Pic1"/><pic:cNvPicPr/></pic:nvPicPr><pic:blipFill><a:blip/><a:stretch><a:fillRect/></a:stretch></pic:blipFill><pic:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="457200" cy="228600"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></pic:spPr></pic:pic>
                                </a:graphicData></a:graphic>
                            </wp:inline>
                        </w:drawing>
                    </w:r>
                    <w:r><w:t> Note</w:t><w:footnoteReference w:id="1"/></w:r>
                    <w:sdt>
                        <w:sdtPr><w14:checkbox><w14:checked w14:val="1"/></w14:checkbox></w:sdtPr>
                        <w:sdtContent><w:r><w:t>☒</w:t></w:r></w:sdtContent>
                    </w:sdt>
                </w:p>
                <w:tbl>
                    <w:tblGrid><w:gridCol w:w="3600"/><w:gridCol w:w="3600"/></w:tblGrid>
                    <w:tr>
                        <w:tc><w:p><w:r><w:t>Cell A1</w:t></w:r></w:p></w:tc>
                        <w:tc>
                            <w:tbl>
                                <w:tblGrid><w:gridCol w:w="2400"/></w:tblGrid>
                                <w:tr><w:tc><w:p><w:r><w:t>Nested B1</w:t></w:r></w:p></w:tc></w:tr>
                            </w:tbl>
                        </w:tc>
                    </w:tr>
                </w:tbl>
                <w:sectPr>
                    <w:headerReference w:type="default" r:id="rIdHdr1"/>
                    <w:pgSz w:w="12240" w:h="15840"/>
                    <w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440" w:header="720" w:footer="720"/>
                </w:sectPr>
            </w:body>
        </w:document>"#
    );
    let settings_xml = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let pkg = build_pkg_with_extras(
        &doc_xml,
        &base_styles_xml(),
        &settings_xml,
        &[
            ExtraXmlPart {
                path: "word/header1.xml",
                rel_id: Some("rIdHdr1"),
                rel_type: Some(REL_TYPE_HEADER),
                target: Some("header1.xml"),
                content_type: CONTENT_TYPE_HEADER,
                bytes: header_xml.into_bytes(),
            },
            ExtraXmlPart {
                path: "word/footnotes.xml",
                rel_id: Some("rIdFn"),
                rel_type: Some(REL_TYPE_FOOTNOTES),
                target: Some("footnotes.xml"),
                content_type: CONTENT_TYPE_FOOTNOTES,
                bytes: footnotes_xml.into_bytes(),
            },
        ],
    );
    let measurer = bundled_measurer();
    let layout = layout_document_full(&pkg, &measurer, None, &LayoutOptions::default())
        .expect("full layout");

    let main_part = pkg.main_part_id().clone();
    let hdr_part = PartId::new("word/header1.xml").expect("hdr part");
    let page = &layout.pages[0];
    let body_paras = page_all_body_paragraphs(page);
    // 6 top-level paragraphs + Cell A1 + Nested B1 (+ normalized outer cell trailing empty <w:p>)
    assert!(body_paras.len() >= 8);

    // 1. Empty paragraphs: left-indented, centered, right-aligned, RTL
    let p_ind = body_paras[0];
    let p_ctr = body_paras[1];
    let p_rgt = body_paras[2];
    let p_rtl = body_paras[3];

    let c_ind = caret_at(
        &layout,
        &CaretPosition {
            part_id: main_part.clone(),
            paragraph_id: p_ind.paragraph_id,
            utf16_offset: 0,
        },
    )
    .expect("empty indented caret");
    // 720 twips + 360 twips = 54pt from col_x0 (72pt) => 126pt
    assert!((c_ind.x_pt - (p_ind.content_rect.x0 + 54.0)).abs() < 1e-3);
    assert!((c_ind.height_pt - p_ind.empty_line_height_pt).abs() < 1e-4);
    assert!(!c_ind.is_rtl);

    let c_ctr = caret_at(
        &layout,
        &CaretPosition {
            part_id: main_part.clone(),
            paragraph_id: p_ctr.paragraph_id,
            utf16_offset: 99, // out-of-range offset must clamp cleanly
        },
    )
    .expect("empty centered caret");
    let expected_ctr_x = (p_ctr.content_rect.x0 + p_ctr.content_rect.x1) * 0.5;
    assert!((c_ctr.x_pt - expected_ctr_x).abs() < 1e-3);

    let c_rgt = caret_at(
        &layout,
        &CaretPosition {
            part_id: main_part.clone(),
            paragraph_id: p_rgt.paragraph_id,
            utf16_offset: 0,
        },
    )
    .expect("empty right caret");
    assert!((c_rgt.x_pt - p_rgt.content_rect.x1).abs() < 1e-3);

    let c_rtl = caret_at(
        &layout,
        &CaretPosition {
            part_id: main_part.clone(),
            paragraph_id: p_rtl.paragraph_id,
            utf16_offset: 0,
        },
    )
    .expect("empty rtl caret");
    assert!(c_rtl.is_rtl);
    assert!((c_rtl.x_pt - p_rtl.content_rect.x1).abs() < 1e-3);

    verify_bidi_and_atom_carets(&layout, &body_paras, &main_part);
    verify_table_scopes_and_selection(&layout, page, &body_paras, &main_part, &hdr_part);
}

fn verify_bidi_and_atom_carets(
    layout: &DocumentLayout,
    body_paras: &[&ParagraphBox],
    main_part: &PartId,
) {
    // 2. BiDi visual boundaries & hit-test midpoint resolution
    let p_bidi = body_paras[4];
    let c_bidi_start = caret_at(
        layout,
        &CaretPosition {
            part_id: main_part.clone(),
            paragraph_id: p_bidi.paragraph_id,
            utf16_offset: 0,
        },
    )
    .expect("bidi logical 0");
    let c_bidi_end = caret_at(
        layout,
        &CaretPosition {
            part_id: main_part.clone(),
            paragraph_id: p_bidi.paragraph_id,
            utf16_offset: p_bidi.utf16_len,
        },
    )
    .expect("bidi logical end");
    // Logical 0 ("שלום") sits on the visual right; logical end ("עולם") sits on the visual left.
    assert!(c_bidi_start.x_pt > c_bidi_end.x_pt);

    let ltr_run = p_bidi.lines[0]
        .runs
        .iter()
        .find(|r| !r.is_rtl)
        .expect("Hello run");
    let first_glyph = &ltr_run.glyphs[0];
    let hit_left_half = hit_test(
        layout,
        0,
        Point::new(
            f64::from(first_glyph.x_pt) + f64::from(first_glyph.advance_pt) * 0.2,
            p_bidi.lines[0].rect.center().y,
        ),
        HitTestScope::Body,
    )
    .expect("hit left half of H");
    assert_eq!(hit_left_half.position.paragraph_id, p_bidi.paragraph_id);
    assert_eq!(
        hit_left_half.position.utf16_offset,
        first_glyph.cluster_utf16
    );
    assert!(!hit_left_half.trailing);

    let hit_right_half = hit_test(
        layout,
        0,
        Point::new(
            f64::from(first_glyph.x_pt) + f64::from(first_glyph.advance_pt) * 0.8,
            p_bidi.lines[0].rect.center().y,
        ),
        HitTestScope::Body,
    )
    .expect("hit right half of H");
    assert_eq!(
        hit_right_half.position.utf16_offset,
        first_glyph.cluster_utf16 + u32::from(first_glyph.utf16_len)
    );
    assert!(hit_right_half.trailing);

    // 3. Inline drawing, footnote reference, and SDT checkbox hit targets
    let p_atoms = body_paras[5];
    let drawing_sp = p_atoms.lines[0]
        .spacers
        .iter()
        .find(|s| matches!(s.kind, rocx_layout::InlineSpacerKind::InlineDrawing(_)))
        .expect("inline drawing spacer");
    let c_before_draw = caret_at(
        layout,
        &CaretPosition {
            part_id: main_part.clone(),
            paragraph_id: p_atoms.paragraph_id,
            utf16_offset: drawing_sp.utf16_start,
        },
    )
    .expect("before drawing");
    let c_after_draw = caret_at(
        layout,
        &CaretPosition {
            part_id: main_part.clone(),
            paragraph_id: p_atoms.paragraph_id,
            utf16_offset: drawing_sp.utf16_start + drawing_sp.utf16_len,
        },
    )
    .expect("after drawing");
    assert!((c_before_draw.x_pt - drawing_sp.x_pt).abs() < 1e-3);
    assert!((c_after_draw.x_pt - (drawing_sp.x_pt + drawing_sp.width_pt)).abs() < 1e-3);

    let hit_draw = hit_test(
        layout,
        0,
        Point::new(
            drawing_sp.x_pt + drawing_sp.width_pt * 0.75,
            p_atoms.lines[0].rect.center().y,
        ),
        HitTestScope::Body,
    )
    .expect("hit drawing");
    assert_eq!(hit_draw.target_kind, HitTargetKind::InlineDrawing);
    assert!(hit_draw.trailing);
    assert_eq!(
        hit_draw.position.utf16_offset,
        drawing_sp.utf16_start + drawing_sp.utf16_len
    );

    let note_sp = p_atoms.lines[0]
        .spacers
        .iter()
        .find(|s| matches!(s.kind, rocx_layout::InlineSpacerKind::NoteReference { .. }))
        .expect("note ref spacer");
    let hit_note = hit_test(
        layout,
        0,
        Point::new(
            note_sp.x_pt + note_sp.width_pt * 0.25,
            p_atoms.lines[0].rect.center().y,
        ),
        HitTestScope::Body,
    )
    .expect("hit note ref");
    assert_eq!(hit_note.target_kind, HitTargetKind::NoteReference);

    let sdt_run = p_atoms.lines[0].runs.last().expect("last sdt checkbox run");
    let hit_sdt = hit_test(
        layout,
        0,
        Point::new(
            sdt_run.x_pt + sdt_run.width_pt * 0.5,
            p_atoms.lines[0].rect.center().y,
        ),
        HitTestScope::Body,
    )
    .expect("hit sdt checkbox");
    assert_eq!(hit_sdt.target_kind, HitTargetKind::ContentControl);
}

fn verify_table_scopes_and_selection(
    layout: &DocumentLayout,
    page: &PageLayout,
    body_paras: &[&ParagraphBox],
    main_part: &PartId,
    hdr_part: &PartId,
) {
    // 4. Table cell & nested table cell caret & hit-test
    let p_cell = body_paras[6];
    let p_nested = body_paras[7];
    let c_nested = caret_at(
        layout,
        &CaretPosition {
            part_id: main_part.clone(),
            paragraph_id: p_nested.paragraph_id,
            utf16_offset: 3,
        },
    )
    .expect("nested cell caret");
    assert!(
        p_nested
            .content_rect
            .contains(Point::new(c_nested.x_pt, c_nested.y_pt + 1.0))
    );

    let hit_nested = hit_test(
        layout,
        0,
        p_nested.lines[0].rect.center(),
        HitTestScope::Body,
    )
    .expect("hit nested table cell");
    assert_eq!(hit_nested.position.paragraph_id, p_nested.paragraph_id);

    // 5. Header/footer scope filtering
    let hdr = &page.headers[0];
    let hdr_pt = hdr.rect.center();
    assert!(
        hit_test(layout, 0, hdr_pt, HitTestScope::Body).is_none(),
        "body hit-test must skip header furniture"
    );
    let hit_hdr = hit_test(layout, 0, hdr_pt, HitTestScope::HeaderFooter)
        .expect("HeaderFooter scope must hit header");
    assert_eq!(&hit_hdr.position.part_id, hdr_part);

    let hit_all_hdr =
        hit_test(layout, 0, hdr_pt, HitTestScope::All).expect("All scope must hit header");
    assert_eq!(&hit_all_hdr.position.part_id, hdr_part);

    // 5b. Footnote scope filtering
    let fn_pt = page.footnotes[0].rect().center();
    assert!(
        hit_test(layout, 0, fn_pt, HitTestScope::Body).is_none(),
        "body hit-test must skip footnote furniture"
    );
    let hit_fn =
        hit_test(layout, 0, fn_pt, HitTestScope::Notes).expect("Notes scope must hit footnote");
    assert_eq!(hit_fn.position.part_id.as_str(), "word/footnotes.xml");

    // 6. Selection rectangles spanning across paragraphs and table cells
    let rects = selection_rects(
        layout,
        &CaretPosition {
            part_id: main_part.clone(),
            paragraph_id: p_cell.paragraph_id,
            utf16_offset: 2,
        },
        &CaretPosition {
            part_id: main_part.clone(),
            paragraph_id: p_nested.paragraph_id,
            utf16_offset: 4,
        },
    );
    assert!(rects.len() >= 2);
    // Backward selection must yield identical rectangles
    let rects_rev = selection_rects(
        layout,
        &CaretPosition {
            part_id: main_part.clone(),
            paragraph_id: p_nested.paragraph_id,
            utf16_offset: 4,
        },
        &CaretPosition {
            part_id: main_part.clone(),
            paragraph_id: p_cell.paragraph_id,
            utf16_offset: 2,
        },
    );
    assert_eq!(rects, rects_rev);

    // Out-of-bounds / unknown node / empty selection must never panic
    assert!(
        caret_at(
            layout,
            &CaretPosition {
                part_id: main_part.clone(),
                paragraph_id: NodeId(999_999),
                utf16_offset: 0,
            }
        )
        .is_none()
    );
    assert!(hit_test(layout, 99, Point::new(100.0, 100.0), HitTestScope::Body).is_none());
}

#[test]
fn selection_rects_spans_lines_columns_and_pages() {
    let mut body = String::new();
    body.push_str(
        r#"<w:p><w:r><w:t>First column line one with plenty of words to wrap across multiple visual lines cleanly inside narrow column bounds.</w:t></w:r></w:p>"#,
    );
    for i in 0..36 {
        body.push_str(&format!(
            r#"<w:p><w:r><w:t>Column filler paragraph {i} with enough height to push across columns and onto page two reliably.</w:t></w:r></w:p>"#
        ));
    }
    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}">
            <w:body>
                {body}
                <w:sectPr>
                    <w:pgSz w:w="12240" w:h="15840"/>
                    <w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/>
                    <w:cols w:num="2" w:space="720"/>
                </w:sectPr>
            </w:body>
        </w:document>"#
    );
    let settings_xml = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let pkg = build_pkg_with_extras(&doc_xml, &base_styles_xml(), &settings_xml, &[]);
    let measurer = bundled_measurer();
    let layout = layout_document_full(&pkg, &measurer, None, &LayoutOptions::default())
        .expect("multi-column multi-page layout");
    assert!(layout.total_pages() >= 2);

    let p0 = page_all_body_paragraphs(&layout.pages[0])[0];
    let p_last = page_all_body_paragraphs(&layout.pages[1])
        .last()
        .copied()
        .expect("page 2 para");
    let part = pkg.main_part_id().clone();

    let sel = selection_rects(
        &layout,
        &CaretPosition {
            part_id: part.clone(),
            paragraph_id: p0.paragraph_id,
            utf16_offset: 3,
        },
        &CaretPosition {
            part_id: part.clone(),
            paragraph_id: p_last.paragraph_id,
            utf16_offset: 5,
        },
    );
    assert!(sel.iter().any(|r| r.page_index == 0));
    assert!(sel.iter().any(|r| r.page_index == 1));
    assert!(
        sel.iter()
            .filter(|r| r.page_index == 0)
            .any(|r| r.rect.x0 > layout.pages[0].columns[1].rect.x0 - 1.0),
        "must cover second column on page 0"
    );

    // Same anchor & focus returns empty
    assert!(
        selection_rects(
            &layout,
            &CaretPosition {
                part_id: part.clone(),
                paragraph_id: p0.paragraph_id,
                utf16_offset: 3,
            },
            &CaretPosition {
                part_id: part,
                paragraph_id: p0.paragraph_id,
                utf16_offset: 3,
            },
        )
        .is_empty()
    );
}

#[test]
fn d12_differential_sequence_matches_full_layout_bit_for_bit() {
    let header_xml = format!(
        r#"<w:hdr xmlns:w="{WML_NS}">
            <w:p>
                <w:r><w:t>Header Draft - Page </w:t></w:r>
                <w:fldSimple w:instr="PAGE"><w:r><w:t>1</w:t></w:r></w:fldSimple>
                <w:r><w:t> of </w:t></w:r>
                <w:fldSimple w:instr="NUMPAGES"><w:r><w:t>1</w:t></w:r></w:fldSimple>
            </w:p>
        </w:hdr>"#
    );

    // Build a multi-page document:
    // Page 0: TOC + Heading 1 + paragraphs + page break
    // Page 1: Heading 2 + editable paragraphs + anchored drawing + table + page break
    // Page 2..3: trailing untouched pages (to verify Arc::ptr_eq suffix reuse!)
    let mut body = String::new();
    body.push_str(
        r#"<w:p>
            <w:r><w:fldChar w:fldCharType="begin"/></w:r>
            <w:r><w:instrText xml:space="preserve"> TOC \o "1-3" \h \z \u </w:instrText></w:r>
            <w:r><w:fldChar w:fldCharType="separate"/></w:r>
            <w:r><w:fldChar w:fldCharType="end"/></w:r>
        </w:p>
        <w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:t>Chapter One</w:t></w:r></w:p>
        <w:p><w:r><w:t>Introductory paragraph on page one.</w:t></w:r></w:p>
        <w:p><w:r><w:br w:type="page"/></w:r></w:p>
        <w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:t>Chapter Two</w:t></w:r></w:p>
        <w:p><w:r><w:t>Editable body paragraph alpha beta gamma.</w:t></w:r></w:p>
        <w:p><w:r><w:t>Merge target paragraph delta epsilon.</w:t></w:r></w:p>
        <w:p><w:r><w:t>Paragraph adjacent to drawing wrap zone with enough words to reflow cleanly around anchored square wrap box.</w:t></w:r></w:p>
        <w:tbl>
            <w:tblPr><w:tblStyle w:val="GridCustom"/><w:tblLook w:val="04A0" w:firstRow="1"/></w:tblPr>
            <w:tblGrid><w:gridCol w:w="3600"/><w:gridCol w:w="3600"/></w:tblGrid>
            <w:tr><w:tc><w:p><w:r><w:t>Header A</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>Header B</w:t></w:r></w:p></w:tc></w:tr>
            <w:tr><w:tc><w:p><w:r><w:t>Row 1 A</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>Row 1 B</w:t></w:r></w:p></w:tc></w:tr>
        </w:tbl>
        <w:p><w:r><w:br w:type="page"/></w:r></w:p>
        <w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:t>Chapter Three</w:t></w:r></w:p>
        <w:p><w:r><w:t>Trailing page three stable text.</w:t></w:r></w:p>
        <w:p><w:r><w:br w:type="page"/></w:r></w:p>
        <w:p><w:r><w:t>Trailing page four stable text.</w:t></w:r></w:p>"#,
    );

    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:r="{R_NS}">
            <w:body>
                {body}
                <w:sectPr>
                    <w:headerReference w:type="default" r:id="rIdHdr1"/>
                    <w:pgSz w:w="12240" w:h="15840"/>
                    <w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440" w:header="720" w:footer="720"/>
                </w:sectPr>
            </w:body>
        </w:document>"#
    );
    let settings_xml = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let pkg = build_pkg_with_extras(
        &doc_xml,
        &base_styles_xml(),
        &settings_xml,
        &[ExtraXmlPart {
            path: "word/header1.xml",
            rel_id: Some("rIdHdr1"),
            rel_type: Some(REL_TYPE_HEADER),
            target: Some("header1.xml"),
            content_type: CONTENT_TYPE_HEADER,
            bytes: header_xml.into_bytes(),
        }],
    );

    let mut store = TreePackageStore::new(pkg);
    let measurer = bundled_measurer();
    let opts = LayoutOptions::default();
    let mut cache = IncrementalLayoutCache::new();

    let paras = store.body().index().paragraphs().to_vec();
    let main_part = store.package().main_part_id().clone();
    let p_h1 = paras[1];
    let p_h2 = paras[4];
    let p_edit = paras[5];
    let p_merge = paras[6];
    let p_wrap = paras[7];
    let p_tail = paras[13]; // Trailing page 4 paragraph

    let tables = store.body().index().tables().to_vec();
    let tbl_id = tables[0];

    let sample_positions = vec![
        CaretPosition {
            part_id: main_part.clone(),
            paragraph_id: p_h1,
            utf16_offset: 3,
        },
        CaretPosition {
            part_id: main_part.clone(),
            paragraph_id: p_edit,
            utf16_offset: 4,
        },
        CaretPosition {
            part_id: main_part,
            paragraph_id: p_tail,
            utf16_offset: 5,
        },
    ];

    // Step 0: Initial cold layout
    let pkg0 = store.snapshot();
    let mut prev_inc = layout_document_incremental(&pkg0, &measurer, None, &opts, &mut cache, None)
        .expect("initial incremental");
    let full0 = layout_document_full(&pkg0, &measurer, None, &opts).expect("initial full");
    assert_d12_exact_equivalence("step0_init", &prev_inc, &full0, &sample_positions);
    assert_eq!(prev_inc.total_pages(), 4);

    // Helper closure-style macro/fn to run one step and assert D12 equivalence
    let verify_step = |label: &str,
                       store_ref: &TreePackageStore,
                       chg: rocx_store::ModelChange,
                       cache_ref: &mut IncrementalLayoutCache|
     -> DocumentLayout {
        let snap = store_ref.snapshot();
        let inc = layout_document_incremental(&snap, &measurer, None, &opts, cache_ref, Some(&chg))
            .unwrap_or_else(|e| panic!("[{label}] incremental failed: {e}"));
        let full = layout_document_full(&snap, &measurer, None, &opts)
            .unwrap_or_else(|e| panic!("[{label}] full failed: {e}"));
        assert_d12_exact_equivalence(label, &inc, &full, &sample_positions);
        inc
    };

    // Step 1: Typing (InsertText) inside p_edit on Page 1 -> trailing pages 2 & 3 MUST reuse Arc::ptr_eq!
    let chg1 = store
        .transact_story(
            StoryScope::Body,
            [TreeDocOp::InsertText {
                paragraph_id: p_edit,
                offset: 8,
                text: " quick".to_owned(),
            }],
            TransactionOptions::interactive(),
        )
        .expect("step 1 insert text");
    assert_eq!(chg1.impact, ImpactClass::TextLocal);
    let inc1 = verify_step("step1_insert_text", &store, chg1, &mut cache);
    assert!(
        Arc::ptr_eq(&prev_inc.pages[0], &inc1.pages[0]),
        "prefix page 0 should be reused by Arc::ptr_eq on localized page 1 edit"
    );
    assert!(
        Arc::ptr_eq(&prev_inc.pages[2], &inc1.pages[2]),
        "trailing page 2 should be reused by Arc::ptr_eq on localized page 1 edit"
    );
    assert!(
        Arc::ptr_eq(&prev_inc.pages[3], &inc1.pages[3]),
        "trailing page 3 should be reused by Arc::ptr_eq on localized page 1 edit"
    );
    prev_inc = inc1;

    // Step 2: Typing longer text causing line wrap
    let chg2 = store
        .transact_story(
            StoryScope::Body,
            [TreeDocOp::InsertText {
                paragraph_id: p_edit,
                offset: 0,
                text: "Extended multi-word prefix added to wrap onto a second line cleanly. "
                    .to_owned(),
            }],
            TransactionOptions::interactive(),
        )
        .expect("step 2 wrap insert");
    let _inc2 = verify_step("step2_insert_wrap", &store, chg2, &mut cache);
    assert!(Arc::ptr_eq(&prev_inc.pages[3], &_inc2.pages[3]));

    // Step 3: DeleteText
    let chg3 = store
        .transact_story(
            StoryScope::Body,
            [TreeDocOp::DeleteText {
                paragraph_id: p_edit,
                start: 0,
                end: 20,
            }],
            TransactionOptions::interactive(),
        )
        .expect("step 3 delete text");
    let _ = verify_step("step3_delete_text", &store, chg3, &mut cache);

    // Step 4: SetRunProperties (bolding)
    let chg4 = store
        .transact_story(
            StoryScope::Body,
            [TreeDocOp::SetRunProperties {
                paragraph_id: p_edit,
                start: 0,
                end: 10,
                properties: vec![OoxmlProperty::flag("b")],
            }],
            TransactionOptions::interactive(),
        )
        .expect("step 4 bold");
    prev_inc = verify_step("step4_bold", &store, chg4, &mut cache);

    // Step 5: SplitParagraph
    let chg5 = store
        .transact_story(
            StoryScope::Body,
            [TreeDocOp::SplitParagraph {
                paragraph_id: p_edit,
                offset: 12,
                tail_style_id: None,
            }],
            TransactionOptions::interactive(),
        )
        .expect("step 5 split");
    let split_tail_id = chg5.created_nodes[0];
    let inc5 = verify_step("step5_split", &store, chg5, &mut cache);
    assert!(
        Arc::ptr_eq(&prev_inc.pages[3], &inc5.pages[3]),
        "trailing page 3 must still converge and reuse Arc::ptr_eq after SplitParagraph on page 1; stats={:?}",
        cache.last_stats()
    );
    prev_inc = inc5;

    // Step 6: JoinParagraphs
    let chg6 = store
        .transact_story(
            StoryScope::Body,
            [TreeDocOp::JoinParagraphs {
                first_id: p_edit,
                second_id: split_tail_id,
            }],
            TransactionOptions::interactive(),
        )
        .expect("step 6 join");
    let _ = p_merge;
    let inc6 = verify_step("step6_join", &store, chg6, &mut cache);
    assert!(Arc::ptr_eq(&prev_inc.pages[3], &inc6.pages[3]));

    // Step 7: InsertTableRow
    let chg7 = store
        .transact_story(
            StoryScope::Body,
            [TreeDocOp::InsertTableRow {
                table_id: tbl_id,
                row_index: 2,
            }],
            TransactionOptions::interactive(),
        )
        .expect("step 7 insert table row");
    let _ = verify_step("step7_insert_table_row", &store, chg7, &mut cache);

    // Step 8: Insert anchored drawing and then move it via PositionDrawing
    let chg8a = store
        .transact_story(
            StoryScope::Body,
            [TreeDocOp::InsertDrawing {
                paragraph_id: p_wrap,
                offset: 0,
                width_emu: 914_400,  // 72 pt
                height_emu: 914_400, // 72 pt
                content_type: "image/png".to_owned(),
                bytes: tiny_png_bytes(),
                name: "FloatBox".to_owned(),
                alt_text: None,
                anchor: Some(DrawingAnchorSpec {
                    behind_doc: false,
                    allow_overlap: false,
                    position: DrawingPositionSpec {
                        relative_from_h: HorizontalRelativeFrom::Column,
                        horizontal: HorizontalPlacement::Align(HorizontalAlign::Left),
                        relative_from_v: VerticalRelativeFrom::Paragraph,
                        vertical: VerticalPlacement::OffsetEmu(0),
                    },
                    wrap: DrawingWrap::Square {
                        wrap_text: DrawingWrapText::BothSides,
                    },
                }),
            }],
            TransactionOptions::interactive(),
        )
        .expect("step 8a insert anchored drawing");
    let drawing_id = chg8a.created_nodes[0];
    prev_inc = verify_step("step8a_insert_drawing", &store, chg8a, &mut cache);

    let chg8 = store
        .transact_story(
            StoryScope::Body,
            [TreeDocOp::PositionDrawing {
                drawing_id,
                position: DrawingPositionSpec {
                    relative_from_h: HorizontalRelativeFrom::Column,
                    horizontal: HorizontalPlacement::Align(HorizontalAlign::Right),
                    relative_from_v: VerticalRelativeFrom::Paragraph,
                    vertical: VerticalPlacement::OffsetEmu(228_600),
                },
            }],
            TransactionOptions::interactive(),
        )
        .expect("step 8 move anchored drawing");
    let inc8 = verify_step("step8_move_drawing", &store, chg8, &mut cache);
    assert!(Arc::ptr_eq(&prev_inc.pages[3], &inc8.pages[3]));

    // Step 9: ModifyStyle
    let chg9 = store
        .apply_style_op(StyleOp::ModifyStyle {
            style_id: "Normal".to_owned(),
            patch: StylePatch {
                r_pr: Some(vec![
                    OoxmlProperty::with_attrs(
                        "rFonts",
                        [("ascii", "Calibri"), ("hAnsi", "Calibri"), ("cs", "Arial")],
                    ),
                    OoxmlProperty::val("sz", "20"),
                ]),
                ..StylePatch::default()
            },
        })
        .expect("step 9 modify style");
    let _ = verify_step("step9_modify_style", &store, chg9, &mut cache);

    // Step 10: Modify conditional table cell margin (`cond_tc_mar`) via ImportStylesFromTemplate
    let updated_styles_xml = format!(
        r#"<w:styles xmlns:w="{WML_NS}">
            <w:style w:type="table" w:styleId="GridCustom">
                <w:name w:val="Grid Custom"/>
                <w:tblPr>
                    <w:tblCellMar>
                        <w:top w:w="60" w:type="dxa"/>
                        <w:left w:w="100" w:type="dxa"/>
                        <w:bottom w:w="60" w:type="dxa"/>
                        <w:right w:w="100" w:type="dxa"/>
                    </w:tblCellMar>
                </w:tblPr>
                <w:tblStylePr w:type="firstRow">
                    <w:tcPr>
                        <w:tcMar>
                            <w:top w:w="360" w:type="dxa"/>
                            <w:left w:w="240" w:type="dxa"/>
                            <w:bottom w:w="360" w:type="dxa"/>
                            <w:right w:w="240" w:type="dxa"/>
                        </w:tcMar>
                    </w:tcPr>
                </w:tblStylePr>
            </w:style>
        </w:styles>"#
    );
    let tpl_pkg = build_pkg_with_extras(
        &format!(r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p/></w:body></w:document>"#),
        &updated_styles_xml,
        &settings_xml,
        &[],
    );
    // Direct cascade cache_token check for cond_tc_mar!
    let base_theme = ThemeCatalog::from_package(store.package());
    let base_compat = CompatibilityProfile::from_package(store.package());
    let tok_before =
        StyleCascade::from_package(store.package(), &base_theme, &base_compat).cache_token();

    let chg10 = store
        .apply_style_op(StyleOp::ImportStylesFromTemplate {
            source: tpl_pkg,
            style_ids: Some(vec!["GridCustom".to_owned()]),
            include_doc_defaults: false,
            overwrite_existing: true,
        })
        .expect("step 10 import cond_tc_mar style");
    let tok_after =
        StyleCascade::from_package(store.package(), &base_theme, &base_compat).cache_token();
    assert_ne!(
        tok_before, tok_after,
        "cond_tc_mar update must change StyleCascade::cache_token()"
    );
    let _ = verify_step("step10_cond_tc_mar", &store, chg10, &mut cache);

    // Step 11: SetSectionMark (triggers extra page -> NUMPAGES & TOC re-evaluation!)
    let chg11 = store
        .transact_story(
            StoryScope::Body,
            [TreeDocOp::SetSectionMark {
                paragraph_id: p_edit,
                break_type: Some(SectionBreakType::NextPage),
            }],
            TransactionOptions::interactive(),
        )
        .expect("step 11 section break");
    let inc11 = verify_step("step11_section_break", &store, chg11, &mut cache);
    assert_eq!(inc11.total_pages(), 5);

    // Step 12: Rename Heading 2 -> triggers TOC entry update on Page 0!
    let chg12 = store
        .transact_story(
            StoryScope::Body,
            [TreeDocOp::InsertText {
                paragraph_id: p_h2,
                offset: 11,
                text: " Updated".to_owned(),
            }],
            TransactionOptions::interactive(),
        )
        .expect("step 12 rename heading for TOC");
    let inc12 = verify_step("step12_toc_heading_update", &store, chg12, &mut cache);
    assert!(
        inc12
            .toc_entries
            .iter()
            .any(|e| e.title == "Chapter Two Updated"),
        "TOC must reflect renamed heading"
    );

    // Step 13: Edit Header story part -> must re-evaluate headers across pages cleanly!
    let hdr_store = store
        .story_store(StoryScope::HeaderFooter {
            rel_id: "rIdHdr1".to_owned(),
        })
        .expect("open header store");
    let hdr_p0 = hdr_store.index().paragraphs()[0];
    let chg13 = store
        .transact_story(
            StoryScope::HeaderFooter {
                rel_id: "rIdHdr1".to_owned(),
            },
            [TreeDocOp::InsertText {
                paragraph_id: hdr_p0,
                offset: 6,
                text: "Revised ".to_owned(),
            }],
            TransactionOptions::interactive(),
        )
        .expect("step 13 edit header");
    assert_eq!(chg13.impact, ImpactClass::Global);
    let _ = verify_step("step13_edit_header", &store, chg13, &mut cache);

    // Step 14: Undo
    let chg14 = store.undo().expect("step 14 undo");
    let _ = verify_step("step14_undo", &store, chg14, &mut cache);

    // Step 15: Redo
    let chg15 = store.redo().expect("step 15 redo");
    let _ = verify_step("step15_redo", &store, chg15, &mut cache);
}

#[test]
fn incremental_handles_continuous_columns_footnotes_and_proofing() {
    // 1. Continuous 2-column balanced section + footnote back-edge + proofing
    let footnotes_xml = format!(
        r#"<w:footnotes xmlns:w="{WML_NS}">
            <w:footnote w:id="1"><w:p><w:r><w:footnoteRef/><w:t> Note one text.</w:t></w:r></w:p></w:footnote>
        </w:footnotes>"#
    );
    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}">
            <w:body>
                <w:p><w:r><w:t>Column one alpha bravo charlie.</w:t></w:r></w:p>
                <w:p><w:r><w:t>Column two delta hte echo.</w:t></w:r></w:p>
                <w:p><w:r><w:t>Column three foxtrot golf.</w:t></w:r><w:r><w:footnoteReference w:id="1"/></w:r></w:p>
                <w:p><w:pPr><w:sectPr><w:cols w:num="2" w:space="720"/></w:sectPr></w:pPr><w:r><w:t>End of balanced cols.</w:t></w:r></w:p>
                <w:p><w:r><w:t>Following continuous section text.</w:t></w:r></w:p>
                <w:sectPr>
                    <w:type w:val="continuous"/>
                    <w:pgSz w:w="12240" w:h="15840"/>
                    <w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/>
                </w:sectPr>
            </w:body>
        </w:document>"#
    );
    let settings_xml = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let pkg = build_pkg_with_extras(
        &doc_xml,
        &base_styles_xml(),
        &settings_xml,
        &[ExtraXmlPart {
            path: "word/footnotes.xml",
            rel_id: Some("rIdFn"),
            rel_type: Some(REL_TYPE_FOOTNOTES),
            target: Some("footnotes.xml"),
            content_type: CONTENT_TYPE_FOOTNOTES,
            bytes: footnotes_xml.into_bytes(),
        }],
    );

    let mut store = TreePackageStore::new(pkg);
    let measurer = bundled_measurer();
    let opts = LayoutOptions::default();
    let mut cache = IncrementalLayoutCache::new();
    let mut proof_inc = ProofEngine::new();
    let mut proof_full = ProofEngine::new();

    let paras = store.body().index().paragraphs().to_vec();
    let p_col = paras[1];
    let p_tail = paras[4];

    let snap0 = store.snapshot();
    let inc0 = layout_document_incremental(
        &snap0,
        &measurer,
        Some(&mut proof_inc),
        &opts,
        &mut cache,
        None,
    )
    .expect("inc0 with proof");
    let full0 = layout_document_full(&snap0, &measurer, Some(&mut proof_full), &opts)
        .expect("full0 with proof");
    assert_d12_exact_equivalence("proof_cols_init", &inc0, &full0, &[]);

    // Edit balanced column paragraph & check convergence
    let chg1 = store
        .transact_story(
            StoryScope::Body,
            [TreeDocOp::InsertText {
                paragraph_id: p_col,
                offset: 0,
                text: "Extra text in balanced column two to force column rebalance. ".to_owned(),
            }],
            TransactionOptions::interactive(),
        )
        .expect("edit balanced col");
    let snap1 = store.snapshot();
    let inc1 = layout_document_incremental(
        &snap1,
        &measurer,
        Some(&mut proof_inc),
        &opts,
        &mut cache,
        Some(&chg1),
    )
    .expect("inc1 with proof");
    let full1 = layout_document_full(&snap1, &measurer, Some(&mut proof_full), &opts)
        .expect("full1 with proof");
    assert_d12_exact_equivalence("proof_cols_edit", &inc1, &full1, &[]);

    // Delete the paragraph containing the footnote reference -> footnote negotiation must shrink cleanly!
    let chg2 = store
        .transact_story(
            StoryScope::Body,
            [TreeDocOp::DeleteBlock { block_id: paras[2] }],
            TransactionOptions::interactive(),
        )
        .expect("delete footnote ref block");
    let snap2 = store.snapshot();
    let inc2 = layout_document_incremental(
        &snap2,
        &measurer,
        Some(&mut proof_inc),
        &opts,
        &mut cache,
        Some(&chg2),
    )
    .expect("inc2 delete fn");
    let full2 = layout_document_full(&snap2, &measurer, Some(&mut proof_full), &opts)
        .expect("full2 delete fn");
    assert_d12_exact_equivalence("proof_cols_delete_fn", &inc2, &full2, &[]);
    assert!(inc2.pages[0].footnotes.is_empty());

    // Undo deletion of footnote reference -> footnote returns cleanly
    let chg3 = store.undo().expect("undo delete fn");
    let snap3 = store.snapshot();
    let inc3 = layout_document_incremental(
        &snap3,
        &measurer,
        Some(&mut proof_inc),
        &opts,
        &mut cache,
        Some(&chg3),
    )
    .expect("inc3 undo fn");
    let full3 = layout_document_full(&snap3, &measurer, Some(&mut proof_full), &opts)
        .expect("full3 undo fn");
    assert_d12_exact_equivalence("proof_cols_undo_fn", &inc3, &full3, &[]);
    assert!(!inc3.pages[0].footnotes.is_empty());

    // Edit tail paragraph while ProofEngine is active
    let chg4 = store
        .transact_story(
            StoryScope::Body,
            [TreeDocOp::InsertText {
                paragraph_id: p_tail,
                offset: 0,
                text: "Hllo ".to_owned(),
            }],
            TransactionOptions::interactive(),
        )
        .expect("edit tail misspelled");
    let snap4 = store.snapshot();
    let inc4 = layout_document_incremental(
        &snap4,
        &measurer,
        Some(&mut proof_inc),
        &opts,
        &mut cache,
        Some(&chg4),
    )
    .expect("inc4 proof typo");
    let full4 = layout_document_full(&snap4, &measurer, Some(&mut proof_full), &opts)
        .expect("full4 proof typo");
    assert_d12_exact_equivalence("proof_typo_edit", &inc4, &full4, &[]);
    let body_ps4 = page_all_body_paragraphs(&inc4.pages[0]);
    assert!(
        body_ps4
            .last()
            .expect("tail para")
            .proof_spans
            .iter()
            .any(|s| s.utf16_start == 0),
        "ProofEngine must flag 'Hllo' on incremental run"
    );

    // Silence unused imports warning cleanly by checking endnotes/tables helper
    let mut tbls = Vec::new();
    collect_tables_recursive(&inc4.pages[0].columns[0].blocks, &mut tbls);
    assert!(tbls.is_empty());
    let _ = BTreeMap::<String, String>::new();
    let _ = REL_TYPE_ENDNOTES;
    let _ = CONTENT_TYPE_ENDNOTES;
}

#[test]
fn dirty_page_reuses_unchanged_block_arc() {
    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}">
            <w:body>
                <w:p><w:r><w:t>Untouched block zero.</w:t></w:r></w:p>
                <w:p><w:r><w:t>Untouched block one.</w:t></w:r></w:p>
                <w:p><w:r><w:t>Untouched neighbor two.</w:t></w:r></w:p>
                <w:p><w:r><w:t>Target paragraph three.</w:t></w:r></w:p>
                <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
            </w:body>
        </w:document>"#
    );
    let settings_xml = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let pkg = build_pkg_with_extras(&doc_xml, &base_styles_xml(), &settings_xml, &[]);
    let mut store = TreePackageStore::new(pkg);
    let measurer = bundled_measurer();
    let opts = LayoutOptions::default();
    let mut cache = IncrementalLayoutCache::new();

    let paras = store.body().index().paragraphs().to_vec();
    let snap0 = store.snapshot();
    let inc0 = layout_document_incremental(&snap0, &measurer, None, &opts, &mut cache, None)
        .expect("cold inc0");

    let chg = store
        .transact_story(
            StoryScope::Body,
            [TreeDocOp::InsertText {
                paragraph_id: paras[3],
                offset: 0,
                text: "Edited ".to_owned(),
            }],
            TransactionOptions::interactive(),
        )
        .expect("edit p3");
    let snap1 = store.snapshot();
    let inc1 = layout_document_incremental(&snap1, &measurer, None, &opts, &mut cache, Some(&chg))
        .expect("warm inc1");
    let full1 = layout_document_full(&snap1, &measurer, None, &opts).expect("full1");
    assert_d12_exact_equivalence("dirty_page_block_reuse", &inc1, &full1, &[]);

    let BlockBox::Paragraph(p0_before) = &inc0.pages[0].columns[0].blocks[0] else {
        panic!("expected paragraph 0");
    };
    let BlockBox::Paragraph(p0_after) = &inc1.pages[0].columns[0].blocks[0] else {
        panic!("expected paragraph 0");
    };
    assert!(
        Arc::ptr_eq(p0_before, p0_after),
        "unchanged paragraph 0 on dirty page must reuse Arc<ParagraphBox>; stats={:?}",
        cache.last_stats()
    );
}

#[test]
fn footnote_shift_across_pages_prunes_stale_reserves() {
    let mut body_paras = String::new();
    for i in 0..5 {
        body_paras.push_str(&format!(
            "<w:p><w:r><w:t>Filler line {i}.</w:t></w:r></w:p>"
        ));
    }
    body_paras
        .push_str(r#"<w:p><w:r><w:t>Cited line.</w:t><w:footnoteReference w:id="1"/></w:r></w:p>"#);
    body_paras.push_str(r#"<w:p><w:r><w:t>Trailing text after ref.</w:t></w:r></w:p>"#);
    // 230pt height with 36pt top/bottom margins = 158pt body area.
    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>{body_paras}<w:sectPr><w:pgSz w:w="12240" w:h="4600"/><w:pgMar w:top="720" w:right="1440" w:bottom="720" w:left="1440"/></w:sectPr></w:body></w:document>"#
    );
    let footnotes_xml = format!(
        r#"<w:footnotes xmlns:w="{WML_NS}">
            <w:footnote w:type="separator" w:id="-1"><w:p><w:r><w:separator/></w:r></w:p></w:footnote>
            <w:footnote w:type="continuationSeparator" w:id="0"><w:p><w:r><w:continuationSeparator/></w:r></w:p></w:footnote>
            <w:footnote w:id="1"><w:p><w:r><w:t>Footnote line one with plenty of words so it reserves tall space at the bottom of the page.</w:t></w:r></w:p></w:footnote>
        </w:footnotes>"#
    );
    let settings_xml = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let pkg = build_pkg_with_extras(
        &doc_xml,
        &base_styles_xml(),
        &settings_xml,
        &[ExtraXmlPart {
            path: "word/footnotes.xml",
            rel_id: Some("rIdFn"),
            rel_type: Some(REL_TYPE_FOOTNOTES),
            target: Some("footnotes.xml"),
            content_type: CONTENT_TYPE_FOOTNOTES,
            bytes: footnotes_xml.into_bytes(),
        }],
    );
    let mut store = TreePackageStore::new(pkg);
    let measurer = bundled_measurer();
    let opts = LayoutOptions::default();
    let mut cache = IncrementalLayoutCache::new();
    let paras = store.body().index().paragraphs().to_vec();

    let snap0 = store.snapshot();
    let inc0 = layout_document_incremental(&snap0, &measurer, None, &opts, &mut cache, None)
        .expect("cold inc0");
    let full0 = layout_document_full(&snap0, &measurer, None, &opts).expect("full0");
    assert_d12_exact_equivalence("fn_shift_cold", &inc0, &full0, &[]);
    assert!(!inc0.pages[0].footnotes.is_empty());

    // Push footnote citation off page 0 without modifying footnotes.xml.
    let chg1 = store
        .transact_story(
            StoryScope::Body,
            [TreeDocOp::InsertText {
                paragraph_id: paras[0],
                offset: 0,
                text: "Long expanding prefix text designed to wrap across multiple lines inside the page body and push the footnote citation onto the following page cleanly. "
                    .repeat(4),
            }],
            TransactionOptions::interactive(),
        )
        .expect("push footnote off page 0");
    let snap1 = store.snapshot();
    let inc1 = layout_document_incremental(&snap1, &measurer, None, &opts, &mut cache, Some(&chg1))
        .expect("warm inc1");
    let full1 = layout_document_full(&snap1, &measurer, None, &opts).expect("full1");
    assert_d12_exact_equivalence("fn_shift_pushed", &inc1, &full1, &[]);
    assert!(inc1.pages[0].footnotes.is_empty());
    assert!(!inc1.pages[1].footnotes.is_empty());

    // Pull footnote back onto page 0.
    let chg2 = store.undo().expect("undo push");
    let snap2 = store.snapshot();
    let inc2 = layout_document_incremental(&snap2, &measurer, None, &opts, &mut cache, Some(&chg2))
        .expect("warm inc2");
    let full2 = layout_document_full(&snap2, &measurer, None, &opts).expect("full2");
    assert_d12_exact_equivalence("fn_shift_pulled_back", &inc2, &full2, &[]);
    assert!(!inc2.pages[0].footnotes.is_empty());
}

#[test]
fn non_empty_footnote_overflow_page_invalidates_trailing_splice() {
    let long_top = "Filler line text on page zero forcing footnote two to overflow onto page one alongside body content cleanly. "
        .repeat(3);
    let body_paras = format!(
        r#"<w:p><w:r><w:t>{long_top}</w:t></w:r></w:p>
           <w:p><w:r><w:t>Ref one.</w:t><w:footnoteReference w:id="1"/><w:t> Ref two.</w:t><w:footnoteReference w:id="2"/></w:r></w:p>
           <w:p><w:r><w:br w:type="page"/></w:r></w:p>
           <w:p><w:r><w:t>Second page body paragraph alongside overflow footnote.</w:t></w:r></w:p>"#
    );
    // 170pt height with 24pt top/bottom margins = 122pt body height so footnote 2 overflows on cold pass and fits after shrinking page 0.
    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>{body_paras}<w:sectPr><w:pgSz w:w="12240" w:h="3400"/><w:pgMar w:top="480" w:right="1440" w:bottom="480" w:left="1440"/></w:sectPr></w:body></w:document>"#
    );
    let footnotes_xml = format!(
        r#"<w:footnotes xmlns:w="{WML_NS}">
            <w:footnote w:type="separator" w:id="-1"><w:p><w:r><w:separator/></w:r></w:p></w:footnote>
            <w:footnote w:type="continuationSeparator" w:id="0"><w:p><w:r><w:continuationSeparator/></w:r></w:p></w:footnote>
            <w:footnote w:id="1"><w:p><w:r><w:t>First footnote occupies space on page zero with multiple wrapped lines of content so the second footnote overflows cleanly onto the next page.</w:t></w:r></w:p></w:footnote>
            <w:footnote w:id="2"><w:p><w:r><w:t>Second footnote overflows onto page one where body paragraphs also live cleanly.</w:t></w:r></w:p></w:footnote>
        </w:footnotes>"#
    );
    let settings_xml = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let pkg = build_pkg_with_extras(
        &doc_xml,
        &base_styles_xml(),
        &settings_xml,
        &[ExtraXmlPart {
            path: "word/footnotes.xml",
            rel_id: Some("rIdFn"),
            rel_type: Some(REL_TYPE_FOOTNOTES),
            target: Some("footnotes.xml"),
            content_type: CONTENT_TYPE_FOOTNOTES,
            bytes: footnotes_xml.into_bytes(),
        }],
    );
    let mut store = TreePackageStore::new(pkg);
    let measurer = bundled_measurer();
    let opts = LayoutOptions::default();
    let mut cache = IncrementalLayoutCache::new();
    let paras = store.body().index().paragraphs().to_vec();

    let snap0 = store.snapshot();
    let inc0 = layout_document_incremental(&snap0, &measurer, None, &opts, &mut cache, None)
        .expect("cold inc0");
    let full0 = layout_document_full(&snap0, &measurer, None, &opts).expect("full0");
    assert_d12_exact_equivalence("fn_non_empty_ov_cold", &inc0, &full0, &[]);
    assert_eq!(
        inc0.pages.len(),
        2,
        "expected 2 pages; stats={:?}",
        cache.last_stats()
    );
    assert!(!inc0.pages[1].columns[0].blocks.is_empty());
    assert!(!inc0.pages[1].footnotes.is_empty());

    // Delete the wrapped text above the footnote refs on page 0 so page 0 absorbs both footnotes.
    let del_len = long_top.encode_utf16().count().saturating_sub(8);
    let chg = store
        .transact_story(
            StoryScope::Body,
            [TreeDocOp::DeleteText {
                paragraph_id: paras[0],
                start: 0,
                end: del_len,
            }],
            TransactionOptions::interactive(),
        )
        .expect("shrink page 0");
    let snap1 = store.snapshot();
    let inc1 = layout_document_incremental(&snap1, &measurer, None, &opts, &mut cache, Some(&chg))
        .expect("warm inc1");
    let full1 = layout_document_full(&snap1, &measurer, None, &opts).expect("full1");
    assert_d12_exact_equivalence("fn_non_empty_ov_absorbed", &inc1, &full1, &[]);
    assert!(inc1.pages[1].footnotes.is_empty());
    assert!(inc1.pages[1].note_separators.is_empty());
}

#[test]
fn skipped_prefix_page_preserves_note_proof_squiggles() {
    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}">
            <w:body>
                <w:p><w:r><w:t>Hello world</w:t><w:footnoteReference w:id="1"/></w:r></w:p>
                <w:p><w:r><w:br w:type="page"/></w:r></w:p>
                <w:p><w:r><w:t>Page one untouched lead.</w:t></w:r></w:p>
                <w:p><w:r><w:t>Tail paragraph.</w:t></w:r></w:p>
                <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
            </w:body>
        </w:document>"#
    );
    let footnotes_xml = format!(
        r#"<w:footnotes xmlns:w="{WML_NS}">
            <w:footnote w:type="separator" w:id="-1"><w:p><w:r><w:separator/></w:r></w:p></w:footnote>
            <w:footnote w:type="continuationSeparator" w:id="0"><w:p><w:r><w:continuationSeparator/></w:r></w:p></w:footnote>
            <w:footnote w:id="1"><w:p><w:r><w:t>Hllo wrld typo in prefix footnote.</w:t></w:r></w:p></w:footnote>
        </w:footnotes>"#
    );
    let settings_xml = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let pkg = build_pkg_with_extras(
        &doc_xml,
        &base_styles_xml(),
        &settings_xml,
        &[ExtraXmlPart {
            path: "word/footnotes.xml",
            rel_id: Some("rIdFn"),
            rel_type: Some(REL_TYPE_FOOTNOTES),
            target: Some("footnotes.xml"),
            content_type: CONTENT_TYPE_FOOTNOTES,
            bytes: footnotes_xml.into_bytes(),
        }],
    );
    let mut store = TreePackageStore::new(pkg);
    let measurer = bundled_measurer();
    let opts = LayoutOptions::default();
    let mut cache = IncrementalLayoutCache::new();
    let mut proof_inc = ProofEngine::new();
    let mut proof_full = ProofEngine::new();
    let paras = store.body().index().paragraphs().to_vec();

    let snap0 = store.snapshot();
    let inc0 = layout_document_incremental(
        &snap0,
        &measurer,
        Some(&mut proof_inc),
        &opts,
        &mut cache,
        None,
    )
    .expect("cold proof inc0");
    let full0 = layout_document_full(&snap0, &measurer, Some(&mut proof_full), &opts)
        .expect("cold proof full0");
    assert_d12_exact_equivalence("prefix_note_proof_cold", &inc0, &full0, &[]);

    let chg = store
        .transact_story(
            StoryScope::Body,
            [TreeDocOp::InsertText {
                paragraph_id: paras[3],
                offset: 0,
                text: "Updated ".to_owned(),
            }],
            TransactionOptions::interactive(),
        )
        .expect("edit final page only");
    let snap1 = store.snapshot();
    let inc1 = layout_document_incremental(
        &snap1,
        &measurer,
        Some(&mut proof_inc),
        &opts,
        &mut cache,
        Some(&chg),
    )
    .expect("warm proof inc1");
    let full1 = layout_document_full(&snap1, &measurer, Some(&mut proof_full), &opts)
        .expect("full proof 1");
    assert_d12_exact_equivalence("prefix_note_proof_warm", &inc1, &full1, &[]);
    assert!(
        Arc::ptr_eq(&inc0.pages[0], &inc1.pages[0]),
        "prefix page 0 not reused: stats={:?}",
        cache.last_stats()
    );
    let BlockBox::Paragraph(fn_p) = &inc1.pages[0].footnotes[0] else {
        panic!("expected footnote paragraph");
    };
    assert!(!fn_p.proof_spans.is_empty());
    assert!(!fn_p.proof_squiggles.is_empty());
}

#[test]
fn mid_section_prefix_skip_preserves_prior_page_endnotes() {
    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}">
            <w:body>
                <w:p><w:r><w:t>Page zero</w:t><w:endnoteReference w:id="1"/></w:r></w:p>
                <w:p><w:r><w:br w:type="page"/></w:r></w:p>
                <w:p><w:r><w:t>Page one</w:t><w:endnoteReference w:id="2"/></w:r></w:p>
                <w:p><w:r><w:br w:type="page"/></w:r></w:p>
                <w:p><w:r><w:t>Page two untouched</w:t><w:endnoteReference w:id="3"/></w:r></w:p>
                <w:p><w:r><w:t>Page two editable tail.</w:t></w:r></w:p>
                <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
            </w:body>
        </w:document>"#
    );
    let endnotes_xml = format!(
        r#"<w:endnotes xmlns:w="{WML_NS}">
            <w:endnote w:type="separator" w:id="-1"><w:p><w:r><w:separator/></w:r></w:p></w:endnote>
            <w:endnote w:type="continuationSeparator" w:id="0"><w:p><w:r><w:continuationSeparator/></w:r></w:p></w:endnote>
            <w:endnote w:id="1"><w:p><w:r><w:t>Endnote one.</w:t></w:r></w:p></w:endnote>
            <w:endnote w:id="2"><w:p><w:r><w:t>Endnote two.</w:t></w:r></w:p></w:endnote>
            <w:endnote w:id="3"><w:p><w:r><w:t>Endnote three.</w:t></w:r></w:p></w:endnote>
        </w:endnotes>"#
    );
    let settings_xml = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let pkg = build_pkg_with_extras(
        &doc_xml,
        &base_styles_xml(),
        &settings_xml,
        &[ExtraXmlPart {
            path: "word/endnotes.xml",
            rel_id: Some("rIdEn"),
            rel_type: Some(REL_TYPE_ENDNOTES),
            target: Some("endnotes.xml"),
            content_type: CONTENT_TYPE_ENDNOTES,
            bytes: endnotes_xml.into_bytes(),
        }],
    );
    let mut store = TreePackageStore::new(pkg);
    let measurer = bundled_measurer();
    let opts = LayoutOptions::default();
    let mut cache = IncrementalLayoutCache::new();
    let paras = store.body().index().paragraphs().to_vec();

    let snap0 = store.snapshot();
    let inc0 = layout_document_incremental(&snap0, &measurer, None, &opts, &mut cache, None)
        .expect("cold en0");
    let full0 = layout_document_full(&snap0, &measurer, None, &opts).expect("full0");
    assert_d12_exact_equivalence("mid_sec_endnotes_cold", &inc0, &full0, &[]);

    // Edit page 2 within the same single section -> prefix pages 0 & 1 skip cleanly.
    let chg = store
        .transact_story(
            StoryScope::Body,
            [TreeDocOp::InsertText {
                paragraph_id: paras[5],
                offset: 0,
                text: "Edited ".to_owned(),
            }],
            TransactionOptions::interactive(),
        )
        .expect("edit page 2");
    let snap1 = store.snapshot();
    let inc1 = layout_document_incremental(&snap1, &measurer, None, &opts, &mut cache, Some(&chg))
        .expect("warm en1");
    let full1 = layout_document_full(&snap1, &measurer, None, &opts).expect("full1");
    assert_d12_exact_equivalence("mid_sec_endnotes_warm", &inc1, &full1, &[]);
    assert!(
        Arc::ptr_eq(&inc0.pages[0], &inc1.pages[0]),
        "prefix page 0 not reused: stats={:?}",
        cache.last_stats()
    );
    assert!(
        Arc::ptr_eq(&inc0.pages[1], &inc1.pages[1]),
        "prefix page 1 not reused: stats={:?}",
        cache.last_stats()
    );
    assert_eq!(inc1.pages[2].endnotes.len(), 3);
}

#[test]
fn page_break_before_prefix_resume_preserves_settlement_and_notes() {
    let hdr_xml = format!(
        r#"<w:hdr xmlns:w="{WML_NS}"><w:p><w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText xml:space="preserve"> STYLEREF "Heading1" </w:instrText></w:r><w:r><w:fldChar w:fldCharType="separate"/></w:r><w:r><w:t>x</w:t></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r></w:p></w:hdr>"#
    );
    let footnotes_xml = format!(
        r#"<w:footnotes xmlns:w="{WML_NS}">
            <w:footnote w:type="separator" w:id="-1"><w:p><w:r><w:separator/></w:r></w:p></w:footnote>
            <w:footnote w:type="continuationSeparator" w:id="0"><w:p><w:r><w:continuationSeparator/></w:r></w:p></w:footnote>
            <w:footnote w:id="1"><w:p><w:r><w:t>Intro note.</w:t></w:r></w:p></w:footnote>
        </w:footnotes>"#
    );
    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}">
            <w:body>
                <w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:bookmarkStart w:id="0" w:name="IntroBm"/><w:r><w:t>Chapter One</w:t></w:r><w:bookmarkEnd w:id="0"/><w:r><w:footnoteReference w:id="1"/></w:r></w:p>
                <w:p><w:pPr><w:pageBreakBefore/><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:t>Chapter Two</w:t></w:r></w:p>
                <w:p><w:r><w:t>See page </w:t></w:r><w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText xml:space="preserve"> PAGEREF IntroBm </w:instrText></w:r><w:r><w:fldChar w:fldCharType="separate"/></w:r><w:r><w:t>?</w:t></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r><w:r><w:t>.</w:t></w:r></w:p>
                <w:p><w:r><w:t>Editable body on page one.</w:t></w:r></w:p>
                <w:sectPr><w:headerReference w:type="default" r:id="rIdHdr" xmlns:r="{R_NS}"/><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
            </w:body>
        </w:document>"#
    );
    let settings_xml = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let pkg = build_pkg_with_extras(
        &doc_xml,
        &base_styles_xml(),
        &settings_xml,
        &[
            ExtraXmlPart {
                path: "word/header1.xml",
                rel_id: Some("rIdHdr"),
                rel_type: Some(REL_TYPE_HEADER),
                target: Some("header1.xml"),
                content_type: CONTENT_TYPE_HEADER,
                bytes: hdr_xml.into_bytes(),
            },
            ExtraXmlPart {
                path: "word/footnotes.xml",
                rel_id: Some("rIdFn"),
                rel_type: Some(REL_TYPE_FOOTNOTES),
                target: Some("footnotes.xml"),
                content_type: CONTENT_TYPE_FOOTNOTES,
                bytes: footnotes_xml.into_bytes(),
            },
        ],
    );
    let mut store = TreePackageStore::new(pkg);
    let measurer = bundled_measurer();
    let opts = LayoutOptions::default();
    let mut cache = IncrementalLayoutCache::new();
    let paras = store.body().index().paragraphs().to_vec();

    let snap0 = store.snapshot();
    let inc0 = layout_document_incremental(&snap0, &measurer, None, &opts, &mut cache, None)
        .expect("cold pbb0");
    let full0 = layout_document_full(&snap0, &measurer, None, &opts).expect("full0");
    assert_d12_exact_equivalence("pbb_cold", &inc0, &full0, &[]);

    // Edit trailing paragraph on page 1 (after Chapter Two pageBreakBefore) -> resumes at page 1.
    let chg = store
        .transact_story(
            StoryScope::Body,
            [TreeDocOp::InsertText {
                paragraph_id: paras[3],
                offset: 0,
                text: "Modified ".to_owned(),
            }],
            TransactionOptions::interactive(),
        )
        .expect("edit after pbb");
    let snap1 = store.snapshot();
    let inc1 = layout_document_incremental(&snap1, &measurer, None, &opts, &mut cache, Some(&chg))
        .expect("warm pbb1");
    let full1 = layout_document_full(&snap1, &measurer, None, &opts).expect("full1");
    assert_d12_exact_equivalence("pbb_warm_resume", &inc1, &full1, &[]);
    assert!(
        Arc::ptr_eq(&inc0.pages[0], &inc1.pages[0]),
        "prefix page 0 before pageBreakBefore not reused: stats={:?} inc0_pages={} inc1_pages={} toc0={:?} toc1={:?}",
        cache.last_stats(),
        inc0.pages.len(),
        inc1.pages.len(),
        inc0.toc_entries,
        inc1.toc_entries,
    );
    assert!(inc1.bookmarks.contains_key("IntroBm"));
    assert_eq!(inc1.toc_entries.len(), 2);
}

#[test]
fn selection_rects_split_paragraph_across_pages_excludes_hf_furniture() {
    let hdr_xml = format!(
        r#"<w:hdr xmlns:w="{WML_NS}"><w:p><w:r><w:t>Running Header</w:t></w:r></w:p></w:hdr>"#
    );
    let long_sentence = "Split paragraph word sequence flowing continuously past a column or page boundary without losing any fragment. ".repeat(14);
    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}">
            <w:body>
                <w:p><w:r><w:t>Lead paragraph before split.</w:t></w:r></w:p>
                <w:p><w:r><w:t>{long_sentence}</w:t></w:r></w:p>
                <w:p><w:r><w:t>Tail paragraph after split.</w:t></w:r></w:p>
                <w:sectPr><w:headerReference w:type="default" r:id="rIdHdr" xmlns:r="{R_NS}"/><w:pgSz w:w="12240" w:h="4600"/><w:pgMar w:top="1080" w:right="1440" w:bottom="720" w:left="1440"/></w:sectPr>
            </w:body>
        </w:document>"#
    );
    let settings_xml = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let pkg = build_pkg_with_extras(
        &doc_xml,
        &base_styles_xml(),
        &settings_xml,
        &[ExtraXmlPart {
            path: "word/header1.xml",
            rel_id: Some("rIdHdr"),
            rel_type: Some(REL_TYPE_HEADER),
            target: Some("header1.xml"),
            content_type: CONTENT_TYPE_HEADER,
            bytes: hdr_xml.into_bytes(),
        }],
    );
    let measurer = bundled_measurer();
    let layout = layout_document_full(&pkg, &measurer, None, &LayoutOptions::default())
        .expect("split para layout");
    assert!(layout.pages.len() >= 2);
    let main_part = pkg.main_part_id().clone();
    let p0 = page_all_body_paragraphs(&layout.pages[0])[0];
    let p_tail = *page_all_body_paragraphs(layout.pages.last().expect("last page"))
        .last()
        .expect("tail para");

    let rects = selection_rects(
        &layout,
        &CaretPosition {
            part_id: main_part.clone(),
            paragraph_id: p0.paragraph_id,
            utf16_offset: 3,
        },
        &CaretPosition {
            part_id: main_part.clone(),
            paragraph_id: p_tail.paragraph_id,
            utf16_offset: 6,
        },
    );
    assert!(rects.iter().any(|r| r.page_index == 0));
    assert!(rects.iter().any(|r| r.page_index == 1));
    let hdr_rect_p0 = layout.pages[0].headers[0].rect;
    for r in &rects {
        if r.page_index == 0 {
            assert!(
                r.rect.y0 >= hdr_rect_p0.y1 - 0.1,
                "body selection must never include header furniture: {:?} vs {:?}",
                r.rect,
                hdr_rect_p0
            );
        }
    }

    // Reverse selection must yield identical rects cleanly, even across a split paragraph.
    let rects_rev = selection_rects(
        &layout,
        &CaretPosition {
            part_id: main_part.clone(),
            paragraph_id: p_tail.paragraph_id,
            utf16_offset: 6,
        },
        &CaretPosition {
            part_id: main_part.clone(),
            paragraph_id: p0.paragraph_id,
            utf16_offset: 3,
        },
    );
    assert_eq!(rects, rects_rev);

    // Cross-zone query (Body -> Header) must cleanly return empty rather than corrupting indices.
    let BlockBox::Paragraph(hdr_p) = &layout.pages[0].headers[0].blocks[0] else {
        panic!("expected header para");
    };
    let cross = selection_rects(
        &layout,
        &CaretPosition {
            part_id: main_part,
            paragraph_id: p0.paragraph_id,
            utf16_offset: 0,
        },
        &CaretPosition {
            part_id: hdr_p.part_id.clone(),
            paragraph_id: hdr_p.paragraph_id,
            utf16_offset: 4,
        },
    );
    assert!(cross.is_empty());
}

#[test]
fn important_regressions_keep_next_styleref_next_column_and_noop_change() {
    // 1. keepNext re-evaluation when next_para wraps from 1 line -> 3 lines (Important #1),
    //    plus empty styled paragraph reuse without skewing STYLEREF (Important #2).
    let hdr_xml = format!(
        r#"<w:hdr xmlns:w="{WML_NS}"><w:p><w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText xml:space="preserve"> STYLEREF "Heading1" </w:instrText></w:r><w:r><w:fldChar w:fldCharType="separate"/></w:r><w:r><w:t>x</w:t></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r></w:p></w:hdr>"#
    );
    let mut doc_body = String::from(
        r#"<w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:t>Real Heading</w:t></w:r></w:p>
           <w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr></w:p>"#,
    );
    for i in 0..8 {
        doc_body.push_str(&format!("<w:p><w:r><w:t>Spacer {i}.</w:t></w:r></w:p>"));
    }
    doc_body.push_str(
        r#"<w:p><w:pPr><w:keepNext/></w:pPr><w:r><w:t>KeepWithNext anchor.</w:t></w:r></w:p>
           <w:p><w:r><w:t>Short next.</w:t></w:r></w:p>"#,
    );
    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>{doc_body}<w:sectPr><w:headerReference w:type="default" r:id="rIdHdr" xmlns:r="{R_NS}"/><w:pgSz w:w="12240" w:h="5200"/><w:pgMar w:top="720" w:right="1440" w:bottom="720" w:left="1440"/></w:sectPr></w:body></w:document>"#
    );
    let settings_xml = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let pkg = build_pkg_with_extras(
        &doc_xml,
        &base_styles_xml(),
        &settings_xml,
        &[ExtraXmlPart {
            path: "word/header1.xml",
            rel_id: Some("rIdHdr"),
            rel_type: Some(REL_TYPE_HEADER),
            target: Some("header1.xml"),
            content_type: CONTENT_TYPE_HEADER,
            bytes: hdr_xml.into_bytes(),
        }],
    );
    let mut store = TreePackageStore::new(pkg);
    let measurer = bundled_measurer();
    let opts = LayoutOptions::default();
    let mut cache = IncrementalLayoutCache::new();
    let paras = store.body().index().paragraphs().to_vec();

    let snap0 = store.snapshot();
    let inc0 = layout_document_incremental(&snap0, &measurer, None, &opts, &mut cache, None)
        .expect("cold inc0");
    let full0 = layout_document_full(&snap0, &measurer, None, &opts).expect("full0");
    assert_d12_exact_equivalence("imp12_cold", &inc0, &full0, &[]);

    // Expand next_para from 1 line to 3 lines while reusing earlier empty Heading1 paragraph.
    let next_p = *paras.last().expect("next_para");
    let chg1 = store
        .transact_story(
            StoryScope::Body,
            [TreeDocOp::InsertText {
                paragraph_id: next_p,
                offset: 0,
                text: "Wrapping text added to next_para so widow control requires multiple lines on the same page and pushes the keepNext pair to the following page. "
                    .repeat(2),
            }],
            TransactionOptions::interactive(),
        )
        .expect("wrap next_para");
    let snap1 = store.snapshot();
    let inc1 = layout_document_incremental(&snap1, &measurer, None, &opts, &mut cache, Some(&chg1))
        .expect("warm inc1");
    let full1 = layout_document_full(&snap1, &measurer, None, &opts).expect("full1");
    assert_d12_exact_equivalence("imp12_wrap_reuse", &inc1, &full1, &[]);

    // Second local edit reuses cached empty Heading1 delta without skewing STYLEREF, and tests ModelChange no-op (Important #4).
    let chg2 = store
        .transact_story(
            StoryScope::Body,
            [TreeDocOp::InsertText {
                paragraph_id: next_p,
                offset: 0,
                text: "Again ".to_owned(),
            }],
            TransactionOptions::interactive(),
        )
        .expect("second wrap edit");
    let snap2 = store.snapshot();
    let inc2 = layout_document_incremental(&snap2, &measurer, None, &opts, &mut cache, Some(&chg2))
        .expect("warm inc2");
    let full2 = layout_document_full(&snap2, &measurer, None, &opts).expect("full2");
    assert_d12_exact_equivalence("imp12_reuse_empty_heading", &inc2, &full2, &[]);
    assert!(
        cache
            .last_stats()
            .expect("stats")
            .reused_body_blocks_on_dirty_pages
            >= 1
    );

    let empty_tx = store
        .transact_story(StoryScope::Body, [], TransactionOptions::interactive())
        .expect("empty tx");
    let snap_noop = store.snapshot();
    let inc_noop = layout_document_incremental(
        &snap_noop,
        &measurer,
        None,
        &opts,
        &mut cache,
        Some(&empty_tx),
    )
    .expect("noop fast path");
    assert_eq!(inc_noop.layout_hash(), inc2.layout_hash());
    assert_eq!(cache.last_stats().expect("stats").passes_executed, 0);
}

#[test]
fn next_column_section_prefix_resume_preserves_column_attribution() {
    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}">
            <w:body>
                <w:p><w:r><w:t>Page zero before NextColumn.</w:t></w:r></w:p>
                <w:p><w:r><w:br w:type="page"/></w:r></w:p>
                <w:p><w:pPr><w:sectPr><w:type w:val="nextColumn"/><w:cols w:num="2"/><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr></w:pPr><w:r><w:t>Column zero section end.</w:t></w:r></w:p>
                <w:p><w:r><w:t>Column one new section item.</w:t></w:r></w:p>
                <w:sectPr><w:type w:val="nextColumn"/><w:cols w:num="2"/><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
            </w:body>
        </w:document>"#
    );
    let settings_xml = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let pkg = build_pkg_with_extras(&doc_xml, &base_styles_xml(), &settings_xml, &[]);
    let mut store = TreePackageStore::new(pkg);
    let measurer = bundled_measurer();
    let opts = LayoutOptions::default();
    let mut cache = IncrementalLayoutCache::new();
    let paras = store.body().index().paragraphs().to_vec();

    let snap0 = store.snapshot();
    let inc0 = layout_document_incremental(&snap0, &measurer, None, &opts, &mut cache, None)
        .expect("cold nextcol0");
    let full0 = layout_document_full(&snap0, &measurer, None, &opts).expect("full0");
    assert_d12_exact_equivalence("nextcol_cold", &inc0, &full0, &[]);

    // Edit in column one of page 1 -> prefix resumes at page 1 in section 0 with active_band_section_index = 0.
    let chg = store
        .transact_story(
            StoryScope::Body,
            [TreeDocOp::InsertText {
                paragraph_id: paras[3],
                offset: 0,
                text: "Edited ".to_owned(),
            }],
            TransactionOptions::interactive(),
        )
        .expect("edit col 1 nextColumn");
    let snap1 = store.snapshot();
    let inc1 = layout_document_incremental(&snap1, &measurer, None, &opts, &mut cache, Some(&chg))
        .expect("warm nextcol1");
    let full1 = layout_document_full(&snap1, &measurer, None, &opts).expect("full1");
    assert_d12_exact_equivalence("nextcol_warm", &inc1, &full1, &[]);
    assert!(
        Arc::ptr_eq(&inc0.pages[0], &inc1.pages[0]),
        "prefix page 0 before NextColumn page not reused: stats={:?}",
        cache.last_stats()
    );
}

fn promote_to_heading1_ops(ids: &[NodeId]) -> Vec<TreeDocOp> {
    ids.iter()
        .map(|&paragraph_id| TreeDocOp::SetParagraphProperties {
            paragraph_id,
            properties: vec![OoxmlProperty::val("pStyle", "Heading1")],
            suppress_line_numbers: None,
            suppress_auto_hyphens: None,
        })
        .collect()
}

#[test]
fn pass1_dynamic_field_expansion_clears_stale_prefix_footnote_reserve() {
    let mut body = String::new();
    body.push_str(
        r#"<w:p>
            <w:r><w:fldChar w:fldCharType="begin"/></w:r>
            <w:r><w:instrText xml:space="preserve"> TOC \o "1-3" \h \z \u </w:instrText></w:r>
            <w:r><w:fldChar w:fldCharType="separate"/></w:r>
            <w:r><w:fldChar w:fldCharType="end"/></w:r>
        </w:p>"#,
    );
    for i in 0..4 {
        body.push_str(&format!(
            "<w:p><w:r><w:t>Prefix body line {i} above footnote.</w:t></w:r></w:p>"
        ));
    }
    body.push_str(
        r#"<w:p><w:r><w:t>Cited line pushed off on pass 1.</w:t><w:footnoteReference w:id="1"/></w:r></w:p>
           <w:p><w:r><w:br w:type="page"/></w:r></w:p>
           <w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:t>Initial Heading</w:t></w:r></w:p>
           <w:p><w:r><w:t>Candidate Section 1</w:t></w:r></w:p>
           <w:p><w:r><w:t>Candidate Section 2</w:t></w:r></w:p>
           <w:p><w:r><w:t>Candidate Section 3</w:t></w:r></w:p>
           <w:p><w:r><w:t>Candidate Section 4</w:t></w:r></w:p>
           <w:p><w:r><w:t>Candidate Section 5</w:t></w:r></w:p>"#,
    );
    // 230pt height with 36pt top/bottom margins = 158pt body area.
    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>{body}<w:sectPr><w:pgSz w:w="12240" w:h="4600"/><w:pgMar w:top="720" w:right="1440" w:bottom="720" w:left="1440"/></w:sectPr></w:body></w:document>"#
    );
    let footnotes_xml = format!(
        r#"<w:footnotes xmlns:w="{WML_NS}">
            <w:footnote w:type="separator" w:id="-1"><w:p><w:r><w:separator/></w:r></w:p></w:footnote>
            <w:footnote w:type="continuationSeparator" w:id="0"><w:p><w:r><w:continuationSeparator/></w:r></w:p></w:footnote>
            <w:footnote w:id="1"><w:p><w:r><w:t>Tall footnote body text that reserves substantial vertical space at page zero bottom across multiple lines.</w:t></w:r></w:p></w:footnote>
        </w:footnotes>"#
    );
    let settings_xml = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let pkg = build_pkg_with_extras(
        &doc_xml,
        &base_styles_xml(),
        &settings_xml,
        &[ExtraXmlPart {
            path: "word/footnotes.xml",
            rel_id: Some("rIdFn"),
            rel_type: Some(REL_TYPE_FOOTNOTES),
            target: Some("footnotes.xml"),
            content_type: CONTENT_TYPE_FOOTNOTES,
            bytes: footnotes_xml.into_bytes(),
        }],
    );
    let mut store = TreePackageStore::new(pkg);
    let measurer = bundled_measurer();
    let opts = LayoutOptions::default();
    let mut cache = IncrementalLayoutCache::new();

    let snap0 = store.snapshot();
    let inc0 = layout_document_incremental(&snap0, &measurer, None, &opts, &mut cache, None)
        .expect("cold inc0");
    let full0 = layout_document_full(&snap0, &measurer, None, &opts).expect("full0");
    assert_d12_exact_equivalence("scenario_a_cold", &inc0, &full0, &[]);
    assert!(!inc0.pages[0].footnotes.is_empty());

    // Add Heading1 paragraphs on trailing page so TOC on page 0 expands during Pass 1+
    // and pushes the footnote citation off page 0 onto page 1 without touching page 0 static AST.
    let paras = store.body().index().paragraphs().to_vec();
    let tail_start = paras.len() - 5;
    let ops = promote_to_heading1_ops(&paras[tail_start..]);
    let chg1 = store
        .transact_story(StoryScope::Body, ops, TransactionOptions::interactive())
        .expect("promote headings for TOC expansion");
    let snap1 = store.snapshot();
    let inc1 = layout_document_incremental(&snap1, &measurer, None, &opts, &mut cache, Some(&chg1))
        .expect("warm inc1");
    let full1 = layout_document_full(&snap1, &measurer, None, &opts).expect("full1");
    assert_d12_exact_equivalence("scenario_a_expanded", &inc1, &full1, &[]);
    assert!(inc1.pages[0].footnotes.is_empty());
    assert!(!inc1.pages[1].footnotes.is_empty());
    assert!(cache.last_stats().expect("stats").passes_executed >= 2);

    let chg2 = store.undo().expect("undo TOC headings");
    let snap2 = store.snapshot();
    let inc2 = layout_document_incremental(&snap2, &measurer, None, &opts, &mut cache, Some(&chg2))
        .expect("warm inc2 undo");
    let full2 = layout_document_full(&snap2, &measurer, None, &opts).expect("full2");
    assert_d12_exact_equivalence("scenario_a_undo", &inc2, &full2, &[]);
    assert!(!inc2.pages[0].footnotes.is_empty());
}

#[test]
fn invalidated_trailing_splice_does_not_leak_footnote_reserve_into_pass1() {
    let hdr_xml = format!(
        r#"<w:hdr xmlns:w="{WML_NS}"><w:p><w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText xml:space="preserve"> STYLEREF "Heading1" </w:instrText></w:r><w:r><w:fldChar w:fldCharType="separate"/></w:r><w:r><w:t>x</w:t></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r></w:p></w:hdr>"#
    );
    let mut body = String::from(
        r#"<w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:t>Short H1</w:t></w:r></w:p>
           <w:p><w:r><w:t>Page zero filler text.</w:t></w:r></w:p>
           <w:p><w:r><w:br w:type="page"/></w:r></w:p>"#,
    );
    for i in 0..6 {
        body.push_str(&format!(
            "<w:p><w:r><w:t>Trailing page filler {i}.</w:t></w:r></w:p>"
        ));
    }
    body.push_str(
        r#"<w:p><w:r><w:t>Trailing cited line.</w:t><w:footnoteReference w:id="1"/></w:r></w:p>
           <w:p><w:r><w:t>After trailing ref.</w:t></w:r></w:p>"#,
    );
    // 250pt height with 36pt top/bottom margins = 178pt; taller STYLEREF header squeezes trailing page on Pass 1.
    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:r="{R_NS}"><w:body>{body}<w:sectPr><w:headerReference w:type="default" r:id="rIdHdr"/><w:pgSz w:w="12240" w:h="5000"/><w:pgMar w:top="720" w:right="1440" w:bottom="720" w:left="1440" w:header="360"/></w:sectPr></w:body></w:document>"#
    );
    let footnotes_xml = format!(
        r#"<w:footnotes xmlns:w="{WML_NS}">
            <w:footnote w:type="separator" w:id="-1"><w:p><w:r><w:separator/></w:r></w:p></w:footnote>
            <w:footnote w:type="continuationSeparator" w:id="0"><w:p><w:r><w:continuationSeparator/></w:r></w:p></w:footnote>
            <w:footnote w:id="1"><w:p><w:r><w:t>Footnote body text reserving space on the trailing spliced page before header growth.</w:t></w:r></w:p></w:footnote>
        </w:footnotes>"#
    );
    let settings_xml = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let pkg = build_pkg_with_extras(
        &doc_xml,
        &base_styles_xml(),
        &settings_xml,
        &[
            ExtraXmlPart {
                path: "word/header1.xml",
                rel_id: Some("rIdHdr"),
                rel_type: Some(REL_TYPE_HEADER),
                target: Some("header1.xml"),
                content_type: CONTENT_TYPE_HEADER,
                bytes: hdr_xml.into_bytes(),
            },
            ExtraXmlPart {
                path: "word/footnotes.xml",
                rel_id: Some("rIdFn"),
                rel_type: Some(REL_TYPE_FOOTNOTES),
                target: Some("footnotes.xml"),
                content_type: CONTENT_TYPE_FOOTNOTES,
                bytes: footnotes_xml.into_bytes(),
            },
        ],
    );
    let mut store = TreePackageStore::new(pkg);
    let measurer = bundled_measurer();
    let opts = LayoutOptions::default();
    let mut cache = IncrementalLayoutCache::new();
    let paras = store.body().index().paragraphs().to_vec();

    let snap0 = store.snapshot();
    let inc0 = layout_document_incremental(&snap0, &measurer, None, &opts, &mut cache, None)
        .expect("cold inc0");
    let full0 = layout_document_full(&snap0, &measurer, None, &opts).expect("full0");
    assert_d12_exact_equivalence("scenario_b_cold", &inc0, &full0, &[]);
    assert!(!inc0.pages[1].footnotes.is_empty());

    // Edit Heading1 text on page 0 without crossing a page boundary so Pass 0 trailing-splices page 1,
    // then finalization invalidates the trailing splice via STYLEREF header growth and Pass 1 shifts fn 1 off page 1.
    let chg1 = store
        .transact_story(
            StoryScope::Body,
            [TreeDocOp::InsertText {
                paragraph_id: paras[0],
                offset: 8,
                text: " expanded across multiple header lines to grow effective top margin significantly on every page in the document".repeat(4),
            }],
            TransactionOptions::interactive(),
        )
        .expect("grow styleref heading");
    let snap1 = store.snapshot();
    let inc1 = layout_document_incremental(&snap1, &measurer, None, &opts, &mut cache, Some(&chg1))
        .expect("warm inc1");
    let full1 = layout_document_full(&snap1, &measurer, None, &opts).expect("full1");
    assert_d12_exact_equivalence("scenario_b_hdr_grown", &inc1, &full1, &[]);
    assert!(inc1.pages.len() >= 3);
    assert!(inc1.pages[1].footnotes.is_empty());
    assert!(!inc1.pages[2].footnotes.is_empty());

    let chg2 = store.undo().expect("undo styleref expansion");
    let snap2 = store.snapshot();
    let inc2 = layout_document_incremental(&snap2, &measurer, None, &opts, &mut cache, Some(&chg2))
        .expect("warm inc2 undo");
    let full2 = layout_document_full(&snap2, &measurer, None, &opts).expect("full2");
    assert_d12_exact_equivalence("scenario_b_undo", &inc2, &full2, &[]);
    assert!(!inc2.pages[1].footnotes.is_empty());
}

#[test]
fn shorter_remaining_footnote_shrinks_stale_reserve_on_pass1() {
    let mut body = String::new();
    body.push_str(
        r#"<w:p>
            <w:r><w:fldChar w:fldCharType="begin"/></w:r>
            <w:r><w:instrText xml:space="preserve"> TOC \o "1-3" \h \z \u </w:instrText></w:r>
            <w:r><w:fldChar w:fldCharType="separate"/></w:r>
            <w:r><w:fldChar w:fldCharType="end"/></w:r>
        </w:p>
        <w:p><w:r><w:t>First cited paragraph.</w:t><w:footnoteReference w:id="1"/></w:r></w:p>
        <w:p><w:r><w:t>Middle plain paragraph one.</w:t></w:r></w:p>
        <w:p><w:r><w:t>Multi-line plain paragraph two that must remain on page zero once the taller footnote reserve shrinks cleanly after Pass 1 shifts footnote two off page zero.</w:t></w:r></w:p>
        <w:p><w:r><w:t>Second cited paragraph with a tall multi-line body so it overflows onto page one once the table of contents grows on Pass 1. </w:t><w:t>Additional filler sentence pushing second citation across page break.</w:t><w:footnoteReference w:id="2"/></w:r></w:p>
        <w:p><w:r><w:br w:type="page"/></w:r></w:p>
        <w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:t>Initial Heading</w:t></w:r></w:p>
        <w:p><w:r><w:t>Candidate Chapter 1</w:t></w:r></w:p>
        <w:p><w:r><w:t>Candidate Chapter 2</w:t></w:r></w:p>
        <w:p><w:r><w:t>Candidate Chapter 3</w:t></w:r></w:p>"#,
    );
    // 290pt page height with 36pt top/bottom margins = 218pt body height:
    // Both fn 1 (short) and fn 2 (tall) fit on page 0 initially; promoting headings grows TOC on Pass 1,
    // pushing fn 2 to page 1 while leaving fn 1 + multi-line plain para on page 0.
    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>{body}<w:sectPr><w:pgSz w:w="12240" w:h="5800"/><w:pgMar w:top="720" w:right="1440" w:bottom="720" w:left="1440"/></w:sectPr></w:body></w:document>"#
    );
    let footnotes_xml = format!(
        r#"<w:footnotes xmlns:w="{WML_NS}">
            <w:footnote w:type="separator" w:id="-1"><w:p><w:r><w:separator/></w:r></w:p></w:footnote>
            <w:footnote w:type="continuationSeparator" w:id="0"><w:p><w:r><w:continuationSeparator/></w:r></w:p></w:footnote>
            <w:footnote w:id="1"><w:p><w:r><w:t>Short fn.</w:t></w:r></w:p></w:footnote>
            <w:footnote w:id="2"><w:p><w:r><w:t>Much taller second footnote spanning multiple wrapped lines so the combined reserve was substantially larger before footnote two moved off page zero.</w:t></w:r></w:p><w:p><w:r><w:t>Second paragraph of tall footnote two.</w:t></w:r></w:p></w:footnote>
        </w:footnotes>"#
    );
    let settings_xml = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let pkg = build_pkg_with_extras(
        &doc_xml,
        &base_styles_xml(),
        &settings_xml,
        &[ExtraXmlPart {
            path: "word/footnotes.xml",
            rel_id: Some("rIdFn"),
            rel_type: Some(REL_TYPE_FOOTNOTES),
            target: Some("footnotes.xml"),
            content_type: CONTENT_TYPE_FOOTNOTES,
            bytes: footnotes_xml.into_bytes(),
        }],
    );
    let mut store = TreePackageStore::new(pkg);
    let measurer = bundled_measurer();
    let opts = LayoutOptions::default();
    let mut cache = IncrementalLayoutCache::new();

    let snap0 = store.snapshot();
    let inc0 = layout_document_incremental(&snap0, &measurer, None, &opts, &mut cache, None)
        .expect("cold inc0");
    let full0 = layout_document_full(&snap0, &measurer, None, &opts).expect("full0");
    assert_d12_exact_equivalence("scenario_c_cold", &inc0, &full0, &[]);
    assert_eq!(inc0.pages[0].footnotes.len(), 3);

    let paras = store.body().index().paragraphs().to_vec();
    let tail_start = paras.len() - 3;
    let ops = promote_to_heading1_ops(&paras[tail_start..]);
    let chg1 = store
        .transact_story(StoryScope::Body, ops, TransactionOptions::interactive())
        .expect("grow TOC to push taller footnote off page 0");
    let snap1 = store.snapshot();
    let inc1 = layout_document_incremental(&snap1, &measurer, None, &opts, &mut cache, Some(&chg1))
        .expect("warm inc1");
    let full1 = layout_document_full(&snap1, &measurer, None, &opts).expect("full1");
    assert_d12_exact_equivalence("scenario_c_shrunk_reserve", &inc1, &full1, &[]);
    assert_eq!(inc1.pages[0].footnotes.len(), 1);
    assert_eq!(inc1.pages[1].footnotes.len(), 2);
    assert!(
        page_all_body_paragraphs(&inc1.pages[0])
            .iter()
            .any(|p| p.paragraph_id == paras[3]),
        "Multi-line plain paragraph two must remain on page 0 once taller footnote reserve shrinks"
    );

    let chg2 = store.undo().expect("undo chapters");
    let snap2 = store.snapshot();
    let inc2 = layout_document_incremental(&snap2, &measurer, None, &opts, &mut cache, Some(&chg2))
        .expect("warm inc2 undo");
    let full2 = layout_document_full(&snap2, &measurer, None, &opts).expect("full2");
    assert_d12_exact_equivalence("scenario_c_undo", &inc2, &full2, &[]);
    assert_eq!(inc2.pages[0].footnotes.len(), 3);
}

#[test]
fn non_spliced_pass1_field_shift_reconciles_footnote_reserves() {
    let settings_xml = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let measurer = bundled_measurer();
    let opts = LayoutOptions::default();

    // Part A: Cold Pass 0->1 TOC expansion clears page 0 footnote reserve when page count stays constant (2 pages) and no HF exists.
    let mut cold_body = String::from(
        r#"<w:p>
            <w:r><w:fldChar w:fldCharType="begin"/></w:r>
            <w:r><w:instrText xml:space="preserve"> TOC \o "1-3" \h \z \u </w:instrText></w:r>
            <w:r><w:fldChar w:fldCharType="separate"/></w:r>
            <w:r><w:fldChar w:fldCharType="end"/></w:r>
        </w:p>"#,
    );
    for i in 0..6 {
        cold_body.push_str(&format!(
            "<w:p><w:r><w:t>Body line {i} above footnote.</w:t></w:r></w:p>"
        ));
    }
    cold_body.push_str(
        r#"<w:p><w:r><w:t>Cited line shifted by Pass 1 TOC.</w:t><w:footnoteReference w:id="1"/></w:r></w:p>
           <w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:t>Heading One</w:t></w:r></w:p>
           <w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:t>Heading Two</w:t></w:r></w:p>
           <w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:t>Heading Three</w:t></w:r></w:p>"#,
    );
    let cold_doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>{cold_body}<w:sectPr><w:pgSz w:w="12240" w:h="5400"/><w:pgMar w:top="720" w:right="1440" w:bottom="720" w:left="1440"/></w:sectPr></w:body></w:document>"#
    );
    let fn_xml_a = format!(
        r#"<w:footnotes xmlns:w="{WML_NS}">
            <w:footnote w:type="separator" w:id="-1"><w:p><w:r><w:separator/></w:r></w:p></w:footnote>
            <w:footnote w:type="continuationSeparator" w:id="0"><w:p><w:r><w:continuationSeparator/></w:r></w:p></w:footnote>
            <w:footnote w:id="1"><w:p><w:r><w:t>Tall footnote body text that reserves bottom space on Pass 0 before TOC expansion shifts the citation onto page one.</w:t></w:r></w:p></w:footnote>
        </w:footnotes>"#
    );
    let cold_pkg = build_pkg_with_extras(
        &cold_doc_xml,
        &base_styles_xml(),
        &settings_xml,
        &[ExtraXmlPart {
            path: "word/footnotes.xml",
            rel_id: Some("rIdFn"),
            rel_type: Some(REL_TYPE_FOOTNOTES),
            target: Some("footnotes.xml"),
            content_type: CONTENT_TYPE_FOOTNOTES,
            bytes: fn_xml_a.into_bytes(),
        }],
    );
    let mut cold_cache = IncrementalLayoutCache::new();
    let cold_inc =
        layout_document_incremental(&cold_pkg, &measurer, None, &opts, &mut cold_cache, None)
            .expect("cold non-spliced inc");
    let cold_full = layout_document_full(&cold_pkg, &measurer, None, &opts).expect("cold full");
    assert_d12_exact_equivalence("non_spliced_cold_toc_shift", &cold_inc, &cold_full, &[]);
    assert_eq!(cold_inc.pages.len(), 2);
    assert!(cold_inc.pages[0].footnotes.is_empty());
    assert!(!cold_inc.pages[1].footnotes.is_empty());

    // Part B: Warm non-spliced edit on page 0 (`safe_fn_prefix == 0`, zero prefix/suffix splicing,
    // no HF, constant 2 pages): narrow body STYLEREF wraps on Pass 1 and pushes tall fn 2 to page 1
    // while keeping short fn 1 and multi-line plain para on page 0, plus full undo parity.
    let body_b = r#"
        <w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:t>Top</w:t></w:r></w:p>
        <w:p><w:pPr><w:ind w:left="3600" w:right="3600"/></w:pPr><w:r><w:t>Tag: </w:t></w:r><w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText xml:space="preserve"> STYLEREF "Heading1" </w:instrText></w:r><w:r><w:fldChar w:fldCharType="separate"/></w:r><w:r><w:t>x</w:t></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r></w:p>
        <w:p><w:r><w:t>First cited paragraph.</w:t><w:footnoteReference w:id="1"/></w:r></w:p>
        <w:p><w:r><w:t>Middle plain line.</w:t></w:r></w:p>
        <w:p><w:r><w:t>Multi-line plain paragraph that stays on page zero once Pass 1 shrinks stale reserve after fn 2 shifts off.</w:t></w:r></w:p>
        <w:p><w:r><w:t>Second cited paragraph spanning two lines so Pass 1 STYLEREF wrapping pushes it onto page one.</w:t><w:footnoteReference w:id="2"/></w:r></w:p>
        <w:p><w:r><w:t>Trailing flow paragraph overflowing cleanly to page one so total page count remains two across all passes.</w:t></w:r></w:p>
        <w:p><w:r><w:t>Extra trailing line on page one keeping page count stable at two pages.</w:t></w:r></w:p>
    "#;
    let doc_b = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>{body_b}<w:sectPr><w:pgSz w:w="12240" w:h="5640"/><w:pgMar w:top="720" w:right="1440" w:bottom="720" w:left="1440"/></w:sectPr></w:body></w:document>"#
    );
    let fn_xml_b = format!(
        r#"<w:footnotes xmlns:w="{WML_NS}">
            <w:footnote w:type="separator" w:id="-1"><w:p><w:r><w:separator/></w:r></w:p></w:footnote>
            <w:footnote w:type="continuationSeparator" w:id="0"><w:p><w:r><w:continuationSeparator/></w:r></w:p></w:footnote>
            <w:footnote w:id="1"><w:p><w:r><w:t>Short fn.</w:t></w:r></w:p></w:footnote>
            <w:footnote w:id="2"><w:p><w:r><w:t>Much taller second footnote spanning multiple wrapped lines so combined reserve drops substantially once fn 2 moves off page zero.</w:t></w:r></w:p><w:p><w:r><w:t>Second paragraph of tall footnote two.</w:t></w:r></w:p></w:footnote>
        </w:footnotes>"#
    );
    let pkg_b = build_pkg_with_extras(
        &doc_b,
        &base_styles_xml(),
        &settings_xml,
        &[ExtraXmlPart {
            path: "word/footnotes.xml",
            rel_id: Some("rIdFn"),
            rel_type: Some(REL_TYPE_FOOTNOTES),
            target: Some("footnotes.xml"),
            content_type: CONTENT_TYPE_FOOTNOTES,
            bytes: fn_xml_b.into_bytes(),
        }],
    );
    let mut store = TreePackageStore::new(pkg_b);
    let mut cache = IncrementalLayoutCache::new();
    let paras = store.body().index().paragraphs().to_vec();

    let snap0 = store.snapshot();
    let inc0 = layout_document_incremental(&snap0, &measurer, None, &opts, &mut cache, None)
        .expect("cold b0");
    let full0 = layout_document_full(&snap0, &measurer, None, &opts).expect("full b0");
    assert_d12_exact_equivalence("non_spliced_warm_b0", &inc0, &full0, &[]);
    assert_eq!(inc0.pages.len(), 2);
    assert_eq!(inc0.pages[0].footnotes.len(), 3);

    // Edit Heading1 on page 0 while keeping it 1 wide line so Pass 0 holds fn 1 + fn 2 on page 0
    // and Pass 1 expands the narrow body STYLEREF, forcing fn 2 off page 0 without any page splicing.
    let chg1 = store
        .transact_story(
            StoryScope::Body,
            [TreeDocOp::InsertText {
                paragraph_id: paras[0],
                offset: 3,
                text: " alpha beta gamma delta epsilon zeta".to_owned(),
            }],
            TransactionOptions::interactive(),
        )
        .expect("expand page 0 Heading1");
    let snap1 = store.snapshot();
    let inc1 = layout_document_incremental(&snap1, &measurer, None, &opts, &mut cache, Some(&chg1))
        .expect("warm b1");
    let full1 = layout_document_full(&snap1, &measurer, None, &opts).expect("full b1");
    assert_d12_exact_equivalence("non_spliced_warm_b1", &inc1, &full1, &[]);
    let stats1 = cache.last_stats().expect("stats");
    assert_eq!(stats1.prefix_pages_reused, 0);
    assert_eq!(stats1.suffix_pages_reused, 0);
    assert!(
        stats1.passes_executed >= 3,
        "expected Pass 0->1 field shift + Pass 2 reserve reflow, got {} passes",
        stats1.passes_executed
    );
    assert_eq!(inc1.pages.len(), 2);
    assert_eq!(inc1.pages[0].footnotes.len(), 1);
    assert_eq!(inc1.pages[1].footnotes.len(), 2);
    assert!(
        page_all_body_paragraphs(&inc1.pages[0])
            .iter()
            .any(|p| p.paragraph_id == paras[4]),
        "Multi-line plain paragraph must remain on page zero after non-spliced Pass 1 shrink"
    );

    let chg2 = store.undo().expect("undo page 0 Heading1 edit");
    let snap2 = store.snapshot();
    let inc2 = layout_document_incremental(&snap2, &measurer, None, &opts, &mut cache, Some(&chg2))
        .expect("warm b2 undo");
    let full2 = layout_document_full(&snap2, &measurer, None, &opts).expect("full b2");
    assert_d12_exact_equivalence("non_spliced_warm_b2_undo", &inc2, &full2, &[]);
    assert_eq!(inc2.pages.len(), 2);
    assert_eq!(inc2.pages[0].footnotes.len(), 3);
}

fn build_cyclic_and_dag_ref_test_pkg() -> OoxmlPackage {
    let mut dag_paras = String::new();
    for lvl in 0..=5 {
        let inner = if lvl == 5 {
            format!("<w:r><w:t>{}</w:t></w:r>", "BombLeaf".repeat(16))
        } else {
            let next = lvl + 1;
            format!(
                r#"<w:fldSimple w:instr="REF dag{next}"><w:r><w:t>c{lvl}</w:t></w:r></w:fldSimple><w:fldSimple w:instr="REF dag{next}"><w:r><w:t>c{lvl}</w:t></w:r></w:fldSimple><w:fldSimple w:instr="REF dag{next}"><w:r><w:t>c{lvl}</w:t></w:r></w:fldSimple>"#
            )
        };
        dag_paras.push_str(&format!(
            r#"<w:p><w:bookmarkStart w:id="{}" w:name="dag{lvl}"/>{inner}<w:bookmarkEnd w:id="{}"/></w:p>"#,
            100 + lvl,
            100 + lvl
        ));
    }
    let settings_xml = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}">
            <w:body>
                <w:p><w:r><w:t>Safe prefix paragraph.</w:t></w:r></w:p>
                <w:p>
                    <w:bookmarkStart w:id="1" w:name="bmA"/>
                    <w:fldSimple w:instr="REF bmB"><w:r><w:t>cachedA</w:t></w:r></w:fldSimple>
                    <w:bookmarkEnd w:id="1"/>
                </w:p>
                <w:p>
                    <w:bookmarkStart w:id="2" w:name="bmB"/>
                    <w:fldSimple w:instr="REF bmA"><w:r><w:t>cachedB</w:t></w:r></w:fldSimple>
                    <w:bookmarkEnd w:id="2"/>
                </w:p>
                <w:p>
                    <w:bookmarkStart w:id="3" w:name="bmB"/>
                    <w:r><w:t>CleanB</w:t></w:r>
                    <w:bookmarkEnd w:id="3"/>
                </w:p>
                <w:tbl>
                    <w:tblGrid><w:gridCol w:w="5000"/></w:tblGrid>
                    <w:tr><w:tc>
                        <w:p>
                            <w:bookmarkStart w:id="4" w:name="bmCell"/>
                            <w:fldSimple w:instr="REF bmA"><w:r><w:t>cachedCell</w:t></w:r></w:fldSimple>
                            <w:bookmarkEnd w:id="4"/>
                        </w:p>
                    </w:tc></w:tr>
                </w:tbl>
                <w:p>
                    <w:bookmarkStart w:id="5" w:name="bmConsumer"/>
                    <w:fldSimple w:instr="REF bmCell"><w:r><w:t>cachedCons</w:t></w:r></w:fldSimple>
                    <w:bookmarkEnd w:id="5"/>
                </w:p>
                {dag_paras}
                <w:p><w:fldSimple w:instr="REF dag0"><w:r><w:t>cachedDag</w:t></w:r></w:fldSimple></w:p>
                <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
            </w:body>
        </w:document>"#
    );
    build_pkg_with_extras(&doc_xml, &base_styles_xml(), &settings_xml, &[])
}

#[test]
fn d12_cyclic_ref_and_dag_bomb_match_full_when_breaking_and_restoring_cycle() {
    let pkg = build_cyclic_and_dag_ref_test_pkg();
    let measurer = bundled_measurer();
    let opts = LayoutOptions::default();
    let mut store = TreePackageStore::new(pkg);
    let mut cache = IncrementalLayoutCache::new();
    let paras = store.body().index().paragraphs().to_vec();

    // 1. Cold pass: cycle active (bmA <-> bmB, bmCell -> bmA, bmConsumer -> bmCell) + DAG bomb bounded.
    let snap0 = store.snapshot();
    let inc0 = layout_document_incremental(&snap0, &measurer, None, &opts, &mut cache, None)
        .expect("cold cyclic inc");
    let full0 = layout_document_full(&snap0, &measurer, None, &opts).expect("cold cyclic full");
    assert_d12_exact_equivalence("cyclic_dag_cold", &inc0, &full0, &[]);
    assert_eq!(inc0.bookmarks["bmA"].text, "cachedA");
    assert_eq!(inc0.bookmarks["bmCell"].text, "cachedCell");
    assert_eq!(inc0.bookmarks["bmConsumer"].text, "cachedCons");
    assert!(inc0.bookmarks["dag0"].text.len() <= rocx_layout::MAX_BOOKMARK_TEXT_BYTES);

    // 2. Edit plain prefix while cycle stays active.
    let chg_prefix = store
        .transact_story(
            StoryScope::Body,
            [TreeDocOp::InsertText {
                paragraph_id: paras[0],
                offset: 4,
                text: " updated".to_owned(),
            }],
            TransactionOptions::interactive(),
        )
        .expect("edit prefix");
    let snap_p = store.snapshot();
    let inc_p = layout_document_incremental(
        &snap_p,
        &measurer,
        None,
        &opts,
        &mut cache,
        Some(&chg_prefix),
    )
    .expect("prefix edit inc");
    let full_p = layout_document_full(&snap_p, &measurer, None, &opts).expect("prefix edit full");
    assert_d12_exact_equivalence("cyclic_dag_prefix_edit", &inc_p, &full_p, &[]);

    // 3. Delete cyclic bmB paragraph (paras[2]) to break the cycle across body + table cells.
    let chg_break = store
        .transact_story(
            StoryScope::Body,
            [TreeDocOp::DeleteBlock { block_id: paras[2] }],
            TransactionOptions::interactive(),
        )
        .expect("break cycle");
    let snap1 = store.snapshot();
    let inc1 =
        layout_document_incremental(&snap1, &measurer, None, &opts, &mut cache, Some(&chg_break))
            .expect("broken cycle inc");
    let full1 = layout_document_full(&snap1, &measurer, None, &opts).expect("broken cycle full");
    assert_d12_exact_equivalence("cyclic_dag_broken", &inc1, &full1, &[]);
    assert_eq!(inc1.bookmarks["bmA"].text, "CleanB");
    assert_eq!(inc1.bookmarks["bmCell"].text, "CleanB");
    assert_eq!(inc1.bookmarks["bmConsumer"].text, "CleanB");

    // 4. Undo re-creates the cycle; incremental cache must invalidate splices and match full layout.
    let chg_undo = store.undo().expect("undo restore cycle");
    let snap2 = store.snapshot();
    let inc2 =
        layout_document_incremental(&snap2, &measurer, None, &opts, &mut cache, Some(&chg_undo))
            .expect("restored cycle inc");
    let full2 = layout_document_full(&snap2, &measurer, None, &opts).expect("restored cycle full");
    assert_d12_exact_equivalence("cyclic_dag_restored_undo", &inc2, &full2, &[]);
    assert_eq!(inc2.bookmarks["bmA"].text, "cachedA");
    assert_eq!(inc2.bookmarks["bmCell"].text, "cachedCell");
    assert_eq!(inc2.bookmarks["bmConsumer"].text, "cachedCons");

    // 5. Redo breaks the cycle again cleanly.
    let chg_redo = store.redo().expect("redo break cycle");
    let snap3 = store.snapshot();
    let inc3 =
        layout_document_incremental(&snap3, &measurer, None, &opts, &mut cache, Some(&chg_redo))
            .expect("redo broken cycle inc");
    let full3 =
        layout_document_full(&snap3, &measurer, None, &opts).expect("redo broken cycle full");
    assert_d12_exact_equivalence("cyclic_dag_redo_broken", &inc3, &full3, &[]);
    assert_eq!(inc3.bookmarks["bmConsumer"].text, "CleanB");
}

#[test]
fn d12_drawingml_textbox_proofing_inline_and_floating_match_full_layout() {
    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:wp="{WP_NS}" xmlns:a="{A_NS}" xmlns:wps="{WPS_NS}">
            <w:body>
                <w:p>
                    <w:r><w:t xml:space="preserve">Lead </w:t></w:r>
                    <w:r><w:drawing><wp:inline>
                        <wp:extent cx="1828800" cy="914400"/>
                        <wp:docPr id="301" name="D12InlineTbx"/>
                        <a:graphic><a:graphicData uri="http://schemas.microsoft.com/office/word/2010/wordprocessingShape">
                            <wps:wsp>
                                <wps:cNvSpPr/>
                                <wps:spPr>
                                    <a:xfrm><a:off x="0" y="0"/><a:ext cx="1828800" cy="914400"/></a:xfrm>
                                    <a:prstGeom prst="rect"><a:avLst/></a:prstGeom>
                                </wps:spPr>
                                <wps:txbx><w:txbxContent>
                                    <w:p><w:r><w:t>Hllo inline</w:t></w:r></w:p>
                                </w:txbxContent></wps:txbx>
                                <wps:bodyPr lIns="91440" tIns="45720" rIns="91440" bIns="45720"/>
                            </wps:wsp>
                        </a:graphicData></a:graphic>
                    </wp:inline></w:drawing></w:r>
                    <w:r><w:drawing><wp:anchor behindDoc="0" allowOverlap="1" distT="0" distB="0" distL="0" distR="0">
                        <wp:positionH relativeFrom="margin"><wp:posOffset>2286000</wp:posOffset></wp:positionH>
                        <wp:positionV relativeFrom="margin"><wp:posOffset>914400</wp:posOffset></wp:positionV>
                        <wp:extent cx="1828800" cy="914400"/>
                        <wp:wrapNone/>
                        <wp:docPr id="302" name="D12FloatTbx"/>
                        <a:graphic><a:graphicData uri="http://schemas.microsoft.com/office/word/2010/wordprocessingShape">
                            <wps:wsp>
                                <wps:cNvSpPr/>
                                <wps:spPr>
                                    <a:xfrm><a:off x="0" y="0"/><a:ext cx="1828800" cy="914400"/></a:xfrm>
                                    <a:prstGeom prst="rect"><a:avLst/></a:prstGeom>
                                </wps:spPr>
                                <wps:txbx><w:txbxContent>
                                    <w:p><w:r><w:t>Hte anchor</w:t></w:r></w:p>
                                </w:txbxContent></wps:txbx>
                                <wps:bodyPr lIns="91440" tIns="45720" rIns="91440" bIns="45720"/>
                            </wps:wsp>
                        </a:graphicData></a:graphic>
                    </wp:anchor></w:drawing></w:r>
                </w:p>
                <w:p><w:pPr><w:pageBreakBefore/></w:pPr><w:r><w:t>Page one lead.</w:t></w:r></w:p>
                <w:p><w:r><w:t>Page one body text.</w:t></w:r></w:p>
                <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
            </w:body>
        </w:document>"#
    );
    let settings_xml = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let pkg = build_pkg_with_extras(&doc_xml, &base_styles_xml(), &settings_xml, &[]);
    let mut store = TreePackageStore::new(pkg);
    let measurer = bundled_measurer();
    let opts = LayoutOptions::default();
    let mut cache = IncrementalLayoutCache::new();
    let mut proof_inc = ProofEngine::new();
    let mut proof_full = ProofEngine::new();
    let top_paras = store.body().index().paragraphs().to_vec();
    assert_eq!(top_paras.len(), 5);

    // 1. Cold run: inline + floating textbox squiggles present and D12-identical.
    let snap0 = store.snapshot();
    let inc0 = layout_document_incremental(
        &snap0,
        &measurer,
        Some(&mut proof_inc),
        &opts,
        &mut cache,
        None,
    )
    .expect("cold inc");
    let full0 =
        layout_document_full(&snap0, &measurer, Some(&mut proof_full), &opts).expect("cold full");
    assert_d12_exact_equivalence("tbx_proof_cold", &inc0, &full0, &[]);

    let assert_page0_tbx_proof = |doc: &DocumentLayout| {
        let BlockBox::Paragraph(host) = &doc.pages[0].columns[0].blocks[0] else {
            panic!("expected host paragraph");
        };
        let inline_db = host.lines[0]
            .spacers
            .iter()
            .find_map(|sp| match &sp.kind {
                rocx_layout::InlineSpacerKind::InlineDrawing(Some(db)) => Some(db),
                _ => None,
            })
            .expect("inline drawing");
        let BlockBox::Paragraph(in_p) = &inline_db.textbox_blocks[0] else {
            panic!("inline tbx para");
        };
        assert!(!in_p.proof_spans.is_empty());
        assert!(!in_p.proof_squiggles.is_empty());
        let float_db = doc.pages[0].floating_anchors[0]
            .drawing
            .as_ref()
            .expect("floating drawing");
        let BlockBox::Paragraph(fl_p) = &float_db.textbox_blocks[0] else {
            panic!("float tbx para");
        };
        assert!(!fl_p.proof_spans.is_empty());
        assert!(!fl_p.proof_squiggles.is_empty());
    };
    assert_page0_tbx_proof(&inc0);

    // 2. Edit page 1 only -> page 0 prefix-spliced, preserving textbox proofing & D12 parity.
    let chg_p1 = store
        .transact_story(
            StoryScope::Body,
            [TreeDocOp::InsertText {
                paragraph_id: top_paras[4],
                offset: 0,
                text: "Edited ".to_owned(),
            }],
            TransactionOptions::interactive(),
        )
        .expect("edit page 1");
    let snap1 = store.snapshot();
    let inc1 = layout_document_incremental(
        &snap1,
        &measurer,
        Some(&mut proof_inc),
        &opts,
        &mut cache,
        Some(&chg_p1),
    )
    .expect("warm p1 inc");
    let full1 = layout_document_full(&snap1, &measurer, Some(&mut proof_full), &opts)
        .expect("warm p1 full");
    assert_d12_exact_equivalence("tbx_proof_prefix_splice", &inc1, &full1, &[]);
    assert!(
        Arc::ptr_eq(&inc0.pages[0], &inc1.pages[0]),
        "expected prefix splice reuse on page 0: stats={:?}",
        cache.last_stats()
    );
    assert_page0_tbx_proof(&inc1);

    // 3. Edit page 0 host paragraph -> rebuilds page 0 host & keeps textbox squiggles D12-identical.
    let chg_p0 = store
        .transact_story(
            StoryScope::Body,
            [TreeDocOp::InsertText {
                paragraph_id: top_paras[0],
                offset: 0,
                text: "Updated ".to_owned(),
            }],
            TransactionOptions::interactive(),
        )
        .expect("edit page 0");
    let snap2 = store.snapshot();
    let inc2 = layout_document_incremental(
        &snap2,
        &measurer,
        Some(&mut proof_inc),
        &opts,
        &mut cache,
        Some(&chg_p0),
    )
    .expect("warm p0 inc");
    let full2 = layout_document_full(&snap2, &measurer, Some(&mut proof_full), &opts)
        .expect("warm p0 full");
    assert_d12_exact_equivalence("tbx_proof_host_edit", &inc2, &full2, &[]);
    assert_page0_tbx_proof(&inc2);

    // 4. Undo restores exact initial layout & textbox squiggles.
    let chg_undo = store.undo().expect("undo");
    let snap3 = store.snapshot();
    let inc3 = layout_document_incremental(
        &snap3,
        &measurer,
        Some(&mut proof_inc),
        &opts,
        &mut cache,
        Some(&chg_undo),
    )
    .expect("undo inc");
    let full3 =
        layout_document_full(&snap3, &measurer, Some(&mut proof_full), &opts).expect("undo full");
    assert_d12_exact_equivalence("tbx_proof_undo", &inc3, &full3, &[]);
    assert_page0_tbx_proof(&inc3);
}

#[test]
fn m16_bundled_only_determinism_and_d12_parity_for_drop_caps_composer_opentype_and_font_vars() {
    use rocx_store::ROCX_EXT_NS;

    let settings_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
        <w:settings xmlns:w="{WML_NS}">
            <w:compat>
                <w:compatSetting w:name="rocxParagraphComposer" w:uri="{ROCX_EXT_NS}" w:val="multiLine"/>
            </w:compat>
        </w:settings>"#
    );
    let doc_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
        <w:document xmlns:w="{WML_NS}" xmlns:w14="{W14_NS}" xmlns:rocx="{ROCX_EXT_NS}">
            <w:body>
                <w:p>
                    <w:pPr><w:framePr w:dropCap="drop" w:lines="3" w:hSpace="120" w:wrap="around" w:vAnchor="text" w:hAnchor="text"/></w:pPr>
                    <w:r><w:rPr><w:rFonts w:ascii="Carlito" w:hAnsi="Carlito"/><w:sz w:val="24"/></w:rPr><w:t>D</w:t></w:r>
                </w:p>
                <w:p>
                    <w:r>
                        <w:rPr>
                            <w:rFonts w:ascii="Carlito" w:hAnsi="Carlito"/>
                            <w:sz w:val="22"/>
                            <w14:ligatures w14:val="standardContextual"/>
                            <w14:numForm w14:val="oldStyle"/>
                            <w14:numSpacing w14:val="tabular"/>
                            <w14:cntxtAlts w14:val="1"/>
                            <w14:stylisticSets><w14:styleSet w14:id="1" w14:val="1"/></w14:stylisticSets>
                            <rocx:fontVars>
                                <rocx:axis rocx:tag="wght" rocx:val="650"/>
                                <rocx:axis rocx:tag="wdth" rocx:val="95"/>
                            </rocx:fontVars>
                        </w:rPr>
                        <w:t>ropped capitals with ffi fl ligatures 0123456789 and multi-line paragraph composer balance across several carefully measured words in bundled-only mode.</w:t>
                    </w:r>
                </w:p>
                <w:p>
                    <w:pPr><w:framePr w:dropCap="margin" w:lines="2" w:hSpace="80" w:wrap="around" w:vAnchor="text" w:hAnchor="text"/></w:pPr>
                    <w:r><w:rPr><w:rFonts w:ascii="Caladea" w:hAnsi="Caladea"/><w:sz w:val="24"/></w:rPr><w:t>M</w:t></w:r>
                </w:p>
                <w:p>
                    <w:r><w:rPr><w:rFonts w:ascii="Caladea" w:hAnsi="Caladea"/><w:sz w:val="22"/></w:rPr><w:t>argin drop cap paragraph continues seamlessly alongside the outer margin box across multiple wrapped lines.</w:t></w:r>
                </w:p>
                <w:p>
                    <w:pPr><w:bidi/><w:jc w:val="right"/><w:framePr w:dropCap="drop" w:lines="2" w:hSpace="100" w:wrap="around" w:vAnchor="text" w:hAnchor="text"/></w:pPr>
                    <w:r><w:rPr><w:rFonts w:cs="Liberation Sans"/><w:sz w:val="24"/></w:rPr><w:t>ש</w:t></w:r>
                </w:p>
                <w:p>
                    <w:pPr><w:bidi/><w:jc w:val="right"/></w:pPr>
                    <w:r><w:rPr><w:rFonts w:cs="Liberation Sans"/><w:sz w:val="22"/></w:rPr><w:t>לום עולם עם אות פתיח גדולה מימין לשמאל ובדיקת עימוד מדויקת.</w:t></w:r>
                </w:p>
                <w:p>
                    <w:r><w:rPr><w:rFonts w:ascii="Carlito" w:hAnsi="Carlito"/></w:rPr><w:t>Normal closing paragraph on page 0.</w:t></w:r>
                </w:p>
                <w:p>
                    <w:pPr><w:pageBreakBefore/></w:pPr>
                    <w:r><w:rPr><w:rFonts w:ascii="Carlito" w:hAnsi="Carlito"/></w:rPr><w:t>Second page lead paragraph.</w:t></w:r>
                </w:p>
                <w:p>
                    <w:r><w:rPr><w:rFonts w:ascii="Carlito" w:hAnsi="Carlito"/></w:rPr><w:t>Second page body paragraph for prefix splice and incremental verification.</w:t></w:r>
                </w:p>
            </w:body>
        </w:document>"#
    );

    let pkg = build_pkg_with_extras(&doc_xml, &base_styles_xml(), &settings_xml, &[]);
    let mut store = TreePackageStore::new(pkg);
    let measurer_a = bundled_measurer();
    let measurer_b = bundled_measurer();
    let opts = LayoutOptions::default();

    // Repeated bundled-only full runs produce bit-for-bit identical layout_hash.
    let snap0 = store.snapshot();
    let full_a = layout_document_full(&snap0, &measurer_a, None, &opts).expect("full_a");
    let full_b = layout_document_full(&snap0, &measurer_b, None, &opts).expect("full_b");
    assert_eq!(full_a.layout_hash(), full_b.layout_hash());
    assert_eq!(full_a.total_pages(), 2);

    // Verify Drop Cap (Dropped, InMargin, RTL) and composer metadata survived cascade -> layout.
    let col0 = full_a.pages[0].columns[0].rect;
    let p0_paras = page_all_body_paragraphs(&full_a.pages[0]);
    assert!(p0_paras.len() >= 6);
    assert!(p0_paras[2].content_rect.x1 <= col0.x0 - 3.5);
    assert!((p0_paras[4].content_rect.x1 - col0.x1).abs() < 0.5);
    let compat = CompatibilityProfile::from_package(&snap0);
    assert_eq!(
        compat.paragraph_composer(),
        rocx_contracts::ParagraphComposerMode::MultiLine
    );

    // D12 cold run parity.
    let mut cache = IncrementalLayoutCache::new();
    let inc0 = layout_document_incremental(&snap0, &measurer_a, None, &opts, &mut cache, None)
        .expect("inc0");
    assert_d12_exact_equivalence("m16_cold", &inc0, &full_a, &[]);

    let paras = store.body().index().paragraphs().to_vec();
    assert_eq!(paras.len(), 9);

    // Edit page 1 paragraph -> page 0 prefix splice + exact D12 parity.
    let chg_p1 = store
        .transact_story(
            StoryScope::Body,
            [TreeDocOp::InsertText {
                paragraph_id: paras[8],
                offset: 0,
                text: "Prefix ".to_owned(),
            }],
            TransactionOptions::interactive(),
        )
        .expect("edit page 1");
    let snap1 = store.snapshot();
    let inc1 =
        layout_document_incremental(&snap1, &measurer_a, None, &opts, &mut cache, Some(&chg_p1))
            .expect("inc1");
    let full1 = layout_document_full(&snap1, &measurer_a, None, &opts).expect("full1");
    assert_d12_exact_equivalence("m16_p1_edit", &inc1, &full1, &[]);
    assert!(
        Arc::ptr_eq(&inc0.pages[0], &inc1.pages[0]),
        "expected page 0 prefix reuse: stats={:?}",
        cache.last_stats()
    );

    // Edit drop-cap host body paragraph (para 1) with OpenType & fontVars -> exact D12 parity.
    let chg_dc = store
        .transact_story(
            StoryScope::Body,
            [TreeDocOp::InsertText {
                paragraph_id: paras[1],
                offset: 7,
                text: "expanded ".to_owned(),
            }],
            TransactionOptions::interactive(),
        )
        .expect("edit drop cap body");
    let snap2 = store.snapshot();
    let inc2 =
        layout_document_incremental(&snap2, &measurer_a, None, &opts, &mut cache, Some(&chg_dc))
            .expect("inc2");
    let full2 = layout_document_full(&snap2, &measurer_a, None, &opts).expect("full2");
    assert_d12_exact_equivalence("m16_dropcap_body_edit", &inc2, &full2, &[]);

    // Edit RTL drop-cap body paragraph (para 5) -> exact D12 parity.
    let chg_rtl = store
        .transact_story(
            StoryScope::Body,
            [TreeDocOp::InsertText {
                paragraph_id: paras[5],
                offset: 0,
                text: "עוד ".to_owned(),
            }],
            TransactionOptions::interactive(),
        )
        .expect("edit rtl drop cap body");
    let snap3 = store.snapshot();
    let inc3 =
        layout_document_incremental(&snap3, &measurer_a, None, &opts, &mut cache, Some(&chg_rtl))
            .expect("inc3");
    let full3 = layout_document_full(&snap3, &measurer_a, None, &opts).expect("full3");
    assert_d12_exact_equivalence("m16_rtl_dropcap_edit", &inc3, &full3, &[]);

    // Undo all 3 edits -> restores exact initial layout_hash & D12 parity.
    for step in 0..3 {
        let chg_u = store.undo().expect("undo");
        let snap_u = store.snapshot();
        let inc_u = layout_document_incremental(
            &snap_u,
            &measurer_a,
            None,
            &opts,
            &mut cache,
            Some(&chg_u),
        )
        .expect("inc undo");
        let full_u = layout_document_full(&snap_u, &measurer_a, None, &opts).expect("full undo");
        assert_d12_exact_equivalence(&format!("m16_undo_{step}"), &inc_u, &full_u, &[]);
    }
    assert_eq!(inc0.layout_hash(), full_a.layout_hash());
    let final_full = layout_document_full(&store.snapshot(), &measurer_a, None, &opts).unwrap();
    assert_eq!(final_full.layout_hash(), full_a.layout_hash());
}

fn find_el_in_elem(el: &rocx_store::OoxmlElement, id: NodeId) -> Option<&rocx_store::OoxmlElement> {
    if el.id == id {
        return Some(el);
    }
    for child in &el.children {
        if let Some(ce) = child.as_element()
            && let Some(found) = find_el_in_elem(ce, id)
        {
            return Some(found);
        }
    }
    None
}

fn collect_tc_first_paras(el: &rocx_store::OoxmlElement, out: &mut Vec<(NodeId, NodeId)>) {
    if el.is_wml("tc") {
        let p_id = el
            .children
            .iter()
            .filter_map(|n| n.as_element())
            .find(|c| c.is_wml("p"))
            .map(|c| c.id);
        if let Some(pid) = p_id {
            out.push((el.id, pid));
        }
        return;
    }
    for child in &el.children {
        if let Some(ce) = child.as_element() {
            collect_tc_first_paras(ce, out);
        }
    }
}

struct M17SeedIds {
    store: TreePackageStore,
    tbl_id: NodeId,
    c00_p: NodeId,
    p_rtl: NodeId,
    p_supp: NodeId,
    p_page2: NodeId,
}

fn seed_m17_d12_store() -> M17SeedIds {
    use rocx_contracts::{CitationStyle, LineNumberRestart, LineNumberingSpec};
    use rocx_store::{
        BibAuthor, BibSource, BibSourceType, CaptionPosition, CompiledIndexParagraph,
        IndexEntrySpec, LifecycleOp, MultilevelListSpec, TocEntry, embedded_default_normal_dotx,
        new_document_from_template,
    };

    let pkg = new_document_from_template(&embedded_default_normal_dotx(), None, true)
        .expect("template pkg");
    let mut store = TreePackageStore::new(pkg);

    let chapter_spec = MultilevelListSpec::preset("headingChapter").expect("headingChapter preset");
    store
        .apply_lifecycle_op(
            &LifecycleOp::DefineMultilevelList {
                spec: chapter_spec,
                apply_to_paragraphs: Vec::new(),
                initial_level: 0,
            },
            TransactionOptions::interactive(),
        )
        .expect("chapter numbering");

    let p0 = store.body().index().paragraphs()[0];
    store
        .transact_story(
            StoryScope::Body,
            [
                TreeDocOp::InsertText {
                    paragraph_id: p0,
                    offset: 0,
                    text: "Chapter Overview".to_owned(),
                },
                TreeDocOp::SetParagraphProperties {
                    paragraph_id: p0,
                    properties: vec![OoxmlProperty::val("pStyle", "Heading1")],
                    suppress_line_numbers: None,
                    suppress_auto_hyphens: None,
                },
                TreeDocOp::SplitParagraph {
                    paragraph_id: p0,
                    offset: 16,
                    tail_style_id: None,
                },
            ],
            TransactionOptions::interactive(),
        )
        .expect("p0 heading");

    let p_rtl = store.body().index().paragraphs()[1];
    store
        .transact_story(
            StoryScope::Body,
            [
                TreeDocOp::InsertText {
                    paragraph_id: p_rtl,
                    offset: 0,
                    text: "שלום עולם מספר שורה".to_owned(),
                },
                TreeDocOp::SetParagraphProperties {
                    paragraph_id: p_rtl,
                    properties: vec![
                        OoxmlProperty::flag("bidi"),
                        OoxmlProperty::val("jc", "right"),
                    ],
                    suppress_line_numbers: None,
                    suppress_auto_hyphens: None,
                },
                TreeDocOp::SplitParagraph {
                    paragraph_id: p_rtl,
                    offset: 19,
                    tail_style_id: None,
                },
            ],
            TransactionOptions::interactive(),
        )
        .expect("p_rtl");

    let p_supp = store.body().index().paragraphs()[2];
    store
        .transact_story(
            StoryScope::Body,
            [
                TreeDocOp::InsertText {
                    paragraph_id: p_supp,
                    offset: 0,
                    text: "Suppressed line numbers paragraph".to_owned(),
                },
                TreeDocOp::SetParagraphProperties {
                    paragraph_id: p_supp,
                    properties: Vec::new(),
                    suppress_line_numbers: Some(true),
                    suppress_auto_hyphens: None,
                },
                TreeDocOp::SetSectionLineNumbering {
                    anchor_paragraph_id: Some(p0),
                    spec: Some(LineNumberingSpec {
                        count_by: 1,
                        start: 1,
                        restart: LineNumberRestart::Continuous,
                        distance_twips: Some(360),
                    }),
                },
                TreeDocOp::InsertTable {
                    anchor_block_id: p_supp,
                    insert_after: true,
                    rows: 2,
                    cols: 2,
                    column_widths_twips: None,
                    style_id: None,
                },
            ],
            TransactionOptions::interactive(),
        )
        .expect("p_supp + line numbers + table");

    let tbl_id = store.body().index().tables()[0];
    let mut cells = Vec::new();
    let tbl_el = find_el_in_elem(&store.package().main_part().root, tbl_id).expect("table el");
    collect_tc_first_paras(tbl_el, &mut cells);
    let (c00_id, c00_p) = cells[0];
    let (c10_id, _) = cells[2];
    let _ = c00_id;

    store
        .transact_story(
            StoryScope::Body,
            [
                TreeDocOp::InsertText {
                    paragraph_id: c00_p,
                    offset: 0,
                    text: "10".to_owned(),
                },
                TreeDocOp::SetTableCellFormula {
                    cell_id: c10_id,
                    formula: "=SUM(ABOVE)".to_owned(),
                    number_format: Some("#,##0.00".to_owned()),
                },
                TreeDocOp::InsertCaption {
                    anchor_paragraph_id: p_supp,
                    label: "Figure".to_owned(),
                    text: "Architecture Diagram".to_owned(),
                    separator: ": ".to_owned(),
                    position: CaptionPosition::Below,
                    include_chapter_level: Some(1),
                    bookmark_name: Some("fig_arch".to_owned()),
                },
                TreeDocOp::InsertXeEntry {
                    paragraph_id: p_supp,
                    offset: 0,
                    spec: IndexEntrySpec {
                        main_entry: "Determinism".to_owned(),
                        sub_entry: Some("M17".to_owned()),
                        cross_ref: None,
                        range_bookmark: None,
                        bold: true,
                        italic: false,
                    },
                },
            ],
            TransactionOptions::interactive(),
        )
        .expect("table formula + caption + XE");

    let tail_p = *store.body().index().paragraphs().last().expect("tail p");
    let chg_split_tail = store
        .transact_story(
            StoryScope::Body,
            [TreeDocOp::SplitParagraph {
                paragraph_id: tail_p,
                offset: 0,
                tail_style_id: None,
            }],
            TransactionOptions::interactive(),
        )
        .expect("split tail for page 2");
    let p_page2_lead = chg_split_tail
        .created_nodes
        .iter()
        .copied()
        .find(|id| *id != tail_p)
        .expect("created page2 lead");
    let chg_split_p2 = store
        .transact_story(
            StoryScope::Body,
            [
                TreeDocOp::InsertText {
                    paragraph_id: p_page2_lead,
                    offset: 0,
                    text: "Second page lead paragraph.".to_owned(),
                },
                TreeDocOp::SetParagraphProperties {
                    paragraph_id: p_page2_lead,
                    properties: vec![OoxmlProperty::flag("pageBreakBefore")],
                    suppress_line_numbers: None,
                    suppress_auto_hyphens: None,
                },
                TreeDocOp::SplitParagraph {
                    paragraph_id: p_page2_lead,
                    offset: 27,
                    tail_style_id: None,
                },
            ],
            TransactionOptions::interactive(),
        )
        .expect("page 2 lead");
    let p_page2 = chg_split_p2
        .created_nodes
        .iter()
        .copied()
        .find(|id| *id != p_page2_lead)
        .expect("created page2 body");
    store
        .transact_story(
            StoryScope::Body,
            [TreeDocOp::InsertText {
                paragraph_id: p_page2,
                offset: 0,
                text: "Second page publishing body paragraph.".to_owned(),
            }],
            TransactionOptions::interactive(),
        )
        .expect("page 2 body");

    store
        .transact_story(
            StoryScope::Body,
            [
                TreeDocOp::InsertTableOfFigures {
                    insert_after_paragraph_id: Some(tail_p),
                    label: "Figure".to_owned(),
                    include_label_and_number: true,
                    entries: vec![TocEntry {
                        title: "Figure 1-1: Architecture Diagram".to_owned(),
                        page_number: "1".to_owned(),
                        bookmark: Some("fig_arch".to_owned()),
                        level: 1,
                    }],
                },
                TreeDocOp::InsertIndex {
                    insert_after_paragraph_id: Some(tail_p),
                    columns: 2,
                    heading_letter: true,
                    run_in: false,
                    entry_type: None,
                    separator: Some(", ".to_owned()),
                    paragraphs: vec![CompiledIndexParagraph {
                        text: "D".to_owned(),
                        style_id: "IndexHeading".to_owned(),
                        is_heading: true,
                    }],
                },
            ],
            TransactionOptions::interactive(),
        )
        .expect("TOF + INDEX");

    store
        .apply_lifecycle_op(
            &LifecycleOp::UpsertBibSource {
                source: BibSource {
                    tag: "Smith2024".to_owned(),
                    source_type: BibSourceType::Book,
                    title: "Deterministic Layout".to_owned(),
                    authors: vec![BibAuthor {
                        first: "Ada".to_owned(),
                        middle: String::new(),
                        last: "Smith".to_owned(),
                        corporate: None,
                    }],
                    year: "2024".to_owned(),
                    publisher: "Rocx Press".to_owned(),
                    city: String::new(),
                    journal_name: String::new(),
                    volume: String::new(),
                    issue: String::new(),
                    pages: String::new(),
                    url: String::new(),
                    doi: String::new(),
                    access_date: String::new(),
                },
            },
            TransactionOptions::interactive(),
        )
        .expect("upsert bib source");
    store
        .apply_lifecycle_op(
            &LifecycleOp::SetCitationStyle {
                style: CitationStyle::Apa,
            },
            TransactionOptions::interactive(),
        )
        .expect("set APA style");

    let cite_host_p = store.body().index().paragraphs()[2];
    store
        .transact_story(
            StoryScope::Body,
            [
                TreeDocOp::InsertCitation {
                    paragraph_id: cite_host_p,
                    offset: 10,
                    tag: "Smith2024".to_owned(),
                    pages: Some("42".to_owned()),
                    suppress_author: false,
                    suppress_year: false,
                    suppress_title: false,
                },
                TreeDocOp::InsertBibliography {
                    insert_after_paragraph_id: Some(tail_p),
                    title: "References".to_owned(),
                    entries: vec!["Smith, A. (2024). Deterministic Layout. Rocx Press.".to_owned()],
                },
            ],
            TransactionOptions::interactive(),
        )
        .expect("citation + bibliography");

    store
        .apply_lifecycle_op(
            &LifecycleOp::InsertSubDocument {
                insert_after_block_id: Some(tail_p),
                target_path: "chapter2.docx".to_owned(),
            },
            TransactionOptions::interactive(),
        )
        .expect("subDoc placeholder");

    M17SeedIds {
        store,
        tbl_id,
        c00_p,
        p_rtl,
        p_supp,
        p_page2,
    }
}

#[test]
fn m17_bundled_only_determinism_and_d12_parity_for_publishing_tables_lists_and_subdocs() {
    use rocx_contracts::CitationStyle;
    use rocx_store::{LifecycleOp, embedded_default_normal_dotx, new_document_from_template};

    let measurer_a = bundled_measurer();
    let measurer_b = bundled_measurer();
    let opts = LayoutOptions::default();

    // 1. Golden preservation when <w:lnNumType> is absent: empty line_numbers & identical hash.
    let baseline_pkg = new_document_from_template(&embedded_default_normal_dotx(), None, true)
        .expect("baseline pkg");
    let baseline_store = TreePackageStore::new(baseline_pkg);
    let baseline_snap = baseline_store.snapshot();
    let baseline_full =
        layout_document_full(&baseline_snap, &measurer_a, None, &opts).expect("baseline full");
    let mut baseline_cache = IncrementalLayoutCache::new();
    let baseline_inc = layout_document_incremental(
        &baseline_snap,
        &measurer_b,
        None,
        &opts,
        &mut baseline_cache,
        None,
    )
    .expect("baseline inc");
    assert!(
        baseline_full
            .pages
            .iter()
            .all(|p| p.line_numbers.is_empty())
    );
    assert_d12_exact_equivalence("m17_golden_no_lnnum", &baseline_inc, &baseline_full, &[]);

    // 2. Full M17 publishing document: Line Numbers (Continuous + suppress + RTL), Table Formulas,
    // Chapter Numbering, Captions + TOF, XE + INDEX, Citations (APA -> IEEE), and <w:subDoc>.
    let M17SeedIds {
        mut store,
        tbl_id,
        c00_p,
        p_rtl,
        p_supp,
        p_page2,
    } = seed_m17_d12_store();
    let snap0 = store.snapshot();
    let full_a = layout_document_full(&snap0, &measurer_a, None, &opts).expect("m17 full_a");
    let full_b = layout_document_full(&snap0, &measurer_b, None, &opts).expect("m17 full_b");
    assert_eq!(full_a.layout_hash(), full_b.layout_hash());
    assert!(full_a.total_pages() >= 2);
    assert!(!full_a.pages[0].line_numbers.is_empty());
    assert!(!full_a.index_entries.is_empty());
    assert!(!full_a.caption_entries.is_empty());
    assert!(
        full_a.pages[0]
            .columns
            .iter()
            .flat_map(|c| c.blocks.iter())
            .any(|b| matches!(b, BlockBox::SubDocument(_))),
        "expected SubDocument placeholder block on page 0"
    );
    let p_supp_box = page_all_body_paragraphs(&full_a.pages[0])
        .into_iter()
        .find(|p| p.paragraph_id == p_supp)
        .expect("p_supp box");
    let supp_y = p_supp_box.lines.first().map(|l| l.baseline_y_pt);
    assert!(
        supp_y.is_some_and(|y| {
            full_a.pages[0]
                .line_numbers
                .iter()
                .all(|ln| (ln.baseline_y_pt - y).abs() > 1.0)
        }),
        "suppressed paragraph must not emit a line number"
    );

    let mut cache = IncrementalLayoutCache::new();
    let inc0 = layout_document_incremental(&snap0, &measurer_a, None, &opts, &mut cache, None)
        .expect("m17 inc0");
    assert_d12_exact_equivalence("m17_cold", &inc0, &full_a, &[]);

    // 3. Edit on page 1 -> page 0 prefix reuse + exact D12 parity.
    let chg_p1 = store
        .transact_story(
            StoryScope::Body,
            [TreeDocOp::InsertText {
                paragraph_id: p_page2,
                offset: 0,
                text: "Updated ".to_owned(),
            }],
            TransactionOptions::interactive(),
        )
        .expect("edit page 1");
    let snap1 = store.snapshot();
    let inc1 =
        layout_document_incremental(&snap1, &measurer_a, None, &opts, &mut cache, Some(&chg_p1))
            .expect("m17 inc1");
    let full1 = layout_document_full(&snap1, &measurer_a, None, &opts).expect("m17 full1");
    assert_d12_exact_equivalence("m17_p1_edit", &inc1, &full1, &[]);
    assert!(
        Arc::ptr_eq(&inc0.pages[0], &inc1.pages[0]),
        "expected page 0 prefix reuse: stats={:?}",
        cache.last_stats()
    );

    // 4. Edit page 0 table cell + refresh formula -> exact D12 parity.
    let chg_tbl = store
        .transact_story(
            StoryScope::Body,
            [
                TreeDocOp::InsertText {
                    paragraph_id: c00_p,
                    offset: 2,
                    text: "5".to_owned(),
                },
                TreeDocOp::RefreshTableFormulas { table_id: tbl_id },
            ],
            TransactionOptions::interactive(),
        )
        .expect("edit table formula");
    let snap2 = store.snapshot();
    let inc2 =
        layout_document_incremental(&snap2, &measurer_a, None, &opts, &mut cache, Some(&chg_tbl))
            .expect("m17 inc2");
    let full2 = layout_document_full(&snap2, &measurer_a, None, &opts).expect("m17 full2");
    assert_d12_exact_equivalence("m17_table_formula_edit", &inc2, &full2, &[]);

    // 5. Switch citation style APA -> IEEE -> exact D12 parity.
    let chg_bib = store
        .apply_lifecycle_op(
            &LifecycleOp::SetCitationStyle {
                style: CitationStyle::Ieee,
            },
            TransactionOptions::interactive(),
        )
        .expect("switch to IEEE");
    let snap3 = store.snapshot();
    let inc3 =
        layout_document_incremental(&snap3, &measurer_a, None, &opts, &mut cache, Some(&chg_bib))
            .expect("m17 inc3");
    let full3 = layout_document_full(&snap3, &measurer_a, None, &opts).expect("m17 full3");
    assert_d12_exact_equivalence("m17_ieee_style_switch", &inc3, &full3, &[]);

    // 6. Edit RTL paragraph with line numbering -> exact D12 parity.
    let chg_rtl = store
        .transact_story(
            StoryScope::Body,
            [TreeDocOp::InsertText {
                paragraph_id: p_rtl,
                offset: 0,
                text: "עוד ".to_owned(),
            }],
            TransactionOptions::interactive(),
        )
        .expect("edit rtl");
    let snap4 = store.snapshot();
    let inc4 =
        layout_document_incremental(&snap4, &measurer_a, None, &opts, &mut cache, Some(&chg_rtl))
            .expect("m17 inc4");
    let full4 = layout_document_full(&snap4, &measurer_a, None, &opts).expect("m17 full4");
    assert_d12_exact_equivalence("m17_rtl_line_num_edit", &inc4, &full4, &[]);

    // 7. Undo all 4 edits -> restores initial layout_hash and exact D12 parity.
    for step in 0..4 {
        let chg_u = store.undo().expect("undo");
        let snap_u = store.snapshot();
        let inc_u = layout_document_incremental(
            &snap_u,
            &measurer_a,
            None,
            &opts,
            &mut cache,
            Some(&chg_u),
        )
        .expect("inc undo");
        let full_u = layout_document_full(&snap_u, &measurer_a, None, &opts).expect("full undo");
        assert_d12_exact_equivalence(&format!("m17_undo_{step}"), &inc_u, &full_u, &[]);
    }
    let final_full = layout_document_full(&store.snapshot(), &measurer_a, None, &opts).unwrap();
    assert_eq!(final_full.layout_hash(), full_a.layout_hash());
}

#[test]
fn d12_hyphenation_toggle_maintains_full_vs_incremental_hash_parity() {
    use rocx_contracts::{
        HyphenationAcrossPageRule, HyphenationSettings, ParagraphComposerMode, WordSpacingControl,
    };
    use rocx_store::LifecycleOp;

    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
            <w:p><w:r><w:t xml:space="preserve">Lead paragraph before hyphenated content.</w:t></w:r></w:p>
            <w:p><w:pPr><w:jc w:val="both"/></w:pPr><w:r><w:t xml:space="preserve">First line fits cleanly. Alpha internationalization gamma delta epsilon zeta eta theta iota kappa.</w:t></w:r></w:p>
            <w:p><w:r><w:t xml:space="preserve">Second paragraph with electroencephalography and uncharacteristically long tokens.</w:t></w:r></w:p>
            <w:sectPr><w:pgSz w:w="3220" w:h="1560"/><w:pgMar w:top="360" w:right="360" w:bottom="360" w:left="360"/></w:sectPr>
        </w:body></w:document>"#
    );
    let styles_xml = format!(
        r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:rFonts w:ascii="Calibri" w:hAnsi="Calibri"/><w:sz w:val="22"/></w:rPr></w:style></w:styles>"#
    );
    let settings_xml = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let pkg0 = build_pkg_with_extras(&doc_xml, &styles_xml, &settings_xml, &[]);
    let mut store = TreePackageStore::new(pkg0);
    let paras = store.body().index().paragraphs().to_vec();
    assert_eq!(paras.len(), 3);
    let p_hyph = paras[1];
    let p_third = paras[2];

    let measurer = ShapedTextMeasurer::new(Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly)));
    let opts = LayoutOptions {
        paragraph_composer: Some(ParagraphComposerMode::Greedy),
        ..LayoutOptions::default()
    };
    let mut cache = IncrementalLayoutCache::new();

    // Step 0: default (auto_hyphenation: false, word_spacing.enabled: false).
    let snap0 = store.snapshot();
    let inc0 = layout_document_incremental(&snap0, &measurer, None, &opts, &mut cache, None)
        .expect("inc0");
    let full0 = layout_document_full(&snap0, &measurer, None, &opts).expect("full0");
    assert_d12_exact_equivalence("d12_hyph_default", &inc0, &full0, &[]);
    let default_hash = full0.layout_hash();

    // Step 1: enable auto_hyphenation + MoveWord + WordSpacingControl.
    let custom_settings = HyphenationSettings {
        auto_hyphenation: true,
        hyphenation_zone_twips: 100,
        across_page_rule: HyphenationAcrossPageRule::MoveWord,
        word_spacing: WordSpacingControl {
            enabled: true,
            min_pct: 80,
            desired_pct: 100,
            max_pct: 120,
        },
        ..HyphenationSettings::default()
    };
    let chg1 = store
        .apply_lifecycle_op(
            &LifecycleOp::SetHyphenationSettings(custom_settings),
            TransactionOptions::interactive(),
        )
        .expect("enable hyphenation");
    let snap1 = store.snapshot();
    let inc1 = layout_document_incremental(&snap1, &measurer, None, &opts, &mut cache, Some(&chg1))
        .expect("inc1");
    let full1 = layout_document_full(&snap1, &measurer, None, &opts).expect("full1");
    assert_d12_exact_equivalence("d12_hyph_enabled_move_word", &inc1, &full1, &[]);
    assert_ne!(
        full1.layout_hash(),
        default_hash,
        "enabling hyphenation & word spacing must alter layout hash"
    );

    // Step 2: toggle suppressAutoHyphens on paragraph 1.
    let chg2 = store
        .transact_story(
            StoryScope::Body,
            [TreeDocOp::SetParagraphProperties {
                paragraph_id: p_hyph,
                properties: vec![rocx_store::OoxmlProperty::val("jc", "both")],
                suppress_line_numbers: None,
                suppress_auto_hyphens: Some(true),
            }],
            TransactionOptions::interactive(),
        )
        .expect("suppressAutoHyphens");
    let snap2 = store.snapshot();
    let inc2 = layout_document_incremental(&snap2, &measurer, None, &opts, &mut cache, Some(&chg2))
        .expect("inc2");
    let full2 = layout_document_full(&snap2, &measurer, None, &opts).expect("full2");
    assert_d12_exact_equivalence("d12_hyph_suppress_para", &inc2, &full2, &[]);

    // Step 3: switch to MoveLine & suppressAutoHyphens on paragraph 2 while re-enabling paragraph 1.
    let chg3a = store
        .transact_story(
            StoryScope::Body,
            [
                TreeDocOp::SetParagraphProperties {
                    paragraph_id: p_hyph,
                    properties: vec![rocx_store::OoxmlProperty::val("jc", "both")],
                    suppress_line_numbers: None,
                    suppress_auto_hyphens: Some(false),
                },
                TreeDocOp::SetParagraphProperties {
                    paragraph_id: p_third,
                    properties: Vec::new(),
                    suppress_line_numbers: None,
                    suppress_auto_hyphens: Some(true),
                },
            ],
            TransactionOptions::interactive(),
        )
        .expect("toggle para suppress flags");
    let snap3a = store.snapshot();
    let inc3a =
        layout_document_incremental(&snap3a, &measurer, None, &opts, &mut cache, Some(&chg3a))
            .expect("inc3a");
    let full3a = layout_document_full(&snap3a, &measurer, None, &opts).expect("full3a");
    assert_d12_exact_equivalence("d12_hyph_toggle_paras", &inc3a, &full3a, &[]);

    let move_line_settings = HyphenationSettings {
        across_page_rule: HyphenationAcrossPageRule::MoveLine,
        ..custom_settings
    };
    let chg3b = store
        .apply_lifecycle_op(
            &LifecycleOp::SetHyphenationSettings(move_line_settings),
            TransactionOptions::interactive(),
        )
        .expect("switch to MoveLine");
    let snap3b = store.snapshot();
    let inc3b =
        layout_document_incremental(&snap3b, &measurer, None, &opts, &mut cache, Some(&chg3b))
            .expect("inc3b");
    let full3b = layout_document_full(&snap3b, &measurer, None, &opts).expect("full3b");
    assert_d12_exact_equivalence("d12_hyph_move_line", &inc3b, &full3b, &[]);

    // Step 4: restore defaults -> exact D12 parity and exact original default_hash restored.
    let chg4a = store
        .transact_story(
            StoryScope::Body,
            [TreeDocOp::SetParagraphProperties {
                paragraph_id: p_third,
                properties: Vec::new(),
                suppress_line_numbers: None,
                suppress_auto_hyphens: Some(false),
            }],
            TransactionOptions::interactive(),
        )
        .expect("clear para3 suppress");
    let _ = layout_document_incremental(
        &store.snapshot(),
        &measurer,
        None,
        &opts,
        &mut cache,
        Some(&chg4a),
    )
    .expect("inc4a");
    let chg4b = store
        .apply_lifecycle_op(
            &LifecycleOp::SetHyphenationSettings(HyphenationSettings::default()),
            TransactionOptions::interactive(),
        )
        .expect("restore default hyphenation");
    let snap4 = store.snapshot();
    let inc4 =
        layout_document_incremental(&snap4, &measurer, None, &opts, &mut cache, Some(&chg4b))
            .expect("inc4");
    let full4 = layout_document_full(&snap4, &measurer, None, &opts).expect("full4");
    assert_d12_exact_equivalence("d12_hyph_restored_default", &inc4, &full4, &[]);
    assert_eq!(
        inc4.layout_hash(),
        default_hash,
        "restoring default hyphenation settings must restore exact default layout_hash"
    );
}

#[test]
fn d12_user_hyphenator_override_same_locale_count_invalidates_incremental_cache() {
    use rocx_contracts::HyphenationSettings;
    use rocx_proof::{LanguageTag, ProofEngine};
    use rocx_store::LifecycleOp;

    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
            <w:p><w:r><w:t xml:space="preserve">Hello internationalization world</w:t></w:r></w:p>
            <w:sectPr><w:pgSz w:w="2880" w:h="15840"/><w:pgMar w:top="720" w:right="360" w:bottom="720" w:left="360"/></w:sectPr>
        </w:body></w:document>"#
    );
    let styles_xml = format!(
        r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:rFonts w:ascii="Calibri" w:hAnsi="Calibri"/><w:sz w:val="22"/></w:rPr></w:style></w:styles>"#
    );
    let settings_xml = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let pkg = build_pkg_with_extras(&doc_xml, &styles_xml, &settings_xml, &[]);
    let mut store = TreePackageStore::new(pkg);
    store
        .apply_lifecycle_op(
            &LifecycleOp::SetHyphenationSettings(HyphenationSettings {
                auto_hyphenation: true,
                hyphenation_zone_twips: 100,
                ..HyphenationSettings::default()
            }),
            TransactionOptions::interactive(),
        )
        .expect("enable auto hyphenation");

    let snap = store.snapshot();
    let measurer = ShapedTextMeasurer::new(Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly)));
    let opts = LayoutOptions::default();
    let mut cache = IncrementalLayoutCache::new();
    let mut engine = ProofEngine::with_bundled_packs();
    let bundled_len = engine.hyphenators().len();

    let inc_bundled =
        layout_document_incremental(&snap, &measurer, Some(&mut engine), &opts, &mut cache, None)
            .expect("inc bundled");
    let full_bundled =
        layout_document_full(&snap, &measurer, Some(&mut engine), &opts).expect("full bundled");
    assert_d12_exact_equivalence("d12_user_hyph_bundled", &inc_bundled, &full_bundled, &[]);

    // Override existing "en-US" pack cleanly so registry.len() stays identical.
    engine
        .hyphenators_mut()
        .install_user_pattern(
            LanguageTag::parse("en-US"),
            "\\hyphenation{in-ternationalization}",
        )
        .expect("override en-US pattern");
    assert_eq!(
        engine.hyphenators().len(),
        bundled_len,
        "overriding existing bundled locale must keep registry.len() unchanged"
    );

    let inc_overridden =
        layout_document_incremental(&snap, &measurer, Some(&mut engine), &opts, &mut cache, None)
            .expect("inc overridden");
    let full_overridden =
        layout_document_full(&snap, &measurer, Some(&mut engine), &opts).expect("full overridden");
    assert_ne!(
        full_overridden.layout_hash(),
        full_bundled.layout_hash(),
        "overridden en-US pattern must produce distinct split offset & hash"
    );
    assert_ne!(
        inc_overridden.layout_hash(),
        inc_bundled.layout_hash(),
        "incremental layout with change=None must invalidate stale cache when same-count locale pack changes"
    );
    assert_d12_exact_equivalence(
        "d12_user_hyph_overridden",
        &inc_overridden,
        &full_overridden,
        &[],
    );
}

fn para_has_synthetic_hyphen(layout: &DocumentLayout, paragraph_id: NodeId) -> bool {
    layout
        .pages
        .iter()
        .flat_map(|p| p.columns.iter())
        .flat_map(|c| c.blocks.iter())
        .any(|b| match b {
            BlockBox::Paragraph(para) if para.paragraph_id == paragraph_id => {
                para.lines.iter().any(|l| {
                    l.ended_with_hyphen
                        && l.runs.iter().any(|r| {
                            r.kind == rocx_layout::PositionedRunKind::SyntheticHyphen
                                && r.utf16_len == 0
                        })
                })
            }
            _ => false,
        })
}

fn assert_d9_hyphenation_hit_and_selection_parity(
    inc: &DocumentLayout,
    full: &DocumentLayout,
    positions: &[CaretPosition],
) {
    for pos in positions {
        let c_inc = caret_at(inc, pos).expect("inc caret");
        let c_full = caret_at(full, pos).expect("full caret");
        assert_eq!(c_inc, c_full);
        let probe = Point::new(c_inc.x_pt + 0.5, c_inc.y_pt + c_inc.height_pt * 0.5);
        assert_eq!(
            hit_test(inc, c_inc.page_index, probe, HitTestScope::Body),
            hit_test(full, c_full.page_index, probe, HitTestScope::Body)
        );
    }
    if positions.len() >= 2 {
        assert_eq!(
            selection_rects(inc, &positions[0], &positions[1]),
            selection_rects(full, &positions[0], &positions[1])
        );
    }
}

fn verify_multilingual_hyphenation_for_composer(composer: rocx_contracts::ParagraphComposerMode) {
    use rocx_contracts::{HyphenationAcrossPageRule, HyphenationSettings, WordSpacingControl};
    use rocx_store::LifecycleOp;

    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
            <w:p><w:pPr><w:jc w:val="both"/></w:pPr><w:r><w:rPr><w:lang w:val="en-US"/></w:rPr><w:t xml:space="preserve">Hello internationalization electroencephalography world.</w:t></w:r></w:p>
            <w:p><w:pPr><w:jc w:val="both"/></w:pPr><w:r><w:rPr><w:lang w:val="de-DE"/></w:rPr><w:t xml:space="preserve">Hallo Donaudampfschifffahrt Bundesrepublik Übersetzung Welt.</w:t></w:r></w:p>
            <w:p><w:pPr><w:jc w:val="both"/></w:pPr><w:r><w:rPr><w:lang w:val="fr-FR"/></w:rPr><w:t xml:space="preserve">Bonjour développement anticonstitutionnellement extraordinaire.</w:t></w:r></w:p>
            <w:p><w:pPr><w:suppressAutoHyphens/></w:pPr><w:r><w:rPr><w:lang w:val="en-US"/></w:rPr><w:t xml:space="preserve">Suppressed internationalization Donaudampfschifffahrt développement.</w:t></w:r></w:p>
            <w:sectPr><w:pgSz w:w="2880" w:h="1800"/><w:pgMar w:top="360" w:right="360" w:bottom="360" w:left="360"/></w:sectPr>
        </w:body></w:document>"#
    );
    let styles_xml = format!(
        r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:rFonts w:ascii="Calibri" w:hAnsi="Calibri"/><w:sz w:val="22"/></w:rPr></w:style></w:styles>"#
    );
    let settings_xml = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let pkg0 = build_pkg_with_extras(&doc_xml, &styles_xml, &settings_xml, &[]);
    let mut store = TreePackageStore::new(pkg0);
    let paras = store.body().index().paragraphs().to_vec();
    assert_eq!(paras.len(), 4);
    let (p_en, p_de, p_fr, p_supp) = (paras[0], paras[1], paras[2], paras[3]);
    let part_id = store.package().main_part_id().clone();
    let sample_carets = vec![
        CaretPosition {
            part_id: part_id.clone(),
            paragraph_id: p_en,
            utf16_offset: 14,
        },
        CaretPosition {
            part_id: part_id.clone(),
            paragraph_id: p_de,
            utf16_offset: 14,
        },
        CaretPosition {
            part_id,
            paragraph_id: p_fr,
            utf16_offset: 16,
        },
    ];

    let measurer = ShapedTextMeasurer::new(Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly)));
    let opts = LayoutOptions {
        paragraph_composer: Some(composer),
        ..LayoutOptions::default()
    };
    let mut cache = IncrementalLayoutCache::new();
    let mut engine = ProofEngine::with_bundled_packs();

    // 0. Baseline default settings.
    let snap0 = store.snapshot();
    let inc0 = layout_document_incremental(
        &snap0,
        &measurer,
        Some(&mut engine),
        &opts,
        &mut cache,
        None,
    )
    .expect("inc0");
    let full0 = layout_document_full(&snap0, &measurer, Some(&mut engine), &opts).expect("full0");
    assert_d12_exact_equivalence("m19_multi_default", &inc0, &full0, &sample_carets);
    let default_hash = full0.layout_hash();

    // 1. Enable auto-hyphenation + MoveWord + WordSpacingControl.
    let move_word = HyphenationSettings {
        auto_hyphenation: true,
        hyphenation_zone_twips: 100,
        across_page_rule: HyphenationAcrossPageRule::MoveWord,
        word_spacing: WordSpacingControl {
            enabled: true,
            min_pct: 80,
            desired_pct: 100,
            max_pct: 120,
        },
        ..HyphenationSettings::default()
    };
    let chg1 = store
        .apply_lifecycle_op(
            &LifecycleOp::SetHyphenationSettings(move_word),
            TransactionOptions::interactive(),
        )
        .expect("enable move_word");
    let snap1 = store.snapshot();
    let inc1 = layout_document_incremental(
        &snap1,
        &measurer,
        Some(&mut engine),
        &opts,
        &mut cache,
        Some(&chg1),
    )
    .expect("inc1");
    let full1 = layout_document_full(&snap1, &measurer, Some(&mut engine), &opts).expect("full1");
    assert_d12_exact_equivalence("m19_multi_move_word", &inc1, &full1, &sample_carets);
    assert_d9_hyphenation_hit_and_selection_parity(&inc1, &full1, &sample_carets);
    assert!(para_has_synthetic_hyphen(&full1, p_en));
    assert!(para_has_synthetic_hyphen(&full1, p_de));
    assert!(para_has_synthetic_hyphen(&full1, p_fr));
    assert!(!para_has_synthetic_hyphen(&full1, p_supp));

    // 2. Switch across-page rule to MoveLine.
    let move_line = HyphenationSettings {
        across_page_rule: HyphenationAcrossPageRule::MoveLine,
        ..move_word
    };
    let chg2 = store
        .apply_lifecycle_op(
            &LifecycleOp::SetHyphenationSettings(move_line),
            TransactionOptions::interactive(),
        )
        .expect("switch move_line");
    let snap2 = store.snapshot();
    let inc2 = layout_document_incremental(
        &snap2,
        &measurer,
        Some(&mut engine),
        &opts,
        &mut cache,
        Some(&chg2),
    )
    .expect("inc2");
    let full2 = layout_document_full(&snap2, &measurer, Some(&mut engine), &opts).expect("full2");
    assert_d12_exact_equivalence("m19_multi_move_line", &inc2, &full2, &sample_carets);

    // 3. Edit de-DE paragraph and suppress fr-FR paragraph.
    let chg3 = store
        .transact_story(
            StoryScope::Body,
            [
                TreeDocOp::InsertText {
                    paragraph_id: p_de,
                    offset: 0,
                    text: "Sehr ".to_owned(),
                },
                TreeDocOp::SetParagraphProperties {
                    paragraph_id: p_fr,
                    properties: vec![OoxmlProperty::val("jc", "both")],
                    suppress_line_numbers: None,
                    suppress_auto_hyphens: Some(true),
                },
            ],
            TransactionOptions::interactive(),
        )
        .expect("edit de + suppress fr");
    let snap3 = store.snapshot();
    let inc3 = layout_document_incremental(
        &snap3,
        &measurer,
        Some(&mut engine),
        &opts,
        &mut cache,
        Some(&chg3),
    )
    .expect("inc3");
    let full3 = layout_document_full(&snap3, &measurer, Some(&mut engine), &opts).expect("full3");
    assert_d12_exact_equivalence(
        "m19_multi_edit_de_suppress_fr",
        &inc3,
        &full3,
        &sample_carets,
    );
    assert!(para_has_synthetic_hyphen(&full3, p_de));
    assert!(!para_has_synthetic_hyphen(&full3, p_fr));

    // 4. Undo all 3 transactions -> exact default_hash & D12 parity restored.
    for step in 0..3 {
        let chg_u = store.undo().expect("undo");
        let snap_u = store.snapshot();
        let inc_u = layout_document_incremental(
            &snap_u,
            &measurer,
            Some(&mut engine),
            &opts,
            &mut cache,
            Some(&chg_u),
        )
        .expect("inc_u");
        let full_u =
            layout_document_full(&snap_u, &measurer, Some(&mut engine), &opts).expect("full_u");
        assert_d12_exact_equivalence(
            &format!("m19_multi_undo_{step}"),
            &inc_u,
            &full_u,
            &sample_carets,
        );
    }
    let restored = layout_document_full(&store.snapshot(), &measurer, Some(&mut engine), &opts)
        .expect("restored");
    assert_eq!(restored.layout_hash(), default_hash);
}

#[test]
fn d12_multilingual_hyphenation_across_page_word_spacing_and_suppress_parity() {
    use rocx_contracts::ParagraphComposerMode;

    verify_multilingual_hyphenation_for_composer(ParagraphComposerMode::Greedy);
    verify_multilingual_hyphenation_for_composer(ParagraphComposerMode::MultiLine);
}

#[test]
fn d12_vertical_section_and_cell_page_height_margin_change_invalidates_build_cache() {
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let long_jp = "縦書きキャッシュ無効化テスト文字列。".repeat(3);
    let make_doc = |pg_h_twips: u32, mar_b_twips: u32, dir: &str| {
        let sect_dir = if dir == "lrTb" {
            String::new()
        } else {
            format!(r#"<w:textDirection w:val="{dir}"/>"#)
        };
        format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p><w:pPr><w:textDirection w:val="tbRl"/></w:pPr><w:r><w:t>{long_jp}</w:t></w:r></w:p>
                <w:tbl><w:tblGrid><w:gridCol w:w="720"/><w:gridCol w:w="2160"/></w:tblGrid>
                    <w:tr><w:tc><w:tcPr><w:textDirection w:val="btLr"/></w:tcPr><w:p><w:r><w:t>{long_jp}</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>H</w:t></w:r></w:p></w:tc></w:tr>
                </w:tbl>
                <w:sectPr><w:pgSz w:w="7200" w:h="{pg_h_twips}"/><w:pgMar w:top="720" w:right="720" w:bottom="{mar_b_twips}" w:left="720"/>{sect_dir}</w:sectPr>
            </w:body></w:document>"#
        )
    };

    for dir in ["tbRl", "lrTb"] {
        let pkg1 = build_pkg_with_extras(
            &make_doc(6400, 720, dir),
            &base_styles_xml(),
            &settings,
            &[],
        );
        let pkg2 = build_pkg_with_extras(
            &make_doc(3200, 1440, dir),
            &base_styles_xml(),
            &settings,
            &[],
        );
        let measurer = bundled_measurer();
        let opts = LayoutOptions::default();
        let mut cache = IncrementalLayoutCache::new();

        let inc1 = layout_document_incremental(&pkg1, &measurer, None, &opts, &mut cache, None)
            .expect("cold vert layout");
        let inc2 = layout_document_incremental(&pkg2, &measurer, None, &opts, &mut cache, None)
            .expect("warm height/margin change layout");
        let full2 = layout_document_full(&pkg2, &measurer, None, &opts).expect("full2");

        assert_d12_exact_equivalence(&format!("vertical_height_change_{dir}"), &inc2, &full2, &[]);
        assert_ne!(
            inc1.layout_hash(),
            inc2.layout_hash(),
            "height/margin edit must rewrap vertical layout for dir={dir}"
        );
    }
}

#[test]
fn d12_incremental_reuse_vertical_paragraphs_on_dirty_page() {
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
            <w:p><w:r><w:t>第一列テスト</w:t></w:r></w:p>
            <w:p><w:r><w:t>第二列テスト</w:t></w:r></w:p>
            <w:p><w:r><w:t>第三列テキスト</w:t></w:r></w:p>
            <w:sectPr>
                <w:pgSz w:w="7200" w:h="7200"/>
                <w:pgMar w:top="720" w:right="720" w:bottom="720" w:left="720"/>
                <w:textDirection w:val="tbRl"/>
            </w:sectPr>
        </w:body></w:document>"#
    );
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let pkg = build_pkg_with_extras(&doc, &base_styles_xml(), &settings, &[]);
    let mut store = TreePackageStore::new(pkg);
    let measurer = bundled_measurer();
    let opts = LayoutOptions::default();
    let mut cache = IncrementalLayoutCache::new();

    let snap0 = store.snapshot();
    let paras = snap0
        .main_part()
        .root
        .children
        .first()
        .expect("body")
        .as_element()
        .expect("body el")
        .children
        .iter()
        .filter_map(|n| n.as_element())
        .filter(|e| e.local_name.as_ref() == "p")
        .map(|e| e.id)
        .collect::<Vec<_>>();
    assert_eq!(paras.len(), 3);
    let (p0, p1, p2) = (paras[0], paras[1], paras[2]);

    let inc0 = layout_document_incremental(&snap0, &measurer, None, &opts, &mut cache, None)
        .expect("cold vert layout");
    let full0 = layout_document_full(&snap0, &measurer, None, &opts).expect("full0");
    assert_d12_exact_equivalence("vert_reuse_cold", &inc0, &full0, &[]);
    let default_hash = full0.layout_hash();

    // Edit P2 on the dirty page so P0 stays reusable via try_reuse_single_block (P1 = next_para unchanged).
    let chg1 = store
        .transact_story(
            StoryScope::Body,
            [TreeDocOp::InsertText {
                paragraph_id: p2,
                offset: 0,
                text: "追加行テキスト文字列。".repeat(4),
            }],
            TransactionOptions::interactive(),
        )
        .expect("edit p2");
    let snap1 = store.snapshot();
    let inc1 = layout_document_incremental(&snap1, &measurer, None, &opts, &mut cache, Some(&chg1))
        .expect("warm edit p2");
    let full1 = layout_document_full(&snap1, &measurer, None, &opts).expect("full1");
    assert_d12_exact_equivalence("vert_reuse_edit_p2", &inc1, &full1, &[]);
    let stats1 = cache.last_stats().expect("stats1");
    assert!(
        stats1.reused_body_blocks_on_dirty_pages >= 1,
        "P0 must reuse on dirty vertical page; stats={stats1:?}"
    );
    let page_blocks = &inc1.pages[0].columns[0].blocks;
    assert_eq!(page_blocks.len(), 3);
    let (BlockBox::Paragraph(b0), BlockBox::Paragraph(b1), BlockBox::Paragraph(b2)) =
        (&page_blocks[0], &page_blocks[1], &page_blocks[2])
    else {
        panic!("expected 3 paragraphs");
    };
    assert!(
        b1.rect.x1 <= b0.rect.x0 + 1e-6 && (b1.rect.y0 - b0.rect.y0).abs() <= 1e-6,
        "P1 after reused vertical P0 must stack horizontally right-to-left: b0={:?} b1={:?}",
        b0.rect,
        b1.rect
    );
    assert!(
        b2.rect.x1 <= b1.rect.x0 + 1e-6 && (b2.rect.y0 - b1.rect.y0).abs() <= 1e-6,
        "edited P2 must stack horizontally after P1: b1={:?} b2={:?}",
        b1.rect,
        b2.rect
    );

    // Edit P1 directly after reused P0 -> still reuses P0 and places edited P1 beside P0.
    let chg2 = store
        .transact_story(
            StoryScope::Body,
            [TreeDocOp::InsertText {
                paragraph_id: p1,
                offset: 0,
                text: "変更済 ".to_owned(),
            }],
            TransactionOptions::interactive(),
        )
        .expect("edit p1");
    let snap2 = store.snapshot();
    let inc2 = layout_document_incremental(&snap2, &measurer, None, &opts, &mut cache, Some(&chg2))
        .expect("warm edit p1");
    let full2 = layout_document_full(&snap2, &measurer, None, &opts).expect("full2");
    assert_d12_exact_equivalence("vert_reuse_edit_p1", &inc2, &full2, &[]);
    let (BlockBox::Paragraph(c0), BlockBox::Paragraph(c1)) = (
        &inc2.pages[0].columns[0].blocks[0],
        &inc2.pages[0].columns[0].blocks[1],
    ) else {
        panic!("expected paragraphs");
    };
    assert_eq!(c0.paragraph_id, p0);
    assert!(
        c1.rect.x1 <= c0.rect.x0 + 1e-6 && (c1.rect.y0 - c0.rect.y0).abs() <= 1e-6,
        "edited P1 after reused vertical P0 must stack right-to-left: c0={:?} c1={:?}",
        c0.rect,
        c1.rect
    );

    for step in 0..2 {
        let chg_u = store.undo().expect("undo");
        let snap_u = store.snapshot();
        let inc_u =
            layout_document_incremental(&snap_u, &measurer, None, &opts, &mut cache, Some(&chg_u))
                .expect("undo inc");
        let full_u = layout_document_full(&snap_u, &measurer, None, &opts).expect("undo full");
        assert_d12_exact_equivalence(&format!("vert_reuse_undo_{step}"), &inc_u, &full_u, &[]);
    }
    assert_eq!(
        layout_document_full(&store.snapshot(), &measurer, None, &opts)
            .expect("restored")
            .layout_hash(),
        default_hash
    );
}

#[test]
fn d12_incremental_filesize_set_ref_and_ta_toa_differential_parity() {
    let styles_xml = format!(
        r#"<w:styles xmlns:w="{WML_NS}">
  <w:style w:type="paragraph" w:default="1" w:styleId="Normal">
    <w:rPr><w:rFonts w:ascii="Calibri" w:hAnsi="Calibri"/><w:sz w:val="24"/></w:rPr>
  </w:style>
</w:styles>"#
    );
    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}">
  <w:body>
    <w:p><w:r><w:t xml:space="preserve">Bytes: </w:t></w:r><w:fldSimple w:instr="FILESIZE"/></w:p>
    <w:p><w:fldSimple w:instr="TOA \c 1 \h"/></w:p>
    <w:p><w:r><w:t>Page 0 bridge</w:t></w:r><w:r><w:br w:type="page"/></w:r></w:p>
    <w:p><w:r><w:t>Editable page 1 paragraph</w:t></w:r><w:fldSimple w:instr='TA \l "Alpha v. Beta" \c 1'/><w:r><w:br w:type="page"/></w:r></w:p>
    <w:p><w:fldSimple w:instr='SET LaterVar "Initial"'/><w:r><w:t>Set page 2</w:t></w:r><w:r><w:br w:type="page"/></w:r></w:p>
    <w:p><w:r><w:t xml:space="preserve">LaterRef: </w:t></w:r><w:fldSimple w:instr="REF LaterVar"/></w:p>
    <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
  </w:body>
</w:document>"#
    );
    let settings_xml = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let pkg = build_pkg_with_extras(&doc_xml, &styles_xml, &settings_xml, &[]);
    let mut store = TreePackageStore::new(pkg);
    let fonts = FontRegistry::new(DiscoveryMode::BundledOnly);
    let measurer = ShapedTextMeasurer::new(Arc::new(fonts));
    let opts = LayoutOptions::default();
    let mut cache = IncrementalLayoutCache::new();

    // Cold + warm initial parity.
    let snap0 = store.snapshot();
    let inc0 = layout_document_incremental(&snap0, &measurer, None, &opts, &mut cache, None)
        .expect("cold");
    let full0 = layout_document_full(&snap0, &measurer, None, &opts).expect("full0");
    assert_d12_exact_equivalence("task5_1_init", &inc0, &full0, &[]);

    // 1. Edit page-1 paragraph text -> shifts package FILESIZE on page 0 and invalidates splice cleanly.
    let p1 = store.body().index().paragraphs()[3];
    let chg1 = store
        .transact_story(
            StoryScope::Body,
            [TreeDocOp::InsertText {
                paragraph_id: p1,
                offset: 0,
                text: "Extra package bytes ".to_owned(),
            }],
            TransactionOptions::interactive(),
        )
        .expect("edit p1");
    let snap1 = store.snapshot();
    let inc1 = layout_document_incremental(&snap1, &measurer, None, &opts, &mut cache, Some(&chg1))
        .expect("inc1");
    let full1 = layout_document_full(&snap1, &measurer, None, &opts).expect("full1");
    assert_d12_exact_equivalence("task5_1_filesize", &inc1, &full1, &[]);

    // 2. Add a TA field in the page-1 paragraph -> page-0 TOA must update identically to full layout.
    let chg2 = store
        .transact_story(
            StoryScope::Body,
            [TreeDocOp::InsertComplexField {
                paragraph_id: p1,
                offset: 0,
                instruction: r#"TA \l "Zeta v. Omega" \c 1"#.to_owned(),
                result: None,
            }],
            TransactionOptions::interactive(),
        )
        .expect("insert TA");
    let snap2 = store.snapshot();
    let inc2 = layout_document_incremental(&snap2, &measurer, None, &opts, &mut cache, Some(&chg2))
        .expect("inc2");
    let full2 = layout_document_full(&snap2, &measurer, None, &opts).expect("full2");
    assert_d12_exact_equivalence("task5_1_ta_toa", &inc2, &full2, &[]);

    // 3. Edit page-2 SET value -> trailing page-3 REF LaterVar must update identically to full layout.
    let p2 = store.body().index().paragraphs()[4];
    let chg3 = store
        .transact_story(
            StoryScope::Body,
            [TreeDocOp::InsertComplexField {
                paragraph_id: p2,
                offset: 0,
                instruction: r#"SET LaterVar "Updated""#.to_owned(),
                result: None,
            }],
            TransactionOptions::interactive(),
        )
        .expect("override SET LaterVar");
    let snap3 = store.snapshot();
    let inc3 = layout_document_incremental(&snap3, &measurer, None, &opts, &mut cache, Some(&chg3))
        .expect("inc3");
    let full3 = layout_document_full(&snap3, &measurer, None, &opts).expect("full3");
    assert_d12_exact_equivalence("task5_1_set_ref", &inc3, &full3, &[]);
}

#[test]
fn task6_2_incremental_vs_full_parity_for_comment_task_reaction_and_people_sync() {
    use rocx_contracts::MarkupViewMode;
    use rocx_store::{CommentReaction, CommentTaskState};

    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p><w:r><w:t>Commented incremental target paragraph.</w:t></w:r></w:p><w:p><w:r><w:t>Second paragraph for tracked edit.</w:t></w:r></w:p><w:sectPr><w:pgSz w:w="12240" w:h="15840"/></w:sectPr></w:body></w:document>"#
    );
    let styles = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"><w:trackRevisions/></w:settings>"#);
    let pkg = build_pkg_with_extras(&doc_xml, &styles, &settings, &[]);
    let mut store = TreePackageStore::new(pkg);
    let p0 = store.body().index().paragraphs()[0];
    let p1 = store.body().index().paragraphs()[1];

    let fonts = FontRegistry::new(DiscoveryMode::BundledOnly);
    let measurer = ShapedTextMeasurer::new(Arc::new(fonts));
    let opts = LayoutOptions {
        markup_mode: MarkupViewMode::AllMarkup,
        ..LayoutOptions::default()
    };

    let chg_create = store
        .transact_story(
            StoryScope::Body,
            [TreeDocOp::CreateComment {
                comment_id: "1".to_owned(),
                para_id: "00000010".to_owned(),
                author: "Alice".to_owned(),
                initials: "AL".to_owned(),
                date: "2026-12-01T10:00:00Z".to_owned(),
                text: "Initial note".to_owned(),
                anchor_paragraph_id: p0,
                start: 0,
                end: 9,
            }],
            TransactionOptions::interactive(),
        )
        .expect("create comment");
    let mut cache = IncrementalLayoutCache::default();
    let snap0 = store.snapshot();
    let inc0 = layout_document_incremental(
        &snap0,
        &measurer,
        None,
        &opts,
        &mut cache,
        Some(&chg_create),
    )
    .expect("inc0");
    let full0 = layout_document_full(&snap0, &measurer, None, &opts).expect("full0");
    assert_d12_exact_equivalence("task6_2_create_comment", &inc0, &full0, &[]);

    // 1) SetCommentTask only mutates commentsIds/commentsExtensible; incremental balloons must update!
    let chg_task = store
        .transact_story(
            StoryScope::Body,
            [TreeDocOp::SetCommentTask {
                para_id: "00000010".to_owned(),
                task: Some(CommentTaskState {
                    is_task: true,
                    done: false,
                    assignee: Some("Bob".to_owned()),
                    assignee_user_id: Some("bob@example.com".to_owned()),
                    provider_id: Some("None".to_owned()),
                    title: Some("Follow up".to_owned()),
                }),
            }],
            TransactionOptions::interactive(),
        )
        .expect("set comment task");
    let snap1 = store.snapshot();
    let inc1 =
        layout_document_incremental(&snap1, &measurer, None, &opts, &mut cache, Some(&chg_task))
            .expect("inc1");
    let full1 = layout_document_full(&snap1, &measurer, None, &opts).expect("full1");
    assert_d12_exact_equivalence("task6_2_set_task", &inc1, &full1, &[]);
    assert!(
        inc1.pages[0].comment_balloons[0]
            .runs
            .iter()
            .filter_map(|r| r.extras.as_ref().and_then(|e| e.synthetic_text.as_deref()))
            .any(|t| t.contains("Task (Bob)")),
        "incremental layout must include newly added task metadata in comment balloon"
    );

    // 2) AddCommentReaction only mutates commentsExtensible; incremental balloons must update!
    let chg_react = store
        .transact_story(
            StoryScope::Body,
            [TreeDocOp::AddCommentReaction {
                para_id: "00000010".to_owned(),
                reaction: CommentReaction {
                    reaction_type: "thumbsup".to_owned(),
                    author: "Carol".to_owned(),
                    user_id: Some("carol@example.com".to_owned()),
                    provider_id: Some("None".to_owned()),
                    date_utc: Some("2026-12-01T10:05:00Z".to_owned()),
                },
            }],
            TransactionOptions::interactive(),
        )
        .expect("add comment reaction");
    let snap2 = store.snapshot();
    let inc2 =
        layout_document_incremental(&snap2, &measurer, None, &opts, &mut cache, Some(&chg_react))
            .expect("inc2");
    let full2 = layout_document_full(&snap2, &measurer, None, &opts).expect("full2");
    assert_d12_exact_equivalence("task6_2_add_reaction", &inc2, &full2, &[]);
    assert!(
        inc2.pages[0].comment_balloons[0]
            .runs
            .iter()
            .filter_map(|r| r.extras.as_ref().and_then(|e| e.synthetic_text.as_deref()))
            .any(|t| t.contains("thumbsup")),
        "incremental layout must include newly added reaction in comment balloon"
    );

    // 3) InsertTrackedText updates word/people.xml cleanly alongside paragraph text.
    let chg_tracked = store
        .transact_story(
            StoryScope::Body,
            [TreeDocOp::InsertTrackedText {
                paragraph_id: p1,
                offset: 0,
                text: "Tracked ".to_owned(),
                revision_id: 1,
                author: "Dave".to_owned(),
                date: "2026-12-01T10:10:00Z".to_owned(),
            }],
            TransactionOptions::interactive(),
        )
        .expect("tracked insert");
    let snap3 = store.snapshot();
    let inc3 = layout_document_incremental(
        &snap3,
        &measurer,
        None,
        &opts,
        &mut cache,
        Some(&chg_tracked),
    )
    .expect("inc3");
    let full3 = layout_document_full(&snap3, &measurer, None, &opts).expect("full3");
    assert_d12_exact_equivalence("task6_2_tracked_people_sync", &inc3, &full3, &[]);
}
