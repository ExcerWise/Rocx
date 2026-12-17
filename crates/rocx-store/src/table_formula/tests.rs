use rocx_contracts::{PartId, ResourceLimits};

use crate::errors::WarningCollector;
use crate::namespaces::WML_NS;
use crate::opc::CONTENT_TYPE_DOCUMENT_MAIN;
use crate::tree::{OoxmlElement, build_ooxml_part};
use crate::xml::read_xml_bounded;

use super::{
    TableFormulaGrid, evaluate_table_cell_formula, extract_formula_picture,
    extract_table_formula_grid, format_formula_number, is_allowed_formula_instruction,
    parse_cell_number, strip_formula_picture,
};

fn grid_from_tbl_xml(tbl_inner: &str) -> TableFormulaGrid {
    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body><w:tbl>{tbl_inner}</w:tbl></w:body></w:document>"#
    );
    let raw = read_xml_bounded(doc_xml.as_bytes(), &ResourceLimits::DEFAULT).expect("xml");
    let mut warnings = WarningCollector::new(100);
    let part = build_ooxml_part(
        PartId::new("word/document.xml").expect("part id"),
        CONTENT_TYPE_DOCUMENT_MAIN,
        &raw,
        &mut warnings,
    )
    .expect("build part");
    let tbl: &OoxmlElement = part.root.children[0].as_element().expect("body").children[0]
        .as_element()
        .expect("tbl");
    extract_table_formula_grid(tbl)
}

#[test]
fn format_with_picture_handles_large_finite_and_percent_overflow() {
    let grid = grid_from_tbl_xml(
        r#"<w:tblGrid><w:gridCol w:w="2000"/></w:tblGrid>
               <w:tr><w:tc><w:p/></w:tc></w:tr>"#,
    );

    let pct = evaluate_table_cell_formula(&grid, 0, 0, "=1e307", Some("0%"));
    assert_eq!(pct, "!Limit Exceeded");

    let grouped = evaluate_table_cell_formula(&grid, 0, 0, "=1e307", Some("#,##0.00"));
    assert!(
        !grouped.contains("inf") && !grouped.starts_with('!'),
        "expected finite formatted number, got `{grouped}`"
    );
    assert!(grouped.contains(',') && grouped.ends_with(".00"));

    let neg_parens = format_formula_number(-1e307, Some("$#,##0.00;($#,##0.00)"));
    assert!(
        !neg_parens.contains("inf") && neg_parens.starts_with("($") && neg_parens.ends_with(".00)"),
        "expected finite parenthesized currency, got `{neg_parens}`"
    );

    assert_eq!(
        format_formula_number(f64::MAX, Some("0%")),
        "!Limit Exceeded"
    );
    assert_eq!(
        format_formula_number(f64::INFINITY, Some("#,##0.00")),
        "!Limit Exceeded"
    );
    assert_eq!(format_formula_number(f64::NAN, None), "!Limit Exceeded");
    assert_eq!(
        format_formula_number(1e16, Some("#,##0.00")),
        "10,000,000,000,000,000.00"
    );
}

#[test]
fn below_and_right_directional_ranges_across_merged_spans() {
    let grid = grid_from_tbl_xml(
        r#"<w:tblGrid>
                <w:gridCol w:w="1500"/>
                <w:gridCol w:w="1500"/>
                <w:gridCol w:w="1500"/>
                <w:gridCol w:w="1500"/>
                <w:gridCol w:w="1500"/>
            </w:tblGrid>
            <w:tr>
                <w:tc><w:tcPr><w:gridSpan w:val="2"/></w:tcPr><w:p/></w:tc>
                <w:tc><w:tcPr><w:gridSpan w:val="2"/></w:tcPr><w:p><w:r><w:t>15</w:t></w:r></w:p></w:tc>
                <w:tc><w:p><w:r><w:t>25</w:t></w:r></w:p></w:tc>
            </w:tr>
            <w:tr>
                <w:tc><w:tcPr><w:vMerge w:val="restart"/></w:tcPr><w:p><w:r><w:t>12</w:t></w:r></w:p></w:tc>
                <w:tc><w:p><w:r><w:t>4</w:t></w:r></w:p></w:tc>
                <w:tc><w:p><w:r><w:t>text</w:t></w:r></w:p></w:tc>
                <w:tc><w:p><w:r><w:t>99</w:t></w:r></w:p></w:tc>
                <w:tc><w:p/></w:tc>
            </w:tr>
            <w:tr>
                <w:tc><w:tcPr><w:vMerge/></w:tcPr><w:p/></w:tc>
                <w:tc><w:p><w:r><w:t>6</w:t></w:r></w:p></w:tc>
                <w:tc><w:p/></w:tc>
                <w:tc><w:p/></w:tc>
                <w:tc><w:p/></w:tc>
            </w:tr>
            <w:tr>
                <w:tc><w:p><w:r><w:t>8</w:t></w:r></w:p></w:tc>
                <w:tc><w:p/></w:tc>
                <w:tc><w:p/></w:tc>
                <w:tc><w:p/></w:tc>
                <w:tc><w:p/></w:tc>
            </w:tr>"#,
    );

    assert_eq!(
        evaluate_table_cell_formula(&grid, 0, 0, "=SUM(RIGHT)", None),
        "40"
    );
    assert_eq!(
        evaluate_table_cell_formula(&grid, 0, 0, "=SUM(BELOW)", None),
        "20"
    );
    assert_eq!(
        evaluate_table_cell_formula(&grid, 1, 1, "=SUM(RIGHT)", None),
        "0"
    );
    assert_eq!(
        evaluate_table_cell_formula(&grid, 3, 1, "=SUM(ABOVE)", None),
        "10"
    );
    assert_eq!(grid.suggest_default_formula(3, 1), "=SUM(ABOVE)");
    assert_eq!(grid.suggest_default_formula(0, 0), "=SUM(LEFT)");
    assert_eq!(grid.suggest_default_formula(99, 99), "=SUM(LEFT)");
}

#[test]
fn power_comparisons_round_mod_and_logical_functions() {
    let grid = grid_from_tbl_xml(
        r#"<w:tblGrid><w:gridCol w:w="2000"/><w:gridCol w:w="2000"/></w:tblGrid>
               <w:tr>
                   <w:tc><w:p><w:r><w:t>Header</w:t></w:r></w:p></w:tc>
                   <w:tc><w:p/></w:tc>
               </w:tr>
               <w:tr>
                   <w:tc><w:p><w:r><w:t>10</w:t></w:r></w:p></w:tc>
                   <w:tc><w:p/></w:tc>
               </w:tr>"#,
    );

    for (formula, expected) in [
        ("=2^3", "8"),
        ("=2^3^2", "512"),
        ("=4^0.5", "2"),
        ("=0^-1", "!Zero Divide"),
        ("=1e200^2", "!Limit Exceeded"),
        ("=1 < 2", "1"),
        ("=2 < 2", "0"),
        ("=2 <= 2", "1"),
        ("=3 <= 2", "0"),
        ("=3 > 2", "1"),
        ("=2 > 2", "0"),
        ("=2 >= 2", "1"),
        ("=1 >= 2", "0"),
        ("=1 != 2", "1"),
        ("=2 != 2", "0"),
        ("=1 <> 2", "1"),
        ("=2 = 2", "1"),
        ("=TRUE", "1"),
        ("=TRUE()", "1"),
        ("=FALSE", "0"),
        ("=FALSE()", "0"),
        ("=IF(TRUE, 7, 9)", "7"),
        ("=IF(TRUE(), 7, 9)", "7"),
        ("=IF(FALSE(), 7, 9)", "9"),
        ("=ROUND(1234.56, -2)", "1200"),
        ("=ROUND(1250, -2)", "1300"),
        ("=ROUND(1234, -1)", "1230"),
        ("=ROUND(1e307, 2)", "!Limit Exceeded"),
        ("=MOD(10, 0)", "!Zero Divide"),
        ("=MOD(-10, 3)", "2"),
        ("=DEFINED(Z99)", "0"),
        ("=DEFINED(1/0)", "0"),
        ("=DEFINED(A2)", "1"),
        ("=+5 + --2", "7"),
        ("=1e-3 * 1000 + .5", "1.5"),
    ] {
        assert_eq!(
            evaluate_table_cell_formula(&grid, 1, 1, formula, None),
            expected,
            "formula `{formula}`"
        );
    }
}

#[test]
fn average_and_aggregates_over_empty_or_non_numeric_ranges() {
    let grid = grid_from_tbl_xml(
        r#"<w:tblGrid><w:gridCol w:w="2000"/><w:gridCol w:w="2000"/></w:tblGrid>
               <w:tr>
                   <w:tc><w:p><w:r><w:t>Header</w:t></w:r></w:p></w:tc>
                   <w:tc><w:p/></w:tc>
               </w:tr>
               <w:tr>
                   <w:tc><w:p/></w:tc>
                   <w:tc><w:p/></w:tc>
               </w:tr>"#,
    );

    assert_eq!(
        evaluate_table_cell_formula(&grid, 1, 1, "=AVERAGE(A1:A1)", None),
        "!Zero Divide"
    );
    assert_eq!(
        evaluate_table_cell_formula(&grid, 1, 1, "=AVERAGE(B1:B1)", None),
        "!Zero Divide"
    );
    assert_eq!(
        evaluate_table_cell_formula(&grid, 1, 1, "=MIN(A1:B1)", None),
        "0"
    );
    assert_eq!(
        evaluate_table_cell_formula(&grid, 1, 1, "=MAX(A1:B1)", None),
        "0"
    );
    assert_eq!(
        evaluate_table_cell_formula(&grid, 1, 1, "=PRODUCT(A1:B1)", None),
        "0"
    );
    assert_eq!(
        evaluate_table_cell_formula(&grid, 1, 1, "=COUNT(A1:B1)", None),
        "0"
    );
}

#[test]
fn runtime_step_limit_exhaustion_returns_limit_exceeded() {
    let mut rows = String::from(r#"<w:tblGrid><w:gridCol w:w="2000"/></w:tblGrid>"#);
    for _ in 0..999 {
        rows.push_str(r#"<w:tr><w:tc><w:p><w:r><w:t>1</w:t></w:r></w:p></w:tc></w:tr>"#);
    }
    rows.push_str(r#"<w:tr><w:tc><w:p/></w:tc></w:tr>"#);
    let grid = grid_from_tbl_xml(&rows);
    assert_eq!(
        evaluate_table_cell_formula(&grid, 999, 0, "=SUM(A1:A999)", None),
        "999"
    );
    let formula = "=SUM(A1:A999)+SUM(A1:A999)+SUM(A1:A999)+SUM(A1:A999)+SUM(A1:A999)";
    assert!(is_allowed_formula_instruction(formula));
    assert_eq!(
        evaluate_table_cell_formula(&grid, 999, 0, formula, None),
        "!Limit Exceeded"
    );
}

#[test]
fn parse_cell_number_and_negative_multi_section_pictures() {
    assert_eq!(parse_cell_number("(100)"), Some(-100.0));
    assert_eq!(parse_cell_number("-$20.50"), Some(-20.5));
    assert_eq!(parse_cell_number("$-20.50"), Some(-20.5));
    assert_eq!(parse_cell_number("12.5%"), Some(0.125));
    assert_eq!(parse_cell_number("(12.5%)"), Some(-0.125));
    assert_eq!(parse_cell_number("1,234.56"), Some(1234.56));
    assert_eq!(parse_cell_number("+42"), Some(42.0));
    assert_eq!(parse_cell_number("\u{00a0}42\u{00a0}"), Some(42.0));

    for invalid in [
        "",
        "   ",
        "abc",
        "1,23",
        "12,34,56",
        ",123",
        "123,",
        "1.2.3",
        "1,234.5,6",
    ] {
        assert_eq!(parse_cell_number(invalid), None, "input `{invalid}`");
    }

    assert_eq!(
        format_formula_number(-1234.5, Some("$#,##0.00;($#,##0.00)")),
        "($1,234.50)"
    );
    assert_eq!(
        format_formula_number(1234.5, Some("$#,##0.00;($#,##0.00)")),
        "$1,234.50"
    );
    assert_eq!(
        format_formula_number(-0.001, Some("$#,##0.00;($#,##0.00)")),
        "$0.00"
    );
    assert_eq!(
        format_formula_number(0.0, Some("#,##0.00;(#,##0.00);0.0")),
        "0.0"
    );
    assert_eq!(format_formula_number(-42.0, Some("$#,##0.00")), "-$42.00");
    assert_eq!(format_formula_number(0.5, Some("#.00")), ".50");
    assert_eq!(format_formula_number(0.0000001, Some("General")), "0");
}

#[test]
fn format_with_picture_supports_locale_decimal_and_grouping_separators() {
    assert_eq!(format_formula_number(1234.5, Some("#.##0,00")), "1.234,50");
    assert_eq!(
        format_formula_number(1234.5, Some("#.##0,00 €")),
        "1.234,50 €"
    );
    assert_eq!(
        format_formula_number(-1234.5, Some("# ##0,00 ₽")),
        "-1 234,50 ₽"
    );
    assert_eq!(
        format_formula_number(1234.5, Some("R$ #.##0,00")),
        "R$ 1.234,50"
    );
    assert_eq!(format_formula_number(0.25, Some("0,00%")), "25,00%");
    assert_eq!(format_formula_number(1234.5, Some("#.##0")), "1.235");
    assert_eq!(format_formula_number(1234.5, Some("# ##0")), "1 235");
    assert_eq!(format_formula_number(1234.5, Some("¥#,##0")), "¥1,235");
    assert_eq!(format_formula_number(0.5, Some("#,00")), ",50");
    assert_eq!(
        format_formula_number(-1234.5, Some("#.##0,00;(#.##0,00)")),
        "(1.234,50)"
    );
    assert_eq!(
        format_formula_number(1234.5, Some("#\u{00a0}##0,00")),
        "1\u{00a0}234,50"
    );
}

#[test]
fn syntax_switches_and_grid_metadata_edge_cases() {
    assert!(is_allowed_formula_instruction(
        r#"=SUM(A1:B2) \* MERGEFORMAT \# "$#,##0.00""#
    ));
    assert_eq!(
        strip_formula_picture(r#"=SUM(A1:B2) \# "0.00" \* MERGEFORMAT"#),
        "=SUM(A1:B2)"
    );
    assert_eq!(
        extract_formula_picture(r#"=SUM(A1:B2) \# "$#,##0.00" \* ARABIC"#),
        Some("$#,##0.00".to_owned())
    );

    for bad in [
        "=SUM()",
        "=ROUND(1)",
        "=ABS(ABOVE)",
        "=ABOVE",
        "=ABOVE + 1",
        "=A1:2",
        "=A0",
        "=AAA1",
        r#"=1 \# """#,
        r#"=1 \# "unclosed"#,
        r"=1 \* BOGUS",
        "=1\n+2",
    ] {
        assert!(
            !is_allowed_formula_instruction(bad),
            "expected reject `{bad}`"
        );
    }

    let grid = grid_from_tbl_xml(
        r#"<w:tblGrid><w:gridCol w:w="2000"/></w:tblGrid>
               <w:tr><w:tc><w:p><w:fldSimple w:instr="=1+2 \# &quot;0.00&quot;"><w:r><w:t>3.00</w:t></w:r></w:fldSimple></w:p></w:tc></w:tr>"#,
    );
    assert_eq!(
        grid.cell_formula(0, 0),
        Some((r#"=1+2 \# "0.00""#, Some("0.00")))
    );
    assert_eq!(grid.cell_formula(5, 5), None);
}
