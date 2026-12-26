use std::sync::Arc;

use kurbo::Point;
use rocx_contracts::{MarkupFilter, MarkupViewMode, ResourceLimits, RevisionKind};
use rocx_fonts::{DiscoveryMode, FontRegistry, ShapedTextMeasurer};
use rocx_store::{
    CONTENT_TYPE_COMMENTS, CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, CONTENT_TYPE_STYLES,
    OPC_CONTENT_TYPES_NS, OPC_RELS_NS, OoxmlNode, OoxmlPackage, REL_TYPE_COMMENTS,
    REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_STYLES, WML_NS, project_paragraph_for_markup_mode,
    write_zip_deterministic,
};

use super::{LayoutOptions, find_wml_child, layout_document_full};
use crate::model::{BlockBox, ParagraphBox};
use crate::query::{CaretPosition, HitTestScope, caret_at, hit_test};

fn bundled_measurer() -> ShapedTextMeasurer {
    let reg = Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly));
    ShapedTextMeasurer::new(reg)
}

fn build_markup_pkg(doc_xml: &str, comments_xml: Option<&str>) -> OoxmlPackage {
    let mut ct = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/>"#
    );
    let root_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let mut doc_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/>"#
    );
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:rFonts w:ascii="Calibri" w:hAnsi="Calibri"/><w:sz w:val="22"/></w:rPr></w:style></w:styles>"#
    );
    let mut entries = vec![
        ("word/document.xml".to_owned(), doc_xml.as_bytes().to_vec()),
        ("word/styles.xml".to_owned(), styles.as_bytes().to_vec()),
    ];
    if let Some(comments) = comments_xml {
        ct.push_str(&format!(
            r#"<Override PartName="/word/comments.xml" ContentType="{CONTENT_TYPE_COMMENTS}"/>"#
        ));
        doc_rels.push_str(&format!(
            r#"<Relationship Id="rId2" Type="{REL_TYPE_COMMENTS}" Target="comments.xml"/>"#
        ));
        entries.push(("word/comments.xml".to_owned(), comments.as_bytes().to_vec()));
    }
    ct.push_str("</Types>");
    doc_rels.push_str("</Relationships>");
    entries.push(("[Content_Types].xml".to_owned(), ct.into_bytes()));
    entries.push(("_rels/.rels".to_owned(), root_rels.into_bytes()));
    entries.push((
        "word/_rels/document.xml.rels".to_owned(),
        doc_rels.into_bytes(),
    ));
    let borrowed: Vec<(String, &[u8])> = entries
        .iter()
        .map(|(k, v)| (k.clone(), v.as_slice()))
        .collect();
    let zip = write_zip_deterministic(&borrowed).expect("zip");
    OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT)
        .expect("open pkg")
        .0
}

fn body_paras(layout: &crate::DocumentLayout) -> Vec<&ParagraphBox> {
    let mut out = Vec::new();
    for col in layout.pages[0].columns.iter() {
        for blk in col.blocks.iter() {
            if let BlockBox::Paragraph(p) = blk {
                out.push(p.as_ref());
            }
        }
    }
    out
}

fn layout_in_mode(
    pkg: &OoxmlPackage,
    measurer: &ShapedTextMeasurer,
    mode: MarkupViewMode,
) -> crate::model::DocumentLayout {
    layout_document_full(
        pkg,
        measurer,
        None,
        &LayoutOptions {
            markup_mode: mode,
            markup_filter: MarkupFilter::default(),
            ..LayoutOptions::default()
        },
    )
    .expect("layout for mode")
}

fn verify_all_markup_mode(pkg: &OoxmlPackage, measurer: &ShapedTextMeasurer) {
    let all_markup = layout_in_mode(pkg, measurer, MarkupViewMode::AllMarkup);
    let page_all = &all_markup.pages[0];
    let p0_all = body_paras(&all_markup)[0];
    let p1_all = body_paras(&all_markup)[1];
    assert_eq!(
        p0_all.utf16_len,
        "Keep added removed styled".encode_utf16().count() as u32
    );
    assert!(p0_all.lines[0].has_change_bar);
    assert!(p0_all.lines[0].change_bar_author_color.is_some());
    assert!(!p1_all.lines[0].has_change_bar);
    assert!(p0_all.lines[0].runs.iter().any(|r| {
        r.revision_decoration
            .is_some_and(|d| d.kind == RevisionKind::Insertion)
    }));
    assert!(p0_all.lines[0].runs.iter().any(|r| {
        r.revision_decoration
            .is_some_and(|d| d.kind == RevisionKind::Deletion)
    }));
    assert!(p0_all.lines[0].runs.iter().any(|r| {
        r.revision_decoration
            .is_some_and(|d| d.kind == RevisionKind::FormatChange)
    }));
    assert!(!page_all.comment_highlights.is_empty());
    assert!(
        page_all
            .comment_anchors
            .iter()
            .any(|a| a.comment_id == "1" && a.paragraph_id == p0_all.paragraph_id)
    );
    assert!(page_all.author_colors.contains_key("Alice"));
    assert!(page_all.author_colors.contains_key("Bob"));
}

fn verify_simple_and_original_modes(
    pkg: &OoxmlPackage,
    measurer: &ShapedTextMeasurer,
    p0_no: &ParagraphBox,
    clean_font: rocx_fonts::FontKey,
) {
    let simple_markup = layout_in_mode(pkg, measurer, MarkupViewMode::SimpleMarkup);
    let p0_simple = body_paras(&simple_markup)[0];
    assert_eq!(p0_simple.utf16_len, p0_no.utf16_len);
    assert_eq!(p0_simple.lines.len(), p0_no.lines.len());
    assert_eq!(p0_simple.lines[0].runs.len(), p0_no.lines[0].runs.len());
    assert!(p0_simple.lines[0].has_change_bar);
    assert!(
        p0_simple.lines[0]
            .runs
            .iter()
            .all(|r| r.revision_decoration.is_none())
    );
    assert!(
        simple_markup.pages[0]
            .comment_anchors
            .iter()
            .any(|a| a.comment_id == "1")
    );

    let original = layout_in_mode(pkg, measurer, MarkupViewMode::Original);
    let p0_orig = body_paras(&original)[0];
    assert_eq!(
        p0_orig.utf16_len,
        "Keep removed styled".encode_utf16().count() as u32
    );
    assert!(!p0_orig.lines[0].has_change_bar);
    assert!(
        p0_orig.lines[0]
            .runs
            .iter()
            .all(|r| r.revision_decoration.is_none())
    );
    assert!(original.pages[0].comment_highlights.is_empty());
    assert!(original.pages[0].comment_anchors.is_empty());
    let orig_styled_run = p0_orig.lines[0].runs.last().expect("original styled run");
    assert_eq!(orig_styled_run.font_key, clean_font);
    assert!(!orig_styled_run.synthesis.faux_bold);
}

mod bidi_paragraph_left;
mod compat_spacing_flags;
mod markup_modes_produce;
mod master_subdoc_placeholder;
mod word_authored_paragraph;

#[test]
fn long_multibyte_utf8_paragraph_and_overlong_word_wrap_without_panic_in_single_pass() {
    // Embed 3-byte UTF-8 punctuation (“ ” —) densely across byte offsets 200..900 so bounded
    // lookahead windows in consume_next_line and scan_linebreaks_for_split land directly on
    // multi-byte UTF-8 characters.
    let repeated = "Alpha “quoted” phrase — with steady spacing and words ";
    let mut long_para = String::new();
    for _ in 0..40 {
        long_para.push_str(repeated);
    }
    let overlong_word = "supercalifragilisticexpialidocious".repeat(6);
    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p><w:r><w:t xml:space="preserve">{long_para}</w:t></w:r></w:p><w:p><w:r><w:t>{overlong_word}</w:t></w:r></w:p></w:body></w:document>"#
    );
    let pkg = build_markup_pkg(&doc_xml, None);
    let measurer = bundled_measurer();
    let layout = layout_document_full(&pkg, &measurer, None, &LayoutOptions::default())
        .expect("layout long multibyte utf8 paragraph");

    let paras = body_paras(&layout);
    assert_eq!(paras.len(), 2);
    assert!(
        paras[0].lines.len() >= 10,
        "expected long paragraph to wrap across many lines, got {}",
        paras[0].lines.len()
    );
    assert!(
        paras[1].lines.len() >= 2,
        "expected overlong word to emergency-break across lines, got {}",
        paras[1].lines.len()
    );
    assert_eq!(paras[0].utf16_len, long_para.encode_utf16().count() as u32);
    assert_eq!(
        paras[1].utf16_len,
        overlong_word.encode_utf16().count() as u32
    );
}

#[test]
fn field_bearing_document_still_runs_second_pass_for_numpages() {
    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p><w:r><w:t>Pages: </w:t></w:r><w:fldSimple w:instr=" NUMPAGES "><w:r><w:t>0</w:t></w:r></w:fldSimple></w:p><w:p><w:r><w:br w:type="page"/></w:r><w:r><w:t>Second page</w:t></w:r></w:p></w:body></w:document>"#
    );
    let pkg = build_markup_pkg(&doc_xml, None);
    let measurer = bundled_measurer();
    let layout = layout_document_full(&pkg, &measurer, None, &LayoutOptions::default())
        .expect("layout field-bearing doc");
    assert_eq!(layout.pages.len(), 2);
    let p0 = body_paras(&layout)[0];
    // NUMPAGES must settle to "2" (not stay "1" from pass 0).
    let settled_fields: Vec<&str> = p0
        .lines
        .iter()
        .flat_map(|l| l.runs.iter())
        .filter_map(|r| r.synthetic_text())
        .collect();
    assert!(
        settled_fields.contains(&"2"),
        "expected settled NUMPAGES=2, got `{settled_fields:?}`"
    );
}

#[test]
fn split_fast_path_matches_exact_linear_reference_across_adversarial_inputs() {
    use rocx_contracts::{HyphenationSettings, NodeId, ParagraphComposerMode, PartId};
    use rocx_fonts::VerticalLayoutMode;
    use rocx_proof::HyphenatorRegistry;

    use super::{
        CharGridSpec, CompatibilityProfile, CompatibilityRule, EMPTY_KINSOKU_SETTINGS,
        LineBuildCtx, PositionedRunKind, ResolvedParagraphStyle, ResolvedRunStyle, TextAtom,
        atom_fits_with_overflow_punct, collect_text_break_candidates, effective_run_font_size,
        fast_prefix_definitely_overflows, is_ea_overflow_punct, is_overflow_punct_enabled,
        measure_text_advance, scan_linebreaks_for_split, should_prefer_whole_word_break,
    };

    fn linear_reference_scan(
        ctx: &LineBuildCtx<'_>,
        txt: &TextAtom,
        remaining_w: f64,
    ) -> (Option<usize>, Option<usize>) {
        let wrap_trail = ctx.compat.applies(CompatibilityRule::WrapTrailSpaces);
        let allow_hang = is_overflow_punct_enabled(ctx);
        let max_hang_w = f64::from(effective_run_font_size(&txt.style)) * 1.05;
        let mut best_fit: Option<usize> = None;
        let mut whole_word = None;
        let mut overflow_end: Option<usize> = None;
        for byte_idx in collect_text_break_candidates(ctx, &txt.text, |_| &txt.style) {
            let cand = if wrap_trail {
                &txt.text[..byte_idx]
            } else {
                txt.text[..byte_idx].trim_end_matches(' ')
            };
            let w = measure_text_advance(ctx, cand, &txt.style).expect("ref measure");
            let fits = if w <= remaining_w + 1e-6 {
                true
            } else if allow_hang
                && let Some(last_ch) = cand.chars().next_back()
                && is_ea_overflow_punct(last_ch)
            {
                let without_last = &cand[..cand.len() - last_ch.len_utf8()];
                let w_before =
                    measure_text_advance(ctx, without_last, &txt.style).expect("ref hang");
                let punct_w = (w - w_before).max(0.0);
                w_before <= remaining_w + 1e-6 && punct_w <= max_hang_w + 1e-6
            } else {
                false
            };
            if fits {
                best_fit = Some(byte_idx);
                if txt.text[..byte_idx].ends_with(' ')
                    && !cand
                        .trim_end()
                        .ends_with(['-', '/', '\u{2013}', '\u{2014}', '(', '[', '‘', '“'])
                    && !txt.text[byte_idx..]
                        .starts_with([',', '.', ';', ':', ')', ']', '’', '”', '—'])
                {
                    whole_word = best_fit;
                }
            } else {
                overflow_end = Some(byte_idx);
                break;
            }
        }
        if ctx.para_style.suppress_auto_hyphens()
            && let Some(end) = best_fit
            && should_prefer_whole_word_break(&txt.text, end)
        {
            best_fit = whole_word.or(best_fit);
        }
        (best_fit, overflow_end)
    }

    let measurer = bundled_measurer();
    let part_id = PartId::new("word/document.xml").expect("part id");
    let hyph = HyphenatorRegistry::default();
    let compat = CompatibilityProfile::default();
    let para_style = ResolvedParagraphStyle::default();

    let ctx = LineBuildCtx {
        part_id: &part_id,
        paragraph_id: NodeId(1),
        para_style: &para_style,
        marker: None,
        col_width: 468.0,
        default_tab_stop_pt: 36.0,
        compat: &compat,
        measurer: &measurer,
        empty_ascent_pt: 10.0,
        empty_height_pt: 14.0,
        para_has_cjk: true,
        grid_pitch_pt: None,
        char_grid: CharGridSpec::default(),
        default_ea_font_size_pt: 11.0,
        kinsoku_settings: EMPTY_KINSOKU_SETTINGS,
        default_ea_lang: Some("ja-JP"),
        note_marks: None,
        active_note_id: None,
        display_math_align: None,
        change_markers: &[],
        ppr_change_author: None,
        has_section_break: false,
        no_wrap: false,
        vertical_mode: VerticalLayoutMode::Horizontal,
        paragraph_composer: ParagraphComposerMode::Greedy,
        hyphenation: HyphenationSettings::default(),
        hyphenators: &hyph,
    };

    fn make_style(size: f32, scale: u16, kern: f32) -> ResolvedRunStyle {
        let mut s = ResolvedRunStyle::default();
        s.font_size_pt = size;
        s.horizontal_scale_pct = scale;
        s.kerning_min_pt = kern;
        s
    }

    let cases: Vec<(&str, String, ResolvedRunStyle, Vec<f64>)> = vec![
        (
            "latin_kerning_ligatures_600pct",
            "AV To Va fi fl ffi Office waffle Ta We P. F. ".repeat(20),
            make_style(11.0, 600, 8.0),
            vec![10.0, 50.0, 120.0, 260.0, 468.0, 900.0, 3000.0],
        ),
        (
            "latin_narrow_50pct",
            "i l 1 | thin narrow words with fi fl ffi ligatures ".repeat(25),
            make_style(11.0, 50, 8.0),
            vec![30.0, 100.0, 250.0, 468.0, 1200.0],
        ),
        (
            "arabic_in_ltr_para",
            "س سا ش شا ل لا ن نا ي يا كتاب السلام عليكم ورحمة الله وبركاته ".repeat(15),
            make_style(12.0, 100, 0.0),
            vec![20.0, 60.0, 140.0, 220.0, 340.0, 468.0],
        ),
        (
            "uax14_long_space_run_before_ex",
            format!(
                "{}hello{}! {}",
                "word ".repeat(48),
                " ".repeat(90),
                "trailing words ".repeat(25)
            ),
            make_style(11.0, 100, 0.0),
            vec![100.0, 250.0, 400.0, 650.0, 700.0, 750.0, 900.0],
        ),
        (
            "cjk_kinsoku_long",
            "これは日本語の長い段落です。句読点、括弧「テスト」を含みます。".repeat(25),
            make_style(11.0, 100, 0.0),
            vec![40.0, 110.0, 220.0, 330.0, 468.0],
        ),
    ];

    for (label, text, style, widths) in &cases {
        let txt = TextAtom {
            node_id: NodeId(2),
            text: text.clone(),
            utf16_start: 0,
            utf16_len: text.encode_utf16().count() as u32,
            style: style.clone(),
            hyperlink: None,
            kind: PositionedRunKind::Text,
            revision_decoration: None,
        };
        let full_w = measure_text_advance(&ctx, &txt.text, &txt.style).expect("full");
        let fit_w =
            measure_text_advance(&ctx, txt.text.trim_end_matches(' '), &txt.style).expect("fit");
        for &rem in widths {
            let exact = linear_reference_scan(&ctx, &txt, rem);
            let fast = scan_linebreaks_for_split(&ctx, &txt, rem).expect("fast scan");
            assert_eq!(
                fast, exact,
                "scan_linebreaks_for_split mismatch for `{label}` at rem={rem}"
            );

            let fast_over = fast_prefix_definitely_overflows(&ctx, &txt, rem).expect("fast prefix");
            let actual_fits = fit_w <= rem + 1e-6
                || atom_fits_with_overflow_punct(&ctx, &txt, 0.0, fit_w, rem).expect("hang");
            if fast_over {
                assert!(
                    !actual_fits,
                    "fast_prefix_definitely_overflows FALSE POSITIVE for `{label}` at rem={rem} (full_w={full_w}, fit_w={fit_w})"
                );
            }
        }
    }

    // RTL-in-LTR text must bypass LTR fast prefix overflow probe cleanly.
    let rtl_in_ltr = "س سا ش شا ل لا كتاب السلام ".repeat(20);
    let rtl_txt = TextAtom {
        node_id: NodeId(4),
        text: rtl_in_ltr.clone(),
        utf16_start: 0,
        utf16_len: rtl_in_ltr.encode_utf16().count() as u32,
        style: make_style(12.0, 100, 0.0),
        hyperlink: None,
        kind: PositionedRunKind::Text,
        revision_decoration: None,
    };
    assert!(!fast_prefix_definitely_overflows(&ctx, &rtl_txt, 50.0).expect("rtl bypass"));
}

#[test]
fn emergency_break_binary_search_matches_linear_reference() {
    use rocx_contracts::{HyphenationSettings, NodeId, ParagraphComposerMode, PartId};
    use rocx_fonts::VerticalLayoutMode;
    use rocx_proof::HyphenatorRegistry;

    use super::{
        CharGridSpec, CompatibilityProfile, EMPTY_KINSOKU_SETTINGS, LineBuildCtx, LineSplitInputs,
        PositionedRunKind, ResolvedParagraphStyle, ResolvedRunStyle, TextAtom,
        measure_text_advance, split_text_atom_at_width,
    };

    let measurer = bundled_measurer();
    let part_id = PartId::new("word/document.xml").expect("part id");
    let hyph = HyphenatorRegistry::default();
    let compat = CompatibilityProfile::default();
    let para_style = ResolvedParagraphStyle::default();
    let ctx = LineBuildCtx {
        part_id: &part_id,
        paragraph_id: NodeId(1),
        para_style: &para_style,
        marker: None,
        col_width: 468.0,
        default_tab_stop_pt: 36.0,
        compat: &compat,
        measurer: &measurer,
        empty_ascent_pt: 10.0,
        empty_height_pt: 14.0,
        para_has_cjk: false,
        grid_pitch_pt: None,
        char_grid: CharGridSpec::default(),
        default_ea_font_size_pt: 11.0,
        kinsoku_settings: EMPTY_KINSOKU_SETTINGS,
        default_ea_lang: None,
        note_marks: None,
        active_note_id: None,
        display_math_align: None,
        change_markers: &[],
        ppr_change_author: None,
        has_section_break: false,
        no_wrap: false,
        vertical_mode: VerticalLayoutMode::Horizontal,
        paragraph_composer: ParagraphComposerMode::Greedy,
        hyphenation: HyphenationSettings::default(),
        hyphenators: &hyph,
    };

    let unbreakable_cases = [
        ("latin_ligature_word", "AffiVaToflfiAV".repeat(12), 100u16),
        ("arabic_unbreakable", "سلشنيلاسلشنيلا".repeat(10), 100u16),
        ("latin_600pct", "AVToWaVa".repeat(12), 600u16),
    ];
    for (label, word, scale) in unbreakable_cases {
        let mut style = ResolvedRunStyle::default();
        style.font_size_pt = 12.0;
        style.horizontal_scale_pct = scale;
        style.kerning_min_pt = 8.0;
        let txt = TextAtom {
            node_id: NodeId(3),
            text: word.clone(),
            utf16_start: 0,
            utf16_len: word.encode_utf16().count() as u32,
            style: style.clone(),
            hyperlink: None,
            kind: PositionedRunKind::Text,
            revision_decoration: None,
        };
        let char_ends: Vec<usize> = word.char_indices().skip(1).map(|(i, _)| i).collect();
        for &end in char_ends.iter().take(25) {
            let w = measure_text_advance(&ctx, &word[..end], &style).expect("prefix w");
            for rem in [(w - 0.01).max(1.0), w, w + 0.01] {
                let linear_split = {
                    let mut fb = char_ends[0];
                    for &i in &char_ends {
                        if measure_text_advance(&ctx, &word[..i], &style).expect("lin") > rem + 1e-6
                        {
                            break;
                        }
                        fb = i;
                    }
                    fb
                };
                let outcome = split_text_atom_at_width(
                    &ctx,
                    &txt,
                    LineSplitInputs {
                        cur_atoms: &[],
                        line_idx: 0,
                        cur_w: 0.0,
                        boundary_gap: 0.0,
                        avail: rem,
                        rem,
                        allow_auto_hyphen: false,
                        prev_char: None,
                    },
                )
                .expect("split emergency");
                if outcome.had_emergency_break {
                    let actual_split = outcome.head.as_ref().map_or(0, |h| h.text.len());
                    assert_eq!(
                        actual_split, linear_split,
                        "emergency break mismatch for `{label}` at rem={rem}"
                    );
                }
            }
        }
    }
}
