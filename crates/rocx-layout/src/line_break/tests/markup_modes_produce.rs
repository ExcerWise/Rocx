use super::*;

#[test]
fn markup_modes_produce_expected_visible_runs_change_bars_and_original_properties() {
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p>
                    <w:commentRangeStart w:id="1"/>
                    <w:r><w:t xml:space="preserve">Keep </w:t></w:r>
                    <w:ins w:id="10" w:author="Alice"><w:r><w:t xml:space="preserve">added </w:t></w:r></w:ins>
                    <w:del w:id="11" w:author="Bob"><w:r><w:delText xml:space="preserve">removed </w:delText></w:r></w:del>
                    <w:r><w:rPr><w:b/><w:rPrChange w:id="12" w:author="Alice"><w:rPr/></w:rPrChange></w:rPr><w:t>styled</w:t></w:r>
                    <w:commentRangeEnd w:id="1"/>
                    <w:r><w:commentReference w:id="1"/></w:r>
                </w:p>
                <w:p><w:r><w:t>Clean</w:t></w:r></w:p>
            </w:body></w:document>"#
    );
    let comments = format!(
        r#"<w:comments xmlns:w="{WML_NS}"><w:comment w:id="1" w:author="Alice"><w:p><w:r><w:t>Check this</w:t></w:r></w:p></w:comment></w:comments>"#
    );
    let pkg = build_markup_pkg(&doc, Some(&comments));
    let measurer = bundled_measurer();

    let no_markup = layout_in_mode(&pkg, &measurer, MarkupViewMode::NoMarkup);
    let p0_no = body_paras(&no_markup)[0];
    let p1_no = body_paras(&no_markup)[1];
    assert!(no_markup.pages[0].comment_highlights.is_empty());
    assert!(no_markup.pages[0].comment_anchors.is_empty());
    assert!(no_markup.pages[0].author_colors.is_empty());
    assert!(!p0_no.lines[0].has_change_bar);
    assert_eq!(p0_no.lines[0].change_bar_author_color, None);
    assert!(
        p0_no.lines[0]
            .runs
            .iter()
            .all(|r| r.revision_decoration.is_none())
    );
    let no_bold_font = p0_no.lines[0].runs.last().expect("styled run").font_key;
    let clean_font = p1_no.lines[0].runs[0].font_key;
    assert_ne!(no_bold_font, clean_font);

    verify_all_markup_mode(&pkg, &measurer);
    verify_simple_and_original_modes(&pkg, &measurer, p0_no, clean_font);
}

#[test]
fn point_and_range_comments_both_emit_highlights_and_anchors() {
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p>
                    <w:commentRangeStart w:id="1"/>
                    <w:r><w:t xml:space="preserve">Range </w:t></w:r>
                    <w:commentRangeEnd w:id="1"/>
                    <w:r><w:commentReference w:id="1"/></w:r>
                    <w:r><w:t xml:space="preserve">and </w:t></w:r>
                    <w:commentRangeStart w:id="2"/>
                    <w:commentRangeEnd w:id="2"/>
                    <w:r><w:commentReference w:id="2"/></w:r>
                    <w:r><w:t>point</w:t></w:r>
                </w:p>
            </w:body></w:document>"#
    );
    let comments = format!(
        r#"<w:comments xmlns:w="{WML_NS}">
                <w:comment w:id="1" w:author="Alice"><w:p><w:r><w:t>Range note</w:t></w:r></w:p></w:comment>
                <w:comment w:id="2" w:author="Bob"><w:p><w:r><w:t>Point note</w:t></w:r></w:p></w:comment>
            </w:comments>"#
    );
    let pkg = build_markup_pkg(&doc, Some(&comments));
    let measurer = bundled_measurer();

    for mode in [MarkupViewMode::SimpleMarkup, MarkupViewMode::AllMarkup] {
        let layout = layout_in_mode(&pkg, &measurer, mode);
        let page = &layout.pages[0];
        for cid in ["1", "2"] {
            let hl = page
                .comment_highlights
                .iter()
                .find(|h| h.comment_id == cid)
                .unwrap_or_else(|| panic!("missing highlight for comment {cid} in {mode:?}"));
            assert!(hl.width_pt > 0.0 && hl.height_pt > 0.0);
            assert!(
                page.comment_anchors.iter().any(|a| a.comment_id == cid),
                "missing anchor for comment {cid} in {mode:?}"
            );
        }
    }

    for mode in [MarkupViewMode::NoMarkup, MarkupViewMode::Original] {
        let layout = layout_in_mode(&pkg, &measurer, mode);
        assert!(layout.pages[0].comment_highlights.is_empty());
        assert!(layout.pages[0].comment_anchors.is_empty());
    }
}

#[test]
fn all_markup_hit_test_and_caret_align_with_projected_utf16_surrogates() {
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p>
                    <w:r><w:t>😀</w:t><w:tab/></w:r>
                    <w:del w:id="1" w:author="Bob"><w:r><w:delText>old</w:delText></w:r></w:del>
                    <w:ins w:id="2" w:author="Alice"><w:r><w:t>new😀</w:t><w:br/></w:r></w:ins>
                    <w:r><w:t>end</w:t></w:r>
                </w:p>
            </w:body></w:document>"#
    );
    let pkg = build_markup_pkg(&doc, None);
    let measurer = bundled_measurer();
    let layout = layout_document_full(
        &pkg,
        &measurer,
        None,
        &LayoutOptions {
            markup_mode: MarkupViewMode::AllMarkup,
            markup_filter: MarkupFilter::default(),
            ..LayoutOptions::default()
        },
    )
    .expect("all markup layout");

    let body = pkg
        .main_part()
        .root
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("body"))
        .expect("body");
    let para_el = find_wml_child(body, "p").expect("p");
    let projected = project_paragraph_for_markup_mode(
        para_el,
        MarkupViewMode::AllMarkup,
        &MarkupFilter::default(),
    );
    assert_eq!(projected.text, "😀\toldnew😀\nend");
    let expected_len = projected.text.encode_utf16().count() as u32;

    let p = body_paras(&layout)[0];
    assert_eq!(p.utf16_len, expected_len);
    assert_eq!(p.lines.len(), 2);

    // Verify valid UTF-16 caret offsets:
    // "😀" (0..2), "\t" (2..3), "old" (3..6), "new" (6..9), "😀" (9..11), "\n" (11..12), "end" (12..15)
    let line0_offsets = [0u32, 2, 3, 6, 9, 11];
    let mut prev_x = -1.0_f64;
    for off in line0_offsets {
        let caret = caret_at(
            &layout,
            &CaretPosition {
                part_id: p.part_id.clone(),
                paragraph_id: p.paragraph_id,
                utf16_offset: off,
            },
        )
        .expect("caret on line 0");
        assert!(
            caret.x_pt >= prev_x,
            "caret X decreased at {off}: {} < {prev_x}",
            caret.x_pt
        );
        prev_x = caret.x_pt;
    }

    let caret_line1 = caret_at(
        &layout,
        &CaretPosition {
            part_id: p.part_id.clone(),
            paragraph_id: p.paragraph_id,
            utf16_offset: 12,
        },
    )
    .expect("caret on line 1");
    assert!(caret_line1.y_pt >= p.lines[1].rect.y0 - 0.1);

    // Hit-testing leading/trailing edges of surrogate emoji and runs must never land inside a surrogate pair.
    let emoji_run = &p.lines[0].runs[0];
    let emoji_mid_y = (p.lines[0].rect.y0 + p.lines[0].rect.y1) * 0.5;
    let hit_emoji_lead = hit_test(
        &layout,
        0,
        Point::new(emoji_run.x_pt + emoji_run.width_pt * 0.2, emoji_mid_y),
        HitTestScope::Body,
    )
    .expect("hit emoji lead");
    assert_eq!(hit_emoji_lead.position.utf16_offset, 0);

    let hit_emoji_trail = hit_test(
        &layout,
        0,
        Point::new(emoji_run.x_pt + emoji_run.width_pt * 0.8, emoji_mid_y),
        HitTestScope::Body,
    )
    .expect("hit emoji trail");
    assert_eq!(hit_emoji_trail.position.utf16_offset, 2);

    let del_run = p.lines[0]
        .runs
        .iter()
        .find(|r| {
            r.revision_decoration
                .is_some_and(|d| d.kind == RevisionKind::Deletion)
        })
        .expect("del run");
    let hit_del_lead = hit_test(
        &layout,
        0,
        Point::new(del_run.x_pt + 0.2, emoji_mid_y),
        HitTestScope::Body,
    )
    .expect("hit del lead");
    assert_eq!(hit_del_lead.position.utf16_offset, 3);

    let ins_run = p.lines[0]
        .runs
        .iter()
        .find(|r| {
            r.revision_decoration
                .is_some_and(|d| d.kind == RevisionKind::Insertion)
        })
        .expect("ins run");
    let ins_emoji_glyph = ins_run.glyphs.last().expect("ins emoji glyph");
    let hit_ins_emoji_trail = hit_test(
        &layout,
        0,
        Point::new(
            f64::from(ins_emoji_glyph.x_pt) + f64::from(ins_emoji_glyph.advance_pt) * 0.85,
            emoji_mid_y,
        ),
        HitTestScope::Body,
    )
    .expect("hit ins emoji trail");
    assert_eq!(hit_ins_emoji_trail.position.utf16_offset, 11);

    let end_run = &p.lines[1].runs[0];
    let line1_mid_y = (p.lines[1].rect.y0 + p.lines[1].rect.y1) * 0.5;
    let hit_end = hit_test(
        &layout,
        0,
        Point::new(end_run.x_pt + end_run.width_pt - 0.1, line1_mid_y),
        HitTestScope::Body,
    )
    .expect("hit end");
    assert_eq!(hit_end.position.utf16_offset, expected_len);
}

#[test]
fn alignments_spacing_indents_tabs_and_line_breaks_cover_edge_cases() {
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:rFonts w:ascii="Calibri" w:hAnsi="Calibri"/><w:sz w:val="22"/></w:rPr></w:style></w:styles>"#
    );
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p><w:pPr><w:jc w:val="center"/></w:pPr><w:r><w:t>Centered</w:t></w:r></w:p>
                <w:p><w:pPr><w:jc w:val="right"/></w:pPr><w:r><w:t>Right</w:t></w:r></w:p>
                <w:p><w:pPr><w:jc w:val="both"/></w:pPr><w:r><w:t>SingleTokenJustify</w:t></w:r></w:p>
                <w:p><w:pPr><w:jc w:val="distribute"/><w:spacing w:line="300" w:lineRule="exact"/></w:pPr><w:r><w:t>Distribute spacing text</w:t></w:r></w:p>
                <w:p><w:pPr><w:spacing w:line="400" w:lineRule="atLeast"/><w:ind w:left="99999" w:right="99999" w:hanging="720"/></w:pPr><w:r><w:t>Extreme indent fallback</w:t></w:r></w:p>
                <w:p><w:pPr><w:tabs>
                    <w:tab w:val="left" w:pos="720" w:leader="dot"/>
                    <w:tab w:val="center" w:pos="2160" w:leader="hyphen"/>
                    <w:tab w:val="right" w:pos="3600" w:leader="underscore"/>
                    <w:tab w:val="decimal" w:pos="4320"/>
                    <w:tab w:val="bar" w:pos="5040"/>
                    <w:tab w:val="clear" w:pos="720"/>
                </w:tabs></w:pPr><w:r><w:tab/><w:t>12.34</w:t><w:tab/><w:t>R</w:t></w:r></w:p>
                <w:p><w:r><w:t>Before&#x00A0;NBSP&#x00AD;soft</w:t><w:br w:type="textWrapping" w:clear="all"/><w:t>AfterClear</w:t><w:cr/><w:t>Superlongunbreakabletoken0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789</w:t></w:r></w:p>
                <w:p><w:r><w:t>PreCol</w:t><w:br w:type="column"/><w:t>PostCol</w:t><w:br w:type="page"/><w:t>PageTwo</w:t></w:r></w:p>
                <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
            </w:body></w:document>"#
    );
    let pkg = crate::tests::build_test_pkg(&doc, &styles, &settings, None, None);
    let measurer = bundled_measurer();
    let layout =
        layout_document_full(&pkg, &measurer, None, &LayoutOptions::default()).expect("layout");
    assert!(layout.pages.len() >= 2);
    let p0 = body_paras(&layout);
    assert!(p0.len() >= 5);
    assert!(p0[0].lines[0].rect.x0 > p0[0].content_rect.x0);
    assert!(p0[1].lines[0].rect.x0 > p0[0].lines[0].rect.x0);
    assert!(!p0[5].lines[0].tab_leaders.is_empty());
}

#[test]
fn multicolumn_keep_rules_borders_shading_and_inline_omml_layout() {
    let m_ns = rocx_store::OMML_NS;
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:rFonts w:ascii="Calibri" w:hAnsi="Calibri"/><w:sz w:val="22"/></w:rPr></w:style></w:styles>"#
    );
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let mut fillers = String::new();
    for idx in 0..38 {
        fillers.push_str(&format!(
            "<w:p><w:r><w:t>Column filler {idx}</w:t></w:r></w:p>"
        ));
    }
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:m="{m_ns}"><w:body>
                <w:p><w:pPr><w:pBdr><w:top w:val="single" w:sz="6" w:color="112233"/><w:bottom w:val="single" w:sz="6" w:color="112233"/></w:pBdr><w:shd w:val="clear" w:fill="EFEFEF"/></w:pPr><w:r><w:t>Boxed </w:t></w:r><m:oMath><m:f><m:num><m:r><m:t>x</m:t></m:r></m:num><m:den><m:r><m:t>y</m:t></m:r></m:den></m:f></m:oMath></w:p>
                {fillers}
                <w:p><w:pPr><w:keepNext/><w:keepLines/><w:widowControl w:val="1"/></w:pPr><w:r><w:t>Heading stays attached line one and line two</w:t></w:r></w:p>
                <w:p><w:pPr><w:pageBreakBefore/></w:pPr><w:r><w:t>Forced new page</w:t></w:r></w:p>
                <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/><w:cols w:num="2" w:sep="1" w:space="720"/></w:sectPr>
            </w:body></w:document>"#
    );
    let pkg = crate::tests::build_test_pkg(&doc, &styles, &settings, None, None);
    let measurer = bundled_measurer();
    let layout =
        layout_document_full(&pkg, &measurer, None, &LayoutOptions::default()).expect("layout");
    assert!(layout.pages.len() >= 2);
    assert_eq!(layout.pages[0].columns.len(), 2);
    assert!(!layout.pages[0].column_separators.is_empty());
    let first_p = body_paras(&layout)[0];
    assert!(!first_p.borders.is_empty());
    assert!(!first_p.shadings.is_empty());
}

#[test]
fn formatting_marks_record_spaces_tabs_breaks_and_pilcrow_without_shifting_geometry() {
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:rFonts w:ascii="Calibri" w:hAnsi="Calibri"/><w:sz w:val="22"/></w:rPr></w:style></w:styles>"#
    );
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p><w:r><w:t xml:space="preserve">a b</w:t><w:tab/><w:t>c&#x00A0;d</w:t><w:br/></w:r></w:p>
                <w:p><w:r><w:t>Second&#x200F;para</w:t></w:r></w:p>
                <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
            </w:body></w:document>"#
    );
    let pkg = crate::tests::build_test_pkg(&doc, &styles, &settings, None, None);
    let measurer = bundled_measurer();
    let full =
        layout_document_full(&pkg, &measurer, None, &LayoutOptions::default()).expect("full");
    let mut cache = crate::IncrementalLayoutCache::new();
    let inc = crate::layout_document_incremental(
        &pkg,
        &measurer,
        None,
        &LayoutOptions::default(),
        &mut cache,
        None,
    )
    .expect("incremental");
    assert_eq!(full.layout_hash(), inc.layout_hash());

    let paras = body_paras(&full);
    assert_eq!(paras.len(), 2);
    let line0 = &paras[0].lines[0];
    let kinds: Vec<crate::FormattingMarkKind> =
        line0.formatting_marks.iter().map(|m| m.kind).collect();
    assert_eq!(
        kinds,
        vec![
            crate::FormattingMarkKind::Space,
            crate::FormattingMarkKind::Tab,
            crate::FormattingMarkKind::NonBreakingSpace,
            crate::FormattingMarkKind::LineBreak,
            crate::FormattingMarkKind::ParagraphMark,
        ]
    );
    let mut prev_x = f64::NEG_INFINITY;
    for mark in line0.formatting_marks.iter() {
        assert!(
            mark.x_pt >= prev_x,
            "formatting mark x_pt decreased: {} < {prev_x}",
            mark.x_pt
        );
        assert!(
            mark.x_pt >= line0.rect.x0 - 1e-6 && mark.x_pt <= line0.rect.x1 + 1e-6,
            "formatting mark x_pt {} outside line bounds [{}, {}]",
            mark.x_pt,
            line0.rect.x0,
            line0.rect.x1
        );
        prev_x = mark.x_pt;
    }

    let line1 = &paras[1].lines[0];
    assert!(
        line1
            .formatting_marks
            .iter()
            .any(|m| m.kind == crate::FormattingMarkKind::BidiControl)
    );
    assert_eq!(
        line1.formatting_marks.last().map(|m| m.kind),
        Some(crate::FormattingMarkKind::ParagraphMark)
    );
}

#[test]
fn formatting_marks_record_breaks_bidi_elements_alignment_and_table_shifts() {
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p>
                    <w:pPr><w:jc w:val="center"/></w:pPr>
                    <w:dir w:val="rtl"><w:r><w:t xml:space="preserve">alpha beta</w:t></w:r></w:dir>
                    <w:bdo w:val="rtl"><w:r><w:t>xyz</w:t></w:r></w:bdo>
                    <w:r><w:br w:type="page"/></w:r>
                </w:p>
                <w:p/>
                <w:p>
                    <w:pPr>
                        <w:jc w:val="both"/>
                        <w:sectPr><w:pgSz w:w="12240" w:h="15840"/></w:sectPr>
                    </w:pPr>
                    <w:r><w:t xml:space="preserve">one two three four five six seven eight nine ten eleven twelve</w:t></w:r>
                </w:p>
                <w:tbl>
                    <w:tblPr><w:tblW w:w="5760" w:type="dxa"/></w:tblPr>
                    <w:tblGrid><w:gridCol w:w="5760"/></w:tblGrid>
                    <w:tr><w:tc>
                        <w:tcPr><w:tcW w:w="5760" w:type="dxa"/></w:tcPr>
                        <w:p><w:r><w:t xml:space="preserve">cell&#x00A0;text</w:t></w:r></w:p>
                    </w:tc></w:tr>
                </w:tbl>
                <w:p><w:r><w:t>tail</w:t></w:r></w:p>
                <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
            </w:body></w:document>"#
    );
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:rFonts w:ascii="Calibri" w:hAnsi="Calibri"/><w:sz w:val="22"/></w:rPr></w:style></w:styles>"#
    );
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let pkg = crate::tests::build_test_pkg(&doc, &styles, &settings, None, None);
    let measurer = bundled_measurer();
    let full =
        layout_document_full(&pkg, &measurer, None, &LayoutOptions::default()).expect("layout");
    let mut cache = crate::IncrementalLayoutCache::new();
    let inc = crate::layout_document_incremental(
        &pkg,
        &measurer,
        None,
        &LayoutOptions::default(),
        &mut cache,
        None,
    )
    .expect("incremental");
    assert_eq!(full.layout_hash(), inc.layout_hash());

    let all_marks: Vec<_> = full
        .pages
        .iter()
        .flat_map(|p| p.columns.iter())
        .flat_map(|c| c.blocks.iter())
        .filter_map(|b| match b {
            crate::BlockBox::Paragraph(p) => Some(p),
            crate::BlockBox::Table(_) | crate::BlockBox::SubDocument(_) => None,
        })
        .collect();

    // Empty paragraph retains `lines.is_empty()` invariant.
    assert!(all_marks.iter().any(|p| p.lines.is_empty()));

    // Centered paragraph with `<w:dir>`, `<w:bdo>`, and `<w:br w:type="page"/>` records BidiControl & PageBreak.
    let centered_line = &all_marks[0].lines[0];
    assert!(
        centered_line
            .formatting_marks
            .iter()
            .any(|m| m.kind == crate::FormattingMarkKind::BidiControl)
    );
    assert!(
        centered_line
            .formatting_marks
            .iter()
            .any(|m| m.kind == crate::FormattingMarkKind::PageBreak)
    );
    assert!(centered_line.formatting_marks.iter().all(|m| {
        m.x_pt.is_finite() && m.baseline_y_pt.is_finite() && m.x_pt >= centered_line.rect.x0 - 1.0
    }));

    // Section-break paragraph ends its last line with `SectionBreak`.
    let sec_para = all_marks
        .iter()
        .find(|p| {
            p.lines.iter().any(|l| {
                l.formatting_marks
                    .iter()
                    .any(|m| m.kind == crate::FormattingMarkKind::SectionBreak)
            })
        })
        .expect("section break paragraph");
    let last_line = sec_para.lines.last().expect("last line");
    assert!(
        last_line
            .formatting_marks
            .iter()
            .any(|m| m.kind == crate::FormattingMarkKind::ParagraphMark)
    );

    // Table cell paragraph (`shift_line_contents_xy`) keeps formatting mark coordinates shifted into the cell rect.
    let table = full
        .pages
        .iter()
        .flat_map(|p| p.columns.iter())
        .flat_map(|c| c.blocks.iter())
        .find_map(|b| match b {
            crate::BlockBox::Table(t) => Some(t),
            crate::BlockBox::Paragraph(_) | crate::BlockBox::SubDocument(_) => None,
        })
        .expect("table");
    let crate::BlockBox::Paragraph(cell_p) = &table.rows[0].cells[0].blocks[0] else {
        panic!("expected cell paragraph");
    };
    let cell_line = &cell_p.lines[0];
    assert!(
        cell_line
            .formatting_marks
            .iter()
            .any(|m| m.kind == crate::FormattingMarkKind::NonBreakingSpace)
    );
    for m in cell_line.formatting_marks.iter() {
        assert!(m.baseline_y_pt >= cell_line.rect.y0 && m.baseline_y_pt <= cell_line.rect.y1);
        assert!(m.x_pt >= cell_line.rect.x0 - 1.0 && m.x_pt <= cell_line.rect.x1 + 2.0);
    }
}

#[test]
fn ieee_citations_in_footnotes_endnotes_and_textboxes_settle_across_two_passes() {
    use rocx_fonts::script::FontFallbackSpec;
    use rocx_fonts::{ShapingOptions, TextMeasurer};
    use unicode_script::Script;

    fn shape_ids(measurer: &ShapedTextMeasurer, text: &str, font_size_pt: f32) -> Vec<u32> {
        let spec = FontFallbackSpec {
            ascii: Some("Calibri"),
            h_ansi: Some("Calibri"),
            east_asia: None,
            cs: None,
            hint: None,
        };
        let opts = ShapingOptions {
            font_size_pt: f64::from(font_size_pt),
            ..ShapingOptions::default()
        };
        measurer
            .shape_text(text, &spec, false, Script::Latin, &opts)
            .unwrap()
            .glyphs
            .iter()
            .map(|g| g.glyph_id)
            .collect()
    }

    fn collect_field_runs_glyphs(p: &ParagraphBox) -> Vec<(f32, Vec<u32>)> {
        let mut out = Vec::new();
        for line in p.lines.iter() {
            for sp in line.spacers.iter() {
                if let crate::model::InlineSpacerKind::InlineDrawing(Some(db)) = &sp.kind {
                    for blk in db.textbox_blocks.iter() {
                        if let BlockBox::Paragraph(tp) = blk {
                            out.extend(collect_field_runs_glyphs(tp));
                        }
                    }
                }
            }
            for run in line.runs.iter() {
                if run.kind == crate::model::PositionedRunKind::FieldResult {
                    out.push((
                        run.font_size_pt,
                        run.glyphs.iter().map(|g| g.glyph_id).collect(),
                    ));
                }
            }
        }
        out
    }

    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}"
                xmlns:wp="http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing"
                xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"
                xmlns:wps="http://schemas.microsoft.com/office/word/2010/wordprocessingShape">
                <w:body>
                    <w:p>
                        <w:r><w:drawing><wp:inline>
                            <wp:extent cx="1828800" cy="457200"/>
                            <wp:docPr id="1" name="TbxCite"/>
                            <a:graphic><a:graphicData uri="http://schemas.microsoft.com/office/word/2010/wordprocessingShape">
                                <wps:wsp>
                                    <wps:cNvSpPr/>
                                    <wps:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="1828800" cy="457200"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></wps:spPr>
                                    <wps:txbx><w:txbxContent>
                                        <w:p>
                                            <w:r><w:t xml:space="preserve">Tbx </w:t></w:r>
                                            <w:r><w:fldChar w:fldCharType="begin"/></w:r>
                                            <w:r><w:instrText xml:space="preserve"> CITATION Tbx1 \l 1033 </w:instrText></w:r>
                                            <w:r><w:fldChar w:fldCharType="separate"/></w:r>
                                            <w:r><w:t>(stale)</w:t></w:r>
                                            <w:r><w:fldChar w:fldCharType="end"/></w:r>
                                        </w:p>
                                    </w:txbxContent></wps:txbx>
                                    <wps:bodyPr lIns="0" tIns="0" rIns="0" bIns="0"/>
                                </wps:wsp>
                            </a:graphicData></a:graphic>
                        </wp:inline></w:drawing></w:r>
                        <w:r><w:t xml:space="preserve"> Body </w:t></w:r>
                        <w:r><w:fldChar w:fldCharType="begin"/></w:r>
                        <w:r><w:instrText xml:space="preserve"> CITATION Body2 \l 1033 </w:instrText></w:r>
                        <w:r><w:fldChar w:fldCharType="separate"/></w:r>
                        <w:r><w:t>(stale)</w:t></w:r>
                        <w:r><w:fldChar w:fldCharType="end"/></w:r>
                    </w:p>
                    <w:p>
                        <w:r><w:t>Notes</w:t><w:footnoteReference w:id="1"/><w:endnoteReference w:id="1"/></w:r>
                    </w:p>
                    <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
                </w:body>
            </w:document>"#
    );
    let footnotes_xml = format!(
        r#"<w:footnotes xmlns:w="{WML_NS}">
                <w:footnote w:type="separator" w:id="-1"><w:p><w:r><w:separator/></w:r></w:p></w:footnote>
                <w:footnote w:id="1"><w:p>
                    <w:r><w:footnoteRef/><w:t xml:space="preserve"> Fn </w:t></w:r>
                    <w:r><w:fldChar w:fldCharType="begin"/></w:r>
                    <w:r><w:instrText xml:space="preserve"> CITATION Foot3 \l 1033 </w:instrText></w:r>
                    <w:r><w:fldChar w:fldCharType="separate"/></w:r>
                    <w:r><w:t>(stale)</w:t></w:r>
                    <w:r><w:fldChar w:fldCharType="end"/></w:r>
                </w:p></w:footnote>
            </w:footnotes>"#
    );
    let endnotes_xml = format!(
        r#"<w:endnotes xmlns:w="{WML_NS}">
                <w:endnote w:type="separator" w:id="-1"><w:p><w:r><w:separator/></w:r></w:p></w:endnote>
                <w:endnote w:id="1"><w:p>
                    <w:r><w:endnoteRef/><w:t xml:space="preserve"> En </w:t></w:r>
                    <w:r><w:fldChar w:fldCharType="begin"/></w:r>
                    <w:r><w:instrText xml:space="preserve"> CITATION End4 \l 1033 </w:instrText></w:r>
                    <w:r><w:fldChar w:fldCharType="separate"/></w:r>
                    <w:r><w:t>(stale)</w:t></w:r>
                    <w:r><w:fldChar w:fldCharType="end"/></w:r>
                </w:p></w:endnote>
            </w:endnotes>"#
    );
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:rFonts w:ascii="Calibri" w:hAnsi="Calibri"/><w:sz w:val="22"/></w:rPr></w:style></w:styles>"#
    );
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let extras = [
        crate::tests::ExtraTestPart {
            part_path: "word/footnotes.xml",
            content_type: rocx_store::CONTENT_TYPE_FOOTNOTES,
            rel_id: "rIdFn",
            rel_type: rocx_store::REL_TYPE_FOOTNOTES,
            target: "footnotes.xml",
            xml: &footnotes_xml,
        },
        crate::tests::ExtraTestPart {
            part_path: "word/endnotes.xml",
            content_type: rocx_store::CONTENT_TYPE_ENDNOTES,
            rel_id: "rIdEn",
            rel_type: rocx_store::REL_TYPE_ENDNOTES,
            target: "endnotes.xml",
            xml: &endnotes_xml,
        },
    ];
    let mut pkg =
        crate::tests::build_test_pkg_extra(&doc_xml, &styles, &settings, None, None, &extras);
    let mut bib = rocx_store::BibliographyStore {
        selected_style: rocx_contracts::CitationStyle::Ieee,
        ..rocx_store::BibliographyStore::default()
    };
    for (tag, title) in [
        ("Tbx1", "Textbox Ref"),
        ("Body2", "Body Ref"),
        ("Foot3", "Footnote Ref"),
        ("End4", "Endnote Ref"),
    ] {
        bib.sources.insert(
            tag.to_owned(),
            rocx_store::BibSource {
                tag: tag.to_owned(),
                source_type: rocx_store::BibSourceType::Book,
                title: title.to_owned(),
                year: "2024".to_owned(),
                ..rocx_store::BibSource::default()
            },
        );
    }
    rocx_store::write_bibliography_to_package(&mut pkg, &bib).unwrap();

    let measurer = bundled_measurer();
    let layout = layout_document_full(&pkg, &measurer, None, &LayoutOptions::default()).unwrap();
    assert_eq!(
        layout.cited_tags.as_ref(),
        &["Tbx1", "Body2", "Foot3", "End4"]
    );

    let p0 = &layout.pages[0];
    let BlockBox::Paragraph(body_p0) = &p0.columns[0].blocks[0] else {
        panic!("expected body paragraph 0");
    };
    let body_fields = collect_field_runs_glyphs(body_p0);
    assert_eq!(
        body_fields.len(),
        2,
        "expected textbox + body citation fields"
    );
    assert_eq!(
        body_fields[0].1,
        shape_ids(&measurer, "[1]", body_fields[0].0)
    );
    assert_eq!(
        body_fields[1].1,
        shape_ids(&measurer, "[2]", body_fields[1].0)
    );

    let fn_fields: Vec<_> = p0
        .footnotes
        .iter()
        .filter_map(|b| match b {
            BlockBox::Paragraph(p) => Some(collect_field_runs_glyphs(p)),
            BlockBox::Table(_) | BlockBox::SubDocument(_) => None,
        })
        .flatten()
        .collect();
    assert_eq!(fn_fields.len(), 1);
    assert_eq!(fn_fields[0].1, shape_ids(&measurer, "[3]", fn_fields[0].0));

    let en_fields: Vec<_> = p0
        .endnotes
        .iter()
        .filter_map(|b| match b {
            BlockBox::Paragraph(p) => Some(collect_field_runs_glyphs(p)),
            BlockBox::Table(_) | BlockBox::SubDocument(_) => None,
        })
        .flatten()
        .collect();
    assert_eq!(en_fields.len(), 1);
    assert_eq!(en_fields[0].1, shape_ids(&measurer, "[4]", en_fields[0].0));
}
