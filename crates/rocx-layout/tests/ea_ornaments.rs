//! Integration tests for Task 2.3: East Asian Run Ornaments & Visibility Controls (`rocx-layout`).

#![forbid(unsafe_code)]

use std::sync::Arc;

use rocx_contracts::{
    DocumentViewMode, EmphasisMark, MarkupViewMode, ParagraphComposerMode, ResourceLimits,
    RubyAlign,
};
use rocx_fonts::{
    DiscoveryMode, FontRegistry, ShapedTextMeasurer, VerticalLayoutMode, VerticalRunOrientation,
};
use rocx_layout::{
    BlockBox, DocumentLayout, IncrementalLayoutCache, InlineSpacerKind, LayoutOptions,
    ParagraphBox, PositionedRun, PositionedRunKind, RubyLayoutBox, layout_document_full,
    layout_document_incremental,
};
use rocx_store::{
    CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS, CONTENT_TYPE_STYLES,
    OPC_CONTENT_TYPES_NS, OPC_RELS_NS, OoxmlPackage, REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_SETTINGS,
    REL_TYPE_STYLES, WML_NS, write_zip_deterministic,
};

fn build_pkg(doc_xml: &str) -> OoxmlPackage {
    let ct = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/></Types>"#
    );
    let root_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/></Relationships>"#
    );
    let styles = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let entries: Vec<(String, Vec<u8>)> = vec![
        ("[Content_Types].xml".to_owned(), ct.into_bytes()),
        ("_rels/.rels".to_owned(), root_rels.into_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.into_bytes(),
        ),
        ("word/document.xml".to_owned(), doc_xml.as_bytes().to_vec()),
        ("word/styles.xml".to_owned(), styles.into_bytes()),
        ("word/settings.xml".to_owned(), settings.into_bytes()),
    ];
    let borrowed: Vec<(String, &[u8])> = entries
        .iter()
        .map(|(k, v)| (k.clone(), v.as_slice()))
        .collect();
    let zip = write_zip_deterministic(&borrowed).expect("zip");
    OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT)
        .expect("open pkg")
        .0
}

fn bundled_measurer() -> ShapedTextMeasurer {
    ShapedTextMeasurer::new(Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly)))
}

fn collect_paragraphs(layout: &DocumentLayout) -> Vec<&ParagraphBox> {
    let mut out = Vec::new();
    for page in layout.pages.iter() {
        for col in page.columns.iter() {
            for blk in col.blocks.iter() {
                if let BlockBox::Paragraph(p) = blk {
                    out.push(p.as_ref());
                }
            }
        }
    }
    out
}

fn first_ruby_box(para: &ParagraphBox) -> &RubyLayoutBox {
    for line in para.lines.iter() {
        for sp in line.spacers.iter() {
            if let InlineSpacerKind::Ruby(Some(rb)) = &sp.kind {
                return rb.as_ref();
            }
        }
    }
    panic!("expected RubyLayoutBox in paragraph");
}

fn all_runs(para: &ParagraphBox) -> Vec<&PositionedRun> {
    para.lines.iter().flat_map(|l| l.runs.iter()).collect()
}

#[test]
fn ruby_horizontal_all_alignments_overhang_and_multiline_composer() {
    let aligns = [
        ("center", RubyAlign::Center),
        ("distributeLetter", RubyAlign::DistributeLetter),
        ("distributeSpace", RubyAlign::DistributeSpace),
        ("left", RubyAlign::Left),
        ("right", RubyAlign::Right),
        ("rightVertical", RubyAlign::RightVertical),
    ];
    let mut paras_xml = String::new();
    for (attr, _) in aligns {
        paras_xml.push_str(&format!(
            r#"<w:p>
                <w:r>
                    <w:ruby>
                        <w:rubyPr>
                            <w:rubyAlign w:val="{attr}"/>
                            <w:hps w:val="12"/>
                            <w:hpsRaise w:val="28"/>
                            <w:hpsBaseText w:val="20"/>
                            <w:lid w:val="ja-JP"/>
                        </w:rubyPr>
                        <w:rt><w:r><w:t>very-wide-annotation</w:t></w:r></w:rt>
                        <w:rubyBase><w:r><w:t>AB</w:t></w:r></w:rubyBase>
                    </w:ruby>
                </w:r>
            </w:p>"#
        ));
    }
    // Also a paragraph where base text is wider than rt text, so align shifts rt!
    paras_xml.push_str(
        r#"<w:p>
            <w:r>
                <w:ruby>
                    <w:rubyPr><w:rubyAlign w:val="right"/><w:hps w:val="10"/><w:hpsRaise w:val="22"/><w:hpsBaseText w:val="20"/><w:lid w:val="en-US"/></w:rubyPr>
                    <w:rt><w:r><w:t>rt</w:t></w:r></w:rt>
                    <w:rubyBase><w:r><w:t>WideBaseWord</w:t></w:r></w:rubyBase>
                </w:ruby>
            </w:r>
        </w:p>"#,
    );
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>{paras_xml}<w:sectPr><w:pgSz w:w="12240" w:h="15840"/></w:sectPr></w:body></w:document>"#
    );
    let pkg = build_pkg(&doc);
    let measurer = bundled_measurer();

    for composer in [
        ParagraphComposerMode::Greedy,
        ParagraphComposerMode::MultiLine,
    ] {
        let opts = LayoutOptions {
            paragraph_composer: Some(composer),
            ..LayoutOptions::default()
        };
        let layout = layout_document_full(&pkg, &measurer, None, &opts).expect("layout");
        let paras = collect_paragraphs(&layout);
        assert_eq!(paras.len(), aligns.len() + 1);

        for (idx, (_, expected_align)) in aligns.iter().enumerate() {
            let rb = first_ruby_box(paras[idx]);
            assert_eq!(rb.align, *expected_align);
            assert_eq!(rb.base_text.as_ref(), "AB");
            assert_eq!(rb.rt_text.as_ref(), "very-wide-annotation");
            assert!(!rb.base_runs.is_empty());
            assert!(!rb.rt_runs.is_empty());
            // Overhang: rt is wider than "AB", so inline width expands to match rt and raises line height without clipping!
            let line = &paras[idx].lines[0];
            assert!(
                line.ascent_pt >= rb.ascent_pt - 0.1,
                "line ascent {} must fit raised ruby {}",
                line.ascent_pt,
                rb.ascent_pt
            );
            assert!(
                line.rect.height() >= rb.ascent_pt + rb.descent_pt - 0.1,
                "line height {} must not clip ruby box {}",
                line.rect.height(),
                rb.ascent_pt + rb.descent_pt
            );
            let rt_y = rb.rt_runs[0].baseline_y_pt;
            let base_y = rb.base_runs[0].baseline_y_pt;
            assert!(
                rt_y < base_y - 5.0,
                "rt baseline {rt_y} must sit above base baseline {base_y}"
            );
        }

        // Right-aligned narrow rt over wide base must sit toward the right end of base.
        let wide_rb = first_ruby_box(paras[aligns.len()]);
        let base_mid = wide_rb.base_runs[0].x_pt + 0.5 * wide_rb.base_runs[0].width_pt;
        assert!(
            wide_rb.rt_runs[0].x_pt > base_mid,
            "right-aligned narrow rt x={} must sit right of base midpoint {}",
            wide_rb.rt_runs[0].x_pt,
            base_mid
        );
    }
}

#[test]
fn ruby_vertical_tbrl_and_btlr_placement() {
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
            <w:p>
                <w:pPr><w:textDirection w:val="tbRl"/></w:pPr>
                <w:r>
                    <w:ruby>
                        <w:rubyPr><w:rubyAlign w:val="center"/><w:hps w:val="10"/><w:hpsRaise w:val="20"/><w:hpsBaseText w:val="20"/><w:lid w:val="ja-JP"/></w:rubyPr>
                        <w:rt><w:r><w:t>ruby</w:t></w:r></w:rt>
                        <w:rubyBase><w:r><w:t>base</w:t></w:r></w:rubyBase>
                    </w:ruby>
                </w:r>
            </w:p>
            <w:p>
                <w:pPr><w:textDirection w:val="btLr"/></w:pPr>
                <w:r>
                    <w:ruby>
                        <w:rubyPr><w:rubyAlign w:val="center"/><w:hps w:val="10"/><w:hpsRaise w:val="20"/><w:hpsBaseText w:val="20"/><w:lid w:val="ja-JP"/></w:rubyPr>
                        <w:rt><w:r><w:t>ruby</w:t></w:r></w:rt>
                        <w:rubyBase><w:r><w:t>base</w:t></w:r></w:rubyBase>
                    </w:ruby>
                </w:r>
            </w:p>
            <w:sectPr><w:pgSz w:w="8000" w:h="8000"/></w:sectPr>
        </w:body></w:document>"#
    );
    let pkg = build_pkg(&doc);
    let measurer = bundled_measurer();
    let layout =
        layout_document_full(&pkg, &measurer, None, &LayoutOptions::default()).expect("layout");
    let paras = collect_paragraphs(&layout);
    assert_eq!(paras.len(), 2);

    let tb_rb = first_ruby_box(paras[0]);
    assert_eq!(tb_rb.vertical_mode, VerticalLayoutMode::VerticalUax50Rl);
    assert!(
        tb_rb.rt_runs[0].x_pt > tb_rb.base_runs[0].x_pt,
        "tbRl ruby rt x={} must sit right of base x={}",
        tb_rb.rt_runs[0].x_pt,
        tb_rb.base_runs[0].x_pt
    );

    let bt_rb = first_ruby_box(paras[1]);
    assert_eq!(
        bt_rb.vertical_mode,
        VerticalLayoutMode::VerticalRotatedCcwLr
    );
    assert!(
        bt_rb.rt_runs[0].x_pt < bt_rb.base_runs[0].x_pt,
        "btLr ruby rt x={} must sit left of base x={}",
        bt_rb.rt_runs[0].x_pt,
        bt_rb.base_runs[0].x_pt
    );
}

#[test]
fn emphasis_marks_parse_and_expand_line_height() {
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
            <w:p><w:r><w:rPr><w:sz w:val="24"/></w:rPr><w:t>Plain</w:t></w:r></w:p>
            <w:p><w:r><w:rPr><w:sz w:val="24"/><w:em w:val="dot"/></w:rPr><w:t>DotMark</w:t></w:r></w:p>
            <w:p><w:r><w:rPr><w:sz w:val="24"/><w:em w:val="comma"/></w:rPr><w:t>Comma</w:t></w:r></w:p>
            <w:p><w:r><w:rPr><w:sz w:val="24"/><w:em w:val="circle"/></w:rPr><w:t>Circle</w:t></w:r></w:p>
            <w:p><w:r><w:rPr><w:sz w:val="24"/><w:em w:val="underDot"/></w:rPr><w:t>Under</w:t></w:r></w:p>
            <w:p><w:r><w:rPr><w:sz w:val="24"/><w:em w:val="none"/></w:rPr><w:t>None</w:t></w:r></w:p>
            <w:sectPr><w:pgSz w:w="12240" w:h="15840"/></w:sectPr>
        </w:body></w:document>"#
    );
    let pkg = build_pkg(&doc);
    let measurer = bundled_measurer();
    let layout =
        layout_document_full(&pkg, &measurer, None, &LayoutOptions::default()).expect("layout");
    let paras = collect_paragraphs(&layout);
    assert_eq!(paras.len(), 6);

    let plain_line = &paras[0].lines[0];
    let dot_line = &paras[1].lines[0];
    let comma_line = &paras[2].lines[0];
    let circle_line = &paras[3].lines[0];
    let under_line = &paras[4].lines[0];
    let none_line = &paras[5].lines[0];

    assert_eq!(plain_line.runs[0].emphasis_mark, EmphasisMark::None);
    assert_eq!(dot_line.runs[0].emphasis_mark, EmphasisMark::Dot);
    assert_eq!(comma_line.runs[0].emphasis_mark, EmphasisMark::Comma);
    assert_eq!(circle_line.runs[0].emphasis_mark, EmphasisMark::Circle);
    assert_eq!(under_line.runs[0].emphasis_mark, EmphasisMark::UnderDot);
    assert_eq!(none_line.runs[0].emphasis_mark, EmphasisMark::None);

    assert!(dot_line.ascent_pt > plain_line.ascent_pt + 1.0);
    assert!(comma_line.ascent_pt > plain_line.ascent_pt + 1.0);
    assert!(circle_line.ascent_pt > plain_line.ascent_pt + 1.0);
    assert!(under_line.descent_pt > plain_line.descent_pt + 1.0);
    assert!((none_line.ascent_pt - plain_line.ascent_pt).abs() < 1e-4);
}

#[test]
fn east_asian_layout_combine_brackets_and_tate_chu_yoko() {
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
            <w:p><w:r><w:rPr><w:sz w:val="24"/><w:eastAsianLayout w:id="1" w:combine="1" w:combineBrackets="round"/></w:rPr><w:t>ABCD</w:t></w:r></w:p>
            <w:p><w:r><w:rPr><w:sz w:val="24"/><w:eastAsianLayout w:id="2" w:combine="1" w:combineBrackets="square"/></w:rPr><w:t>EF</w:t></w:r></w:p>
            <w:p><w:r><w:rPr><w:sz w:val="24"/><w:eastAsianLayout w:id="3" w:combine="1" w:combineBrackets="angle"/></w:rPr><w:t>GH</w:t></w:r></w:p>
            <w:p><w:r><w:rPr><w:sz w:val="24"/><w:eastAsianLayout w:id="4" w:combine="1" w:combineBrackets="curly"/></w:rPr><w:t>IJ</w:t></w:r></w:p>
            <w:p><w:r><w:rPr><w:sz w:val="24"/><w:eastAsianLayout w:id="5" w:combine="1" w:combineBrackets="none"/></w:rPr><w:t>KL</w:t></w:r></w:p>
            <w:p>
                <w:pPr><w:textDirection w:val="tbRl"/></w:pPr>
                <w:r><w:rPr><w:sz w:val="24"/></w:rPr><w:t>年</w:t></w:r>
                <w:r><w:rPr><w:sz w:val="24"/><w:eastAsianLayout w:id="10" w:vert="1" w:vertCompress="1"/></w:rPr><w:t>2026</w:t></w:r>
                <w:r><w:rPr><w:sz w:val="24"/></w:rPr><w:t>月</w:t></w:r>
            </w:p>
            <w:sectPr><w:pgSz w:w="8000" w:h="8000"/></w:sectPr>
        </w:body></w:document>"#
    );
    let pkg = build_pkg(&doc);
    let measurer = bundled_measurer();
    let layout =
        layout_document_full(&pkg, &measurer, None, &LayoutOptions::default()).expect("layout");
    let paras = collect_paragraphs(&layout);
    assert_eq!(paras.len(), 6);

    // Combine with round brackets produces (, AB, CD, ) with half-size upper/lower baseline shifts.
    let round_runs = all_runs(paras[0]);
    assert!(round_runs.len() >= 4);
    assert!(
        round_runs
            .iter()
            .any(|r| r.baseline_shift_pt > 2.0 && r.font_size_pt < 8.0)
    );
    assert!(
        round_runs
            .iter()
            .any(|r| r.baseline_shift_pt < -1.0 && r.font_size_pt < 8.0)
    );
    assert!(all_runs(paras[4]).len() >= 2);

    // Tate-chu-yoko in tbRl keeps Horizontal orientation on "2026" while remaining inside column bounds!
    let tcy_runs = all_runs(paras[5]);
    let tcy = tcy_runs
        .iter()
        .find(|r| {
            r.vertical_orientation == VerticalRunOrientation::Horizontal && !r.glyphs.is_empty()
        })
        .expect("expected Horizontal Tate-chu-yoko run in tbRl");
    assert!(
        tcy.width_pt <= 14.0,
        "vertCompress must compress 2026 toward 1em (~12pt), got {}",
        tcy.width_pt
    );
}

#[test]
fn fit_text_expansion_compression_and_shared_id() {
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
            <w:p>
                <w:r><w:rPr><w:sz w:val="20"/><w:fitText w:val="2880" w:id="7"/></w:rPr><w:t>AB</w:t></w:r>
                <w:r><w:rPr><w:sz w:val="20"/><w:fitText w:val="2880" w:id="7"/></w:rPr><w:t>CD</w:t></w:r>
            </w:p>
            <w:p>
                <w:r><w:rPr><w:sz w:val="20"/><w:fitText w:val="360"/></w:rPr><w:t>CompressMeLongText</w:t></w:r>
            </w:p>
            <w:sectPr><w:pgSz w:w="12240" w:h="15840"/></w:sectPr>
        </w:body></w:document>"#
    );
    let pkg = build_pkg(&doc);
    let measurer = bundled_measurer();
    let layout =
        layout_document_full(&pkg, &measurer, None, &LayoutOptions::default()).expect("layout");
    let paras = collect_paragraphs(&layout);
    assert_eq!(paras.len(), 2);

    // Shared id="7": total spanned width reaches 2880 twips = 144pt.
    let expanded_runs = all_runs(paras[0]);
    let exp_w = (expanded_runs.last().unwrap().x_pt + expanded_runs.last().unwrap().width_pt)
        - expanded_runs[0].x_pt;
    assert!(
        (exp_w - 144.0).abs() < 1.5,
        "shared fitText=2880 twips must span ~144pt, got {exp_w}"
    );

    // Narrow fitText=360 twips = 18pt compresses long text to ~18pt.
    let comp_runs = all_runs(paras[1]);
    let comp_w: f64 = comp_runs.iter().map(|r| r.width_pt).sum();
    assert!(
        comp_w <= 20.0,
        "compressed fitText=360 twips must stay <= 20pt, got {comp_w}"
    );
}

#[test]
fn web_hidden_suppresses_only_in_web_layout_with_incremental_parity() {
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
            <w:p>
                <w:r><w:t>Always </w:t></w:r>
                <w:r><w:rPr><w:webHidden/></w:rPr><w:t>HiddenOnWeb</w:t></w:r>
                <w:r><w:t> Tail</w:t></w:r>
            </w:p>
            <w:sectPr><w:pgSz w:w="12240" w:h="15840"/></w:sectPr>
        </w:body></w:document>"#
    );
    let pkg = build_pkg(&doc);
    let measurer = bundled_measurer();

    let print_opts = LayoutOptions {
        view_mode: DocumentViewMode::PrintLayout,
        ..LayoutOptions::default()
    };
    let web_opts = LayoutOptions {
        view_mode: DocumentViewMode::WebLayout,
        viewport_width_pt: Some(500.0),
        ..LayoutOptions::default()
    };

    let print_layout = layout_document_full(&pkg, &measurer, None, &print_opts).expect("print");
    let web_layout = layout_document_full(&pkg, &measurer, None, &web_opts).expect("web");

    let print_p = collect_paragraphs(&print_layout)[0];
    let web_p = collect_paragraphs(&web_layout)[0];
    let print_visible_runs = print_p.lines[0]
        .runs
        .iter()
        .filter(|r| r.kind == PositionedRunKind::Text)
        .count();
    let web_hidden_runs = web_p.lines[0]
        .runs
        .iter()
        .filter(|r| r.kind == PositionedRunKind::Hidden)
        .count();
    assert_eq!(print_visible_runs, 3);
    assert_eq!(web_hidden_runs, 1);
    assert!(web_p.lines[0].rect.width() < print_p.lines[0].rect.width());

    // Incremental layout switching PrintLayout -> WebLayout must invalidate cache and match full web layout!
    let mut cache = IncrementalLayoutCache::new();
    let _ = layout_document_incremental(&pkg, &measurer, None, &print_opts, &mut cache, None)
        .expect("inc print");
    let inc_web = layout_document_incremental(&pkg, &measurer, None, &web_opts, &mut cache, None)
        .expect("inc web");
    assert_eq!(
        collect_paragraphs(&inc_web)[0].lines[0]
            .runs
            .iter()
            .filter(|r| r.kind == PositionedRunKind::Hidden)
            .count(),
        1
    );
}

#[test]
fn spec_vanish_empty_collapse_and_run_in_paragraph_mark() {
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
            <w:p><w:pPr><w:rPr><w:specVanish/></w:rPr></w:pPr></w:p>
            <w:p><w:pPr><w:rPr><w:specVanish/></w:rPr></w:pPr><w:r><w:t>Lead:</w:t></w:r></w:p>
            <w:p><w:r><w:t>Follow</w:t></w:r></w:p>
            <w:p><w:pPr><w:rPr><w:specVanish/></w:rPr></w:pPr><w:r><w:t>ShortLead</w:t></w:r></w:p>
            <w:p><w:r><w:t>{}</w:t></w:r></w:p>
            <w:sectPr><w:pgSz w:w="6000" w:h="15840"/></w:sectPr>
        </w:body></w:document>"#,
        "VeryLongFollowingParagraphWord ".repeat(12)
    );
    let pkg = build_pkg(&doc);
    let measurer = bundled_measurer();
    let layout =
        layout_document_full(&pkg, &measurer, None, &LayoutOptions::default()).expect("layout");
    let paras = collect_paragraphs(&layout);
    assert_eq!(paras.len(), 5);

    // 1) Empty specVanish paragraph collapses to 0 height.
    assert!(
        paras[0].content_rect.height() <= 0.1,
        "empty specVanish paragraph must collapse height, got {:?}",
        paras[0].content_rect
    );

    // 2) Non-empty specVanish "Lead:" + short "Follow" run in on the same baseline!
    let lead_line = &paras[1].lines[0];
    let follow_line = &paras[2].lines[0];
    assert!(
        follow_line.rect.x0 >= lead_line.rect.x1 - 0.5,
        "run-in Follow line x0={} must start at/after Lead x1={}",
        follow_line.rect.x0,
        lead_line.rect.x1
    );
    assert!(
        (follow_line.rect.y0 - lead_line.rect.y0).abs() < 4.0,
        "run-in Follow line y0={} must share baseline band with Lead y0={}",
        follow_line.rect.y0,
        lead_line.rect.y0
    );

    // 3) When following paragraph's first line doesn't fit remaining width, it falls back cleanly to next line below.
    let p3_end_y = paras[3].content_rect.y1;
    let p4_start_y = paras[4].content_rect.y0;
    assert!(
        p4_start_y >= p3_end_y - 0.5,
        "non-fitting run-in fallback must start below prev paragraph: p3_end={p3_end_y}, p4_start={p4_start_y}"
    );
}

#[test]
fn combined_lines_none_brackets_large_font_vertical_bounds_and_metadata() {
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}">
            <w:body>
                <w:p>
                    <w:pPr><w:rPr><w:sz w:val="20"/></w:rPr></w:pPr>
                    <w:r><w:rPr><w:sz w:val="20"/></w:rPr><w:t>Lead </w:t></w:r>
                    <w:ins w:id="1" w:author="Alice">
                        <w:hyperlink w:anchor="sec1">
                            <w:r>
                                <w:rPr><w:sz w:val="64"/><w:eastAsianLayout w:id="9" w:combine="1" w:combineBrackets="none"/></w:rPr>
                                <w:t>ABCD</w:t>
                            </w:r>
                        </w:hyperlink>
                    </w:ins>
                </w:p>
                <w:sectPr><w:pgSz w:w="12240" w:h="15840"/></w:sectPr>
            </w:body>
        </w:document>"#
    );
    let pkg = build_pkg(&doc);
    let measurer = bundled_measurer();
    let opts = LayoutOptions {
        markup_mode: MarkupViewMode::AllMarkup,
        ..LayoutOptions::default()
    };
    let layout = layout_document_full(&pkg, &measurer, None, &opts).expect("layout");
    let paras = collect_paragraphs(&layout);
    assert_eq!(paras.len(), 1);
    let line = &paras[0].lines[0];

    let max_shifted_asc = line
        .runs
        .iter()
        .map(|r| r.ascent_pt + f64::from(r.baseline_shift_pt).max(0.0))
        .fold(0.0_f64, f64::max);
    let max_shifted_desc = line
        .runs
        .iter()
        .map(|r| r.descent_pt + (-f64::from(r.baseline_shift_pt)).max(0.0))
        .fold(0.0_f64, f64::max);
    assert!(
        line.ascent_pt + 1e-6 >= max_shifted_asc,
        "line ascent {} must cover shifted upper row {}",
        line.ascent_pt,
        max_shifted_asc
    );
    assert!(
        line.descent_pt + 1e-6 >= max_shifted_desc,
        "line descent {} must cover shifted lower row {}",
        line.descent_pt,
        max_shifted_desc
    );
    assert!(
        line.rect.height() >= 28.0,
        "large 32pt combine=none line must expand beyond 10pt paragraph default, got {}",
        line.rect.height()
    );

    let combined_runs: Vec<&PositionedRun> = line
        .runs
        .iter()
        .filter(|r| r.font_size_pt < 20.0 && r.baseline_shift_pt.abs() > 1.0)
        .collect();
    assert_eq!(
        combined_runs.len(),
        2,
        "expected upper + lower combined runs"
    );
    for r in combined_runs {
        assert!(
            r.hyperlink_target.is_some(),
            "combined run lost hyperlink_target"
        );
        assert!(
            r.revision_decoration.is_some(),
            "combined run lost revision_decoration"
        );
    }
}
