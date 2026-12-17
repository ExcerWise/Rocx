use std::sync::Arc;

use kurbo::Point;
use rocx_contracts::{MarkupFilter, MarkupViewMode, ResourceLimits, RevisionKind};
use rocx_fonts::{DiscoveryMode, FontRegistry, ShapedTextMeasurer};
use rocx_store::{
    CONTENT_TYPE_COMMENTS, CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, CONTENT_TYPE_STYLES,
    OPC_CONTENT_TYPES_NS, OPC_RELS_NS, OoxmlNode, OoxmlPackage, REL_TYPE_COMMENTS,
    REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_STYLES, WML_NS, project_paragraph_for_markup_mode,
    write_zip_deterministic,
};

use super::{LayoutOptions, find_wml_child, layout_document_full};
use crate::model::{BlockBox, ParagraphBox};
use crate::query::{CaretPosition, HitTestScope, caret_at, hit_test};

fn bundled_measurer() -> ShapedTextMeasurer {
    let reg = Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly));
    ShapedTextMeasurer::new(reg)
}

fn build_markup_pkg(doc_xml: &str, comments_xml: Option<&str>) -> OoxmlPackage {
    let mut ct = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/>"#
    );
    let root_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let mut doc_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/>"#
    );
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:rFonts w:ascii="Calibri" w:hAnsi="Calibri"/><w:sz w:val="22"/></w:rPr></w:style></w:styles>"#
    );
    let mut entries = vec![
        ("word/document.xml".to_owned(), doc_xml.as_bytes().to_vec()),
        ("word/styles.xml".to_owned(), styles.as_bytes().to_vec()),
    ];
    if let Some(comments) = comments_xml {
        ct.push_str(&format!(
            r#"<Override PartName="/word/comments.xml" ContentType="{CONTENT_TYPE_COMMENTS}"/>"#
        ));
        doc_rels.push_str(&format!(
            r#"<Relationship Id="rId2" Type="{REL_TYPE_COMMENTS}" Target="comments.xml"/>"#
        ));
        entries.push(("word/comments.xml".to_owned(), comments.as_bytes().to_vec()));
    }
    ct.push_str("</Types>");
    doc_rels.push_str("</Relationships>");
    entries.push(("[Content_Types].xml".to_owned(), ct.into_bytes()));
    entries.push(("_rels/.rels".to_owned(), root_rels.into_bytes()));
    entries.push((
        "word/_rels/document.xml.rels".to_owned(),
        doc_rels.into_bytes(),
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

fn body_paras(layout: &crate::DocumentLayout) -> Vec<&ParagraphBox> {
    let mut out = Vec::new();
    for col in layout.pages[0].columns.iter() {
        for blk in col.blocks.iter() {
            if let BlockBox::Paragraph(p) = blk {
                out.push(p.as_ref());
            }
        }
    }
    out
}

fn layout_in_mode(
    pkg: &OoxmlPackage,
    measurer: &ShapedTextMeasurer,
    mode: MarkupViewMode,
) -> crate::model::DocumentLayout {
    layout_document_full(
        pkg,
        measurer,
        None,
        &LayoutOptions {
            markup_mode: mode,
            markup_filter: MarkupFilter::default(),
            ..LayoutOptions::default()
        },
    )
    .expect("layout for mode")
}

fn verify_all_markup_mode(pkg: &OoxmlPackage, measurer: &ShapedTextMeasurer) {
    let all_markup = layout_in_mode(pkg, measurer, MarkupViewMode::AllMarkup);
    let page_all = &all_markup.pages[0];
    let p0_all = body_paras(&all_markup)[0];
    let p1_all = body_paras(&all_markup)[1];
    assert_eq!(
        p0_all.utf16_len,
        "Keep added removed styled".encode_utf16().count() as u32
    );
    assert!(p0_all.lines[0].has_change_bar);
    assert!(p0_all.lines[0].change_bar_author_color.is_some());
    assert!(!p1_all.lines[0].has_change_bar);
    assert!(p0_all.lines[0].runs.iter().any(|r| {
        r.revision_decoration
            .is_some_and(|d| d.kind == RevisionKind::Insertion)
    }));
    assert!(p0_all.lines[0].runs.iter().any(|r| {
        r.revision_decoration
            .is_some_and(|d| d.kind == RevisionKind::Deletion)
    }));
    assert!(p0_all.lines[0].runs.iter().any(|r| {
        r.revision_decoration
            .is_some_and(|d| d.kind == RevisionKind::FormatChange)
    }));
    assert!(!page_all.comment_highlights.is_empty());
    assert!(
        page_all
            .comment_anchors
            .iter()
            .any(|a| a.comment_id == "1" && a.paragraph_id == p0_all.paragraph_id)
    );
    assert!(page_all.author_colors.contains_key("Alice"));
    assert!(page_all.author_colors.contains_key("Bob"));
}

fn verify_simple_and_original_modes(
    pkg: &OoxmlPackage,
    measurer: &ShapedTextMeasurer,
    p0_no: &ParagraphBox,
    clean_font: rocx_fonts::FontKey,
) {
    let simple_markup = layout_in_mode(pkg, measurer, MarkupViewMode::SimpleMarkup);
    let p0_simple = body_paras(&simple_markup)[0];
    assert_eq!(p0_simple.utf16_len, p0_no.utf16_len);
    assert_eq!(p0_simple.lines.len(), p0_no.lines.len());
    assert_eq!(p0_simple.lines[0].runs.len(), p0_no.lines[0].runs.len());
    assert!(p0_simple.lines[0].has_change_bar);
    assert!(
        p0_simple.lines[0]
            .runs
            .iter()
            .all(|r| r.revision_decoration.is_none())
    );
    assert!(
        simple_markup.pages[0]
            .comment_anchors
            .iter()
            .any(|a| a.comment_id == "1")
    );

    let original = layout_in_mode(pkg, measurer, MarkupViewMode::Original);
    let p0_orig = body_paras(&original)[0];
    assert_eq!(
        p0_orig.utf16_len,
        "Keep removed styled".encode_utf16().count() as u32
    );
    assert!(!p0_orig.lines[0].has_change_bar);
    assert!(
        p0_orig.lines[0]
            .runs
            .iter()
            .all(|r| r.revision_decoration.is_none())
    );
    assert!(original.pages[0].comment_highlights.is_empty());
    assert!(original.pages[0].comment_anchors.is_empty());
    let orig_styled_run = p0_orig.lines[0].runs.last().expect("original styled run");
    assert_eq!(orig_styled_run.font_key, clean_font);
    assert!(!orig_styled_run.synthesis.faux_bold);
}

#[test]
fn markup_modes_produce_expected_visible_runs_change_bars_and_original_properties() {
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p>
                    <w:commentRangeStart w:id="1"/>
                    <w:r><w:t xml:space="preserve">Keep </w:t></w:r>
                    <w:ins w:id="10" w:author="Alice"><w:r><w:t xml:space="preserve">added </w:t></w:r></w:ins>
                    <w:del w:id="11" w:author="Bob"><w:r><w:delText xml:space="preserve">removed </w:delText></w:r></w:del>
                    <w:r><w:rPr><w:b/><w:rPrChange w:id="12" w:author="Alice"><w:rPr/></w:rPrChange></w:rPr><w:t>styled</w:t></w:r>
                    <w:commentRangeEnd w:id="1"/>
                    <w:r><w:commentReference w:id="1"/></w:r>
                </w:p>
                <w:p><w:r><w:t>Clean</w:t></w:r></w:p>
            </w:body></w:document>"#
    );
    let comments = format!(
        r#"<w:comments xmlns:w="{WML_NS}"><w:comment w:id="1" w:author="Alice"><w:p><w:r><w:t>Check this</w:t></w:r></w:p></w:comment></w:comments>"#
    );
    let pkg = build_markup_pkg(&doc, Some(&comments));
    let measurer = bundled_measurer();

    let no_markup = layout_in_mode(&pkg, &measurer, MarkupViewMode::NoMarkup);
    let p0_no = body_paras(&no_markup)[0];
    let p1_no = body_paras(&no_markup)[1];
    assert!(no_markup.pages[0].comment_highlights.is_empty());
    assert!(no_markup.pages[0].comment_anchors.is_empty());
    assert!(no_markup.pages[0].author_colors.is_empty());
    assert!(!p0_no.lines[0].has_change_bar);
    assert_eq!(p0_no.lines[0].change_bar_author_color, None);
    assert!(
        p0_no.lines[0]
            .runs
            .iter()
            .all(|r| r.revision_decoration.is_none())
    );
    let no_bold_font = p0_no.lines[0].runs.last().expect("styled run").font_key;
    let clean_font = p1_no.lines[0].runs[0].font_key;
    assert_ne!(no_bold_font, clean_font);

    verify_all_markup_mode(&pkg, &measurer);
    verify_simple_and_original_modes(&pkg, &measurer, p0_no, clean_font);
}

#[test]
fn point_and_range_comments_both_emit_highlights_and_anchors() {
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p>
                    <w:commentRangeStart w:id="1"/>
                    <w:r><w:t xml:space="preserve">Range </w:t></w:r>
                    <w:commentRangeEnd w:id="1"/>
                    <w:r><w:commentReference w:id="1"/></w:r>
                    <w:r><w:t xml:space="preserve">and </w:t></w:r>
                    <w:commentRangeStart w:id="2"/>
                    <w:commentRangeEnd w:id="2"/>
                    <w:r><w:commentReference w:id="2"/></w:r>
                    <w:r><w:t>point</w:t></w:r>
                </w:p>
            </w:body></w:document>"#
    );
    let comments = format!(
        r#"<w:comments xmlns:w="{WML_NS}">
                <w:comment w:id="1" w:author="Alice"><w:p><w:r><w:t>Range note</w:t></w:r></w:p></w:comment>
                <w:comment w:id="2" w:author="Bob"><w:p><w:r><w:t>Point note</w:t></w:r></w:p></w:comment>
            </w:comments>"#
    );
    let pkg = build_markup_pkg(&doc, Some(&comments));
    let measurer = bundled_measurer();

    for mode in [MarkupViewMode::SimpleMarkup, MarkupViewMode::AllMarkup] {
        let layout = layout_in_mode(&pkg, &measurer, mode);
        let page = &layout.pages[0];
        for cid in ["1", "2"] {
            let hl = page
                .comment_highlights
                .iter()
                .find(|h| h.comment_id == cid)
                .unwrap_or_else(|| panic!("missing highlight for comment {cid} in {mode:?}"));
            assert!(hl.width_pt > 0.0 && hl.height_pt > 0.0);
            assert!(
                page.comment_anchors.iter().any(|a| a.comment_id == cid),
                "missing anchor for comment {cid} in {mode:?}"
            );
        }
    }

    for mode in [MarkupViewMode::NoMarkup, MarkupViewMode::Original] {
        let layout = layout_in_mode(&pkg, &measurer, mode);
        assert!(layout.pages[0].comment_highlights.is_empty());
        assert!(layout.pages[0].comment_anchors.is_empty());
    }
}

#[test]
fn all_markup_hit_test_and_caret_align_with_projected_utf16_surrogates() {
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p>
                    <w:r><w:t>😀</w:t><w:tab/></w:r>
                    <w:del w:id="1" w:author="Bob"><w:r><w:delText>old</w:delText></w:r></w:del>
                    <w:ins w:id="2" w:author="Alice"><w:r><w:t>new😀</w:t><w:br/></w:r></w:ins>
                    <w:r><w:t>end</w:t></w:r>
                </w:p>
            </w:body></w:document>"#
    );
    let pkg = build_markup_pkg(&doc, None);
    let measurer = bundled_measurer();
    let layout = layout_document_full(
        &pkg,
        &measurer,
        None,
        &LayoutOptions {
            markup_mode: MarkupViewMode::AllMarkup,
            markup_filter: MarkupFilter::default(),
            ..LayoutOptions::default()
        },
    )
    .expect("all markup layout");

    let body = pkg
        .main_part()
        .root
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("body"))
        .expect("body");
    let para_el = find_wml_child(body, "p").expect("p");
    let projected = project_paragraph_for_markup_mode(
        para_el,
        MarkupViewMode::AllMarkup,
        &MarkupFilter::default(),
    );
    assert_eq!(projected.text, "😀\toldnew😀\nend");
    let expected_len = projected.text.encode_utf16().count() as u32;

    let p = body_paras(&layout)[0];
    assert_eq!(p.utf16_len, expected_len);
    assert_eq!(p.lines.len(), 2);

    // Verify valid UTF-16 caret offsets:
    // "😀" (0..2), "\t" (2..3), "old" (3..6), "new" (6..9), "😀" (9..11), "\n" (11..12), "end" (12..15)
    let line0_offsets = [0u32, 2, 3, 6, 9, 11];
    let mut prev_x = -1.0_f64;
    for off in line0_offsets {
        let caret = caret_at(
            &layout,
            &CaretPosition {
                part_id: p.part_id.clone(),
                paragraph_id: p.paragraph_id,
                utf16_offset: off,
            },
        )
        .expect("caret on line 0");
        assert!(
            caret.x_pt >= prev_x,
            "caret X decreased at {off}: {} < {prev_x}",
            caret.x_pt
        );
        prev_x = caret.x_pt;
    }

    let caret_line1 = caret_at(
        &layout,
        &CaretPosition {
            part_id: p.part_id.clone(),
            paragraph_id: p.paragraph_id,
            utf16_offset: 12,
        },
    )
    .expect("caret on line 1");
    assert!(caret_line1.y_pt >= p.lines[1].rect.y0 - 0.1);

    // Hit-testing leading/trailing edges of surrogate emoji and runs must never land inside a surrogate pair.
    let emoji_run = &p.lines[0].runs[0];
    let emoji_mid_y = (p.lines[0].rect.y0 + p.lines[0].rect.y1) * 0.5;
    let hit_emoji_lead = hit_test(
        &layout,
        0,
        Point::new(emoji_run.x_pt + emoji_run.width_pt * 0.2, emoji_mid_y),
        HitTestScope::Body,
    )
    .expect("hit emoji lead");
    assert_eq!(hit_emoji_lead.position.utf16_offset, 0);

    let hit_emoji_trail = hit_test(
        &layout,
        0,
        Point::new(emoji_run.x_pt + emoji_run.width_pt * 0.8, emoji_mid_y),
        HitTestScope::Body,
    )
    .expect("hit emoji trail");
    assert_eq!(hit_emoji_trail.position.utf16_offset, 2);

    let del_run = p.lines[0]
        .runs
        .iter()
        .find(|r| {
            r.revision_decoration
                .is_some_and(|d| d.kind == RevisionKind::Deletion)
        })
        .expect("del run");
    let hit_del_lead = hit_test(
        &layout,
        0,
        Point::new(del_run.x_pt + 0.2, emoji_mid_y),
        HitTestScope::Body,
    )
    .expect("hit del lead");
    assert_eq!(hit_del_lead.position.utf16_offset, 3);

    let ins_run = p.lines[0]
        .runs
        .iter()
        .find(|r| {
            r.revision_decoration
                .is_some_and(|d| d.kind == RevisionKind::Insertion)
        })
        .expect("ins run");
    let ins_emoji_glyph = ins_run.glyphs.last().expect("ins emoji glyph");
    let hit_ins_emoji_trail = hit_test(
        &layout,
        0,
        Point::new(
            f64::from(ins_emoji_glyph.x_pt) + f64::from(ins_emoji_glyph.advance_pt) * 0.85,
            emoji_mid_y,
        ),
        HitTestScope::Body,
    )
    .expect("hit ins emoji trail");
    assert_eq!(hit_ins_emoji_trail.position.utf16_offset, 11);

    let end_run = &p.lines[1].runs[0];
    let line1_mid_y = (p.lines[1].rect.y0 + p.lines[1].rect.y1) * 0.5;
    let hit_end = hit_test(
        &layout,
        0,
        Point::new(end_run.x_pt + end_run.width_pt - 0.1, line1_mid_y),
        HitTestScope::Body,
    )
    .expect("hit end");
    assert_eq!(hit_end.position.utf16_offset, expected_len);
}

#[test]
fn alignments_spacing_indents_tabs_and_line_breaks_cover_edge_cases() {
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:rFonts w:ascii="Calibri" w:hAnsi="Calibri"/><w:sz w:val="22"/></w:rPr></w:style></w:styles>"#
    );
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p><w:pPr><w:jc w:val="center"/></w:pPr><w:r><w:t>Centered</w:t></w:r></w:p>
                <w:p><w:pPr><w:jc w:val="right"/></w:pPr><w:r><w:t>Right</w:t></w:r></w:p>
                <w:p><w:pPr><w:jc w:val="both"/></w:pPr><w:r><w:t>SingleTokenJustify</w:t></w:r></w:p>
                <w:p><w:pPr><w:jc w:val="distribute"/><w:spacing w:line="300" w:lineRule="exact"/></w:pPr><w:r><w:t>Distribute spacing text</w:t></w:r></w:p>
                <w:p><w:pPr><w:spacing w:line="400" w:lineRule="atLeast"/><w:ind w:left="99999" w:right="99999" w:hanging="720"/></w:pPr><w:r><w:t>Extreme indent fallback</w:t></w:r></w:p>
                <w:p><w:pPr><w:tabs>
                    <w:tab w:val="left" w:pos="720" w:leader="dot"/>
                    <w:tab w:val="center" w:pos="2160" w:leader="hyphen"/>
                    <w:tab w:val="right" w:pos="3600" w:leader="underscore"/>
                    <w:tab w:val="decimal" w:pos="4320"/>
                    <w:tab w:val="bar" w:pos="5040"/>
                    <w:tab w:val="clear" w:pos="720"/>
                </w:tabs></w:pPr><w:r><w:tab/><w:t>12.34</w:t><w:tab/><w:t>R</w:t></w:r></w:p>
                <w:p><w:r><w:t>Before&#x00A0;NBSP&#x00AD;soft</w:t><w:br w:type="textWrapping" w:clear="all"/><w:t>AfterClear</w:t><w:cr/><w:t>Superlongunbreakabletoken0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789</w:t></w:r></w:p>
                <w:p><w:r><w:t>PreCol</w:t><w:br w:type="column"/><w:t>PostCol</w:t><w:br w:type="page"/><w:t>PageTwo</w:t></w:r></w:p>
                <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
            </w:body></w:document>"#
    );
    let pkg = crate::tests::build_test_pkg(&doc, &styles, &settings, None, None);
    let measurer = bundled_measurer();
    let layout =
        layout_document_full(&pkg, &measurer, None, &LayoutOptions::default()).expect("layout");
    assert!(layout.pages.len() >= 2);
    let p0 = body_paras(&layout);
    assert!(p0.len() >= 5);
    assert!(p0[0].lines[0].rect.x0 > p0[0].content_rect.x0);
    assert!(p0[1].lines[0].rect.x0 > p0[0].lines[0].rect.x0);
    assert!(!p0[5].lines[0].tab_leaders.is_empty());
}

#[test]
fn multicolumn_keep_rules_borders_shading_and_inline_omml_layout() {
    let m_ns = rocx_store::OMML_NS;
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:rFonts w:ascii="Calibri" w:hAnsi="Calibri"/><w:sz w:val="22"/></w:rPr></w:style></w:styles>"#
    );
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let mut fillers = String::new();
    for idx in 0..38 {
        fillers.push_str(&format!(
            "<w:p><w:r><w:t>Column filler {idx}</w:t></w:r></w:p>"
        ));
    }
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:m="{m_ns}"><w:body>
                <w:p><w:pPr><w:pBdr><w:top w:val="single" w:sz="6" w:color="112233"/><w:bottom w:val="single" w:sz="6" w:color="112233"/></w:pBdr><w:shd w:val="clear" w:fill="EFEFEF"/></w:pPr><w:r><w:t>Boxed </w:t></w:r><m:oMath><m:f><m:num><m:r><m:t>x</m:t></m:r></m:num><m:den><m:r><m:t>y</m:t></m:r></m:den></m:f></m:oMath></w:p>
                {fillers}
                <w:p><w:pPr><w:keepNext/><w:keepLines/><w:widowControl w:val="1"/></w:pPr><w:r><w:t>Heading stays attached line one and line two</w:t></w:r></w:p>
                <w:p><w:pPr><w:pageBreakBefore/></w:pPr><w:r><w:t>Forced new page</w:t></w:r></w:p>
                <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/><w:cols w:num="2" w:sep="1" w:space="720"/></w:sectPr>
            </w:body></w:document>"#
    );
    let pkg = crate::tests::build_test_pkg(&doc, &styles, &settings, None, None);
    let measurer = bundled_measurer();
    let layout =
        layout_document_full(&pkg, &measurer, None, &LayoutOptions::default()).expect("layout");
    assert!(layout.pages.len() >= 2);
    assert_eq!(layout.pages[0].columns.len(), 2);
    assert!(!layout.pages[0].column_separators.is_empty());
    let first_p = body_paras(&layout)[0];
    assert!(!first_p.borders.is_empty());
    assert!(!first_p.shadings.is_empty());
}

#[test]
fn formatting_marks_record_spaces_tabs_breaks_and_pilcrow_without_shifting_geometry() {
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:rFonts w:ascii="Calibri" w:hAnsi="Calibri"/><w:sz w:val="22"/></w:rPr></w:style></w:styles>"#
    );
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p><w:r><w:t xml:space="preserve">a b</w:t><w:tab/><w:t>c&#x00A0;d</w:t><w:br/></w:r></w:p>
                <w:p><w:r><w:t>Second&#x200F;para</w:t></w:r></w:p>
                <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
            </w:body></w:document>"#
    );
    let pkg = crate::tests::build_test_pkg(&doc, &styles, &settings, None, None);
    let measurer = bundled_measurer();
    let full =
        layout_document_full(&pkg, &measurer, None, &LayoutOptions::default()).expect("full");
    let mut cache = crate::IncrementalLayoutCache::new();
    let inc = crate::layout_document_incremental(
        &pkg,
        &measurer,
        None,
        &LayoutOptions::default(),
        &mut cache,
        None,
    )
    .expect("incremental");
    assert_eq!(full.layout_hash(), inc.layout_hash());

    let paras = body_paras(&full);
    assert_eq!(paras.len(), 2);
    let line0 = &paras[0].lines[0];
    let kinds: Vec<crate::FormattingMarkKind> =
        line0.formatting_marks.iter().map(|m| m.kind).collect();
    assert_eq!(
        kinds,
        vec![
            crate::FormattingMarkKind::Space,
            crate::FormattingMarkKind::Tab,
            crate::FormattingMarkKind::NonBreakingSpace,
            crate::FormattingMarkKind::LineBreak,
            crate::FormattingMarkKind::ParagraphMark,
        ]
    );
    let mut prev_x = f64::NEG_INFINITY;
    for mark in line0.formatting_marks.iter() {
        assert!(
            mark.x_pt >= prev_x,
            "formatting mark x_pt decreased: {} < {prev_x}",
            mark.x_pt
        );
        assert!(
            mark.x_pt >= line0.rect.x0 - 1e-6 && mark.x_pt <= line0.rect.x1 + 1e-6,
            "formatting mark x_pt {} outside line bounds [{}, {}]",
            mark.x_pt,
            line0.rect.x0,
            line0.rect.x1
        );
        prev_x = mark.x_pt;
    }

    let line1 = &paras[1].lines[0];
    assert!(
        line1
            .formatting_marks
            .iter()
            .any(|m| m.kind == crate::FormattingMarkKind::BidiControl)
    );
    assert_eq!(
        line1.formatting_marks.last().map(|m| m.kind),
        Some(crate::FormattingMarkKind::ParagraphMark)
    );
}

#[test]
fn formatting_marks_record_breaks_bidi_elements_alignment_and_table_shifts() {
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p>
                    <w:pPr><w:jc w:val="center"/></w:pPr>
                    <w:dir w:val="rtl"><w:r><w:t xml:space="preserve">alpha beta</w:t></w:r></w:dir>
                    <w:bdo w:val="rtl"><w:r><w:t>xyz</w:t></w:r></w:bdo>
                    <w:r><w:br w:type="page"/></w:r>
                </w:p>
                <w:p/>
                <w:p>
                    <w:pPr>
                        <w:jc w:val="both"/>
                        <w:sectPr><w:pgSz w:w="12240" w:h="15840"/></w:sectPr>
                    </w:pPr>
                    <w:r><w:t xml:space="preserve">one two three four five six seven eight nine ten eleven twelve</w:t></w:r>
                </w:p>
                <w:tbl>
                    <w:tblPr><w:tblW w:w="5760" w:type="dxa"/></w:tblPr>
                    <w:tblGrid><w:gridCol w:w="5760"/></w:tblGrid>
                    <w:tr><w:tc>
                        <w:tcPr><w:tcW w:w="5760" w:type="dxa"/></w:tcPr>
                        <w:p><w:r><w:t xml:space="preserve">cell&#x00A0;text</w:t></w:r></w:p>
                    </w:tc></w:tr>
                </w:tbl>
                <w:p><w:r><w:t>tail</w:t></w:r></w:p>
                <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
            </w:body></w:document>"#
    );
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:rFonts w:ascii="Calibri" w:hAnsi="Calibri"/><w:sz w:val="22"/></w:rPr></w:style></w:styles>"#
    );
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let pkg = crate::tests::build_test_pkg(&doc, &styles, &settings, None, None);
    let measurer = bundled_measurer();
    let full =
        layout_document_full(&pkg, &measurer, None, &LayoutOptions::default()).expect("layout");
    let mut cache = crate::IncrementalLayoutCache::new();
    let inc = crate::layout_document_incremental(
        &pkg,
        &measurer,
        None,
        &LayoutOptions::default(),
        &mut cache,
        None,
    )
    .expect("incremental");
    assert_eq!(full.layout_hash(), inc.layout_hash());

    let all_marks: Vec<_> = full
        .pages
        .iter()
        .flat_map(|p| p.columns.iter())
        .flat_map(|c| c.blocks.iter())
        .filter_map(|b| match b {
            crate::BlockBox::Paragraph(p) => Some(p),
            crate::BlockBox::Table(_) | crate::BlockBox::SubDocument(_) => None,
        })
        .collect();

    // Empty paragraph retains `lines.is_empty()` invariant.
    assert!(all_marks.iter().any(|p| p.lines.is_empty()));

    // Centered paragraph with `<w:dir>`, `<w:bdo>`, and `<w:br w:type="page"/>` records BidiControl & PageBreak.
    let centered_line = &all_marks[0].lines[0];
    assert!(
        centered_line
            .formatting_marks
            .iter()
            .any(|m| m.kind == crate::FormattingMarkKind::BidiControl)
    );
    assert!(
        centered_line
            .formatting_marks
            .iter()
            .any(|m| m.kind == crate::FormattingMarkKind::PageBreak)
    );
    assert!(centered_line.formatting_marks.iter().all(|m| {
        m.x_pt.is_finite() && m.baseline_y_pt.is_finite() && m.x_pt >= centered_line.rect.x0 - 1.0
    }));

    // Section-break paragraph ends its last line with `SectionBreak`.
    let sec_para = all_marks
        .iter()
        .find(|p| {
            p.lines.iter().any(|l| {
                l.formatting_marks
                    .iter()
                    .any(|m| m.kind == crate::FormattingMarkKind::SectionBreak)
            })
        })
        .expect("section break paragraph");
    let last_line = sec_para.lines.last().expect("last line");
    assert!(
        last_line
            .formatting_marks
            .iter()
            .any(|m| m.kind == crate::FormattingMarkKind::ParagraphMark)
    );

    // Table cell paragraph (`shift_line_contents_xy`) keeps formatting mark coordinates shifted into the cell rect.
    let table = full
        .pages
        .iter()
        .flat_map(|p| p.columns.iter())
        .flat_map(|c| c.blocks.iter())
        .find_map(|b| match b {
            crate::BlockBox::Table(t) => Some(t),
            crate::BlockBox::Paragraph(_) | crate::BlockBox::SubDocument(_) => None,
        })
        .expect("table");
    let crate::BlockBox::Paragraph(cell_p) = &table.rows[0].cells[0].blocks[0] else {
        panic!("expected cell paragraph");
    };
    let cell_line = &cell_p.lines[0];
    assert!(
        cell_line
            .formatting_marks
            .iter()
            .any(|m| m.kind == crate::FormattingMarkKind::NonBreakingSpace)
    );
    for m in cell_line.formatting_marks.iter() {
        assert!(m.baseline_y_pt >= cell_line.rect.y0 && m.baseline_y_pt <= cell_line.rect.y1);
        assert!(m.x_pt >= cell_line.rect.x0 - 1.0 && m.x_pt <= cell_line.rect.x1 + 2.0);
    }
}

#[test]
fn ieee_citations_in_footnotes_endnotes_and_textboxes_settle_across_two_passes() {
    use rocx_fonts::script::FontFallbackSpec;
    use rocx_fonts::{ShapingOptions, TextMeasurer};
    use unicode_script::Script;

    fn shape_ids(measurer: &ShapedTextMeasurer, text: &str, font_size_pt: f32) -> Vec<u32> {
        let spec = FontFallbackSpec {
            ascii: Some("Calibri"),
            h_ansi: Some("Calibri"),
            east_asia: None,
            cs: None,
            hint: None,
        };
        let opts = ShapingOptions {
            font_size_pt: f64::from(font_size_pt),
            ..ShapingOptions::default()
        };
        measurer
            .shape_text(text, &spec, false, Script::Latin, &opts)
            .unwrap()
            .glyphs
            .iter()
            .map(|g| g.glyph_id)
            .collect()
    }

    fn collect_field_runs_glyphs(p: &ParagraphBox) -> Vec<(f32, Vec<u32>)> {
        let mut out = Vec::new();
        for line in p.lines.iter() {
            for sp in line.spacers.iter() {
                if let crate::model::InlineSpacerKind::InlineDrawing(Some(db)) = &sp.kind {
                    for blk in db.textbox_blocks.iter() {
                        if let BlockBox::Paragraph(tp) = blk {
                            out.extend(collect_field_runs_glyphs(tp));
                        }
                    }
                }
            }
            for run in line.runs.iter() {
                if run.kind == crate::model::PositionedRunKind::FieldResult {
                    out.push((
                        run.font_size_pt,
                        run.glyphs.iter().map(|g| g.glyph_id).collect(),
                    ));
                }
            }
        }
        out
    }

    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}"
                xmlns:wp="http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing"
                xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"
                xmlns:wps="http://schemas.microsoft.com/office/word/2010/wordprocessingShape">
                <w:body>
                    <w:p>
                        <w:r><w:drawing><wp:inline>
                            <wp:extent cx="1828800" cy="457200"/>
                            <wp:docPr id="1" name="TbxCite"/>
                            <a:graphic><a:graphicData uri="http://schemas.microsoft.com/office/word/2010/wordprocessingShape">
                                <wps:wsp>
                                    <wps:cNvSpPr/>
                                    <wps:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="1828800" cy="457200"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></wps:spPr>
                                    <wps:txbx><w:txbxContent>
                                        <w:p>
                                            <w:r><w:t xml:space="preserve">Tbx </w:t></w:r>
                                            <w:r><w:fldChar w:fldCharType="begin"/></w:r>
                                            <w:r><w:instrText xml:space="preserve"> CITATION Tbx1 \l 1033 </w:instrText></w:r>
                                            <w:r><w:fldChar w:fldCharType="separate"/></w:r>
                                            <w:r><w:t>(stale)</w:t></w:r>
                                            <w:r><w:fldChar w:fldCharType="end"/></w:r>
                                        </w:p>
                                    </w:txbxContent></wps:txbx>
                                    <wps:bodyPr lIns="0" tIns="0" rIns="0" bIns="0"/>
                                </wps:wsp>
                            </a:graphicData></a:graphic>
                        </wp:inline></w:drawing></w:r>
                        <w:r><w:t xml:space="preserve"> Body </w:t></w:r>
                        <w:r><w:fldChar w:fldCharType="begin"/></w:r>
                        <w:r><w:instrText xml:space="preserve"> CITATION Body2 \l 1033 </w:instrText></w:r>
                        <w:r><w:fldChar w:fldCharType="separate"/></w:r>
                        <w:r><w:t>(stale)</w:t></w:r>
                        <w:r><w:fldChar w:fldCharType="end"/></w:r>
                    </w:p>
                    <w:p>
                        <w:r><w:t>Notes</w:t><w:footnoteReference w:id="1"/><w:endnoteReference w:id="1"/></w:r>
                    </w:p>
                    <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
                </w:body>
            </w:document>"#
    );
    let footnotes_xml = format!(
        r#"<w:footnotes xmlns:w="{WML_NS}">
                <w:footnote w:type="separator" w:id="-1"><w:p><w:r><w:separator/></w:r></w:p></w:footnote>
                <w:footnote w:id="1"><w:p>
                    <w:r><w:footnoteRef/><w:t xml:space="preserve"> Fn </w:t></w:r>
                    <w:r><w:fldChar w:fldCharType="begin"/></w:r>
                    <w:r><w:instrText xml:space="preserve"> CITATION Foot3 \l 1033 </w:instrText></w:r>
                    <w:r><w:fldChar w:fldCharType="separate"/></w:r>
                    <w:r><w:t>(stale)</w:t></w:r>
                    <w:r><w:fldChar w:fldCharType="end"/></w:r>
                </w:p></w:footnote>
            </w:footnotes>"#
    );
    let endnotes_xml = format!(
        r#"<w:endnotes xmlns:w="{WML_NS}">
                <w:endnote w:type="separator" w:id="-1"><w:p><w:r><w:separator/></w:r></w:p></w:endnote>
                <w:endnote w:id="1"><w:p>
                    <w:r><w:endnoteRef/><w:t xml:space="preserve"> En </w:t></w:r>
                    <w:r><w:fldChar w:fldCharType="begin"/></w:r>
                    <w:r><w:instrText xml:space="preserve"> CITATION End4 \l 1033 </w:instrText></w:r>
                    <w:r><w:fldChar w:fldCharType="separate"/></w:r>
                    <w:r><w:t>(stale)</w:t></w:r>
                    <w:r><w:fldChar w:fldCharType="end"/></w:r>
                </w:p></w:endnote>
            </w:endnotes>"#
    );
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:rFonts w:ascii="Calibri" w:hAnsi="Calibri"/><w:sz w:val="22"/></w:rPr></w:style></w:styles>"#
    );
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let extras = [
        crate::tests::ExtraTestPart {
            part_path: "word/footnotes.xml",
            content_type: rocx_store::CONTENT_TYPE_FOOTNOTES,
            rel_id: "rIdFn",
            rel_type: rocx_store::REL_TYPE_FOOTNOTES,
            target: "footnotes.xml",
            xml: &footnotes_xml,
        },
        crate::tests::ExtraTestPart {
            part_path: "word/endnotes.xml",
            content_type: rocx_store::CONTENT_TYPE_ENDNOTES,
            rel_id: "rIdEn",
            rel_type: rocx_store::REL_TYPE_ENDNOTES,
            target: "endnotes.xml",
            xml: &endnotes_xml,
        },
    ];
    let mut pkg =
        crate::tests::build_test_pkg_extra(&doc_xml, &styles, &settings, None, None, &extras);
    let mut bib = rocx_store::BibliographyStore {
        selected_style: rocx_contracts::CitationStyle::Ieee,
        ..rocx_store::BibliographyStore::default()
    };
    for (tag, title) in [
        ("Tbx1", "Textbox Ref"),
        ("Body2", "Body Ref"),
        ("Foot3", "Footnote Ref"),
        ("End4", "Endnote Ref"),
    ] {
        bib.sources.insert(
            tag.to_owned(),
            rocx_store::BibSource {
                tag: tag.to_owned(),
                source_type: rocx_store::BibSourceType::Book,
                title: title.to_owned(),
                year: "2024".to_owned(),
                ..rocx_store::BibSource::default()
            },
        );
    }
    rocx_store::write_bibliography_to_package(&mut pkg, &bib).unwrap();

    let measurer = bundled_measurer();
    let layout = layout_document_full(&pkg, &measurer, None, &LayoutOptions::default()).unwrap();
    assert_eq!(
        layout.cited_tags.as_ref(),
        &["Tbx1", "Body2", "Foot3", "End4"]
    );

    let p0 = &layout.pages[0];
    let BlockBox::Paragraph(body_p0) = &p0.columns[0].blocks[0] else {
        panic!("expected body paragraph 0");
    };
    let body_fields = collect_field_runs_glyphs(body_p0);
    assert_eq!(
        body_fields.len(),
        2,
        "expected textbox + body citation fields"
    );
    assert_eq!(
        body_fields[0].1,
        shape_ids(&measurer, "[1]", body_fields[0].0)
    );
    assert_eq!(
        body_fields[1].1,
        shape_ids(&measurer, "[2]", body_fields[1].0)
    );

    let fn_fields: Vec<_> = p0
        .footnotes
        .iter()
        .filter_map(|b| match b {
            BlockBox::Paragraph(p) => Some(collect_field_runs_glyphs(p)),
            BlockBox::Table(_) | BlockBox::SubDocument(_) => None,
        })
        .flatten()
        .collect();
    assert_eq!(fn_fields.len(), 1);
    assert_eq!(fn_fields[0].1, shape_ids(&measurer, "[3]", fn_fields[0].0));

    let en_fields: Vec<_> = p0
        .endnotes
        .iter()
        .filter_map(|b| match b {
            BlockBox::Paragraph(p) => Some(collect_field_runs_glyphs(p)),
            BlockBox::Table(_) | BlockBox::SubDocument(_) => None,
        })
        .flatten()
        .collect();
    assert_eq!(en_fields.len(), 1);
    assert_eq!(en_fields[0].1, shape_ids(&measurer, "[4]", en_fields[0].0));
}

#[test]
fn master_subdoc_placeholder_lays_out_deterministically_with_d12_parity() {
    use rocx_store::{LifecycleOp, TransactionOptions, TreeDocOp, TreePackageStore};

    let mut store = TreePackageStore::new(OoxmlPackage::new_blank());
    let first_p = store.body().index().paragraphs()[0];
    store
        .transact_story(
            rocx_store::StoryScope::Body,
            [TreeDocOp::InsertText {
                paragraph_id: first_p,
                offset: 0,
                text: "Master Title".to_owned(),
            }],
            TransactionOptions::interactive(),
        )
        .unwrap();
    store
        .apply_lifecycle_op(
            &LifecycleOp::InsertSubDocument {
                insert_after_block_id: Some(first_p),
                target_path: "chapters/ch1.docx".to_owned(),
            },
            TransactionOptions::interactive(),
        )
        .unwrap();

    let measurer = bundled_measurer();
    let mut cache = crate::IncrementalLayoutCache::new();
    let opts = LayoutOptions::default();
    let full_1 = layout_document_full(store.package(), &measurer, None, &opts).unwrap();
    let inc_1 = crate::layout_document_incremental(
        store.package(),
        &measurer,
        None,
        &opts,
        &mut cache,
        None,
    )
    .unwrap();
    assert_eq!(full_1.pages.len(), 1);
    assert_eq!(
        full_1.pages[0].content_hash(),
        inc_1.pages[0].content_hash()
    );

    let subdoc_box = full_1.pages[0].columns[0]
        .blocks
        .iter()
        .find_map(|b| match b {
            BlockBox::SubDocument(s) => Some(s),
            _ => None,
        })
        .expect("expected laid-out SubDocumentBox placeholder");
    assert_eq!(subdoc_box.target_path, "chapters/ch1.docx");
    assert!(subdoc_box.rect.height() >= 24.0);
    assert!(subdoc_box.rect.width() >= 100.0);

    let change = store
        .transact_story(
            rocx_store::StoryScope::Body,
            [TreeDocOp::InsertText {
                paragraph_id: first_p,
                offset: 12,
                text: " Edited".to_owned(),
            }],
            TransactionOptions::interactive(),
        )
        .unwrap();
    let full_2 = layout_document_full(store.package(), &measurer, None, &opts).unwrap();
    let inc_2 = crate::layout_document_incremental(
        store.package(),
        &measurer,
        None,
        &opts,
        &mut cache,
        Some(&change),
    )
    .unwrap();
    assert_eq!(
        full_2.pages[0].content_hash(),
        inc_2.pages[0].content_hash()
    );
}

#[test]
fn word_spacing_control_desired_pct_scales_spaces_and_justified_min_max_clamps() {
    use rocx_contracts::{HyphenationSettings, WordSpacingControl};
    use rocx_store::{LifecycleOp, TransactionOptions, TreePackageStore};

    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:rFonts w:ascii="Calibri" w:hAnsi="Calibri"/><w:sz w:val="22"/></w:rPr></w:style></w:styles>"#
    );
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let tokens = vec!["o"; 33].join(" ");
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p><w:r><w:t xml:space="preserve">alpha beta gamma delta</w:t></w:r></w:p>
                <w:p><w:pPr><w:jc w:val="both"/></w:pPr><w:r><w:t xml:space="preserve">alpha beta gamma delta</w:t></w:r></w:p>
                <w:p><w:pPr><w:jc w:val="both"/></w:pPr><w:r><w:t xml:space="preserve">{tokens}</w:t></w:r></w:p>
                <w:sectPr><w:pgSz w:w="3400" w:h="15840"/><w:pgMar w:top="720" w:right="360" w:bottom="720" w:left="360"/></w:sectPr>
            </w:body></w:document>"#
    );
    let pkg = crate::tests::build_test_pkg_extra(&doc, &styles, &settings, None, None, &[]);
    let measurer = bundled_measurer();
    let mut store = TreePackageStore::new(pkg);

    let default_layout =
        layout_document_full(store.package(), &measurer, None, &LayoutOptions::default())
            .expect("default");
    let scaled = HyphenationSettings {
        word_spacing: WordSpacingControl {
            enabled: true,
            min_pct: 70,
            desired_pct: 140,
            max_pct: 160,
        },
        ..HyphenationSettings::default()
    };
    store
        .apply_lifecycle_op(
            &LifecycleOp::SetHyphenationSettings(scaled),
            TransactionOptions::interactive(),
        )
        .expect("set word spacing");
    let ws_layout =
        layout_document_full(store.package(), &measurer, None, &LayoutOptions::default())
            .expect("scaled");

    let BlockBox::Paragraph(def_left) = &default_layout.pages[0].columns[0].blocks[0] else {
        panic!("p0");
    };
    let BlockBox::Paragraph(ws_left) = &ws_layout.pages[0].columns[0].blocks[0] else {
        panic!("p0 ws");
    };
    assert!(
        (ws_left.lines[0].runs[0].width_pt - def_left.lines[0].runs[0].width_pt).abs() < 1e-6,
        "Left-aligned paragraph must ignore WordSpacingControl"
    );

    let BlockBox::Paragraph(def_just_last) = &default_layout.pages[0].columns[0].blocks[1] else {
        panic!("p1");
    };
    let BlockBox::Paragraph(ws_just_last) = &ws_layout.pages[0].columns[0].blocks[1] else {
        panic!("p1 ws");
    };
    assert!(
        ws_just_last.lines[0].runs[0].width_pt > def_just_last.lines[0].runs[0].width_pt + 0.5,
        "desired_pct=140 must widen justified word spaces"
    );
    assert_ne!(default_layout.layout_hash(), ws_layout.layout_hash());

    // Justified shrink branch: MultiLine layout shrinks word spaces down to min_pct=60 when enabled,
    // while min_pct=98 rejects that tighter packing; also verify compute_justified_space_extra bounds.
    let shrink_opts = LayoutOptions {
        paragraph_composer: Some(rocx_contracts::ParagraphComposerMode::MultiLine),
        ..LayoutOptions::default()
    };

    let tight_min = HyphenationSettings {
        word_spacing: WordSpacingControl {
            enabled: true,
            min_pct: 98,
            desired_pct: 100,
            max_pct: 133,
        },
        ..HyphenationSettings::default()
    };
    store
        .apply_lifecycle_op(
            &LifecycleOp::SetHyphenationSettings(tight_min),
            TransactionOptions::interactive(),
        )
        .expect("set tight min_pct");
    let tight_ml =
        layout_document_full(store.package(), &measurer, None, &shrink_opts).expect("tight ml");

    let allow_shrink_cfg = HyphenationSettings {
        word_spacing: WordSpacingControl {
            enabled: true,
            min_pct: 60,
            desired_pct: 100,
            max_pct: 133,
        },
        ..HyphenationSettings::default()
    };
    store
        .apply_lifecycle_op(
            &LifecycleOp::SetHyphenationSettings(allow_shrink_cfg),
            TransactionOptions::interactive(),
        )
        .expect("set min_pct=60");
    let shrunk_ml =
        layout_document_full(store.package(), &measurer, None, &shrink_opts).expect("shrunk ml");

    let BlockBox::Paragraph(p_tight) = &tight_ml.pages[0].columns[0].blocks[2] else {
        panic!("p2 tight");
    };
    let BlockBox::Paragraph(p_shrunk) = &shrunk_ml.pages[0].columns[0].blocks[2] else {
        panic!("p2 shrunk");
    };
    assert!(
        p_shrunk.lines.len() < p_tight.lines.len()
            && p_shrunk.lines[0].utf16_end > p_tight.lines[0].utf16_end,
        "allowing min_pct=60 shrink in MultiLine must pack more tokens onto line 0 ({} vs {}) and reduce line count ({} vs {})",
        p_shrunk.lines[0].utf16_end,
        p_tight.lines[0].utf16_end,
        p_shrunk.lines.len(),
        p_tight.lines.len(),
    );
    // Line 0 in p_shrunk must compress inter-word space deltas strictly tighter than p_tight.
    let shrunk_l0_run = &p_shrunk.lines[0].runs[0];
    let tight_l0_run = &p_tight.lines[0].runs[0];
    let min_gap = |run: &crate::model::PositionedRun| {
        run.glyphs
            .windows(2)
            .map(|w| w[1].x_pt - w[0].x_pt)
            .fold(f32::INFINITY, f32::min)
    };
    assert!(
        min_gap(shrunk_l0_run) < min_gap(tight_l0_run) - 0.1
            && tight_l0_run.glyphs.len() < shrunk_l0_run.glyphs.len(),
        "MultiLine shrink must compress space gaps on line 0 ({} vs {})",
        min_gap(shrunk_l0_run),
        min_gap(tight_l0_run),
    );

    use super::{LineAlignSpec, compute_justified_space_extra};
    use crate::cascade::ParagraphAlignment;
    use std::collections::BTreeSet;

    let mut base_run = p_shrunk.lines[0].runs[0].clone();
    let mut space_glyph = base_run.glyphs[0];
    space_glyph.advance_pt = 10.0;
    base_run.glyphs = Arc::from(vec![space_glyph]);
    let dummy_runs = vec![base_run];
    let mut eligible = BTreeSet::new();
    eligible.insert((0usize, 0usize));
    let reject_spec = LineAlignSpec {
        align: ParagraphAlignment::Both,
        is_rtl: false,
        start_rel: 0.0,
        end_rel: 95.0,
        is_last_line: false,
        ended_by_manual_break: false,
        ended_by_page_break: false,
        unstretched_manual_breaks: false,
        page_break_lines_stretch: true,
        forget_last_tab_alignment: false,
        allow_justified_shrink: true,
        word_spacing: WordSpacingControl {
            enabled: true,
            min_pct: 90,
            desired_pct: 100,
            max_pct: 133,
        },
    };
    assert_eq!(
        compute_justified_space_extra(&reject_spec, &eligible, &dummy_runs, 100.0),
        None,
        "excessive shrink -5pt on 10pt spaces with min_pct=90 (min_extra=-1pt) must be rejected"
    );
    let accept_spec = LineAlignSpec {
        word_spacing: WordSpacingControl {
            enabled: true,
            min_pct: 50,
            desired_pct: 100,
            max_pct: 133,
        },
        ..reject_spec
    };
    assert_eq!(
        compute_justified_space_extra(&accept_spec, &eligible, &dummy_runs, 99.0),
        Some(-4.0),
        "min_pct=50 accepts -4pt shrink inside [-5pt, 0]"
    );
    let clamp_tol_spec = LineAlignSpec {
        word_spacing: WordSpacingControl {
            enabled: true,
            min_pct: 90,
            desired_pct: 100,
            max_pct: 133,
        },
        end_rel: 98.8,
        ..reject_spec
    };
    assert_eq!(
        compute_justified_space_extra(&clamp_tol_spec, &eligible, &dummy_runs, 100.0),
        Some(-1.0),
        "extra within 0.5pt tolerance of min_extra clamps strictly to min_extra (-1.0pt)"
    );
}

#[test]
fn wrap_reflow_move_word_moves_hyphenated_word_across_page_break() {
    use rocx_contracts::{HyphenationAcrossPageRule, HyphenationSettings};
    use rocx_store::{LifecycleOp, TransactionOptions, TreePackageStore};

    const WP_NS: &str = "http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing";
    const A_NS: &str = "http://schemas.openxmlformats.org/drawingml/2006/main";
    const WPS_NS: &str = "http://schemas.microsoft.com/office/word/2010/wordprocessingShape";

    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:rFonts w:ascii="Calibri" w:hAnsi="Calibri"/><w:sz w:val="22"/></w:rPr></w:style></w:styles>"#
    );
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    // Content width = 5000 - 720 = 4280 twips = 214pt. Left wrapSquare obstacle = 106pt wide (1346200 EMU)
    // x 36pt tall (457200 EMU), leaving 108pt usable text width on page 0 beside the shape.
    // Page height = 1500 - 720 = 780 twips = 39pt (holds 2 lines per page).
    let text = "First line is quite nice. Hello internationalization gamma delta epsilon zeta";
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:wp="{WP_NS}" xmlns:a="{A_NS}" xmlns:wps="{WPS_NS}"><w:body>
                <w:p>
                    <w:r><w:drawing>
                        <wp:anchor behindDoc="0" allowOverlap="1" distT="0" distB="0" distL="0" distR="0">
                            <wp:positionH relativeFrom="margin"><wp:posOffset>0</wp:posOffset></wp:positionH>
                            <wp:positionV relativeFrom="margin"><wp:posOffset>0</wp:posOffset></wp:positionV>
                            <wp:extent cx="1346200" cy="457200"/>
                            <wp:wrapSquare wrapText="bothSides"/>
                            <wp:docPr id="90" name="HyphWrapAnchor"/>
                            <a:graphic><a:graphicData uri="http://schemas.microsoft.com/office/word/2010/wordprocessingShape">
                                <wps:wsp>
                                    <wps:cNvSpPr/>
                                    <wps:spPr>
                                        <a:xfrm><a:off x="0" y="0"/><a:ext cx="1346200" cy="457200"/></a:xfrm>
                                        <a:prstGeom prst="rect"><a:avLst/></a:prstGeom>
                                    </wps:spPr>
                                    <wps:bodyPr/>
                                </wps:wsp>
                            </a:graphicData></a:graphic>
                        </wp:anchor>
                    </w:drawing></w:r>
                    <w:r><w:t xml:space="preserve">{text}</w:t></w:r>
                </w:p>
                <w:sectPr><w:pgSz w:w="5000" w:h="1500"/><w:pgMar w:top="360" w:right="360" w:bottom="360" w:left="360"/></w:sectPr>
            </w:body></w:document>"#
    );
    let pkg = crate::tests::build_test_pkg_extra(&doc, &styles, &settings, None, None, &[]);
    let measurer = bundled_measurer();
    let mut store = TreePackageStore::new(pkg);

    let allow_cfg = HyphenationSettings {
        auto_hyphenation: true,
        hyphenation_zone_twips: 100,
        across_page_rule: HyphenationAcrossPageRule::Allow,
        ..HyphenationSettings::default()
    };
    store
        .apply_lifecycle_op(
            &LifecycleOp::SetHyphenationSettings(allow_cfg),
            TransactionOptions::interactive(),
        )
        .expect("allow");
    let allow_layout =
        layout_document_full(store.package(), &measurer, None, &LayoutOptions::default())
            .expect("allow layout");
    let BlockBox::Paragraph(allow_p0) = &allow_layout.pages[0].columns[0].blocks[0] else {
        panic!("allow p0");
    };
    assert_eq!(allow_p0.lines.len(), 2);
    assert!(
        allow_p0.lines[1].ended_with_hyphen,
        "Allow setup must end page 0 wrap-reflow line 1 with hyphen"
    );

    let move_word_cfg = HyphenationSettings {
        across_page_rule: HyphenationAcrossPageRule::MoveWord,
        ..allow_cfg
    };
    store
        .apply_lifecycle_op(
            &LifecycleOp::SetHyphenationSettings(move_word_cfg),
            TransactionOptions::interactive(),
        )
        .expect("move_word");
    let mw_layout =
        layout_document_full(store.package(), &measurer, None, &LayoutOptions::default())
            .expect("move word wrap layout");
    assert!(mw_layout.total_pages() >= 2);
    let BlockBox::Paragraph(mw_p0) = &mw_layout.pages[0].columns[0].blocks[0] else {
        panic!("mw p0");
    };
    let BlockBox::Paragraph(mw_p1) = &mw_layout.pages[1].columns[0].blocks[0] else {
        panic!("mw p1");
    };
    assert_eq!(
        mw_p0.lines.len(),
        2,
        "MoveWord in wrap-reflow must keep non-hyphenated preceding word on page 0 line 1 rather than popping whole line"
    );
    assert!(!mw_p0.lines[1].ended_with_hyphen);
    // Paragraph has 1 UTF-16 unit for the preceding <w:drawing> anchor atom before `text`.
    let word_u16 = 1 + text.find("internationalization").expect("word") as u32;
    assert_eq!(mw_p1.lines[0].utf16_start, word_u16);
}

#[test]
fn auto_hyphenation_edge_cases_zone_caps_punctuation_multiline_move_word_and_fallback() {
    use rocx_contracts::{HyphenationAcrossPageRule, HyphenationSettings, ParagraphComposerMode};
    use rocx_store::{LifecycleOp, TransactionOptions, TreePackageStore};

    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:rFonts w:ascii="Calibri" w:hAnsi="Calibri"/><w:sz w:val="22"/></w:rPr></w:style></w:styles>"#
    );
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p><w:r><w:t xml:space="preserve">Hello (internationalization), world</w:t></w:r></w:p>
                <w:p><w:r><w:t xml:space="preserve">Hello INTERNATIONALIZATION world</w:t></w:r></w:p>
                <w:sectPr><w:pgSz w:w="2880" w:h="15840"/><w:pgMar w:top="720" w:right="360" w:bottom="720" w:left="360"/></w:sectPr>
            </w:body></w:document>"#
    );
    let pkg = crate::tests::build_test_pkg_extra(&doc, &styles, &settings, None, None, &[]);
    let measurer = bundled_measurer();
    let mut store = TreePackageStore::new(pkg);

    // Large zone suppresses hyphenation; small zone enables punctuated hyphenation; hyphenate_caps=false skips CAPS.
    let wide_zone = HyphenationSettings {
        auto_hyphenation: true,
        hyphenation_zone_twips: 2160,
        hyphenate_caps: false,
        ..HyphenationSettings::default()
    };
    store
        .apply_lifecycle_op(
            &LifecycleOp::SetHyphenationSettings(wide_zone),
            TransactionOptions::interactive(),
        )
        .expect("wide zone");
    let wide_layout =
        layout_document_full(store.package(), &measurer, None, &LayoutOptions::default())
            .expect("wide layout");
    let BlockBox::Paragraph(p_wide) = &wide_layout.pages[0].columns[0].blocks[0] else {
        panic!("p0");
    };
    assert!(!p_wide.lines[0].ended_with_hyphen);

    let tight_no_caps = HyphenationSettings {
        auto_hyphenation: true,
        hyphenation_zone_twips: 40,
        hyphenate_caps: false,
        ..HyphenationSettings::default()
    };
    store
        .apply_lifecycle_op(
            &LifecycleOp::SetHyphenationSettings(tight_no_caps),
            TransactionOptions::interactive(),
        )
        .expect("tight no caps");
    let tight_layout =
        layout_document_full(store.package(), &measurer, None, &LayoutOptions::default())
            .expect("tight layout");
    let BlockBox::Paragraph(p_punct) = &tight_layout.pages[0].columns[0].blocks[0] else {
        panic!("p0 tight");
    };
    let BlockBox::Paragraph(p_caps_off) = &tight_layout.pages[0].columns[0].blocks[1] else {
        panic!("p1 caps off");
    };
    assert!(
        p_punct.lines[0].ended_with_hyphen,
        "punctuated '(internationalization),' must still auto-hyphenate"
    );
    assert!(
        !p_caps_off.lines[0].ended_with_hyphen,
        "hyphenate_caps=false must not hyphenate ALL-CAPS word"
    );

    let tight_caps_on = HyphenationSettings {
        hyphenate_caps: true,
        ..tight_no_caps
    };
    store
        .apply_lifecycle_op(
            &LifecycleOp::SetHyphenationSettings(tight_caps_on),
            TransactionOptions::interactive(),
        )
        .expect("caps on");
    let caps_on_layout =
        layout_document_full(store.package(), &measurer, None, &LayoutOptions::default())
            .expect("caps on layout");
    let BlockBox::Paragraph(p_caps_on) = &caps_on_layout.pages[0].columns[0].blocks[1] else {
        panic!("p1 caps on");
    };
    assert!(
        p_caps_on.lines[0].ended_with_hyphen,
        "hyphenate_caps=true must hyphenate ALL-CAPS word"
    );

    // MultiLine composer MoveWord across page + unbreakable-alone fallback.
    let doc_ml = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p><w:r><w:t xml:space="preserve">First line is quite nice. Hello internationalization gamma delta epsilon zeta.</w:t></w:r></w:p>
                <w:sectPr><w:pgSz w:w="2880" w:h="1500"/><w:pgMar w:top="360" w:right="360" w:bottom="360" w:left="360"/></w:sectPr>
            </w:body></w:document>"#
    );
    let mut ml_store = TreePackageStore::new(crate::tests::build_test_pkg_extra(
        &doc_ml,
        &styles,
        &settings,
        None,
        None,
        &[],
    ));
    ml_store
        .apply_lifecycle_op(
            &LifecycleOp::SetHyphenationSettings(HyphenationSettings {
                auto_hyphenation: true,
                hyphenation_zone_twips: 100,
                across_page_rule: HyphenationAcrossPageRule::MoveWord,
                ..HyphenationSettings::default()
            }),
            TransactionOptions::interactive(),
        )
        .expect("multiline moveword");
    let ml_opts = LayoutOptions {
        paragraph_composer: Some(ParagraphComposerMode::MultiLine),
        ..LayoutOptions::default()
    };
    let ml_layout =
        layout_document_full(ml_store.package(), &measurer, None, &ml_opts).expect("ml");
    assert!(ml_layout.total_pages() >= 2);
    let BlockBox::Paragraph(ml_p0) = &ml_layout.pages[0].columns[0].blocks[0] else {
        panic!("ml p0");
    };
    assert!(!ml_p0.lines.last().unwrap().ended_with_hyphen);

    // Solo hyphenated word on last line of page falls back gracefully when MoveWord cannot pull preceding word.
    let doc_solo = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p><w:r><w:t xml:space="preserve">First line is quite nice. Supercalifragilisticexpialidocious</w:t></w:r></w:p>
                <w:sectPr><w:pgSz w:w="2880" w:h="1500"/><w:pgMar w:top="360" w:right="360" w:bottom="360" w:left="360"/></w:sectPr>
            </w:body></w:document>"#
    );
    let mut solo_store = TreePackageStore::new(crate::tests::build_test_pkg_extra(
        &doc_solo,
        &styles,
        &settings,
        None,
        None,
        &[],
    ));
    solo_store
        .apply_lifecycle_op(
            &LifecycleOp::SetHyphenationSettings(HyphenationSettings {
                auto_hyphenation: true,
                hyphenation_zone_twips: 40,
                across_page_rule: HyphenationAcrossPageRule::MoveWord,
                ..HyphenationSettings::default()
            }),
            TransactionOptions::interactive(),
        )
        .expect("solo moveword");
    let solo_layout = layout_document_full(
        solo_store.package(),
        &measurer,
        None,
        &LayoutOptions::default(),
    )
    .expect("solo");
    assert!(solo_layout.total_pages() >= 2);
    let BlockBox::Paragraph(solo_p0) = &solo_layout.pages[0].columns[0].blocks[0] else {
        panic!("solo p0");
    };
    assert!(!solo_p0.lines.last().unwrap().ended_with_hyphen);
}

#[test]
fn border_padding_without_visible_borders_expands_outer_bounds_without_strokes() {
    let doc_el = r#"<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
            <w:body>
                <w:p>
                    <w:pPr>
                        <w:pBdr>
                            <w:top w:val="none" w:space="6"/>
                            <w:bottom w:val="none" w:space="10"/>
                            <w:left w:val="none" w:space="8"/>
                            <w:right w:val="none" w:space="12"/>
                        </w:pBdr>
                    </w:pPr>
                    <w:r><w:t>Padded paragraph</w:t></w:r>
                </w:p>
                <w:sectPr/>
            </w:body>
        </w:document>"#;
    let styles = r#"<w:styles xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style></w:styles>"#;
    let settings =
        r#"<w:settings xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"/>"#;
    let pkg = crate::tests::build_test_pkg_extra(doc_el, styles, settings, None, None, &[]);
    let measurer = bundled_measurer();
    let layout =
        layout_document_full(&pkg, &measurer, None, &LayoutOptions::default()).expect("layout");
    let BlockBox::Paragraph(para) = &layout.pages[0].columns[0].blocks[0] else {
        panic!("expected paragraph");
    };
    assert!(
        para.borders.is_empty(),
        "none-style borders must emit no strokes"
    );
    assert!(para.rect.height() >= para.content_rect.height() + 15.9);
    assert!(para.rect.width() >= para.content_rect.width() + 19.9);
}

#[test]
fn word_authored_paragraph_subdoc_layouts_unlocked_by_default_and_propagates_locked_hook() {
    use rocx_contracts::ResourceLimits;
    use rocx_store::{
        CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, CONTENT_TYPE_STYLES, OPC_CONTENT_TYPES_NS,
        OPC_RELS_NS, OoxmlPackage, REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_STYLES, REL_TYPE_SUBDOCUMENT,
        RELS_NS, write_zip_deterministic,
    };

    let ct = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/></Types>"#
    );
    let root_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rId5" Type="{REL_TYPE_SUBDOCUMENT}" Target="chapters/ch1.docx" TargetMode="External"/></Relationships>"#
    );
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}"><w:body><w:p><w:subDoc r:id="rId5"/></w:p><w:sectPr/></w:body></w:document>"#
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
        ("word/styles.xml".to_owned(), styles.as_bytes()),
    ])
    .expect("zip");
    let (pkg, _) = OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT).expect("pkg");
    let measurer = bundled_measurer();
    let mut cache = crate::IncrementalLayoutCache::new();

    let default_opts = LayoutOptions::default();
    let full_unlocked = layout_document_full(&pkg, &measurer, None, &default_opts).unwrap();
    let inc_unlocked =
        crate::layout_document_incremental(&pkg, &measurer, None, &default_opts, &mut cache, None)
            .unwrap();
    assert_eq!(
        full_unlocked.pages[0].content_hash(),
        inc_unlocked.pages[0].content_hash()
    );
    let sub_unlocked = full_unlocked.pages[0].columns[0]
        .blocks
        .iter()
        .find_map(|b| match b {
            BlockBox::SubDocument(s) => Some(s),
            _ => None,
        })
        .expect("SubDocumentBox");
    assert_eq!(sub_unlocked.rel_id, "rId5");
    assert_eq!(sub_unlocked.target_path, "chapters/ch1.docx");
    assert!(!sub_unlocked.locked);

    let locked_opts = LayoutOptions {
        locked_subdoc_rel_ids: std::collections::BTreeSet::from(["rId5".to_owned()]),
        ..LayoutOptions::default()
    };
    let full_locked = layout_document_full(&pkg, &measurer, None, &locked_opts).unwrap();
    let inc_locked =
        crate::layout_document_incremental(&pkg, &measurer, None, &locked_opts, &mut cache, None)
            .unwrap();
    assert_eq!(
        full_locked.pages[0].content_hash(),
        inc_locked.pages[0].content_hash()
    );
    assert_ne!(
        full_unlocked.pages[0].content_hash(),
        full_locked.pages[0].content_hash()
    );
    let sub_locked = inc_locked.pages[0].columns[0]
        .blocks
        .iter()
        .find_map(|b| match b {
            BlockBox::SubDocument(s) => Some(s),
            _ => None,
        })
        .expect("locked SubDocumentBox");
    assert!(sub_locked.locked);
}

#[test]
fn korean_hangul_eojeol_word_wrap_breaks_at_spaces_not_mid_word() {
    let text = "대한민국 헌법은 자유민주적 기본질서를 존중합니다.";
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p>
                    <w:pPr><w:wordWrap w:val="1"/></w:pPr>
                    <w:r><w:t>{text}</w:t></w:r>
                </w:p>
                <w:sectPr><w:pgSz w:w="3000" w:h="4000"/><w:pgMar w:top="360" w:right="360" w:bottom="360" w:left="360"/></w:sectPr>
            </w:body></w:document>"#
    );
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style></w:styles>"#
    );
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let pkg = crate::tests::build_test_pkg(&doc, &styles, &settings, None, None);
    let measurer = bundled_measurer();

    for mode in [
        rocx_contracts::ParagraphComposerMode::Greedy,
        rocx_contracts::ParagraphComposerMode::MultiLine,
    ] {
        let opts = LayoutOptions {
            paragraph_composer: Some(mode),
            ..LayoutOptions::default()
        };
        let layout = layout_document_full(&pkg, &measurer, None, &opts).expect("layout");
        let BlockBox::Paragraph(para) = &layout.pages[0].columns[0].blocks[0] else {
            panic!("expected paragraph");
        };
        assert!(
            para.lines.len() >= 2,
            "expected multiple wrapped lines in {mode:?}"
        );
        let chars: Vec<char> = text.chars().collect();
        for line in para.lines.iter().take(para.lines.len() - 1) {
            let end = line.utf16_end as usize;
            assert!(end > 0 && end < chars.len(), "unexpected line end {end}");
            let left = chars[end - 1];
            let right = chars[end];
            assert!(
                left == ' ' || right == ' ',
                "Hangul word split mid-word in {mode:?} at {end} between '{left}' and '{right}' in lines: {:?}",
                para.lines
                    .iter()
                    .map(|l| chars[l.utf16_start as usize..l.utf16_end as usize]
                        .iter()
                        .collect::<String>())
                    .collect::<Vec<_>>()
            );
        }
    }

    // With wordWrap explicitly disabled, syllable-level breaking is permitted.
    let char_wrap_doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p>
                    <w:pPr><w:wordWrap w:val="0"/></w:pPr>
                    <w:r><w:t>{text}</w:t></w:r>
                </w:p>
                <w:sectPr><w:pgSz w:w="3000" w:h="4000"/><w:pgMar w:top="360" w:right="360" w:bottom="360" w:left="360"/></w:sectPr>
            </w:body></w:document>"#
    );
    let char_wrap_pkg =
        crate::tests::build_test_pkg(&char_wrap_doc, &styles, &settings, None, None);
    let char_layout =
        layout_document_full(&char_wrap_pkg, &measurer, None, &LayoutOptions::default())
            .expect("char wrap layout");
    let BlockBox::Paragraph(char_para) = &char_layout.pages[0].columns[0].blocks[0] else {
        panic!("expected paragraph");
    };
    assert!(char_para.lines.len() >= 2);
    let first_end = char_para.lines[0].utf16_end as usize;
    let chars: Vec<char> = text.chars().collect();
    assert!(
        chars[first_end - 1] != ' ' && chars[first_end] != ' ',
        "expected syllable-level break when wordWrap=0"
    );
}

#[test]
fn overflowing_tabs_with_following_text_wrap_while_trailing_tabs_stay() {
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:rFonts w:ascii="Arial" w:hAnsi="Arial"/><w:sz w:val="22"/></w:rPr></w:style></w:styles>"#
    );
    let settings =
        format!(r#"<w:settings xmlns:w="{WML_NS}"><w:defaultTabStop w:val="708"/></w:settings>"#);

    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p>
                    <w:r><w:t>Left text filling almost the full line width before tabs ___________________________</w:t><w:tab/><w:tab/><w:tab/><w:tab/><w:tab/><w:tab/><w:tab/><w:tab/><w:t>RightLabel</w:t></w:r>
                </w:p>
                <w:p>
                    <w:r><w:t>Trailing text filling almost the full line width ___________________________</w:t><w:tab/><w:tab/><w:t>   </w:t></w:r>
                </w:p>
                <w:sectPr><w:pgSz w:w="11906" w:h="16838"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
            </w:body></w:document>"#
    );
    let pkg = crate::tests::build_test_pkg(&doc, &styles, &settings, None, None);
    let measurer = bundled_measurer();
    let layout = layout_document_full(&pkg, &measurer, None, &LayoutOptions::default())
        .expect("tab wrap layout");

    let BlockBox::Paragraph(p_wrap) = &layout.pages[0].columns[0].blocks[0] else {
        panic!("expected paragraph 0");
    };
    assert_eq!(
        p_wrap.lines.len(),
        2,
        "overflowing tabs must wrap to line 2"
    );
    let last_run = p_wrap.lines[1].runs.last().expect("RightLabel run");
    // Tab 1 lands on the final stop on line 1; the remaining 7 tabs (7 * 35.4pt = 247.8pt from left margin 72pt => 319.8pt) wrap onto line 2.
    assert!(
        (last_run.x_pt - 319.8).abs() < 1.0,
        "wrapped tabs should position RightLabel at ~319.8pt on line 2, got x_pt={}",
        last_run.x_pt
    );

    let BlockBox::Paragraph(p_trail) = &layout.pages[0].columns[0].blocks[1] else {
        panic!("expected paragraph 1");
    };
    assert_eq!(
        p_trail.lines.len(),
        1,
        "trailing whitespace/tabs at end of line must not create a blank line"
    );
}

#[test]
fn center_and_right_alignment_shift_lines_with_left_or_default_tabs_not_anchored_tabs() {
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:rFonts w:ascii="Arial" w:hAnsi="Arial"/><w:sz w:val="22"/></w:rPr></w:style></w:styles>"#
    );
    let settings =
        format!(r#"<w:settings xmlns:w="{WML_NS}"><w:defaultTabStop w:val="720"/></w:settings>"#);
    // Content width = 10000 - 2*1000 = 8000 twips = 400pt (x=50..450 relative to page, 0..400 relative to col).
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p>
                    <w:pPr><w:tabs><w:tab w:val="left" w:pos="2000" w:leader="dot"/></w:tabs><w:jc w:val="center"/></w:pPr>
                    <w:r><w:t>Start</w:t><w:tab/><w:t>End</w:t></w:r>
                </w:p>
                <w:p>
                    <w:pPr><w:jc w:val="right"/></w:pPr>
                    <w:r><w:t>A</w:t><w:tab/><w:t>B</w:t></w:r>
                </w:p>
                <w:p>
                    <w:pPr><w:tabs><w:tab w:val="right" w:pos="6000"/></w:tabs><w:jc w:val="center"/></w:pPr>
                    <w:r><w:t>Left</w:t><w:tab/><w:t>RightAnchored</w:t></w:r>
                </w:p>
                <w:sectPr><w:pgSz w:w="10000" w:h="14000"/><w:pgMar w:top="1000" w:right="1000" w:bottom="1000" w:left="1000"/></w:sectPr>
            </w:body></w:document>"#
    );
    let pkg = crate::tests::build_test_pkg(&doc, &styles, &settings, None, None);
    let measurer = bundled_measurer();
    let layout = layout_document_full(&pkg, &measurer, None, &LayoutOptions::default())
        .expect("tabbed alignment layout");

    let blocks = &layout.pages[0].columns[0].blocks;
    // 1) Centered paragraph with left dot-leader tab: symmetric in col [50..450] and leader moves with run.
    let BlockBox::Paragraph(p_ctr) = &blocks[0] else {
        panic!("expected p0");
    };
    let line0 = &p_ctr.lines[0];
    let x0 = line0.runs.first().unwrap().x_pt;
    let x1 = line0.runs.last().map(|r| r.x_pt + r.width_pt).unwrap();
    let left_gap = x0 - 50.0;
    let right_gap = 450.0 - x1;
    assert!(
        (left_gap - right_gap).abs() < 1.0 && left_gap > 100.0,
        "centered tabbed line must center symetrically in [50..450]: x0={x0}, x1={x1}"
    );
    assert_eq!(line0.tab_leaders.len(), 1);
    let tl = &line0.tab_leaders[0];
    assert!(
        tl.rect.x0 > x0 && tl.rect.x1 <= line0.runs.last().unwrap().x_pt + 0.5,
        "tab leader must shift along with centered runs"
    );

    // 2) Right-aligned paragraph with default tab: last run aligns flush to right margin x=450.
    let BlockBox::Paragraph(p_rgt) = &blocks[1] else {
        panic!("expected p1");
    };
    let r_end = p_rgt.lines[0]
        .runs
        .last()
        .map(|r| r.x_pt + r.width_pt)
        .unwrap();
    assert!(
        (r_end - 450.0).abs() < 1.0,
        "right-aligned tabbed line must end at right margin 450.0, got {r_end}"
    );

    // 3) Centered paragraph with anchored right tab at 6000 twips (300pt from col left = x=350): must stay at 350.
    let BlockBox::Paragraph(p_anc) = &blocks[2] else {
        panic!("expected p2");
    };
    let first_x0 = p_anc.lines[0].runs.first().unwrap().x_pt;
    let anchored_x1 = p_anc.lines[0]
        .runs
        .last()
        .map(|r| r.x_pt + r.width_pt)
        .unwrap();
    assert!(
        (first_x0 - 50.0).abs() < 0.5 && (anchored_x1 - 350.0).abs() < 1.0,
        "anchored right tab must not be double-shifted: first_x0={first_x0}, anchored_x1={anchored_x1}"
    );
}

#[test]
fn center_and_right_alignment_ignore_trailing_spaces() {
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:rFonts w:ascii="Arial" w:hAnsi="Arial"/><w:sz w:val="22"/></w:rPr></w:style></w:styles>"#
    );
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p><w:pPr><w:jc w:val="center"/></w:pPr><w:r><w:t>Hello</w:t></w:r></w:p>
                <w:p><w:pPr><w:jc w:val="center"/></w:pPr><w:r><w:t xml:space="preserve">Hello                    </w:t></w:r></w:p>
                <w:p><w:pPr><w:jc w:val="right"/></w:pPr><w:r><w:t>End</w:t></w:r></w:p>
                <w:p><w:pPr><w:jc w:val="right"/></w:pPr><w:r><w:t xml:space="preserve">End          </w:t></w:r></w:p>
                <w:sectPr><w:pgSz w:w="10000" w:h="14000"/><w:pgMar w:top="1000" w:right="1000" w:bottom="1000" w:left="1000"/></w:sectPr>
            </w:body></w:document>"#
    );
    let pkg = crate::tests::build_test_pkg(&doc, &styles, &settings, None, None);
    let measurer = bundled_measurer();
    let layout = layout_document_full(&pkg, &measurer, None, &LayoutOptions::default())
        .expect("trailing spaces layout");

    let blocks = &layout.pages[0].columns[0].blocks;
    let x0_of = |idx: usize| -> f64 {
        let BlockBox::Paragraph(p) = &blocks[idx] else {
            panic!("expected para {idx}");
        };
        p.lines[0].runs[0].x_pt
    };
    assert!(
        (x0_of(0) - x0_of(1)).abs() < 0.5,
        "centered line with trailing spaces shifted: {} vs {}",
        x0_of(0),
        x0_of(1)
    );
    assert!(
        (x0_of(2) - x0_of(3)).abs() < 0.5,
        "right line with trailing spaces shifted: {} vs {}",
        x0_of(2),
        x0_of(3)
    );
}

#[test]
fn hanging_indent_provides_automatic_left_tab_stop_unless_no_tab_hang_ind_is_set() {
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:rFonts w:ascii="Arial" w:hAnsi="Arial"/><w:sz w:val="18"/></w:rPr></w:style></w:styles>"#
    );
    // Page width 7588 twips = 379.4pt, margins 1000 twips = 50pt => col [50..329.4] (width 279.4pt).
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p>
                    <w:pPr><w:tabs><w:tab w:val="right" w:pos="9214"/></w:tabs><w:ind w:left="370" w:hanging="301"/></w:pPr>
                    <w:r><w:tab/><w:t>Anzahl</w:t><w:tab/><w:t>12</w:t></w:r>
                </w:p>
                <w:p>
                    <w:pPr><w:tabs><w:tab w:val="left" w:pos="500"/><w:tab w:val="right" w:pos="9214"/></w:tabs><w:ind w:left="720" w:hanging="360"/></w:pPr>
                    <w:r><w:tab/><w:t>CustomFirst</w:t></w:r>
                </w:p>
                <w:sectPr><w:pgSz w:w="7588" w:h="14000"/><w:pgMar w:top="1000" w:right="1000" w:bottom="1000" w:left="1000"/></w:sectPr>
            </w:body></w:document>"#
    );
    let default_settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let no_hang_settings = format!(
        r#"<w:settings xmlns:w="{WML_NS}"><w:compat><w:noTabHangInd/></w:compat></w:settings>"#
    );
    let measurer = bundled_measurer();

    let pkg_def = crate::tests::build_test_pkg(&doc, &styles, &default_settings, None, None);
    let lay_def = layout_document_full(&pkg_def, &measurer, None, &LayoutOptions::default())
        .expect("hanging auto tab layout");
    let BlockBox::Paragraph(p0) = &lay_def.pages[0].columns[0].blocks[0] else {
        panic!("expected p0");
    };
    assert_eq!(p0.lines.len(), 1);
    let first_x0 = p0.lines[0].runs[0].x_pt;
    let second_x1 = p0.lines[0].runs[1].x_pt + p0.lines[0].runs[1].width_pt;
    // First tab lands at margin (50pt) + left indent (370 twips = 18.5pt) = 68.5pt.
    assert!(
        (first_x0 - 68.5).abs() < 0.5,
        "first tab must land at hanging left indent 68.5pt, got {first_x0}"
    );
    // Second tab reaches clamped right tab at col right edge (50 + 279.4 = 329.4pt).
    assert!(
        (second_x1 - 329.4).abs() < 1.0,
        "second tab must land flush at right edge 329.4pt, got {second_x1}"
    );

    let BlockBox::Paragraph(p1) = &lay_def.pages[0].columns[0].blocks[1] else {
        panic!("expected p1");
    };
    // Custom tab at 500 twips (25pt, after line-0 start 18pt) precedes hanging indent (36pt), so it wins: 50 + 25 = 75pt.
    assert!(
        (p1.lines[0].runs[0].x_pt - 75.0).abs() < 0.5,
        "earlier custom tab at 75pt must override hanging indent, got {}",
        p1.lines[0].runs[0].x_pt
    );

    let pkg_no = crate::tests::build_test_pkg(&doc, &styles, &no_hang_settings, None, None);
    let lay_no = layout_document_full(&pkg_no, &measurer, None, &LayoutOptions::default())
        .expect("noTabHangInd layout");
    let BlockBox::Paragraph(p0_no) = &lay_no.pages[0].columns[0].blocks[0] else {
        panic!("expected p0 with noTabHangInd");
    };
    // With noTabHangInd, the first tab jumps directly to the right tab stop, overflowing "12" to line 2 or pushing right.
    assert!(
        p0_no.lines[0].runs[0].x_pt > 250.0,
        "noTabHangInd must skip hanging indent stop and jump to right tab stop, got {}",
        p0_no.lines[0].runs[0].x_pt
    );
}

#[test]
fn tab_wraps_with_overflowing_first_unbreakable_word_onto_next_line() {
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:rFonts w:ascii="Arial" w:hAnsi="Arial"/><w:sz w:val="22"/></w:rPr></w:style></w:styles>"#
    );
    let settings =
        format!(r#"<w:settings xmlns:w="{WML_NS}"><w:defaultTabStop w:val="709"/></w:settings>"#);
    // Content width = 10000 - 2000 = 8000 twips = 400pt (x=50..450). Custom left tab at 4111 twips = 205.55pt.
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p>
                    <w:pPr><w:tabs><w:tab w:val="left" w:pos="4111"/></w:tabs><w:ind w:left="360" w:hanging="360"/></w:pPr>
                    <w:r><w:t>Abschlussdokumente, Pruefungsbescheide, alpha </w:t><w:tab/><w:t>Studienabschlussbescheinigungen</w:t></w:r>
                </w:p>
                <w:p>
                    <w:pPr><w:tabs><w:tab w:val="left" w:pos="4111"/></w:tabs></w:pPr>
                    <w:r><w:t>Short </w:t><w:tab/><w:t>Fits</w:t></w:r>
                </w:p>
                <w:p>
                    <w:r><w:tab/><w:t>SupercalifragilisticexpialidociousSupercalifragilisticexpialidociousSupercalifragilisticexpialidocious</w:t></w:r>
                </w:p>
                <w:sectPr><w:pgSz w:w="10000" w:h="14000"/><w:pgMar w:top="1000" w:right="1000" w:bottom="1000" w:left="1000"/></w:sectPr>
            </w:body></w:document>"#
    );
    let pkg = crate::tests::build_test_pkg(&doc, &styles, &settings, None, None);
    let measurer = bundled_measurer();
    let layout = layout_document_full(&pkg, &measurer, None, &LayoutOptions::default())
        .expect("tab word wrap layout");

    let blocks = &layout.pages[0].columns[0].blocks;
    // 1) Tab + overflowing unbreakable word wraps together to line 2 and aligns at custom tab stop (50 + 205.55 = 255.55pt).
    let BlockBox::Paragraph(p0) = &blocks[0] else {
        panic!("expected p0");
    };
    assert_eq!(
        p0.lines.len(),
        2,
        "tab + overflowing word must wrap to line 2"
    );
    assert_eq!(p0.lines[1].runs.len(), 1);
    assert!(
        (p0.lines[1].runs[0].x_pt - 255.55).abs() < 1.0,
        "wrapped tab must align word at 255.55pt, got {}",
        p0.lines[1].runs[0].x_pt
    );

    // 2) Tab + fitting word remains on line 1.
    let BlockBox::Paragraph(p1) = &blocks[1] else {
        panic!("expected p1");
    };
    assert_eq!(p1.lines.len(), 1);
    assert!((p1.lines[0].runs[1].x_pt - 255.55).abs() < 1.0);

    // 3) Leading tab + overlong unbreakable word terminates cleanly via emergency break.
    let BlockBox::Paragraph(p2) = &blocks[2] else {
        panic!("expected p2");
    };
    assert!(p2.lines.len() >= 2);
}

#[test]
fn next_column_break_starts_new_page_when_column_or_page_geometry_changes() {
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:rFonts w:ascii="Arial" w:hAnsi="Arial"/><w:sz w:val="22"/></w:rPr></w:style></w:styles>"#
    );
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p><w:r><w:t>Two-col first paragraph</w:t></w:r></w:p>
                <w:p><w:pPr><w:sectPr><w:type w:val="continuous"/><w:pgSz w:w="12000" w:h="16000"/><w:pgMar w:top="1000" w:right="1000" w:bottom="1000" w:left="1000"/><w:cols w:num="2" w:space="400"/></w:sectPr></w:pPr></w:p>
                <w:p><w:pPr><w:jc w:val="center"/></w:pPr><w:r><w:t>Centered OneCol Heading</w:t></w:r></w:p>
                <w:p><w:pPr><w:sectPr><w:type w:val="nextColumn"/><w:pgSz w:w="12000" w:h="16000"/><w:pgMar w:top="1000" w:right="1000" w:bottom="1000" w:left="1000"/></w:sectPr></w:pPr></w:p>
                <w:p><w:r><w:t>Landscape SameColCount</w:t></w:r></w:p>
                <w:sectPr><w:type w:val="nextColumn"/><w:pgSz w:w="16000" w:h="12000" w:orient="landscape"/><w:pgMar w:top="1000" w:right="1000" w:bottom="1000" w:left="1000"/></w:sectPr>
            </w:body></w:document>"#
    );
    let pkg = crate::tests::build_test_pkg(&doc, &styles, &settings, None, None);
    let measurer = bundled_measurer();
    let layout = layout_document_full(&pkg, &measurer, None, &LayoutOptions::default())
        .expect("nextColumn geometry change layout");

    // Page 0: 2-col section; Page 1: 1-col nextColumn section (starts new page instead of column 2);
    // Page 2: landscape nextColumn section with different page size.
    assert_eq!(layout.pages.len(), 3);
    assert_eq!(layout.pages[1].columns.len(), 1);
    let BlockBox::Paragraph(heading) = &layout.pages[1].columns[0].blocks[0] else {
        panic!("expected centered heading on page 1");
    };
    let run = &heading.lines[0].runs[0];
    let center_x = run.x_pt + run.width_pt * 0.5;
    // Full 1-col width is 12000 twips = 600pt => center is 300.0pt.
    assert!(
        (center_x - 300.0).abs() < 1.5,
        "1-col nextColumn heading must center on full page (300pt), got {center_x}"
    );
    assert!(layout.pages[2].width_pt > layout.pages[2].height_pt);

    // Matching 2-col -> 2-col nextColumn advances into column 2 on the same page.
    let same_geom_doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p><w:r><w:t>Left Col Text</w:t></w:r></w:p>
                <w:p><w:pPr><w:sectPr><w:type w:val="nextColumn"/><w:pgSz w:w="12000" w:h="16000"/><w:pgMar w:top="1000" w:right="1000" w:bottom="1000" w:left="1000"/><w:cols w:num="2" w:space="400"/></w:sectPr></w:pPr></w:p>
                <w:p><w:r><w:t>Right Col Text</w:t></w:r></w:p>
                <w:sectPr><w:type w:val="nextColumn"/><w:pgSz w:w="12000" w:h="16000"/><w:pgMar w:top="1000" w:right="1000" w:bottom="1000" w:left="1000"/><w:cols w:num="2" w:space="400"/></w:sectPr>
            </w:body></w:document>"#
    );
    let pkg2 = crate::tests::build_test_pkg(&same_geom_doc, &styles, &settings, None, None);
    let lay2 = layout_document_full(&pkg2, &measurer, None, &LayoutOptions::default())
        .expect("matching nextColumn layout");
    assert_eq!(lay2.pages.len(), 1);
    assert_eq!(lay2.pages[0].columns.len(), 2);
    assert!(!lay2.pages[0].columns[0].blocks.is_empty());
    assert!(!lay2.pages[0].columns[1].blocks.is_empty());
}

#[test]
fn tab_followed_by_leading_space_stays_on_line_while_word_wraps() {
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:rFonts w:ascii="Arial" w:hAnsi="Arial"/><w:sz w:val="22"/></w:rPr></w:style></w:styles>"#
    );
    let settings =
        format!(r#"<w:settings xmlns:w="{WML_NS}"><w:defaultTabStop w:val="720"/></w:settings>"#);
    // Content width = 6000 - 2000 = 4000 twips = 200pt (x=50..250). Custom tab at 3800 twips = 190pt fits on line 1.
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p>
                    <w:pPr><w:tabs><w:tab w:val="left" w:pos="3800"/></w:tabs></w:pPr>
                    <w:r><w:t>Prefix text </w:t><w:tab/><w:t xml:space="preserve"> LongFollowingWord</w:t></w:r>
                </w:p>
                <w:sectPr><w:pgSz w:w="6000" w:h="14000"/><w:pgMar w:top="1000" w:right="1000" w:bottom="1000" w:left="1000"/></w:sectPr>
            </w:body></w:document>"#
    );
    let pkg = crate::tests::build_test_pkg(&doc, &styles, &settings, None, None);
    let measurer = bundled_measurer();
    let layout = layout_document_full(&pkg, &measurer, None, &LayoutOptions::default())
        .expect("tab leading space");
    let BlockBox::Paragraph(p) = &layout.pages[0].columns[0].blocks[0] else {
        panic!("expected paragraph");
    };
    assert_eq!(p.lines.len(), 2, "expected 2 lines, got {}", p.lines.len());
    assert!(
        (p.lines[1].runs[0].x_pt - 50.0).abs() < 1.0,
        "wrapped word after tab+space must start at left margin 50pt (not tab stop), got {}",
        p.lines[1].runs[0].x_pt
    );
}

#[test]
fn attr_twips_f64_parses_decimal_and_signed_twips() {
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:sz w:val="20"/></w:rPr></w:style></w:styles>"#
    );
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:tbl>
                    <w:tblPr>
                        <w:tblpPr w:horzAnchor="page" w:vertAnchor="page" w:tblpX="108.0" w:tblpY="0.0"/>
                        <w:tblW w:w="4320.0" w:type="dxa"/>
                    </w:tblPr>
                    <w:tblGrid><w:gridCol w:w="2160.0"/><w:gridCol w:w="2160.0"/></w:tblGrid>
                    <w:tr>
                        <w:trPr><w:trHeight w:val="720.0" w:hRule="exact"/></w:trPr>
                        <w:tc><w:p><w:r><w:t>A</w:t></w:r></w:p></w:tc>
                        <w:tc><w:p><w:r><w:t>B</w:t></w:r></w:p></w:tc>
                    </w:tr>
                </w:tbl>
                <w:sectPr><w:pgSz w:w="10000" w:h="14000"/><w:pgMar w:top="1000" w:right="1000" w:bottom="1000" w:left="1000"/></w:sectPr>
            </w:body></w:document>"#
    );
    let pkg = crate::tests::build_test_pkg(&doc, &styles, &settings, None, None);
    let body = &pkg.main_part().root;
    let tbl = find_wml_child(find_wml_child(body, "body").expect("body"), "tbl").expect("tbl");
    let tbl_pr = find_wml_child(tbl, "tblPr").expect("tblPr");
    let tblp_pr = find_wml_child(tbl_pr, "tblpPr").expect("tblpPr");
    assert!((super::attr_twips_f64(tblp_pr, "tblpX").expect("108.0") - 5.4).abs() < 1e-6);
    assert_eq!(super::attr_twips_f64(tblp_pr, "tblpY"), Some(0.0));
    let grid = find_wml_child(tbl, "tblGrid").expect("tblGrid");
    let col = find_wml_child(grid, "gridCol").expect("gridCol");
    assert!((super::attr_twips_f64(col, "w").expect("2160.0") - 108.0).abs() < 1e-6);

    let measurer = bundled_measurer();
    let layout = layout_document_full(&pkg, &measurer, None, &LayoutOptions::default())
        .expect("decimal twips layout");
    let BlockBox::Table(t) = &layout.pages[0].columns[0].blocks[0] else {
        panic!("expected table");
    };
    assert!((t.rect.x0 - 5.4).abs() < 0.5);
    assert!((t.rect.height() - 36.0).abs() < 0.5);
}

#[test]
fn odd_page_break_checks_physical_page_parity_across_pg_num_restart() {
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:sz w:val="20"/></w:rPr></w:style></w:styles>"#
    );
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"><w:mirrorMargins/></w:settings>"#);
    let doc1 = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p><w:pPr><w:sectPr><w:type w:val="oddPage"/><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1077" w:bottom="1440" w:left="2160"/><w:pgNumType w:fmt="upperRoman"/></w:sectPr></w:pPr><w:r><w:t>Sec 1 odd</w:t></w:r></w:p>
                <w:p><w:pPr><w:sectPr><w:type w:val="oddPage"/><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1077" w:bottom="1440" w:left="2160"/><w:pgNumType w:start="1"/></w:sectPr></w:pPr><w:r><w:t>Sec 2 restart 1</w:t></w:r></w:p>
                <w:p><w:r><w:t>Sec 3 odd no restart</w:t></w:r></w:p>
                <w:sectPr><w:type w:val="oddPage"/><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1077" w:bottom="1440" w:left="2160"/></w:sectPr>
            </w:body></w:document>"#
    );
    let pkg1 = crate::tests::build_test_pkg(&doc1, &styles, &settings, None, None);
    let measurer = bundled_measurer();
    let lay1 = layout_document_full(&pkg1, &measurer, None, &LayoutOptions::default())
        .expect("oddPage restart layout");
    assert_eq!(lay1.pages.len(), 5, "expected 5 pages with fillers");
    assert!(!lay1.pages[0].is_blank_filler);
    assert!(lay1.pages[1].is_blank_filler);
    assert!(!lay1.pages[2].is_blank_filler);
    assert_eq!(lay1.pages[2].display_page_number, 1);
    assert!((lay1.pages[2].columns[0].rect.x0 - 108.0).abs() < 0.5);
    assert!(lay1.pages[3].is_blank_filler);
    assert!(!lay1.pages[4].is_blank_filler);
    assert_eq!(lay1.pages[4].display_page_number, 3);

    // Two-page Sec 1 ends on physical page 2 (even), so oddPage + w:start="1" must NOT insert a blank filler.
    let doc2 = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p><w:r><w:t>Sec 1 p1</w:t><w:br w:type="page"/><w:t>Sec 1 p2</w:t></w:r></w:p>
                <w:p><w:pPr><w:sectPr><w:type w:val="oddPage"/><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1077" w:bottom="1440" w:left="2160"/></w:sectPr></w:pPr></w:p>
                <w:p><w:r><w:t>Sec 2 restart 1 on p3</w:t></w:r></w:p>
                <w:sectPr><w:type w:val="oddPage"/><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1077" w:bottom="1440" w:left="2160"/><w:pgNumType w:start="1"/></w:sectPr>
            </w:body></w:document>"#
    );
    let pkg2 = crate::tests::build_test_pkg(&doc2, &styles, &settings, None, None);
    let lay2 = layout_document_full(&pkg2, &measurer, None, &LayoutOptions::default())
        .expect("even-ending oddPage layout");
    assert_eq!(lay2.pages.len(), 3, "no filler after 2-page Sec 1");
    assert!(!lay2.pages[2].is_blank_filler);
    assert_eq!(lay2.pages[2].display_page_number, 1);
}

#[test]
fn empty_num_fmt_none_marker_does_not_emit_phantom_suffix_tab() {
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}">
                <w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:rFonts w:ascii="Times New Roman" w:hAnsi="Times New Roman"/><w:sz w:val="24"/></w:rPr></w:style>
                <w:style w:type="paragraph" w:styleId="ListPara"><w:basedOn w:val="Normal"/><w:pPr><w:ind w:left="720"/></w:pPr></w:style>
            </w:styles>"#
    );
    let settings =
        format!(r#"<w:settings xmlns:w="{WML_NS}"><w:defaultTabStop w:val="708"/></w:settings>"#);
    let numbering = format!(
        r#"<w:numbering xmlns:w="{WML_NS}">
                <w:abstractNum w:abstractNumId="1">
                    <w:lvl w:ilvl="0">
                        <w:start w:val="1"/>
                        <w:numFmt w:val="none"/>
                        <w:lvlText w:val="%1"/>
                        <w:pPr><w:tabs><w:tab w:val="num" w:pos="0"/></w:tabs><w:ind w:left="0" w:firstLine="0"/></w:pPr>
                    </w:lvl>
                </w:abstractNum>
                <w:num w:numId="1"><w:abstractNumId w:val="1"/></w:num>
            </w:numbering>"#
    );
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p>
                    <w:pPr><w:pStyle w:val="ListPara"/><w:numPr><w:ilvl w:val="0"/><w:numId w:val="1"/></w:numPr></w:pPr>
                    <w:r><w:tab/><w:tab/><w:t>Hello</w:t></w:r>
                </w:p>
                <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
            </w:body></w:document>"#
    );
    let pkg = crate::tests::build_test_pkg(&doc, &styles, &settings, None, Some(&numbering));
    let measurer = bundled_measurer();
    let layout = layout_document_full(&pkg, &measurer, None, &LayoutOptions::default())
        .expect("empty marker tab layout");
    let BlockBox::Paragraph(p) = &layout.pages[0].columns[0].blocks[0] else {
        panic!("expected paragraph");
    };
    let hello_run = p.lines[0]
        .runs
        .iter()
        .find(|r| r.kind == crate::PositionedRunKind::Text)
        .expect("Hello text run");
    // Margin 72.0pt + level indent left=0 + two default tab stops (2 * 35.4pt = 70.8pt) = 142.8pt.
    assert!(
        (hello_run.x_pt - 142.8).abs() < 0.5,
        "empty numFmt=none marker must not add phantom suffix tab: expected 142.8pt, got {}",
        hello_run.x_pt
    );
}

#[test]
fn bidi_paragraph_applies_left_and_first_line_indents_from_right_edge() {
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:sz w:val="24"/></w:rPr></w:style></w:styles>"#
    );
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    // A4 width 11906 dxa = 595.3pt, margins 1440 dxa = 72pt => content [72.0, 523.3].
    // <w:bidi/> with w:left="6480" (324pt) and w:firstLine="720" (36pt) => right edge = 523.3 - 360.0 = 163.3pt.
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p>
                    <w:pPr><w:bidi/><w:ind w:left="6480" w:firstLine="720"/></w:pPr>
                    <w:r><w:rPr><w:rtl/></w:rPr><w:t>مرحبا</w:t></w:r>
                </w:p>
                <w:sectPr><w:pgSz w:w="11906" w:h="16838"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
            </w:body></w:document>"#
    );
    let pkg = crate::tests::build_test_pkg(&doc, &styles, &settings, None, None);
    let measurer = bundled_measurer();
    let layout = layout_document_full(&pkg, &measurer, None, &LayoutOptions::default())
        .expect("bidi indent layout");
    let BlockBox::Paragraph(p) = &layout.pages[0].columns[0].blocks[0] else {
        panic!("expected paragraph");
    };
    let rtl_run = p.lines[0]
        .runs
        .iter()
        .find(|r| r.kind == crate::PositionedRunKind::Text)
        .expect("rtl text run");
    let right_edge = rtl_run.x_pt + rtl_run.width_pt;
    assert!(
        (right_edge - 163.3).abs() < 1.0,
        "RTL w:left+w:firstLine indent must offset from right margin (163.3pt), got right_edge={right_edge}"
    );
}

#[test]
fn bidi_paragraph_preserves_logical_leading_spaces_from_right_edge() {
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:sz w:val="24"/></w:rPr></w:style></w:styles>"#
    );
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let spaces = "                    ";
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p>
                    <w:pPr><w:bidi/></w:pPr>
                    <w:r><w:rPr><w:rtl/></w:rPr><w:t>مرحبا</w:t></w:r>
                </w:p>
                <w:p>
                    <w:pPr><w:bidi/></w:pPr>
                    <w:r><w:rPr><w:rtl/></w:rPr><w:t xml:space="preserve">{spaces}</w:t></w:r>
                    <w:r><w:rPr><w:rtl/></w:rPr><w:t>مرحبا</w:t></w:r>
                </w:p>
                <w:p>
                    <w:pPr><w:bidi/><w:jc w:val="both"/></w:pPr>
                    <w:r><w:rPr><w:rtl/></w:rPr><w:t xml:space="preserve">{spaces}</w:t></w:r>
                    <w:r><w:rPr><w:rtl/></w:rPr><w:t>مرحبا</w:t></w:r>
                </w:p>
                <w:sectPr><w:pgSz w:w="11906" w:h="16838"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
            </w:body></w:document>"#
    );
    let pkg = crate::tests::build_test_pkg(&doc, &styles, &settings, None, None);
    let measurer = bundled_measurer();
    let layout = layout_document_full(&pkg, &measurer, None, &LayoutOptions::default())
        .expect("bidi leading spaces layout");
    let col_right = layout.pages[0].columns[0].rect.x1;
    let non_space_x = |para_idx: usize| -> (f64, f64, f64) {
        let BlockBox::Paragraph(p) = &layout.pages[0].columns[0].blocks[para_idx] else {
            panic!("expected paragraph {para_idx}");
        };
        let line = &p.lines[0];
        let mut min_word_x = f64::INFINITY;
        let mut max_word_x = f64::NEG_INFINITY;
        let mut line_max_x = f64::NEG_INFINITY;
        for r in line
            .runs
            .iter()
            .filter(|r| r.kind == crate::PositionedRunKind::Text)
        {
            line_max_x = line_max_x.max(r.x_pt + r.width_pt);
            if r.utf16_len == 5 {
                min_word_x = min_word_x.min(r.x_pt);
                max_word_x = max_word_x.max(r.x_pt + r.width_pt);
            }
        }
        (min_word_x, max_word_x, line_max_x)
    };

    let (p0_min, p0_max, _) = non_space_x(0);
    assert!(
        (p0_max - col_right).abs() < 1.0,
        "baseline RTL word should flush right to {col_right}, got {p0_max}"
    );

    for (idx, label) in [(1usize, "default RTL"), (2usize, "bidi both last line")] {
        let (pi_min, pi_max, pi_line_max) = non_space_x(idx);
        assert!(
            (pi_line_max - col_right).abs() < 1.0,
            "{label}: leading space run must anchor near right margin {col_right}, got {pi_line_max}"
        );
        let shift = p0_min - pi_min;
        assert!(
            shift >= 30.0 && (p0_max - pi_max) >= 30.0,
            "{label}: logical leading spaces must push word left >=30pt (got shift={shift}, p0_min={p0_min}, pi_min={pi_min}, p0_max={p0_max}, pi_max={pi_max})"
        );
    }
}

#[test]
fn bidi_paragraph_trims_logical_trailing_spaces_for_center_and_left_alignment() {
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:sz w:val="24"/></w:rPr></w:style></w:styles>"#
    );
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let spaces = "                    ";
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p>
                    <w:pPr><w:bidi/><w:jc w:val="center"/></w:pPr>
                    <w:r><w:rPr><w:rtl/></w:rPr><w:t>مرحبا</w:t></w:r>
                </w:p>
                <w:p>
                    <w:pPr><w:bidi/><w:jc w:val="center"/></w:pPr>
                    <w:r><w:rPr><w:rtl/></w:rPr><w:t>مرحبا</w:t></w:r>
                    <w:r><w:rPr><w:rtl/></w:rPr><w:t xml:space="preserve">{spaces}</w:t></w:r>
                </w:p>
                <w:p>
                    <w:pPr><w:bidi/><w:jc w:val="right"/></w:pPr>
                    <w:r><w:rPr><w:rtl/></w:rPr><w:t>مرحبا</w:t></w:r>
                </w:p>
                <w:p>
                    <w:pPr><w:bidi/><w:jc w:val="right"/></w:pPr>
                    <w:r><w:rPr><w:rtl/></w:rPr><w:t>مرحبا</w:t></w:r>
                    <w:r><w:rPr><w:rtl/></w:rPr><w:t xml:space="preserve">{spaces}</w:t></w:r>
                </w:p>
                <w:sectPr><w:pgSz w:w="11906" w:h="16838"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
            </w:body></w:document>"#
    );
    let pkg = crate::tests::build_test_pkg(&doc, &styles, &settings, None, None);
    let measurer = bundled_measurer();
    let layout = layout_document_full(&pkg, &measurer, None, &LayoutOptions::default())
        .expect("bidi trailing spaces layout");
    let col_left = layout.pages[0].columns[0].rect.x0;
    let word_x0 = |para_idx: usize| -> f64 {
        let BlockBox::Paragraph(p) = &layout.pages[0].columns[0].blocks[para_idx] else {
            panic!("expected paragraph {para_idx}");
        };
        p.lines[0]
            .runs
            .iter()
            .filter(|r| r.kind == crate::PositionedRunKind::Text && r.utf16_len == 5)
            .map(|r| r.x_pt)
            .reduce(f64::min)
            .expect("non-space rtl word run")
    };

    let c0 = word_x0(0);
    let c1 = word_x0(1);
    assert!(
        (c0 - c1).abs() < 1.0,
        "centered RTL must trim logical trailing spaces on visual left: c0={c0}, c1={c1}"
    );

    let l0 = word_x0(2);
    let l1 = word_x0(3);
    assert!(
        (l0 - col_left).abs() < 1.0 && (l1 - col_left).abs() < 1.0,
        "visual-left RTL must trim logical trailing spaces on visual left: col_left={col_left}, l0={l0}, l1={l1}"
    );
}

#[test]
fn cjk_balance_single_byte_double_byte_width_does_not_double_add_east_asian_space() {
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}">
                <w:style w:type="paragraph" w:default="1" w:styleId="Normal">
                    <w:rPr>
                        <w:rFonts w:ascii="Times New Roman" w:hAnsi="Times New Roman" w:eastAsia="宋体"/>
                        <w:sz w:val="28"/>
                    </w:rPr>
                </w:style>
            </w:styles>"#
    );
    let settings = format!(
        r#"<w:settings xmlns:w="{WML_NS}"><w:compat><w:balanceSingleByteDoubleByteWidth/></w:compat></w:settings>"#
    );
    let spaces = "              "; // 14 ASCII spaces * 7.0pt (0.5em @ 14pt) = 98.0pt
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p><w:r><w:t xml:space="preserve">{spaces}方式查阅</w:t></w:r></w:p>
                <w:p><w:r><w:t xml:space="preserve">{spaces}</w:t></w:r><w:r><w:t>方式查阅</w:t></w:r></w:p>
                <w:p><w:r><w:t xml:space="preserve">{spaces}方式查阅甲方有关的会计账目及财务凭证记录明细清单</w:t></w:r></w:p>
                <w:sectPr><w:pgSz w:w="11906" w:h="16838"/><w:pgMar w:top="1200" w:right="1460" w:bottom="1200" w:left="1600"/></w:sectPr>
            </w:body></w:document>"#
    );
    let pkg = crate::tests::build_test_pkg(&doc, &styles, &settings, None, None);
    let measurer = bundled_measurer();
    let layout = layout_document_full(&pkg, &measurer, None, &LayoutOptions::default())
        .expect("cjk balanced space layout");
    let col_left = layout.pages[0].columns[0].rect.x0;

    let first_cjk_x = |para_idx: usize| -> f64 {
        let BlockBox::Paragraph(p) = &layout.pages[0].columns[0].blocks[para_idx] else {
            panic!("expected paragraph {para_idx}");
        };
        let line = &p.lines[0];
        for r in line
            .runs
            .iter()
            .filter(|r| r.kind == crate::PositionedRunKind::Text)
        {
            if r.utf16_len == 18
                && let Some(g) = r.glyphs.get(14)
            {
                return f64::from(g.x_pt);
            }
            if r.utf16_len == 4
                && let Some(g) = r.glyphs.first()
            {
                return f64::from(g.x_pt);
            }
        }
        panic!("missing CJK glyph in para {para_idx}");
    };

    let x0 = first_cjk_x(0);
    let x1 = first_cjk_x(1);
    let offset0 = x0 - col_left;
    let offset1 = x1 - col_left;
    assert!(
        (offset0 - 98.0).abs() < 1.5,
        "single-run CJK balanced spaces must equal 14 * 7.0pt = 98.0pt, got {offset0}"
    );
    assert!(
        (offset1 - 98.0).abs() < 1.5,
        "split-run CJK balanced spaces must equal 14 * 7.0pt = 98.0pt, got {offset1}"
    );
    assert!(
        (x0 - x1).abs() < 0.5,
        "single-run and split-run leading CJK spaces must match: x0={x0}, x1={x1}"
    );

    let BlockBox::Paragraph(p2) = &layout.pages[0].columns[0].blocks[2] else {
        panic!("expected paragraph 2");
    };
    let line0 = &p2.lines[0];
    let glyph_end_x = line0
        .runs
        .iter()
        .filter_map(|r| r.glyphs.last().map(|g| f64::from(g.x_pt + g.advance_pt)))
        .reduce(f64::max)
        .expect("last glyph");
    let run_end_x = line0
        .runs
        .iter()
        .map(|r| r.x_pt + r.width_pt)
        .reduce(f64::max)
        .expect("last run");
    assert!(
        (glyph_end_x - run_end_x).abs() < 0.5,
        "measured width and emitted glyph positions must stay consistent: glyph_end_x={glyph_end_x}, run_end_x={run_end_x}"
    );
}

#[test]
fn bidi_kashida_last_line_aligns_right_without_stretching_letters() {
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:sz w:val="28"/><w:szCs w:val="28"/></w:rPr></w:style></w:styles>"#
    );
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p><w:pPr><w:bidi/><w:jc w:val="lowKashida"/></w:pPr><w:r><w:rPr><w:rtl/></w:rPr><w:t>مرحبا بالعالم</w:t></w:r></w:p>
                <w:p><w:pPr><w:bidi/><w:jc w:val="mediumKashida"/></w:pPr><w:r><w:rPr><w:rtl/></w:rPr><w:t>مرحبا بالعالم</w:t></w:r></w:p>
                <w:p><w:pPr><w:bidi/><w:jc w:val="highKashida"/></w:pPr><w:r><w:rPr><w:rtl/></w:rPr><w:t>مرحبا بالعالم</w:t></w:r></w:p>
                <w:sectPr><w:pgSz w:w="11906" w:h="16838"/><w:pgMar w:top="1134" w:right="1134" w:bottom="1134" w:left="1134"/></w:sectPr>
            </w:body></w:document>"#
    );
    let pkg = crate::tests::build_test_pkg(&doc, &styles, &settings, None, None);
    let measurer = bundled_measurer();
    let layout = layout_document_full(&pkg, &measurer, None, &LayoutOptions::default())
        .expect("bidi kashida layout");
    let col_right = layout.pages[0].columns[0].rect.x1;
    for (idx, label) in ["lowKashida", "mediumKashida", "highKashida"]
        .into_iter()
        .enumerate()
    {
        let BlockBox::Paragraph(p) = &layout.pages[0].columns[0].blocks[idx] else {
            panic!("expected paragraph {idx}");
        };
        let line = &p.lines[0];
        let min_x = line
            .runs
            .iter()
            .map(|r| r.x_pt)
            .reduce(f64::min)
            .expect("run");
        let max_x = line
            .runs
            .iter()
            .map(|r| r.x_pt + r.width_pt)
            .reduce(f64::max)
            .expect("run");
        assert!(
            (max_x - col_right).abs() < 1.0,
            "{label}: last line must align right to {col_right}, got {max_x}"
        );
        let span = max_x - min_x;
        assert!(
            span < 150.0,
            "{label}: last line must not stretch letters across line width (span={span})"
        );
    }
}

#[test]
fn bidi_tabbed_paragraph_advances_from_right_margin_leftward() {
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:sz w:val="28"/><w:szCs w:val="28"/></w:rPr></w:style></w:styles>"#
    );
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p>
                    <w:pPr><w:bidi/><w:jc w:val="lowKashida"/></w:pPr>
                    <w:r><w:tab/></w:r>
                    <w:r><w:rPr><w:rtl/></w:rPr><w:t>قسم : العلوم</w:t></w:r>
                </w:p>
                <w:p>
                    <w:pPr><w:bidi/></w:pPr>
                    <w:r><w:rPr><w:rtl/></w:rPr><w:t>أول</w:t></w:r>
                    <w:r><w:tab/></w:r>
                    <w:r><w:rPr><w:rtl/></w:rPr><w:t>ثاني</w:t></w:r>
                </w:p>
                <w:sectPr><w:pgSz w:w="11906" w:h="16838"/><w:pgMar w:top="1134" w:right="1134" w:bottom="1134" w:left="1134"/></w:sectPr>
            </w:body></w:document>"#
    );
    let pkg = crate::tests::build_test_pkg(&doc, &styles, &settings, None, None);
    let measurer = bundled_measurer();
    let layout = layout_document_full(&pkg, &measurer, None, &LayoutOptions::default())
        .expect("bidi tabbed layout");
    let col_right = layout.pages[0].columns[0].rect.x1;

    let BlockBox::Paragraph(p0) = &layout.pages[0].columns[0].blocks[0] else {
        panic!("expected paragraph 0");
    };
    let p0_right = p0.lines[0]
        .runs
        .iter()
        .filter(|r| r.kind == crate::PositionedRunKind::Text)
        .map(|r| r.x_pt + r.width_pt)
        .reduce(f64::max)
        .expect("p0 text run");
    assert!(
        (p0_right - (col_right - 36.0)).abs() < 1.0,
        "leading RTL tab must stop at col_right - 36pt ({}), got {p0_right}",
        col_right - 36.0
    );

    let BlockBox::Paragraph(p1) = &layout.pages[0].columns[0].blocks[1] else {
        panic!("expected paragraph 1");
    };
    let text_runs: Vec<_> = p1.lines[0]
        .runs
        .iter()
        .filter(|r| r.kind == crate::PositionedRunKind::Text)
        .collect();
    assert_eq!(text_runs.len(), 2);
    let seg0 = text_runs
        .iter()
        .copied()
        .min_by_key(|r| r.utf16_start)
        .expect("seg0");
    let seg1 = text_runs
        .iter()
        .copied()
        .max_by_key(|r| r.utf16_start)
        .expect("seg1");
    assert!(
        (seg0.x_pt + seg0.width_pt - col_right).abs() < 1.0,
        "RTL first segment must flush right at {col_right}, got {}",
        seg0.x_pt + seg0.width_pt
    );
    assert!(
        seg1.x_pt + seg1.width_pt < seg0.x_pt - 1.0
            && (seg1.x_pt + seg1.width_pt - (col_right - 36.0)).abs() < 1.0,
        "RTL second tabbed segment [{}, {}] must sit at col_right - 36pt ({}) strictly left of first segment [{}, {}]",
        seg1.x_pt,
        seg1.x_pt + seg1.width_pt,
        col_right - 36.0,
        seg0.x_pt,
        seg0.x_pt + seg0.width_pt
    );
}

#[test]
fn empty_paragraph_uses_mark_run_style_for_height_and_cs_lane() {
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:sz w:val="24"/><w:szCs w:val="24"/></w:rPr></w:style></w:styles>"#
    );
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p>
                    <w:pPr><w:rPr><w:sz w:val="2"/><w:szCs w:val="22"/></w:rPr></w:pPr>
                </w:p>
                <w:p>
                    <w:pPr><w:bidi/><w:rPr><w:rtl/><w:sz w:val="12"/><w:szCs w:val="36"/></w:rPr></w:pPr>
                </w:p>
                <w:p>
                    <w:pPr><w:rPr><w:sz w:val="12"/><w:szCs w:val="36"/></w:rPr></w:pPr>
                </w:p>
                <w:p/>
                <w:p>
                    <w:pPr><w:rPr><w:rFonts w:ascii="Times New Roman" w:hAnsi="Times New Roman"/><w:sz w:val="24"/></w:rPr></w:pPr>
                </w:p>
                <w:p>
                    <w:r><w:rPr><w:rFonts w:ascii="Times New Roman" w:hAnsi="Times New Roman"/><w:sz w:val="24"/></w:rPr><w:t>X</w:t></w:r>
                </w:p>
                <w:sectPr><w:pgSz w:w="11906" w:h="16838"/><w:pgMar w:top="1134" w:right="1134" w:bottom="1134" w:left="1134"/></w:sectPr>
            </w:body></w:document>"#
    );
    let pkg = crate::tests::build_test_pkg(&doc, &styles, &settings, None, None);
    let measurer = bundled_measurer();
    let layout = layout_document_full(&pkg, &measurer, None, &LayoutOptions::default())
        .expect("empty paragraph mark style layout");
    let blocks = &layout.pages[0].columns[0].blocks;

    let BlockBox::Paragraph(p_ltr_tiny) = &blocks[0] else {
        panic!("expected paragraph 0");
    };
    let BlockBox::Paragraph(p_rtl_cs) = &blocks[1] else {
        panic!("expected paragraph 1");
    };
    let BlockBox::Paragraph(p_ltr_small) = &blocks[2] else {
        panic!("expected paragraph 2");
    };
    let BlockBox::Paragraph(p_default) = &blocks[3] else {
        panic!("expected paragraph 3");
    };
    let BlockBox::Paragraph(p_tnr_empty) = &blocks[4] else {
        panic!("expected paragraph 4");
    };
    let BlockBox::Paragraph(p_tnr_text) = &blocks[5] else {
        panic!("expected paragraph 5");
    };

    let h_ltr_tiny = p_ltr_tiny.empty_line_height_pt;
    let h_rtl_cs = p_rtl_cs.empty_line_height_pt;
    let h_ltr_small = p_ltr_small.empty_line_height_pt;
    let h_default = p_default.empty_line_height_pt;
    let h_tnr_empty = p_tnr_empty.empty_line_height_pt;
    let h_tnr_text = p_tnr_text.lines[0].rect.height();

    assert!(
        h_ltr_tiny < 3.0 && p_ltr_tiny.rect.height() < 3.0,
        "1pt LTR mark_run_style must shrink empty paragraph height, got empty={h_ltr_tiny} rect={}",
        p_ltr_tiny.rect.height()
    );
    assert!(
        h_rtl_cs > 18.0 && h_rtl_cs > h_ltr_small * 2.0,
        "18pt RTL/CS mark_run_style ({h_rtl_cs}) must outweigh 6pt LTR mark ({h_ltr_small})"
    );
    assert!(
        h_default > 12.0 && p_default.rect.height() > 12.0,
        "empty paragraph without pPr/rPr must retain 12pt default_run_style height, got empty={h_default} rect={}",
        p_default.rect.height()
    );
    assert!(
        (h_tnr_empty - h_tnr_text).abs() < 0.1,
        "empty 12pt TNR height ({h_tnr_empty}) must match non-empty line height ({h_tnr_text}) within 0.1pt"
    );
}

#[test]
fn mirror_indents_swaps_left_right_on_even_pages_and_across_page_splits() {
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:sz w:val="22"/></w:rPr></w:style></w:styles>"#
    );
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let long_mirror = "Word ".repeat(350);
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p>
                    <w:pPr>
                        <w:mirrorIndents/>
                        <w:ind w:left="1440" w:right="360"/>
                        <w:pBdr><w:left w:val="single" w:sz="8" w:space="4" w:color="112233"/></w:pBdr>
                    </w:pPr>
                    <w:r><w:t>Odd page mirrored paragraph</w:t></w:r>
                </w:p>
                <w:p><w:r><w:br w:type="page"/></w:r></w:p>
                <w:p>
                    <w:pPr>
                        <w:mirrorIndents/>
                        <w:ind w:left="1440" w:right="360"/>
                        <w:pBdr><w:left w:val="single" w:sz="8" w:space="4" w:color="112233"/></w:pBdr>
                    </w:pPr>
                    <w:r><w:t>Even page mirrored paragraph</w:t></w:r>
                </w:p>
                <w:p>
                    <w:pPr><w:mirrorIndents/><w:ind w:left="1440" w:right="360"/></w:pPr>
                </w:p>
                <w:p><w:r><w:br w:type="page"/></w:r></w:p>
                <w:p>
                    <w:pPr><w:mirrorIndents/><w:ind w:left="1440" w:right="360"/></w:pPr>
                    <w:r><w:t>{long_mirror}</w:t></w:r>
                </w:p>
                <w:sectPr><w:pgSz w:w="12240" w:h="4320"/><w:pgMar w:top="720" w:right="1440" w:bottom="720" w:left="1440"/></w:sectPr>
            </w:body></w:document>"#
    );
    let pkg = crate::tests::build_test_pkg(&doc, &styles, &settings, None, None);
    let measurer = bundled_measurer();
    let layout = layout_document_full(&pkg, &measurer, None, &LayoutOptions::default())
        .expect("mirror indents layout");
    assert!(
        layout.pages.len() >= 5,
        "long_mirror must split across odd (p3) -> even (p4) -> odd (p5), got {} pages",
        layout.pages.len()
    );

    let BlockBox::Paragraph(p_odd) = &layout.pages[0].columns[0].blocks[0] else {
        panic!("expected p_odd");
    };
    let BlockBox::Paragraph(p_even) = &layout.pages[1].columns[0].blocks[0] else {
        panic!("expected p_even");
    };
    let BlockBox::Paragraph(p_even_empty) = &layout.pages[1].columns[0].blocks[1] else {
        panic!("expected p_even_empty");
    };
    let BlockBox::Paragraph(p_split_odd1) = &layout.pages[2].columns[0].blocks[0] else {
        panic!("expected p_split_odd1");
    };
    let BlockBox::Paragraph(p_split_even) = &layout.pages[3].columns[0].blocks[0] else {
        panic!("expected p_split_even");
    };
    let BlockBox::Paragraph(p_split_odd2) = &layout.pages[4].columns[0].blocks[0] else {
        panic!("expected p_split_odd2");
    };

    // Same paragraph splits across odd -> even -> odd boundaries.
    assert_eq!(p_split_odd1.paragraph_id, p_split_even.paragraph_id);
    assert_eq!(p_split_even.paragraph_id, p_split_odd2.paragraph_id);

    // Page 1 (odd): margin_left=72 + indent_left=72 = 144pt.
    assert!((p_odd.lines[0].rect.x0 - 144.0).abs() < 0.5);
    // Page 2 (even): left/right swapped -> margin_left=72 + indent_right=18 = 90pt!
    assert!((p_even.lines[0].rect.x0 - 90.0).abs() < 0.5);
    assert!((p_even_empty.empty_caret_x_pt - 90.0).abs() < 0.5);
    // Split paragraph: Page 3 (odd) x0=144pt, Page 4 (even) x0=90pt, Page 5 (odd) x0=144pt.
    assert!((p_split_odd1.lines[0].rect.x0 - 144.0).abs() < 0.5);
    assert!((p_split_even.lines[0].rect.x0 - 90.0).abs() < 0.5);
    assert!((p_split_odd2.lines[0].rect.x0 - 144.0).abs() < 0.5);
    let even_max_x1 = p_split_even
        .lines
        .iter()
        .map(|l| l.rect.x1)
        .fold(0.0_f64, f64::max);
    assert!(
        even_max_x1 <= 468.5,
        "even page swapped right indent (72pt) must keep lines <= 468pt, got {even_max_x1}"
    );
    // Paragraph border left edge follows swapped indent on even page.
    let bdr_odd = p_odd
        .borders
        .iter()
        .find(|b| b.edge == crate::BorderEdgeKind::Left)
        .expect("odd left border");
    let bdr_even = p_even
        .borders
        .iter()
        .find(|b| b.edge == crate::BorderEdgeKind::Left)
        .expect("even left border");
    assert!(bdr_even.rect.x1 < bdr_odd.rect.x1 - 40.0);

    // MultiLine composer on even page matches explicit swapped indents under MultiLine.
    let ml_text = "Alpha beta gamma delta epsilon zeta eta theta iota kappa lambda mu nu xi omicron pi rho sigma tau.";
    let ml_mirrored_doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p><w:r><w:t>Page 1</w:t></w:r></w:p>
                <w:p><w:r><w:br w:type="page"/></w:r></w:p>
                <w:p>
                    <w:pPr><w:mirrorIndents/><w:ind w:left="1440" w:right="360"/></w:pPr>
                    <w:r><w:t>{ml_text}</w:t></w:r>
                </w:p>
                <w:sectPr><w:pgSz w:w="6480" w:h="15840"/><w:pgMar w:top="720" w:right="720" w:bottom="720" w:left="720"/></w:sectPr>
            </w:body></w:document>"#
    );
    let ml_swapped_doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p><w:r><w:t>Page 1</w:t></w:r></w:p>
                <w:p><w:r><w:br w:type="page"/></w:r></w:p>
                <w:p>
                    <w:pPr><w:ind w:left="360" w:right="1440"/></w:pPr>
                    <w:r><w:t>{ml_text}</w:t></w:r>
                </w:p>
                <w:sectPr><w:pgSz w:w="6480" w:h="15840"/><w:pgMar w:top="720" w:right="720" w:bottom="720" w:left="720"/></w:sectPr>
            </w:body></w:document>"#
    );
    let ml_opts = LayoutOptions {
        paragraph_composer: Some(rocx_contracts::ParagraphComposerMode::MultiLine),
        ..LayoutOptions::default()
    };
    let ml_mirrored = layout_document_full(
        &crate::tests::build_test_pkg(&ml_mirrored_doc, &styles, &settings, None, None),
        &measurer,
        None,
        &ml_opts,
    )
    .expect("ml mirrored");
    let ml_swapped = layout_document_full(
        &crate::tests::build_test_pkg(&ml_swapped_doc, &styles, &settings, None, None),
        &measurer,
        None,
        &ml_opts,
    )
    .expect("ml swapped");
    let BlockBox::Paragraph(p_ml_m) = &ml_mirrored.pages[1].columns[0].blocks[0] else {
        panic!("p_ml_m");
    };
    let BlockBox::Paragraph(p_ml_s) = &ml_swapped.pages[1].columns[0].blocks[0] else {
        panic!("p_ml_s");
    };
    assert!(p_ml_m.lines.len() >= 3);
    let m_breaks: Vec<(u32, u32)> = p_ml_m
        .lines
        .iter()
        .map(|l| (l.utf16_start, l.utf16_end))
        .collect();
    let s_breaks: Vec<(u32, u32)> = p_ml_s
        .lines
        .iter()
        .map(|l| (l.utf16_start, l.utf16_end))
        .collect();
    assert_eq!(m_breaks, s_breaks);
    assert!((p_ml_m.lines[0].rect.x0 - 54.0).abs() < 0.5);
}

#[test]
fn compat_swap_borders_facing_pages_and_suppress_sp_bf_after_pg_brk() {
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:sz w:val="22"/></w:rPr></w:style></w:styles>"#
    );
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p>
                    <w:pPr><w:pBdr><w:left w:val="single" w:sz="12" w:space="4" w:color="FF0000"/></w:pBdr></w:pPr>
                    <w:r><w:t>Odd page border</w:t></w:r>
                </w:p>
                <w:p><w:r><w:br w:type="page"/></w:r></w:p>
                <w:p>
                    <w:pPr>
                        <w:spacing w:before="480"/>
                        <w:pBdr><w:left w:val="single" w:sz="12" w:space="4" w:color="FF0000"/></w:pBdr>
                    </w:pPr>
                    <w:r><w:t>Even page after break</w:t></w:r>
                </w:p>
                <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
            </w:body></w:document>"#
    );
    let measurer = bundled_measurer();

    // Without suppressSpBfAfterPgBrk (Legacy): space_before=24pt kept after explicit page break.
    let s_swap = format!(
        r#"<w:settings xmlns:w="{WML_NS}"><w:compat><w:swapBordersFacingPages/></w:compat></w:settings>"#
    );
    let l_swap = layout_document_full(
        &crate::tests::build_test_pkg(&doc, &styles, &s_swap, None, None),
        &measurer,
        None,
        &LayoutOptions::default(),
    )
    .expect("swap borders layout");
    let BlockBox::Paragraph(p_odd) = &l_swap.pages[0].columns[0].blocks[0] else {
        panic!("expected p_odd");
    };
    let BlockBox::Paragraph(p_even) = &l_swap.pages[1].columns[0].blocks[0] else {
        panic!("expected p_even");
    };
    assert!(
        p_odd
            .borders
            .iter()
            .any(|b| b.edge == crate::BorderEdgeKind::Right)
    );
    assert!(
        !p_odd
            .borders
            .iter()
            .any(|b| b.edge == crate::BorderEdgeKind::Left)
    );
    assert!(
        p_even
            .borders
            .iter()
            .any(|b| b.edge == crate::BorderEdgeKind::Left)
    );
    assert!((p_even.space_before_collapsed_pt - 24.0).abs() < 0.1);

    // With suppressSpBfAfterPgBrk: space_before is suppressed after explicit page break.
    let s_supp = format!(
        r#"<w:settings xmlns:w="{WML_NS}"><w:compat><w:suppressSpBfAfterPgBrk/></w:compat></w:settings>"#
    );
    let l_supp = layout_document_full(
        &crate::tests::build_test_pkg(&doc, &styles, &s_supp, None, None),
        &measurer,
        None,
        &LayoutOptions::default(),
    )
    .expect("suppress sp_bf layout");
    let BlockBox::Paragraph(p_even_supp) = &l_supp.pages[1].columns[0].blocks[0] else {
        panic!("expected p_even_supp");
    };
    assert!((p_even_supp.space_before_collapsed_pt - 0.0).abs() < 0.01);
}

#[test]
fn compat_spacing_flags_space_for_ul_no_leading_wp6_top_and_bottom() {
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:sz w:val="24"/></w:rPr></w:style></w:styles>"#
    );
    let ul_doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p><w:r><w:rPr><w:u w:val="single"/></w:rPr><w:t>Underlined line</w:t></w:r></w:p>
                <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
            </w:body></w:document>"#
    );
    let measurer = bundled_measurer();
    let l_base = layout_document_full(
        &crate::tests::build_test_pkg(
            &ul_doc,
            &styles,
            &format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#),
            None,
            None,
        ),
        &measurer,
        None,
        &LayoutOptions::default(),
    )
    .expect("base ul");
    let l_ul = layout_document_full(
            &crate::tests::build_test_pkg(
                &ul_doc,
                &styles,
                &format!(r#"<w:settings xmlns:w="{WML_NS}"><w:compat><w:spaceForUL/></w:compat></w:settings>"#),
                None,
                None,
            ),
            &measurer,
            None,
            &LayoutOptions::default(),
        )
        .expect("spaceForUL");
    let BlockBox::Paragraph(p_base) = &l_base.pages[0].columns[0].blocks[0] else {
        panic!("base p");
    };
    let BlockBox::Paragraph(p_ul) = &l_ul.pages[0].columns[0].blocks[0] else {
        panic!("ul p");
    };
    assert!(p_ul.lines[0].rect.height() > p_base.lines[0].rect.height() + 0.5);

    let l_wp6 = layout_document_full(
            &crate::tests::build_test_pkg(
                &ul_doc,
                &styles,
                &format!(r#"<w:settings xmlns:w="{WML_NS}"><w:compat><w:noLeading/><w:truncateFontHeightsLikeWP6/></w:compat></w:settings>"#),
                None,
                None,
            ),
            &measurer,
            None,
            &LayoutOptions::default(),
        )
        .expect("wp6");
    let BlockBox::Paragraph(p_wp6) = &l_wp6.pages[0].columns[0].blocks[0] else {
        panic!("wp6 p");
    };
    assert!((p_wp6.lines[0].rect.height() - p_wp6.lines[0].rect.height().floor()).abs() < 1e-6);

    // suppressTopSpacing collapses exact 36pt line spacing on page top line.
    // suppressBottomSpacing keeps last line on page when exact spacing (36pt) overflows slightly.
    let top_bot_doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p><w:pPr><w:spacing w:line="720" w:lineRule="exact"/></w:pPr><w:r><w:t>Line 1</w:t></w:r></w:p>
                <w:p><w:pPr><w:spacing w:line="720" w:lineRule="exact"/></w:pPr><w:r><w:t>Line 2</w:t></w:r></w:p>
                <w:sectPr><w:pgSz w:w="6000" w:h="2000"/><w:pgMar w:top="200" w:right="400" w:bottom="280" w:left="400"/></w:sectPr>
            </w:body></w:document>"#
    );
    // Page height = 100pt, top=10pt, bottom=14pt -> avail_h = 76pt (Line1 normal=36, Line2 normal=36, both fit = 72pt).
    // Make avail_h = 62pt (bottom=560 -> 28pt, top=200 -> 10pt, height=2000 -> 100pt => avail_h=62pt):
    // Base: 36 + 36 = 72 > 62 -> 2 pages. With suppressTopSpacing + suppressBottomSpacing: both fit on 1 page!
    let tight_doc = top_bot_doc.replace(r#"w:bottom="280""#, r#"w:bottom="560""#);
    let l_tight_base = layout_document_full(
        &crate::tests::build_test_pkg(
            &tight_doc,
            &styles,
            &format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#),
            None,
            None,
        ),
        &measurer,
        None,
        &LayoutOptions::default(),
    )
    .expect("tight base");
    assert_eq!(l_tight_base.pages.len(), 2);

    let l_tight_supp = layout_document_full(
            &crate::tests::build_test_pkg(
                &tight_doc,
                &styles,
                &format!(r#"<w:settings xmlns:w="{WML_NS}"><w:compat><w:suppressTopSpacing/><w:suppressBottomSpacing/></w:compat></w:settings>"#),
                None,
                None,
            ),
            &measurer,
            None,
            &LayoutOptions::default(),
        )
        .expect("tight suppressed");
    assert_eq!(l_tight_supp.pages.len(), 1);
    let BlockBox::Paragraph(p_top) = &l_tight_supp.pages[0].columns[0].blocks[0] else {
        panic!("top p");
    };
    assert!(p_top.lines[0].rect.height() < 25.0);
}

#[test]
fn compat_line_break_flags_wrap_trail_spaces_forget_tab_backslash_hangul_and_ea_rules() {
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:sz w:val="22"/></w:rPr></w:style></w:styles>"#
    );
    let measurer = bundled_measurer();

    // 1) wrapTrailSpaces wraps overflowing trailing spaces onto line 2.
    let spaces = " ".repeat(40);
    let trail_doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p><w:r><w:t xml:space="preserve">Alpha{spaces}</w:t></w:r></w:p>
                <w:sectPr><w:pgSz w:w="2880" w:h="7200"/><w:pgMar w:top="360" w:right="360" w:bottom="360" w:left="360"/></w:sectPr>
            </w:body></w:document>"#
    );
    let l_no_wrap = layout_document_full(
        &crate::tests::build_test_pkg(
            &trail_doc,
            &styles,
            &format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#),
            None,
            None,
        ),
        &measurer,
        None,
        &LayoutOptions::default(),
    )
    .expect("no wrap trail");
    let l_wrap_trail = layout_document_full(
            &crate::tests::build_test_pkg(
                &trail_doc,
                &styles,
                &format!(r#"<w:settings xmlns:w="{WML_NS}"><w:compat><w:wrapTrailSpaces/></w:compat></w:settings>"#),
                None,
                None,
            ),
            &measurer,
            None,
            &LayoutOptions::default(),
        )
        .expect("wrap trail");
    let BlockBox::Paragraph(p_no_wt) = &l_no_wrap.pages[0].columns[0].blocks[0] else {
        panic!("p_no_wt");
    };
    let BlockBox::Paragraph(p_wt) = &l_wrap_trail.pages[0].columns[0].blocks[0] else {
        panic!("p_wt");
    };
    assert_eq!(p_no_wt.lines.len(), 1);
    assert!(p_wt.lines.len() >= 2);

    // 2) forgetLastTabAlignment aligns right-aligned paragraph with trailing tab.
    let tab_doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p>
                    <w:pPr><w:jc w:val="right"/><w:tabs><w:tab w:val="right" w:pos="2880"/></w:tabs></w:pPr>
                    <w:r><w:t>Title</w:t><w:tab/></w:r>
                </w:p>
                <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
            </w:body></w:document>"#
    );
    let l_tab_def = layout_document_full(
        &crate::tests::build_test_pkg(
            &tab_doc,
            &styles,
            &format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#),
            None,
            None,
        ),
        &measurer,
        None,
        &LayoutOptions::default(),
    )
    .expect("tab def");
    let l_tab_forget = layout_document_full(
            &crate::tests::build_test_pkg(
                &tab_doc,
                &styles,
                &format!(r#"<w:settings xmlns:w="{WML_NS}"><w:compat><w:forgetLastTabAlignment/></w:compat></w:settings>"#),
                None,
                None,
            ),
            &measurer,
            None,
            &LayoutOptions::default(),
        )
        .expect("tab forget");
    let BlockBox::Paragraph(p_td) = &l_tab_def.pages[0].columns[0].blocks[0] else {
        panic!("p_td");
    };
    let BlockBox::Paragraph(p_tf) = &l_tab_forget.pages[0].columns[0].blocks[0] else {
        panic!("p_tf");
    };
    assert!(p_tf.lines[0].runs[0].x_pt > p_td.lines[0].runs[0].x_pt + 200.0);

    // 3) doNotLeaveBackslashAlone maps `\` to `¥` with identical UTF-16 span.
    let bs_doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p><w:r><w:t>C:\dir</w:t></w:r></w:p>
                <w:p><w:r><w:t>C:¥dir</w:t></w:r></w:p>
            </w:body></w:document>"#
    );
    let l_bs = layout_document_full(
            &crate::tests::build_test_pkg(
                &bs_doc,
                &styles,
                &format!(r#"<w:settings xmlns:w="{WML_NS}"><w:compat><w:doNotLeaveBackslashAlone/></w:compat></w:settings>"#),
                None,
                None,
            ),
            &measurer,
            None,
            &LayoutOptions::default(),
        )
        .expect("backslash yen");
    let BlockBox::Paragraph(p_bs) = &l_bs.pages[0].columns[0].blocks[0] else {
        panic!("p_bs");
    };
    let BlockBox::Paragraph(p_yen) = &l_bs.pages[0].columns[0].blocks[1] else {
        panic!("p_yen");
    };
    assert_eq!(p_bs.utf16_len, p_yen.utf16_len);
    assert!((p_bs.lines[0].runs[0].width_pt - p_yen.lines[0].runs[0].width_pt).abs() < 0.01);

    // 4) displayHangulFixedWidth + useWord97LineBreakRules + useAsianBreakRules + doNotWrapTextWithPunct.
    let hangul_doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p><w:r><w:rPr><w:sz w:val="24"/></w:rPr><w:t>가나다라마바사아자차카타파하</w:t></w:r></w:p>
                <w:sectPr><w:pgSz w:w="2160" w:h="7200"/><w:pgMar w:top="360" w:right="360" w:bottom="360" w:left="360"/></w:sectPr>
            </w:body></w:document>"#
    );
    let l_hangul_w97 = layout_document_full(
            &crate::tests::build_test_pkg(
                &hangul_doc,
                &styles,
                &format!(r#"<w:settings xmlns:w="{WML_NS}"><w:compat><w:useWord97LineBreakRules/><w:displayHangulFixedWidth/></w:compat></w:settings>"#),
                None,
                None,
            ),
            &measurer,
            None,
            &LayoutOptions::default(),
        )
        .expect("hangul w97");
    let BlockBox::Paragraph(p_hw97) = &l_hangul_w97.pages[0].columns[0].blocks[0] else {
        panic!("p_hw97");
    };
    assert!(p_hw97.lines.len() >= 2);
    assert!(
        (f64::from(p_hw97.lines[0].runs[0].glyphs[0].advance_pt) - 12.0).abs() < 0.01,
        "displayHangulFixedWidth must use 12pt (1em) advance"
    );

    let punct_doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p><w:r><w:rPr><w:sz w:val="24"/></w:rPr><w:t>Alpha Beta。NextWord</w:t></w:r></w:p>
                <w:sectPr><w:pgSz w:w="1880" w:h="7200"/><w:pgMar w:top="360" w:right="360" w:bottom="360" w:left="360"/></w:sectPr>
            </w:body></w:document>"#
    );
    let l_punct_hang = layout_document_full(
            &crate::tests::build_test_pkg(
                &punct_doc,
                &styles,
                &format!(r#"<w:settings xmlns:w="{WML_NS}"><w:compat><w:useAsianBreakRules/></w:compat></w:settings>"#),
                None,
                None,
            ),
            &measurer,
            None,
            &LayoutOptions::default(),
        )
        .expect("punct hang");
    let l_punct_nowrap = layout_document_full(
            &crate::tests::build_test_pkg(
                &punct_doc,
                &styles,
                &format!(r#"<w:settings xmlns:w="{WML_NS}"><w:compat><w:useAsianBreakRules/><w:doNotWrapTextWithPunct/></w:compat></w:settings>"#),
                None,
                None,
            ),
            &measurer,
            None,
            &LayoutOptions::default(),
        )
        .expect("punct nowrap");
    let BlockBox::Paragraph(p_ph) = &l_punct_hang.pages[0].columns[0].blocks[0] else {
        panic!("p_ph");
    };
    let BlockBox::Paragraph(p_pnw) = &l_punct_nowrap.pages[0].columns[0].blocks[0] else {
        panic!("p_pnw");
    };
    assert!(
        p_pnw.lines.len() > p_ph.lines.len(),
        "doNotWrapTextWithPunct must break before punctuation instead of hanging (hang={}, nowrap={})",
        p_ph.lines.len(),
        p_pnw.lines.len()
    );
    assert!(p_ph.lines[0].utf16_end > p_pnw.lines[0].utf16_end);
}

#[test]
fn compat_page_break_lines_stretch_and_expand_shift_return_modes() {
    let word_uri = "http://schemas.microsoft.com/office/word";
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:sz w:val="22"/></w:rPr></w:style></w:styles>"#
    );
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p>
                    <w:pPr><w:jc w:val="both"/></w:pPr>
                    <w:r><w:t>Before page break</w:t><w:br w:type="page"/><w:t>After page break</w:t></w:r>
                </w:p>
                <w:p>
                    <w:pPr><w:jc w:val="both"/></w:pPr>
                    <w:r><w:t>Shift line one</w:t><w:br/><w:t>Shift line two</w:t></w:r>
                </w:p>
                <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
            </w:body></w:document>"#
    );
    let measurer = bundled_measurer();

    let s_legacy = format!(
        r#"<w:settings xmlns:w="{WML_NS}"><w:compat>
                <w:compatSetting w:name="compatibilityMode" w:uri="{word_uri}" w:val="14"/>
                <w:doNotExpandShiftReturn/>
                <w:expandShiftReturn/>
            </w:compat></w:settings>"#
    );
    let l_legacy = layout_document_full(
        &crate::tests::build_test_pkg(&doc, &styles, &s_legacy, None, None),
        &measurer,
        None,
        &LayoutOptions::default(),
    )
    .expect("legacy stretch");
    let BlockBox::Paragraph(p0_leg) = &l_legacy.pages[0].columns[0].blocks[0] else {
        panic!("p0_leg");
    };
    let BlockBox::Paragraph(p1_leg) = &l_legacy.pages[1].columns[0].blocks[1] else {
        panic!("p1_leg");
    };
    assert!(p0_leg.lines[0].rect.width() > 400.0);
    assert!(p1_leg.lines[0].rect.width() > 400.0);

    let s_modern = format!(
        r#"<w:settings xmlns:w="{WML_NS}"><w:compat>
                <w:compatSetting w:name="compatibilityMode" w:uri="{word_uri}" w:val="15"/>
            </w:compat></w:settings>"#
    );
    let l_modern = layout_document_full(
        &crate::tests::build_test_pkg(&doc, &styles, &s_modern, None, None),
        &measurer,
        None,
        &LayoutOptions::default(),
    )
    .expect("modern unstretched page break");
    let BlockBox::Paragraph(p0_mod) = &l_modern.pages[0].columns[0].blocks[0] else {
        panic!("p0_mod");
    };
    assert!(p0_mod.lines[0].rect.width() < 200.0);

    // shapeLayoutLikeWW8 under compatibilityMode=15 disables Modern top-margin clamping on wrapped anchors.
    let wp_ns = rocx_store::WP_NS;
    let a_ns = rocx_store::DRAWINGML_NS;
    let anchor_doc = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:wp="{wp_ns}" xmlns:a="{a_ns}"><w:body>
                <w:p><w:r><w:drawing>
                    <wp:anchor allowOverlap="1" behindDoc="0" distT="0" distB="0" distL="0" distR="0" relativeHeight="0" simplePos="0">
                        <wp:simplePos x="0" y="0"/>
                        <wp:positionH relativeFrom="column"><wp:posOffset>0</wp:posOffset></wp:positionH>
                        <wp:positionV relativeFrom="paragraph"><wp:posOffset>-457200</wp:posOffset></wp:positionV>
                        <wp:extent cx="914400" cy="457200"/>
                        <wp:effectExtent l="0" t="0" r="0" b="0"/>
                        <wp:wrapSquare wrapText="bothSides" distT="0" distB="0" distL="0" distR="0"/>
                        <wp:docPr id="1" name="Shape"/>
                        <a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/picture"/></a:graphic>
                    </wp:anchor>
                </w:drawing></w:r><w:r><w:t>Anchor host</w:t></w:r></w:p>
                <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
            </w:body></w:document>"#
    );
    let l_anchor_mod = layout_document_full(
        &crate::tests::build_test_pkg(&anchor_doc, &styles, &s_modern, None, None),
        &measurer,
        None,
        &LayoutOptions::default(),
    )
    .expect("modern anchor");
    let s_ww8 = format!(
        r#"<w:settings xmlns:w="{WML_NS}"><w:compat>
                <w:compatSetting w:name="compatibilityMode" w:uri="{word_uri}" w:val="15"/>
                <w:shapeLayoutLikeWW8/>
            </w:compat></w:settings>"#
    );
    let l_anchor_ww8 = layout_document_full(
        &crate::tests::build_test_pkg(&anchor_doc, &styles, &s_ww8, None, None),
        &measurer,
        None,
        &LayoutOptions::default(),
    )
    .expect("ww8 anchor");
    assert!(l_anchor_mod.pages[0].floating_anchors[0].rect.y0 >= 71.5);
    assert!(l_anchor_ww8.pages[0].floating_anchors[0].rect.y0 < 50.0);
}

#[test]
fn clear_and_prune_warm_fn_state_clears_col_reserves_and_caps() {
    let mut fn_neg = crate::notes::FootnoteNegotiationState::default();
    fn_neg.warm_inherited_pages.insert(0);
    fn_neg.warm_inherited_pages.insert(1);
    fn_neg.page_reserves_pt.insert(1, 24.0);
    fn_neg.page_max_body_y_pt.insert(1, 300.0);
    fn_neg.col_reserves_pt.insert((0, 0), 32.0);
    fn_neg.col_reserves_pt.insert((0, 1), 18.0);
    fn_neg.col_max_body_y_pt.insert((0, 0), 210.0);
    fn_neg.col_reserves_pt.insert((2, 0), 40.0);
    fn_neg.col_max_body_y_pt.insert((2, 1), 180.0);

    assert!(super::clear_warm_page_fn_state(&mut fn_neg, 0));
    assert!(!fn_neg.col_reserves_pt.contains_key(&(0, 0)));
    assert!(!fn_neg.col_reserves_pt.contains_key(&(0, 1)));
    assert!(!fn_neg.col_max_body_y_pt.contains_key(&(0, 0)));
    assert!(!super::clear_warm_page_fn_state(&mut fn_neg, 0));

    super::prune_stale_warm_fn_pages(&mut fn_neg, 2);
    assert!(fn_neg.page_reserves_pt.contains_key(&1));
    assert!(!fn_neg.col_reserves_pt.contains_key(&(2, 0)));
    assert!(!fn_neg.col_max_body_y_pt.contains_key(&(2, 1)));

    assert!(!super::clear_col_fn_state_for_page(&mut fn_neg, 1, 0));
    assert!(super::clear_page_span_fn_state(&mut fn_neg, 1));
    assert!(fn_neg.page_reserves_pt.is_empty());
    assert!(fn_neg.page_max_body_y_pt.is_empty());
}
