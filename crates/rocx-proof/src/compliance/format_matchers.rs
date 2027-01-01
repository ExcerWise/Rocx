//! Formatting compliance matchers: live `runFormat` (Scope 2), `zoneTypography` (Scope 3),
//! and `paragraphFormat` (Scope 3).

use regex::Regex;
use rocx_contracts::{ComplianceAlignment, ComplianceFixAction, ComplianceLineSpacing};

use crate::compliance::compile::{parse_hex_color_rgb, parse_length_to_twips};
use crate::compliance::document::ParagraphComplianceInput;
use crate::compliance::evaluator::{
    RuleEvalCtx, find_next_literal, next_char_boundary, push_compliance_span,
    push_paragraph_compliance_span,
};
use crate::compliance::schema::{
    ComplianceRuleDef, LengthRangeSpec, LineSpacingConstraint, NumericRangeSpec, ZoneFontStyle,
};
use crate::compliance::zones::has_outer_quotes;
use crate::language::RunFormatSnapshot;
use crate::rules::ProofSpan;

/// Parameters for [`eval_run_format_live`].
pub(crate) struct RunFormatSpec<'a> {
    pub(crate) pattern: &'a str,
    pub(crate) is_regex: bool,
    pub(crate) case_insensitive: bool,
    pub(crate) require_italic: Option<bool>,
    pub(crate) require_bold: Option<bool>,
    pub(crate) require_underline: Option<bool>,
    pub(crate) require_superscript: Option<bool>,
    pub(crate) require_subscript: Option<bool>,
    pub(crate) allowed_font_families: &'a [String],
    pub(crate) font_size_pt: Option<NumericRangeSpec>,
}

/// Parameters for [`eval_zone_typography`].
pub(crate) struct ZoneTypographySpec<'a> {
    pub(crate) allowed_font_families: &'a [String],
    pub(crate) forbid_font_families: &'a [String],
    pub(crate) required_style: Option<ZoneFontStyle>,
    pub(crate) require_bold: Option<bool>,
    pub(crate) require_italic: Option<bool>,
    pub(crate) require_underline: Option<bool>,
    pub(crate) require_all_caps: Option<bool>,
    pub(crate) require_small_caps: Option<bool>,
    pub(crate) allow_inline_emphasis: bool,
    pub(crate) font_size_pt: Option<NumericRangeSpec>,
    pub(crate) allowed_colors_hex: &'a [String],
}

/// Parameters for [`eval_paragraph_format`].
pub(crate) struct ParagraphFormatSpec<'a> {
    pub(crate) allowed_alignments: &'a [ComplianceAlignment],
    pub(crate) line_spacing: Option<&'a LineSpacingConstraint>,
    pub(crate) indent_left: Option<&'a LengthRangeSpec>,
    pub(crate) indent_right: Option<&'a LengthRangeSpec>,
    pub(crate) indent_first_line: Option<&'a LengthRangeSpec>,
    pub(crate) indent_hanging: Option<&'a LengthRangeSpec>,
    pub(crate) space_before: Option<&'a LengthRangeSpec>,
    pub(crate) space_after: Option<&'a LengthRangeSpec>,
    pub(crate) require_blank_line_between_entries: Option<bool>,
    pub(crate) forbid_outer_quotes: bool,
    pub(crate) require_outer_quotes: bool,
}

/// Evaluates Scope 2 `runFormat` over flattened text using attached run format snapshots.
pub(crate) fn eval_run_format_live<F>(
    rctx: &mut RuleEvalCtx<'_>,
    spec: &RunFormatSpec<'_>,
    matcher_regex: Option<&Regex>,
    run_formats: &[Option<RunFormatSnapshot<'_>>],
    run_matches_pack: &mut F,
    out: &mut Vec<ProofSpan>,
) where
    F: FnMut(usize) -> bool,
{
    if run_formats.is_empty() {
        return;
    }
    let text = &rctx.ctx.flattened.text;
    let ranges = collect_run_format_matches(text, spec, matcher_regex);
    for (start, end) in ranges {
        if !rctx.can_emit(out) {
            break;
        }
        let Some(fmt) = format_at_byte(rctx, run_formats, start) else {
            continue;
        };
        let Some((fix_action, reasons)) = check_run_format_against_spec(fmt, spec) else {
            continue;
        };
        let matched = &text[start..end];
        let msg = format_with_template(rctx.rule, matched, &reasons.join("; "));
        if !push_compliance_span(
            rctx,
            start..end,
            msg,
            Vec::new(),
            Some(fix_action),
            run_matches_pack,
            out,
        ) {
            break;
        }
    }
}

fn collect_run_format_matches(
    text: &str,
    spec: &RunFormatSpec<'_>,
    matcher_regex: Option<&Regex>,
) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    if spec.is_regex {
        let Some(rx) = matcher_regex else {
            return out;
        };
        for m in rx.find_iter(text) {
            if m.start() < m.end() {
                out.push((m.start(), m.end()));
            }
        }
        return out;
    }
    let mut search_from = 0usize;
    while search_from < text.len() {
        let Some((start, end)) =
            find_next_literal(text, search_from, spec.pattern, !spec.case_insensitive)
        else {
            break;
        };
        out.push((start, end));
        search_from = end.max(next_char_boundary(text, start));
    }
    out
}

fn format_at_byte<'a>(
    rctx: &RuleEvalCtx<'_>,
    run_formats: &'a [Option<RunFormatSnapshot<'a>>],
    byte_offset: usize,
) -> Option<RunFormatSnapshot<'a>> {
    let idx = rctx
        .ctx
        .flattened
        .runs
        .partition_point(|meta| meta.range.end <= byte_offset);
    run_formats.get(idx).copied().flatten()
}

fn check_run_format_against_spec(
    fmt: RunFormatSnapshot<'_>,
    spec: &RunFormatSpec<'_>,
) -> Option<(ComplianceFixAction, Vec<String>)> {
    let mut fix = EmptyRunFix::default();
    let mut reasons = Vec::new();

    if let Some(req) = spec.require_italic
        && fmt.italic != req
    {
        fix.italic = Some(req);
        reasons.push(if req { "italic" } else { "not italic" }.to_owned());
    }
    if let Some(req) = spec.require_bold
        && fmt.bold != req
    {
        fix.bold = Some(req);
        reasons.push(if req { "bold" } else { "not bold" }.to_owned());
    }
    if let Some(req) = spec.require_underline
        && fmt.underline != req
    {
        fix.underline = Some(req);
        reasons.push(if req { "underline" } else { "no underline" }.to_owned());
    }
    if let Some(req) = spec.require_superscript
        && fmt.superscript != req
    {
        fix.superscript = Some(req);
        reasons.push(if req { "superscript" } else { "no superscript" }.to_owned());
    }
    if let Some(req) = spec.require_subscript
        && fmt.subscript != req
    {
        fix.subscript = Some(req);
        reasons.push(if req { "subscript" } else { "no subscript" }.to_owned());
    }
    check_font_family(fmt, spec.allowed_font_families, &[], &mut fix, &mut reasons);
    check_font_size(fmt, spec.font_size_pt, &mut fix, &mut reasons);

    fix.into_action().map(|action| (action, reasons))
}

#[derive(Default)]
struct EmptyRunFix {
    font_family: Option<String>,
    font_size_half_pt: Option<u16>,
    bold: Option<bool>,
    italic: Option<bool>,
    underline: Option<bool>,
    all_caps: Option<bool>,
    small_caps: Option<bool>,
    superscript: Option<bool>,
    subscript: Option<bool>,
    color_rgb: Option<[u8; 3]>,
}

impl EmptyRunFix {
    fn merge_from(&mut self, other: Self) {
        self.font_family = self.font_family.take().or(other.font_family);
        self.font_size_half_pt = self.font_size_half_pt.or(other.font_size_half_pt);
        self.bold = self.bold.or(other.bold);
        self.italic = self.italic.or(other.italic);
        self.underline = self.underline.or(other.underline);
        self.all_caps = self.all_caps.or(other.all_caps);
        self.small_caps = self.small_caps.or(other.small_caps);
        self.superscript = self.superscript.or(other.superscript);
        self.subscript = self.subscript.or(other.subscript);
        self.color_rgb = self.color_rgb.or(other.color_rgb);
    }

    fn has_any(&self) -> bool {
        self.font_family.is_some()
            || self.font_size_half_pt.is_some()
            || self.bold.is_some()
            || self.italic.is_some()
            || self.underline.is_some()
            || self.all_caps.is_some()
            || self.small_caps.is_some()
            || self.superscript.is_some()
            || self.subscript.is_some()
            || self.color_rgb.is_some()
    }

    fn into_action(self) -> Option<ComplianceFixAction> {
        if !self.has_any() {
            return None;
        }
        Some(ComplianceFixAction::SetRunFormat {
            font_family: self.font_family,
            font_size_half_pt: self.font_size_half_pt,
            bold: self.bold,
            italic: self.italic,
            underline: self.underline,
            all_caps: self.all_caps,
            small_caps: self.small_caps,
            superscript: self.superscript,
            subscript: self.subscript,
            color_rgb: self.color_rgb,
        })
    }
}

fn check_font_family(
    fmt: RunFormatSnapshot<'_>,
    allowed: &[String],
    forbidden: &[String],
    fix: &mut EmptyRunFix,
    reasons: &mut Vec<String>,
) {
    let actual = fmt.font_family.unwrap_or("");
    let is_forbidden = !actual.is_empty()
        && forbidden
            .iter()
            .any(|f| actual.eq_ignore_ascii_case(f.trim()));
    let not_allowed = !allowed.is_empty()
        && !allowed
            .iter()
            .any(|a| actual.eq_ignore_ascii_case(a.trim()));
    if is_forbidden || not_allowed {
        if let Some(target) = allowed.first() {
            fix.font_family = Some(target.clone());
            reasons.push(format!("font -> {target}"));
        } else {
            reasons.push(format!("forbidden font \"{actual}\""));
        }
    }
}

fn check_font_size(
    fmt: RunFormatSnapshot<'_>,
    spec_opt: Option<NumericRangeSpec>,
    fix: &mut EmptyRunFix,
    reasons: &mut Vec<String>,
) {
    let Some(spec) = spec_opt else {
        return;
    };
    let tol = spec.tolerance.unwrap_or(0.25);
    let actual = fmt.font_size_pt;
    let target_opt = if let Some(exact) = spec.exact {
        if (actual - exact).abs() > tol {
            Some(exact)
        } else {
            None
        }
    } else if let Some(min) = spec.min
        && actual + tol < min
    {
        Some(min)
    } else if let Some(max) = spec.max
        && actual - tol > max
    {
        Some(max)
    } else {
        None
    };

    if let Some(target) = target_opt {
        fix.font_size_half_pt = Some((target * 2.0).round().clamp(1.0, f32::from(u16::MAX)) as u16);
        reasons.push(format!("size {actual:.1} pt -> {target:.1} pt"));
    }
}

fn check_color_hex(
    fmt: RunFormatSnapshot<'_>,
    allowed_hex: &[String],
    fix: &mut EmptyRunFix,
    reasons: &mut Vec<String>,
) {
    if allowed_hex.is_empty() {
        return;
    }
    let parsed: Vec<[u8; 3]> = allowed_hex
        .iter()
        .filter_map(|h| parse_hex_color_rgb(h).ok())
        .collect();
    if parsed.is_empty() {
        return;
    }
    let actual = fmt.color_rgb.unwrap_or([0, 0, 0]);
    if !parsed.contains(&actual)
        && let Some(target) = parsed.first().copied()
    {
        fix.color_rgb = Some(target);
        reasons.push(format!(
            "color #{:02X}{:02X}{:02X} -> #{:02X}{:02X}{:02X}",
            actual[0], actual[1], actual[2], target[0], target[1], target[2]
        ));
    }
}

fn effective_style_flags(spec: &ZoneTypographySpec<'_>) -> (Option<bool>, Option<bool>) {
    let (preset_bold, preset_italic) = match spec.required_style {
        Some(ZoneFontStyle::Regular) => (Some(false), Some(false)),
        Some(ZoneFontStyle::Bold) => (Some(true), Some(false)),
        Some(ZoneFontStyle::Italic) => (Some(false), Some(true)),
        Some(ZoneFontStyle::BoldItalic) => (Some(true), Some(true)),
        None => (None, None),
    };
    (
        spec.require_bold.or(preset_bold),
        spec.require_italic.or(preset_italic),
    )
}

struct ZoneTypoRunResult {
    fix: EmptyRunFix,
    reasons: Vec<String>,
    style_bad: bool,
    reported_violation: bool,
}

fn eval_zone_typo_run(
    fmt: RunFormatSnapshot<'_>,
    spec: &ZoneTypographySpec<'_>,
    req_bold: Option<bool>,
    req_italic: Option<bool>,
) -> ZoneTypoRunResult {
    let mut fix = EmptyRunFix::default();
    let mut reasons = Vec::new();

    check_font_family(
        fmt,
        spec.allowed_font_families,
        spec.forbid_font_families,
        &mut fix,
        &mut reasons,
    );
    check_font_size(fmt, spec.font_size_pt, &mut fix, &mut reasons);
    check_color_hex(fmt, spec.allowed_colors_hex, &mut fix, &mut reasons);
    let non_style_bad = !reasons.is_empty();

    let (style_fix, style_reasons) = check_style_flags(fmt, spec, req_bold, req_italic);
    let style_bad = !style_reasons.is_empty();
    let defer_style = style_bad && spec.allow_inline_emphasis;
    if !defer_style {
        fix.merge_from(style_fix);
        reasons.extend(style_reasons);
    }

    ZoneTypoRunResult {
        fix,
        reasons,
        style_bad,
        reported_violation: non_style_bad || (style_bad && !spec.allow_inline_emphasis),
    }
}

fn check_style_flags(
    fmt: RunFormatSnapshot<'_>,
    spec: &ZoneTypographySpec<'_>,
    req_bold: Option<bool>,
    req_italic: Option<bool>,
) -> (EmptyRunFix, Vec<String>) {
    let mut fix = EmptyRunFix::default();
    let mut reasons = Vec::new();
    let checks = [
        (req_bold, fmt.bold, "bold", "not bold", 0u8),
        (req_italic, fmt.italic, "italic", "not italic", 1u8),
        (
            spec.require_underline,
            fmt.underline,
            "underline",
            "no underline",
            2u8,
        ),
        (
            spec.require_all_caps,
            fmt.all_caps,
            "all caps",
            "not all caps",
            3u8,
        ),
        (
            spec.require_small_caps,
            fmt.small_caps,
            "small caps",
            "not small caps",
            4u8,
        ),
    ];
    for (req_opt, actual, on_label, off_label, slot) in checks {
        if let Some(req) = req_opt
            && actual != req
        {
            match slot {
                0 => fix.bold = Some(req),
                1 => fix.italic = Some(req),
                2 => fix.underline = Some(req),
                3 => fix.all_caps = Some(req),
                _ => fix.small_caps = Some(req),
            }
            reasons.push(if req { on_label } else { off_label }.to_owned());
        }
    }
    (fix, reasons)
}

fn push_unique_reason(reasons: &mut Vec<String>, label: String) {
    if !reasons.contains(&label) {
        reasons.push(label);
    }
}

/// Evaluates Scope 3 `zoneTypography` against a single paragraph snapshot.
pub(crate) fn eval_zone_typography<F>(
    rctx: &mut RuleEvalCtx<'_>,
    para: &ParagraphComplianceInput,
    zone_label: &str,
    spec: &ZoneTypographySpec<'_>,
    run_matches_pack: &mut F,
    out: &mut Vec<ProofSpan>,
) where
    F: FnMut(usize) -> bool,
{
    if para.is_blank() || !rctx.can_emit(out) {
        return;
    }
    let total_chars: usize = para
        .runs
        .iter()
        .map(|r| r.text.trim().chars().count())
        .sum();
    if total_chars == 0 {
        return;
    }
    let (req_bold, req_italic) = effective_style_flags(spec);
    let mut style_mismatch_chars = 0usize;
    let mut merged_fix = EmptyRunFix::default();
    let mut violation_reasons: Vec<String> = Vec::new();
    let mut has_reported_violation = false;

    for run in &para.runs {
        let len = run.text.trim().chars().count();
        if len == 0 || run.no_proof {
            continue;
        }
        let Some(ref owned) = run.format else {
            continue;
        };
        let res = eval_zone_typo_run(owned.as_snapshot(), spec, req_bold, req_italic);
        if res.style_bad {
            style_mismatch_chars = style_mismatch_chars.saturating_add(len);
        }
        if res.reported_violation {
            has_reported_violation = true;
            merged_fix.merge_from(res.fix);
            for r in res.reasons {
                push_unique_reason(&mut violation_reasons, r);
            }
        }
    }

    // When `allow_inline_emphasis` is true, short inline emphasis runs (< 50% of chars)
    // are permitted while majority/base style mismatches still trigger.
    let majority_style_bad =
        spec.allow_inline_emphasis && style_mismatch_chars.saturating_mul(2) >= total_chars;
    if !has_reported_violation && !majority_style_bad {
        return;
    }
    if majority_style_bad {
        if let Some(req) = req_bold {
            merged_fix.bold = Some(req);
            push_unique_reason(
                &mut violation_reasons,
                if req { "bold" } else { "not bold" }.to_owned(),
            );
        }
        if let Some(req) = req_italic {
            merged_fix.italic = Some(req);
            push_unique_reason(
                &mut violation_reasons,
                if req { "italic" } else { "not italic" }.to_owned(),
            );
        }
    }

    let msg = format!(
        "{} ({zone_label}): {}",
        rctx.rule.title,
        violation_reasons.join(", ")
    );
    let _ =
        push_paragraph_compliance_span(rctx, msg, merged_fix.into_action(), run_matches_pack, out);
}

/// Evaluates Scope 3 `paragraphFormat` against a single paragraph snapshot.
pub(crate) fn eval_paragraph_format<F>(
    rctx: &mut RuleEvalCtx<'_>,
    para: &ParagraphComplianceInput,
    prev_para: Option<&ParagraphComplianceInput>,
    spec: &ParagraphFormatSpec<'_>,
    run_matches_pack: &mut F,
    out: &mut Vec<ProofSpan>,
) where
    F: FnMut(usize) -> bool,
{
    if para.is_blank() || !rctx.can_emit(out) {
        return;
    }
    let mut fix = EmptyParaFix::default();
    let mut reasons = Vec::new();

    if !spec.allowed_alignments.is_empty()
        && !spec.allowed_alignments.contains(&para.alignment)
        && let Some(&target) = spec.allowed_alignments.first()
    {
        fix.alignment = Some(target);
        reasons.push(format!("alignment -> {target:?}"));
    }

    if let Some(ls_spec) = spec.line_spacing {
        check_line_spacing(para.line_spacing, ls_spec, &mut fix, &mut reasons);
    }
    check_para_length_twips(
        para.indent_left_pt,
        spec.indent_left,
        "left indent",
        &mut fix.indent_left_twips,
        &mut reasons,
    );
    check_para_length_twips(
        para.indent_right_pt,
        spec.indent_right,
        "right indent",
        &mut fix.indent_right_twips,
        &mut reasons,
    );
    check_para_length_twips(
        para.indent_first_line_pt,
        spec.indent_first_line,
        "first-line indent",
        &mut fix.indent_first_line_twips,
        &mut reasons,
    );
    check_para_length_twips(
        para.indent_hanging_pt,
        spec.indent_hanging,
        "hanging indent",
        &mut fix.indent_hanging_twips,
        &mut reasons,
    );
    check_para_length_u32_twips(
        para.space_before_pt,
        spec.space_before,
        "space before",
        &mut fix.space_before_twips,
        &mut reasons,
    );
    check_para_length_u32_twips(
        para.space_after_pt,
        spec.space_after,
        "space after",
        &mut fix.space_after_twips,
        &mut reasons,
    );

    if spec.require_blank_line_between_entries == Some(true)
        && let Some(prev) = prev_para
        && !prev.is_blank()
        && prev.space_after_pt < 10.0
    {
        fix.space_after_twips = fix.space_after_twips.or(Some(240));
        reasons.push("missing blank line or >= 12 pt spacing between entries".to_owned());
    }

    let text = rctx.ctx.flattened.text.clone();
    let outer_quoted = has_outer_quotes(&text);
    let mut actions = Vec::new();
    if spec.forbid_outer_quotes && outer_quoted {
        reasons.push("remove outer quotation marks".to_owned());
        if let Some(stripped) = strip_outer_quotes(&text) {
            actions.push(ComplianceFixAction::ReplaceText {
                replacement: stripped,
            });
        }
    } else if spec.require_outer_quotes && !outer_quoted {
        reasons.push("add outer quotation marks".to_owned());
    }

    if reasons.is_empty() {
        return;
    }
    if let Some(para_action) = fix.into_action() {
        actions.insert(0, para_action);
    }
    let fix_action = match actions.len() {
        0 => None,
        1 => actions.into_iter().next(),
        _ => Some(ComplianceFixAction::Composite { actions }),
    };

    let msg = format!("{}: {}", rctx.rule.title, reasons.join("; "));
    let _ = push_paragraph_compliance_span(rctx, msg, fix_action, run_matches_pack, out);
}

#[derive(Default)]
struct EmptyParaFix {
    alignment: Option<ComplianceAlignment>,
    line_spacing: Option<ComplianceLineSpacing>,
    indent_left_twips: Option<i32>,
    indent_right_twips: Option<i32>,
    indent_first_line_twips: Option<i32>,
    indent_hanging_twips: Option<i32>,
    space_before_twips: Option<u32>,
    space_after_twips: Option<u32>,
}

impl EmptyParaFix {
    fn into_action(self) -> Option<ComplianceFixAction> {
        if self.alignment.is_none()
            && self.line_spacing.is_none()
            && self.indent_left_twips.is_none()
            && self.indent_right_twips.is_none()
            && self.indent_first_line_twips.is_none()
            && self.indent_hanging_twips.is_none()
            && self.space_before_twips.is_none()
            && self.space_after_twips.is_none()
        {
            return None;
        }
        Some(ComplianceFixAction::SetParagraphFormat {
            alignment: self.alignment,
            line_spacing: self.line_spacing,
            indent_left_twips: self.indent_left_twips,
            indent_right_twips: self.indent_right_twips,
            indent_first_line_twips: self.indent_first_line_twips,
            indent_hanging_twips: self.indent_hanging_twips,
            space_before_twips: self.space_before_twips,
            space_after_twips: self.space_after_twips,
        })
    }
}

fn check_line_spacing(
    actual: ComplianceLineSpacing,
    spec: &LineSpacingConstraint,
    fix: &mut EmptyParaFix,
    reasons: &mut Vec<String>,
) {
    if let Some(expected_mult) = spec.multiple {
        let tol = spec.tolerance.unwrap_or(0.05);
        let ok = match actual {
            ComplianceLineSpacing::Multiple { hundredths } => {
                ((f32::from(hundredths) / 100.0) - expected_mult).abs() <= tol
            }
            _ => false,
        };
        if !ok {
            let hundredths = (expected_mult * 100.0).round().clamp(50.0, 1000.0) as u16;
            fix.line_spacing = Some(ComplianceLineSpacing::Multiple { hundredths });
            reasons.push(format!("line spacing -> {expected_mult:.2}x"));
        }
        return;
    }
    if let Some(ref exact) = spec.exact
        && let Ok(tw) = parse_length_to_twips(exact)
    {
        let tol_tw = (spec.tolerance.unwrap_or(1.0) * 20.0).round().max(0.0) as u32;
        let ok = matches!(
            actual,
            ComplianceLineSpacing::Exact { twips } if twips.abs_diff(tw as u32) <= tol_tw
        );
        if !ok {
            fix.line_spacing = Some(ComplianceLineSpacing::Exact { twips: tw as u32 });
            reasons.push(format!("line spacing -> exact {:.1} pt", tw as f32 / 20.0));
        }
        return;
    }
    if let Some(ref at_least) = spec.at_least
        && let Ok(tw) = parse_length_to_twips(at_least)
    {
        let ok = matches!(
            actual,
            ComplianceLineSpacing::AtLeast { twips } if twips >= tw as u32
        );
        if !ok {
            fix.line_spacing = Some(ComplianceLineSpacing::AtLeast { twips: tw as u32 });
            reasons.push(format!(
                "line spacing -> at least {:.1} pt",
                tw as f32 / 20.0
            ));
        }
    }
}

fn check_para_length_twips(
    actual_pt: f32,
    spec_opt: Option<&LengthRangeSpec>,
    label: &str,
    out_twips: &mut Option<i32>,
    reasons: &mut Vec<String>,
) {
    let Some(spec) = spec_opt else {
        return;
    };
    let tol_pt = spec
        .tolerance
        .as_ref()
        .and_then(|s| parse_length_to_twips(s).ok())
        .map_or(1.5, |tw| tw as f32 / 20.0);
    let exact_pt = spec
        .exact
        .as_ref()
        .and_then(|s| parse_length_to_twips(s).ok())
        .map(|tw| tw as f32 / 20.0);
    let min_pt = spec
        .min
        .as_ref()
        .and_then(|s| parse_length_to_twips(s).ok())
        .map(|tw| tw as f32 / 20.0);
    let max_pt = spec
        .max
        .as_ref()
        .and_then(|s| parse_length_to_twips(s).ok())
        .map(|tw| tw as f32 / 20.0);

    let target_pt = if let Some(ex) = exact_pt {
        if (actual_pt - ex).abs() > tol_pt {
            Some(ex)
        } else {
            None
        }
    } else if let Some(min) = min_pt
        && actual_pt + tol_pt < min
    {
        Some(min)
    } else if let Some(max) = max_pt
        && actual_pt - tol_pt > max
    {
        Some(max)
    } else {
        None
    };

    if let Some(target) = target_pt {
        *out_twips = Some((target * 20.0).round() as i32);
        reasons.push(format!("{label} {actual_pt:.1} pt -> {target:.1} pt"));
    }
}

fn check_para_length_u32_twips(
    actual_pt: f32,
    spec_opt: Option<&LengthRangeSpec>,
    label: &str,
    out_twips: &mut Option<u32>,
    reasons: &mut Vec<String>,
) {
    let mut tmp = None;
    check_para_length_twips(actual_pt, spec_opt, label, &mut tmp, reasons);
    if let Some(tw) = tmp {
        *out_twips = Some(tw.max(0) as u32);
    }
}

fn strip_outer_quotes(text: &str) -> Option<String> {
    let trimmed = text.trim();
    let mut chars = trimmed.chars();
    let first = chars.next()?;
    let last = chars.next_back()?;
    if !matches!(first, '"' | '“' | '«' | '„' | '\'')
        || !matches!(last, '"' | '”' | '»' | '“' | '\'')
    {
        return None;
    }
    let lead_ws = &text[..text.len().saturating_sub(text.trim_start().len())];
    let trail_ws = &text[text.trim_end().len()..];
    let inner = chars.as_str().trim();
    Some(format!("{lead_ws}{inner}{trail_ws}"))
}

fn format_with_template(rule: &ComplianceRuleDef, matched: &str, actual: &str) -> String {
    if let Some(tpl) = rule.message.as_deref() {
        return tpl.replace("{match}", matched).replace("{actual}", actual);
    }
    format!("{}: \"{matched}\" ({actual})", rule.title)
}
