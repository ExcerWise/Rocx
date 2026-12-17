use std::sync::Arc;

use rocx_contracts::{DropCapMode, NodeId, ParagraphComposerMode, PartId};
use rocx_fonts::{DiscoveryMode, FontRegistry, ShapedTextMeasurer};
use rocx_store::WML_NS;

use super::*;
use crate::CompatibilityProfile;
use crate::cascade::{
    DropCapLayoutSpec, ParagraphAlignment, ResolvedParagraphStyle, ResolvedRunStyle,
};
use crate::line_break::{DEFAULT_FONT_FAMILY, EMPTY_KINSOKU_SETTINGS};
use crate::section::CharGridSpec;

fn test_compat(modern: bool) -> CompatibilityProfile {
    let compat_xml = if modern {
        r#"<w:compat><w:compatSetting w:name="compatibilityMode" w:uri="http://schemas.microsoft.com/office/word" w:val="15"/></w:compat>"#
    } else {
        ""
    };
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p/><w:sectPr/></w:body></w:document>"#
    );
    let styles = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}">{compat_xml}</w:settings>"#);
    let pkg = crate::tests::build_test_pkg(&doc, &styles, &settings, None, None);
    CompatibilityProfile::from_package(&pkg)
}

fn text_atom(text: &str, style: &ResolvedRunStyle) -> LineAtom {
    LineAtom::Text(TextAtom {
        node_id: NodeId(1),
        text: text.to_owned(),
        utf16_start: 0,
        utf16_len: text.encode_utf16().count() as u32,
        style: style.clone(),
        hyperlink: None,
        kind: PositionedRunKind::Text,
        revision_decoration: None,
    })
}

fn run_style(size_pt: f32) -> ResolvedRunStyle {
    let mut s = ResolvedRunStyle::default();
    s.font_family = Some(Arc::from(DEFAULT_FONT_FAMILY));
    s.font_size_pt = size_pt;
    s
}

fn make_para_style(
    alignment: ParagraphAlignment,
    default_run_style: ResolvedRunStyle,
    drop_cap: Option<DropCapLayoutSpec>,
) -> ResolvedParagraphStyle {
    let mut p = ResolvedParagraphStyle::default();
    p.alignment = alignment;
    p.default_run_style = default_run_style;
    p.drop_cap = drop_cap.map(Arc::new);
    p
}

fn build_ctx<'a>(
    part: &'a PartId,
    para_style: &'a ResolvedParagraphStyle,
    compat: &'a CompatibilityProfile,
    measurer: &'a ShapedTextMeasurer,
    col_width: f64,
) -> LineBuildCtx<'a> {
    LineBuildCtx {
        part_id: part,
        paragraph_id: NodeId(1),
        para_style,
        marker: None,
        col_width,
        default_tab_stop_pt: 36.0,
        compat,
        measurer,
        empty_ascent_pt: 11.0,
        empty_height_pt: 14.0,
        para_has_cjk: false,
        grid_pitch_pt: None,
        char_grid: CharGridSpec::default(),
        default_ea_font_size_pt: 10.0,
        kinsoku_settings: EMPTY_KINSOKU_SETTINGS,
        default_ea_lang: None,
        note_marks: None,
        active_note_id: None,
        display_math_align: None,
        change_markers: &[],
        ppr_change_author: None,
        has_section_break: false,
        no_wrap: false,
        vertical_mode: rocx_fonts::VerticalLayoutMode::Horizontal,
        paragraph_composer: ParagraphComposerMode::MultiLine,
        hyphenation: rocx_contracts::HyphenationSettings::default(),
        hyphenators: crate::line_break::bundled_hyphenator_registry(),
    }
}

#[test]
fn ragged_balancing_avoids_extreme_short_intermediate_line() {
    let measurer = ShapedTextMeasurer::new(Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly)));
    let part = PartId::new("word/document.xml").expect("part");
    let compat = test_compat(true);
    let style = run_style(11.0);
    let para_style = make_para_style(ParagraphAlignment::Left, style.clone(), None);
    let probe_ctx = build_ctx(&part, &para_style, &compat, &measurer, 400.0);
    let w_line0 = measure_text_advance(&probe_ctx, "alpha beta gamma", &style).expect("m");
    // Set col_width so Greedy packs "alpha beta gamma" on line 0 and strands "oo" alone
    // before "supercalifragilistic", while MultiLine pulls "gamma" onto line 1 with "oo".
    let ctx = build_ctx(&part, &para_style, &compat, &measurer, w_line0 + 2.0);
    let atoms = vec![text_atom(
        "alpha beta gamma oo supercalifragilistic trailing words",
        &style,
    )];
    let lines = compose_atoms_multi_line(&ctx, &atoms)
        .expect("compose")
        .expect("should produce multi-line breaks");
    assert!(lines.len() >= 3);
    let line_text = |idx: usize| -> String {
        lines[idx]
            .0
            .iter()
            .filter_map(|a| match a {
                LineAtom::Text(t) => Some(t.text.as_str()),
                _ => None,
            })
            .collect()
    };
    let l0 = line_text(0);
    let l1 = line_text(1);
    assert!(
        l1.trim().contains("gamma"),
        "expected MultiLine to balance line 1 by pulling 'gamma' down: l0={l0:?}, l1={l1:?}"
    );
}

#[test]
fn soft_hyphen_and_consecutive_hyphen_penalties_govern_breaks() {
    let measurer = ShapedTextMeasurer::new(Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly)));
    let part = PartId::new("word/document.xml").expect("part");
    let compat = test_compat(true);
    let style = run_style(11.0);
    let para_style = make_para_style(ParagraphAlignment::Both, style.clone(), None);
    let ctx = build_ctx(&part, &para_style, &compat, &measurer, 110.0);
    let shy = LineAtom::SoftHyphen(SoftHyphenAtom {
        node_id: NodeId(2),
        utf16_start: 10,
        utf16_len: 1,
    });
    let atoms = vec![
        text_atom("alpha beta su", &style),
        shy,
        text_atom("percalifragilistic ending words", &style),
    ];
    let lines = compose_atoms_multi_line(&ctx, &atoms)
        .expect("compose")
        .expect("multi-line");
    assert!(lines.len() >= 2);
    // SoftHyphen must be preserved in atom stream exactly once.
    let shy_count: usize = lines
        .iter()
        .flat_map(|l| l.0.iter())
        .filter(|a| matches!(a, LineAtom::SoftHyphen(_)))
        .count();
    assert_eq!(shy_count, 1);
}

#[test]
fn justified_space_shrink_differs_between_modern_and_legacy_compat() {
    let measurer = ShapedTextMeasurer::new(Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly)));
    let part = PartId::new("word/document.xml").expect("part");
    let modern = test_compat(true);
    let legacy = test_compat(false);
    let style = run_style(11.0);
    let para_style = make_para_style(ParagraphAlignment::Both, style.clone(), None);
    let sample = "word1 word2 word3 word4 word5";
    let w_sample = measure_text_advance(
        &build_ctx(&part, &para_style, &modern, &measurer, 300.0),
        sample,
        &style,
    )
    .expect("measure");
    // Set col_width 2pt narrower than natural width of 5 words so Modern shrinks into 1+tail vs 2 lines.
    let atoms = vec![text_atom(
        &format!("{sample} tail1 tail2 tail3 tail4 tail5"),
        &style,
    )];
    let ctx_modern = build_ctx(&part, &para_style, &modern, &measurer, w_sample - 2.0);
    let ctx_legacy = build_ctx(&part, &para_style, &legacy, &measurer, w_sample - 2.0);
    let res_modern = compose_atoms_multi_line(&ctx_modern, &atoms)
        .expect("modern")
        .expect("multi");
    let res_legacy = compose_atoms_multi_line(&ctx_legacy, &atoms)
        .expect("legacy")
        .expect("multi");
    let first_line_text = |res: &[(Vec<LineAtom>, bool, bool)]| -> String {
        res[0]
            .0
            .iter()
            .filter_map(|a| match a {
                LineAtom::Text(t) => Some(t.text.as_str()),
                _ => None,
            })
            .collect()
    };
    let fm = first_line_text(&res_modern);
    let fl = first_line_text(&res_legacy);
    assert!(
        fm.contains("word5") && !fl.contains("word5"),
        "Modern shrink fits 'word5' on line 0 whereas Legacy cannot: modern={fm:?}, legacy={fl:?}"
    );
}

#[test]
fn fallback_returns_none_for_tabs_dropcap_single_line_and_oversized() {
    let measurer = ShapedTextMeasurer::new(Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly)));
    let part = PartId::new("word/document.xml").expect("part");
    let compat = test_compat(true);
    let style = run_style(11.0);

    // Single-line paragraph -> Ok(None).
    let p_default = make_para_style(ParagraphAlignment::Left, style.clone(), None);
    let ctx_ok = build_ctx(&part, &p_default, &compat, &measurer, 400.0);
    assert!(
        compose_atoms_multi_line(&ctx_ok, &[text_atom("Short single line.", &style)])
            .expect("short")
            .is_none()
    );

    // Drop cap -> Ok(None).
    let p_drop = make_para_style(
        ParagraphAlignment::Left,
        style.clone(),
        Some(DropCapLayoutSpec {
            mode: DropCapMode::Dropped,
            lines: 3,
            distance_pt: 0.0,
        }),
    );
    let ctx_drop = build_ctx(&part, &p_drop, &compat, &measurer, 150.0);
    assert!(
        compose_atoms_multi_line(&ctx_drop, &[text_atom("a b c d e f g h i j", &style)])
            .expect("drop")
            .is_none()
    );

    // Tab -> Ok(None).
    let tab = LineAtom::Tab(crate::line_break::TabAtom {
        node_id: NodeId(2),
        utf16_start: 1,
        utf16_len: 1,
        style: style.clone(),
        positional: None,
    });
    assert!(
        compose_atoms_multi_line(
            &ctx_ok,
            &[text_atom("a", &style), tab, text_atom("b c d e", &style)],
        )
        .expect("tab")
        .is_none()
    );

    // Oversized (> MAX_COMPOSER_ITEMS) -> Ok(None).
    let huge = vec!["word"; MAX_COMPOSER_ITEMS + 10].join(" ");
    let ctx_narrow = build_ctx(&part, &p_default, &compat, &measurer, 150.0);
    assert!(
        compose_atoms_multi_line(&ctx_narrow, &[text_atom(&huge, &style)])
            .expect("huge")
            .is_none()
    );
}

#[test]
fn multi_run_word_not_split_and_hidden_atoms_preserved() {
    let measurer = ShapedTextMeasurer::new(Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly)));
    let part = PartId::new("word/document.xml").expect("part");
    let compat = test_compat(true);
    let style = run_style(11.0);
    let alt_style = run_style(13.0);
    let para_style = make_para_style(ParagraphAlignment::Left, style.clone(), None);
    let ctx = build_ctx(&part, &para_style, &compat, &measurer, 90.0);
    let hidden = LineAtom::Hidden(HiddenAtom {
        node_id: NodeId(9),
        utf16_start: 6,
        utf16_len: 3,
        style: style.clone(),
    });
    let atoms = vec![
        text_atom("First ", &style),
        hidden,
        text_atom("split", &style),
        text_atom("word ", &alt_style),
        text_atom("tail end", &style),
    ];
    let lines = compose_atoms_multi_line(&ctx, &atoms)
        .expect("compose")
        .expect("multi");
    let reconstructed: String = lines
        .iter()
        .flat_map(|l| l.0.iter())
        .filter_map(|a| match a {
            LineAtom::Text(t) => Some(t.text.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(reconstructed, "First splitword tail end");
    // Hidden atom preserved once and "split"+"word" landed on the same line.
    let hidden_cnt: usize = lines
        .iter()
        .flat_map(|l| l.0.iter())
        .filter(|a| matches!(a, LineAtom::Hidden(_)))
        .count();
    assert_eq!(hidden_cnt, 1);
    assert!(
        lines.iter().any(|l| {
            let s: String =
                l.0.iter()
                    .filter_map(|a| match a {
                        LineAtom::Text(t) => Some(t.text.as_str()),
                        _ => None,
                    })
                    .collect();
            s.contains("splitword")
        }),
        "multi-run word 'split'+'word' must never break across run boundary"
    );
}

#[test]
fn auto_hyphenation_consecutive_limit_and_word_spacing_bounds() {
    use crate::model::PositionedRunKind;
    use rocx_contracts::HyphenationSettings;

    let measurer = ShapedTextMeasurer::new(Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly)));
    let part = PartId::new("word/document.xml").expect("part");
    let compat = test_compat(true);
    let style = run_style(11.0);
    let para_style = make_para_style(ParagraphAlignment::Both, style.clone(), None);

    let mut ctx = build_ctx(&part, &para_style, &compat, &measurer, 110.0);
    ctx.hyphenation = HyphenationSettings {
        auto_hyphenation: true,
        hyphenation_zone_twips: 60,
        consecutive_hyphen_limit: 1,
        word_spacing: WordSpacingControl {
            enabled: true,
            min_pct: 80,
            desired_pct: 100,
            max_pct: 140,
        },
        ..HyphenationSettings::default()
    };
    let atoms = vec![text_atom(
        "Alpha internationalization electroencephalography uncharacteristically beta gamma delta epsilon.",
        &style,
    )];
    let lines = compose_atoms_multi_line(&ctx, &atoms)
        .expect("compose")
        .expect("multi");

    let has_syn_hyphen = lines.iter().any(|l| {
        l.0.iter().any(|a| {
            matches!(
                a,
                LineAtom::Text(t)
                    if t.kind == PositionedRunKind::SyntheticHyphen && t.utf16_len == 0
            )
        })
    });
    assert!(
        has_syn_hyphen,
        "expected SyntheticHyphen atom from composer"
    );
    for pair in lines.windows(2) {
        let h0 = pair[0].0.iter().any(
            |a| matches!(a, LineAtom::Text(t) if t.kind == PositionedRunKind::SyntheticHyphen),
        );
        let h1 = pair[1].0.iter().any(
            |a| matches!(a, LineAtom::Text(t) if t.kind == PositionedRunKind::SyntheticHyphen),
        );
        assert!(
            !(h0 && h1),
            "consecutive_hyphen_limit=1 violated in DP composer"
        );
    }

    // Reject overly tight max_pct / shrink min_pct edge cases cleanly via compute_adjustment_ratio.
    let cfg_shrink = SegmentComposeCfg {
        is_first_segment: true,
        is_para_final_seg: true,
        has_list_marker: false,
        avail_line0: 100.0,
        avail_subseq: 100.0,
        eff_align: ParagraphAlignment::Both,
        allow_shrink: true,
        unstretched_manual: false,
        word_spacing: WordSpacingControl {
            enabled: true,
            min_pct: 85,
            desired_pct: 120,
            max_pct: 140,
        },
        consecutive_hyphen_limit: 0,
        hyphenation_zone_pt: 3.0,
    };
    let r_shrink = compute_adjustment_ratio(100.0, 120.0, 30.0, cfg_shrink);
    assert!(r_shrink.is_none());

    let cfg_stretch = SegmentComposeCfg {
        word_spacing: WordSpacingControl {
            enabled: true,
            min_pct: 80,
            desired_pct: 100,
            max_pct: 200,
        },
        ..cfg_shrink
    };
    let r_stretch = compute_adjustment_ratio(100.0, 80.0, 25.0, cfg_stretch);
    assert!(r_stretch.is_some());
}

#[test]
fn multiline_composer_enforces_kinsoku_overflow_punct_and_top_line_punct() {
    let measurer = ShapedTextMeasurer::new(Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly)));
    let part = PartId::new("word/document.xml").expect("part");
    let compat = test_compat(true);
    let style = run_style(12.0);

    // 1) overflowPunct lets trailing CJK period hang on line 0 when preceding text fits.
    let p_hang = make_para_style(ParagraphAlignment::Left, style.clone(), None);
    let ctx_probe = build_ctx(&part, &p_hang, &compat, &measurer, 400.0);
    let w_three = measure_text_advance(&ctx_probe, "あいう", &style).expect("w3");
    let w_four = measure_text_advance(&ctx_probe, "あいうえ", &style).expect("w4");
    assert!(w_four > w_three);
    let w_open_plus_2 = measure_text_advance(&ctx_probe, "「あい", &style).expect("w_open2");
    let w_open_1 = measure_text_advance(&ctx_probe, "「", &style).expect("w_open1");

    let atoms = vec![LineAtom::Text(TextAtom {
        node_id: NodeId(10),
        text: "あいう。えおかき".to_owned(),
        utf16_start: 0,
        utf16_len: 8,
        style: style.clone(),
        hyperlink: None,
        kind: PositionedRunKind::Text,
        revision_decoration: None,
    })];

    let ctx_hang = build_ctx(&part, &p_hang, &compat, &measurer, w_three + 0.5);
    let composed_hang = compose_atoms_multi_line(&ctx_hang, &atoms)
        .expect("compose hang")
        .expect("multi-line hang");
    let line0_hang: String = composed_hang[0]
        .0
        .iter()
        .filter_map(|a| match a {
            LineAtom::Text(t) => Some(t.text.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(line0_hang, "あいう。");

    // Disabling overflowPunct while keeping kinsoku forces 'う' to wrap with '。' onto line 1.
    let p_no_hang_xml = format!(
        r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:pPr><w:overflowPunct w:val="0"/></w:pPr><w:rPr><w:sz w:val="24"/></w:rPr></w:style></w:styles>"#
    );
    let doc_xml = format!(r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p/></w:body></w:document>"#);
    let pkg_nh = crate::tests::build_test_pkg(
        &doc_xml,
        &p_no_hang_xml,
        &format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#),
        None,
        None,
    );
    let cascade_nh =
        crate::StyleCascade::from_package(&pkg_nh, &crate::ThemeCatalog::default(), &compat);
    let p_no_hang = cascade_nh.resolve_paragraph(Some("Normal"), None, None);
    let ctx_no_hang = build_ctx(&part, &p_no_hang, &compat, &measurer, w_three + 0.5);
    let composed_no_hang = compose_atoms_multi_line(&ctx_no_hang, &atoms)
        .expect("compose no hang")
        .expect("multi-line no hang");
    let line1_no_hang: String = composed_no_hang[1]
        .0
        .iter()
        .filter_map(|a| match a {
            LineAtom::Text(t) => Some(t.text.as_str()),
            _ => None,
        })
        .collect();
    assert!(
        !line1_no_hang.starts_with('。'),
        "kinsoku must prevent line 1 starting with '。': got {line1_no_hang:?}"
    );

    // 2) topLinePunct compresses leading opening bracket so an extra half-width fits on line 0.
    let top_styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:pPr><w:topLinePunct/><w:overflowPunct w:val="0"/></w:pPr><w:rPr><w:sz w:val="24"/></w:rPr></w:style></w:styles>"#
    );
    let pkg_top = crate::tests::build_test_pkg(
        &doc_xml,
        &top_styles,
        &format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#),
        None,
        None,
    );
    let cascade_top =
        crate::StyleCascade::from_package(&pkg_top, &crate::ThemeCatalog::default(), &compat);
    let p_top = cascade_top.resolve_paragraph(Some("Normal"), None, None);
    let tight_w = w_open_plus_2 - w_open_1 * 0.45;
    let top_atoms = vec![LineAtom::Text(TextAtom {
        node_id: NodeId(11),
        text: "「あいうえお".to_owned(),
        utf16_start: 0,
        utf16_len: 6,
        style,
        hyperlink: None,
        kind: PositionedRunKind::Text,
        revision_decoration: None,
    })];
    let ctx_top = build_ctx(&part, &p_top, &compat, &measurer, tight_w);
    let composed_top = compose_atoms_multi_line(&ctx_top, &top_atoms)
        .expect("compose top")
        .expect("multi-line top");
    let line0_top: String = composed_top[0]
        .0
        .iter()
        .filter_map(|a| match a {
            LineAtom::Text(t) => Some(t.text.as_str()),
            _ => None,
        })
        .collect();
    assert!(
        line0_top.starts_with("「あい"),
        "topLinePunct must compress leading '「' to fit '「あい': got {line0_top:?}"
    );
}
