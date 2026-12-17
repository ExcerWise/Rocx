use rocx_contracts::{PartId, ResourceLimits};
use rocx_layout::CaretPosition;
use rocx_store::{
    CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS, CONTENT_TYPE_STYLES,
    OPC_CONTENT_TYPES_NS, OPC_RELS_NS, OoxmlPackage, PartIndex, REL_TYPE_OFFICE_DOCUMENT,
    REL_TYPE_SETTINGS, REL_TYPE_STYLES, StoryScope, WML_NS, write_zip_deterministic,
};

use super::{CaretDirection, CaretMoveContext, CaretMoveUnit, DocumentSelection, OrderedSelection};

fn pkg_with_body(body_xml: &str) -> OoxmlPackage {
    let ct = format!(
        r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/></Types>"#
    );
    let root_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/></Relationships>"#
    );
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style></w:styles>"#
    );
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let doc = format!(r#"<w:document xmlns:w="{WML_NS}"><w:body>{body_xml}</w:body></w:document>"#);
    let bytes = write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), doc.as_bytes()),
        ("word/styles.xml".to_owned(), styles.as_bytes()),
        ("word/settings.xml".to_owned(), settings.as_bytes()),
    ])
    .unwrap();
    OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT)
        .unwrap()
        .0
}

fn assert_surrogate_and_grapheme_clamping() {
    let emoji = "A😀B";
    assert_eq!(emoji.encode_utf16().count(), 4);
    assert_eq!(
        DocumentSelection::clamp_utf16_to_valid_boundary(emoji, 0),
        0
    );
    assert_eq!(
        DocumentSelection::clamp_utf16_to_valid_boundary(emoji, 1),
        1
    );
    assert_eq!(
        DocumentSelection::clamp_utf16_to_valid_boundary(emoji, 2),
        1
    );
    assert_eq!(
        DocumentSelection::clamp_utf16_to_valid_boundary(emoji, 3),
        3
    );
    assert_eq!(
        DocumentSelection::clamp_utf16_to_valid_boundary(emoji, 99),
        4
    );

    let accented = "e\u{0301}Z";
    assert_eq!(DocumentSelection::snap_to_grapheme(accented, 1, false), 0);
    assert_eq!(DocumentSelection::snap_to_grapheme(accented, 1, true), 2);
    assert_eq!(DocumentSelection::snap_to_grapheme(emoji, 2, false), 1);
    assert_eq!(DocumentSelection::snap_to_grapheme(emoji, 2, true), 3);
}

fn assert_emoji_and_rtl_navigation(ctx: CaretMoveContext<'_>, part_id: &PartId) {
    let p_emoji = ctx.index.paragraphs()[0];
    let p_rtl = ctx.index.paragraphs()[1];

    let mut sel = DocumentSelection::collapsed(
        StoryScope::Body,
        CaretPosition {
            part_id: part_id.clone(),
            paragraph_id: p_emoji,
            utf16_offset: 0,
        },
    );
    sel.move_caret(ctx, CaretMoveUnit::Char, CaretDirection::Right, false)
        .unwrap();
    assert_eq!(sel.focus().utf16_offset, 1);
    sel.move_caret(ctx, CaretMoveUnit::Char, CaretDirection::Right, false)
        .unwrap();
    assert_eq!(sel.focus().utf16_offset, 3);
    sel.move_caret(ctx, CaretMoveUnit::Char, CaretDirection::Right, false)
        .unwrap();
    assert_eq!(sel.focus().utf16_offset, 4);
    sel.move_caret(ctx, CaretMoveUnit::Char, CaretDirection::Left, false)
        .unwrap();
    assert_eq!(sel.focus().utf16_offset, 3);
    sel.move_caret(ctx, CaretMoveUnit::Char, CaretDirection::Left, false)
        .unwrap();
    assert_eq!(sel.focus().utf16_offset, 1);

    // Reverse drag across surrogate emoji orders start <= end cleanly.
    let forward = DocumentSelection::new(
        StoryScope::Body,
        CaretPosition {
            part_id: part_id.clone(),
            paragraph_id: p_emoji,
            utf16_offset: 1,
        },
        CaretPosition {
            part_id: part_id.clone(),
            paragraph_id: p_emoji,
            utf16_offset: 4,
        },
    )
    .unwrap();
    let backward = DocumentSelection::new(
        StoryScope::Body,
        CaretPosition {
            part_id: part_id.clone(),
            paragraph_id: p_emoji,
            utf16_offset: 4,
        },
        CaretPosition {
            part_id: part_id.clone(),
            paragraph_id: p_emoji,
            utf16_offset: 1,
        },
    )
    .unwrap();
    assert_eq!(
        forward.ordered_range(),
        OrderedSelection {
            start: CaretPosition {
                part_id: part_id.clone(),
                paragraph_id: p_emoji,
                utf16_offset: 1,
            },
            end: CaretPosition {
                part_id: part_id.clone(),
                paragraph_id: p_emoji,
                utf16_offset: 4,
            },
        }
    );
    assert_eq!(forward.ordered_range(), backward.ordered_range());

    // RTL Arabic paragraph: Left advances visually left (logical forward across grapheme clusters).
    let mut rtl_sel = DocumentSelection::collapsed(
        StoryScope::Body,
        CaretPosition {
            part_id: part_id.clone(),
            paragraph_id: p_rtl,
            utf16_offset: 0,
        },
    );
    rtl_sel
        .move_caret(ctx, CaretMoveUnit::Char, CaretDirection::Left, true)
        .unwrap();
    assert_eq!(rtl_sel.focus().utf16_offset, 2);
    let ordered_rtl = rtl_sel.ordered_range();
    assert_eq!(ordered_rtl.start.utf16_offset, 0);
    assert_eq!(ordered_rtl.end.utf16_offset, 2);
    rtl_sel
        .move_caret(ctx, CaretMoveUnit::Char, CaretDirection::Right, false)
        .unwrap();
    assert!(rtl_sel.is_collapsed());
    assert_eq!(rtl_sel.focus().utf16_offset, 0);
}

#[test]
fn selection_normalizes_and_clamps_to_utf16_surrogate_and_grapheme_boundaries() {
    assert_surrogate_and_grapheme_clamping();
    let pkg = pkg_with_body(
        r#"<w:p><w:r><w:t>A😀B</w:t></w:r></w:p><w:p><w:pPr><w:bidi/></w:pPr><w:r><w:t>مَرْحَبًا</w:t></w:r></w:p>"#,
    );
    let part = pkg.main_part();
    let index = PartIndex::build(part);
    let part_id = PartId::new("word/document.xml").unwrap();
    let ctx = CaretMoveContext {
        part,
        index: &index,
        layout: None,
        package: Some(&pkg),
    };
    assert_emoji_and_rtl_navigation(ctx, &part_id);
}

#[test]
fn selection_word_paragraph_document_and_extras_behave_accurately() {
    let pkg = pkg_with_body(
        r#"<w:p><w:r><w:t>Hello 😀 world</w:t></w:r></w:p><w:p><w:r><w:t>Second line</w:t></w:r></w:p>"#,
    );
    let part = pkg.main_part();
    let index = PartIndex::build(part);
    let part_id = PartId::new("word/document.xml").unwrap();
    let p0 = index.paragraphs()[0];
    let p1 = index.paragraphs()[1];
    let ctx = CaretMoveContext {
        part,
        index: &index,
        layout: None,
        package: Some(&pkg),
    };

    let mut sel = DocumentSelection::collapsed(
        StoryScope::Body,
        CaretPosition {
            part_id: part_id.clone(),
            paragraph_id: p0,
            utf16_offset: 0,
        },
    );
    // Word step forward across "Hello " (6) + "😀 " (3 -> offset 9 = "world")
    sel.move_caret(ctx, CaretMoveUnit::Word, CaretDirection::Right, false)
        .unwrap();
    assert_eq!(sel.focus().utf16_offset, 9);
    sel.move_caret(
        ctx,
        CaretMoveUnit::DocumentBoundary,
        CaretDirection::End,
        true,
    )
    .unwrap();
    assert_eq!(sel.focus().paragraph_id, p1);
    assert_eq!(sel.focus().utf16_offset, 11);

    let ord = sel.ordered_range_in_part(&index);
    assert_eq!(ord.start.paragraph_id, p0);
    assert_eq!(ord.end.paragraph_id, p1);

    // Extras round-trip and prune back cleanly when cleared.
    sel.set_table_cells(vec![p0, p1]);
    assert!(!sel.is_collapsed());
    sel.set_selected_drawing(Some(p0));
    sel.set_selected_sdt(Some(p1));
    assert_eq!(sel.table_cells(), &[p0, p1]);
    assert_eq!(sel.selected_drawing(), Some(p0));
    assert_eq!(sel.selected_sdt(), Some(p1));
    sel.set_table_cells(Vec::new());
    sel.set_selected_drawing(None);
    sel.set_selected_sdt(None);
    assert!(!sel.is_collapsed()); // anchor != focus still true
    sel.collapse_to(ord.start);
    assert!(sel.is_collapsed());
}

#[test]
fn selection_rtl_line_edges_match_visual_left_right_and_logical_start_end() {
    let pkg =
        pkg_with_body(r#"<w:p><w:pPr><w:bidi/></w:pPr><w:r><w:t>مرحبا بكم</w:t></w:r></w:p>"#);
    let part = pkg.main_part();
    let index = PartIndex::build(part);
    let part_id = PartId::new("word/document.xml").unwrap();
    let p_rtl = index.paragraphs()[0];
    let ctx = CaretMoveContext {
        part,
        index: &index,
        layout: None,
        package: Some(&pkg),
    };

    let mut sel = DocumentSelection::collapsed(
        StoryScope::Body,
        CaretPosition {
            part_id,
            paragraph_id: p_rtl,
            utf16_offset: 3,
        },
    );
    // In RTL, visual Left jumps to logical end (9), visual Right jumps to logical start (0).
    sel.move_caret(ctx, CaretMoveUnit::Line, CaretDirection::Left, false)
        .unwrap();
    assert_eq!(sel.focus().utf16_offset, 9);
    sel.move_caret(ctx, CaretMoveUnit::Line, CaretDirection::Right, false)
        .unwrap();
    assert_eq!(sel.focus().utf16_offset, 0);
    sel.move_caret(ctx, CaretMoveUnit::Line, CaretDirection::End, false)
        .unwrap();
    assert_eq!(sel.focus().utf16_offset, 9);
    sel.move_caret(ctx, CaretMoveUnit::Line, CaretDirection::Start, false)
        .unwrap();
    assert_eq!(sel.focus().utf16_offset, 0);
}

fn pkg_with_styles_and_doc(styles_xml: &str, doc_xml: &str) -> OoxmlPackage {
    let ct = format!(
        r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/></Types>"#
    );
    let root_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/></Relationships>"#
    );
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let bytes = write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), doc_xml.as_bytes()),
        ("word/styles.xml".to_owned(), styles_xml.as_bytes()),
        ("word/settings.xml".to_owned(), settings.as_bytes()),
    ])
    .unwrap();
    OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT)
        .unwrap()
        .0
}

#[test]
fn selection_style_inherited_bidi_without_layout_and_textbox_layout_queries_work() {
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}">
                <w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style>
                <w:style w:type="paragraph" w:styleId="RtlBase"><w:name w:val="RtlBase"/><w:pPr><w:bidi/></w:pPr></w:style>
                <w:style w:type="paragraph" w:styleId="RtlChild"><w:name w:val="RtlChild"/><w:basedOn w:val="RtlBase"/></w:style>
            </w:styles>"#
    );
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:wp="http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:wps="http://schemas.microsoft.com/office/word/2010/wordprocessingShape"><w:body>
                <w:p><w:pPr><w:pStyle w:val="RtlChild"/></w:pPr><w:r><w:t>سلام</w:t></w:r></w:p>
                <w:p><w:pPr><w:pStyle w:val="RtlChild"/><w:bidi w:val="0"/></w:pPr><w:r><w:t>Hello</w:t></w:r></w:p>
                <w:p>
                    <w:r><w:drawing><wp:inline>
                        <wp:extent cx="1828800" cy="914400"/><wp:docPr id="1" name="InTbx"/>
                        <a:graphic><a:graphicData uri="http://schemas.microsoft.com/office/word/2010/wordprocessingShape"><wps:wsp><wps:cNvSpPr/><wps:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="1828800" cy="914400"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></wps:spPr><wps:txbx><w:txbxContent><w:p><w:pPr><w:bidi/></w:pPr><w:r><w:t>عربي</w:t></w:r></w:p></w:txbxContent></wps:txbx><wps:bodyPr/></wps:wsp></a:graphicData></a:graphic>
                    </wp:inline></w:drawing></w:r>
                    <w:r><w:drawing><wp:anchor behindDoc="0" allowOverlap="1" distT="0" distB="0" distL="0" distR="0"><wp:positionH relativeFrom="margin"><wp:posOffset>1828800</wp:posOffset></wp:positionH><wp:positionV relativeFrom="margin"><wp:posOffset>914400</wp:posOffset></wp:positionV><wp:extent cx="1828800" cy="914400"/><wp:wrapNone/><wp:docPr id="2" name="FlTbx"/><a:graphic><a:graphicData uri="http://schemas.microsoft.com/office/word/2010/wordprocessingShape"><wps:wsp><wps:cNvSpPr/><wps:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="1828800" cy="914400"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></wps:spPr><wps:txbx><w:txbxContent><w:p><w:pPr><w:bidi/></w:pPr><w:r><w:t>بيان</w:t></w:r></w:p></w:txbxContent></wps:txbx><wps:bodyPr/></wps:wsp></a:graphicData></a:graphic></wp:anchor></w:drawing></w:r>
                </w:p>
            </w:body></w:document>"#
    );
    let pkg = pkg_with_styles_and_doc(&styles, &doc);
    let part = pkg.main_part();
    let index = PartIndex::build(part);
    let p_inherited = index.paragraphs()[0];
    let p_overridden = index.paragraphs()[1];
    let p_in_tbx = index.paragraphs()[3];
    let p_fl_tbx = index.paragraphs()[4];
    let ctx_no_layout = CaretMoveContext {
        part,
        index: &index,
        layout: None,
        package: Some(&pkg),
    };

    let mut sel = DocumentSelection::collapsed(
        StoryScope::Body,
        CaretPosition {
            part_id: part.part_id.clone(),
            paragraph_id: p_inherited,
            utf16_offset: 1,
        },
    );
    sel.move_caret(
        ctx_no_layout,
        CaretMoveUnit::Line,
        CaretDirection::Left,
        false,
    )
    .unwrap();
    assert_eq!(sel.focus().utf16_offset, 4);

    let mut sel_ltr = DocumentSelection::collapsed(
        StoryScope::Body,
        CaretPosition {
            part_id: part.part_id.clone(),
            paragraph_id: p_overridden,
            utf16_offset: 2,
        },
    );
    sel_ltr
        .move_caret(
            ctx_no_layout,
            CaretMoveUnit::Line,
            CaretDirection::Left,
            false,
        )
        .unwrap();
    assert_eq!(sel_ltr.focus().utf16_offset, 0);

    let fonts = rocx_fonts::FontRegistry::new(rocx_fonts::DiscoveryMode::BundledOnly);
    let measurer = rocx_fonts::ShapedTextMeasurer::new(std::sync::Arc::new(fonts));
    let layout = rocx_layout::layout_document_full(
        &pkg,
        &measurer,
        None,
        &rocx_layout::LayoutOptions::default(),
    )
    .unwrap();
    assert_eq!(
        super::find_paragraph_box_rtl(&layout, &part.part_id, p_in_tbx),
        Some(true)
    );
    assert_eq!(
        super::find_paragraph_box_rtl(&layout, &part.part_id, p_fl_tbx),
        Some(true)
    );
    let story_lines = super::collect_story_lines(&layout, &part.part_id);
    assert!(story_lines.iter().any(|e| e.para.paragraph_id == p_in_tbx));
    assert!(story_lines.iter().any(|e| e.para.paragraph_id == p_fl_tbx));

    let ctx_layout = CaretMoveContext {
        part,
        index: &index,
        layout: Some(&layout),
        package: Some(&pkg),
    };
    let mut laid_out_tbx_sel = DocumentSelection::collapsed(
        StoryScope::Body,
        CaretPosition {
            part_id: part.part_id.clone(),
            paragraph_id: p_in_tbx,
            utf16_offset: 1,
        },
    );
    laid_out_tbx_sel
        .move_caret(ctx_layout, CaretMoveUnit::Line, CaretDirection::Left, false)
        .unwrap();
    assert_eq!(laid_out_tbx_sel.focus().utf16_offset, 4);
    laid_out_tbx_sel
        .move_caret(
            ctx_layout,
            CaretMoveUnit::Line,
            CaretDirection::Right,
            false,
        )
        .unwrap();
    assert_eq!(laid_out_tbx_sel.focus().utf16_offset, 0);
    laid_out_tbx_sel
        .move_caret(ctx_layout, CaretMoveUnit::Line, CaretDirection::End, false)
        .unwrap();
    assert_eq!(laid_out_tbx_sel.focus().utf16_offset, 4);
    laid_out_tbx_sel
        .move_caret(
            ctx_layout,
            CaretMoveUnit::Line,
            CaretDirection::Start,
            false,
        )
        .unwrap();
    assert_eq!(laid_out_tbx_sel.focus().utf16_offset, 0);
}
