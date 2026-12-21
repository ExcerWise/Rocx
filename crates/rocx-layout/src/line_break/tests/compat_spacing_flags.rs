use super::*;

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

    assert!(super::super::clear_warm_page_fn_state(&mut fn_neg, 0));
    assert!(!fn_neg.col_reserves_pt.contains_key(&(0, 0)));
    assert!(!fn_neg.col_reserves_pt.contains_key(&(0, 1)));
    assert!(!fn_neg.col_max_body_y_pt.contains_key(&(0, 0)));
    assert!(!super::super::clear_warm_page_fn_state(&mut fn_neg, 0));

    super::super::prune_stale_warm_fn_pages(&mut fn_neg, 2);
    assert!(fn_neg.page_reserves_pt.contains_key(&1));
    assert!(!fn_neg.col_reserves_pt.contains_key(&(2, 0)));
    assert!(!fn_neg.col_max_body_y_pt.contains_key(&(2, 1)));

    assert!(!super::super::clear_col_fn_state_for_page(
        &mut fn_neg,
        1,
        0
    ));
    assert!(super::super::clear_page_span_fn_state(&mut fn_neg, 1));
    assert!(fn_neg.page_reserves_pt.is_empty());
    assert!(fn_neg.page_max_body_y_pt.is_empty());
}

#[test]
fn cross_run_uax14_prevents_orphaned_closing_punct_and_keeps_parenthesized_spans_intact() {
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:rFonts w:ascii="Calibri" w:hAnsi="Calibri"/><w:sz w:val="22"/></w:rPr></w:style></w:styles>"#
    );
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let measurer = bundled_measurer();

    // Case 1: `stdio (` + `rocx-mcp` (styled) + `), exposed` — sweeping widths across the
    // exact boundary must break at `-` or before `(`, never orphaning `)` at line start or `(` at line end.
    let text1 = "Alpha beta gamma delta epsilon (rocx-mcp), exposed";
    let mut saw_hyphen_split = false;
    for pg_w in (4200..=5600).step_by(80) {
        let doc1 = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p>
                    <w:r><w:t xml:space="preserve">Alpha beta gamma delta epsilon (</w:t></w:r>
                    <w:r><w:rPr><w:b/></w:rPr><w:t>rocx-mcp</w:t></w:r>
                    <w:r><w:t xml:space="preserve">), exposed</w:t></w:r>
                </w:p>
                <w:sectPr><w:pgSz w:w="{pg_w}" w:h="7200"/><w:pgMar w:top="360" w:right="720" w:bottom="360" w:left="720"/></w:sectPr>
            </w:body></w:document>"#
        );
        let l1 = layout_document_full(
            &crate::tests::build_test_pkg(&doc1, &styles, &settings, None, None),
            &measurer,
            None,
            &LayoutOptions::default(),
        )
        .expect("layout case 1");
        let BlockBox::Paragraph(p1) = &l1.pages[0].columns[0].blocks[0] else {
            panic!("expected p1");
        };
        if p1.lines.len() >= 2 {
            let split = p1.lines[1].utf16_start as usize;
            let l1_end = text1[..split].trim_end();
            let l2_start = &text1[split..];
            assert_ne!(
                l2_start.chars().next(),
                Some(')'),
                "pg_w={pg_w}: must never orphan `)` at start of line 2 (l1=`{l1_end}`, l2=`{l2_start}`)"
            );
            assert_ne!(
                l1_end.chars().next_back(),
                Some('('),
                "pg_w={pg_w}: must never strand `(` at end of line 1 (l1=`{l1_end}`, l2=`{l2_start}`)"
            );
            if l1_end.ends_with("rocx-") && l2_start.starts_with("mcp),") {
                saw_hyphen_split = true;
            }
        }
    }
    assert!(
        saw_hyphen_split,
        "width sweep should exercise breaking `(rocx-mcp),` at the hyphen"
    );

    // Case 2: unbreakable styled word + `, world` — sweeping widths must never orphan `,`.
    let text2 = "Alpha beta gamma delta epsilon hello, world";
    for pg_w in (3800..=5200).step_by(80) {
        let doc2 = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p>
                    <w:r><w:t xml:space="preserve">Alpha beta gamma delta epsilon </w:t></w:r>
                    <w:r><w:rPr><w:b/></w:rPr><w:t>hello</w:t></w:r>
                    <w:r><w:t xml:space="preserve">, world</w:t></w:r>
                </w:p>
                <w:sectPr><w:pgSz w:w="{pg_w}" w:h="7200"/><w:pgMar w:top="360" w:right="720" w:bottom="360" w:left="720"/></w:sectPr>
            </w:body></w:document>"#
        );
        let l2 = layout_document_full(
            &crate::tests::build_test_pkg(&doc2, &styles, &settings, None, None),
            &measurer,
            None,
            &LayoutOptions::default(),
        )
        .expect("layout case 2");
        let BlockBox::Paragraph(p2) = &l2.pages[0].columns[0].blocks[0] else {
            panic!("expected p2");
        };
        if p2.lines.len() >= 2 {
            let split = p2.lines[1].utf16_start as usize;
            assert_ne!(
                text2[split..].chars().next(),
                Some(','),
                "pg_w={pg_w}: must never orphan `,` at start of line 2 (l2=`{}`)",
                &text2[split..]
            );
        }
    }
}
