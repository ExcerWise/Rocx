//! Structured [`ComplianceFixAction`] execution, atomic undo, Track Changes support,
//! and deterministic offset-safe batch phase ordering.

use std::collections::BTreeMap;

use rocx_contracts::{
    ComplianceAlignment, ComplianceFixAction, ComplianceLineSpacing, NodeId, PartId,
};
use rocx_store::{
    LifecycleOp, OoxmlElement, OoxmlProperty, SectionPageSetupSpec, StoryScope, TransactionOptions,
    TreeDocOp, ops::find_element_in_part,
};
use serde_json::{Value, json};

use super::compliance_fix::{find_story_for_paragraph, slice_utf16};
use super::{
    CommandError, EditorSession, TrackedAuthoringEngine, check_paragraphs_unprotected, is_xml_safe,
};
use crate::commands::formatting::{
    extract_paragraph_d8, extract_run_elem_d8_props, remove_props, run_slices_in_range,
};

const MAX_COMPOSITE_ACTIONS: usize = 8;

/// Deterministic phase priority for offset-safe batch compliance auto-fix execution:
/// `0 = SetSectionPageSetup`, `1 = SetParagraphFormat`, `2 = SetRunFormat`, `3 = Composite`,
/// `4 = ReplaceText` / legacy text replacement.
#[must_use]
pub fn compliance_fix_batch_phase(action: Option<&ComplianceFixAction>) -> u8 {
    match action {
        Some(ComplianceFixAction::SetSectionPageSetup { .. }) => 0,
        Some(ComplianceFixAction::SetParagraphFormat { .. }) => 1,
        Some(ComplianceFixAction::SetRunFormat { .. }) => 2,
        Some(ComplianceFixAction::Composite { .. }) => 3,
        Some(ComplianceFixAction::ReplaceText { .. }) | None => 4,
    }
}

/// Validates and applies a structured [`ComplianceFixAction`] inside a single atomic undo step.
pub(super) fn apply_structured_compliance_fix(
    session: &mut EditorSession,
    paragraph_id: NodeId,
    start_proj: Option<usize>,
    end_proj: Option<usize>,
    expected_text: Option<&str>,
    action: &ComplianceFixAction,
) -> Result<(bool, Value), CommandError> {
    validate_fix_action(action)?;

    let (story, part_id) = match action {
        ComplianceFixAction::SetSectionPageSetup { .. } => {
            (StoryScope::Body, session.package().main_part_id().clone())
        }
        _ => find_story_for_paragraph(session, paragraph_id).ok_or_else(|| {
            CommandError::BadRequest(format!("paragraph `{}` not found", paragraph_id.0))
        })?,
    };

    if !matches!(action, ComplianceFixAction::SetSectionPageSetup { .. }) {
        let part_root = session
            .package()
            .part(&part_id)
            .ok_or_else(|| CommandError::BadRequest("target part missing".to_owned()))?
            .root
            .clone();
        check_paragraphs_unprotected(session, &story, &part_id, &part_root, &[paragraph_id])?;
    }

    let sub_actions = flatten_and_order_actions(action)?;
    let has_section_setup = sub_actions
        .iter()
        .any(|a| matches!(a, ComplianceFixAction::SetSectionPageSetup { .. }));
    if has_section_setup && session.is_tracked_authoring() {
        return Err(CommandError::Rejected(
            rocx_store::StoreRejection::TrackedChangesUnsupported,
        ));
    }
    let needs_text_range = sub_actions.iter().any(|a| {
        matches!(
            a,
            ComplianceFixAction::ReplaceText { .. } | ComplianceFixAction::SetRunFormat { .. }
        )
    });
    let (final_ranges, full_final_len, current_slice) = if needs_text_range {
        resolve_target_final_ranges(
            session,
            &story,
            &part_id,
            paragraph_id,
            start_proj,
            end_proj,
            expected_text,
        )?
    } else {
        (Vec::new(), 0usize, String::new())
    };

    let tracked = session.tracked_authoring_config_opt();
    let sel_mark = Some(session.final_selection_mark());
    let ctx = ActionExecCtx {
        story: &story,
        part_id: &part_id,
        paragraph_id,
        final_ranges: &final_ranges,
        full_final_len,
        tracked: tracked.as_ref(),
    };

    let mut prepared_ops = Vec::new();
    for sub in &sub_actions {
        prepared_ops.push(prepare_sub_action(session.package(), &ctx, sub)?);
    }

    session.with_atomic_package_undo(story.clone(), sel_mark, |store| {
        for prepared in prepared_ops {
            execute_prepared_action(store, &ctx, prepared)?;
        }
        Ok(((), sel_mark))
    })?;

    Ok((
        true,
        json!({
            "paragraphId": paragraph_id.0,
            "replaced": current_slice,
            "appliedAction": action,
        }),
    ))
}

fn validate_fix_action(action: &ComplianceFixAction) -> Result<(), CommandError> {
    match action {
        ComplianceFixAction::Composite { actions } => {
            if actions.is_empty() {
                return Err(CommandError::BadRequest(
                    "composite fixAction must contain at least one sub-action".to_owned(),
                ));
            }
            if actions.len() > MAX_COMPOSITE_ACTIONS {
                return Err(CommandError::BadRequest(format!(
                    "composite fixAction exceeds {MAX_COMPOSITE_ACTIONS} sub-actions"
                )));
            }
            for sub in actions {
                if matches!(sub, ComplianceFixAction::Composite { .. }) {
                    return Err(CommandError::BadRequest(
                        "nested composite fixAction is not allowed (max depth 1)".to_owned(),
                    ));
                }
                validate_fix_action(sub)?;
            }
            Ok(())
        }
        ComplianceFixAction::ReplaceText { replacement } => {
            if !is_xml_safe(replacement) {
                return Err(CommandError::BadRequest(
                    "`replacement` contains disallowed XML characters".to_owned(),
                ));
            }
            Ok(())
        }
        ComplianceFixAction::SetRunFormat { font_family, .. } => {
            if let Some(fam) = font_family
                && (fam.trim().is_empty() || fam.len() > 256 || !is_xml_safe(fam))
            {
                return Err(CommandError::BadRequest(
                    "invalid font family name in fixAction".to_owned(),
                ));
            }
            Ok(())
        }
        ComplianceFixAction::SetParagraphFormat { .. }
        | ComplianceFixAction::SetSectionPageSetup { .. } => Ok(()),
    }
}

fn flatten_and_order_actions(
    action: &ComplianceFixAction,
) -> Result<Vec<ComplianceFixAction>, CommandError> {
    let mut list = match action {
        ComplianceFixAction::Composite { actions } => actions.clone(),
        single => vec![single.clone()],
    };
    list.sort_by_key(|a| compliance_fix_batch_phase(Some(a)));
    Ok(list)
}

type ResolvedFinalRanges = (Vec<(usize, usize)>, usize, String);

fn resolve_target_final_ranges(
    session: &EditorSession,
    story: &StoryScope,
    part_id: &PartId,
    paragraph_id: NodeId,
    start_proj: Option<usize>,
    end_proj: Option<usize>,
    expected_text: Option<&str>,
) -> Result<ResolvedFinalRanges, CommandError> {
    let para_text = {
        let part = session
            .package()
            .part(part_id)
            .ok_or_else(|| CommandError::BadRequest("target part missing".to_owned()))?;
        let para = find_element_in_part(part, paragraph_id)
            .ok_or_else(|| CommandError::BadRequest("target paragraph missing".to_owned()))?;
        session.project_paragraph_text(para)
    };
    let proj_len = para_text.encode_utf16().count();
    let (s, e) = match (start_proj, end_proj) {
        (Some(sv), Some(ev)) if sv < ev => (sv, ev),
        _ => (0, proj_len),
    };
    let current_slice = if s < e {
        slice_utf16(&para_text, s, e).unwrap_or_default()
    } else {
        String::new()
    };
    if let Some(exp) = expected_text
        && exp != current_slice
    {
        return Err(CommandError::BadRequest(format!(
            "target text changed (`{current_slice}` != `{exp}`)"
        )));
    }
    let final_ranges = if s < e {
        session.projected_to_final_ranges(story, paragraph_id, s, e)
    } else {
        Vec::new()
    };
    let full_final_len = session
        .package()
        .part(part_id)
        .and_then(|part| find_element_in_part(part, paragraph_id))
        .map_or(0, |para| {
            run_slices_in_range(para, 0, usize::MAX)
                .iter()
                .map(|&(_, end, _)| end)
                .max()
                .unwrap_or(0)
        });
    Ok((final_ranges, full_final_len, current_slice))
}

struct ActionExecCtx<'a> {
    story: &'a StoryScope,
    part_id: &'a PartId,
    paragraph_id: NodeId,
    final_ranges: &'a [(usize, usize)],
    full_final_len: usize,
    tracked: Option<&'a rocx_review::TrackedAuthoringConfig>,
}

enum PreparedAction {
    ReplaceText {
        ranges: Vec<(usize, usize)>,
        replacement: String,
    },
    SetRunFormat {
        writes: Vec<(usize, usize, Vec<OoxmlProperty>)>,
    },
    SetParagraphFormat {
        properties: Vec<OoxmlProperty>,
    },
    SetSectionPageSetup {
        setup: Option<Box<SectionPageSetupSpec>>,
        mirror_margins: Option<bool>,
    },
}

fn prepare_sub_action(
    pkg: &rocx_store::OoxmlPackage,
    ctx: &ActionExecCtx<'_>,
    action: &ComplianceFixAction,
) -> Result<PreparedAction, CommandError> {
    match action {
        ComplianceFixAction::ReplaceText { replacement } => Ok(PreparedAction::ReplaceText {
            ranges: ctx.final_ranges.to_vec(),
            replacement: replacement.clone(),
        }),
        ComplianceFixAction::SetRunFormat {
            font_family,
            font_size_half_pt,
            bold,
            italic,
            underline,
            all_caps,
            small_caps,
            superscript,
            subscript,
            color_rgb,
        } => {
            let part = pkg
                .part(ctx.part_id)
                .ok_or_else(|| CommandError::BadRequest("target part missing".to_owned()))?;
            let para = find_element_in_part(part, ctx.paragraph_id)
                .ok_or_else(|| CommandError::BadRequest("target paragraph missing".to_owned()))?;
            let patch = RunFormatPatch {
                font_family: font_family.as_deref(),
                font_size_half_pt: *font_size_half_pt,
                bold: *bold,
                italic: *italic,
                underline: *underline,
                all_caps: *all_caps,
                small_caps: *small_caps,
                superscript: *superscript,
                subscript: *subscript,
                color_rgb: *color_rgb,
            };
            let writes = build_run_writes(para, ctx, &patch);
            Ok(PreparedAction::SetRunFormat { writes })
        }
        ComplianceFixAction::SetParagraphFormat {
            alignment,
            line_spacing,
            indent_left_twips,
            indent_right_twips,
            indent_first_line_twips,
            indent_hanging_twips,
            space_before_twips,
            space_after_twips,
        } => {
            let part = pkg
                .part(ctx.part_id)
                .ok_or_else(|| CommandError::BadRequest("target part missing".to_owned()))?;
            let para = find_element_in_part(part, ctx.paragraph_id)
                .ok_or_else(|| CommandError::BadRequest("target paragraph missing".to_owned()))?;
            let mut props = extract_paragraph_d8(para);
            apply_para_patch(
                &mut props,
                &ParaFormatPatch {
                    alignment: *alignment,
                    line_spacing: *line_spacing,
                    indent_left_twips: *indent_left_twips,
                    indent_right_twips: *indent_right_twips,
                    indent_first_line_twips: *indent_first_line_twips,
                    indent_hanging_twips: *indent_hanging_twips,
                    space_before_twips: *space_before_twips,
                    space_after_twips: *space_after_twips,
                },
            );
            Ok(PreparedAction::SetParagraphFormat { properties: props })
        }
        ComplianceFixAction::SetSectionPageSetup {
            section_index,
            paper_width_twips,
            paper_height_twips,
            margin_top_twips,
            margin_bottom_twips,
            margin_left_twips,
            margin_right_twips,
            mirror_margins,
        } => {
            let has_sect = paper_width_twips.is_some()
                || paper_height_twips.is_some()
                || margin_top_twips.is_some()
                || margin_bottom_twips.is_some()
                || margin_left_twips.is_some()
                || margin_right_twips.is_some();
            let setup = if has_sect {
                Some(Box::new(SectionPageSetupSpec {
                    section_index: Some(*section_index),
                    page_width_twips: paper_width_twips.and_then(|v| i32::try_from(v).ok()),
                    page_height_twips: paper_height_twips.and_then(|v| i32::try_from(v).ok()),
                    margin_top_twips: margin_top_twips.and_then(|v| i32::try_from(v).ok()),
                    margin_bottom_twips: margin_bottom_twips.and_then(|v| i32::try_from(v).ok()),
                    margin_left_twips: margin_left_twips.and_then(|v| i32::try_from(v).ok()),
                    margin_right_twips: margin_right_twips.and_then(|v| i32::try_from(v).ok()),
                    ..SectionPageSetupSpec::default()
                }))
            } else {
                None
            };
            Ok(PreparedAction::SetSectionPageSetup {
                setup,
                mirror_margins: *mirror_margins,
            })
        }
        ComplianceFixAction::Composite { .. } => Err(CommandError::BadRequest(
            "unexpected nested composite action".to_owned(),
        )),
    }
}

fn execute_prepared_action(
    store: &mut rocx_store::TreePackageStore,
    ctx: &ActionExecCtx<'_>,
    prepared: PreparedAction,
) -> Result<(), CommandError> {
    match prepared {
        PreparedAction::ReplaceText {
            ranges,
            replacement,
        } => {
            let Some(&(first_start, _)) = ranges.iter().find(|&&(fs, fe)| fs < fe) else {
                return Ok(());
            };
            if let Some(cfg) = ctx.tracked {
                for &(fs, fe) in ranges.iter().rev().filter(|&&(s, e)| s < e) {
                    TrackedAuthoringEngine::delete_range(
                        store,
                        ctx.part_id,
                        ctx.paragraph_id,
                        fs,
                        fe,
                        cfg,
                    )?;
                }
                if !replacement.is_empty() {
                    TrackedAuthoringEngine::insert_text(
                        store,
                        ctx.part_id,
                        ctx.paragraph_id,
                        first_start,
                        &replacement,
                        cfg,
                    )?;
                }
            } else {
                let mut ops: Vec<TreeDocOp> = ranges
                    .iter()
                    .rev()
                    .copied()
                    .filter(|&(fs, fe)| fs < fe)
                    .map(|(fs, fe)| TreeDocOp::DeleteText {
                        paragraph_id: ctx.paragraph_id,
                        start: fs,
                        end: fe,
                    })
                    .collect();
                if !replacement.is_empty() {
                    ops.push(TreeDocOp::InsertText {
                        paragraph_id: ctx.paragraph_id,
                        offset: first_start,
                        text: replacement,
                    });
                }
                store.transact_story(
                    ctx.story.clone(),
                    ops,
                    TransactionOptions::with_history(false),
                )?;
            }
        }
        PreparedAction::SetRunFormat { writes } => {
            if let Some(cfg) = ctx.tracked {
                for (s, e, props) in writes {
                    if s < e {
                        TrackedAuthoringEngine::set_run_properties(
                            store,
                            ctx.part_id,
                            ctx.paragraph_id,
                            s,
                            e,
                            props,
                            cfg,
                        )?;
                    }
                }
            } else {
                let ops: Vec<TreeDocOp> = writes
                    .into_iter()
                    .filter(|(s, e, _)| s < e)
                    .map(|(s, e, properties)| TreeDocOp::SetRunProperties {
                        paragraph_id: ctx.paragraph_id,
                        start: s,
                        end: e,
                        properties,
                    })
                    .collect();
                if !ops.is_empty() {
                    store.transact_story(
                        ctx.story.clone(),
                        ops,
                        TransactionOptions::with_history(false),
                    )?;
                }
            }
        }
        PreparedAction::SetParagraphFormat { properties } => {
            if let Some(cfg) = ctx.tracked {
                TrackedAuthoringEngine::set_paragraph_properties(
                    store,
                    ctx.part_id,
                    ctx.paragraph_id,
                    properties,
                    cfg,
                )?;
            } else {
                store.transact_story(
                    ctx.story.clone(),
                    [TreeDocOp::SetParagraphProperties {
                        paragraph_id: ctx.paragraph_id,
                        properties,
                        suppress_line_numbers: None,
                        suppress_auto_hyphens: None,
                    }],
                    TransactionOptions::with_history(false),
                )?;
            }
        }
        PreparedAction::SetSectionPageSetup {
            setup,
            mirror_margins,
        } => {
            if let Some(spec) = setup {
                store.transact_story(
                    StoryScope::Body,
                    [TreeDocOp::SetSectionPageSetup(spec)],
                    TransactionOptions::with_history(false),
                )?;
            }
            if let Some(mm) = mirror_margins {
                store.apply_lifecycle_op(
                    &LifecycleOp::SetMirrorMargins(mm),
                    TransactionOptions::with_history(false),
                )?;
            }
        }
    }
    Ok(())
}

struct RunFormatPatch<'a> {
    font_family: Option<&'a str>,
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

fn build_run_writes(
    para: &OoxmlElement,
    ctx: &ActionExecCtx<'_>,
    patch: &RunFormatPatch<'_>,
) -> Vec<(usize, usize, Vec<OoxmlProperty>)> {
    let target_ranges: Vec<(usize, usize)> = if !ctx.final_ranges.is_empty() {
        ctx.final_ranges.to_vec()
    } else if ctx.full_final_len > 0 {
        vec![(0, ctx.full_final_len)]
    } else {
        return Vec::new();
    };
    let mut writes = Vec::new();
    for (rs, re) in target_ranges {
        let slices = run_slices_in_range(para, rs, re);
        for (s, e, run_elem) in slices {
            let mut props = extract_run_elem_d8_props(run_elem);
            apply_run_patch(&mut props, patch);
            writes.push((s, e, props));
        }
    }
    writes
}

fn apply_run_patch(props: &mut Vec<OoxmlProperty>, patch: &RunFormatPatch<'_>) {
    if let Some(fam) = patch.font_family {
        remove_props(props, &["rFonts"]);
        props.push(OoxmlProperty::with_attrs(
            "rFonts",
            [
                ("ascii", fam),
                ("hAnsi", fam),
                ("cs", fam),
                ("eastAsia", fam),
            ],
        ));
    }
    if let Some(half_pt) = patch.font_size_half_pt {
        remove_props(props, &["sz", "szCs"]);
        let val = half_pt.to_string();
        props.push(OoxmlProperty::val("sz", val.clone()));
        props.push(OoxmlProperty::val("szCs", val));
    }
    apply_toggle_pair(props, patch.bold, "b", "bCs");
    apply_toggle_pair(props, patch.italic, "i", "iCs");
    if let Some(u) = patch.underline {
        remove_props(props, &["u"]);
        props.push(OoxmlProperty::val("u", if u { "single" } else { "none" }));
    }
    apply_single_toggle(props, patch.all_caps, "caps");
    apply_single_toggle(props, patch.small_caps, "smallCaps");
    if patch.superscript == Some(true) {
        remove_props(props, &["vertAlign"]);
        props.push(OoxmlProperty::val("vertAlign", "superscript"));
    } else if patch.subscript == Some(true) {
        remove_props(props, &["vertAlign"]);
        props.push(OoxmlProperty::val("vertAlign", "subscript"));
    } else if patch.superscript == Some(false) || patch.subscript == Some(false) {
        remove_props(props, &["vertAlign"]);
        props.push(OoxmlProperty::val("vertAlign", "baseline"));
    }
    if let Some([r, g, b]) = patch.color_rgb {
        remove_props(props, &["color"]);
        props.push(OoxmlProperty::val(
            "color",
            format!("{r:02X}{g:02X}{b:02X}"),
        ));
    }
}

fn apply_toggle_pair(props: &mut Vec<OoxmlProperty>, flag: Option<bool>, primary: &str, cs: &str) {
    if let Some(on) = flag {
        remove_props(props, &[primary, cs]);
        let val = if on { "1" } else { "0" };
        props.push(OoxmlProperty::val(primary, val));
        props.push(OoxmlProperty::val(cs, val));
    }
}

fn apply_single_toggle(props: &mut Vec<OoxmlProperty>, flag: Option<bool>, name: &str) {
    if let Some(on) = flag {
        remove_props(props, &[name]);
        props.push(OoxmlProperty::val(name, if on { "1" } else { "0" }));
    }
}

struct ParaFormatPatch {
    alignment: Option<ComplianceAlignment>,
    line_spacing: Option<ComplianceLineSpacing>,
    indent_left_twips: Option<i32>,
    indent_right_twips: Option<i32>,
    indent_first_line_twips: Option<i32>,
    indent_hanging_twips: Option<i32>,
    space_before_twips: Option<u32>,
    space_after_twips: Option<u32>,
}

fn apply_para_patch(props: &mut Vec<OoxmlProperty>, patch: &ParaFormatPatch) {
    if let Some(align) = patch.alignment {
        remove_props(props, &["jc"]);
        let jc = match align {
            ComplianceAlignment::Left => "left",
            ComplianceAlignment::Center => "center",
            ComplianceAlignment::Right => "right",
            ComplianceAlignment::Justify => "both",
        };
        props.push(OoxmlProperty::val("jc", jc));
    }
    if patch.line_spacing.is_some()
        || patch.space_before_twips.is_some()
        || patch.space_after_twips.is_some()
    {
        let mut attrs: BTreeMap<String, String> = props
            .iter()
            .find(|p| p.local_name == "spacing")
            .map(|p| p.attributes.clone())
            .unwrap_or_default();
        if let Some(ls) = patch.line_spacing {
            match ls {
                ComplianceLineSpacing::Multiple { hundredths } => {
                    let line_240 = ((f64::from(hundredths) / 100.0) * 240.0).round() as i64;
                    attrs.insert("line".to_owned(), line_240.to_string());
                    attrs.insert("lineRule".to_owned(), "auto".to_owned());
                }
                ComplianceLineSpacing::Exact { twips } => {
                    attrs.insert("line".to_owned(), twips.to_string());
                    attrs.insert("lineRule".to_owned(), "exact".to_owned());
                }
                ComplianceLineSpacing::AtLeast { twips } => {
                    attrs.insert("line".to_owned(), twips.to_string());
                    attrs.insert("lineRule".to_owned(), "atLeast".to_owned());
                }
            }
        }
        if let Some(b) = patch.space_before_twips {
            attrs.insert("before".to_owned(), b.to_string());
        }
        if let Some(a) = patch.space_after_twips {
            attrs.insert("after".to_owned(), a.to_string());
        }
        remove_props(props, &["spacing"]);
        props.push(OoxmlProperty {
            local_name: "spacing".to_owned(),
            attributes: attrs,
        });
    }
    if patch.indent_left_twips.is_some()
        || patch.indent_right_twips.is_some()
        || patch.indent_first_line_twips.is_some()
        || patch.indent_hanging_twips.is_some()
    {
        let mut attrs: BTreeMap<String, String> = props
            .iter()
            .find(|p| p.local_name == "ind")
            .map(|p| p.attributes.clone())
            .unwrap_or_default();
        if let Some(l) = patch.indent_left_twips {
            attrs.insert("left".to_owned(), l.to_string());
        }
        if let Some(r) = patch.indent_right_twips {
            attrs.insert("right".to_owned(), r.to_string());
        }
        if let Some(fl) = patch.indent_first_line_twips {
            attrs.remove("hanging");
            attrs.insert("firstLine".to_owned(), fl.to_string());
        }
        if let Some(hg) = patch.indent_hanging_twips {
            attrs.remove("firstLine");
            attrs.insert("hanging".to_owned(), hg.to_string());
        }
        remove_props(props, &["ind"]);
        props.push(OoxmlProperty {
            local_name: "ind".to_owned(),
            attributes: attrs,
        });
    }
}
