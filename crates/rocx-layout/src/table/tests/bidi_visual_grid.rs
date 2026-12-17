use super::*;

#[test]
fn bidi_visual_grid_span_hit_test_selection_and_border_margin_swapping() {
    let body = r#"
            <w:tbl>
                <w:tblPr>
                    <w:bidiVisual/>
                    <w:tblW w:w="6000" w:type="dxa"/>
                    <w:tblLayout w:type="fixed"/>
                </w:tblPr>
                <w:tblGrid><w:gridCol w:w="2000"/><w:gridCol w:w="2000"/><w:gridCol w:w="2000"/></w:tblGrid>
                <w:tr>
                    <w:tc>
                        <w:tcPr>
                            <w:gridSpan w:val="2"/>
                            <w:tcBorders>
                                <w:left w:val="single" w:sz="16" w:color="FF0000"/>
                            </w:tcBorders>
                            <w:tcMar>
                                <w:left w:w="400" w:type="dxa"/>
                                <w:right w:w="40" w:type="dxa"/>
                            </w:tcMar>
                        </w:tcPr>
                        <w:p><w:r><w:t>SpanRight</w:t></w:r></w:p>
                    </w:tc>
                    <w:tc>
                        <w:tcPr>
                            <w:tcBorders>
                                <w:end w:val="single" w:sz="12" w:color="0000FF"/>
                            </w:tcBorders>
                        </w:tcPr>
                        <w:p><w:r><w:t>LeftCol</w:t></w:r></w:p>
                    </w:tc>
                </w:tr>
            </w:tbl>"#;
    let layout = layout_wml(body, "", "");
    let t = collect_tables(&layout)[0].1;
    let c0 = &t.rows[0].cells[0];
    let c1 = &t.rows[0].cells[1];
    assert_eq!(c0.grid_span, 2);
    assert!(c0.rect.x0 > c1.rect.x0 && (c0.rect.x0 - c1.rect.x1).abs() < 0.2);

    // `left` (leading edge) is drawn at visual RIGHT of cell 0 (`c0.rect.x1`);
    // `end` (trailing edge) is drawn at visual LEFT of cell 1 (`c1.rect.x0`).
    let red_b = t
        .borders
        .iter()
        .find(|b| b.color == crate::theme::RgbColor::new(0xFF, 0x00, 0x00))
        .expect("red leading border");
    assert!((((red_b.rect.x0 + red_b.rect.x1) * 0.5) - c0.rect.x1).abs() < 0.5);
    let blue_b = t
        .borders
        .iter()
        .find(|b| b.color == crate::theme::RgbColor::new(0x00, 0x00, 0xFF))
        .expect("blue trailing border");
    assert!((((blue_b.rect.x0 + blue_b.rect.x1) * 0.5) - c1.rect.x0).abs() < 0.5);

    // In bidiVisual, `tcMar/left` (20pt) pads the visual RIGHT edge and `tcMar/right` (2pt) pads visual LEFT.
    let BlockBox::Paragraph(p0) = &c0.blocks[0] else {
        panic!("expected p0");
    };
    assert!((p0.content_rect.x0 - (c0.rect.x0 + 2.0)).abs() < 0.5);
    assert!((p0.content_rect.x1 - (c0.rect.x1 - 20.0)).abs() < 0.5);

    // Hit-testing lands inside the logical cell matching visual coordinates, and selection order stays logical.
    let hit_right = crate::query::hit_test(
        &layout,
        0,
        kurbo::Point::new(c0.rect.x0 + 10.0, c0.rect.y0 + 6.0),
        crate::query::HitTestScope::Body,
    )
    .expect("hit span cell");
    assert_eq!(hit_right.position.paragraph_id, p0.paragraph_id);

    let BlockBox::Paragraph(p1) = &c1.blocks[0] else {
        panic!("expected p1");
    };
    let hit_left = crate::query::hit_test(
        &layout,
        0,
        kurbo::Point::new(c1.rect.x0 + 10.0, c1.rect.y0 + 6.0),
        crate::query::HitTestScope::Body,
    )
    .expect("hit left cell");
    assert_eq!(hit_left.position.paragraph_id, p1.paragraph_id);

    let sel = crate::query::selection_rects(
        &layout,
        &crate::query::CaretPosition {
            part_id: p0.part_id.clone(),
            paragraph_id: p0.paragraph_id,
            utf16_offset: 0,
        },
        &crate::query::CaretPosition {
            part_id: p1.part_id.clone(),
            paragraph_id: p1.paragraph_id,
            utf16_offset: 4,
        },
    );
    assert!(sel.len() >= 2);
}

#[test]
fn diagonal_cell_borders_resolve_across_direct_conditional_and_vmerge() {
    let styles = r#"
            <w:style w:type="table" w:styleId="DiagTbl">
                <w:name w:val="DiagTbl"/>
                <w:tblStylePr w:type="firstRow">
                    <w:tcPr>
                        <w:tcBorders>
                            <w:tl2br w:val="dashed" w:sz="8" w:color="112233"/>
                            <w:tr2bl w:val="dotted" w:sz="6" w:color="445566"/>
                        </w:tcBorders>
                    </w:tcPr>
                </w:tblStylePr>
            </w:style>"#;
    let body = r#"
            <w:tbl>
                <w:tblPr>
                    <w:tblStyle w:val="DiagTbl"/>
                    <w:tblLook w:val="0020" w:firstRow="1"/>
                    <w:tblW w:w="6000" w:type="dxa"/>
                    <w:tblLayout w:type="fixed"/>
                </w:tblPr>
                <w:tblGrid><w:gridCol w:w="3000"/><w:gridCol w:w="3000"/></w:tblGrid>
                <w:tr>
                    <w:tc>
                        <w:tcPr>
                            <w:tcBorders>
                                <w:tr2bl w:val="nil"/>
                            </w:tcBorders>
                        </w:tcPr>
                        <w:p><w:r><w:t>Cond</w:t></w:r></w:p>
                    </w:tc>
                    <w:tc>
                        <w:tcPr>
                            <w:vMerge w:val="restart"/>
                            <w:tcBorders>
                                <w:tl2br w:val="double" w:sz="12" w:color="AA0000"/>
                                <w:tr2bl w:val="single" w:sz="8" w:color="00AA00"/>
                            </w:tcBorders>
                        </w:tcPr>
                        <w:p><w:r><w:t>MergedDiag</w:t></w:r></w:p>
                    </w:tc>
                </w:tr>
                <w:tr>
                    <w:tc><w:p><w:r><w:t>Row1</w:t></w:r></w:p></w:tc>
                    <w:tc><w:tcPr><w:vMerge/></w:tcPr><w:p/></w:tc>
                </w:tr>
            </w:tbl>"#;
    let layout = layout_wml(body, styles, "");
    let t = collect_tables(&layout)[0].1;
    let c00_rect = t.rows[0].cells[0].rect;
    let c01_rect = t.rows[0].cells[1].rect;

    // Cell (0,0) gets conditional tl2br (dashed), while tr2bl was suppressed by `nil`.
    let c00_tl2br = t
        .borders
        .iter()
        .find(|b| {
            b.edge == crate::model::BorderEdgeKind::TableCellTl2Br
                && (b.rect.x0 - c00_rect.x0).abs() < 0.2
        })
        .expect("conditional tl2br");
    assert_eq!(c00_tl2br.style_val.as_ref(), "dashed");
    assert!(!t.borders.iter().any(|b| {
        b.edge == crate::model::BorderEdgeKind::TableCellTr2Bl
            && (b.rect.x0 - c00_rect.x0).abs() < 0.2
    }));

    // Merged cell (0,1) emits both tl2br and tr2bl spanning full merged cell rect.
    let c01_tl2br = t
        .borders
        .iter()
        .find(|b| {
            b.edge == crate::model::BorderEdgeKind::TableCellTl2Br
                && (b.rect.x0 - c01_rect.x0).abs() < 0.2
        })
        .expect("merged tl2br");
    assert_eq!(c01_tl2br.style_val.as_ref(), "double");
    assert!((c01_tl2br.rect.height() - c01_rect.height()).abs() < 0.2);
    assert!(t.borders.iter().any(|b| {
        b.edge == crate::model::BorderEdgeKind::TableCellTr2Bl
            && (b.rect.x0 - c01_rect.x0).abs() < 0.2
            && b.style_val.as_ref() == "single"
    }));
}

#[test]
fn tbl_cell_spacing_separates_cell_boxes_borders_and_row_override() {
    let body = r#"
            <w:tbl>
                <w:tblPr>
                    <w:tblW w:w="6000" w:type="dxa"/>
                    <w:tblLayout w:type="fixed"/>
                    <w:tblCellSpacing w:w="80" w:type="dxa"/>
                    <w:tblBorders>
                        <w:top w:val="single" w:sz="8" w:color="111111"/>
                        <w:left w:val="single" w:sz="8" w:color="111111"/>
                        <w:bottom w:val="single" w:sz="8" w:color="111111"/>
                        <w:right w:val="single" w:sz="8" w:color="111111"/>
                        <w:insideH w:val="single" w:sz="4" w:color="888888"/>
                        <w:insideV w:val="single" w:sz="4" w:color="888888"/>
                    </w:tblBorders>
                </w:tblPr>
                <w:tblGrid><w:gridCol w:w="3000"/><w:gridCol w:w="3000"/></w:tblGrid>
                <w:tr>
                    <w:tc><w:tcPr><w:shd w:val="clear" w:fill="EEEEEE"/></w:tcPr><w:p><w:r><w:t>A</w:t></w:r></w:p></w:tc>
                    <w:tc><w:p><w:r><w:t>B</w:t></w:r></w:p></w:tc>
                </w:tr>
                <w:tr>
                    <w:tc><w:p><w:r><w:t>C</w:t></w:r></w:p></w:tc>
                    <w:tc><w:p><w:r><w:t>D</w:t></w:r></w:p></w:tc>
                </w:tr>
                <w:tr>
                    <w:trPr><w:tblCellSpacing w:w="0" w:type="nil"/></w:trPr>
                    <w:tc><w:p><w:r><w:t>E</w:t></w:r></w:p></w:tc>
                    <w:tc><w:p><w:r><w:t>F</w:t></w:r></w:p></w:tc>
                </w:tr>
            </w:tbl>"#;
    let layout = layout_wml(body, "", "");
    let t = collect_tables(&layout)[0].1;
    // 80 dxa = 4pt per side => 4pt outer inset, 8pt gap between adjacent cells.
    let r0c0 = t.rows[0].cells[0].rect;
    let r0c1 = t.rows[0].cells[1].rect;
    let r1c0 = t.rows[1].cells[0].rect;
    assert!((r0c0.x0 - (t.rect.x0 + 4.0)).abs() < 0.2);
    assert!((r0c1.x0 - r0c0.x1 - 8.0).abs() < 0.2);
    assert!((r1c0.y0 - r0c0.y1 - 8.0).abs() < 0.2);

    // Shading matches inset separated cell rect.
    assert!((t.shadings[0].rect.x0 - r0c0.x0).abs() < 0.2);
    assert!((t.shadings[0].rect.width() - r0c0.width()).abs() < 0.2);

    // Outer table perimeter border sits on t.rect.
    assert!(t.borders.iter().any(|b| {
        b.color == crate::theme::RgbColor::new(0x11, 0x11, 0x11)
            && (b.rect.x0 - t.rect.x0).abs() < 0.5
            && (b.rect.x1 - t.rect.x1).abs() < 0.5
    }));

    // Row 2 overrides tblCellSpacing to nil (0pt).
    let r2c0 = t.rows[2].cells[0].rect;
    let r2c1 = t.rows[2].cells[1].rect;
    assert!((r2c0.x0 - t.rect.x0).abs() < 0.2);
    assert!((r2c1.x0 - r2c0.x1).abs() < 0.2);
}

#[test]
fn tc_fit_text_scales_long_content_into_narrow_cell_width() {
    let body = r#"
            <w:tbl>
                <w:tblPr>
                    <w:tblW w:w="2400" w:type="dxa"/>
                    <w:tblLayout w:type="fixed"/>
                </w:tblPr>
                <w:tblGrid><w:gridCol w:w="1200"/><w:gridCol w:w="1200"/></w:tblGrid>
                <w:tr>
                    <w:tc>
                        <w:tcPr>
                            <w:tcFitText/>
                            <w:tcMar><w:left w:w="100" w:type="dxa"/><w:right w:w="100" w:type="dxa"/></w:tcMar>
                        </w:tcPr>
                        <w:p><w:r><w:t>SupercalifragilisticexpialidociousLongLabel</w:t></w:r></w:p>
                    </w:tc>
                    <w:tc>
                        <w:tcPr>
                            <w:tcFitText w:val="0"/>
                            <w:tcMar><w:left w:w="100" w:type="dxa"/><w:right w:w="100" w:type="dxa"/></w:tcMar>
                        </w:tcPr>
                        <w:p><w:r><w:t>SupercalifragilisticexpialidociousLongLabel</w:t></w:r></w:p>
                    </w:tc>
                </w:tr>
            </w:tbl>"#;
    let layout = layout_wml(body, "", "");
    let t = collect_tables(&layout)[0].1;
    let BlockBox::Paragraph(p_fit) = &t.rows[0].cells[0].blocks[0] else {
        panic!("p_fit");
    };
    let BlockBox::Paragraph(p_wrap) = &t.rows[0].cells[1].blocks[0] else {
        panic!("p_wrap");
    };
    // Cell width = 60pt, left+right margins = 10pt => inner_w = 50pt.
    assert_eq!(
        p_fit.lines.len(),
        1,
        "tcFitText keeps text on a single line"
    );
    assert!(p_fit.lines[0].rect.width() <= 50.2);
    let run_w: f64 = p_fit.lines[0].runs.iter().map(|r| r.width_pt).sum();
    assert!(
        run_w <= 50.2,
        "fitted run width {run_w} must fit in 50pt inner_w"
    );
    assert!(p_wrap.lines.len() > 1, "tcFitText w:val=0 wraps normally");
}

#[test]
fn hide_mark_collapses_empty_end_of_cell_mark_height() {
    let body = r#"
            <w:tbl>
                <w:tblPr>
                    <w:tblW w:w="4000" w:type="dxa"/>
                    <w:tblLayout w:type="fixed"/>
                    <w:tblCellMar><w:top w:w="0" w:type="dxa"/><w:bottom w:w="0" w:type="dxa"/></w:tblCellMar>
                </w:tblPr>
                <w:tblGrid><w:gridCol w:w="2000"/><w:gridCol w:w="2000"/></w:tblGrid>
                <w:tr>
                    <w:tc><w:tcPr><w:hideMark/></w:tcPr><w:p><w:pPr><w:rPr><w:sz w:val="48"/></w:rPr></w:pPr></w:p></w:tc>
                    <w:tc><w:tcPr><w:hideMark/></w:tcPr><w:p><w:pPr><w:rPr><w:sz w:val="48"/></w:rPr></w:pPr></w:p></w:tc>
                </w:tr>
                <w:tr>
                    <w:tc><w:tcPr><w:hideMark/></w:tcPr><w:p><w:pPr><w:rPr><w:sz w:val="48"/></w:rPr></w:pPr></w:p></w:tc>
                    <w:tc><w:p><w:r><w:rPr><w:sz w:val="16"/></w:rPr><w:t>Small</w:t></w:r></w:p></w:tc>
                </w:tr>
                <w:tr>
                    <w:tc><w:p><w:pPr><w:rPr><w:sz w:val="48"/></w:rPr></w:pPr></w:p></w:tc>
                    <w:tc><w:p><w:r><w:rPr><w:sz w:val="16"/></w:rPr><w:t>Small</w:t></w:r></w:p></w:tc>
                </w:tr>
            </w:tbl>"#;
    let layout = layout_wml(body, "", "");
    let t = collect_tables(&layout)[0].1;
    // Row 0: all cells empty with hideMark and 0 margins => collapses completely.
    assert!(
        t.rows[0].rect.height() < 0.5,
        "got row0 h={}",
        t.rows[0].rect.height()
    );
    // Row 1: 24pt empty cell has hideMark, so 8pt text cell determines row height.
    // Row 2: 24pt empty cell has NO hideMark, so row 2 is taller than row 1.
    assert!(
        t.rows[2].rect.height() > t.rows[1].rect.height() + 8.0,
        "row1={} vs row2={}",
        t.rows[1].rect.height(),
        t.rows[2].rect.height()
    );
}

#[test]
fn row_w_before_and_w_after_offset_row_bounds_horizontally() {
    let body = r#"
            <w:tbl>
                <w:tblPr>
                    <w:tblW w:w="6000" w:type="dxa"/>
                    <w:tblLayout w:type="fixed"/>
                </w:tblPr>
                <w:tblGrid><w:gridCol w:w="3000"/><w:gridCol w:w="3000"/></w:tblGrid>
                <w:tr>
                    <w:tc><w:p><w:r><w:t>Full0</w:t></w:r></w:p></w:tc>
                    <w:tc><w:p><w:r><w:t>Full1</w:t></w:r></w:p></w:tc>
                </w:tr>
                <w:tr>
                    <w:trPr>
                        <w:wBefore w:w="720" w:type="dxa"/>
                        <w:wAfter w:w="360" w:type="dxa"/>
                    </w:trPr>
                    <w:tc><w:tcPr><w:tcBorders><w:left w:val="single" w:sz="4" w:color="AA0000"/></w:tcBorders></w:tcPr><w:p><w:r><w:t>Shift0</w:t></w:r></w:p></w:tc>
                    <w:tc><w:p><w:r><w:t>Shift1</w:t></w:r></w:p></w:tc>
                </w:tr>
            </w:tbl>"#;
    let layout = layout_wml(body, "", "");
    let t = collect_tables(&layout)[0].1;
    // 720 dxa = 36pt, 360 dxa = 18pt.
    assert!((t.rows[0].rect.x0 - t.rect.x0).abs() < 0.2);
    assert!((t.rows[1].rect.x0 - (t.rect.x0 + 36.0)).abs() < 0.2);
    assert!((t.rows[1].rect.x1 - (t.rect.x1 - 18.0)).abs() < 0.2);
    assert!((t.rows[1].cells[0].rect.x0 - (t.rect.x0 + 36.0)).abs() < 0.2);
    assert!((t.rows[1].cells[1].rect.x1 - (t.rect.x1 - 18.0)).abs() < 0.2);
    let red_b = t
        .borders
        .iter()
        .find(|b| b.color == crate::theme::RgbColor::new(0xAA, 0x00, 0x00))
        .expect("shifted row border");
    assert!((((red_b.rect.x0 + red_b.rect.x1) * 0.5) - (t.rect.x0 + 36.0)).abs() < 0.5);
}

#[test]
fn paragraph_cnf_style_applies_conditional_tbl_style_pr_formatting() {
    let styles = r#"
            <w:style w:type="table" w:styleId="CnfParaTbl">
                <w:name w:val="CnfParaTbl"/>
                <w:tblStylePr w:type="firstRow">
                    <w:pPr><w:jc w:val="center"/></w:pPr>
                    <w:rPr><w:b/><w:color w:val="AA1122"/></w:rPr>
                </w:tblStylePr>
                <w:tblStylePr w:type="lastCol">
                    <w:pPr><w:jc w:val="right"/></w:pPr>
                    <w:rPr><w:i/><w:color w:val="1122AA"/></w:rPr>
                </w:tblStylePr>
            </w:style>"#;
    let body = r#"
            <w:tbl>
                <w:tblPr>
                    <w:tblStyle w:val="CnfParaTbl"/>
                    <w:tblLook w:val="0000" w:noHBand="1" w:noVBand="1"/>
                    <w:tblW w:w="6000" w:type="dxa"/>
                </w:tblPr>
                <w:tblGrid><w:gridCol w:w="6000"/></w:tblGrid>
                <w:tr>
                    <w:tc>
                        <w:p>
                            <w:pPr><w:cnfStyle w:firstRow="1"/></w:pPr>
                            <w:r><w:t>HeaderP</w:t></w:r>
                        </w:p>
                        <w:p>
                            <w:pPr><w:cnfStyle w:val="000100000000"/></w:pPr>
                            <w:r><w:t>LastColP</w:t></w:r>
                        </w:p>
                    </w:tc>
                </w:tr>
            </w:tbl>"#;
    let layout = layout_wml(body, styles, "");
    let t = collect_tables(&layout)[0].1;
    let BlockBox::Paragraph(p0) = &t.rows[0].cells[0].blocks[0] else {
        panic!("p0");
    };
    let BlockBox::Paragraph(p1) = &t.rows[0].cells[0].blocks[1] else {
        panic!("p1");
    };
    let r0 = &p0.lines[0].runs[0];
    let r1 = &p1.lines[0].runs[0];
    assert_eq!(r0.color, crate::theme::RgbColor::new(0xAA, 0x11, 0x22));
    assert_eq!(r1.color, crate::theme::RgbColor::new(0x11, 0x22, 0xAA));
    // Centered p0 sits away from left margin, right-aligned p1 ends near right edge.
    assert!(r0.x_pt > p0.content_rect.x0 + 50.0);
    assert!((r1.x_pt + r1.width_pt - p1.content_rect.x1).abs() < 2.0);
}

#[test]
fn tbl_caption_and_description_forwarded_to_table_box() {
    let body = r#"
            <w:tbl>
                <w:tblPr>
                    <w:tblW w:w="4000" w:type="dxa"/>
                    <w:tblCaption w:val="Quarterly Revenue"/>
                    <w:tblDescription w:val="Breakdown by product line and region"/>
                </w:tblPr>
                <w:tblGrid><w:gridCol w:w="4000"/></w:tblGrid>
                <w:tr><w:tc><w:p><w:r><w:t>Cell</w:t></w:r></w:p></w:tc></w:tr>
            </w:tbl>"#;
    let layout = layout_wml(body, "", "");
    let t = collect_tables(&layout)[0].1;
    assert_eq!(t.caption.as_deref(), Some("Quarterly Revenue"));
    assert_eq!(
        t.description.as_deref(),
        Some("Breakdown by product line and region")
    );
}

#[test]
fn mixed_grid_before_w_before_and_page_split_preserve_conflict_resolution_and_top_border() {
    let split_body = r#"
            <w:tbl>
                <w:tblPr>
                    <w:tblW w:w="6000" w:type="dxa"/>
                    <w:tblLayout w:type="fixed"/>
                    <w:tblBorders>
                        <w:top w:val="single" w:sz="16" w:color="00AA00"/>
                        <w:bottom w:val="single" w:sz="16" w:color="00AA00"/>
                        <w:insideH w:val="single" w:sz="4" w:color="888888"/>
                        <w:insideV w:val="single" w:sz="4" w:color="888888"/>
                    </w:tblBorders>
                </w:tblPr>
                <w:tblGrid><w:gridCol w:w="3000"/><w:gridCol w:w="3000"/></w:tblGrid>
                <w:tr>
                    <w:trPr><w:wBefore w:w="720" w:type="dxa"/><w:trHeight w:val="4500" w:hRule="exact"/></w:trPr>
                    <w:tc><w:p><w:r><w:t>R0C0</w:t></w:r></w:p></w:tc>
                    <w:tc><w:p><w:r><w:t>R0C1</w:t></w:r></w:p></w:tc>
                </w:tr>
                <w:tr>
                    <w:trPr><w:trHeight w:val="4500" w:hRule="exact"/></w:trPr>
                    <w:tc><w:p><w:r><w:t>R1C0</w:t></w:r></w:p></w:tc>
                    <w:tc><w:p><w:r><w:t>R1C1</w:t></w:r></w:p></w:tc>
                </w:tr>
                <w:tr>
                    <w:trPr><w:trHeight w:val="4500" w:hRule="exact"/></w:trPr>
                    <w:tc>
                        <w:tcPr>
                            <w:tcBorders>
                                <w:right w:val="single" w:sz="4" w:color="FF0000"/>
                                <w:bottom w:val="single" w:sz="4" w:color="FF0000"/>
                            </w:tcBorders>
                        </w:tcPr>
                        <w:p><w:r><w:t>R2C0</w:t></w:r></w:p>
                    </w:tc>
                    <w:tc>
                        <w:tcPr>
                            <w:tcBorders>
                                <w:left w:val="single" w:sz="24" w:color="0000FF"/>
                            </w:tcBorders>
                        </w:tcPr>
                        <w:p><w:r><w:t>R2C1</w:t></w:r></w:p>
                    </w:tc>
                </w:tr>
                <w:tr>
                    <w:trPr><w:trHeight w:val="4500" w:hRule="exact"/></w:trPr>
                    <w:tc>
                        <w:tcPr>
                            <w:tcBorders>
                                <w:top w:val="single" w:sz="24" w:color="0000FF"/>
                            </w:tcBorders>
                        </w:tcPr>
                        <w:p><w:r><w:t>R3C0</w:t></w:r></w:p>
                    </w:tc>
                    <w:tc><w:p><w:r><w:t>R3C1</w:t></w:r></w:p></w:tc>
                </w:tr>
            </w:tbl>"#;
    let layout = layout_wml(split_body, "", "");
    let tables = collect_tables(&layout);
    assert_eq!(tables.len(), 2, "expected table split across two pages");
    let t2 = tables[1].1;
    let green = crate::theme::RgbColor::new(0x00, 0xAA, 0x00);
    let gray = crate::theme::RgbColor::new(0x88, 0x88, 0x88);
    let red = crate::theme::RgbColor::new(0xFF, 0x00, 0x00);
    let blue = crate::theme::RgbColor::new(0x00, 0x00, 0xFF);

    // Fragment 2 top boundary must use table outer top border, not insideH.
    let top_edges: Vec<_> = t2
        .borders
        .iter()
        .filter(|b| {
            let yc = (b.rect.y0 + b.rect.y1) * 0.5;
            b.rect.width() > b.rect.height() && (yc - t2.rect.y0).abs() < 0.2
        })
        .collect();
    assert!(!top_edges.is_empty());
    assert!(top_edges.iter().all(|b| b.color == green));
    assert!(!top_edges.iter().any(|b| b.color == gray));

    // Shared horizontal & vertical cell borders resolve conflicts without duplicate losing edges.
    let seam_y = t2.rows[0].rect.y1;
    let seam_x = t2.rows[0].cells[0].rect.x1;
    let col0_x1 = t2.rows[0].cells[0].rect.x1;
    let horiz_at_seam: Vec<_> = t2
        .borders
        .iter()
        .filter(|b| {
            let yc = (b.rect.y0 + b.rect.y1) * 0.5;
            b.rect.width() > b.rect.height()
                && (yc - seam_y).abs() < 0.2
                && b.rect.x0 < col0_x1 - 1.0
        })
        .collect();
    assert_eq!(horiz_at_seam.len(), 1);
    assert_eq!(horiz_at_seam[0].color, blue);

    let vert_at_r2: Vec<_> = t2
        .borders
        .iter()
        .filter(|b| {
            let xc = (b.rect.x0 + b.rect.x1) * 0.5;
            b.rect.height() > b.rect.width()
                && (xc - seam_x).abs() < 0.2
                && b.rect.y0 <= t2.rows[0].rect.y0 + 2.0
        })
        .collect();
    assert_eq!(vert_at_r2.len(), 1);
    assert_eq!(vert_at_r2[0].color, blue);
    assert!(!t2.borders.iter().any(|b| b.color == red));

    // GridBefore-only tables must also retain conflict resolution without duplicate borders.
    let grid_before_body = r#"
            <w:tbl>
                <w:tblPr>
                    <w:tblW w:w="6000" w:type="dxa"/>
                    <w:tblLayout w:type="fixed"/>
                </w:tblPr>
                <w:tblGrid><w:gridCol w:w="3000"/><w:gridCol w:w="3000"/></w:tblGrid>
                <w:tr>
                    <w:trPr><w:gridBefore w:val="1"/></w:trPr>
                    <w:tc>
                        <w:tcPr><w:tcBorders><w:bottom w:val="single" w:sz="4" w:color="FF0000"/></w:tcBorders></w:tcPr>
                        <w:p><w:r><w:t>Skip0</w:t></w:r></w:p>
                    </w:tc>
                </w:tr>
                <w:tr>
                    <w:tc>
                        <w:tcPr><w:tcBorders><w:right w:val="single" w:sz="4" w:color="FF0000"/></w:tcBorders></w:tcPr>
                        <w:p><w:r><w:t>Row1C0</w:t></w:r></w:p>
                    </w:tc>
                    <w:tc>
                        <w:tcPr>
                            <w:tcBorders>
                                <w:top w:val="single" w:sz="24" w:color="0000FF"/>
                                <w:left w:val="single" w:sz="24" w:color="0000FF"/>
                            </w:tcBorders>
                        </w:tcPr>
                        <w:p><w:r><w:t>Row1C1</w:t></w:r></w:p>
                    </w:tc>
                </w:tr>
            </w:tbl>"#;
    let gb_layout = layout_wml(grid_before_body, "", "");
    let gb_tbl = collect_tables(&gb_layout)[0].1;
    assert!(!gb_tbl.borders.iter().any(|b| b.color == red));
    assert_eq!(gb_tbl.borders.iter().filter(|b| b.color == blue).count(), 2);
}

#[test]
fn split_vmerge_continue_cell_aligns_top_with_siblings_under_tbl_cell_spacing() {
    let body = r#"
            <w:tbl>
                <w:tblPr>
                    <w:tblW w:w="6000" w:type="dxa"/>
                    <w:tblLayout w:type="fixed"/>
                    <w:tblCellSpacing w:w="80" w:type="dxa"/>
                    <w:tblBorders>
                        <w:top w:val="single" w:sz="8" w:color="111111"/>
                        <w:bottom w:val="single" w:sz="8" w:color="111111"/>
                        <w:insideH w:val="single" w:sz="4" w:color="777777"/>
                        <w:insideV w:val="single" w:sz="4" w:color="777777"/>
                    </w:tblBorders>
                </w:tblPr>
                <w:tblGrid><w:gridCol w:w="3000"/><w:gridCol w:w="3000"/></w:tblGrid>
                <w:tr>
                    <w:trPr><w:trHeight w:val="4500" w:hRule="exact"/></w:trPr>
                    <w:tc><w:tcPr><w:vMerge w:val="restart"/></w:tcPr><w:p><w:r><w:t>M0</w:t></w:r></w:p></w:tc>
                    <w:tc><w:p><w:r><w:t>S0</w:t></w:r></w:p></w:tc>
                </w:tr>
                <w:tr>
                    <w:trPr><w:trHeight w:val="4500" w:hRule="exact"/></w:trPr>
                    <w:tc><w:tcPr><w:vMerge/></w:tcPr><w:p/></w:tc>
                    <w:tc><w:p><w:r><w:t>S1</w:t></w:r></w:p></w:tc>
                </w:tr>
                <w:tr>
                    <w:trPr><w:trHeight w:val="4500" w:hRule="exact"/></w:trPr>
                    <w:tc><w:tcPr><w:vMerge/></w:tcPr><w:p/></w:tc>
                    <w:tc><w:p><w:r><w:t>S2</w:t></w:r></w:p></w:tc>
                </w:tr>
                <w:tr>
                    <w:trPr><w:trHeight w:val="4500" w:hRule="exact"/></w:trPr>
                    <w:tc><w:tcPr><w:vMerge/></w:tcPr><w:p/></w:tc>
                    <w:tc><w:p><w:r><w:t>S3</w:t></w:r></w:p></w:tc>
                </w:tr>
            </w:tbl>"#;
    let layout = layout_wml(body, "", "");
    let tables = collect_tables(&layout);
    assert_eq!(
        tables.len(),
        2,
        "expected vMerge table to split across two pages"
    );
    let t2 = tables[1].1;
    let cont_cell = &t2.rows[0].cells[0];
    let sibling_cell = &t2.rows[0].cells[1];
    assert!(
        (cont_cell.rect.y0 - sibling_cell.rect.y0).abs() < 0.05,
        "continued vMerge cell y0={} should align with sibling y0={}",
        cont_cell.rect.y0,
        sibling_cell.rect.y0
    );
    assert!(
        (cont_cell.rect.y0 - (t2.rect.y0 + 4.0)).abs() < 0.2,
        "expected 4pt tblCellSpacing top inset on fragment top: cell y0={} vs table y0={}",
        cont_cell.rect.y0,
        t2.rect.y0
    );
}
