use super::*;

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
