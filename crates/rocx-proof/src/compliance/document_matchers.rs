//! Document-level compliance matchers (Scope 3/4): `zoneMetrics`, `pageSetup`,
//! `documentStructure`, and `crossReference`.

use std::collections::BTreeSet;
use std::sync::OnceLock;

use regex::Regex;
use rocx_contracts::{ComplianceFixAction, NodeId};

use crate::compliance::compile::parse_length_to_twips;
use crate::compliance::document::{
    DocumentComplianceSnapshot, ParagraphComplianceInput, SectionGeometryInput,
};
use crate::compliance::evaluator::{compute_occurrence_hash, is_rule_enabled};
use crate::compliance::schema::{
    CompiledRuleRegexes, ComplianceRuleDef, CrossReferenceMode, EmphasisKind, HeadingNumberingSpec,
    MarginsSpec, PageNumberingSpec, PaperSpec, RequiredZoneSpec, ZoneForbiddenElement,
};
use crate::compliance::zones::ResolvedDocumentZones;
use crate::rules::{ComplianceSpanMeta, ProofCategory, ProofSeverity, ProofSpan};

const A4_WIDTH_PT: f32 = 595.28;
const A4_HEIGHT_PT: f32 = 841.89;
const LETTER_WIDTH_PT: f32 = 612.0;
const LETTER_HEIGHT_PT: f32 = 792.0;

/// Context shared across Scope 4 document-level matcher evaluations.
pub(crate) struct DocEvalContext<'a> {
    pub(crate) snapshot: &'a DocumentComplianceSnapshot,
    pub(crate) zones: &'a ResolvedDocumentZones,
    pub(crate) pack_id: &'a str,
    pub(crate) pack_language: &'a str,
    pub(crate) ignored_occurrences: &'a BTreeSet<(NodeId, String, u64)>,
}

struct DocSpanDraft {
    paragraph_id: NodeId,
    utf16_start: u32,
    utf16_end: u32,
    message: String,
    suggestions: Vec<String>,
    fix_action: Option<ComplianceFixAction>,
}

impl DocSpanDraft {
    fn at_start(paragraph_id: NodeId, message: String) -> Self {
        Self {
            paragraph_id,
            utf16_start: 0,
            utf16_end: 0,
            message,
            suggestions: Vec::new(),
            fix_action: None,
        }
    }
}

fn push_doc_span(
    dctx: &DocEvalContext<'_>,
    rule: &ComplianceRuleDef,
    draft: DocSpanDraft,
    out: &mut Vec<ProofSpan>,
) {
    let occ_hash = compute_occurrence_hash(&rule.id, &draft.message, dctx.pack_id, "");
    if dctx
        .ignored_occurrences
        .contains(&(draft.paragraph_id, rule.id.clone(), occ_hash))
    {
        return;
    }
    let has_fix = draft.suggestions.iter().any(|s| !s.is_empty()) || draft.fix_action.is_some();
    out.push(ProofSpan {
        paragraph_id: draft.paragraph_id,
        utf16_start: draft.utf16_start,
        utf16_end: draft.utf16_end,
        category: ProofCategory::Compliance,
        severity: ProofSeverity::from(rule.severity),
        code: rule.id.clone(),
        message: draft.message,
        suggestions: draft.suggestions,
        compliance: Some(Box::new(ComplianceSpanMeta {
            pack_id: dctx.pack_id.to_owned(),
            domain: rule.domain,
            language: dctx.pack_language.to_owned(),
            rule_title: rule.title.clone(),
            source_ref: rule.source_ref.clone(),
            occurrence_hash: occ_hash,
            auto_fix_safe: rule.auto_fix_safe && has_fix,
            fix_action: draft.fix_action,
        })),
    });
}

fn first_doc_anchor(snapshot: &DocumentComplianceSnapshot) -> NodeId {
    snapshot
        .paragraphs
        .first()
        .map_or(NodeId(0), |p| p.paragraph_id)
}

/// Parameters for [`eval_zone_metrics`].
pub(crate) struct ZoneMetricsSpec<'a> {
    pub(crate) zone: &'a str,
    pub(crate) min_paragraphs: Option<u32>,
    pub(crate) max_paragraphs: Option<u32>,
    pub(crate) min_words: Option<u32>,
    pub(crate) max_words: Option<u32>,
    pub(crate) forbid_elements: &'a [ZoneForbiddenElement],
    pub(crate) require_followed_by_zone: Option<&'a str>,
}

/// Evaluates aggregate paragraph/word counts and forbidden elements inside `spec.zone`.
pub(crate) fn eval_zone_metrics(
    dctx: &DocEvalContext<'_>,
    rule: &ComplianceRuleDef,
    spec: &ZoneMetricsSpec<'_>,
    out: &mut Vec<ProofSpan>,
) {
    let indices = dctx.zones.indices_for_zone(spec.zone);
    if indices.is_empty() {
        return;
    }
    let non_blank: Vec<usize> = indices
        .iter()
        .copied()
        .filter(|&i| {
            dctx.snapshot
                .paragraphs
                .get(i)
                .is_some_and(|p| !p.is_blank())
        })
        .collect();
    let para_count = non_blank.len() as u32;
    let total_words: u32 = non_blank
        .iter()
        .map(|&i| dctx.zones.word_counts.get(i).copied().unwrap_or(0))
        .sum();
    let anchor = non_blank
        .first()
        .or_else(|| indices.first())
        .and_then(|&i| dctx.snapshot.paragraphs.get(i))
        .map_or_else(|| first_doc_anchor(dctx.snapshot), |p| p.paragraph_id);

    if let Some(min_p) = spec.min_paragraphs
        && para_count < min_p
    {
        push_doc_span(
            dctx,
            rule,
            DocSpanDraft::at_start(
                anchor,
                format!(
                    "{}: zone `{}` has {para_count} paragraphs (minimum {min_p})",
                    rule.title, spec.zone
                ),
            ),
            out,
        );
    }
    if let Some(max_p) = spec.max_paragraphs
        && para_count > max_p
    {
        push_doc_span(
            dctx,
            rule,
            DocSpanDraft::at_start(
                anchor,
                format!(
                    "{}: zone `{}` has {para_count} paragraphs (maximum {max_p})",
                    rule.title, spec.zone
                ),
            ),
            out,
        );
    }
    if let Some(min_w) = spec.min_words
        && total_words < min_w
    {
        push_doc_span(
            dctx,
            rule,
            DocSpanDraft::at_start(
                anchor,
                format!(
                    "{}: zone `{}` has {total_words} words (minimum {min_w})",
                    rule.title, spec.zone
                ),
            ),
            out,
        );
    }
    if let Some(max_w) = spec.max_words
        && total_words > max_w
    {
        push_doc_span(
            dctx,
            rule,
            DocSpanDraft::at_start(
                anchor,
                format!(
                    "{}: zone `{}` has {total_words} words (maximum {max_w})",
                    rule.title, spec.zone
                ),
            ),
            out,
        );
    }

    for &idx in &non_blank {
        let Some(para) = dctx.snapshot.paragraphs.get(idx) else {
            continue;
        };
        check_forbidden_zone_elements(dctx, rule, spec, para, out);
    }

    if let Some(next_zone) = spec.require_followed_by_zone
        && let Some(&last_idx) = indices.last()
    {
        let next_idx = (last_idx + 1..dctx.snapshot.paragraphs.len()).find(|&i| {
            dctx.snapshot
                .paragraphs
                .get(i)
                .is_some_and(|p| !p.is_blank())
        });
        let ok = next_idx.is_some_and(|i| dctx.zones.paragraph_in_zone(i, next_zone));
        if !ok {
            push_doc_span(
                dctx,
                rule,
                DocSpanDraft::at_start(
                    anchor,
                    format!(
                        "{}: zone `{}` should be followed by `{next_zone}`",
                        rule.title, spec.zone
                    ),
                ),
                out,
            );
        }
    }
}

fn check_forbidden_zone_elements(
    dctx: &DocEvalContext<'_>,
    rule: &ComplianceRuleDef,
    spec: &ZoneMetricsSpec<'_>,
    para: &ParagraphComplianceInput,
    out: &mut Vec<ProofSpan>,
) {
    for kind in spec.forbid_elements {
        let found = match kind {
            ZoneForbiddenElement::Citation => {
                para.has_citation_field || !para.citation_tags.is_empty()
            }
            ZoneForbiddenElement::Table => para.is_in_table,
            ZoneForbiddenElement::Image => para.has_image,
            ZoneForbiddenElement::Equation => para.has_equation,
            ZoneForbiddenElement::List => para.has_list_numbering,
        };
        if found {
            push_doc_span(
                dctx,
                rule,
                DocSpanDraft::at_start(
                    para.paragraph_id,
                    format!(
                        "{}: {:?} is not permitted inside zone `{}`",
                        rule.title, kind, spec.zone
                    ),
                ),
                out,
            );
        }
    }
}

/// Evaluates paper size, margins, mirror-margins, and pagination across all sections.
pub(crate) fn eval_page_setup(
    dctx: &DocEvalContext<'_>,
    rule: &ComplianceRuleDef,
    paper: Option<&PaperSpec>,
    margins: Option<&MarginsSpec>,
    page_numbering: Option<&PageNumberingSpec>,
    out: &mut Vec<ProofSpan>,
) {
    let required_from_page = page_numbering
        .and_then(|pn| pn.required_from_zone.as_deref())
        .and_then(|z| first_page_of_zone(dctx, z));
    let suppressed_before_page = page_numbering
        .and_then(|pn| pn.suppressed_before_zone.as_deref())
        .and_then(|z| first_page_of_zone(dctx, z));

    for sec in &dctx.snapshot.sections {
        let anchor = sec
            .anchor_paragraph_id
            .unwrap_or_else(|| first_doc_anchor(dctx.snapshot));
        let mut fix = SectionFixAccum::new(sec.section_index);
        let mut reasons = Vec::new();

        if let Some(paper_spec) = paper {
            check_paper_size(sec, paper_spec, &mut fix, &mut reasons);
        }
        if let Some(margin_spec) = margins {
            check_margins(sec, margin_spec, &mut fix, &mut reasons);
        }
        if !reasons.is_empty() {
            push_doc_span(
                dctx,
                rule,
                DocSpanDraft {
                    paragraph_id: anchor,
                    utf16_start: 0,
                    utf16_end: 0,
                    message: format!(
                        "{} (section {}): {}",
                        rule.title,
                        sec.section_index.saturating_add(1),
                        reasons.join("; ")
                    ),
                    suggestions: Vec::new(),
                    fix_action: fix.into_action(),
                },
                out,
            );
        }
        if let Some(pn) = page_numbering {
            check_page_numbering(
                dctx,
                rule,
                sec,
                anchor,
                pn,
                required_from_page,
                suppressed_before_page,
                out,
            );
        }
    }
}

fn first_page_of_zone(dctx: &DocEvalContext<'_>, zone_name: &str) -> Option<usize> {
    dctx.zones
        .indices_for_zone(zone_name)
        .into_iter()
        .find_map(|i| dctx.snapshot.paragraphs.get(i)?.page_index)
}

struct SectionFixAccum {
    section_index: usize,
    paper_width_twips: Option<u32>,
    paper_height_twips: Option<u32>,
    margin_top_twips: Option<u32>,
    margin_bottom_twips: Option<u32>,
    margin_left_twips: Option<u32>,
    margin_right_twips: Option<u32>,
    mirror_margins: Option<bool>,
}

impl SectionFixAccum {
    fn new(section_index: usize) -> Self {
        Self {
            section_index,
            paper_width_twips: None,
            paper_height_twips: None,
            margin_top_twips: None,
            margin_bottom_twips: None,
            margin_left_twips: None,
            margin_right_twips: None,
            mirror_margins: None,
        }
    }

    fn into_action(self) -> Option<ComplianceFixAction> {
        if self.paper_width_twips.is_none()
            && self.paper_height_twips.is_none()
            && self.margin_top_twips.is_none()
            && self.margin_bottom_twips.is_none()
            && self.margin_left_twips.is_none()
            && self.margin_right_twips.is_none()
            && self.mirror_margins.is_none()
        {
            return None;
        }
        Some(ComplianceFixAction::SetSectionPageSetup {
            section_index: self.section_index,
            paper_width_twips: self.paper_width_twips,
            paper_height_twips: self.paper_height_twips,
            margin_top_twips: self.margin_top_twips,
            margin_bottom_twips: self.margin_bottom_twips,
            margin_left_twips: self.margin_left_twips,
            margin_right_twips: self.margin_right_twips,
            mirror_margins: self.mirror_margins,
        })
    }
}

fn check_paper_size(
    sec: &SectionGeometryInput,
    paper: &PaperSpec,
    fix: &mut SectionFixAccum,
    reasons: &mut Vec<String>,
) {
    let (expected_w, expected_h, tol, label) = match paper {
        PaperSpec::Named(name) if name.trim().eq_ignore_ascii_case("a4") => {
            (A4_WIDTH_PT, A4_HEIGHT_PT, 3.0, "A4".to_owned())
        }
        PaperSpec::Named(name) if name.trim().eq_ignore_ascii_case("letter") => {
            (LETTER_WIDTH_PT, LETTER_HEIGHT_PT, 3.0, "Letter".to_owned())
        }
        PaperSpec::Named(_) => return,
        PaperSpec::Custom {
            width,
            height,
            tolerance,
        } => {
            let Ok(w_tw) = parse_length_to_twips(width) else {
                return;
            };
            let Ok(h_tw) = parse_length_to_twips(height) else {
                return;
            };
            let tol_pt = tolerance
                .as_ref()
                .and_then(|t| parse_length_to_twips(t).ok())
                .map_or(3.0, |tw| tw as f32 / 20.0);
            let w_pt = w_tw as f32 / 20.0;
            let h_pt = h_tw as f32 / 20.0;
            (w_pt, h_pt, tol_pt, format!("{w_pt:.0}×{h_pt:.0} pt"))
        }
    };

    if (sec.paper_width_pt - expected_w).abs() > tol
        || (sec.paper_height_pt - expected_h).abs() > tol
    {
        fix.paper_width_twips = Some((expected_w * 20.0).round() as u32);
        fix.paper_height_twips = Some((expected_h * 20.0).round() as u32);
        reasons.push(format!("paper size -> {label}"));
    }
}

fn check_margins(
    sec: &SectionGeometryInput,
    margins: &MarginsSpec,
    fix: &mut SectionFixAccum,
    reasons: &mut Vec<String>,
) {
    let tol_pt = margins
        .tolerance
        .as_ref()
        .and_then(|t| parse_length_to_twips(t).ok())
        .map_or(2.0, |tw| tw as f32 / 20.0);
    let checks = [
        (
            "top margin",
            sec.margin_top_pt,
            margins.top.as_ref(),
            &mut fix.margin_top_twips,
        ),
        (
            "bottom margin",
            sec.margin_bottom_pt,
            margins.bottom.as_ref(),
            &mut fix.margin_bottom_twips,
        ),
        (
            "left margin",
            sec.margin_left_pt,
            margins.left.as_ref(),
            &mut fix.margin_left_twips,
        ),
        (
            "right margin",
            sec.margin_right_pt,
            margins.right.as_ref(),
            &mut fix.margin_right_twips,
        ),
    ];
    for (label, actual_pt, spec_opt, dst) in checks {
        if let Some(spec) = spec_opt
            && let Ok(tw) = parse_length_to_twips(spec)
        {
            let expected_pt = tw as f32 / 20.0;
            if (actual_pt - expected_pt).abs() > tol_pt {
                *dst = Some(tw.max(0) as u32);
                reasons.push(format!("{label} {actual_pt:.1} pt -> {expected_pt:.1} pt"));
            }
        }
    }
    if let Some(req_mirror) = margins.mirror_margins
        && sec.mirror_margins != req_mirror
    {
        fix.mirror_margins = Some(req_mirror);
        reasons.push(format!("mirror margins -> {req_mirror}"));
    }
}

#[allow(clippy::too_many_arguments)]
fn check_page_numbering(
    dctx: &DocEvalContext<'_>,
    rule: &ComplianceRuleDef,
    sec: &SectionGeometryInput,
    anchor: NodeId,
    pn: &PageNumberingSpec,
    required_from_page: Option<usize>,
    suppressed_before_page: Option<usize>,
    out: &mut Vec<ProofSpan>,
) {
    let sec_end_page = sec.first_page_index.saturating_add(sec.page_count);
    if let Some(sup_page) = suppressed_before_page
        && sec_end_page <= sup_page
        && sec.has_page_number_field
    {
        push_doc_span(
            dctx,
            rule,
            DocSpanDraft::at_start(
                anchor,
                format!(
                    "{}: page numbers should be suppressed before the main text",
                    rule.title
                ),
            ),
            out,
        );
    }
    if let Some(req_page) = required_from_page
        && sec_end_page > req_page
        && !sec.has_page_number_field
    {
        push_doc_span(
            dctx,
            rule,
            DocSpanDraft::at_start(
                anchor,
                format!(
                    "{}: missing page number field in section {}",
                    rule.title,
                    sec.section_index.saturating_add(1)
                ),
            ),
            out,
        );
        return;
    }
    if !sec.has_page_number_field {
        return;
    }
    if let Some(req_loc) = pn.location
        && sec.page_number_location != Some(req_loc)
    {
        push_doc_span(
            dctx,
            rule,
            DocSpanDraft::at_start(
                anchor,
                format!("{}: page number should appear in {req_loc:?}", rule.title),
            ),
            out,
        );
    }
    if let Some(req_align) = pn.alignment
        && sec.page_number_alignment != Some(req_align)
    {
        push_doc_span(
            dctx,
            rule,
            DocSpanDraft::at_start(
                anchor,
                format!(
                    "{}: page number should be aligned {req_align:?}",
                    rule.title
                ),
            ),
            out,
        );
    }
    if let Some(req_fmt) = pn.format
        && sec.page_number_format.is_some()
        && sec.page_number_format != Some(req_fmt)
    {
        push_doc_span(
            dctx,
            rule,
            DocSpanDraft::at_start(
                anchor,
                format!("{}: page number format should be {req_fmt:?}", rule.title),
            ),
            out,
        );
    }
}

/// Evaluates required/ordered zones, progressive heading numbering, and trailing punctuation.
pub(crate) fn eval_document_structure(
    dctx: &DocEvalContext<'_>,
    rule: &ComplianceRuleDef,
    required_zones: &[RequiredZoneSpec],
    heading_numbering: Option<&HeadingNumberingSpec>,
    forbid_trailing_punct: &[char],
    out: &mut Vec<ProofSpan>,
) {
    let anchor = first_doc_anchor(dctx.snapshot);
    let mut last_ordered_pos: Option<usize> = None;

    for req in required_zones {
        let indices = dctx.zones.indices_for_zone(&req.zone);
        if indices.is_empty() {
            if req.required {
                push_doc_span(
                    dctx,
                    rule,
                    DocSpanDraft::at_start(
                        anchor,
                        format!("{}: missing required section `{}`", rule.title, req.zone),
                    ),
                    out,
                );
            }
            continue;
        }
        if req.ordered
            && let Some(&first_idx) = indices.first()
        {
            if let Some(prev_pos) = last_ordered_pos
                && first_idx < prev_pos
            {
                let p_anchor = dctx
                    .snapshot
                    .paragraphs
                    .get(first_idx)
                    .map_or(anchor, |p| p.paragraph_id);
                push_doc_span(
                    dctx,
                    rule,
                    DocSpanDraft::at_start(
                        p_anchor,
                        format!(
                            "{}: section `{}` appears out of order",
                            rule.title, req.zone
                        ),
                    ),
                    out,
                );
            }
            last_ordered_pos = Some(first_idx);
        }
    }

    if heading_numbering.is_some() || !forbid_trailing_punct.is_empty() {
        check_headings_structure(dctx, rule, heading_numbering, forbid_trailing_punct, out);
    }
}

fn check_headings_structure(
    dctx: &DocEvalContext<'_>,
    rule: &ComplianceRuleDef,
    heading_numbering: Option<&HeadingNumberingSpec>,
    forbid_trailing_punct: &[char],
    out: &mut Vec<ProofSpan>,
) {
    let mut prev_level: Option<u8> = None;
    for (idx, para) in dctx.snapshot.paragraphs.iter().enumerate() {
        let Some(level) = para.outline_level else {
            continue;
        };
        let text = dctx.zones.texts.get(idx).map_or("", String::as_str);
        let trimmed = text.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Some(hn) = heading_numbering {
            let unnumbered = hn
                .unnumbered_zones
                .iter()
                .any(|z| dctx.zones.paragraph_in_zone(idx, z));
            if !unnumbered {
                check_single_heading_numbering(
                    dctx,
                    rule,
                    para.paragraph_id,
                    level,
                    text,
                    hn,
                    prev_level,
                    out,
                );
            }
            prev_level = Some(level);
        }
        if !forbid_trailing_punct.is_empty()
            && let Some(last_ch) = trimmed.chars().next_back()
            && forbid_trailing_punct.contains(&last_ch)
        {
            let trimmed_end = text.trim_end();
            let ch_byte_start = trimmed_end.len().saturating_sub(last_ch.len_utf8());
            let utf16_start = text[..ch_byte_start].encode_utf16().count() as u32;
            let utf16_end = utf16_start.saturating_add(last_ch.len_utf16() as u32);
            push_doc_span(
                dctx,
                rule,
                DocSpanDraft {
                    paragraph_id: para.paragraph_id,
                    utf16_start,
                    utf16_end,
                    message: format!("{}: remove trailing `{last_ch}` from heading", rule.title),
                    suggestions: vec![String::new()],
                    fix_action: Some(ComplianceFixAction::ReplaceText {
                        replacement: String::new(),
                    }),
                },
                out,
            );
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn check_single_heading_numbering(
    dctx: &DocEvalContext<'_>,
    rule: &ComplianceRuleDef,
    paragraph_id: NodeId,
    level: u8,
    text: &str,
    hn: &HeadingNumberingSpec,
    prev_level: Option<u8>,
    out: &mut Vec<ProofSpan>,
) {
    let lead_bytes = text.len().saturating_sub(text.trim_start().len());
    let lead_utf16 = text[..lead_bytes].encode_utf16().count() as u32;
    let trimmed = text.trim();

    if hn.forbid_skipped_levels
        && let Some(prev) = prev_level
        && level > prev.saturating_add(1)
    {
        push_doc_span(
            dctx,
            rule,
            DocSpanDraft::at_start(
                paragraph_id,
                format!("{}: heading jumps from level {prev} to {level}", rule.title),
            ),
            out,
        );
    }
    if let Some(max_d) = hn.max_depth
        && level > max_d
    {
        push_doc_span(
            dctx,
            rule,
            DocSpanDraft::at_start(
                paragraph_id,
                format!(
                    "{}: heading level {level} exceeds maximum depth {max_d}",
                    rule.title
                ),
            ),
            out,
        );
    }
    if hn.progressive_decimal && !has_progressive_decimal_prefix(trimmed) {
        push_doc_span(
            dctx,
            rule,
            DocSpanDraft::at_start(
                paragraph_id,
                format!(
                    "{}: heading is missing a progressive decimal number",
                    rule.title
                ),
            ),
            out,
        );
    }
    if hn.forbid_trailing_dot
        && let Some(dot_end) = trailing_dot_after_heading_number(trimmed)
    {
        let dot_start = dot_end.saturating_sub(1);
        let utf16_start =
            lead_utf16.saturating_add(trimmed[..dot_start].encode_utf16().count() as u32);
        push_doc_span(
            dctx,
            rule,
            DocSpanDraft {
                paragraph_id,
                utf16_start,
                utf16_end: utf16_start.saturating_add(1),
                message: format!("{}: remove trailing dot after heading number", rule.title),
                suggestions: vec![String::new()],
                fix_action: Some(ComplianceFixAction::ReplaceText {
                    replacement: String::new(),
                }),
            },
            out,
        );
    }
}

fn has_progressive_decimal_prefix(trimmed: &str) -> bool {
    static PROGRESSIVE_RX: OnceLock<Regex> = OnceLock::new();
    let rx = PROGRESSIVE_RX.get_or_init(|| {
        Regex::new(r"^\d+(?:\.\d+)*\.?\s+").expect("static progressive decimal regex")
    });
    rx.is_match(trimmed)
}

fn trailing_dot_after_heading_number(trimmed: &str) -> Option<usize> {
    let bytes = trimmed.as_bytes();
    let mut i = 0usize;
    let mut saw_digit = false;
    while let Some(&b) = bytes.get(i) {
        if !b.is_ascii_digit() && b != b'.' {
            break;
        }
        if b.is_ascii_digit() {
            saw_digit = true;
        }
        i = i.saturating_add(1);
    }
    if saw_digit && i > 0 && bytes.get(i.saturating_sub(1)) == Some(&b'.') {
        let after_ok = bytes.get(i).is_none_or(|b| b.is_ascii_whitespace());
        if after_ok {
            return Some(i);
        }
    }
    None
}

/// Parameters for [`eval_cross_reference`].
pub(crate) struct CrossRefSpec<'a> {
    pub(crate) mode: CrossReferenceMode,
    pub(crate) zone: Option<&'a str>,
    pub(crate) include_ooxml_and_zotero_citations: bool,
    pub(crate) allowlist: &'a [String],
    pub(crate) emphasis_kinds: &'a [EmphasisKind],
}

/// Evaluates citation↔bibliography consistency, acronym first-use, and reference emphasis consistency.
pub(crate) fn eval_cross_reference(
    dctx: &DocEvalContext<'_>,
    rule: &ComplianceRuleDef,
    compiled_rx: Option<&CompiledRuleRegexes>,
    spec: &CrossRefSpec<'_>,
    out: &mut Vec<ProofSpan>,
) {
    match spec.mode {
        CrossReferenceMode::CitationToBibliography => {
            eval_citation_to_bib(dctx, rule, compiled_rx, spec, out);
        }
        CrossReferenceMode::AcronymFirstUse => {
            eval_acronym_first_use(dctx, rule, spec.allowlist, out);
        }
        CrossReferenceMode::ConsistentEmphasisInZone => {
            if let Some(zone_name) = spec.zone {
                eval_consistent_emphasis(dctx, rule, zone_name, spec.emphasis_kinds, out);
            }
        }
    }
}

fn eval_citation_to_bib(
    dctx: &DocEvalContext<'_>,
    rule: &ComplianceRuleDef,
    compiled_rx: Option<&CompiledRuleRegexes>,
    spec: &CrossRefSpec<'_>,
    out: &mut Vec<ProofSpan>,
) {
    let bib_zone = spec.zone.unwrap_or("references");
    let bib_indices = dctx.zones.indices_for_zone(bib_zone);
    if bib_indices.is_empty() {
        return;
    }
    let bib_set: BTreeSet<usize> = bib_indices.iter().copied().collect();
    let cite_rx = compiled_rx.and_then(|c| c.citation_regex.as_ref());
    let entry_rx = compiled_rx.and_then(|c| c.entry_key_regex.as_ref());

    let mut cited_keys: Vec<(String, NodeId)> = Vec::new();
    let mut cited_norm = BTreeSet::new();
    for (idx, para) in dctx.snapshot.paragraphs.iter().enumerate() {
        if bib_set.contains(&idx) || para.is_blank() {
            continue;
        }
        if spec.include_ooxml_and_zotero_citations {
            for tag in &para.citation_tags {
                let norm = normalize_key(tag);
                if !norm.is_empty() && cited_norm.insert(norm.clone()) {
                    cited_keys.push((tag.clone(), para.paragraph_id));
                }
            }
        }
        if let Some(rx) = cite_rx {
            let text = dctx.zones.texts.get(idx).map_or("", String::as_str);
            for caps in rx.captures_iter(text) {
                if let Some(m) = caps.get(1).or_else(|| caps.get(0)) {
                    let key = m.as_str().trim();
                    let norm = normalize_key(key);
                    if !norm.is_empty() && cited_norm.insert(norm) {
                        cited_keys.push((key.to_owned(), para.paragraph_id));
                    }
                }
            }
        }
    }

    let mut bib_keys: Vec<(String, NodeId)> = Vec::new();
    let mut bib_norm = BTreeSet::new();
    for idx in bib_indices {
        let Some(para) = dctx.snapshot.paragraphs.get(idx) else {
            continue;
        };
        if para.is_blank() {
            continue;
        }
        let text = dctx.zones.texts.get(idx).map_or("", String::as_str);
        if let Some(rx) = entry_rx {
            if let Some(caps) = rx.captures(text)
                && let Some(m) = caps.get(1).or_else(|| caps.get(0))
            {
                let key = m.as_str().trim();
                let norm = normalize_key(key);
                if !norm.is_empty() && bib_norm.insert(norm) {
                    bib_keys.push((key.to_owned(), para.paragraph_id));
                }
            }
        } else if let Some(first_word) = text.split([' ', ',', '.', '(']).next() {
            let norm = normalize_key(first_word);
            if !norm.is_empty() && bib_norm.insert(norm) {
                bib_keys.push((first_word.to_owned(), para.paragraph_id));
            }
        }
    }

    for (key, para_id) in &cited_keys {
        if !bib_norm.contains(&normalize_key(key)) {
            push_doc_span(
                dctx,
                rule,
                DocSpanDraft::at_start(
                    *para_id,
                    format!(
                        "{}: citation `{key}` has no matching entry in `{bib_zone}`",
                        rule.title
                    ),
                ),
                out,
            );
        }
    }
    for (key, para_id) in &bib_keys {
        if !cited_norm.contains(&normalize_key(key)) {
            push_doc_span(
                dctx,
                rule,
                DocSpanDraft::at_start(
                    *para_id,
                    format!(
                        "{}: reference `{key}` is never cited in the text",
                        rule.title
                    ),
                ),
                out,
            );
        }
    }
}

fn normalize_key(raw: &str) -> String {
    raw.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

fn eval_acronym_first_use(
    dctx: &DocEvalContext<'_>,
    rule: &ComplianceRuleDef,
    allowlist: &[String],
    out: &mut Vec<ProofSpan>,
) {
    static ACRONYM_REGEX: OnceLock<Regex> = OnceLock::new();
    let rx = ACRONYM_REGEX
        .get_or_init(|| Regex::new(r"\b([A-Z]{2,8})\b").expect("static acronym regex"));
    let mut seen: BTreeSet<String> = allowlist.iter().map(|s| s.to_ascii_uppercase()).collect();
    for (idx, para) in dctx.snapshot.paragraphs.iter().enumerate() {
        if para.outline_level.is_some() || para.is_blank() {
            continue;
        }
        let text = dctx.zones.texts.get(idx).map_or("", String::as_str);
        for m in rx.find_iter(text) {
            let acronym = m.as_str();
            if seen.contains(acronym) {
                continue;
            }
            seen.insert(acronym.to_owned());
            let before = &text[..m.start()];
            let is_defined = before.trim_end().ends_with('(')
                && before.contains(' ')
                && text[m.end()..].starts_with(')');
            if !is_defined {
                let utf16_start = before.encode_utf16().count() as u32;
                let utf16_end = utf16_start.saturating_add(acronym.encode_utf16().count() as u32);
                push_doc_span(
                    dctx,
                    rule,
                    DocSpanDraft {
                        paragraph_id: para.paragraph_id,
                        utf16_start,
                        utf16_end,
                        message: format!(
                            "{}: acronym \"{acronym}\" used before definition",
                            rule.title
                        ),
                        suggestions: Vec::new(),
                        fix_action: None,
                    },
                    out,
                );
            }
        }
    }
}

fn eval_consistent_emphasis(
    dctx: &DocEvalContext<'_>,
    rule: &ComplianceRuleDef,
    zone_name: &str,
    kinds: &[EmphasisKind],
    out: &mut Vec<ProofSpan>,
) {
    let active_kinds = if kinds.is_empty() {
        &[
            EmphasisKind::Bold,
            EmphasisKind::Italic,
            EmphasisKind::Underline,
        ][..]
    } else {
        kinds
    };
    let mut bold_entries = Vec::new();
    let mut italic_entries = Vec::new();
    let mut underline_entries = Vec::new();

    for idx in dctx.zones.indices_for_zone(zone_name) {
        let Some(para) = dctx.snapshot.paragraphs.get(idx) else {
            continue;
        };
        if para.is_blank() {
            continue;
        }
        let has_bold = para
            .runs
            .iter()
            .any(|r| r.format.as_ref().is_some_and(|f| f.bold));
        let has_italic = para
            .runs
            .iter()
            .any(|r| r.format.as_ref().is_some_and(|f| f.italic));
        let has_under = para
            .runs
            .iter()
            .any(|r| r.format.as_ref().is_some_and(|f| f.underline));
        if active_kinds.contains(&EmphasisKind::Bold) && has_bold {
            bold_entries.push(para.paragraph_id);
        }
        if active_kinds.contains(&EmphasisKind::Italic) && has_italic {
            italic_entries.push(para.paragraph_id);
        }
        if active_kinds.contains(&EmphasisKind::Underline) && has_under {
            underline_entries.push(para.paragraph_id);
        }
    }

    let used_kinds = usize::from(!bold_entries.is_empty())
        + usize::from(!italic_entries.is_empty())
        + usize::from(!underline_entries.is_empty());
    if used_kinds <= 1 {
        return;
    }

    let counts = [
        (EmphasisKind::Bold, &bold_entries),
        (EmphasisKind::Italic, &italic_entries),
        (EmphasisKind::Underline, &underline_entries),
    ];
    let dominant = counts
        .iter()
        .max_by_key(|(_, list)| list.len())
        .map(|(k, _)| *k);
    for (kind, list) in counts {
        if Some(kind) == dominant {
            continue;
        }
        for para_id in list {
            push_doc_span(
                dctx,
                rule,
                DocSpanDraft::at_start(
                    *para_id,
                    format!(
                        "{}: inconsistent emphasis ({kind:?}) inside `{zone_name}`; expected {dominant:?}",
                        rule.title
                    ),
                ),
                out,
            );
        }
    }
}

/// Checks if a rule is enabled inside document compliance evaluation.
#[must_use]
pub(crate) fn is_doc_rule_enabled(
    rule: &ComplianceRuleDef,
    disabled_override_ids: &BTreeSet<String>,
    config: &rocx_contracts::ComplianceConfig,
    locked_managed: bool,
) -> bool {
    !disabled_override_ids.contains(&rule.id) && is_rule_enabled(rule, config, locked_managed)
}
