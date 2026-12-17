use super::*;

#[test]
fn master_subdoc_placeholder_lays_out_deterministically_with_d12_parity() {
    use rocx_store::{LifecycleOp, TransactionOptions, TreeDocOp, TreePackageStore};

    let mut store = TreePackageStore::new(OoxmlPackage::new_blank());
    let first_p = store.body().index().paragraphs()[0];
    store
        .transact_story(
            rocx_store::StoryScope::Body,
            [TreeDocOp::InsertText {
                paragraph_id: first_p,
                offset: 0,
                text: "Master Title".to_owned(),
            }],
            TransactionOptions::interactive(),
        )
        .unwrap();
    store
        .apply_lifecycle_op(
            &LifecycleOp::InsertSubDocument {
                insert_after_block_id: Some(first_p),
                target_path: "chapters/ch1.docx".to_owned(),
            },
            TransactionOptions::interactive(),
        )
        .unwrap();

    let measurer = bundled_measurer();
    let mut cache = crate::IncrementalLayoutCache::new();
    let opts = LayoutOptions::default();
    let full_1 = layout_document_full(store.package(), &measurer, None, &opts).unwrap();
    let inc_1 = crate::layout_document_incremental(
        store.package(),
        &measurer,
        None,
        &opts,
        &mut cache,
        None,
    )
    .unwrap();
    assert_eq!(full_1.pages.len(), 1);
    assert_eq!(
        full_1.pages[0].content_hash(),
        inc_1.pages[0].content_hash()
    );

    let subdoc_box = full_1.pages[0].columns[0]
        .blocks
        .iter()
        .find_map(|b| match b {
            BlockBox::SubDocument(s) => Some(s),
            _ => None,
        })
        .expect("expected laid-out SubDocumentBox placeholder");
    assert_eq!(subdoc_box.target_path, "chapters/ch1.docx");
    assert!(subdoc_box.rect.height() >= 24.0);
    assert!(subdoc_box.rect.width() >= 100.0);

    let change = store
        .transact_story(
            rocx_store::StoryScope::Body,
            [TreeDocOp::InsertText {
                paragraph_id: first_p,
                offset: 12,
                text: " Edited".to_owned(),
            }],
            TransactionOptions::interactive(),
        )
        .unwrap();
    let full_2 = layout_document_full(store.package(), &measurer, None, &opts).unwrap();
    let inc_2 = crate::layout_document_incremental(
        store.package(),
        &measurer,
        None,
        &opts,
        &mut cache,
        Some(&change),
    )
    .unwrap();
    assert_eq!(
        full_2.pages[0].content_hash(),
        inc_2.pages[0].content_hash()
    );
}

#[test]
fn word_spacing_control_desired_pct_scales_spaces_and_justified_min_max_clamps() {
    use rocx_contracts::{HyphenationSettings, WordSpacingControl};
    use rocx_store::{LifecycleOp, TransactionOptions, TreePackageStore};

    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:rFonts w:ascii="Calibri" w:hAnsi="Calibri"/><w:sz w:val="22"/></w:rPr></w:style></w:styles>"#
    );
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let tokens = vec!["o"; 33].join(" ");
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p><w:r><w:t xml:space="preserve">alpha beta gamma delta</w:t></w:r></w:p>
                <w:p><w:pPr><w:jc w:val="both"/></w:pPr><w:r><w:t xml:space="preserve">alpha beta gamma delta</w:t></w:r></w:p>
                <w:p><w:pPr><w:jc w:val="both"/></w:pPr><w:r><w:t xml:space="preserve">{tokens}</w:t></w:r></w:p>
                <w:sectPr><w:pgSz w:w="3400" w:h="15840"/><w:pgMar w:top="720" w:right="360" w:bottom="720" w:left="360"/></w:sectPr>
            </w:body></w:document>"#
    );
    let pkg = crate::tests::build_test_pkg_extra(&doc, &styles, &settings, None, None, &[]);
    let measurer = bundled_measurer();
    let mut store = TreePackageStore::new(pkg);

    let default_layout =
        layout_document_full(store.package(), &measurer, None, &LayoutOptions::default())
            .expect("default");
    let scaled = HyphenationSettings {
        word_spacing: WordSpacingControl {
            enabled: true,
            min_pct: 70,
            desired_pct: 140,
            max_pct: 160,
        },
        ..HyphenationSettings::default()
    };
    store
        .apply_lifecycle_op(
            &LifecycleOp::SetHyphenationSettings(scaled),
            TransactionOptions::interactive(),
        )
        .expect("set word spacing");
    let ws_layout =
        layout_document_full(store.package(), &measurer, None, &LayoutOptions::default())
            .expect("scaled");

    let BlockBox::Paragraph(def_left) = &default_layout.pages[0].columns[0].blocks[0] else {
        panic!("p0");
    };
    let BlockBox::Paragraph(ws_left) = &ws_layout.pages[0].columns[0].blocks[0] else {
        panic!("p0 ws");
    };
    assert!(
        (ws_left.lines[0].runs[0].width_pt - def_left.lines[0].runs[0].width_pt).abs() < 1e-6,
        "Left-aligned paragraph must ignore WordSpacingControl"
    );

    let BlockBox::Paragraph(def_just_last) = &default_layout.pages[0].columns[0].blocks[1] else {
        panic!("p1");
    };
    let BlockBox::Paragraph(ws_just_last) = &ws_layout.pages[0].columns[0].blocks[1] else {
        panic!("p1 ws");
    };
    assert!(
        ws_just_last.lines[0].runs[0].width_pt > def_just_last.lines[0].runs[0].width_pt + 0.5,
        "desired_pct=140 must widen justified word spaces"
    );
    assert_ne!(default_layout.layout_hash(), ws_layout.layout_hash());

    // Justified shrink branch: MultiLine layout shrinks word spaces down to min_pct=60 when enabled,
    // while min_pct=98 rejects that tighter packing; also verify compute_justified_space_extra bounds.
    let shrink_opts = LayoutOptions {
        paragraph_composer: Some(rocx_contracts::ParagraphComposerMode::MultiLine),
        ..LayoutOptions::default()
    };

    let tight_min = HyphenationSettings {
        word_spacing: WordSpacingControl {
            enabled: true,
            min_pct: 98,
            desired_pct: 100,
            max_pct: 133,
        },
        ..HyphenationSettings::default()
    };
    store
        .apply_lifecycle_op(
            &LifecycleOp::SetHyphenationSettings(tight_min),
            TransactionOptions::interactive(),
        )
        .expect("set tight min_pct");
    let tight_ml =
        layout_document_full(store.package(), &measurer, None, &shrink_opts).expect("tight ml");

    let allow_shrink_cfg = HyphenationSettings {
        word_spacing: WordSpacingControl {
            enabled: true,
            min_pct: 60,
            desired_pct: 100,
            max_pct: 133,
        },
        ..HyphenationSettings::default()
    };
    store
        .apply_lifecycle_op(
            &LifecycleOp::SetHyphenationSettings(allow_shrink_cfg),
            TransactionOptions::interactive(),
        )
        .expect("set min_pct=60");
    let shrunk_ml =
        layout_document_full(store.package(), &measurer, None, &shrink_opts).expect("shrunk ml");

    let BlockBox::Paragraph(p_tight) = &tight_ml.pages[0].columns[0].blocks[2] else {
        panic!("p2 tight");
    };
    let BlockBox::Paragraph(p_shrunk) = &shrunk_ml.pages[0].columns[0].blocks[2] else {
        panic!("p2 shrunk");
    };
    assert!(
        p_shrunk.lines.len() < p_tight.lines.len()
            && p_shrunk.lines[0].utf16_end > p_tight.lines[0].utf16_end,
        "allowing min_pct=60 shrink in MultiLine must pack more tokens onto line 0 ({} vs {}) and reduce line count ({} vs {})",
        p_shrunk.lines[0].utf16_end,
        p_tight.lines[0].utf16_end,
        p_shrunk.lines.len(),
        p_tight.lines.len(),
    );
    // Line 0 in p_shrunk must compress inter-word space deltas strictly tighter than p_tight.
    let shrunk_l0_run = &p_shrunk.lines[0].runs[0];
    let tight_l0_run = &p_tight.lines[0].runs[0];
    let min_gap = |run: &crate::model::PositionedRun| {
        run.glyphs
            .windows(2)
            .map(|w| w[1].x_pt - w[0].x_pt)
            .fold(f32::INFINITY, f32::min)
    };
    assert!(
        min_gap(shrunk_l0_run) < min_gap(tight_l0_run) - 0.1
            && tight_l0_run.glyphs.len() < shrunk_l0_run.glyphs.len(),
        "MultiLine shrink must compress space gaps on line 0 ({} vs {})",
        min_gap(shrunk_l0_run),
        min_gap(tight_l0_run),
    );

    use super::super::{LineAlignSpec, compute_justified_space_extra};
    use crate::cascade::ParagraphAlignment;
    use std::collections::BTreeSet;

    let mut base_run = p_shrunk.lines[0].runs[0].clone();
    let mut space_glyph = base_run.glyphs[0];
    space_glyph.advance_pt = 10.0;
    base_run.glyphs = Arc::from(vec![space_glyph]);
    let dummy_runs = vec![base_run];
    let mut eligible = BTreeSet::new();
    eligible.insert((0usize, 0usize));
    let reject_spec = LineAlignSpec {
        align: ParagraphAlignment::Both,
        is_rtl: false,
        start_rel: 0.0,
        end_rel: 95.0,
        is_last_line: false,
        ended_by_manual_break: false,
        ended_by_page_break: false,
        unstretched_manual_breaks: false,
        page_break_lines_stretch: true,
        forget_last_tab_alignment: false,
        allow_justified_shrink: true,
        word_spacing: WordSpacingControl {
            enabled: true,
            min_pct: 90,
            desired_pct: 100,
            max_pct: 133,
        },
    };
    assert_eq!(
        compute_justified_space_extra(&reject_spec, &eligible, &dummy_runs, 100.0),
        None,
        "excessive shrink -5pt on 10pt spaces with min_pct=90 (min_extra=-1pt) must be rejected"
    );
    let accept_spec = LineAlignSpec {
        word_spacing: WordSpacingControl {
            enabled: true,
            min_pct: 50,
            desired_pct: 100,
            max_pct: 133,
        },
        ..reject_spec
    };
    assert_eq!(
        compute_justified_space_extra(&accept_spec, &eligible, &dummy_runs, 99.0),
        Some(-4.0),
        "min_pct=50 accepts -4pt shrink inside [-5pt, 0]"
    );
    let clamp_tol_spec = LineAlignSpec {
        word_spacing: WordSpacingControl {
            enabled: true,
            min_pct: 90,
            desired_pct: 100,
            max_pct: 133,
        },
        end_rel: 98.8,
        ..reject_spec
    };
    assert_eq!(
        compute_justified_space_extra(&clamp_tol_spec, &eligible, &dummy_runs, 100.0),
        Some(-1.0),
        "extra within 0.5pt tolerance of min_extra clamps strictly to min_extra (-1.0pt)"
    );
}

#[test]
fn wrap_reflow_move_word_moves_hyphenated_word_across_page_break() {
    use rocx_contracts::{HyphenationAcrossPageRule, HyphenationSettings};
    use rocx_store::{LifecycleOp, TransactionOptions, TreePackageStore};

    const WP_NS: &str = "http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing";
    const A_NS: &str = "http://schemas.openxmlformats.org/drawingml/2006/main";
    const WPS_NS: &str = "http://schemas.microsoft.com/office/word/2010/wordprocessingShape";

    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:rFonts w:ascii="Calibri" w:hAnsi="Calibri"/><w:sz w:val="22"/></w:rPr></w:style></w:styles>"#
    );
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    // Content width = 5000 - 720 = 4280 twips = 214pt. Left wrapSquare obstacle = 106pt wide (1346200 EMU)
    // x 36pt tall (457200 EMU), leaving 108pt usable text width on page 0 beside the shape.
    // Page height = 1500 - 720 = 780 twips = 39pt (holds 2 lines per page).
    let text = "First line is quite nice. Hello internationalization gamma delta epsilon zeta";
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:wp="{WP_NS}" xmlns:a="{A_NS}" xmlns:wps="{WPS_NS}"><w:body>
                <w:p>
                    <w:r><w:drawing>
                        <wp:anchor behindDoc="0" allowOverlap="1" distT="0" distB="0" distL="0" distR="0">
                            <wp:positionH relativeFrom="margin"><wp:posOffset>0</wp:posOffset></wp:positionH>
                            <wp:positionV relativeFrom="margin"><wp:posOffset>0</wp:posOffset></wp:positionV>
                            <wp:extent cx="1346200" cy="457200"/>
                            <wp:wrapSquare wrapText="bothSides"/>
                            <wp:docPr id="90" name="HyphWrapAnchor"/>
                            <a:graphic><a:graphicData uri="http://schemas.microsoft.com/office/word/2010/wordprocessingShape">
                                <wps:wsp>
                                    <wps:cNvSpPr/>
                                    <wps:spPr>
                                        <a:xfrm><a:off x="0" y="0"/><a:ext cx="1346200" cy="457200"/></a:xfrm>
                                        <a:prstGeom prst="rect"><a:avLst/></a:prstGeom>
                                    </wps:spPr>
                                    <wps:bodyPr/>
                                </wps:wsp>
                            </a:graphicData></a:graphic>
                        </wp:anchor>
                    </w:drawing></w:r>
                    <w:r><w:t xml:space="preserve">{text}</w:t></w:r>
                </w:p>
                <w:sectPr><w:pgSz w:w="5000" w:h="1500"/><w:pgMar w:top="360" w:right="360" w:bottom="360" w:left="360"/></w:sectPr>
            </w:body></w:document>"#
    );
    let pkg = crate::tests::build_test_pkg_extra(&doc, &styles, &settings, None, None, &[]);
    let measurer = bundled_measurer();
    let mut store = TreePackageStore::new(pkg);

    let allow_cfg = HyphenationSettings {
        auto_hyphenation: true,
        hyphenation_zone_twips: 100,
        across_page_rule: HyphenationAcrossPageRule::Allow,
        ..HyphenationSettings::default()
    };
    store
        .apply_lifecycle_op(
            &LifecycleOp::SetHyphenationSettings(allow_cfg),
            TransactionOptions::interactive(),
        )
        .expect("allow");
    let allow_layout =
        layout_document_full(store.package(), &measurer, None, &LayoutOptions::default())
            .expect("allow layout");
    let BlockBox::Paragraph(allow_p0) = &allow_layout.pages[0].columns[0].blocks[0] else {
        panic!("allow p0");
    };
    assert_eq!(allow_p0.lines.len(), 2);
    assert!(
        allow_p0.lines[1].ended_with_hyphen,
        "Allow setup must end page 0 wrap-reflow line 1 with hyphen"
    );

    let move_word_cfg = HyphenationSettings {
        across_page_rule: HyphenationAcrossPageRule::MoveWord,
        ..allow_cfg
    };
    store
        .apply_lifecycle_op(
            &LifecycleOp::SetHyphenationSettings(move_word_cfg),
            TransactionOptions::interactive(),
        )
        .expect("move_word");
    let mw_layout =
        layout_document_full(store.package(), &measurer, None, &LayoutOptions::default())
            .expect("move word wrap layout");
    assert!(mw_layout.total_pages() >= 2);
    let BlockBox::Paragraph(mw_p0) = &mw_layout.pages[0].columns[0].blocks[0] else {
        panic!("mw p0");
    };
    let BlockBox::Paragraph(mw_p1) = &mw_layout.pages[1].columns[0].blocks[0] else {
        panic!("mw p1");
    };
    assert_eq!(
        mw_p0.lines.len(),
        2,
        "MoveWord in wrap-reflow must keep non-hyphenated preceding word on page 0 line 1 rather than popping whole line"
    );
    assert!(!mw_p0.lines[1].ended_with_hyphen);
    // Paragraph has 1 UTF-16 unit for the preceding <w:drawing> anchor atom before `text`.
    let word_u16 = 1 + text.find("internationalization").expect("word") as u32;
    assert_eq!(mw_p1.lines[0].utf16_start, word_u16);
}

#[test]
fn auto_hyphenation_edge_cases_zone_caps_punctuation_multiline_move_word_and_fallback() {
    use rocx_contracts::{HyphenationAcrossPageRule, HyphenationSettings, ParagraphComposerMode};
    use rocx_store::{LifecycleOp, TransactionOptions, TreePackageStore};

    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:rFonts w:ascii="Calibri" w:hAnsi="Calibri"/><w:sz w:val="22"/></w:rPr></w:style></w:styles>"#
    );
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p><w:r><w:t xml:space="preserve">Hello (internationalization), world</w:t></w:r></w:p>
                <w:p><w:r><w:t xml:space="preserve">Hello INTERNATIONALIZATION world</w:t></w:r></w:p>
                <w:sectPr><w:pgSz w:w="2880" w:h="15840"/><w:pgMar w:top="720" w:right="360" w:bottom="720" w:left="360"/></w:sectPr>
            </w:body></w:document>"#
    );
    let pkg = crate::tests::build_test_pkg_extra(&doc, &styles, &settings, None, None, &[]);
    let measurer = bundled_measurer();
    let mut store = TreePackageStore::new(pkg);

    // Large zone suppresses hyphenation; small zone enables punctuated hyphenation; hyphenate_caps=false skips CAPS.
    let wide_zone = HyphenationSettings {
        auto_hyphenation: true,
        hyphenation_zone_twips: 2160,
        hyphenate_caps: false,
        ..HyphenationSettings::default()
    };
    store
        .apply_lifecycle_op(
            &LifecycleOp::SetHyphenationSettings(wide_zone),
            TransactionOptions::interactive(),
        )
        .expect("wide zone");
    let wide_layout =
        layout_document_full(store.package(), &measurer, None, &LayoutOptions::default())
            .expect("wide layout");
    let BlockBox::Paragraph(p_wide) = &wide_layout.pages[0].columns[0].blocks[0] else {
        panic!("p0");
    };
    assert!(!p_wide.lines[0].ended_with_hyphen);

    let tight_no_caps = HyphenationSettings {
        auto_hyphenation: true,
        hyphenation_zone_twips: 40,
        hyphenate_caps: false,
        ..HyphenationSettings::default()
    };
    store
        .apply_lifecycle_op(
            &LifecycleOp::SetHyphenationSettings(tight_no_caps),
            TransactionOptions::interactive(),
        )
        .expect("tight no caps");
    let tight_layout =
        layout_document_full(store.package(), &measurer, None, &LayoutOptions::default())
            .expect("tight layout");
    let BlockBox::Paragraph(p_punct) = &tight_layout.pages[0].columns[0].blocks[0] else {
        panic!("p0 tight");
    };
    let BlockBox::Paragraph(p_caps_off) = &tight_layout.pages[0].columns[0].blocks[1] else {
        panic!("p1 caps off");
    };
    assert!(
        p_punct.lines[0].ended_with_hyphen,
        "punctuated '(internationalization),' must still auto-hyphenate"
    );
    assert!(
        !p_caps_off.lines[0].ended_with_hyphen,
        "hyphenate_caps=false must not hyphenate ALL-CAPS word"
    );

    let tight_caps_on = HyphenationSettings {
        hyphenate_caps: true,
        ..tight_no_caps
    };
    store
        .apply_lifecycle_op(
            &LifecycleOp::SetHyphenationSettings(tight_caps_on),
            TransactionOptions::interactive(),
        )
        .expect("caps on");
    let caps_on_layout =
        layout_document_full(store.package(), &measurer, None, &LayoutOptions::default())
            .expect("caps on layout");
    let BlockBox::Paragraph(p_caps_on) = &caps_on_layout.pages[0].columns[0].blocks[1] else {
        panic!("p1 caps on");
    };
    assert!(
        p_caps_on.lines[0].ended_with_hyphen,
        "hyphenate_caps=true must hyphenate ALL-CAPS word"
    );

    // MultiLine composer MoveWord across page + unbreakable-alone fallback.
    let doc_ml = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p><w:r><w:t xml:space="preserve">First line is quite nice. Hello internationalization gamma delta epsilon zeta.</w:t></w:r></w:p>
                <w:sectPr><w:pgSz w:w="2880" w:h="1500"/><w:pgMar w:top="360" w:right="360" w:bottom="360" w:left="360"/></w:sectPr>
            </w:body></w:document>"#
    );
    let mut ml_store = TreePackageStore::new(crate::tests::build_test_pkg_extra(
        &doc_ml,
        &styles,
        &settings,
        None,
        None,
        &[],
    ));
    ml_store
        .apply_lifecycle_op(
            &LifecycleOp::SetHyphenationSettings(HyphenationSettings {
                auto_hyphenation: true,
                hyphenation_zone_twips: 100,
                across_page_rule: HyphenationAcrossPageRule::MoveWord,
                ..HyphenationSettings::default()
            }),
            TransactionOptions::interactive(),
        )
        .expect("multiline moveword");
    let ml_opts = LayoutOptions {
        paragraph_composer: Some(ParagraphComposerMode::MultiLine),
        ..LayoutOptions::default()
    };
    let ml_layout =
        layout_document_full(ml_store.package(), &measurer, None, &ml_opts).expect("ml");
    assert!(ml_layout.total_pages() >= 2);
    let BlockBox::Paragraph(ml_p0) = &ml_layout.pages[0].columns[0].blocks[0] else {
        panic!("ml p0");
    };
    assert!(!ml_p0.lines.last().unwrap().ended_with_hyphen);

    // Solo hyphenated word on last line of page falls back gracefully when MoveWord cannot pull preceding word.
    let doc_solo = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p><w:r><w:t xml:space="preserve">First line is quite nice. Supercalifragilisticexpialidocious</w:t></w:r></w:p>
                <w:sectPr><w:pgSz w:w="2880" w:h="1500"/><w:pgMar w:top="360" w:right="360" w:bottom="360" w:left="360"/></w:sectPr>
            </w:body></w:document>"#
    );
    let mut solo_store = TreePackageStore::new(crate::tests::build_test_pkg_extra(
        &doc_solo,
        &styles,
        &settings,
        None,
        None,
        &[],
    ));
    solo_store
        .apply_lifecycle_op(
            &LifecycleOp::SetHyphenationSettings(HyphenationSettings {
                auto_hyphenation: true,
                hyphenation_zone_twips: 40,
                across_page_rule: HyphenationAcrossPageRule::MoveWord,
                ..HyphenationSettings::default()
            }),
            TransactionOptions::interactive(),
        )
        .expect("solo moveword");
    let solo_layout = layout_document_full(
        solo_store.package(),
        &measurer,
        None,
        &LayoutOptions::default(),
    )
    .expect("solo");
    assert!(solo_layout.total_pages() >= 2);
    let BlockBox::Paragraph(solo_p0) = &solo_layout.pages[0].columns[0].blocks[0] else {
        panic!("solo p0");
    };
    assert!(!solo_p0.lines.last().unwrap().ended_with_hyphen);
}

#[test]
fn border_padding_without_visible_borders_expands_outer_bounds_without_strokes() {
    let doc_el = r#"<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
            <w:body>
                <w:p>
                    <w:pPr>
                        <w:pBdr>
                            <w:top w:val="none" w:space="6"/>
                            <w:bottom w:val="none" w:space="10"/>
                            <w:left w:val="none" w:space="8"/>
                            <w:right w:val="none" w:space="12"/>
                        </w:pBdr>
                    </w:pPr>
                    <w:r><w:t>Padded paragraph</w:t></w:r>
                </w:p>
                <w:sectPr/>
            </w:body>
        </w:document>"#;
    let styles = r#"<w:styles xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style></w:styles>"#;
    let settings =
        r#"<w:settings xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"/>"#;
    let pkg = crate::tests::build_test_pkg_extra(doc_el, styles, settings, None, None, &[]);
    let measurer = bundled_measurer();
    let layout =
        layout_document_full(&pkg, &measurer, None, &LayoutOptions::default()).expect("layout");
    let BlockBox::Paragraph(para) = &layout.pages[0].columns[0].blocks[0] else {
        panic!("expected paragraph");
    };
    assert!(
        para.borders.is_empty(),
        "none-style borders must emit no strokes"
    );
    assert!(para.rect.height() >= para.content_rect.height() + 15.9);
    assert!(para.rect.width() >= para.content_rect.width() + 19.9);
}
