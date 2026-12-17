use super::*;

#[test]
fn autofit_deduces_and_distributes_spanned_tc_w_columns() {
    // 1) 1-unknown deduction matching 5-column form where cols 1 & 2 never appear unspanned.
    let body_deduce = r#"
            <w:tbl>
                <w:tblPr>
                    <w:tblW w:w="10689" w:type="dxa"/>
                    <w:tblLayout w:type="autofit"/>
                </w:tblPr>
                <w:tblGrid>
                    <w:gridCol w:w="1446"/>
                    <w:gridCol w:w="2210"/>
                    <w:gridCol w:w="1644"/>
                    <w:gridCol w:w="2129"/>
                    <w:gridCol w:w="3260"/>
                </w:tblGrid>
                <w:tr>
                    <w:tc><w:tcPr><w:tcW w:w="1446" w:type="dxa"/></w:tcPr><w:p><w:r><w:t>Col0</w:t></w:r></w:p></w:tc>
                    <w:tc><w:tcPr><w:tcW w:w="3854" w:type="dxa"/><w:gridSpan w:val="2"/></w:tcPr><w:p><w:r><w:t>Span12</w:t></w:r></w:p></w:tc>
                    <w:tc><w:tcPr><w:tcW w:w="2129" w:type="dxa"/></w:tcPr><w:p><w:r><w:t>Col3</w:t></w:r></w:p></w:tc>
                    <w:tc><w:tcPr><w:tcW w:w="3260" w:type="dxa"/></w:tcPr><w:p><w:r><w:t>Col4</w:t></w:r></w:p></w:tc>
                </w:tr>
                <w:tr>
                    <w:tc><w:tcPr><w:tcW w:w="3656" w:type="dxa"/><w:gridSpan w:val="2"/></w:tcPr><w:p><w:r><w:t>Long header text spanning col0 and col1</w:t></w:r></w:p></w:tc>
                    <w:tc><w:tcPr><w:tcW w:w="3773" w:type="dxa"/><w:gridSpan w:val="2"/></w:tcPr><w:p><w:r><w:t>Header23</w:t></w:r></w:p></w:tc>
                    <w:tc><w:tcPr><w:tcW w:w="3260" w:type="dxa"/></w:tcPr><w:p><w:r><w:t>S</w:t></w:r></w:p></w:tc>
                </w:tr>
            </w:tbl>"#;
    let layout_deduce = layout_wml(body_deduce, "", "");
    let tables_deduce = collect_tables(&layout_deduce);
    assert_eq!(tables_deduce.len(), 1);
    let row0 = &tables_deduce[0].1.rows[0];
    let expected_row0 = [72.3, 192.7, 106.45, 163.0];
    for (i, (cell, exp)) in row0.cells.iter().zip(expected_row0).enumerate() {
        let w = cell.rect.width();
        assert!(
            (w - exp).abs() < 0.5,
            "row0 cell[{i}] width expected {exp}, got {w}"
        );
    }
    let span01_w = tables_deduce[0].1.rows[1].cells[0].rect.width();
    assert!(
        (span01_w - 182.8).abs() < 0.5,
        "row1 spanned cell [0..2] expected 182.8pt, got {span01_w}"
    );

    // 2) Multi-unknown spanned distribution: gridCol 3:1 ratio + equal split fallback when gridCols absent,
    //    plus edges (tcW < known_sum, w:type="auto").
    let body_multi = r#"
            <w:tbl>
                <w:tblPr>
                    <w:tblW w:w="5000" w:type="dxa"/>
                    <w:tblLayout w:type="autofit"/>
                </w:tblPr>
                <w:tblGrid>
                    <w:gridCol w:w="1000"/>
                    <w:gridCol w:w="3000"/>
                    <w:gridCol w:w="1000"/>
                </w:tblGrid>
                <w:tr>
                    <w:tc><w:tcPr><w:tcW w:w="1000" w:type="dxa"/></w:tcPr><w:p><w:r><w:t>A</w:t></w:r></w:p></w:tc>
                    <w:tc><w:tcPr><w:tcW w:w="4000" w:type="dxa"/><w:gridSpan w:val="2"/></w:tcPr><w:p><w:r><w:t>Span12</w:t></w:r></w:p></w:tc>
                </w:tr>
                <w:tr>
                    <w:tc><w:tcPr><w:tcW w:w="1000" w:type="dxa"/></w:tcPr><w:p><w:r><w:t>A2</w:t></w:r></w:p></w:tc>
                    <w:tc><w:tcPr><w:tcW w:w="0" w:type="auto"/></w:tcPr><w:p><w:r><w:t>B</w:t></w:r></w:p></w:tc>
                    <w:tc><w:tcPr><w:tcW w:w="0" w:type="auto"/></w:tcPr><w:p><w:r><w:t>C</w:t></w:r></w:p></w:tc>
                </w:tr>
            </w:tbl>
            <w:p/>
            <w:tbl>
                <w:tblPr>
                    <w:tblW w:w="5000" w:type="dxa"/>
                    <w:tblLayout w:type="autofit"/>
                </w:tblPr>
                <w:tr>
                    <w:tc><w:tcPr><w:tcW w:w="1000" w:type="dxa"/></w:tcPr><w:p><w:r><w:t>A</w:t></w:r></w:p></w:tc>
                    <w:tc><w:tcPr><w:tcW w:w="4000" w:type="dxa"/><w:gridSpan w:val="2"/></w:tcPr><w:p><w:r><w:t>X</w:t></w:r></w:p></w:tc>
                </w:tr>
                <w:tr>
                    <w:tc><w:tcPr><w:tcW w:w="1000" w:type="dxa"/></w:tcPr><w:p><w:r><w:t>A2</w:t></w:r></w:p></w:tc>
                    <w:tc><w:tcPr><w:tcW w:w="0" w:type="auto"/></w:tcPr><w:p><w:r><w:t>B</w:t></w:r></w:p></w:tc>
                    <w:tc><w:tcPr><w:tcW w:w="0" w:type="auto"/></w:tcPr><w:p><w:r><w:t>C</w:t></w:r></w:p></w:tc>
                </w:tr>
            </w:tbl>"#;
    let layout_multi = layout_wml(body_multi, "", "");
    let tables_multi = collect_tables(&layout_multi);
    assert_eq!(tables_multi.len(), 2);
    let row1_grid = &tables_multi[0].1.rows[1];
    assert!((row1_grid.cells[0].rect.width() - 50.0).abs() < 0.5);
    assert!((row1_grid.cells[1].rect.width() - 150.0).abs() < 0.5);
    assert!((row1_grid.cells[2].rect.width() - 50.0).abs() < 0.5);
    let row1_nogrid = &tables_multi[1].1.rows[1];
    assert!((row1_nogrid.cells[0].rect.width() - 50.0).abs() < 0.5);
    assert!((row1_nogrid.cells[1].rect.width() - 100.0).abs() < 0.5);
    assert!((row1_nogrid.cells[2].rect.width() - 100.0).abs() < 0.5);
}

#[test]
fn floating_table_preserves_space_after_and_bordered_rows_include_horiz_border_pad() {
    // 1) Text-anchored floating table advances past preceding paragraph's space_after (10pt).
    let text_float_doc = |after_twips: u32| -> String {
        format!(
            r#"<w:p><w:pPr><w:spacing w:after="{after_twips}"/></w:pPr><w:r><w:t>Lead</w:t></w:r></w:p>
                <w:tbl>
                    <w:tblPr>
                        <w:tblpPr w:vertAnchor="text" w:horzAnchor="margin" w:tblpY="100"/>
                        <w:tblW w:w="2000" w:type="dxa"/>
                    </w:tblPr>
                    <w:tblGrid><w:gridCol w:w="2000"/></w:tblGrid>
                    <w:tr><w:tc><w:p><w:r><w:t>Cell</w:t></w:r></w:p></w:tc></w:tr>
                </w:tbl>
                <w:p><w:pPr><w:spacing w:before="0" w:after="0"/></w:pPr><w:r><w:t>Follow</w:t></w:r></w:p>"#
        )
    };
    let l0 = layout_wml(&text_float_doc(0), "", "");
    let l200 = layout_wml(&text_float_doc(200), "", "");
    let t0 = collect_tables(&l0)[0].1.rect.y0;
    let t200 = collect_tables(&l200)[0].1.rect.y0;
    assert!(
        (t200 - t0 - 10.0).abs() < 0.25,
        "text-anchored floating table must shift by 10pt spaceAfter: t0={t0}, t200={t200}"
    );
    let BlockBox::Paragraph(f0) = l0.pages[0].columns[0].blocks.last().expect("follow0") else {
        panic!("expected trailing paragraph");
    };
    let BlockBox::Paragraph(f200) = l200.pages[0].columns[0].blocks.last().expect("follow200")
    else {
        panic!("expected trailing paragraph");
    };
    assert!(
        (f200.rect.y0 - f0.rect.y0 - 10.0).abs() < 0.25,
        "paragraph following text-anchored float must preserve 10pt spaceAfter delta: f0={}, f200={}",
        f0.rect.y0,
        f200.rect.y0
    );

    // 2) Narrow page-anchored floating table (side_room >= 36pt) leaves preceding spaceAfter intact for following paragraph.
    let page_float_doc = |after_twips: u32| -> String {
        format!(
            r#"<w:p><w:pPr><w:spacing w:after="{after_twips}"/></w:pPr><w:r><w:t>Lead</w:t></w:r></w:p>
                <w:tbl>
                    <w:tblPr>
                        <w:tblpPr w:vertAnchor="page" w:horzAnchor="page" w:tblpX="5000" w:tblpY="1000"/>
                        <w:tblW w:w="1200" w:type="dxa"/>
                    </w:tblPr>
                    <w:tblGrid><w:gridCol w:w="1200"/></w:tblGrid>
                    <w:tr><w:tc><w:p><w:r><w:t>Side</w:t></w:r></w:p></w:tc></w:tr>
                </w:tbl>
                <w:p><w:pPr><w:spacing w:before="0" w:after="0"/></w:pPr><w:r><w:t>Follow</w:t></w:r></w:p>"#
        )
    };
    let p0 = layout_wml(&page_float_doc(0), "", "");
    let p200 = layout_wml(&page_float_doc(200), "", "");
    let BlockBox::Paragraph(pf0) = p0.pages[0].columns[0].blocks.last().expect("pf0") else {
        panic!("expected trailing paragraph");
    };
    let BlockBox::Paragraph(pf200) = p200.pages[0].columns[0].blocks.last().expect("pf200") else {
        panic!("expected trailing paragraph");
    };
    assert!(
        (pf200.rect.y0 - pf0.rect.y0 - 10.0).abs() < 0.25,
        "narrow page-anchored float must preserve preceding 10pt spaceAfter for following para: pf0={}, pf200={}",
        pf0.rect.y0,
        pf200.rect.y0
    );

    // 3) Auto-height bordered rows include collapsed 0.5*top + 0.5*bottom border width (0.5pt for sz="4").
    let border_doc = |with_borders: bool| -> String {
        let bdr = if with_borders {
            r#"<w:tblBorders><w:top w:val="single" w:sz="4"/><w:bottom w:val="single" w:sz="4"/><w:insideH w:val="single" w:sz="4"/></w:tblBorders>"#
        } else {
            ""
        };
        format!(
            r#"<w:tbl>
                    <w:tblPr><w:tblW w:w="2000" w:type="dxa"/>{bdr}</w:tblPr>
                    <w:tblGrid><w:gridCol w:w="2000"/></w:tblGrid>
                    <w:tr><w:tc><w:p/></w:tc></w:tr>
                    <w:tr><w:tc><w:p/></w:tc></w:tr>
                </w:tbl>"#
        )
    };
    let nb = collect_tables(&layout_wml(&border_doc(false), "", ""))[0]
        .1
        .rect
        .height();
    let wb = collect_tables(&layout_wml(&border_doc(true), "", ""))[0]
        .1
        .rect
        .height();
    assert!(
        ((wb - nb) - 1.0).abs() < 0.05,
        "two 0.5pt-bordered auto rows must add 1.0pt over borderless ({nb} vs {wb})"
    );
}

#[test]
fn cell_paragraphs_honor_leading_space_before_and_trailing_space_after() {
    // 1) Single-paragraph cell: before=120 (6pt) + after=120 (6pt) adds 12pt to row height
    //    and shifts paragraph line 6pt down.
    let single_doc = |before_twips: u32, after_twips: u32| -> String {
        format!(
            r#"<w:tbl>
                    <w:tblPr><w:tblW w:w="3000" w:type="dxa"/></w:tblPr>
                    <w:tblGrid><w:gridCol w:w="3000"/></w:tblGrid>
                    <w:tr><w:tc><w:p>
                        <w:pPr><w:spacing w:before="{before_twips}" w:after="{after_twips}"/></w:pPr>
                        <w:r><w:t>Cell</w:t></w:r>
                    </w:p></w:tc></w:tr>
                </w:tbl>"#
        )
    };
    let t0 = collect_tables(&layout_wml(&single_doc(0, 0), "", ""))[0]
        .1
        .clone();
    let t12 = collect_tables(&layout_wml(&single_doc(120, 120), "", ""))[0]
        .1
        .clone();
    let h0 = t0.rect.height();
    let h12 = t12.rect.height();
    assert!(
        ((h12 - h0) - 12.0).abs() < 0.25,
        "before=6pt + after=6pt must add 12pt to single-para cell row height: h0={h0}, h12={h12}"
    );
    let BlockBox::Paragraph(p0) = &t0.rows[0].cells[0].blocks[0] else {
        panic!("expected p0");
    };
    let BlockBox::Paragraph(p12) = &t12.rows[0].cells[0].blocks[0] else {
        panic!("expected p12");
    };
    assert!(
        ((p12.rect.y0 - p0.rect.y0) - 6.0).abs() < 0.25,
        "before=120 must shift first paragraph line 6pt down inside cell: p0={}, p12={}",
        p0.rect.y0,
        p12.rect.y0
    );

    // 2) Multi-paragraph cell: P1(before=100=5pt, after=120=6pt), P2(before=80=4pt, after=140=7pt)
    //    total spacing = 5 + max(6, 4) + 7 = 18pt.
    let multi_doc = |with_spacing: bool| -> String {
        let (p1s, p2s) = if with_spacing {
            (
                r#"w:before="100" w:after="120""#,
                r#"w:before="80" w:after="140""#,
            )
        } else {
            (r#"w:before="0" w:after="0""#, r#"w:before="0" w:after="0""#)
        };
        format!(
            r#"<w:tbl>
                    <w:tblPr><w:tblW w:w="3000" w:type="dxa"/></w:tblPr>
                    <w:tblGrid><w:gridCol w:w="3000"/></w:tblGrid>
                    <w:tr><w:tc>
                        <w:p><w:pPr><w:spacing {p1s}/></w:pPr><w:r><w:t>P1</w:t></w:r></w:p>
                        <w:p><w:pPr><w:spacing {p2s}/></w:pPr><w:r><w:t>P2</w:t></w:r></w:p>
                    </w:tc></w:tr>
                </w:tbl>"#
        )
    };
    let mh0 = collect_tables(&layout_wml(&multi_doc(false), "", ""))[0]
        .1
        .rect
        .height();
    let mh18 = collect_tables(&layout_wml(&multi_doc(true), "", ""))[0]
        .1
        .rect
        .height();
    assert!(
        ((mh18 - mh0) - 18.0).abs() < 0.25,
        "multi-para cell must collapse P1.after/P2.before and keep P1.before+P2.after (18pt): {mh0} vs {mh18}"
    );

    // 3) Nested table followed by trailing paragraph honors both before and after spacing.
    let nested_doc = |before_twips: u32, after_twips: u32| -> String {
        format!(
            r#"<w:tbl>
                    <w:tblPr><w:tblW w:w="4000" w:type="dxa"/></w:tblPr>
                    <w:tblGrid><w:gridCol w:w="4000"/></w:tblGrid>
                    <w:tr><w:tc>
                        <w:tbl>
                            <w:tblPr><w:tblW w:w="2000" w:type="dxa"/></w:tblPr>
                            <w:tblGrid><w:gridCol w:w="2000"/></w:tblGrid>
                            <w:tr><w:tc><w:p><w:pPr><w:spacing w:before="0" w:after="0"/></w:pPr><w:r><w:t>N</w:t></w:r></w:p></w:tc></w:tr>
                        </w:tbl>
                        <w:p><w:pPr><w:spacing w:before="{before_twips}" w:after="{after_twips}"/></w:pPr><w:r><w:t>Tail</w:t></w:r></w:p>
                    </w:tc></w:tr>
                </w:tbl>"#
        )
    };
    let nt0 = collect_tables(&layout_wml(&nested_doc(0, 0), "", ""))[0]
        .1
        .rect
        .height();
    let nt16 = collect_tables(&layout_wml(&nested_doc(160, 160), "", ""))[0]
        .1
        .rect
        .height();
    assert!(
        ((nt16 - nt0) - 16.0).abs() < 0.25,
        "paragraph after nested table must honor before+after spacing (16pt): {nt0} vs {nt16}"
    );
}

#[test]
fn inline_table_clears_blocking_wrap_obstacle_while_narrow_table_wraps_beside() {
    let wp_ns = rocx_store::WP_NS;
    let a_ns = rocx_store::DRAWINGML_NS;
    let anchor_xml = |wrap_tag: &str, cx_emu: i64, cy_emu: i64| -> String {
        format!(
            r#"<w:p><w:r><w:drawing>
                    <wp:anchor xmlns:wp="{wp_ns}" allowOverlap="1" behindDoc="0" distT="0" distB="0" distL="0" distR="0" relativeHeight="0" simplePos="0">
                        <wp:simplePos x="0" y="0"/>
                        <wp:positionH relativeFrom="column"><wp:posOffset>0</wp:posOffset></wp:positionH>
                        <wp:positionV relativeFrom="paragraph"><wp:posOffset>0</wp:posOffset></wp:positionV>
                        <wp:extent cx="{cx_emu}" cy="{cy_emu}"/>
                        <wp:effectExtent l="0" t="0" r="0" b="0"/>
                        {wrap_tag}
                        <wp:docPr id="1" name="Rect"/>
                        <a:graphic xmlns:a="{a_ns}"><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/2006/picture"/></a:graphic>
                    </wp:anchor>
                </w:drawing></w:r></w:p>"#
        )
    };

    // 1) Wide obstacle (cx=400pt = 5_080_000 EMU, cy=60pt = 762_000 EMU) with wrapTopAndBottom:
    //    full-width inline table (9000 dxa = 450pt) does not fit beside it and must advance below y1.
    let blocking_body = format!(
        r#"{}
            <w:tbl>
                <w:tblPr><w:tblW w:w="9000" w:type="dxa"/></w:tblPr>
                <w:tblGrid><w:gridCol w:w="9000"/></w:tblGrid>
                <w:tr><w:tc><w:p><w:r><w:t>FullWidthTable</w:t></w:r></w:p></w:tc></w:tr>
            </w:tbl>"#,
        anchor_xml(
            r#"<wp:wrapTopAndBottom distT="0" distB="0"/>"#,
            5_080_000,
            762_000
        )
    );
    let blk_layout = layout_wml(&blocking_body, "", "");
    let obs_bottom = blk_layout.pages[0].floating_anchors[0].rect.y1;
    let tbl_top = collect_tables(&blk_layout)[0].1.rect.y0;
    assert!(
        tbl_top >= obs_bottom - 0.5,
        "inline table ({tbl_top}) must clear blocking wrap obstacle bottom ({obs_bottom})"
    );

    // 2) Narrow inline table (2400 dxa = 120pt) beside left-aligned wrapSquare (cx=200pt = 2_540_000 EMU):
    //    fits in the remaining ~250pt right segment and stays on the same line band rather than dropping below.
    let side_body = format!(
        r#"{}
            <w:tbl>
                <w:tblPr><w:tblW w:w="2400" w:type="dxa"/></w:tblPr>
                <w:tblGrid><w:gridCol w:w="2400"/></w:tblGrid>
                <w:tr><w:tc><w:p><w:r><w:t>SideTable</w:t></w:r></w:p></w:tc></w:tr>
            </w:tbl>"#,
        anchor_xml(
            r#"<wp:wrapSquare wrapText="bothSides" distT="0" distB="0" distL="0" distR="0"/>"#,
            2_540_000,
            762_000
        )
    );
    let side_layout = layout_wml(&side_body, "", "");
    let side_obs = &side_layout.pages[0].floating_anchors[0].rect;
    let side_tbl = &collect_tables(&side_layout)[0].1.rect;
    assert!(
        side_tbl.y0 < side_obs.y1 - 10.0 && side_tbl.x0 >= side_obs.x1 - 0.5,
        "narrow table ({side_tbl:?}) must wrap beside obstacle ({side_obs:?})"
    );
}

#[test]
fn splittable_table_with_footer_wrap_obstacle_and_full_page_obstacle_do_not_spin_blank_pages() {
    use rocx_store::{CONTENT_TYPE_FOOTER, REL_TYPE_FOOTER};

    use crate::tests::{ExtraTestPart, build_test_pkg_extra};

    let wp_ns = rocx_store::WP_NS;
    let a_ns = rocx_store::DRAWINGML_NS;
    let anchor_block = |wrap_tag: &str, cx_emu: i64, cy_emu: i64| -> String {
        format!(
            r#"<w:drawing>
                    <wp:anchor xmlns:wp="{wp_ns}" allowOverlap="1" behindDoc="1" distT="0" distB="0" distL="0" distR="0" relativeHeight="0" simplePos="0">
                        <wp:simplePos x="0" y="0"/>
                        <wp:positionH relativeFrom="column"><wp:posOffset>0</wp:posOffset></wp:positionH>
                        <wp:positionV relativeFrom="paragraph"><wp:posOffset>0</wp:posOffset></wp:positionV>
                        <wp:extent cx="{cx_emu}" cy="{cy_emu}"/>
                        <wp:effectExtent l="0" t="0" r="0" b="0"/>
                        {wrap_tag}
                        <wp:docPr id="1" name="Obs"/>
                        <a:graphic xmlns:a="{a_ns}"><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/picture"/></a:graphic>
                    </wp:anchor>
                </w:drawing>"#
        )
    };

    let footer_xml = format!(
        r#"<w:ftr xmlns:w="{WML_NS}"><w:p><w:r>{}</w:r><w:r><w:t>Footer</w:t></w:r></w:p></w:ftr>"#,
        anchor_block(
            r#"<wp:wrapTight wrapText="bothSides" distT="0" distB="0" distL="0" distR="0"><wp:wrapPolygon edited="0"><wp:start x="0" y="0"/><wp:lineTo x="0" y="21600"/><wp:lineTo x="21600" y="21600"/><wp:lineTo x="21600" y="0"/><wp:lineTo x="0" y="0"/></wp:wrapPolygon></wp:wrapTight>"#,
            5_080_000,
            762_000,
        )
    );
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:rFonts w:ascii="Calibri" w:hAnsi="Calibri"/><w:sz w:val="22"/></w:rPr></w:style></w:styles>"#
    );
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let footer_part = ExtraTestPart {
        part_path: "word/footer1.xml",
        content_type: CONTENT_TYPE_FOOTER,
        rel_id: "rIdF1",
        rel_type: REL_TYPE_FOOTER,
        target: "footer1.xml",
        xml: &footer_xml,
    };

    // 1) Splittable 60-paragraph row taller than a page with a footer wrapTight anchor below col_bottom:
    //    must paginate compactly (<= 4 pages) instead of pushing continuation slices past col_bottom.
    let mut cell_paras = String::new();
    for i in 1..=60 {
        cell_paras.push_str(&format!(
                "<w:p><w:r><w:t>Policy Clause {i} with enough text to occupy its own line in the cell.</w:t></w:r></w:p>"
            ));
    }
    let split_doc = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><w:body>
                <w:tbl>
                    <w:tblPr><w:tblW w:w="9000" w:type="dxa"/></w:tblPr>
                    <w:tblGrid><w:gridCol w:w="9000"/></w:tblGrid>
                    <w:tr><w:tc>{cell_paras}</w:tc></w:tr>
                </w:tbl>
                <w:sectPr><w:footerReference w:type="default" r:id="rIdF1"/><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440" w:footer="720"/></w:sectPr>
            </w:body></w:document>"#
    );
    let split_pkg = build_test_pkg_extra(
        &split_doc,
        &styles,
        &settings,
        None,
        None,
        std::slice::from_ref(&footer_part),
    );
    let split_layout = layout_document_full(
        &split_pkg,
        &bundled_measurer(),
        None,
        &LayoutOptions::default(),
    )
    .expect("split layout");
    assert!(
        split_layout.pages.len() <= 4,
        "splittable table with footer obstacle should stay compact (<= 4 pages), got {}",
        split_layout.pages.len()
    );
    for (p_idx, tbl) in collect_tables(&split_layout) {
        let page = &split_layout.pages[p_idx];
        let col_bottom = page.content_rect.y1;
        assert!(
            tbl.rect.y0 < col_bottom,
            "table fragment on page {p_idx} started off-page at y0={} (col_bottom={col_bottom})",
            tbl.rect.y0
        );
    }

    // 2) Full-page blocking wrapTopAndBottom obstacle on a fresh page followed by an inline table:
    //    must stay inside col_bottom on page 0 and not spin blank pages.
    let full_obs_body = format!(
        r#"<w:p><w:r>{}</w:r></w:p>
            <w:tbl>
                <w:tblPr><w:tblW w:w="9000" w:type="dxa"/></w:tblPr>
                <w:tblGrid><w:gridCol w:w="9000"/></w:tblGrid>
                <w:tr><w:tc><w:p><w:r><w:t>InBounds</w:t></w:r></w:p></w:tc></w:tr>
            </w:tbl>"#,
        anchor_block(
            r#"<wp:wrapTopAndBottom distT="0" distB="0"/>"#,
            5_080_000,
            9_000_000
        )
    );
    let full_obs_layout = layout_wml(&full_obs_body, "", "");
    assert_eq!(full_obs_layout.pages.len(), 2);
    let full_tbl = collect_tables(&full_obs_layout)[0];
    let col_bottom_tbl = full_obs_layout.pages[full_tbl.0].content_rect.y1;
    assert_eq!(full_tbl.0, 1);
    assert!(
        full_tbl.1.rect.y0 < col_bottom_tbl,
        "table ({}) must land in-bounds on page 2 (col_bottom={col_bottom_tbl})",
        full_tbl.1.rect.y0
    );

    // 3) Unsplittable (cantSplit) row near bottom of page 1 with a footer wrapTight obstacle:
    //    moves cleanly to page 2 top margin (2 pages total).
    let mut spacer_paras = String::new();
    for i in 1..=43 {
        spacer_paras.push_str(&format!("<w:p><w:r><w:t>Spacer {i}</w:t></w:r></w:p>"));
    }
    let cant_split_doc = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><w:body>
                {spacer_paras}
                <w:tbl>
                    <w:tblPr><w:tblW w:w="9000" w:type="dxa"/></w:tblPr>
                    <w:tblGrid><w:gridCol w:w="9000"/></w:tblGrid>
                    <w:tr><w:trPr><w:cantSplit/><w:trHeight w:val="2880" w:hRule="atLeast"/></w:trPr><w:tc><w:p><w:r><w:t>KeepTogetherRow</w:t></w:r></w:p></w:tc></w:tr>
                </w:tbl>
                <w:sectPr><w:footerReference w:type="default" r:id="rIdF1"/><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440" w:footer="720"/></w:sectPr>
            </w:body></w:document>"#
    );
    let cant_pkg = build_test_pkg_extra(
        &cant_split_doc,
        &styles,
        &settings,
        None,
        None,
        std::slice::from_ref(&footer_part),
    );
    let cant_layout = layout_document_full(
        &cant_pkg,
        &bundled_measurer(),
        None,
        &LayoutOptions::default(),
    )
    .expect("cantSplit layout");
    assert_eq!(
        cant_layout.pages.len(),
        2,
        "cantSplit row near bottom should move cleanly to page 2"
    );
    let cant_tables = collect_tables(&cant_layout);
    assert_eq!(cant_tables.len(), 1);
    assert_eq!(cant_tables[0].0, 1);
    assert!(cant_tables[0].1.rect.y0 < 100.0);
}

#[test]
fn compat_table_rules_borders_spacing_autofit_and_obstacles() {
    // 1) useSingleBorderforContiguousCells: trailing cell's border (or none) overrides leading cell.
    let border_body = r#"
            <w:tbl>
                <w:tblPr><w:tblW w:w="6000" w:type="dxa"/></w:tblPr>
                <w:tblGrid><w:gridCol w:w="3000"/><w:gridCol w:w="3000"/></w:tblGrid>
                <w:tr>
                    <w:tc>
                        <w:tcPr><w:tcW w:w="3000" w:type="dxa"/><w:tcBorders><w:right w:val="single" w:sz="48" w:color="FF0000"/></w:tcBorders></w:tcPr>
                        <w:p><w:r><w:t>Left</w:t></w:r></w:p>
                    </w:tc>
                    <w:tc>
                        <w:tcPr><w:tcW w:w="3000" w:type="dxa"/><w:tcBorders><w:left w:val="single" w:sz="4" w:color="0000FF"/></w:tcBorders></w:tcPr>
                        <w:p><w:r><w:t>Right</w:t></w:r></w:p>
                    </w:tc>
                </w:tr>
            </w:tbl>
        "#;
    let l_bdr_def = layout_wml(border_body, "", "");
    let t_bdr_def = collect_tables(&l_bdr_def)[0].1;
    let mid_def = t_bdr_def.borders.first().expect("def middle border");
    assert_eq!(mid_def.color, crate::RgbColor::new(0xFF, 0x00, 0x00));

    let l_bdr_single = layout_wml(
        border_body,
        "",
        "<w:compat><w:useSingleBorderforContiguousCells/></w:compat>",
    );
    let t_bdr_single = collect_tables(&l_bdr_single)[0].1;
    let mid_single = t_bdr_single.borders.first().expect("single middle border");
    assert_eq!(mid_single.color, crate::RgbColor::new(0x00, 0x00, 0xFF));

    // 2) allowSpaceOfSameStyleInTable: keeps spaceBefore/spaceAfter between same-style contextualSpacing cell paragraphs.
    let ctx_styles = r#"
            <w:style w:type="paragraph" w:styleId="CtxCell">
                <w:pPr><w:spacing w:before="200" w:after="200"/><w:contextualSpacing/></w:pPr>
            </w:style>
        "#;
    let ctx_body = r#"
            <w:tbl>
                <w:tblPr><w:tblW w:w="6000" w:type="dxa"/></w:tblPr>
                <w:tblGrid><w:gridCol w:w="6000"/></w:tblGrid>
                <w:tr><w:tc>
                    <w:p><w:pPr><w:pStyle w:val="CtxCell"/></w:pPr><w:r><w:t>P1</w:t></w:r></w:p>
                    <w:p><w:pPr><w:pStyle w:val="CtxCell"/></w:pPr><w:r><w:t>P2</w:t></w:r></w:p>
                </w:tc></w:tr>
            </w:tbl>
        "#;
    let l_ctx_def = layout_wml(ctx_body, ctx_styles, "");
    let l_ctx_allow = layout_wml(
        ctx_body,
        ctx_styles,
        "<w:compat><w:allowSpaceOfSameStyleInTable/></w:compat>",
    );
    let t_ctx_def = collect_tables(&l_ctx_def)[0].1;
    let t_ctx_allow = collect_tables(&l_ctx_allow)[0].1;
    assert!(t_ctx_allow.rect.height() > t_ctx_def.rect.height() + 5.0);

    // 3) autofitToFirstFixedWidthCell vs doNotAutofitConstrainedTables:
    let autofit_body = r#"
            <w:tbl>
                <w:tblPr><w:tblW w:w="6000" w:type="dxa"/></w:tblPr>
                <w:tblGrid><w:gridCol w:w="1440"/><w:gridCol w:w="1440"/></w:tblGrid>
                <w:tr>
                    <w:tc><w:tcPr><w:tcW w:w="1440" w:type="dxa"/></w:tcPr><w:p><w:r><w:t>A</w:t></w:r></w:p></w:tc>
                    <w:tc><w:tcPr><w:tcW w:w="1440" w:type="dxa"/></w:tcPr><w:p><w:r><w:t>B</w:t></w:r></w:p></w:tc>
                </w:tr>
                <w:tr>
                    <w:tc><w:tcPr><w:tcW w:w="4000" w:type="dxa"/></w:tcPr><w:p><w:r><w:t>Wider second row</w:t></w:r></w:p></w:tc>
                    <w:tc><w:tcPr><w:tcW w:w="4000" w:type="dxa"/></w:tcPr><w:p><w:r><w:t>Wider second col</w:t></w:r></w:p></w:tc>
                </w:tr>
            </w:tbl>
        "#;
    let l_af_first = layout_wml(
        autofit_body,
        "",
        "<w:compat><w:autofitToFirstFixedWidthCell/></w:compat>",
    );
    let t_af_first = collect_tables(&l_af_first)[0].1;
    assert!((t_af_first.rect.width() - 300.0).abs() < 1.0);

    let l_no_af = layout_wml(
        autofit_body,
        "",
        "<w:compat><w:doNotAutofitConstrainedTables/></w:compat>",
    );
    let t_no_af = collect_tables(&l_no_af)[0].1;
    assert!(t_no_af.rect.width() >= 399.0);

    // 4) doNotAutofitConstrainedTables + layoutRawTableWidth + layoutTableRowsApart with wrapSquare obstacle.
    let wp_ns = rocx_store::WP_NS;
    let a_ns = rocx_store::DRAWINGML_NS;
    let wrap_obs = format!(
        r#"<w:p>
                <w:pPr><w:spacing w:after="720"/></w:pPr>
                <w:r><w:drawing>
                    <wp:anchor xmlns:wp="{wp_ns}" allowOverlap="1" behindDoc="0" distT="0" distB="0" distL="0" distR="0" relativeHeight="0" simplePos="0">
                        <wp:simplePos x="0" y="0"/>
                        <wp:positionH relativeFrom="column"><wp:posOffset>0</wp:posOffset></wp:positionH>
                        <wp:positionV relativeFrom="paragraph"><wp:posOffset>457200</wp:posOffset></wp:positionV>
                        <wp:extent cx="1828800" cy="914400"/>
                        <wp:effectExtent l="0" t="0" r="0" b="0"/>
                        <wp:wrapSquare wrapText="bothSides" distT="0" distB="0" distL="0" distR="0"/>
                        <wp:docPr id="1" name="Obs"/>
                        <a:graphic xmlns:a="{a_ns}"><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/picture"/></a:graphic>
                    </wp:anchor>
                </w:drawing></w:r>
                <w:r><w:t>Lead para</w:t></w:r>
            </w:p>
            <w:tbl>
                <w:tblPr><w:tblW w:w="3600" w:type="dxa"/></w:tblPr>
                <w:tblGrid><w:gridCol w:w="3600"/></w:tblGrid>
                <w:tr><w:trPr><w:trHeight w:val="600" w:hRule="exact"/></w:trPr><w:tc><w:p><w:r><w:t>Row 0</w:t></w:r></w:p></w:tc></w:tr>
                <w:tr><w:trPr><w:trHeight w:val="600" w:hRule="exact"/></w:trPr><w:tc><w:p><w:r><w:t>Row 1</w:t></w:r></w:p></w:tc></w:tr>
            </w:tbl>"#
    );
    let l_raw = layout_wml(
        &wrap_obs,
        "",
        "<w:compat><w:layoutRawTableWidth/></w:compat>",
    );
    let l_def_obs = layout_wml(&wrap_obs, "", "");
    let t_raw = collect_tables(&l_raw)[0].1;
    let t_def_obs = collect_tables(&l_def_obs)[0].1;
    assert!(t_raw.rect.y0 < t_def_obs.rect.y0 - 10.0);

    let l_no_squeeze = layout_wml(
        &wrap_obs,
        "",
        "<w:compat><w:doNotAutofitConstrainedTables/><w:layoutRawTableWidth/></w:compat>",
    );
    let t_no_squeeze = collect_tables(&l_no_squeeze)[0].1;
    // doNotAutofitConstrainedTables refuses to squeeze beside obstacle and clears below it.
    assert!((t_no_squeeze.rect.x0 - 72.0).abs() < 1.0);
    assert!(t_no_squeeze.rect.y0 >= 180.0);

    // layoutTableRowsApart: row 0 fits above a mid-column obstacle while row 1 clears below it as a separate fragment.
    let apart_obs = format!(
        r#"<w:p>
                <w:r><w:drawing>
                    <wp:anchor xmlns:wp="{wp_ns}" allowOverlap="1" behindDoc="0" distT="0" distB="0" distL="0" distR="0" relativeHeight="0" simplePos="0">
                        <wp:simplePos x="0" y="0"/>
                        <wp:positionH relativeFrom="column"><wp:posOffset>0</wp:posOffset></wp:positionH>
                        <wp:positionV relativeFrom="paragraph"><wp:posOffset>508000</wp:posOffset></wp:positionV>
                        <wp:extent cx="5000000" cy="600000"/>
                        <wp:effectExtent l="0" t="0" r="0" b="0"/>
                        <wp:wrapSquare wrapText="bothSides" distT="0" distB="0" distL="0" distR="0"/>
                        <wp:docPr id="2" name="MidObs"/>
                        <a:graphic xmlns:a="{a_ns}"><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/picture"/></a:graphic>
                    </wp:anchor>
                </w:drawing></w:r>
                <w:r><w:t>Lead</w:t></w:r>
            </w:p>
            <w:tbl>
                <w:tblPr><w:tblW w:w="3600" w:type="dxa"/></w:tblPr>
                <w:tblGrid><w:gridCol w:w="3600"/></w:tblGrid>
                <w:tr><w:trPr><w:trHeight w:val="400" w:hRule="exact"/></w:trPr><w:tc><w:p><w:r><w:t>Row 0 above</w:t></w:r></w:p></w:tc></w:tr>
                <w:tr><w:trPr><w:trHeight w:val="400" w:hRule="exact"/></w:trPr><w:tc><w:p><w:r><w:t>Row 1 below</w:t></w:r></w:p></w:tc></w:tr>
            </w:tbl>"#
    );
    let l_apart = layout_wml(
        &apart_obs,
        "",
        "<w:compat><w:layoutTableRowsApart/></w:compat>",
    );
    let apart_tbls = collect_tables(&l_apart);
    assert_eq!(
        apart_tbls.len(),
        2,
        "layoutTableRowsApart splits rows around mid-table obstacle on same page"
    );
    assert_eq!(apart_tbls[0].0, 0);
    assert_eq!(apart_tbls[1].0, 0);
    assert!(apart_tbls[1].1.rect.y0 > apart_tbls[0].1.rect.y1 + 20.0);
}
