use super::*;

#[test]
fn captions_table_of_figures_and_cross_references_settle_across_pages() {
    assert_caption_tof_parsing();

    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p>
                    <w:r><w:fldChar w:fldCharType="begin"/></w:r>
                    <w:r><w:instrText xml:space="preserve"> TOC \h \z \c "Figure" </w:instrText></w:r>
                    <w:r><w:fldChar w:fldCharType="separate"/></w:r>
                    <w:r><w:fldChar w:fldCharType="end"/></w:r>
                </w:p>
                <w:p>
                    <w:r><w:t>Forward ref: </w:t></w:r>
                    <w:fldSimple w:instr="REF _RefFig2 \h"><w:r><w:t>?</w:t></w:r></w:fldSimple>
                    <w:r><w:t> | </w:t></w:r>
                    <w:fldSimple w:instr="PAGEREF _RefFig2 \h"><w:r><w:t>0</w:t></w:r></w:fldSimple>
                    <w:r><w:t> | </w:t></w:r>
                    <w:fldSimple w:instr="REF _RefFig2 \p"><w:r><w:t>?</w:t></w:r></w:fldSimple>
                </w:p>
                <w:p><w:pPr><w:pStyle w:val="Caption"/></w:pPr>
                    <w:bookmarkStart w:id="1" w:name="_RefFig1"/>
                    <w:r><w:t xml:space="preserve">Figure </w:t></w:r>
                    <w:fldSimple w:instr="SEQ Figure \* ARABIC"><w:r><w:t>0</w:t></w:r></w:fldSimple>
                    <w:r><w:t>: Overview</w:t></w:r>
                    <w:bookmarkEnd w:id="1"/>
                </w:p>
                <w:p><w:r><w:br w:type="page"/></w:r></w:p>
                <w:p><w:pPr><w:pStyle w:val="Caption"/></w:pPr>
                    <w:bookmarkStart w:id="2" w:name="_RefFig2"/>
                    <w:r><w:t xml:space="preserve">Figure </w:t></w:r>
                    <w:fldSimple w:instr="SEQ Figure \* ARABIC"><w:r><w:t>0</w:t></w:r></w:fldSimple>
                    <w:r><w:t>: Pipeline</w:t></w:r>
                    <w:bookmarkEnd w:id="2"/>
                </w:p>
                <w:p>
                    <w:r><w:t>Backward pos: </w:t></w:r>
                    <w:fldSimple w:instr="REF _RefFig1 \p \h"><w:r><w:t>?</w:t></w:r></w:fldSimple>
                </w:p>
            </w:body></w:document>"#
    );
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}">
                <w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:sz w:val="22"/></w:rPr></w:style>
                <w:style w:type="paragraph" w:styleId="Caption"><w:name w:val="caption"/><w:basedOn w:val="Normal"/></w:style>
                <w:style w:type="paragraph" w:styleId="TableOfFigures"><w:name w:val="table of figures"/><w:basedOn w:val="Normal"/></w:style>
            </w:styles>"#
    );
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let pkg = build_test_pkg(&doc, &styles, &settings, None, None);
    let measurer = bundled_measurer();
    let layout =
        crate::layout_document_full(&pkg, &measurer, None, &crate::LayoutOptions::default())
            .expect("caption/tof/ref layout");

    assert_caption_entries_and_tof(&layout);
    assert_caption_ref_positions(&layout);
}

#[test]
fn caption_tof_omit_label_styleref_pageref_p_and_ref_cycle_safety() {
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}">
                <w:body>
                    <w:p>
                        <w:r><w:fldChar w:fldCharType="begin"/></w:r>
                        <w:r><w:instrText xml:space="preserve"> TOC \h \z \a "Figure" </w:instrText></w:r>
                        <w:r><w:fldChar w:fldCharType="separate"/></w:r>
                        <w:r><w:fldChar w:fldCharType="end"/></w:r>
                    </w:p>
                    <w:p>
                        <w:pPr><w:pStyle w:val="Heading1"/><w:numPr><w:ilvl w:val="0"/><w:numId w:val="1"/></w:numPr></w:pPr>
                        <w:r><w:t>Methods</w:t></w:r>
                    </w:p>
                    <w:p>
                        <w:pPr><w:pStyle w:val="Caption"/></w:pPr>
                        <w:bookmarkStart w:id="10" w:name="_RefCap1"/>
                        <w:r><w:t xml:space="preserve">Figure </w:t></w:r>
                        <w:fldSimple w:instr="STYLEREF 1 \s"><w:r><w:t>0</w:t></w:r></w:fldSimple>
                        <w:r><w:t>-</w:t></w:r>
                        <w:fldSimple w:instr="SEQ Figure \* ARABIC"><w:r><w:t>0</w:t></w:r></w:fldSimple>
                        <w:r><w:t>: Model</w:t></w:r>
                        <w:bookmarkEnd w:id="10"/>
                    </w:p>
                    <w:p><w:r><w:br w:type="page"/></w:r></w:p>
                    <w:p>
                        <w:r><w:t>PageRef back: </w:t></w:r>
                        <w:fldSimple w:instr="PAGEREF _RefCap1 \p"><w:r><w:t>0</w:t></w:r></w:fldSimple>
                    </w:p>
                    <w:p>
                        <w:bookmarkStart w:id="11" w:name="_RefCycA"/>
                        <w:r><w:t>LONG_PREFIX_A=</w:t></w:r>
                        <w:fldSimple w:instr="REF _RefCycB"><w:r><w:t>SAFE_A</w:t></w:r></w:fldSimple>
                        <w:bookmarkEnd w:id="11"/>
                    </w:p>
                    <w:p>
                        <w:bookmarkStart w:id="12" w:name="_RefCycB"/>
                        <w:r><w:t>LONG_PREFIX_B=</w:t></w:r>
                        <w:fldSimple w:instr="REF _RefCycA"><w:r><w:t>SAFE_B</w:t></w:r></w:fldSimple>
                        <w:bookmarkEnd w:id="12"/>
                    </w:p>
                    <w:p>
                        <w:bookmarkStart w:id="13" w:name="_RefSelf"/>
                        <w:r><w:t>LONG_PREFIX_S=</w:t></w:r>
                        <w:fldSimple w:instr="REF _RefSelf"><w:r><w:t>SAFE_S</w:t></w:r></w:fldSimple>
                        <w:bookmarkEnd w:id="13"/>
                    </w:p>
                </w:body>
            </w:document>"#
    );
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}">
                <w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:sz w:val="22"/></w:rPr></w:style>
                <w:style w:type="paragraph" w:styleId="Heading1"><w:name w:val="heading 1"/><w:basedOn w:val="Normal"/></w:style>
                <w:style w:type="paragraph" w:styleId="Caption"><w:name w:val="caption"/><w:basedOn w:val="Normal"/></w:style>
                <w:style w:type="paragraph" w:styleId="TableOfFigures"><w:name w:val="table of figures"/><w:basedOn w:val="Normal"/></w:style>
            </w:styles>"#
    );
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let numbering = format!(
        r#"<w:numbering xmlns:w="{WML_NS}">
                <w:abstractNum w:abstractNumId="1">
                    <w:lvl w:ilvl="0">
                        <w:start w:val="2"/>
                        <w:numFmt w:val="decimal"/>
                        <w:lvlText w:val="%1."/>
                    </w:lvl>
                </w:abstractNum>
                <w:num w:numId="1"><w:abstractNumId w:val="1"/></w:num>
            </w:numbering>"#
    );
    let pkg = build_test_pkg(&doc, &styles, &settings, None, Some(&numbering));
    let measurer = bundled_measurer();
    let layout =
        crate::layout_document_full(&pkg, &measurer, None, &crate::LayoutOptions::default())
            .expect("layout succeeds without infinite cycle");

    assert_eq!(layout.caption_entries.len(), 1);
    assert_eq!(layout.caption_entries[0].text, "Figure 2-1: Model");

    let p0_paras = collect_paragraphs(&layout, 0);
    // TOF \a "Figure" strips the leading "Figure 2-1: " and leaves only "Model".
    assert_eq!(p0_paras[0].style_id.as_deref(), Some("TableOfFigures"));
    assert_eq!(p0_paras[0].lines[0].runs[0].glyphs.len(), "Model".len());
    assert_eq!(p0_paras[0].lines[0].runs[1].glyphs.len(), "1".len());

    // Caption paragraph has STYLEREF 1 \s ("2") and SEQ Figure ("1").
    let cap_fields: Vec<_> = p0_paras[2].lines[0]
        .runs
        .iter()
        .filter(|r| r.kind == crate::PositionedRunKind::FieldResult)
        .collect();
    assert_eq!(cap_fields.len(), 2);
    assert_eq!(cap_fields[0].glyphs.len(), 1);
    assert_eq!(cap_fields[1].glyphs.len(), 1);
    assert_ne!(
        cap_fields[0].glyphs[0].glyph_id,
        cap_fields[1].glyphs[0].glyph_id
    );

    let p1_paras = collect_paragraphs(&layout, 1);
    let pageref_runs: Vec<_> = p1_paras[0].lines[0]
        .runs
        .iter()
        .filter(|r| r.kind == crate::PositionedRunKind::FieldResult)
        .collect();
    assert_eq!(pageref_runs.len(), 1);
    assert_eq!(pageref_runs[0].glyphs.len(), "above".len());

    // Cyclic REF bookmarks stay blocked at placeholder text without expanding partner/self bookmarks.
    assert_eq!(
        layout.bookmarks.get("_RefCycA").map(|b| b.text.as_str()),
        Some("LONG_PREFIX_A=SAFE_A")
    );
    assert_eq!(
        layout.bookmarks.get("_RefCycB").map(|b| b.text.as_str()),
        Some("LONG_PREFIX_B=SAFE_B")
    );
    assert_eq!(
        layout.bookmarks.get("_RefSelf").map(|b| b.text.as_str()),
        Some("LONG_PREFIX_S=SAFE_S")
    );
    for cyc_para in &p1_paras[1..=3] {
        let cyc_fields: Vec<_> = cyc_para.lines[0]
            .runs
            .iter()
            .filter(|r| r.kind == crate::PositionedRunKind::FieldResult)
            .collect();
        assert_eq!(cyc_fields.len(), 0);
    }
}

#[test]
fn right_tab_stop_past_margin_clamps_to_column_right_and_stays_single_line() {
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p>
                    <w:pPr><w:tabs><w:tab w:val="right" w:leader="dot" w:pos="10456"/></w:tabs></w:pPr>
                    <w:r><w:t>Purpose</w:t><w:tab/><w:t>4</w:t></w:r>
                </w:p>
                <w:sectPr>
                    <w:pgSz w:w="11906" w:h="16838"/>
                    <w:pgMar w:top="1701" w:right="1134" w:bottom="1701" w:left="1134" w:header="708" w:footer="427" w:gutter="0"/>
                </w:sectPr>
            </w:body></w:document>"#
    );
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}">
                <w:style w:type="paragraph" w:default="1" w:styleId="Normal">
                    <w:rPr><w:rFonts w:ascii="Arial" w:hAnsi="Arial"/><w:sz w:val="22"/></w:rPr>
                </w:style>
            </w:styles>"#
    );
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let pkg = build_test_pkg(&doc, &styles, &settings, None, None);
    let measurer = bundled_measurer();
    let layout =
        crate::layout_document_full(&pkg, &measurer, None, &crate::LayoutOptions::default())
            .expect("clamped right tab layout");
    let col = &layout.pages[0].columns[0];
    let ps = collect_paragraphs(&layout, 0);
    assert_eq!(ps.len(), 1);
    assert_eq!(ps[0].lines.len(), 1, "right tab past margin must not wrap");
    let line = &ps[0].lines[0];
    let pg_run = line.runs.last().expect("page number run");
    assert!(
        (pg_run.x_pt + pg_run.width_pt - col.rect.x1).abs() < 1.0,
        "trailing run right edge {} should clamp to col right {}",
        pg_run.x_pt + pg_run.width_pt,
        col.rect.x1
    );
    assert_eq!(line.tab_leaders.len(), 1);
    assert!(line.tab_leaders[0].rect.x1 <= col.rect.x1 + 1e-3);
}

#[test]
fn style_all_caps_shapes_uppercase_glyphs_while_preserving_utf16_len() {
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p><w:pPr><w:pStyle w:val="CapsPara"/></w:pPr><w:r><w:t>Introduction</w:t></w:r></w:p>
                <w:p><w:r><w:t>INTRODUCTION</w:t></w:r></w:p>
            </w:body></w:document>"#
    );
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}">
                <w:style w:type="paragraph" w:default="1" w:styleId="Normal">
                    <w:rPr><w:rFonts w:ascii="Arial" w:hAnsi="Arial"/><w:sz w:val="24"/></w:rPr>
                </w:style>
                <w:style w:type="paragraph" w:styleId="CapsPara">
                    <w:basedOn w:val="Normal"/>
                    <w:rPr><w:caps/></w:rPr>
                </w:style>
            </w:styles>"#
    );
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let pkg = build_test_pkg(&doc, &styles, &settings, None, None);
    let measurer = bundled_measurer();
    let layout =
        crate::layout_document_full(&pkg, &measurer, None, &crate::LayoutOptions::default())
            .expect("caps layout");
    let ps = collect_paragraphs(&layout, 0);
    assert_eq!(ps.len(), 2);
    assert_eq!(ps[0].utf16_len, 12);
    let caps_run = &ps[0].lines[0].runs[0];
    let upper_run = &ps[1].lines[0].runs[0];
    assert_eq!(caps_run.glyphs.len(), upper_run.glyphs.len());
    assert!((caps_run.width_pt - upper_run.width_pt).abs() < 1e-6);
    for (a, b) in caps_run.glyphs.iter().zip(upper_run.glyphs.iter()) {
        assert_eq!(a.glyph_id, b.glyph_id);
    }
}

#[test]
fn numbered_toc_preserves_numbers_cached_tabs_caps_and_clamped_right_leader() {
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:sdt>
                    <w:sdtPr><w:docPartObj><w:docPartGallery w:val="Table of Contents"/></w:docPartObj></w:sdtPr>
                    <w:sdtContent>
                        <w:p>
                            <w:pPr>
                                <w:pStyle w:val="TOC1"/>
                                <w:tabs>
                                    <w:tab w:val="left" w:pos="480"/>
                                    <w:tab w:val="right" w:leader="dot" w:pos="9628"/>
                                </w:tabs>
                            </w:pPr>
                            <w:r><w:fldChar w:fldCharType="begin"/></w:r>
                            <w:r><w:instrText xml:space="preserve"> TOC \o "1-2" \h \z \u </w:instrText></w:r>
                            <w:r><w:fldChar w:fldCharType="separate"/></w:r>
                            <w:r><w:t>stale</w:t></w:r>
                        </w:p>
                        <w:p>
                            <w:pPr><w:pStyle w:val="TOC2"/></w:pPr>
                            <w:r><w:t>stale sub</w:t></w:r>
                            <w:r><w:fldChar w:fldCharType="end"/></w:r>
                        </w:p>
                    </w:sdtContent>
                </w:sdt>
                <w:p><w:r><w:br w:type="page"/></w:r></w:p>
                <w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:t>Introduction</w:t></w:r></w:p>
                <w:p><w:pPr><w:pStyle w:val="Heading2"/></w:pPr><w:r><w:t>Purpose</w:t></w:r></w:p>
                <w:p><w:pPr><w:pStyle w:val="Heading2"/></w:pPr><w:r><w:t>Document Scope</w:t></w:r></w:p>
                <w:p><w:r><w:rPr><w:b/></w:rPr><w:t>INTRODUCTION</w:t></w:r></w:p>
                <w:sectPr>
                    <w:pgSz w:w="11906" w:h="16838"/>
                    <w:pgMar w:top="1701" w:right="1134" w:bottom="1701" w:left="1134" w:header="708" w:footer="427" w:gutter="0"/>
                </w:sectPr>
            </w:body></w:document>"#
    );
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}">
                <w:style w:type="paragraph" w:default="1" w:styleId="Normal">
                    <w:rPr><w:rFonts w:ascii="Arial" w:hAnsi="Arial"/><w:sz w:val="22"/></w:rPr>
                </w:style>
                <w:style w:type="paragraph" w:styleId="Heading1">
                    <w:name w:val="heading 1"/>
                    <w:basedOn w:val="Normal"/>
                    <w:pPr><w:numPr><w:ilvl w:val="0"/><w:numId w:val="1"/></w:numPr><w:outlineLvl w:val="0"/></w:pPr>
                    <w:rPr><w:b/><w:caps/><w:sz w:val="32"/></w:rPr>
                </w:style>
                <w:style w:type="paragraph" w:styleId="Heading2">
                    <w:name w:val="heading 2"/>
                    <w:basedOn w:val="Normal"/>
                    <w:pPr><w:numPr><w:ilvl w:val="1"/><w:numId w:val="1"/></w:numPr><w:outlineLvl w:val="1"/></w:pPr>
                    <w:rPr><w:b/><w:sz w:val="28"/></w:rPr>
                </w:style>
                <w:style w:type="paragraph" w:styleId="TOC1">
                    <w:name w:val="toc 1"/>
                    <w:basedOn w:val="Normal"/>
                    <w:rPr><w:b/><w:caps/></w:rPr>
                </w:style>
                <w:style w:type="paragraph" w:styleId="TOC2">
                    <w:name w:val="toc 2"/>
                    <w:basedOn w:val="Normal"/>
                    <w:pPr>
                        <w:tabs>
                            <w:tab w:val="left" w:pos="960"/>
                            <w:tab w:val="right" w:leader="dot" w:pos="10456"/>
                        </w:tabs>
                        <w:ind w:left="240"/>
                    </w:pPr>
                </w:style>
            </w:styles>"#
    );
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let numbering = format!(
        r#"<w:numbering xmlns:w="{WML_NS}">
                <w:abstractNum w:abstractNumId="0">
                    <w:multiLevelType w:val="multilevel"/>
                    <w:lvl w:ilvl="0"><w:start w:val="1"/><w:numFmt w:val="decimal"/><w:lvlText w:val="%1"/></w:lvl>
                    <w:lvl w:ilvl="1"><w:start w:val="1"/><w:numFmt w:val="decimal"/><w:lvlText w:val="%1.%2"/></w:lvl>
                </w:abstractNum>
                <w:num w:numId="1"><w:abstractNumId w:val="0"/></w:num>
            </w:numbering>"#
    );
    let pkg = build_test_pkg(&doc, &styles, &settings, None, Some(&numbering));
    let measurer = bundled_measurer();
    let layout =
        crate::layout_document_full(&pkg, &measurer, None, &crate::LayoutOptions::default())
            .expect("numbered TOC layout");

    assert_eq!(layout.toc_entries.len(), 3);
    assert_eq!(layout.toc_entries[0].number_prefix.as_deref(), Some("1"));
    assert_eq!(layout.toc_entries[1].number_prefix.as_deref(), Some("1.1"));
    assert_eq!(layout.toc_entries[2].number_prefix.as_deref(), Some("1.2"));

    let col = &layout.pages[0].columns[0];
    let col_left = col.rect.x0;
    let col_right = col.rect.x1;
    let p0_paras = collect_paragraphs(&layout, 0);
    assert!(p0_paras.len() >= 3);

    // TOC1 row: "1" \t "INTRODUCTION" \t "2", single line, uppercase glyphs, title at +24pt (480 twips).
    let toc1 = p0_paras[0];
    assert_eq!(toc1.lines.len(), 1, "TOC1 wrapped");
    let l1 = &toc1.lines[0];
    assert_eq!(l1.runs.len(), 3);
    assert_eq!(l1.runs[0].glyphs.len(), 1);
    assert!((l1.runs[0].x_pt - col_left).abs() < 1e-3);
    assert!((l1.runs[1].x_pt - (col_left + 24.0)).abs() < 1e-3);
    assert_eq!(l1.runs[1].glyphs.len(), "INTRODUCTION".len());
    assert_eq!(l1.tab_leaders.len(), 1);

    // Compare TOC1 title glyphs with an explicit bold-uppercase reference run on page 2.
    let p1_paras = collect_paragraphs(&layout, 1);
    let ref_upper = &p1_paras.last().expect("ref upper").lines[0].runs[0];
    for (a, b) in l1.runs[1].glyphs.iter().zip(ref_upper.glyphs.iter()) {
        assert_eq!(a.glyph_id, b.glyph_id);
    }

    // TOC2 rows: "1.1" at +12pt (ind left=240), "Purpose" at +48pt (left@960), dot leader <= col_right, page flush right.
    for toc2 in &p0_paras[1..=2] {
        assert_eq!(toc2.lines.len(), 1, "TOC2 wrapped onto extra line");
        let l2 = &toc2.lines[0];
        assert_eq!(l2.runs.len(), 3);
        assert!((l2.runs[0].x_pt - (col_left + 12.0)).abs() < 1e-3);
        assert!((l2.runs[1].x_pt - (col_left + 48.0)).abs() < 1e-3);
        let pg_run = &l2.runs[2];
        assert!((pg_run.x_pt + pg_run.width_pt - col_right).abs() < 1.0);
        assert_eq!(l2.tab_leaders.len(), 1);
        assert!(l2.tab_leaders[0].rect.x1 <= col_right + 1e-3);
    }
}

#[test]
fn toc_edge_cases_uncached_numbered_unnumbered_with_left_tab_and_bulleted_heading() {
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p>
                    <w:r><w:fldChar w:fldCharType="begin"/></w:r>
                    <w:r><w:instrText xml:space="preserve"> TOC \o "1-2" \h \z \u </w:instrText></w:r>
                    <w:r><w:fldChar w:fldCharType="separate"/></w:r>
                    <w:r><w:fldChar w:fldCharType="end"/></w:r>
                </w:p>
                <w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:t>Numbered Uncached</w:t></w:r></w:p>
                <w:p><w:pPr><w:pStyle w:val="Heading2Plain"/></w:pPr><w:r><w:t>AI</w:t></w:r></w:p>
                <w:p><w:pPr><w:pStyle w:val="Heading2Bullet"/></w:pPr><w:r><w:t>Bulleted</w:t></w:r></w:p>
            </w:body></w:document>"#
    );
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}">
                <w:style w:type="paragraph" w:default="1" w:styleId="Normal">
                    <w:rPr><w:rFonts w:ascii="Calibri" w:hAnsi="Calibri"/><w:sz w:val="22"/></w:rPr>
                </w:style>
                <w:style w:type="paragraph" w:styleId="Heading1">
                    <w:name w:val="heading 1"/>
                    <w:basedOn w:val="Normal"/>
                    <w:pPr><w:numPr><w:ilvl w:val="0"/><w:numId w:val="1"/></w:numPr><w:outlineLvl w:val="0"/></w:pPr>
                </w:style>
                <w:style w:type="paragraph" w:styleId="Heading2Plain">
                    <w:basedOn w:val="Normal"/>
                    <w:pPr><w:outlineLvl w:val="1"/></w:pPr>
                </w:style>
                <w:style w:type="paragraph" w:styleId="Heading2Bullet">
                    <w:basedOn w:val="Normal"/>
                    <w:pPr><w:numPr><w:ilvl w:val="0"/><w:numId w:val="2"/></w:numPr><w:outlineLvl w:val="1"/></w:pPr>
                </w:style>
                <w:style w:type="paragraph" w:styleId="TOC1">
                    <w:name w:val="toc 1"/>
                    <w:basedOn w:val="Normal"/>
                </w:style>
                <w:style w:type="paragraph" w:styleId="TOC2">
                    <w:name w:val="toc 2"/>
                    <w:basedOn w:val="Normal"/>
                    <w:pPr>
                        <w:tabs>
                            <w:tab w:val="left" w:pos="960"/>
                            <w:tab w:val="right" w:leader="dot" w:pos="10456"/>
                        </w:tabs>
                        <w:ind w:left="240"/>
                    </w:pPr>
                </w:style>
            </w:styles>"#
    );
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let numbering = format!(
        r#"<w:numbering xmlns:w="{WML_NS}">
                <w:abstractNum w:abstractNumId="0">
                    <w:lvl w:ilvl="0"><w:start w:val="1"/><w:numFmt w:val="decimal"/><w:lvlText w:val="%1"/></w:lvl>
                </w:abstractNum>
                <w:abstractNum w:abstractNumId="1">
                    <w:lvl w:ilvl="0"><w:start w:val="1"/><w:numFmt w:val="bullet"/><w:lvlText w:val="•"/></w:lvl>
                </w:abstractNum>
                <w:num w:numId="1"><w:abstractNumId w:val="0"/></w:num>
                <w:num w:numId="2"><w:abstractNumId w:val="1"/></w:num>
            </w:numbering>"#
    );
    let pkg = build_test_pkg(&doc, &styles, &settings, None, Some(&numbering));
    let measurer = bundled_measurer();
    let layout =
        crate::layout_document_full(&pkg, &measurer, None, &crate::LayoutOptions::default())
            .expect("toc edge cases");

    assert_eq!(layout.toc_entries.len(), 3);
    assert_eq!(layout.toc_entries[0].number_prefix.as_deref(), Some("1"));
    assert_eq!(layout.toc_entries[1].number_prefix, None);
    assert_eq!(layout.toc_entries[2].number_prefix, None);

    let col = &layout.pages[0].columns[0];
    let ps = collect_paragraphs(&layout, 0);
    // Uncached TOC1 with numbered heading synthesizes left tab + right dot leader on 1 line.
    assert_eq!(ps[0].lines.len(), 1);
    assert_eq!(ps[0].lines[0].runs.len(), 3);
    assert_eq!(ps[0].lines[0].tab_leaders.len(), 1);

    // Short unnumbered "AI" and bulleted "Bulleted" skip leading left tab and flush page right.
    for row in &ps[1..=2] {
        assert_eq!(row.lines.len(), 1);
        assert_eq!(row.lines[0].runs.len(), 2);
        assert_eq!(row.lines[0].tab_leaders.len(), 1);
        let pg = &row.lines[0].runs[1];
        assert!((pg.x_pt + pg.width_pt - col.rect.x1).abs() < 1.0);
    }
}

#[test]
fn cached_toc_preserves_direct_ppr_rpr_font_size() {
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p>
                    <w:pPr>
                        <w:pStyle w:val="TOC1"/>
                        <w:rPr><w:sz w:val="22"/><w:szCs w:val="22"/></w:rPr>
                    </w:pPr>
                    <w:r><w:fldChar w:fldCharType="begin"/></w:r>
                    <w:r><w:instrText xml:space="preserve"> TOC \o "1-1" \h \z \u </w:instrText></w:r>
                    <w:r><w:fldChar w:fldCharType="separate"/></w:r>
                    <w:r><w:t>stale</w:t><w:fldChar w:fldCharType="end"/></w:r>
                </w:p>
                <w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:t>Alpha</w:t></w:r></w:p>
            </w:body></w:document>"#
    );
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}">
                <w:style w:type="paragraph" w:default="1" w:styleId="Normal">
                    <w:rPr><w:rFonts w:ascii="Calibri" w:hAnsi="Calibri"/><w:sz w:val="24"/></w:rPr>
                </w:style>
                <w:style w:type="paragraph" w:styleId="Heading1">
                    <w:name w:val="heading 1"/>
                    <w:basedOn w:val="Normal"/>
                    <w:pPr><w:outlineLvl w:val="0"/></w:pPr>
                    <w:rPr><w:b/><w:sz w:val="28"/></w:rPr>
                </w:style>
                <w:style w:type="paragraph" w:styleId="TOC1">
                    <w:name w:val="toc 1"/>
                    <w:basedOn w:val="Normal"/>
                </w:style>
            </w:styles>"#
    );
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let pkg = build_test_pkg(&doc, &styles, &settings, None, None);
    let measurer = bundled_measurer();
    let layout =
        crate::layout_document_full(&pkg, &measurer, None, &crate::LayoutOptions::default())
            .expect("cached toc rPr size");
    let ps = collect_paragraphs(&layout, 0);
    assert!(!ps.is_empty());
    assert!(!ps[0].lines.is_empty());
    for run in ps[0].lines[0].runs.iter() {
        assert!(
            (run.font_size_pt - 11.0).abs() < 1e-4,
            "expected cached TOC1 pPr/rPr 11pt, got {}",
            run.font_size_pt
        );
    }
}

#[test]
fn positional_tab_aligns_right_center_and_dot_leader() {
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p>
                    <w:r><w:t>Left</w:t></w:r>
                    <w:r><w:ptab w:relativeTo="margin" w:alignment="right" w:leader="dot"/></w:r>
                    <w:r><w:t>RightEdge</w:t></w:r>
                </w:p>
                <w:p>
                    <w:pPr><w:ind w:left="720" w:right="720"/></w:pPr>
                    <w:r><w:ptab w:relativeTo="indent" w:alignment="center" w:leader="none"/></w:r>
                    <w:r><w:t>Centered</w:t></w:r>
                </w:p>
                <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
            </w:body></w:document>"#
    );
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}">
                <w:style w:type="paragraph" w:default="1" w:styleId="Normal">
                    <w:rPr><w:rFonts w:ascii="Calibri" w:hAnsi="Calibri"/><w:sz w:val="22"/></w:rPr>
                </w:style>
            </w:styles>"#
    );
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let pkg = build_test_pkg(&doc, &styles, &settings, None, None);
    let measurer = bundled_measurer();
    let layout =
        crate::layout_document_full(&pkg, &measurer, None, &crate::LayoutOptions::default())
            .expect("ptab layout");
    let ps = collect_paragraphs(&layout, 0);
    assert_eq!(ps.len(), 2);

    // Paragraph 0: margin width = (12240 - 2880)/20 = 468pt; right margin x = 72 + 468 = 540pt.
    let l0 = &ps[0].lines[0];
    let right_run = l0.runs.last().expect("right run");
    let right_end_x = right_run.x_pt + right_run.width_pt;
    assert!(
        (right_end_x - 540.0).abs() < 2.0,
        "expected right-aligned ptab end near 540pt, got {right_end_x}"
    );
    assert!(
        !l0.tab_leaders.is_empty() && l0.tab_leaders[0].leader == crate::TabStopLeader::Dot,
        "expected dot leader on ptab"
    );

    // Paragraph 1: centered relativeTo indent (col center is 72 + 234 = 306pt).
    let l1 = &ps[1].lines[0];
    let center_run = l1.runs.last().expect("center run");
    let mid_x = center_run.x_pt + center_run.width_pt * 0.5;
    assert!(
        (mid_x - 306.0).abs() < 2.0,
        "expected center-aligned ptab midpoint near 306pt, got {mid_x}"
    );
}

#[test]
fn empty_synthesized_toc_preserves_cached_entries_when_no_headings_match() {
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}">
                <w:style w:type="paragraph" w:default="1" w:styleId="Normal">
                    <w:rPr><w:rFonts w:ascii="Calibri" w:hAnsi="Calibri"/><w:sz w:val="22"/></w:rPr>
                </w:style>
                <w:style w:type="paragraph" w:styleId="TOC1">
                    <w:name w:val="toc 1"/>
                    <w:basedOn w:val="Normal"/>
                </w:style>
            </w:styles>"#
    );
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let measurer = bundled_measurer();

    // Multi-paragraph TOC with cached text and zero headings in the document.
    let doc_multi = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p>
                    <w:r><w:fldChar w:fldCharType="begin"/></w:r>
                    <w:r><w:instrText xml:space="preserve"> TOC \o "1-3" \h \z \u </w:instrText></w:r>
                    <w:r><w:fldChar w:fldCharType="separate"/></w:r>
                </w:p>
                <w:p>
                    <w:pPr><w:pStyle w:val="TOC1"/></w:pPr>
                    <w:r><w:t>Cached Appendix Entry</w:t></w:r>
                    <w:r><w:tab/></w:r>
                    <w:r><w:fldChar w:fldCharType="begin"/></w:r>
                    <w:r><w:instrText xml:space="preserve"> PAGEREF _MissingTocBm \h </w:instrText></w:r>
                    <w:r><w:fldChar w:fldCharType="separate"/></w:r>
                    <w:r><w:t>48</w:t></w:r>
                    <w:r><w:fldChar w:fldCharType="end"/></w:r>
                </w:p>
                <w:p><w:r><w:fldChar w:fldCharType="end"/></w:r></w:p>
                <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
            </w:body></w:document>"#
    );
    let pkg_multi = build_test_pkg(&doc_multi, &styles, &settings, None, None);
    let lay_multi = crate::layout_document_full(
        &pkg_multi,
        &measurer,
        None,
        &crate::LayoutOptions::default(),
    )
    .expect("cached multi-para TOC layout");
    let has_visible_run = collect_paragraphs(&lay_multi, 0)
        .iter()
        .any(|p| p.lines.iter().any(|l| !l.runs.is_empty()));
    assert!(
        has_visible_run,
        "cached TOC paragraphs must not be wiped when 0 headings match"
    );

    // Single-paragraph Table of Figures (`TOC \c "Figure"`) with cached text and 0 captions.
    let doc_tof = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p>
                    <w:r><w:fldChar w:fldCharType="begin"/></w:r>
                    <w:r><w:instrText xml:space="preserve"> TOC \h \z \c "Figure" </w:instrText></w:r>
                    <w:r><w:fldChar w:fldCharType="separate"/></w:r>
                    <w:r><w:t>Figure 1 - Cached caption</w:t></w:r>
                    <w:r><w:fldChar w:fldCharType="end"/></w:r>
                </w:p>
                <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
            </w:body></w:document>"#
    );
    let pkg_tof = build_test_pkg(&doc_tof, &styles, &settings, None, None);
    let lay_tof =
        crate::layout_document_full(&pkg_tof, &measurer, None, &crate::LayoutOptions::default())
            .expect("cached TOF layout");
    let tof_has_runs = collect_paragraphs(&lay_tof, 0)
        .iter()
        .any(|p| p.lines.iter().any(|l| !l.runs.is_empty()));
    assert!(
        tof_has_runs,
        "cached Table of Figures entry must be preserved when 0 captions exist"
    );

    // Uncached empty TOC (`separate` immediately followed by `end`) still produces 0 TOC paragraphs.
    let doc_empty = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p>
                    <w:r><w:fldChar w:fldCharType="begin"/></w:r>
                    <w:r><w:instrText xml:space="preserve"> TOC \o "1-3" </w:instrText></w:r>
                    <w:r><w:fldChar w:fldCharType="separate"/></w:r>
                    <w:r><w:fldChar w:fldCharType="end"/></w:r>
                </w:p>
                <w:p><w:r><w:t>After</w:t></w:r></w:p>
                <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
            </w:body></w:document>"#
    );
    let pkg_empty = build_test_pkg(&doc_empty, &styles, &settings, None, None);
    let lay_empty = crate::layout_document_full(
        &pkg_empty,
        &measurer,
        None,
        &crate::LayoutOptions::default(),
    )
    .expect("empty uncached TOC layout");
    assert_eq!(
        collect_paragraphs(&lay_empty, 0).len(),
        1,
        "uncached empty TOC must not emit a spurious blank paragraph"
    );
}
