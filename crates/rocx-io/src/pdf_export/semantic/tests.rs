use std::sync::Arc;

use krilla::geom::Rect as KrillaRect;
use krilla::page::PageSettings;
use krilla::tagging::TagTree;
use krilla::{Document, SerializeSettings};
use rocx_contracts::{NodeId, PartId, ResourceLimits};
use rocx_fonts::{DiscoveryMode, FontRegistry, ShapedTextMeasurer};
use rocx_layout::{BookmarkPageLocation, CollectedTocEntry, LayoutOptions, layout_document_full};
use rocx_paint_ir::{
    DisplayCommand, PagePdfSemantics, PdfBlockRole, PdfLinkTarget, PdfSemanticNode,
    PositionedGlyph, RasterImageData, Rgba8, StrokeDash, VariableGlyphRun,
};
use rocx_store::{
    CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_ENDNOTES, CONTENT_TYPE_FOOTNOTES, CONTENT_TYPE_RELS,
    CONTENT_TYPE_SETTINGS, CONTENT_TYPE_STYLES, OPC_CONTENT_TYPES_NS, OPC_RELS_NS, OoxmlPackage,
    REL_TYPE_ENDNOTES, REL_TYPE_FOOTNOTES, REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_SETTINGS,
    REL_TYPE_STYLES, WML_NS, ensure_raw_part, write_zip_deterministic,
};

use super::{
    PageTagSession, build_pdf_metadata, build_pdf_outline, emit_page_link_annotations, finite_f32,
    finite_f32_or_zero, index_paragraph_origins, is_leaf_draw_command, tag_kind_for_node,
    to_krilla_rect,
};
use crate::pdf_export::PdfExportOptions;

#[test]
fn scalar_rect_and_leaf_helpers_handle_boundaries() {
    assert_eq!(finite_f32(12.5), Some(12.5));
    assert_eq!(finite_f32(f64::NAN), None);
    assert_eq!(finite_f32(f64::INFINITY), None);
    assert_eq!(finite_f32(f64::NEG_INFINITY), None);
    assert_eq!(finite_f32(f64::MAX), None);
    assert_eq!(finite_f32_or_zero(f64::MAX), 0.0);
    assert_eq!(finite_f32_or_zero(-3.25), -3.25);

    let normal = to_krilla_rect(kurbo::Rect::new(10.0, 20.0, 50.0, 70.0)).expect("normal rect");
    assert_eq!(
        normal,
        KrillaRect::from_ltrb(10.0, 20.0, 50.0, 70.0).unwrap()
    );

    let inverted = to_krilla_rect(kurbo::Rect::new(50.0, 70.0, 10.0, 20.0)).expect("inverted rect");
    assert_eq!(inverted, normal);

    assert!(to_krilla_rect(kurbo::Rect::new(f64::INFINITY, 0.0, 10.0, 10.0)).is_none());
    assert!(to_krilla_rect(kurbo::Rect::new(f64::NAN, 0.0, f64::NAN, 10.0)).is_none());
    assert!(to_krilla_rect(kurbo::Rect::new(10.0, 10.0, 10.0, 20.0)).is_some());

    let rect = kurbo::Rect::new(0.0, 0.0, 10.0, 10.0);
    let img = Arc::new(RasterImageData {
        id: 1,
        width_px: 1,
        height_px: 1,
        rgba8: Arc::from([255_u8, 0, 0, 255]),
    });
    let leaf_cmds = [
        DisplayCommand::FillRect {
            rect,
            color: Rgba8::BLACK,
        },
        DisplayCommand::StrokeRect {
            rect,
            color: Rgba8::BLACK,
            width_pt: 1.0,
        },
        DisplayCommand::FillPath {
            path: kurbo::BezPath::new(),
            color: Rgba8::BLACK,
        },
        DisplayCommand::StrokePath {
            path: kurbo::BezPath::new(),
            color: Rgba8::BLACK,
            width_pt: 1.0,
        },
        DisplayCommand::StrokePathStyled {
            path: kurbo::BezPath::new(),
            color: Rgba8::BLACK,
            width_pt: 1.0,
            dash: StrokeDash::Solid,
        },
        DisplayCommand::DrawGlyphRun {
            font_key: 1,
            size_pt: 12.0,
            color: Rgba8::BLACK,
            glyphs: Vec::<PositionedGlyph>::new(),
        },
        DisplayCommand::DrawGlyphRunStyled {
            font_key: 1,
            size_pt: 12.0,
            color: Rgba8::BLACK,
            synthesis_flags: 0,
            glyphs: Vec::new(),
        },
        DisplayCommand::DrawGlyphRunVariable(Box::new(VariableGlyphRun {
            font_key: 1,
            size_pt: 12.0,
            color: Rgba8::BLACK,
            synthesis_flags: 0,
            variations: Vec::new(),
            glyphs: Vec::new(),
        })),
        DisplayCommand::DrawImage {
            rect,
            image: img,
            opacity: 1.0,
        },
        DisplayCommand::SpellSquiggle {
            start_x: 0.0,
            end_x: 5.0,
            baseline_y: 5.0,
            color: Rgba8::BLACK,
        },
    ];
    for cmd in &leaf_cmds {
        assert!(is_leaf_draw_command(cmd));
    }

    let non_leaf_cmds = [
        DisplayCommand::PushClip(rect),
        DisplayCommand::PopClip,
        DisplayCommand::PushTransform(kurbo::Affine::IDENTITY),
        DisplayCommand::PopTransform,
        DisplayCommand::PushOpacity(0.5),
        DisplayCommand::PopOpacity,
    ];
    for cmd in &non_leaf_cmds {
        assert!(!is_leaf_draw_command(cmd));
    }
}

#[test]
fn build_pdf_metadata_handles_raw_ooxml_case_fallback_and_overrides() {
    let mut blank = OoxmlPackage::new_blank();
    let meta_empty = build_pdf_metadata(
        &blank,
        &PdfExportOptions::default(),
        &ResourceLimits::DEFAULT,
    )
    .expect("empty core");
    assert!(meta_empty.language.is_none());

    let core_xml = br#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
            <cp:coreProperties xmlns:cp="http://schemas.openxmlformats.org/package/2006/metadata/core-properties"
                               xmlns:dc="http://purl.org/dc/elements/1.1/">
              <dc:title>  Raw Title  </dc:title>
              <dc:creator>Ada Lovelace</dc:creator>
              <dc:subject></dc:subject>
              <dc:description>Desc Fallback</dc:description>
              <cp:keywords>alpha, beta; ; gamma</cp:keywords>
              <dc:language>  en-GB  </dc:language>
              <cp:revision>3</cp:revision>
            </cp:coreProperties>"#;
    ensure_raw_part(
        &mut blank,
        PartId::new("docProps/Core.xml").unwrap(),
        "application/octet-stream",
        core_xml.to_vec(),
    )
    .expect("raw core");

    let meta_raw = build_pdf_metadata(
        &blank,
        &PdfExportOptions::default(),
        &ResourceLimits::DEFAULT,
    )
    .expect("raw core metadata");
    assert_eq!(meta_raw.language.as_deref(), Some("en-GB"));

    let opts_override = PdfExportOptions {
        title: Some("  Override Title ".to_owned()),
        author: Some("   ".to_owned()),
        subject: Some("Override Subject".to_owned()),
        keywords: Some("one; ; two".to_owned()),
        language: Some("de-DE".to_owned()),
        ..PdfExportOptions::default()
    };
    let meta_ovr = build_pdf_metadata(&blank, &opts_override, &ResourceLimits::DEFAULT)
        .expect("override metadata");
    assert_eq!(meta_ovr.language.as_deref(), Some("de-DE"));

    // Exercise parsed OoxmlPart docProps/core.xml extraction path.
    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p><w:r><w:t>x</w:t></w:r></w:p><w:sectPr/></w:body></w:document>"#
    );
    let styles_xml = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
    let settings_xml = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let parsed_core_xml = br#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
            <cp:coreProperties xmlns:cp="http://schemas.openxmlformats.org/package/2006/metadata/core-properties"
                               xmlns:dc="http://purl.org/dc/elements/1.1/">
              <dc:title>Parsed Title</dc:title>
              <dc:creator>Grace Hopper</dc:creator>
              <dc:subject>Compilers</dc:subject>
              <cp:keywords>cobol, compiler</cp:keywords>
              <dc:language>fr-FR</dc:language>
            </cp:coreProperties>"#;
    let ct = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/><Override PartName="/docProps/core.xml" ContentType="application/vnd.openxmlformats-package.core-properties+xml"/></Types>"#
    );
    let root_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="r1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="r2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/></Relationships>"#
    );
    let zip = write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), doc_xml.as_bytes()),
        ("word/styles.xml".to_owned(), styles_xml.as_bytes()),
        ("word/settings.xml".to_owned(), settings_xml.as_bytes()),
        ("docProps/core.xml".to_owned(), parsed_core_xml.as_slice()),
    ])
    .expect("zip");
    let parsed_pkg = OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT)
        .expect("parsed pkg")
        .0;
    let meta_parsed = build_pdf_metadata(
        &parsed_pkg,
        &PdfExportOptions::default(),
        &ResourceLimits::DEFAULT,
    )
    .expect("parsed core metadata");
    assert_eq!(meta_parsed.language.as_deref(), Some("fr-FR"));
}

fn build_rich_outline_pkg() -> OoxmlPackage {
    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}">
              <w:body>
                <w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr>
                  <w:bookmarkStart w:id="0" w:name="bm_top"/><w:r><w:t>Top Heading</w:t></w:r><w:bookmarkEnd w:id="0"/>
                </w:p>
                <w:p><w:pPr><w:pStyle w:val="Heading2"/></w:pPr><w:r><w:t>Sub</w:t></w:r><w:r><w:footnoteReference w:id="1"/></w:r></w:p>
                <w:p><w:r><w:t>Endnote ref</w:t></w:r><w:r><w:endnoteReference w:id="1"/></w:r></w:p>
                <w:tbl><w:tr><w:tc><w:p><w:r><w:t>CellPara</w:t></w:r></w:p></w:tc></w:tr></w:tbl>
                <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
              </w:body>
            </w:document>"#
    );
    let styles_xml = format!(
        r#"<w:styles xmlns:w="{WML_NS}">
              <w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:rFonts w:ascii="Calibri"/><w:sz w:val="24"/></w:rPr></w:style>
              <w:style w:type="paragraph" w:styleId="Heading1"><w:basedOn w:val="Normal"/><w:pPr><w:outlineLvl w:val="0"/></w:pPr></w:style>
              <w:style w:type="paragraph" w:styleId="Heading2"><w:basedOn w:val="Normal"/><w:pPr><w:outlineLvl w:val="1"/></w:pPr></w:style>
            </w:styles>"#
    );
    let settings_xml = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let footnotes_xml = format!(
        r#"<w:footnotes xmlns:w="{WML_NS}"><w:footnote w:id="1"><w:p><w:r><w:t>Foot body</w:t></w:r></w:p></w:footnote></w:footnotes>"#
    );
    let endnotes_xml = format!(
        r#"<w:endnotes xmlns:w="{WML_NS}"><w:endnote w:id="1"><w:p><w:r><w:t>End body</w:t></w:r></w:p></w:endnote></w:endnotes>"#
    );
    let ct = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/><Override PartName="/word/footnotes.xml" ContentType="{CONTENT_TYPE_FOOTNOTES}"/><Override PartName="/word/endnotes.xml" ContentType="{CONTENT_TYPE_ENDNOTES}"/></Types>"#
    );
    let root_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="r1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="r2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/><Relationship Id="r3" Type="{REL_TYPE_FOOTNOTES}" Target="footnotes.xml"/><Relationship Id="r4" Type="{REL_TYPE_ENDNOTES}" Target="endnotes.xml"/></Relationships>"#
    );
    let zip = write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), doc_xml.as_bytes()),
        ("word/styles.xml".to_owned(), styles_xml.as_bytes()),
        ("word/settings.xml".to_owned(), settings_xml.as_bytes()),
        ("word/footnotes.xml".to_owned(), footnotes_xml.as_bytes()),
        ("word/endnotes.xml".to_owned(), endnotes_xml.as_bytes()),
    ])
    .expect("zip");
    OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT)
        .expect("pkg")
        .0
}

#[test]
fn outline_and_origins_cover_edge_cases() {
    let pkg = build_rich_outline_pkg();
    let fonts = Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly));
    let measurer = ShapedTextMeasurer::new(fonts);
    let mut layout =
        layout_document_full(&pkg, &measurer, None, &LayoutOptions::default()).expect("layout");

    let origins = index_paragraph_origins(&layout);
    assert!(origins.len() >= 5);

    let mut empty_layout = layout.clone();
    empty_layout.toc_entries = Arc::from([]);
    assert!(build_pdf_outline(&empty_layout, &origins).is_none());

    let bm_loc = layout.bookmarks.get("bm_top").expect("bm_top").clone();
    empty_layout.toc_entries = Arc::from([
        CollectedTocEntry {
            level: 1,
            number_prefix: None,
            title: "   ".to_owned(),
            bookmark: None,
            page_index: 0,
            page_number: "1".to_owned(),
            target_paragraph_id: bm_loc.paragraph_id,
            tc_identifier: None,
        },
        CollectedTocEntry {
            level: 2,
            number_prefix: None,
            title: "Offpage".to_owned(),
            bookmark: None,
            page_index: 99,
            page_number: "100".to_owned(),
            target_paragraph_id: bm_loc.paragraph_id,
            tc_identifier: None,
        },
    ]);
    assert!(build_pdf_outline(&empty_layout, &origins).is_none());

    layout.toc_entries = Arc::from([
        CollectedTocEntry {
            level: 0,
            number_prefix: None,
            title: "Zero Clamped".to_owned(),
            bookmark: None,
            page_index: 0,
            page_number: "1".to_owned(),
            target_paragraph_id: bm_loc.paragraph_id,
            tc_identifier: None,
        },
        CollectedTocEntry {
            level: 2,
            number_prefix: None,
            title: "Child L2".to_owned(),
            bookmark: None,
            page_index: 0,
            page_number: "1".to_owned(),
            target_paragraph_id: bm_loc.paragraph_id,
            tc_identifier: None,
        },
        CollectedTocEntry {
            level: 20,
            number_prefix: None,
            title: "Deep Clamped".to_owned(),
            bookmark: None,
            page_index: 0,
            page_number: "1".to_owned(),
            target_paragraph_id: bm_loc.paragraph_id,
            tc_identifier: None,
        },
        CollectedTocEntry {
            level: 1,
            number_prefix: None,
            title: "Sibling L1".to_owned(),
            bookmark: None,
            page_index: 0,
            page_number: "1".to_owned(),
            target_paragraph_id: NodeId(999_999),
            tc_identifier: None,
        },
    ]);
    assert!(build_pdf_outline(&layout, &origins).is_some());
}

#[test]
fn links_and_tag_session_cover_edge_cases() {
    let pkg = build_rich_outline_pkg();
    let fonts = Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly));
    let measurer = ShapedTextMeasurer::new(fonts);
    let mut layout =
        layout_document_full(&pkg, &measurer, None, &LayoutOptions::default()).expect("layout");
    let origins = index_paragraph_origins(&layout);
    let bm_loc = layout.bookmarks.get("bm_top").expect("bm_top").clone();

    layout.bookmarks.insert(
        "badpage".to_owned(),
        BookmarkPageLocation {
            name: "badpage".to_owned(),
            part_id: PartId::new("word/document.xml").unwrap(),
            paragraph_id: bm_loc.paragraph_id,
            page_index: 42,
            display_page_number: "43".to_owned(),
            end_page_index: 42,
            end_display_page_number: "43".to_owned(),
            outline_level: None,
            text: "x".to_owned(),
        },
    );

    let links = vec![
        PdfLinkTarget {
            rect: kurbo::Rect::new(f64::INFINITY, 0.0, 10.0, 10.0),
            target: Arc::from("https://skip.invalid"),
            is_internal_bookmark: false,
            cmd_range: None,
        },
        PdfLinkTarget {
            rect: kurbo::Rect::new(10.0, 10.0, 50.0, 24.0),
            target: Arc::from("javascript:alert(1)"),
            is_internal_bookmark: false,
            cmd_range: None,
        },
        PdfLinkTarget {
            rect: kurbo::Rect::new(10.0, 10.0, 50.0, 24.0),
            target: Arc::from("#missing_bm"),
            is_internal_bookmark: true,
            cmd_range: None,
        },
        PdfLinkTarget {
            rect: kurbo::Rect::new(10.0, 10.0, 50.0, 24.0),
            target: Arc::from("#badpage"),
            is_internal_bookmark: true,
            cmd_range: None,
        },
        PdfLinkTarget {
            rect: kurbo::Rect::new(10.0, 10.0, 50.0, 24.0),
            target: Arc::from("#bm_top"),
            is_internal_bookmark: true,
            cmd_range: Some(6..7),
        },
        PdfLinkTarget {
            rect: kurbo::Rect::new(10.0, 30.0, 80.0, 44.0),
            target: Arc::from("https://example.org/docs"),
            is_internal_bookmark: false,
            cmd_range: Some(7..8),
        },
        PdfLinkTarget {
            rect: kurbo::Rect::new(10.0, 50.0, 80.0, 64.0),
            target: Arc::from("https://unattached.example.org"),
            is_internal_bookmark: false,
            cmd_range: Some(90..95),
        },
    ];

    let mut krilla_doc = Document::new_with(SerializeSettings {
        enable_tagging: true,
        ..SerializeSettings::default()
    });
    let page_settings = PageSettings::from_wh(612.0, 792.0).expect("page settings");
    let mut p1 = krilla_doc.start_page_with(page_settings.clone());
    let untagged_slots =
        emit_page_link_annotations(&mut p1, &links, &layout, &origins, false, false);
    assert_eq!(untagged_slots.len(), 3);
    assert!(untagged_slots.iter().all(|s| s.group.is_none()));
    p1.finish();

    let sem = sample_semantics_tree();
    let _ = tag_kind_for_node(&sem.blocks[1]);
    let _ = tag_kind_for_node(&sem.blocks[3]);

    let mut p2 = krilla_doc.start_page_with(page_settings);
    let tagged_slots = emit_page_link_annotations(&mut p2, &links, &layout, &origins, true, true);
    assert_eq!(tagged_slots.len(), 3);

    let leaf = DisplayCommand::FillRect {
        rect: kurbo::Rect::new(10.0, 10.0, 20.0, 20.0),
        color: Rgba8::BLACK,
    };
    let mut session = PageTagSession::new(&sem, tagged_slots);
    {
        let mut surface = p2.surface();
        assert!(!session.begin_leaf_command(0, &DisplayCommand::PopClip, &mut surface));
        session.end_leaf_command(&mut surface);
        for idx in 0..=9 {
            assert!(session.begin_leaf_command(idx, &leaf, &mut surface));
            session.end_leaf_command(&mut surface);
        }
        surface.finish();
    }
    let mut tag_tree = TagTree::new();
    session.finish_into(&mut tag_tree);
    p2.finish();
    krilla_doc.set_tag_tree(tag_tree);
    let pdf_bytes = krilla_doc.finish().expect("krilla pdf finish");
    assert!(pdf_bytes.starts_with(b"%PDF-"));
}

fn sample_semantics_tree() -> PagePdfSemantics {
    PagePdfSemantics {
        blocks: vec![
            PdfSemanticNode {
                source: None,
                role: PdfBlockRole::Artifact,
                start_cmd: 1,
                end_cmd: 2,
                alt_text: None,
                children: Vec::new(),
            },
            PdfSemanticNode {
                source: None,
                role: PdfBlockRole::Heading(0),
                start_cmd: 2,
                end_cmd: 3,
                alt_text: None,
                children: Vec::new(),
            },
            PdfSemanticNode {
                source: None,
                role: PdfBlockRole::Table,
                start_cmd: 3,
                end_cmd: 9,
                alt_text: None,
                children: vec![PdfSemanticNode {
                    source: None,
                    role: PdfBlockRole::TableRow,
                    start_cmd: 3,
                    end_cmd: 9,
                    alt_text: None,
                    children: vec![
                        PdfSemanticNode {
                            source: None,
                            role: PdfBlockRole::TableCell { is_header: true },
                            start_cmd: 4,
                            end_cmd: 6,
                            alt_text: None,
                            children: vec![PdfSemanticNode {
                                source: None,
                                role: PdfBlockRole::Figure,
                                start_cmd: 4,
                                end_cmd: 5,
                                alt_text: Some(Arc::from("Chart")),
                                children: Vec::new(),
                            }],
                        },
                        PdfSemanticNode {
                            source: None,
                            role: PdfBlockRole::TableCell { is_header: false },
                            start_cmd: 6,
                            end_cmd: 9,
                            alt_text: None,
                            children: vec![PdfSemanticNode {
                                source: None,
                                role: PdfBlockRole::Paragraph,
                                start_cmd: 6,
                                end_cmd: 9,
                                alt_text: None,
                                children: Vec::new(),
                            }],
                        },
                    ],
                }],
            },
            PdfSemanticNode {
                source: None,
                role: PdfBlockRole::Heading(9),
                start_cmd: 9,
                end_cmd: 10,
                alt_text: None,
                children: Vec::new(),
            },
        ],
        ..PagePdfSemantics::default()
    }
}

#[test]
fn command_needs_actual_text_covers_gid0_synthesis_outlined_and_pua() {
    use std::collections::BTreeSet;
    use std::ops::Range;

    use rocx_fonts::FontKey;
    use rocx_paint_ir::GlyphRunSemantics;

    let make_glyph = |gid: u32| PositionedGlyph {
        glyph_id: gid,
        x: 10.0,
        y: 20.0,
    };
    let make_run_cmd =
        |font_key: u64, gid: u32, synthesis_flags: u8| DisplayCommand::DrawGlyphRunStyled {
            font_key,
            size_pt: 12.0,
            color: Rgba8::BLACK,
            glyphs: vec![make_glyph(gid)],
            synthesis_flags,
        };
    let make_sem = |text: &str, range: Range<usize>| GlyphRunSemantics {
        command_index: 0,
        text: Arc::from(text),
        glyph_byte_ranges: vec![range].into_boxed_slice(),
        paragraph_id: None,
    };

    let normal_cmd = make_run_cmd(7, 42, 0);
    assert!(!super::command_needs_actual_text(
        &normal_cmd,
        &make_sem("A", 0..1),
        None
    ));
    assert!(super::command_needs_actual_text(
        &make_run_cmd(7, 0, 0),
        &make_sem("த", 0..3),
        None
    ));
    assert!(super::command_needs_actual_text(
        &make_run_cmd(7, 42, 1),
        &make_sem("A", 0..1),
        None
    ));
    let outlined: BTreeSet<FontKey> = [FontKey(7)].into_iter().collect();
    assert!(super::command_needs_actual_text(
        &normal_cmd,
        &make_sem("A", 0..1),
        Some(&outlined)
    ));
    assert!(super::command_needs_actual_text(
        &normal_cmd,
        &make_sem("\u{F100}", 0..3),
        None
    ));
    assert!(super::command_needs_actual_text(
        &normal_cmd,
        &make_sem("a\u{00AD}b", 0..4),
        None
    ));
    assert!(super::command_needs_actual_text(
        &normal_cmd,
        &make_sem("A", 0..0),
        None
    ));
    assert!(super::command_needs_actual_text(
        &normal_cmd,
        &make_sem("(", 0..1),
        None
    ));
    assert!(super::command_needs_actual_text(
        &normal_cmd,
        &make_sem(")", 0..1),
        None
    ));
    for bracket in ["[", "]", "{", "}", "«", "»", "\u{FD3E}", "\u{FD3F}"] {
        assert!(
            super::command_needs_actual_text(
                &normal_cmd,
                &make_sem(bracket, 0..bracket.len()),
                None
            ),
            "expected ActualText for standalone bracket {bracket:?}"
        );
    }
    assert!(!super::command_needs_actual_text(
        &normal_cmd,
        &make_sem("(A)", 0..3),
        None
    ));
    // Single-glyph multi-character RTL ligature (e.g. Arabic لا) needs ActualText.
    let lam_alef = "\u{0644}\u{0627}";
    assert!(super::command_needs_actual_text(
        &normal_cmd,
        &make_sem(lam_alef, 0..lam_alef.len()),
        None
    ));
    // Empty placeholder cell anchors fold carried vMerge content back into Row 0 and prune unused empties.
    let mut doc_empty = krilla::Document::new();
    let mut page = doc_empty.start_page();
    let leaf = DisplayCommand::FillRect {
        rect: kurbo::Rect::new(10.0, 10.0, 20.0, 20.0),
        color: Rgba8::BLACK,
    };
    let doc_part = PartId::new("word/document.xml").unwrap();
    let sem_vmerge = PagePdfSemantics {
        blocks: vec![PdfSemanticNode {
            source: Some((doc_part.clone(), rocx_contracts::NodeId(10))),
            role: PdfBlockRole::Table,
            start_cmd: 0,
            end_cmd: 2,
            alt_text: None,
            children: vec![
                PdfSemanticNode {
                    source: Some((doc_part.clone(), rocx_contracts::NodeId(11))),
                    role: PdfBlockRole::TableRow,
                    start_cmd: 0,
                    end_cmd: 1,
                    alt_text: None,
                    children: vec![
                        PdfSemanticNode {
                            source: Some((doc_part.clone(), rocx_contracts::NodeId(12))),
                            role: PdfBlockRole::TableCell { is_header: false },
                            start_cmd: 0,
                            end_cmd: 0,
                            alt_text: None,
                            children: Vec::new(),
                        },
                        PdfSemanticNode {
                            source: Some((doc_part.clone(), rocx_contracts::NodeId(13))),
                            role: PdfBlockRole::TableCell { is_header: false },
                            start_cmd: 0,
                            end_cmd: 1,
                            alt_text: None,
                            children: vec![PdfSemanticNode {
                                source: Some((doc_part.clone(), rocx_contracts::NodeId(14))),
                                role: PdfBlockRole::Paragraph,
                                start_cmd: 0,
                                end_cmd: 1,
                                alt_text: None,
                                children: Vec::new(),
                            }],
                        },
                    ],
                },
                PdfSemanticNode {
                    source: Some((doc_part.clone(), rocx_contracts::NodeId(15))),
                    role: PdfBlockRole::TableRow,
                    start_cmd: 1,
                    end_cmd: 2,
                    alt_text: None,
                    children: vec![
                        PdfSemanticNode {
                            source: Some((doc_part.clone(), rocx_contracts::NodeId(12))),
                            role: PdfBlockRole::TableCell { is_header: false },
                            start_cmd: 1,
                            end_cmd: 2,
                            alt_text: None,
                            children: vec![PdfSemanticNode {
                                source: Some((doc_part.clone(), rocx_contracts::NodeId(16))),
                                role: PdfBlockRole::Paragraph,
                                start_cmd: 1,
                                end_cmd: 2,
                                alt_text: None,
                                children: Vec::new(),
                            }],
                        },
                        PdfSemanticNode {
                            source: Some((doc_part, rocx_contracts::NodeId(17))),
                            role: PdfBlockRole::TableCell { is_header: false },
                            start_cmd: 2,
                            end_cmd: 2,
                            alt_text: None,
                            children: Vec::new(),
                        },
                    ],
                },
            ],
        }],
        ..PagePdfSemantics::default()
    };
    let mut session = PageTagSession::new(&sem_vmerge, Vec::new());
    {
        let mut surface = page.surface();
        assert!(session.begin_leaf_command(0, &leaf, &mut surface));
        session.end_leaf_command(&mut surface);
        assert!(session.begin_leaf_command(1, &leaf, &mut surface));
        session.end_leaf_command(&mut surface);
        surface.finish();
    }
    let mut tree = TagTree::new();
    session.finish_into(&mut tree);
    super::join_fragments(&mut tree.children);
    assert_eq!(tree.children.len(), 1);
    let krilla::tagging::Node::Group(tbl) = &tree.children[0] else {
        panic!("expected table group");
    };
    // Row 0 keeps both cells (carried node 12 folded into col 0); unused empty node 17 is pruned.
    let krilla::tagging::Node::Group(r0) = &tbl.children[0] else {
        panic!("expected row 0");
    };
    assert_eq!(
        r0.children.len(),
        2,
        "row 0 must hold merged anchor + col 1"
    );
    assert_eq!(
        tbl.children.len(),
        1,
        "row 1 should collapse after cell 12 merges into row 0 and empty cell 17 is pruned"
    );
    page.finish();
    doc_empty.set_tag_tree(tree);
    assert!(
        doc_empty
            .finish()
            .expect("pdf finish")
            .starts_with(b"%PDF-")
    );
}

#[test]
fn rtl_standalone_lam_alef_roundtrips_without_reversing() {
    use crate::ImportOptions;
    use crate::pdf_export::{ExportContext, ExportOptions, export_document_to_pdf};
    use crate::pdf_import::docx_builder::build_docx_from_structure;
    use crate::pdf_import::import_pdf_to_docx;
    use crate::pdf_import::structure::{DocBlock, DocParagraph, DocRun, StructuredDocument};
    use rocx_fonts::{DiscoveryMode, FontRegistry};

    let doc = StructuredDocument {
        page_width_pt: 612.0,
        page_height_pt: 792.0,
        margins_pt: None,
        blocks: vec![DocBlock::Paragraph(DocParagraph {
            heading_level: None,
            is_ocr_layer: false,
            runs: vec![
                DocRun {
                    text: "\u{0644}\u{0627} ".to_owned(),
                    font_family: "Noto Sans Arabic".to_owned(),
                    font_size_pt: 14.0,
                    bold: false,
                    italic: false,
                    underline: false,
                    hidden: false,
                    color: Rgba8::rgba(255, 0, 0, 255),
                },
                DocRun {
                    text:
                        "\u{0645}\u{062c}\u{0644}\u{0633} \u{0623}\u{0645}\u{0646}\u{0627}\u{0621}"
                            .to_owned(),
                    font_family: "Noto Sans Arabic".to_owned(),
                    font_size_pt: 14.0,
                    bold: false,
                    italic: false,
                    underline: false,
                    hidden: false,
                    color: Rgba8::BLACK,
                },
            ],
            align: None,
            indent_left_pt: 0.0,
            indent_hanging_pt: 0.0,
            indent_first_line_pt: 0.0,
            line_spacing_pt: None,
            space_before_pt: 0.0,
            space_after_pt: 0.0,
            top_border: None,
            bottom_border: None,
        })],
        warnings: Vec::new(),
    };
    let built = build_docx_from_structure(&doc, &ImportOptions::default()).expect("build");
    let fonts = FontRegistry::new(DiscoveryMode::BundledOnly);
    let ctx = ExportContext {
        package: &built.package,
        layout: None,
        fonts: Some(&fonts),
    };
    let (pdf_bytes, _) = export_document_to_pdf(&ctx, &ExportOptions::default()).expect("export");
    let reloaded = import_pdf_to_docx(&pdf_bytes, &ImportOptions::default()).expect("reload");
    let xml =
        String::from_utf8(rocx_store::serialize_ooxml_part(reloaded.package.main_part()).unwrap())
            .unwrap();
    assert!(
        xml.contains("\u{0644}\u{0627}"),
        "standalone Arabic لا must survive round-trip without reversing to ال: {xml}"
    );
}
