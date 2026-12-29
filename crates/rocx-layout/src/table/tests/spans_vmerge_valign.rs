use super::*;

#[test]
fn spans_vmerge_valign_borders_shading_and_bidi_visual_layout() {
    let body = r#"
            <w:tbl>
                <w:tblPr>
                    <w:tblW w:w="5000" w:type="pct"/>
                    <w:tblLayout w:type="fixed"/>
                    <w:bidiVisual/>
                    <w:tblBorders>
                        <w:top w:val="single" w:sz="12" w:color="112233"/>
                        <w:bottom w:val="double" w:sz="6" w:color="445566"/>
                        <w:insideH w:val="single" w:sz="4" w:color="999999"/>
                        <w:insideV w:val="single" w:sz="4" w:color="999999"/>
                    </w:tblBorders>
                    <w:tblCellMar>
                        <w:top w:w="100" w:type="dxa"/>
                        <w:left w:w="120" w:type="dxa"/>
                    </w:tblCellMar>
                </w:tblPr>
                <w:tblGrid><w:gridCol w:w="2000"/><w:gridCol w:w="3000"/><w:gridCol w:w="3000"/></w:tblGrid>
                <w:tr>
                    <w:trPr><w:trHeight w:val="720" w:hRule="exact"/></w:trPr>
                    <w:tc><w:tcPr><w:gridSpan w:val="2"/><w:vAlign w:val="center"/><w:shd w:val="clear" w:fill="EEEEEE"/></w:tcPr><w:p><w:r><w:t>Span2</w:t></w:r></w:p></w:tc>
                    <w:tc><w:tcPr><w:vMerge w:val="restart"/><w:vAlign w:val="bottom"/><w:tcBorders><w:left w:val="nil"/></w:tcBorders></w:tcPr><w:p><w:r><w:t>TopMerge</w:t></w:r></w:p></w:tc>
                </w:tr>
                <w:tr>
                    <w:trPr><w:trHeight w:val="400" w:hRule="atLeast"/></w:trPr>
                    <w:tc><w:tcPr><w:vMerge/></w:tcPr><w:p><w:r><w:t>OrphanContinue</w:t></w:r></w:p></w:tc>
                    <w:tc><w:tcPr><w:tcW w:w="2400" w:type="dxa"/></w:tcPr><w:p><w:r><w:t>Mid</w:t></w:r></w:p></w:tc>
                    <w:tc><w:tcPr><w:vMerge/></w:tcPr><w:p><w:r><w:t/></w:r></w:p></w:tc>
                </w:tr>
            </w:tbl>"#;
    let layout = layout_wml(body, "", "");
    let tables = collect_tables(&layout);
    assert_eq!(tables.len(), 1);
    let t = tables[0].1;
    assert_eq!(t.rows.len(), 2);
    assert_eq!(t.rows[0].cells.len(), 2);
    assert_eq!(t.rows[0].cells[0].grid_span, 2);
    assert_eq!(t.rows[0].cells[1].row_span, 2);
    assert!(t.rows[0].cells[0].rect.x0 > t.rows[0].cells[1].rect.x0);
    assert!(t.rows[0].cells[0].rect.x0 < t.rows[0].cells[0].rect.x1);
    assert!(t.rows[0].cells[1].rect.x0 < t.rows[0].cells[1].rect.x1);
    assert!((t.rows[0].rect.height() - 36.0).abs() < 0.2);
    assert!(!t.borders.is_empty());
    assert!(!t.shadings.is_empty());
}

#[test]
fn bidi_visual_reverses_columns_applies_rtl_indent_and_respects_val_zero() {
    let rtl_tbl = r#"
            <w:tbl>
                <w:tblPr>
                    <w:bidiVisual/>
                    <w:tblW w:w="6000" w:type="dxa"/>
                    <w:tblInd w:w="-400" w:type="dxa"/>
                    <w:tblLayout w:type="fixed"/>
                    <w:tblBorders>
                        <w:top w:val="single" w:sz="4" w:color="000000"/>
                        <w:bottom w:val="single" w:sz="4" w:color="000000"/>
                    </w:tblBorders>
                </w:tblPr>
                <w:tblGrid><w:gridCol w:w="2000"/><w:gridCol w:w="4000"/></w:tblGrid>
                <w:tr>
                    <w:tc><w:tcPr><w:shd w:val="clear" w:fill="DDDDDD"/></w:tcPr><w:p><w:r><w:t>FirstLogical</w:t></w:r></w:p></w:tc>
                    <w:tc><w:p><w:r><w:t>SecondLogical</w:t></w:r></w:p></w:tc>
                </w:tr>
            </w:tbl>"#;
    let layout = layout_wml(rtl_tbl, "", "");
    let tables = collect_tables(&layout);
    assert_eq!(tables.len(), 1);
    let t = tables[0].1;
    // Letter width = 612pt, 1in margins => content x = 72..540; tblW = 300pt; tblInd = -20pt => right edge at 560, left edge at 260.
    assert!((t.rect.x1 - 560.0).abs() < 0.2, "got rect {:?}", t.rect);
    assert!((t.rect.x0 - 260.0).abs() < 0.2, "got rect {:?}", t.rect);
    let c0 = &t.rows[0].cells[0];
    let c1 = &t.rows[0].cells[1];
    assert!((c0.rect.x0 - 460.0).abs() < 0.2 && (c0.rect.x1 - 560.0).abs() < 0.2);
    assert!((c1.rect.x0 - 260.0).abs() < 0.2 && (c1.rect.x1 - 460.0).abs() < 0.2);
    assert!(
        t.borders
            .iter()
            .all(|b| b.rect.x0 <= b.rect.x1 && b.rect.y0 <= b.rect.y1)
    );
    assert!(t.shadings.iter().all(|s| s.rect.x0 < s.rect.x1));

    let off_tbl = r#"
            <w:tbl>
                <w:tblPr>
                    <w:bidiVisual w:val="0"/>
                    <w:tblW w:w="6000" w:type="dxa"/>
                    <w:tblLayout w:type="fixed"/>
                </w:tblPr>
                <w:tblGrid><w:gridCol w:w="2000"/><w:gridCol w:w="4000"/></w:tblGrid>
                <w:tr>
                    <w:tc><w:p><w:r><w:t>LeftLogical</w:t></w:r></w:p></w:tc>
                    <w:tc><w:p><w:r><w:t>RightLogical</w:t></w:r></w:p></w:tc>
                </w:tr>
            </w:tbl>"#;
    let off_layout = layout_wml(off_tbl, "", "");
    let off_tables = collect_tables(&off_layout);
    let t_off = off_tables[0].1;
    assert!((t_off.rect.x0 - 72.0).abs() < 0.2);
    assert!(t_off.rows[0].cells[0].rect.x0 < t_off.rows[0].cells[1].rect.x0);
}

#[test]
fn autofit_spanning_nowrap_header_respects_narrow_column_preferred_width() {
    let body = r#"
            <w:tbl>
                <w:tblPr>
                    <w:tblW w:w="8926" w:type="dxa"/>
                </w:tblPr>
                <w:tblGrid><w:gridCol w:w="876"/><w:gridCol w:w="8050"/></w:tblGrid>
                <w:tr>
                    <w:tc><w:tcPr><w:tcW w:w="8926" w:type="dxa"/><w:gridSpan w:val="2"/><w:noWrap/></w:tcPr>
                        <w:p><w:r><w:t>Very wide spanning table header title inside a two column table</w:t></w:r></w:p>
                    </w:tc>
                </w:tr>
                <w:tr>
                    <w:tc><w:tcPr><w:tcW w:w="876" w:type="dxa"/><w:noWrap/></w:tcPr><w:p><w:r><w:t>AP1</w:t></w:r></w:p></w:tc>
                    <w:tc><w:tcPr><w:tcW w:w="8050" w:type="dxa"/><w:noWrap/></w:tcPr><w:p><w:r><w:t>33 000 Kč měsíčně</w:t></w:r></w:p></w:tc>
                </w:tr>
            </w:tbl>"#;
    let layout = layout_wml(body, "", "");
    let tables = collect_tables(&layout);
    assert_eq!(tables.len(), 1);
    let row1 = &tables[0].1.rows[1];
    let col0_w = row1.cells[0].rect.width();
    let col1_w = row1.cells[1].rect.width();
    assert!(
        (col0_w - 43.8).abs() < 1.0,
        "narrow col 0 should stay near 876 dxa (43.8pt), got {col0_w}pt (col1={col1_w}pt)"
    );
}

#[test]
fn legacy_frame_pr_table_floats_to_page_anchor_coordinates() {
    let framed_tbl = r#"
            <w:tbl>
                <w:tblPr><w:tblW w:w="8000" w:type="dxa"/><w:tblLayout w:type="fixed"/></w:tblPr>
                <w:tblGrid><w:gridCol w:w="3000"/><w:gridCol w:w="5000"/></w:tblGrid>
                <w:tr>
                    <w:tc><w:tcPr><w:tcW w:w="3000" w:type="dxa"/></w:tcPr>
                        <w:p><w:pPr><w:framePr w:w="8000" w:wrap="none" w:vAnchor="page" w:hAnchor="page" w:x="504" w:y="2880"/></w:pPr><w:r><w:t>Left</w:t></w:r></w:p>
                    </w:tc>
                    <w:tc><w:tcPr><w:tcW w:w="5000" w:type="dxa"/></w:tcPr>
                        <w:p><w:pPr><w:framePr w:w="8000" w:wrap="none" w:vAnchor="page" w:hAnchor="page" w:x="504" w:y="2880"/></w:pPr><w:r><w:t>Right</w:t></w:r></w:p>
                    </w:tc>
                </w:tr>
            </w:tbl>"#;
    let layout = layout_wml(framed_tbl, "", "");
    let tables = collect_tables(&layout);
    assert_eq!(tables.len(), 1);
    let t = tables[0].1;
    // x=504 dxa => 25.2pt from page left, y=2880 dxa => 144.0pt from page top
    assert!((t.rect.x0 - 25.2).abs() < 0.2, "got x0={}", t.rect.x0);
    assert!((t.rect.y0 - 144.0).abs() < 0.2, "got y0={}", t.rect.y0);

    let partial_frame = r#"
            <w:tbl>
                <w:tblPr><w:tblW w:w="8000" w:type="dxa"/></w:tblPr>
                <w:tblGrid><w:gridCol w:w="3000"/><w:gridCol w:w="5000"/></w:tblGrid>
                <w:tr>
                    <w:tc><w:p><w:pPr><w:framePr w:hAnchor="page" w:x="504" w:y="2880"/></w:pPr><w:r><w:t>OnlyOne</w:t></w:r></w:p></w:tc>
                    <w:tc><w:p><w:r><w:t>Unframed</w:t></w:r></w:p></w:tc>
                </w:tr>
            </w:tbl>"#;
    let unframed_layout = layout_wml(partial_frame, "", "");
    let unframed_tables = collect_tables(&unframed_layout);
    assert!(
        (unframed_tables[0].1.rect.x0 - 72.0).abs() < 0.2,
        "partial framePr must not float table away from margin 72pt"
    );
}

#[test]
fn repeating_header_cant_split_and_oversized_row_paginate_safely() {
    let mut rows = String::from(
        r#"<w:tr><w:trPr><w:tblHeader/></w:trPr><w:tc><w:p><w:r><w:t>HeaderCol</w:t></w:r></w:p></w:tc></w:tr>"#,
    );
    for idx in 0..45 {
        rows.push_str(&format!(
                r#"<w:tr><w:trPr><w:cantSplit/><w:trHeight w:val="500" w:hRule="atLeast"/></w:trPr><w:tc><w:p><w:r><w:t>Row {idx}</w:t></w:r></w:p></w:tc></w:tr>"#
            ));
    }
    let body = format!(
        r#"<w:tbl><w:tblPr><w:tblLayout w:type="autofit"/></w:tblPr><w:tblGrid><w:gridCol w:w="5000"/></w:tblGrid>{rows}</w:tbl>"#
    );
    let layout = layout_wml(&body, "", "");
    let tables = collect_tables(&layout);
    assert!(tables.len() >= 2, "expected table to span pages");
    let page1_tbl = tables
        .iter()
        .find(|(p, _)| *p == 1)
        .expect("page 1 table")
        .1;
    assert!(page1_tbl.rows[0].is_repeated_header);

    let mut giant_paras = String::new();
    for i in 0..70 {
        giant_paras.push_str(&format!("<w:p><w:r><w:t>Giant line {i}</w:t></w:r></w:p>"));
    }
    let giant_body = format!(
        r#"<w:tbl><w:tblGrid><w:gridCol w:w="6000"/></w:tblGrid><w:tr><w:trPr><w:cantSplit/></w:trPr><w:tc>{giant_paras}</w:tc></w:tr></w:tbl>"#
    );
    let giant_layout = layout_wml(&giant_body, "", "");
    assert!(giant_layout.pages.len() >= 2);
}

#[test]
fn nested_floating_conditional_and_empty_tables_behave_safely() {
    let style = r#"
            <w:style w:type="table" w:styleId="GridAccent">
                <w:tblStylePr w:type="firstRow"><w:rPr><w:b/></w:rPr><w:tcPr><w:shd w:val="clear" w:fill="DDEEFF"/></w:tcPr></w:tblStylePr>
                <w:tblStylePr w:type="lastRow"><w:tcPr><w:shd w:val="clear" w:fill="CCCCCC"/></w:tcPr></w:tblStylePr>
                <w:tblStylePr w:type="band1Horz"><w:tcPr><w:shd w:val="clear" w:fill="F5F5F5"/></w:tcPr></w:tblStylePr>
            </w:style>"#;
    let body = r#"
            <w:tbl>
                <w:tblPr>
                    <w:tblStyle w:val="GridAccent"/>
                    <w:tblLook w:val="04A0" w:firstRow="1" w:lastRow="1" w:noHBand="0"/>
                    <w:tblpPr w:horzAnchor="margin" w:vertAnchor="text" w:tblpXSpec="right" w:leftFromText="144" w:rightFromText="144"/>
                    <w:tblW w:w="4000" w:type="dxa"/>
                </w:tblPr>
                <w:tblGrid><w:gridCol w:w="4000"/></w:tblGrid>
                <w:tr><w:tc>
                    <w:tbl><w:tblGrid><w:gridCol w:w="1500"/></w:tblGrid><w:tr><w:tc><w:p><w:r><w:t>Nested</w:t></w:r></w:p></w:tc></w:tr></w:tbl>
                    <w:p><w:r><w:t>AfterNested</w:t></w:r></w:p>
                </w:tc></w:tr>
                <w:tr><w:tc><w:p><w:r><w:t>Last</w:t></w:r></w:p></w:tc></w:tr>
            </w:tbl>
            <w:tbl/>
            <w:tbl><w:tr/></w:tbl>
            <w:p><w:r><w:t>Flow around floating table</w:t></w:r></w:p>"#;
    let layout = layout_wml(body, style, "");
    let tables = collect_tables(&layout);
    assert!(!tables.is_empty());
    let first_tbl = tables[0].1;
    assert!(
        first_tbl.rows[0].cells[0]
            .blocks
            .iter()
            .any(|b| matches!(b, BlockBox::Table(_)))
    );
}

#[test]
fn splittable_row_carried_vmerge_autofit_and_float_anchors_paginate_cleanly() {
    let mut tall_paras = String::new();
    for i in 0..70 {
        tall_paras.push_str(&format!("<w:p><w:r><w:t>Split line {i}</w:t></w:r></w:p>"));
    }
    let body = format!(
        r#"
            <w:tbl>
                <w:tblPr>
                    <w:tblLayout w:type="autofit"/>
                    <w:tblpPr w:horzAnchor="page" w:vertAnchor="page" w:tblpXSpec="center" w:tblpYSpec="top"/>
                </w:tblPr>
                <w:tblGrid><w:gridCol w:w="3000"/><w:gridCol w:w="3000"/></w:tblGrid>
                <w:tr>
                    <w:trPr><w:tblHeader/></w:trPr>
                    <w:tc><w:p><w:r><w:t>Col A</w:t></w:r></w:p></w:tc>
                    <w:tc><w:p><w:r><w:t>Col B</w:t></w:r></w:p></w:tc>
                </w:tr>
                <w:tr>
                    <w:tc><w:tcPr><w:vMerge w:val="restart"/></w:tcPr>{tall_paras}</w:tc>
                    <w:tc><w:p><w:r><w:t>Side 1</w:t></w:r></w:p></w:tc>
                </w:tr>
                <w:tr>
                    <w:tc><w:tcPr><w:vMerge/></w:tcPr><w:p/></w:tc>
                    <w:tc><w:p><w:r><w:t>Side 2</w:t></w:r></w:p></w:tc>
                </w:tr>
            </w:tbl>"#
    );
    let layout = layout_wml(&body, "", "");
    assert!(layout.pages.len() >= 2);
    let tables = collect_tables(&layout);
    assert!(tables.len() >= 2);
}

#[test]
fn table_formula_layout_and_command_refresh_round_trip() {
    use crate::fields::{FieldKind, parse_field_instruction};

    assert_eq!(
        parse_field_instruction(r#"=SUM(ABOVE) \# "$#,##0.00""#),
        FieldKind::Formula {
            expr: "=SUM(ABOVE)".to_owned(),
            number_format: Some("$#,##0.00".to_owned()),
        }
    );

    let body = r#"
            <w:tbl>
                <w:tblGrid><w:gridCol w:w="3000"/><w:gridCol w:w="3000"/></w:tblGrid>
                <w:tr>
                    <w:tc><w:p><w:r><w:t>10</w:t></w:r></w:p></w:tc>
                    <w:tc><w:p><w:r><w:t>25</w:t></w:r></w:p></w:tc>
                </w:tr>
                <w:tr>
                    <w:tc><w:p><w:r><w:t>15</w:t></w:r></w:p></w:tc>
                    <w:tc><w:p><w:fldSimple w:instr="=SUM(ABOVE)"><w:r><w:t>0</w:t></w:r></w:fldSimple></w:p></w:tc>
                </w:tr>
                <w:tr>
                    <w:tc><w:p>
                        <w:r><w:fldChar w:fldCharType="begin"/></w:r>
                        <w:r><w:instrText xml:space="preserve"> =SUM(ABOVE) \# "$#,##0.00" </w:instrText></w:r>
                        <w:r><w:fldChar w:fldCharType="separate"/></w:r>
                        <w:r><w:t>stale</w:t></w:r>
                        <w:r><w:fldChar w:fldCharType="end"/></w:r>
                    </w:p></w:tc>
                    <w:tc><w:p><w:fldSimple w:instr="=AVERAGE(LEFT)"><w:r><w:t>0</w:t></w:r></w:fldSimple></w:p></w:tc>
                </w:tr>
            </w:tbl>
            <w:p><w:r><w:t>25</w:t></w:r></w:p>
            <w:p><w:r><w:t>$25.00</w:t></w:r></w:p>"#;
    let layout = layout_wml(body, "", "");
    let tables = collect_tables(&layout);
    assert_eq!(tables.len(), 1);
    let tbl = tables[0].1;

    let cell_glyphs = |r: usize, c: usize| -> Vec<u32> {
        tbl.rows[r].cells[c]
            .blocks
            .iter()
            .filter_map(|b| match b {
                BlockBox::Paragraph(p) => Some(p),
                _ => None,
            })
            .flat_map(|p| p.lines.iter())
            .flat_map(|l| l.runs.iter())
            .flat_map(|run| run.glyphs.iter().map(|g| g.glyph_id))
            .collect()
    };
    let para_glyphs = |para_idx: usize| -> Vec<u32> {
        let paras: Vec<_> = layout.pages[0].columns[0]
            .blocks
            .iter()
            .filter_map(|b| match b {
                BlockBox::Paragraph(p) => Some(p),
                _ => None,
            })
            .collect();
        paras[para_idx].lines[0].runs[0]
            .glyphs
            .iter()
            .map(|g| g.glyph_id)
            .collect()
    };

    assert_eq!(cell_glyphs(1, 1), para_glyphs(0));
    assert_eq!(cell_glyphs(2, 0), para_glyphs(1));
    assert_eq!(cell_glyphs(2, 1), para_glyphs(0));
}

#[test]
fn no_wrap_cell_keeps_text_on_single_line_unlike_wrapped_cell() {
    let body = r#"<w:tbl>
                <w:tblPr><w:tblLayout w:type="fixed"/></w:tblPr>
                <w:tblGrid><w:gridCol w:w="900"/><w:gridCol w:w="900"/></w:tblGrid>
                <w:tr>
                    <w:tc>
                        <w:tcPr><w:tcW w:w="900" w:type="dxa"/><w:noWrap/></w:tcPr>
                        <w:p><w:r><w:t>Long single line cell text</w:t></w:r></w:p>
                    </w:tc>
                    <w:tc>
                        <w:tcPr><w:tcW w:w="900" w:type="dxa"/></w:tcPr>
                        <w:p><w:r><w:t>Long single line cell text</w:t></w:r></w:p>
                    </w:tc>
                </w:tr>
            </w:tbl>"#;
    let layout = layout_wml(body, "", "");
    let tables = collect_tables(&layout);
    assert_eq!(tables.len(), 1);
    let tbl = tables[0].1;
    let line_count = |c: usize| -> usize {
        tbl.rows[0].cells[c]
            .blocks
            .iter()
            .filter_map(|b| match b {
                BlockBox::Paragraph(p) => Some(p.lines.len()),
                _ => None,
            })
            .sum()
    };
    assert_eq!(line_count(0), 1, "noWrap cell must not soft-wrap");
    assert!(line_count(1) > 1, "normal narrow cell must soft-wrap");
}

#[test]
fn no_wrap_cell_rtl_and_centered_stay_within_cell_bounds() {
    let body = r#"<w:tbl>
                <w:tblPr><w:tblLayout w:type="fixed"/><w:tblW w:w="4000" w:type="dxa"/></w:tblPr>
                <w:tblGrid><w:gridCol w:w="2000"/><w:gridCol w:w="2000"/></w:tblGrid>
                <w:tr>
                    <w:tc>
                        <w:tcPr><w:tcW w:w="2000" w:type="dxa"/><w:noWrap/></w:tcPr>
                        <w:p><w:pPr><w:bidi/></w:pPr><w:r><w:t>RTL</w:t></w:r></w:p>
                    </w:tc>
                    <w:tc>
                        <w:tcPr><w:tcW w:w="2000" w:type="dxa"/><w:noWrap/></w:tcPr>
                        <w:p><w:pPr><w:jc w:val="center"/></w:pPr><w:r><w:t>MID</w:t></w:r></w:p>
                    </w:tc>
                </w:tr>
            </w:tbl>"#;
    let layout = layout_wml(body, "", "");
    let tables = collect_tables(&layout);
    assert_eq!(tables.len(), 1);
    let tbl = tables[0].1;
    for c_idx in [0usize, 1] {
        let cell = &tbl.rows[0].cells[c_idx];
        let p = match &cell.blocks[0] {
            BlockBox::Paragraph(p) => p,
            other => panic!("expected paragraph in cell {c_idx}, got {other:?}"),
        };
        assert_eq!(p.lines.len(), 1);
        for run in p.lines[0].runs.iter() {
            assert!(
                run.x_pt >= cell.rect.x0 - 0.5 && run.x_pt + run.width_pt <= cell.rect.x1 + 0.5,
                "cell {c_idx} run [{}, {}] escaped cell bounds [{}, {}]",
                run.x_pt,
                run.x_pt + run.width_pt,
                cell.rect.x0,
                cell.rect.x1
            );
        }
    }
}

#[test]
fn nested_table_inside_single_outer_row_splits_across_pages() {
    let mut inner_rows = String::new();
    for idx in 0..55 {
        inner_rows.push_str(&format!(
            r#"<w:tr><w:tc><w:p><w:r><w:t>InnerRow {idx}</w:t></w:r></w:p></w:tc></w:tr>"#
        ));
    }
    let body = format!(
        r#"<w:tbl>
                <w:tblGrid><w:gridCol w:w="7000"/></w:tblGrid>
                <w:tr><w:tc>
                    <w:tbl><w:tblGrid><w:gridCol w:w="6500"/></w:tblGrid>{inner_rows}</w:tbl>
                    <w:p/>
                </w:tc></w:tr>
            </w:tbl>"#
    );
    let layout = layout_wml(&body, "", "");
    assert!(
        layout.pages.len() >= 2,
        "multi-row nested table in 1-row outer table must split across pages"
    );
    let tables = collect_tables(&layout);
    let total_inner_rows: usize = tables
        .iter()
        .flat_map(|(_, tbl)| tbl.rows.iter())
        .flat_map(|row| row.cells.iter())
        .flat_map(|cell| cell.blocks.iter())
        .filter_map(|blk| match blk {
            BlockBox::Table(nt) => Some(nt.rows.len()),
            _ => None,
        })
        .sum();
    assert_eq!(total_inner_rows, 55, "every nested row must be preserved");
}

#[test]
fn deeply_nested_single_row_table_with_tall_paragraphs_splits_across_pages() {
    let mut deep_paras = String::new();
    for idx in 0..90 {
        deep_paras.push_str(&format!("<w:p><w:r><w:t>DeepLine {idx}</w:t></w:r></w:p>"));
    }
    let body = format!(
        r#"<w:tbl>
                <w:tblGrid><w:gridCol w:w="7000"/></w:tblGrid>
                <w:tr><w:tc>
                    <w:tbl>
                        <w:tblGrid><w:gridCol w:w="6500"/></w:tblGrid>
                        <w:tr><w:tc>{deep_paras}</w:tc></w:tr>
                    </w:tbl>
                    <w:p/>
                </w:tc></w:tr>
            </w:tbl>"#
    );
    let layout = layout_wml(&body, "", "");
    assert!(
        layout.pages.len() >= 2,
        "2-level single-row nested table with 90 paragraphs must split across pages"
    );
    fn count_nested_lines(blks: &[BlockBox]) -> usize {
        blks.iter()
            .map(|b| match b {
                BlockBox::Paragraph(p) => p.lines.len(),
                BlockBox::Table(t) => t
                    .rows
                    .iter()
                    .flat_map(|r| r.cells.iter())
                    .map(|c| count_nested_lines(&c.blocks))
                    .sum(),
                BlockBox::SubDocument(_) => 0,
            })
            .sum()
    }
    let total_lines: usize = layout
        .pages
        .iter()
        .flat_map(|p| p.columns.iter())
        .map(|c| count_nested_lines(&c.blocks))
        .sum();
    assert_eq!(
        total_lines, 90,
        "all 90 lines must survive nested row splits"
    );
}

#[test]
fn centered_and_right_tables_wider_than_column_overflow_symmetrically() {
    // 12240 dxa = 612pt, margins 2120 dxa = 106pt left/right => col_w = 400pt (x in [106, 506]).
    // Fixed 9600 dxa = 480pt table centered => offset = -40pt (x0 = 66pt), right => -80pt (x0 = 26pt).
    let make_doc = |jc: &str| {
        format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body>
                    <w:tbl>
                        <w:tblPr>
                            <w:tblW w:w="9600" w:type="dxa"/>
                            <w:jc w:val="{jc}"/>
                            <w:tblLayout w:type="fixed"/>
                        </w:tblPr>
                        <w:tblGrid><w:gridCol w:w="9600"/></w:tblGrid>
                        <w:tr><w:tc><w:p><w:r><w:t>Wide</w:t></w:r></w:p></w:tc></w:tr>
                    </w:tbl>
                    <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="2120" w:bottom="1440" w:left="2120"/></w:sectPr>
                </w:body></w:document>"#
        )
    };
    let styles = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let measurer = bundled_measurer();

    let center_pkg = build_test_pkg(&make_doc("center"), &styles, &settings, None, None);
    let center_layout =
        layout_document_full(&center_pkg, &measurer, None, &LayoutOptions::default())
            .expect("center wide table");
    let center_tables = collect_tables(&center_layout);
    assert!(
        (center_tables[0].1.rect.x0 - 66.0).abs() < 0.2,
        "centered 480pt table in [106, 506] should start at x0=66pt, got {}",
        center_tables[0].1.rect.x0
    );

    let right_pkg = build_test_pkg(&make_doc("right"), &styles, &settings, None, None);
    let right_layout = layout_document_full(&right_pkg, &measurer, None, &LayoutOptions::default())
        .expect("right wide table");
    let right_tables = collect_tables(&right_layout);
    assert!(
        (right_tables[0].1.rect.x0 - 26.0).abs() < 0.2,
        "right-aligned 480pt table in [106, 506] should start at x0=26pt, got {}",
        right_tables[0].1.rect.x0
    );
}

#[test]
fn inline_table_wraps_beside_floating_square_obstacle() {
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"
                xmlns:wp="http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing"
                xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"
                xmlns:wps="http://schemas.microsoft.com/office/word/2010/wordprocessingShape">
                <w:body>
                    <w:p><w:r><w:drawing>
                        <wp:anchor distT="0" distB="0" distL="0" distR="114300" simplePos="0" relativeHeight="1" behindDoc="0" locked="0" layoutInCell="1" allowOverlap="1">
                            <wp:simplePos x="0" y="0"/>
                            <wp:positionH relativeFrom="page"><wp:posOffset>-13970</wp:posOffset></wp:positionH>
                            <wp:positionV relativeFrom="page"><wp:posOffset>0</wp:posOffset></wp:positionV>
                            <wp:extent cx="1595755" cy="9144000"/>
                            <wp:effectExtent l="38100" t="0" r="118745" b="0"/>
                            <wp:wrapSquare wrapText="bothSides"/>
                            <a:graphic>
                                <a:graphicData uri="http://schemas.microsoft.com/office/word/2010/wordprocessingShape">
                                    <wps:wsp><wps:spPr><a:prstGeom prst="rect"/></wps:spPr></wps:wsp>
                                </a:graphicData>
                            </a:graphic>
                        </wp:anchor>
                    </w:drawing></w:r></w:p>
                    <w:tbl>
                        <w:tblPr>
                            <w:tblW w:w="7109" w:type="dxa"/>
                            <w:jc w:val="center"/>
                            <w:tblLayout w:type="fixed"/>
                        </w:tblPr>
                        <w:tblGrid><w:gridCol w:w="7109"/></w:tblGrid>
                        <w:tr><w:tc><w:p><w:r><w:t>Delegate</w:t></w:r></w:p></w:tc></w:tr>
                    </w:tbl>
                    <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="720" w:right="720" w:bottom="720" w:left="720"/></w:sectPr>
                </w:body>
            </w:document>"#
    );
    let styles = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let pkg = build_test_pkg(&doc, &styles, &settings, None, None);
    let measurer = bundled_measurer();
    let layout =
        layout_document_full(&pkg, &measurer, None, &LayoutOptions::default()).expect("layout");
    let tables = collect_tables(&layout);
    assert_eq!(tables.len(), 1);
    // Obstacle outer_rect.x1 = -1.10 + 125.65 + 9.35 + 9.00 = 142.90pt; col_x1 = 576pt.
    // Centered 355.45pt table in [142.90, 576.0] => x0 ≈ 181.725pt.
    let got_x0 = tables[0].1.rect.x0;
    assert!(
        (got_x0 - 181.7).abs() < 0.5,
        "centered inline table should wrap inside [142.9, 576.0] at x0≈181.7pt, got {got_x0}"
    );
}

#[test]
fn autofit_table_preserves_unbreakable_column_minimums_past_column_width() {
    let underscores = "_".repeat(500);
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:tbl>
                    <w:tblPr>
                        <w:tblW w:w="11199" w:type="dxa"/>
                    </w:tblPr>
                    <w:tblGrid><w:gridCol w:w="4500"/><w:gridCol w:w="4500"/><w:gridCol w:w="4500"/></w:tblGrid>
                    <w:tr>
                        <w:tc><w:p><w:r><w:t>SuperlongunbreakablewordColumnOneTokenWidth</w:t></w:r></w:p></w:tc>
                        <w:tc><w:p><w:r><w:t>SuperlongunbreakablewordColumnTwoTokenWidth</w:t></w:r></w:p></w:tc>
                        <w:tc><w:p><w:r><w:t>SuperlongunbreakablewordColumnThreeTokenWidth</w:t></w:r></w:p></w:tc>
                    </w:tr>
                </w:tbl>
                <w:tbl>
                    <w:tblPr>
                        <w:tblW w:w="10476" w:type="dxa"/>
                    </w:tblPr>
                    <w:tblGrid><w:gridCol w:w="10476"/></w:tblGrid>
                    <w:tr>
                        <w:tc><w:p><w:r><w:t>{underscores}</w:t></w:r></w:p></w:tc>
                    </w:tr>
                </w:tbl>
                <w:sectPr><w:pgSz w:w="11906" w:h="16838"/><w:pgMar w:top="720" w:right="720" w:bottom="720" w:left="720"/></w:sectPr>
            </w:body></w:document>"#
    );
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:rFonts w:ascii="Calibri" w:hAnsi="Calibri"/><w:sz w:val="24"/></w:rPr></w:style></w:styles>"#
    );
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let pkg = build_test_pkg(&doc, &styles, &settings, None, None);
    let measurer = bundled_measurer();
    let layout =
        layout_document_full(&pkg, &measurer, None, &LayoutOptions::default()).expect("layout");
    let tables = collect_tables(&layout);
    assert_eq!(tables.len(), 2);
    let expanded_w = tables[0].1.rect.width();
    assert!(
        (600.0..=680.0).contains(&expanded_w),
        "autofit table with expanded tblGrid=675pt should exceed 523.3pt up to tblGrid cap, got {expanded_w}"
    );
    let fill_line_w = tables[1].1.rect.width();
    assert!(
        fill_line_w <= 525.0,
        "autofit fill-in underscore table must stay capped at tblGrid/avail_w (<= 525pt), got {fill_line_w}"
    );
}

#[test]
fn nested_floating_tables_align_to_enclosing_cell_regardless_of_horz_anchor() {
    let body = r#"
            <w:tbl>
                <w:tblPr>
                    <w:tblW w:w="9000" w:type="dxa"/>
                    <w:tblLayout w:type="fixed"/>
                </w:tblPr>
                <w:tblGrid><w:gridCol w:w="3000"/><w:gridCol w:w="6000"/></w:tblGrid>
                <w:tr>
                    <w:tc><w:tcPr><w:tcW w:w="3000" w:type="dxa"/></w:tcPr><w:p><w:r><w:t>LeftCol</w:t></w:r></w:p></w:tc>
                    <w:tc>
                        <w:tcPr><w:tcW w:w="6000" w:type="dxa"/></w:tcPr>
                        <w:tbl>
                            <w:tblPr><w:tblpPr w:horzAnchor="page" w:vertAnchor="text" w:tblpX="1000" w:tblpY="0"/><w:tblW w:w="2000" w:type="dxa"/><w:tblLayout w:type="fixed"/></w:tblPr>
                            <w:tblGrid><w:gridCol w:w="2000"/></w:tblGrid>
                            <w:tr><w:tc><w:tcPr><w:tcW w:w="2000" w:type="dxa"/></w:tcPr><w:p><w:r><w:t>Num</w:t></w:r></w:p></w:tc></w:tr>
                        </w:tbl>
                        <w:p><w:r><w:t>Gap1</w:t></w:r></w:p>
                        <w:tbl>
                            <w:tblPr><w:tblpPr w:horzAnchor="text" w:vertAnchor="text" w:tblpXSpec="center" w:tblpY="0"/><w:tblW w:w="2000" w:type="dxa"/><w:tblLayout w:type="fixed"/></w:tblPr>
                            <w:tblGrid><w:gridCol w:w="2000"/></w:tblGrid>
                            <w:tr><w:tc><w:tcPr><w:tcW w:w="2000" w:type="dxa"/></w:tcPr><w:p><w:r><w:t>Center</w:t></w:r></w:p></w:tc></w:tr>
                        </w:tbl>
                        <w:p><w:r><w:t>Gap2</w:t></w:r></w:p>
                        <w:tbl>
                            <w:tblPr><w:tblpPr w:horzAnchor="margin" w:vertAnchor="text" w:tblpXSpec="right" w:tblpY="0"/><w:tblW w:w="2000" w:type="dxa"/><w:tblLayout w:type="fixed"/></w:tblPr>
                            <w:tblGrid><w:gridCol w:w="2000"/></w:tblGrid>
                            <w:tr><w:tc><w:tcPr><w:tcW w:w="2000" w:type="dxa"/></w:tcPr><w:p><w:r><w:t>Right</w:t></w:r></w:p></w:tc></w:tr>
                        </w:tbl>
                        <w:p><w:r><w:t>Gap3</w:t></w:r></w:p>
                        <w:tbl>
                            <w:tblPr><w:tblpPr w:horzAnchor="text" w:vertAnchor="text" w:tblpXSpec="left" w:tblpY="0"/><w:tblW w:w="2000" w:type="dxa"/><w:tblLayout w:type="fixed"/></w:tblPr>
                            <w:tblGrid><w:gridCol w:w="2000"/></w:tblGrid>
                            <w:tr><w:tc><w:tcPr><w:tcW w:w="2000" w:type="dxa"/></w:tcPr><w:p><w:r><w:t>Left</w:t></w:r></w:p></w:tc></w:tr>
                        </w:tbl>
                    </w:tc>
                </w:tr>
            </w:tbl>"#;
    let layout = layout_wml(body, "", "");
    let tables = collect_tables(&layout);
    assert_eq!(tables.len(), 1);
    let cell = &tables[0].1.rows[0].cells[1];
    let cell_x0 = cell.rect.x0;
    let cell_x1 = cell.rect.x1;
    let nested: Vec<_> = cell
        .blocks
        .iter()
        .filter_map(|b| match b {
            BlockBox::Table(t) => Some(t.as_ref()),
            BlockBox::Paragraph(_) | BlockBox::SubDocument(_) => None,
        })
        .collect();
    assert_eq!(nested.len(), 4);
    assert!((nested[0].rect.x0 - (cell_x0 + 50.0)).abs() < 0.2);
    assert!((nested[1].rect.x0 - (cell_x0 + ((cell_x1 - cell_x0) - 100.0) * 0.5)).abs() < 0.2);
    assert!((nested[2].rect.x1 - cell_x1).abs() < 0.2);
    assert!((nested[3].rect.x0 - cell_x0).abs() < 0.2);
}

#[test]
fn table_cell_floating_vml_anchors_resolve_relative_to_cell_when_allowincell_default() {
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:v="urn:schemas-microsoft-com:vml" xmlns:o="urn:schemas-microsoft-com:office:office" xmlns:w10="urn:schemas-microsoft-com:office:word">
            <w:body>
                <w:tbl>
                    <w:tblPr><w:tblW w:w="10080" w:type="dxa"/><w:tblLayout w:type="fixed"/></w:tblPr>
                    <w:tblGrid><w:gridCol w:w="5040"/><w:gridCol w:w="5040"/></w:tblGrid>
                    <w:tr>
                        <w:trPr><w:trHeight w:hRule="exact" w:val="2000"/></w:trPr>
                        <w:tc>
                            <w:tcPr><w:tcW w:w="5040" w:type="dxa"/></w:tcPr>
                            <w:p><w:r><w:pict>
                                <v:rect id="c0" style="position:absolute;margin-left:36pt;margin-top:6pt;width:120pt;height:20pt;mso-position-horizontal-relative:page" filled="f" stroked="f">
                                    <v:textbox inset="0,0,0,0"><w:txbxContent><w:p><w:r><w:t>CellZero</w:t></w:r></w:p></w:txbxContent></v:textbox>
                                </v:rect>
                            </w:pict></w:r></w:p>
                        </w:tc>
                        <w:tc>
                            <w:tcPr><w:tcW w:w="5040" w:type="dxa"/></w:tcPr>
                            <w:p>
                                <w:r><w:pict>
                                    <v:rect id="c1" style="position:absolute;margin-left:36pt;margin-top:6pt;width:120pt;height:20pt;mso-position-horizontal-relative:page" filled="f" stroked="f">
                                        <v:textbox inset="0,0,0,0"><w:txbxContent><w:p><w:r><w:t>CellOne</w:t></w:r></w:p></w:txbxContent></v:textbox>
                                    </v:rect>
                                </w:pict></w:r>
                                <w:r><w:pict>
                                    <v:rect id="c1_page" o:allowincell="f" style="position:absolute;margin-left:10pt;margin-top:6pt;width:80pt;height:20pt;mso-position-horizontal-relative:page" filled="f" stroked="f">
                                        <v:textbox inset="0,0,0,0"><w:txbxContent><w:p><w:r><w:t>PageAnchored</w:t></w:r></w:p></w:txbxContent></v:textbox>
                                    </v:rect>
                                </w:pict></w:r>
                            </w:p>
                        </w:tc>
                    </w:tr>
                </w:tbl>
                <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
            </w:body>
        </w:document>"#
    );
    let styles = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let pkg = crate::tests::build_test_pkg(&doc, &styles, &settings, None, None);
    let measurer = crate::tests::bundled_measurer();
    let layout =
        crate::layout_document_full(&pkg, &measurer, None, &crate::LayoutOptions::default())
            .expect("table cell floating VML layout");
    let anchors = &layout.pages[0].floating_anchors;
    assert_eq!(
        anchors.len(),
        3,
        "expected 3 floating anchors from table cells"
    );
    let tables = collect_tables(&layout);
    let col0_x0 = tables[0].1.rows[0].cells[0].rect.x0;
    let col1_x0 = tables[0].1.rows[0].cells[1].rect.x0;
    assert!(
        (anchors[0].rect.x0 - (col0_x0 + 36.0)).abs() < 0.5,
        "col0 VML anchor must offset from cell 0 ({col0_x0}+36), got {}",
        anchors[0].rect.x0
    );
    assert!(
        (anchors[1].rect.x0 - (col1_x0 + 36.0)).abs() < 0.5,
        "col1 VML anchor must offset from cell 1 ({col1_x0}+36), got {}",
        anchors[1].rect.x0
    );
    assert!(
        (anchors[2].rect.x0 - 10.0).abs() < 0.5,
        "o:allowincell='f' anchor must offset from page x=0 (10pt), got {}",
        anchors[2].rect.x0
    );
}

#[test]
fn carried_vmerge_end_row_expands_to_prevent_overflow_into_following_paragraph() {
    // Letter page (792pt) with 72pt margins -> 648pt body height.
    // Put a 610pt spacer paragraph so row 0 (~16pt) fits on page 1 while the
    // carried tall vMerge cell (150pt glyph + normal line) moves to row 1 on page 2.
    let mut spacer = String::new();
    for i in 0..43 {
        spacer.push_str(&format!(
            r#"<w:p><w:pPr><w:spacing w:before="0" w:after="0" w:line="280" w:lineRule="exact"/></w:pPr><w:r><w:t>Spacer {i}</w:t></w:r></w:p>"#
        ));
    }
    let body = format!(
        r#"{spacer}
        <w:tbl>
            <w:tblPr><w:tblW w:w="9360" w:type="dxa"/><w:tblLayout w:type="fixed"/></w:tblPr>
            <w:tblGrid><w:gridCol w:w="4680"/><w:gridCol w:w="4680"/></w:tblGrid>
            <w:tr>
                <w:trPr><w:cantSplit/></w:trPr>
                <w:tc>
                    <w:tcPr><w:tcW w:w="4680" w:type="dxa"/><w:vMerge w:val="restart"/></w:tcPr>
                    <w:p><w:r><w:rPr><w:sz w:val="300"/><w:szCs w:val="300"/></w:rPr><w:t>T</w:t></w:r></w:p>
                    <w:p><w:r><w:t>BottomLine</w:t></w:r></w:p>
                </w:tc>
                <w:tc>
                    <w:tcPr><w:tcW w:w="4680" w:type="dxa"/></w:tcPr>
                    <w:p><w:r><w:t>Row0Short</w:t></w:r></w:p>
                </w:tc>
            </w:tr>
            <w:tr>
                <w:trPr><w:cantSplit/></w:trPr>
                <w:tc>
                    <w:tcPr><w:tcW w:w="4680" w:type="dxa"/><w:vMerge/></w:tcPr>
                    <w:p/>
                </w:tc>
                <w:tc>
                    <w:tcPr><w:tcW w:w="4680" w:type="dxa"/></w:tcPr>
                    <w:p><w:r><w:t>Row1Short</w:t></w:r></w:p>
                </w:tc>
            </w:tr>
        </w:tbl>
        <w:p><w:r><w:t>AfterTable</w:t></w:r></w:p>"#
    );
    let layout = layout_wml(&body, "", "");
    assert!(
        layout.pages.len() >= 2,
        "expected table split across 2 pages"
    );
    let p1_blocks = &layout.pages[1].columns[0].blocks;
    let table_pos = p1_blocks
        .iter()
        .position(|b| matches!(b, BlockBox::Table(_)))
        .expect("expected carried table fragment on page 2");
    let BlockBox::Table(table_box) = &p1_blocks[table_pos] else {
        unreachable!();
    };
    let carried_cell = &table_box.rows[0].cells[0];
    let mut max_line_y1 = 0.0_f64;
    for blk in carried_cell.blocks.iter() {
        if let BlockBox::Paragraph(p) = blk {
            for line in p.lines.iter() {
                max_line_y1 = max_line_y1.max(line.rect.y1);
            }
        }
    }
    assert!(
        max_line_y1 > 0.0 && max_line_y1 <= table_box.rect.y1 + 0.5,
        "carried vMerge content ({max_line_y1}) must fit inside table rect y1 ({})",
        table_box.rect.y1
    );
    let after_para = p1_blocks[table_pos + 1..]
        .iter()
        .find_map(|b| match b {
            BlockBox::Paragraph(p) => Some(p.as_ref()),
            _ => None,
        })
        .expect("AfterTable paragraph on page 2");
    let after_y0 = after_para.lines[0].rect.y0;
    assert!(
        after_y0 >= table_box.rect.y1 - 0.5,
        "AfterTable y0 ({after_y0}) must not overlap table y1 ({})",
        table_box.rect.y1
    );
}
