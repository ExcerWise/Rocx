use rocx_store::WML_NS;

use crate::line_break::{LayoutOptions, layout_document_full};
use crate::tests::{build_test_pkg, bundled_measurer, collect_paragraphs};

#[test]
fn sections_cover_parity_fillers_landscape_unequal_cols_margins_valign_and_borders() {
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p><w:pPr><w:sectPr><w:vAlign w:val="center"/><w:pgBorders w:offsetFrom="page" w:display="firstPage"><w:top w:val="single" w:sz="12" w:color="112233"/><w:left w:val="single" w:sz="12" w:color="112233"/><w:bottom w:val="single" w:sz="12" w:color="112233"/><w:right w:val="single" w:sz="12" w:color="112233"/></w:pgBorders><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440" w:gutter="720"/><w:rtlGutter/></w:sectPr></w:pPr><w:r><w:t>Sec1</w:t></w:r></w:p>
                <w:p><w:pPr><w:sectPr><w:type w:val="oddPage"/><w:vAlign w:val="bottom"/><w:pgSz w:w="15840" w:h="12240" w:orient="landscape"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr></w:pPr><w:r><w:t>Sec2 odd parity filler test</w:t></w:r></w:p>
                <w:p><w:r><w:t>Continuous col A</w:t></w:r></w:p>
                <w:p><w:r><w:t>Continuous col B</w:t></w:r></w:p>
                <w:sectPr><w:type w:val="continuous"/><w:vAlign w:val="both"/><w:cols w:num="2" w:equalWidth="0" w:sep="1"><w:col w:w="3000" w:space="720"/><w:col w:w="5640"/></w:cols><w:pgBorders w:offsetFrom="text" w:display="notFirstPage"><w:top w:val="single" w:sz="6" w:color="445566"/></w:pgBorders><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
            </w:body></w:document>"#
    );
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:rFonts w:ascii="Calibri"/><w:sz w:val="22"/></w:rPr></w:style></w:styles>"#
    );
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"><w:mirrorMargins/></w:settings>"#);
    let pkg = build_test_pkg(&doc, &styles, &settings, None, None);
    let measurer = bundled_measurer();
    let layout =
        layout_document_full(&pkg, &measurer, None, &LayoutOptions::default()).expect("layout");
    assert!(layout.pages.len() >= 3);
    assert!(!layout.pages[0].page_borders.is_empty());
    assert!(layout.pages.iter().any(|p| p.is_blank_filler));
    assert!(layout.pages.iter().any(|p| p.width_pt > p.height_pt));
    let p0 = collect_paragraphs(&layout, 0)[0];
    assert!(p0.content_rect.y0 > layout.pages[0].content_rect.y0);
}

#[test]
fn resolve_section_content_size_pt_tracks_orientation_margins_columns_and_sections() {
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p><w:pPr><w:sectPr><w:pgSz w:w="15840" w:h="12240" w:orient="landscape"/><w:pgMar w:top="720" w:right="720" w:bottom="720" w:left="720"/></w:sectPr></w:pPr><w:r><w:t>Sec1</w:t></w:r></w:p>
                <w:p><w:r><w:t>Sec2</w:t></w:r></w:p>
                <w:sectPr><w:cols w:num="2" w:space="720"/><w:pgSz w:w="11906" w:h="16838"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
            </w:body></w:document>"#
    );
    let styles = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let pkg = build_test_pkg(&doc, &styles, &settings, None, None);

    let body = super::find_body_element(&pkg.main_part().root).unwrap();
    let paras: Vec<_> = body
        .children
        .iter()
        .filter_map(rocx_store::OoxmlNode::as_element)
        .filter(|e| e.local_name.as_ref() == "p")
        .collect();
    let p0_id = paras[0].id;
    let p1_id = paras[1].id;

    // Sec1: 11x8.5 in landscape with 0.5in margins -> 720x540 pt printable.
    let s1 = super::resolve_section_content_size_pt(&pkg, Some(p0_id));
    assert!((s1.margin_width_pt - 720.0).abs() < 0.5);
    assert!((s1.margin_height_pt - 540.0).abs() < 0.5);
    assert!((s1.column_width_pt - 720.0).abs() < 0.5);

    // Sec2: A4 (595.3 x 841.9 pt) with 1in margins -> 451.3 x 697.9 pt, 2 equal cols w/ 36pt space.
    let s2 = super::resolve_section_content_size_pt(&pkg, Some(p1_id));
    assert!((s2.margin_width_pt - 451.3).abs() < 0.5);
    assert!((s2.margin_height_pt - 697.9).abs() < 0.5);
    assert!((s2.column_width_pt - (451.3 - 36.0) * 0.5).abs() < 0.5);
}

#[test]
fn parse_pg_sz_honors_explicit_dimensions_when_orient_mismatches() {
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p><w:r><w:t>A5 booklet</w:t></w:r></w:p>
                <w:sectPr><w:pgSz w:w="8419" w:h="11906" w:orient="landscape"/><w:pgMar w:top="720" w:right="720" w:bottom="720" w:left="720"/></w:sectPr>
            </w:body></w:document>"#
    );
    let styles = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let pkg = build_test_pkg(&doc, &styles, &settings, None, None);
    let measurer = bundled_measurer();
    let layout =
        layout_document_full(&pkg, &measurer, None, &LayoutOptions::default()).expect("layout");
    assert!((layout.pages[0].width_pt - 420.95).abs() < 0.2);
    assert!((layout.pages[0].height_pt - 595.30).abs() < 0.2);
}

#[test]
fn parse_pg_sz_clamps_oversized_dimensions_to_word_22_inch_limit() {
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p><w:r><w:t>Oversized page</w:t></w:r></w:p>
                <w:sectPr><w:pgSz w:w="65534" w:h="16838"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
            </w:body></w:document>"#
    );
    let styles = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let pkg = build_test_pkg(&doc, &styles, &settings, None, None);
    let measurer = bundled_measurer();
    let layout =
        layout_document_full(&pkg, &measurer, None, &LayoutOptions::default()).expect("layout");
    assert!((layout.pages[0].width_pt - 1584.0).abs() < 0.1);
    assert!((layout.pages[0].height_pt - 841.9).abs() < 0.2);
}

#[test]
fn parse_pg_mar_and_pg_sz_accept_decimal_twips_and_pt_units() {
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p><w:r><w:t>Decimal section margins</w:t></w:r></w:p>
                <w:sectPr>
                    <w:pgSz w:w="11909.0" w:h="16834.5"/>
                    <w:pgMar w:top="566.9291338582677" w:right="566.9291338582677" w:bottom="566.9291338582677" w:left="566.9291338582677" w:header="36pt" w:footer="720.0"/>
                </w:sectPr>
            </w:body></w:document>"#
    );
    let styles = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let pkg = build_test_pkg(&doc, &styles, &settings, None, None);
    let measurer = bundled_measurer();
    let layout =
        layout_document_full(&pkg, &measurer, None, &LayoutOptions::default()).expect("layout");
    let page = &layout.pages[0];
    let col = &page.columns[0];
    assert!(
        (page.width_pt - 595.45).abs() < 0.1,
        "got {}",
        page.width_pt
    );
    assert!(
        (page.height_pt - 841.725).abs() < 0.1,
        "got {}",
        page.height_pt
    );
    assert!((col.rect.x0 - 28.346).abs() < 0.1, "got x0={}", col.rect.x0);
    assert!(
        (col.rect.x1 - (595.45 - 28.346)).abs() < 0.1,
        "got x1={}",
        col.rect.x1
    );
    assert!((col.rect.y0 - 28.346).abs() < 0.1, "got y0={}", col.rect.y0);

    let invalid_doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p><w:r><w:t>Fallback on non-finite</w:t></w:r></w:p>
                <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="720" w:right="infpt" w:bottom="720" w:left="NaN"/></w:sectPr>
            </w:body></w:document>"#
    );
    let invalid_pkg = build_test_pkg(&invalid_doc, &styles, &settings, None, None);
    let invalid_layout =
        layout_document_full(&invalid_pkg, &measurer, None, &LayoutOptions::default())
            .expect("non-finite margins fall back safely");
    assert!((invalid_layout.pages[0].columns[0].rect.x0 - 72.0).abs() < 0.1);
    assert!((invalid_layout.pages[0].columns[0].rect.x1 - (612.0 - 72.0)).abs() < 0.1);
}

#[test]
fn chapter_prefixed_page_numbers_flow_into_page_pageref_and_toc() {
    use crate::model::{BlockBox, PositionedRunKind};
    use crate::tests::{ExtraTestPart, build_test_pkg_extra};
    use rocx_store::{
        CONTENT_TYPE_FOOTER, CONTENT_TYPE_NUMBERING, REL_TYPE_FOOTER, REL_TYPE_NUMBERING,
    };

    let numbering = format!(
        r#"<w:numbering xmlns:w="{WML_NS}">
                <w:abstractNum w:abstractNumId="1">
                    <w:lvl w:ilvl="0"><w:start w:val="1"/><w:numFmt w:val="decimal"/><w:lvlText w:val="%1."/></w:lvl>
                </w:abstractNum>
                <w:num w:numId="1"><w:abstractNumId w:val="1"/></w:num>
            </w:numbering>"#
    );
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}">
                <w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:rFonts w:ascii="Calibri"/><w:sz w:val="22"/></w:rPr></w:style>
                <w:style w:type="paragraph" w:styleId="Heading1"><w:name w:val="heading 1"/><w:pPr><w:outlineLvl w:val="0"/><w:numPr><w:ilvl w:val="0"/><w:numId w:val="1"/></w:numPr></w:pPr></w:style>
            </w:styles>"#
    );
    let footer_xml = format!(
        r#"<w:ftr xmlns:w="{WML_NS}"><w:p><w:fldSimple w:instr=" PAGE "><w:r><w:t>0</w:t></w:r></w:fldSimple></w:p></w:ftr>"#
    );
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:r="{rels_ns}">
                <w:body>
                    <w:p><w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText xml:space="preserve"> TOC \o "1-3" </w:instrText></w:r><w:r><w:fldChar w:fldCharType="separate"/></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r></w:p>
                    <w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:bookmarkStart w:id="1" w:name="ch1"/><w:r><w:t>Intro Chapter</w:t></w:r><w:bookmarkEnd w:id="1"/></w:p>
                    <w:p><w:r><w:t xml:space="preserve">Ref ch2: </w:t></w:r><w:fldSimple w:instr=" PAGEREF ch2 "><w:r><w:t>0</w:t></w:r></w:fldSimple><w:r><w:br w:type="page"/></w:r></w:p>
                    <w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:bookmarkStart w:id="2" w:name="ch2"/><w:r><w:t>Second Chapter</w:t></w:r><w:bookmarkEnd w:id="2"/></w:p>
                    <w:p><w:pPr><w:sectPr><w:footerReference w:type="default" r:id="rIdFtr"/><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/><w:pgNumType w:chapStyle="1" w:chapSep="period"/></w:sectPr></w:pPr><w:r><w:t>Sec1 body</w:t></w:r></w:p>
                    <w:p><w:r><w:t>EmDash section</w:t></w:r></w:p>
                    <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/><w:pgNumType w:start="1" w:chapStyle="1" w:chapSep="enDash"/></w:sectPr>
                </w:body>
            </w:document>"#,
        rels_ns = rocx_store::RELS_NS
    );
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let pkg = build_test_pkg_extra(
        &doc,
        &styles,
        &settings,
        None,
        None,
        &[
            ExtraTestPart {
                part_path: "word/numbering.xml",
                content_type: CONTENT_TYPE_NUMBERING,
                rel_id: "rIdNum",
                rel_type: REL_TYPE_NUMBERING,
                target: "numbering.xml",
                xml: &numbering,
            },
            ExtraTestPart {
                part_path: "word/footer1.xml",
                content_type: CONTENT_TYPE_FOOTER,
                rel_id: "rIdFtr",
                rel_type: REL_TYPE_FOOTER,
                target: "footer1.xml",
                xml: &footer_xml,
            },
        ],
    );
    let measurer = bundled_measurer();
    let layout =
        layout_document_full(&pkg, &measurer, None, &LayoutOptions::default()).expect("layout");
    assert_eq!(layout.pages.len(), 3);
    assert_eq!(layout.pages[0].formatted_page_number.as_ref(), "1.1");
    assert_eq!(layout.pages[1].formatted_page_number.as_ref(), "2.2");
    assert_eq!(layout.pages[2].formatted_page_number.as_ref(), "2\u{2013}1");
    assert_eq!(layout.toc_entries.len(), 2);
    assert_eq!(layout.toc_entries[0].page_number, "1.1");
    assert_eq!(layout.toc_entries[1].page_number, "2.2");
    assert_eq!(
        layout
            .bookmarks
            .get("ch2")
            .expect("ch2")
            .display_page_number,
        "2.2"
    );
    let ftr_run = layout.pages[1]
        .footers
        .first()
        .and_then(|f| f.blocks.first())
        .and_then(|b| match b {
            BlockBox::Paragraph(p) => p.lines.first().and_then(|l| {
                l.runs
                    .iter()
                    .find(|r| r.kind == PositionedRunKind::FieldResult)
            }),
            _ => None,
        })
        .expect("footer PAGE run");
    assert!(!ftr_run.glyphs.is_empty());
}

#[test]
fn paper_src_and_form_prot_populate_page_layout_metadata() {
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p><w:r><w:t>Sec0 page 1</w:t><w:br w:type="page"/></w:r></w:p>
                <w:p><w:pPr><w:sectPr><w:paperSrc w:first="1" w:other="4"/><w:formProt w:val="0"/><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr></w:pPr><w:r><w:t>Sec0 page 2</w:t></w:r></w:p>
                <w:p><w:r><w:t>Sec1 locked</w:t></w:r></w:p>
                <w:sectPr><w:paperSrc w:first="15"/><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
            </w:body></w:document>"#
    );
    let styles = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
    let settings = format!(
        r#"<w:settings xmlns:w="{WML_NS}"><w:documentProtection w:edit="forms" w:enforcement="1"/></w:settings>"#
    );
    let pkg = build_test_pkg(&doc, &styles, &settings, None, None);
    let measurer = bundled_measurer();
    let layout =
        layout_document_full(&pkg, &measurer, None, &LayoutOptions::default()).expect("layout");
    assert_eq!(layout.pages.len(), 3);
    assert_eq!(layout.pages[0].paper_tray_id, Some(1));
    assert!(!layout.pages[0].forms_protected);
    assert_eq!(layout.pages[1].paper_tray_id, Some(4));
    assert!(!layout.pages[1].forms_protected);
    assert_eq!(layout.pages[2].paper_tray_id, Some(15));
    assert!(layout.pages[2].forms_protected);
}

#[test]
fn shift_line_contents_xy_shifts_vertical_tab_leader_baseline_by_dx() {
    use std::sync::Arc;

    use crate::cascade::TabStopLeader;
    use crate::model::{LineBox, TabLeaderBox};
    use crate::section::shift_line_contents_xy;
    use rocx_fonts::{FontKey, GlyphSynthesis, VerticalLayoutMode};

    let make_line = |vertical_mode: VerticalLayoutMode| LineBox {
        line_index: 0,
        rect: kurbo::Rect::new(0.0, 0.0, 14.0, 5.0),
        baseline_y_pt: 7.0,
        ascent_pt: 10.0,
        descent_pt: 4.0,
        is_rtl: false,
        is_last_line_of_paragraph: true,
        ended_by_manual_break: false,
        ended_by_page_break: false,
        ended_with_hyphen: false,
        utf16_start: 0,
        utf16_end: 0,
        runs: Arc::from([]),
        spacers: Arc::from([]),
        shadings: Arc::from([]),
        inline_borders: Arc::from([]),
        tab_leaders: Arc::from([TabLeaderBox {
            rect: kurbo::Rect::new(0.0, 1.0, 14.0, 4.0),
            baseline_y_pt: 7.0,
            leader: TabStopLeader::Dot,
            leader_char: '.',
            offset_pt: 0.0,
            advance_pt: 1.5,
            glyph_count: 2,
            glyph_id: 1,
            font_key: FontKey(1),
            font_size_pt: 10.0,
            synthesis: GlyphSynthesis::default(),
            color: crate::theme::RgbColor::new(0, 0, 0),
        }]),
        list_bullet_image: None,
        formatting_marks: Arc::from([]),
        proof_squiggles: Arc::from([]),
        language_spans: Arc::from([]),
        has_change_bar: false,
        change_bar_author_color: None,
        vertical_mode,
    };

    let mut vert = make_line(VerticalLayoutMode::VerticalUax50Rl);
    shift_line_contents_xy(&mut vert, 120.0, 35.0, false);
    assert!((vert.baseline_y_pt - 127.0).abs() < 1e-6);
    assert!((vert.tab_leaders[0].baseline_y_pt - 127.0).abs() < 1e-6);
    assert!((vert.tab_leaders[0].rect.x0 - 120.0).abs() < 1e-6);
    assert!((vert.tab_leaders[0].rect.y0 - 36.0).abs() < 1e-6);

    let mut horz = make_line(VerticalLayoutMode::Horizontal);
    shift_line_contents_xy(&mut horz, 120.0, 35.0, false);
    assert!((horz.baseline_y_pt - 42.0).abs() < 1e-6);
    assert!((horz.tab_leaders[0].baseline_y_pt - 42.0).abs() < 1e-6);
}

#[test]
fn doc_grid_parses_all_types_and_char_space_units() {
    use super::{DocGridType, parse_section_spec};
    use crate::line_break::LayoutOptions;
    use crate::theme::ThemeCatalog;

    let parse_grid = |attrs: &str| {
        let doc = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p/><w:sectPr><w:docGrid {attrs}/></w:sectPr></w:body></w:document>"#
        );
        let pkg = build_test_pkg(
            &doc,
            &format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#),
            &format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#),
            None,
            None,
        );
        let body =
            crate::line_break::find_body_element(pkg.main_part().root.as_ref()).expect("body");
        let sect_pr = crate::cascade::find_wml_child(body, "sectPr").expect("sectPr");
        parse_section_spec(
            Some(sect_pr),
            false,
            false,
            &ThemeCatalog::default(),
            &LayoutOptions::default(),
        )
    };

    let sp_default = parse_grid(r#"w:type="default" w:linePitch="360""#);
    assert_eq!(sp_default.doc_grid_type, DocGridType::Default);
    assert_eq!(sp_default.grid_pitch_pt, None);
    assert_eq!(sp_default.char_grid_spec().char_pitch_pt(10.5), None);

    let sp_lines = parse_grid(r#"w:type="lines" w:linePitch="360" w:charSpace="4096""#);
    assert_eq!(sp_lines.doc_grid_type, DocGridType::Lines);
    assert_eq!(sp_lines.grid_pitch_pt, Some(18.0));
    assert_eq!(sp_lines.char_space_raw, Some(4096));
    assert_eq!(sp_lines.char_grid_spec().char_pitch_pt(10.5), None);

    let sp_lac = parse_grid(r#"w:type="linesAndChars" w:linePitch="312" w:charSpace="8192""#);
    assert_eq!(sp_lac.doc_grid_type, DocGridType::LinesAndChars);
    assert_eq!(sp_lac.grid_pitch_pt, Some(15.6));
    assert_eq!(sp_lac.char_grid_spec().char_pitch_pt(10.0), Some(12.0));

    // Negative charSpace (two's complement u32 encoding of -4096) shrinks pitch by 1pt.
    let sp_snap = parse_grid(r#"w:type="snapToChars" w:charSpace="4294963200""#);
    assert_eq!(sp_snap.doc_grid_type, DocGridType::SnapToChars);
    assert_eq!(sp_snap.grid_pitch_pt, None);
    assert_eq!(sp_snap.char_space_raw, Some(-4096));
    assert_eq!(sp_snap.char_grid_spec().char_pitch_pt(10.0), Some(9.0));
}
