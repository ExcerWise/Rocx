//! East Asian paragraph & character grid typography tests:
//! `w:kinsoku`, `w:noLineBreaksBefore` / `w:noLineBreaksAfter`, `w:overflowPunct`,
//! `w:topLinePunct`, `w:adjustRightInd`, character-unit indents, `w:docGrid` (`linesAndChars`,
//! `snapToChars`) + `@w:charSpace`, run-level `w:snapToGrid="0"`, and D12 incremental parity.

#![forbid(unsafe_code)]

use std::sync::Arc;

use rocx_contracts::ResourceLimits;
use rocx_fonts::{DiscoveryMode, FontRegistry, ShapedTextMeasurer};
use rocx_layout::{
    BlockBox, IncrementalLayoutCache, LayoutOptions, ParagraphBox, layout_document_full,
    layout_document_incremental,
};
use rocx_store::{
    CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS, CONTENT_TYPE_STYLES,
    OPC_CONTENT_TYPES_NS, OPC_RELS_NS, OoxmlPackage, REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_SETTINGS,
    REL_TYPE_STYLES, StoryScope, TransactionOptions, TreeDocOp, TreePackageStore, WML_NS,
    write_zip_deterministic,
};

fn build_pkg(doc_xml: &str, styles_xml: &str, settings_xml: &str) -> OoxmlPackage {
    let ct = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/></Types>"#
    );
    let root_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rIdStyles" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rIdSettings" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/></Relationships>"#
    );
    let entries = [
        ("[Content_Types].xml", ct.as_bytes()),
        ("_rels/.rels", root_rels.as_bytes()),
        ("word/_rels/document.xml.rels", doc_rels.as_bytes()),
        ("word/document.xml", doc_xml.as_bytes()),
        ("word/styles.xml", styles_xml.as_bytes()),
        ("word/settings.xml", settings_xml.as_bytes()),
    ];
    let owned: Vec<(String, &[u8])> = entries.iter().map(|(k, v)| ((*k).to_owned(), *v)).collect();
    let zip = write_zip_deterministic(&owned).expect("zip");
    OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT)
        .expect("open pkg")
        .0
}

fn bundled_measurer() -> ShapedTextMeasurer {
    ShapedTextMeasurer::new(Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly)))
}

fn normal_styles_xml(sz_hp: u32) -> String {
    format!(
        r#"<w:styles xmlns:w="{WML_NS}">
            <w:style w:type="paragraph" w:default="1" w:styleId="Normal">
                <w:rPr><w:sz w:val="{sz_hp}"/></w:rPr>
            </w:style>
        </w:styles>"#
    )
}

fn first_para(pkg: &OoxmlPackage) -> ParagraphBox {
    let measurer = bundled_measurer();
    let layout =
        layout_document_full(pkg, &measurer, None, &LayoutOptions::default()).expect("layout");
    match &layout.pages[0].columns[0].blocks[0] {
        BlockBox::Paragraph(p) => (**p).clone(),
        other => panic!("expected paragraph, got {other:?}"),
    }
}

fn line_text(para: &ParagraphBox, idx: usize, full: &str) -> String {
    let line = &para.lines[idx];
    let u16_s = line.utf16_start as usize;
    let u16_e = line.utf16_end as usize;
    let units: Vec<u16> = full.encode_utf16().collect();
    String::from_utf16_lossy(&units[u16_s.min(units.len())..u16_e.min(units.len())])
}

#[test]
fn kinsoku_locale_defaults_and_settings_overrides_govern_line_breaks() {
    let styles = normal_styles_xml(24);
    let empty_settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);

    // 1) ja-JP: kinsoku=1 forbids small kana 'っ' at line start and '₩' at line end,
    // while kinsoku=0 permits breaking before 'っ'.
    // Use 8 prefix chars so content_width stays well above section's 36pt minimum clamp.
    let text_ja = "あいうえおかきくっさし";
    let doc_ja_on = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
            <w:p><w:pPr><w:overflowPunct w:val="0"/></w:pPr>
                <w:r><w:rPr><w:lang w:eastAsia="ja-JP"/></w:rPr><w:t>{text_ja}</w:t></w:r>
            </w:p>
            <w:sectPr><w:pgSz w:w="12240" w:h="7200"/><w:pgMar w:top="360" w:right="360" w:bottom="360" w:left="360"/></w:sectPr>
        </w:body></w:document>"#
    );
    let doc_ja_off = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
            <w:p><w:pPr><w:kinsoku w:val="0"/><w:overflowPunct w:val="0"/></w:pPr>
                <w:r><w:rPr><w:lang w:eastAsia="ja-JP"/></w:rPr><w:t>{text_ja}</w:t></w:r>
            </w:p>
            <w:sectPr><w:pgSz w:w="12240" w:h="7200"/><w:pgMar w:top="360" w:right="360" w:bottom="360" w:left="360"/></w:sectPr>
        </w:body></w:document>"#
    );
    // Measure 8-char width dynamically so width is strictly between 8 and 9 chars (> 36pt min).
    let probe_pkg = build_pkg(&doc_ja_on, &styles, &empty_settings);
    let p_probe = first_para(&probe_pkg);
    let w_8: f64 = p_probe.lines[0].runs[0].glyphs[..8]
        .iter()
        .map(|g| f64::from(g.advance_pt))
        .sum();
    assert!(
        w_8 > 36.0,
        "8 CJK chars must exceed 36pt section floor: {w_8}"
    );
    let col_8_twips = ((w_8 + 0.5 + 36.0) * 20.0).round() as u32;

    let doc_ja_on_tight = doc_ja_on.replace(r#"w:w="12240""#, &format!(r#"w:w="{col_8_twips}""#));
    let doc_ja_off_tight = doc_ja_off.replace(r#"w:w="12240""#, &format!(r#"w:w="{col_8_twips}""#));
    let p_on = first_para(&build_pkg(&doc_ja_on_tight, &styles, &empty_settings));
    let p_off = first_para(&build_pkg(&doc_ja_off_tight, &styles, &empty_settings));
    let l1_on = line_text(&p_on, 1, text_ja);
    let l1_off = line_text(&p_off, 1, text_ja);
    assert!(
        !l1_on.starts_with('っ'),
        "kinsoku=1 must not start line 2 with small kana 'っ': {l1_on:?}"
    );
    assert_eq!(
        l1_off, "っさし",
        "kinsoku=0 must permit breaking before 'っ'"
    );

    // 2) Cross-run kinsoku with separate <w:r> elements when overflowPunct=0.
    let cross_doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
            <w:p><w:pPr><w:overflowPunct w:val="0"/></w:pPr>
                <w:r><w:rPr><w:lang w:eastAsia="ja-JP"/></w:rPr><w:t>あいうえおかきく</w:t></w:r>
                <w:r><w:rPr><w:lang w:eastAsia="ja-JP"/></w:rPr><w:t>。</w:t></w:r>
                <w:r><w:rPr><w:lang w:eastAsia="ja-JP"/></w:rPr><w:t>さし</w:t></w:r>
            </w:p>
            <w:sectPr><w:pgSz w:w="{col_8_twips}" w:h="7200"/><w:pgMar w:top="360" w:right="360" w:bottom="360" w:left="360"/></w:sectPr>
        </w:body></w:document>"#
    );
    let p_cross = first_para(&build_pkg(&cross_doc, &styles, &empty_settings));
    let l1_cross = line_text(&p_cross, 1, "あいうえおかきく。さし");
    assert!(
        l1_cross.starts_with("く。"),
        "cross-run kinsoku must pull 'く' onto line 2 before '。': {l1_cross:?}"
    );

    // 3) Locale-specific currency prefix: ko-KR forbids '₩' at line end.
    let ko_text = "가나다라마바사₩아자차";
    let doc_ko = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
            <w:p><w:pPr><w:overflowPunct w:val="0"/></w:pPr>
                <w:r><w:rPr><w:lang w:eastAsia="ko-KR"/></w:rPr><w:t>{ko_text}</w:t></w:r>
            </w:p>
            <w:sectPr><w:pgSz w:w="{col_8_twips}" w:h="7200"/><w:pgMar w:top="360" w:right="360" w:bottom="360" w:left="360"/></w:sectPr>
        </w:body></w:document>"#
    );
    let p_ko = first_para(&build_pkg(&doc_ko, &styles, &empty_settings));
    let l0_ko = line_text(&p_ko, 0, ko_text);
    assert!(
        !l0_ko.ends_with('₩'),
        "ko-KR kinsoku must forbid line ending with '₩': {l0_ko:?}"
    );

    // 4) word/settings.xml w:noLineBreaksBefore & w:noLineBreaksAfter custom symbols ('★', '☆').
    let custom_text = "あいうえおかきく★さし";
    let custom_doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
            <w:p><w:pPr><w:overflowPunct w:val="0"/></w:pPr>
                <w:r><w:rPr><w:lang w:eastAsia="ja-JP"/></w:rPr><w:t>{custom_text}</w:t></w:r>
            </w:p>
            <w:sectPr><w:pgSz w:w="{col_8_twips}" w:h="7200"/><w:pgMar w:top="360" w:right="360" w:bottom="360" w:left="360"/></w:sectPr>
        </w:body></w:document>"#
    );
    let custom_settings = format!(
        r#"<w:settings xmlns:w="{WML_NS}">
            <w:noLineBreaksBefore w:lang="ja-JP" w:val="★。、"/>
            <w:noLineBreaksAfter w:lang="ja-JP" w:val="☆「"/>
        </w:settings>"#
    );
    let p_no_custom = first_para(&build_pkg(&custom_doc, &styles, &empty_settings));
    let p_with_custom = first_para(&build_pkg(&custom_doc, &styles, &custom_settings));
    assert!(line_text(&p_no_custom, 1, custom_text).starts_with('★'));
    assert!(
        !line_text(&p_with_custom, 1, custom_text).starts_with('★'),
        "noLineBreaksBefore='★' must prevent line 2 starting with '★'"
    );

    let after_text = "あいうえおかき☆さし";
    let after_doc = custom_doc.replace(custom_text, after_text);
    let p_after_default = first_para(&build_pkg(&after_doc, &styles, &empty_settings));
    let p_after_custom = first_para(&build_pkg(&after_doc, &styles, &custom_settings));
    assert!(line_text(&p_after_default, 0, after_text).ends_with('☆'));
    assert!(
        !line_text(&p_after_custom, 0, after_text).ends_with('☆'),
        "noLineBreaksAfter='☆' must prevent line 1 ending with '☆'"
    );
}

#[test]
fn overflow_punct_and_top_line_punct_govern_margin_hang_and_opening_compression() {
    let styles = normal_styles_xml(24);
    let empty_settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let nowrap_settings = format!(
        r#"<w:settings xmlns:w="{WML_NS}"><w:compat><w:doNotWrapTextWithPunct/></w:compat></w:settings>"#
    );

    // Measure 8-char advance so column width stays > 36pt minimum clamp.
    let probe_doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
            <w:p><w:r><w:t>あいうえおかきく。</w:t></w:r></w:p>
            <w:sectPr><w:pgSz w:w="12240" w:h="7200"/><w:pgMar w:top="360" w:right="360" w:bottom="360" w:left="360"/></w:sectPr>
        </w:body></w:document>"#
    );
    let probe = first_para(&build_pkg(&probe_doc, &styles, &empty_settings));
    let cjk_adv = probe.lines[0].runs[0].glyphs[0].advance_pt as f64;
    let punct_adv = probe.lines[0].runs[0].glyphs[8].advance_pt as f64;
    let w_8: f64 = probe.lines[0].runs[0].glyphs[..8]
        .iter()
        .map(|g| f64::from(g.advance_pt))
        .sum();
    assert!(w_8 > 36.0);
    let col_8_twips = ((w_8 + 0.5 + 36.0) * 20.0).round() as u32;

    let text = "あいうえおかきく。さし";
    let doc_hang = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
            <w:p><w:pPr><w:overflowPunct w:val="1"/></w:pPr><w:r><w:t>{text}</w:t></w:r></w:p>
            <w:sectPr><w:pgSz w:w="{col_8_twips}" w:h="7200"/><w:pgMar w:top="360" w:right="360" w:bottom="360" w:left="360"/></w:sectPr>
        </w:body></w:document>"#
    );
    let doc_no_hang = doc_hang.replace(
        r#"w:overflowPunct w:val="1""#,
        r#"w:overflowPunct w:val="0""#,
    );

    let p_hang = first_para(&build_pkg(&doc_hang, &styles, &empty_settings));
    let p_no_hang = first_para(&build_pkg(&doc_no_hang, &styles, &empty_settings));
    let p_compat_nw = first_para(&build_pkg(&doc_hang, &styles, &nowrap_settings));

    assert_eq!(line_text(&p_hang, 0, text), "あいうえおかきく。");
    assert_eq!(line_text(&p_no_hang, 0, text), "あいうえおかき");
    assert_eq!(line_text(&p_compat_nw, 0, text), "あいうえおかき");
    assert!(punct_adv > cjk_adv * 0.5 || p_hang.lines[0].runs[0].width_pt > w_8 + 0.5);

    // topLinePunct compresses leading '「' by 0.5 * advance, fitting "「あいうえおかきく" in 8.55em width.
    let col_top_twips = ((w_8 + cjk_adv * 0.55 + 36.0) * 20.0).round() as u32;
    let top_text = "「あいうえおかきくけこ";
    let doc_top_on = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
            <w:p><w:pPr><w:topLinePunct/><w:overflowPunct w:val="0"/></w:pPr><w:r><w:t>{top_text}</w:t></w:r></w:p>
            <w:sectPr><w:pgSz w:w="{col_top_twips}" w:h="7200"/><w:pgMar w:top="360" w:right="360" w:bottom="360" w:left="360"/></w:sectPr>
        </w:body></w:document>"#
    );
    let doc_top_off = doc_top_on.replace(r#"<w:topLinePunct/>"#, "");
    let p_top_on = first_para(&build_pkg(&doc_top_on, &styles, &empty_settings));
    let p_top_off = first_para(&build_pkg(&doc_top_off, &styles, &empty_settings));

    assert_eq!(line_text(&p_top_on, 0, top_text), "「あいうえおかきく");
    assert_eq!(line_text(&p_top_off, 0, top_text), "「あいうえおかき");
    let first_glyph = &p_top_on.lines[0].runs[0].glyphs[0];
    let normal_glyph = &p_top_off.lines[0].runs[0].glyphs[0];
    assert!(
        f64::from(first_glyph.x_pt) < f64::from(normal_glyph.x_pt) - 2.0,
        "topLinePunct must shift leading opening bracket left: on={}, off={}",
        first_glyph.x_pt,
        normal_glyph.x_pt
    );
}

#[test]
fn doc_grid_char_snapping_adjust_right_ind_char_indents_and_run_opt_out() {
    // Normal EA font size = 10pt (20 half-points).
    // docGrid: linesAndChars with charSpace=8192 (+2pt) => char_grid_pitch = 12.0pt.
    let styles = normal_styles_xml(20);
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);

    // 1) Horizontal character grid snapping + run-level snapToGrid="0" opt-out.
    let grid_doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
            <w:p>
                <w:r><w:t>漢字</w:t></w:r>
                <w:r><w:rPr><w:snapToGrid w:val="0"/></w:rPr><w:t>漢字</w:t></w:r>
            </w:p>
            <w:sectPr>
                <w:pgSz w:w="12240" w:h="15840"/>
                <w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/>
                <w:docGrid w:type="linesAndChars" w:linePitch="312" w:charSpace="8192"/>
            </w:sectPr>
        </w:body></w:document>"#
    );
    let p_grid = first_para(&build_pkg(&grid_doc, &styles, &settings));
    let runs = &p_grid.lines[0].runs;
    assert_eq!(runs.len(), 2);
    // Run 0 snaps to 12.0pt per CJK char => 24.0pt total; Run 1 opts out (snapToGrid="0") => ~20.0pt.
    assert!(
        (runs[0].width_pt - 24.0).abs() < 0.05,
        "snapped run width expected 24.0pt, got {}",
        runs[0].width_pt
    );
    assert!(
        (f64::from(runs[0].glyphs[0].advance_pt) - 12.0).abs() < 0.05,
        "snapped CJK glyph advance expected 12.0pt"
    );
    assert!(
        runs[1].width_pt < 21.5,
        "w:snapToGrid='0' run must opt out of 12pt grid snapping: {}",
        runs[1].width_pt
    );

    // 2) Negative charSpace (-4096 => -1pt => 9.0pt char pitch) packs tighter.
    let neg_doc = grid_doc.replace(r#"w:charSpace="8192""#, r#"w:charSpace="-4096""#);
    let p_neg = first_para(&build_pkg(&neg_doc, &styles, &settings));
    assert!((p_neg.lines[0].runs[0].width_pt - 18.0).abs() < 0.05);

    // 3) snapToChars suppresses autoSpaceDE between CJK and Latin while linesAndChars preserves it.
    let mixed_lac = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
            <w:p><w:r><w:rPr><w:rFonts w:eastAsia="Noto Sans CJK JP"/></w:rPr><w:t>漢a字</w:t></w:r></w:p>
            <w:sectPr>
                <w:pgSz w:w="12240" w:h="15840"/>
                <w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/>
                <w:docGrid w:type="linesAndChars" w:charSpace="8192"/>
            </w:sectPr>
        </w:body></w:document>"#
    );
    let mixed_snap = mixed_lac.replace("linesAndChars", "snapToChars");
    let p_lac = first_para(&build_pkg(&mixed_lac, &styles, &settings));
    let p_snap = first_para(&build_pkg(&mixed_snap, &styles, &settings));
    let span_w = |p: &ParagraphBox| {
        let r = &p.lines[0].runs;
        r.last().expect("last").x_pt + r.last().expect("last").width_pt - r[0].x_pt
    };
    let w_lac = span_w(&p_lac);
    let w_snap = span_w(&p_snap);
    assert!(
        w_lac > w_snap + 3.0,
        "linesAndChars must keep autoSpaceDE (~5pt total) while snapToChars omits it: lac={w_lac}, snap={w_snap}"
    );

    // 4) Character-unit indents (leftChars=200 => 2*12=24pt, firstLineChars=150 => 18pt, rightChars=100 => 12pt)
    // and adjustRightInd snapping right-aligned text in a non-grid-multiple column width (100pt -> 8*12 = 96pt).
    let ind_doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
            <w:p>
                <w:pPr><w:ind w:left="100" w:leftChars="200" w:firstLineChars="150"/></w:pPr>
                <w:r><w:t>漢</w:t></w:r>
            </w:p>
            <w:p>
                <w:pPr><w:jc w:val="right"/><w:adjustRightInd w:val="1"/></w:pPr>
                <w:r><w:t>漢</w:t></w:r>
            </w:p>
            <w:p>
                <w:pPr><w:jc w:val="right"/><w:adjustRightInd w:val="0"/></w:pPr>
                <w:r><w:t>漢</w:t></w:r>
            </w:p>
            <w:sectPr>
                <w:pgSz w:w="2720" w:h="15840"/>
                <w:pgMar w:top="360" w:right="360" w:bottom="360" w:left="360"/>
                <w:docGrid w:type="linesAndChars" w:linePitch="312" w:charSpace="8192"/>
            </w:sectPr>
        </w:body></w:document>"#
    );
    let measurer = bundled_measurer();
    let pkg_ind = build_pkg(&ind_doc, &styles, &settings);
    let layout_ind =
        layout_document_full(&pkg_ind, &measurer, None, &LayoutOptions::default()).expect("ind");
    let blocks = &layout_ind.pages[0].columns[0].blocks;
    let BlockBox::Paragraph(p_ind) = &blocks[0] else {
        panic!("p_ind");
    };
    let BlockBox::Paragraph(p_adj_on) = &blocks[1] else {
        panic!("p_adj_on");
    };
    let BlockBox::Paragraph(p_adj_off) = &blocks[2] else {
        panic!("p_adj_off");
    };
    // leftChars=200 (24pt) + firstLineChars=150 (18pt) => x_pt = 42.0pt relative to column edge (18pt margin).
    assert!(
        (p_ind.lines[0].runs[0].x_pt - 18.0 - 42.0).abs() < 0.05,
        "char indents expected 42.0pt rel, got {}",
        p_ind.lines[0].runs[0].x_pt - 18.0
    );
    // col_width = 2720/20 - 36 = 100pt; with char_pitch=12pt, adjustRightInd="1" snaps right edge to 96pt (+18 margin = 114pt).
    let right_on = p_adj_on.lines[0].runs[0].x_pt + p_adj_on.lines[0].runs[0].width_pt - 18.0;
    let right_off = p_adj_off.lines[0].runs[0].x_pt + p_adj_off.lines[0].runs[0].width_pt - 18.0;
    assert!(
        (right_on - 96.0).abs() < 0.05,
        "adjustRightInd=1 right={right_on}"
    );
    assert!(
        (right_off - 100.0).abs() < 0.05,
        "adjustRightInd=0 right={right_off}"
    );
}

#[test]
fn d12_incremental_parity_holds_for_ea_typography_and_doc_grid_edits() {
    let styles = normal_styles_xml(20);
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
            <w:p><w:pPr><w:topLinePunct/><w:ind w:firstLineChars="200"/></w:pPr><w:r><w:t>「漢字テスト。」</w:t></w:r></w:p>
            <w:p><w:r><w:t>二番目の段落。</w:t></w:r></w:p>
            <w:sectPr>
                <w:pgSz w:w="12240" w:h="15840"/>
                <w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/>
                <w:docGrid w:type="linesAndChars" w:linePitch="312" w:charSpace="4096"/>
            </w:sectPr>
        </w:body></w:document>"#
    );
    let pkg = build_pkg(&doc, &styles, &settings);
    let mut store = TreePackageStore::new(pkg);
    let measurer = bundled_measurer();
    let mut cache = IncrementalLayoutCache::new();
    let opts = LayoutOptions::default();

    let snap0 = store.package().clone();
    let inc0 = layout_document_incremental(&snap0, &measurer, None, &opts, &mut cache, None)
        .expect("inc0");
    let full0 = layout_document_full(&snap0, &measurer, None, &opts).expect("full0");
    assert_eq!(inc0.pages, full0.pages);

    // Edit second paragraph and verify incremental matches full layout.
    let paras = store.body().index().paragraphs().to_vec();
    let p2_id = paras[1];

    let chg = store
        .transact_story(
            StoryScope::Body,
            [TreeDocOp::InsertText {
                paragraph_id: p2_id,
                offset: 0,
                text: "更新された。「引用」".to_owned(),
            }],
            TransactionOptions::interactive(),
        )
        .expect("apply op");
    let snap1 = store.package().clone();
    let inc1 = layout_document_incremental(&snap1, &measurer, None, &opts, &mut cache, Some(&chg))
        .expect("inc1");
    let full1 = layout_document_full(&snap1, &measurer, None, &opts).expect("full1");
    assert_eq!(inc1.pages, full1.pages);
}

#[test]
fn cross_atom_kinsoku_does_not_split_across_tab_break_or_inline_drawing() {
    let styles = normal_styles_xml(24);
    let empty_settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);

    let probe_doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
            <w:p><w:r><w:t>あいうえおかきく</w:t></w:r></w:p>
            <w:sectPr><w:pgSz w:w="12240" w:h="7200"/><w:pgMar w:top="360" w:right="360" w:bottom="360" w:left="360"/></w:sectPr>
        </w:body></w:document>"#
    );
    let probe = first_para(&build_pkg(&probe_doc, &styles, &empty_settings));
    let w_8 = probe.lines[0].runs[0].width_pt;
    let col_8_twips = ((w_8 + 0.5 + 36.0) * 20.0).round() as u32;

    // 152400 EMUs = 12pt inline drawing spacer.
    let wp_ns = "http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing";
    let inline_drawing = format!(
        r#"<w:drawing><wp:inline xmlns:wp="{wp_ns}"><wp:extent cx="152400" cy="152400"/><wp:docPr id="1" name="Dot"/></wp:inline></w:drawing>"#
    );
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
            <w:p><w:pPr><w:overflowPunct w:val="0"/></w:pPr>
                <w:r><w:rPr><w:lang w:eastAsia="ja-JP"/></w:rPr><w:t>あいうえおかきく</w:t><w:tab/><w:t>。</w:t></w:r>
            </w:p>
            <w:p><w:pPr><w:overflowPunct w:val="0"/></w:pPr>
                <w:r><w:rPr><w:lang w:eastAsia="ja-JP"/></w:rPr><w:t>あいうえおかきく</w:t><w:br/><w:t>。</w:t></w:r>
            </w:p>
            <w:p><w:pPr><w:overflowPunct w:val="0"/></w:pPr>
                <w:r><w:rPr><w:lang w:eastAsia="ja-JP"/></w:rPr><w:t>あいうえおかきく</w:t>{inline_drawing}<w:t>。</w:t></w:r>
            </w:p>
            <w:sectPr><w:pgSz w:w="{col_8_twips}" w:h="7200"/><w:pgMar w:top="360" w:right="360" w:bottom="360" w:left="360"/></w:sectPr>
        </w:body></w:document>"#
    );
    let pkg = build_pkg(&doc, &styles, &empty_settings);
    let measurer = bundled_measurer();
    let layout =
        layout_document_full(&pkg, &measurer, None, &LayoutOptions::default()).expect("layout");
    let blocks = &layout.pages[0].columns[0].blocks;
    for (idx, label) in [(0, "tab"), (1, "br"), (2, "inline_drawing")] {
        let BlockBox::Paragraph(p) = &blocks[idx] else {
            panic!("expected paragraph {idx}");
        };
        assert_eq!(
            p.lines[0].runs[0].glyphs.len(),
            8,
            "kinsoku must NOT pull 'く' across {label} onto next line"
        );
    }
}

#[test]
fn top_line_punct_shifts_trailing_spacer_and_skips_leading_note_ref() {
    let styles = normal_styles_xml(24);
    let empty_settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let wp_ns = "http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing";
    let inline_drawing = format!(
        r#"<w:drawing><wp:inline xmlns:wp="{wp_ns}"><wp:extent cx="152400" cy="152400"/><wp:docPr id="1" name="Dot"/></wp:inline></w:drawing>"#
    );

    // 1) Leading '「' with a trailing inline drawing spacer on the same line:
    // topLinePunct must compress '「' AND shift the trailing inline spacer left by compress_pt.
    let doc_on = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
            <w:p><w:pPr><w:topLinePunct/></w:pPr>
                <w:r><w:t>「あいうえおか</w:t>{inline_drawing}</w:r>
            </w:p>
            <w:sectPr><w:pgSz w:w="12240" w:h="7200"/><w:pgMar w:top="360" w:right="360" w:bottom="360" w:left="360"/></w:sectPr>
        </w:body></w:document>"#
    );
    let doc_off = doc_on.replace("<w:topLinePunct/>", "");
    let p_on = first_para(&build_pkg(&doc_on, &styles, &empty_settings));
    let p_off = first_para(&build_pkg(&doc_off, &styles, &empty_settings));
    let compress = f64::from(p_off.lines[0].runs[0].glyphs[0].advance_pt) * 0.5;
    assert!(compress > 1.0);
    assert_eq!(p_on.lines[0].spacers.len(), 1);
    assert_eq!(p_off.lines[0].spacers.len(), 1);
    let sp_on_x = p_on.lines[0].spacers[0].x_pt;
    let sp_off_x = p_off.lines[0].spacers[0].x_pt;
    assert!(
        ((sp_off_x - sp_on_x) - compress).abs() < 0.05,
        "trailing inline spacer must shift left by {compress}: off={sp_off_x}, on={sp_on_x}"
    );

    // Tight column fits "「あいう" + drawing on 1 line with topLinePunct (uses width bonus).
    let tight_w = p_on.lines[0].spacers[0].x_pt + p_on.lines[0].spacers[0].width_pt - 18.0 + 0.5;
    let tight_twips = ((tight_w + 36.0) * 20.0).round() as u32;
    let doc_tight_on = doc_on.replace(r#"w:w="12240""#, &format!(r#"w:w="{tight_twips}""#));
    let doc_tight_off = doc_off.replace(r#"w:w="12240""#, &format!(r#"w:w="{tight_twips}""#));
    let p_tight_on = first_para(&build_pkg(&doc_tight_on, &styles, &empty_settings));
    let p_tight_off = first_para(&build_pkg(&doc_tight_off, &styles, &empty_settings));
    assert_eq!(p_tight_on.lines.len(), 1);
    assert_eq!(p_tight_off.lines.len(), 2);

    // 2) Leading NoteRef (<w:footnoteReference w:id="1"/>) followed by "「あいう":
    // topLinePunct must NOT compress the footnote marker run.
    let doc_fn_on = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
            <w:p><w:pPr><w:topLinePunct/></w:pPr>
                <w:r><w:footnoteReference w:id="1"/><w:t>「あいう</w:t></w:r>
            </w:p>
            <w:sectPr><w:pgSz w:w="12240" w:h="7200"/><w:pgMar w:top="360" w:right="360" w:bottom="360" w:left="360"/></w:sectPr>
        </w:body></w:document>"#
    );
    let doc_fn_off = doc_fn_on.replace("<w:topLinePunct/>", "");
    let p_fn_on = first_para(&build_pkg(&doc_fn_on, &styles, &empty_settings));
    let p_fn_off = first_para(&build_pkg(&doc_fn_off, &styles, &empty_settings));
    assert!(
        (p_fn_on.lines[0].runs[0].width_pt - p_fn_off.lines[0].runs[0].width_pt).abs() < 1e-6,
        "leading NoteRef run must not be compressed by topLinePunct"
    );
    assert!(
        (f64::from(p_fn_on.lines[0].runs[0].glyphs[0].x_pt) - p_fn_on.lines[0].runs[0].x_pt).abs()
            < 1e-4,
        "leading NoteRef glyph must remain unshifted"
    );
}

#[test]
fn strict_first_and_last_chars_coexists_with_custom_no_line_breaks_before_and_after() {
    let styles = normal_styles_xml(24);
    let empty_settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let strict_custom_settings = format!(
        r#"<w:settings xmlns:w="{WML_NS}">
            <w:strictFirstAndLastChars/>
            <w:noLineBreaksBefore w:lang="ja-JP" w:val="★。、"/>
            <w:noLineBreaksAfter w:lang="ja-JP" w:val="☆「"/>
        </w:settings>"#
    );

    let probe_doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
            <w:p><w:r><w:t>あいうえおかきく</w:t></w:r></w:p>
            <w:sectPr><w:pgSz w:w="12240" w:h="7200"/><w:pgMar w:top="360" w:right="360" w:bottom="360" w:left="360"/></w:sectPr>
        </w:body></w:document>"#
    );
    let probe = first_para(&build_pkg(&probe_doc, &styles, &empty_settings));
    let w_8: f64 = probe.lines[0].runs[0].glyphs[..8]
        .iter()
        .map(|g| f64::from(g.advance_pt))
        .sum();
    let col_8_twips = ((w_8 + 0.5 + 36.0) * 20.0).round() as u32;

    let before_text = "あいうえおかきく★さし";
    let before_doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
            <w:p><w:pPr><w:overflowPunct w:val="0"/></w:pPr>
                <w:r><w:rPr><w:lang w:eastAsia="ja-JP"/></w:rPr><w:t>{before_text}</w:t></w:r>
            </w:p>
            <w:sectPr><w:pgSz w:w="{col_8_twips}" w:h="7200"/><w:pgMar w:top="360" w:right="360" w:bottom="360" w:left="360"/></w:sectPr>
        </w:body></w:document>"#
    );
    let p_before = first_para(&build_pkg(&before_doc, &styles, &strict_custom_settings));
    assert!(
        !line_text(&p_before, 1, before_text).starts_with('★'),
        "strictFirstAndLastChars must not discard noLineBreaksBefore='★'"
    );

    let after_text = "あいうえおかき☆さし";
    let after_doc = before_doc.replace(before_text, after_text);
    let p_after = first_para(&build_pkg(&after_doc, &styles, &strict_custom_settings));
    assert!(
        !line_text(&p_after, 0, after_text).ends_with('☆'),
        "strictFirstAndLastChars must not discard noLineBreaksAfter='☆'"
    );
}
