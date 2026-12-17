use rocx_store::WML_NS;

use crate::line_break::{LayoutOptions, layout_document_full};
use crate::model::{BlockBox, TableBox};
use crate::tests::{build_test_pkg, bundled_measurer};

fn collect_tables(doc: &crate::DocumentLayout) -> Vec<(usize, &TableBox)> {
    let mut out = Vec::new();
    for (p_idx, page) in doc.pages.iter().enumerate() {
        for col in page.columns.iter() {
            for blk in col.blocks.iter() {
                if let BlockBox::Table(t) = blk {
                    out.push((p_idx, t.as_ref()));
                }
            }
        }
    }
    out
}

fn layout_wml(doc_body: &str, extra_styles: &str, compat_xml: &str) -> crate::DocumentLayout {
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>{doc_body}<w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr></w:body></w:document>"#
    );
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:rFonts w:ascii="Calibri" w:hAnsi="Calibri"/><w:sz w:val="22"/></w:rPr></w:style>{extra_styles}</w:styles>"#
    );
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}">{compat_xml}</w:settings>"#);
    let pkg = build_test_pkg(&doc, &styles, &settings, None, None);
    let measurer = bundled_measurer();
    layout_document_full(&pkg, &measurer, None, &LayoutOptions::default()).expect("layout")
}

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
