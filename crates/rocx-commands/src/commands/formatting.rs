//! D8-preserving text formatting, paragraph formatting, list, and section property commands.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use rocx_contracts::{
    DropCapMode, DropCapSpec, EmphasisMark, FontVariationCoord, LineNumberRestart, LineNumberingSpec,
    MAX_VARIATION_AXES, NodeId, OpenTypeFeatureSettings, OpenTypeLigatures, OpenTypeNumForm,
    OpenTypeNumSpacing, ParagraphComposerMode, RubyAlign, RubySpec,
};
use rocx_layout::{
    CaretPosition, ResolvedParagraphStyle, ResolvedRunStyle, StyleCascade, UnderlineStyle,
    VerticalAlign,
};
use rocx_review::TrackedAuthoringEngine;
use rocx_store::{
    ACCEPTED_PARAGRAPH_PROPERTIES, BorderEdgeName, BorderEdgeWrite, DocumentProtectionEdit,
    LifecycleOp, ListKind, MAX_SECTION_COLUMNS, MultilevelListLevelSpec, MultilevelListSpec,
    NodeKind, OoxmlElement, OoxmlNode, OoxmlProperty, PageBordersDisplay, PageBordersOffset,
    PageBordersSpec, PageBordersZOrder, PageOrientation, SectionBreakType, SectionColumnEntry,
    SectionColumnsSpec, SectionPageSetupSpec, SectionVerticalAlign, StoreRejection, StoryScope,
    TabAlignment, TabLeader, TabStopWrite, TransactionOptions, TreeDocOp, XmlNamespace,
    list_numbering_definitions, ops::find_element_in_part, project_final_paragraph_text,
    read_document_protection, read_paragraph_composer, read_rpr_opentype,
    read_section_line_numbering, read_tracking_settings,
};
use serde_json::{Map, Value, json};

use super::editing::extract_d8_from_rpr;
use super::{
    RegisteredCommand, check_selection_editable, collect_story_paragraphs, enabled_state,
    localized_disabled, localized_reason, obj_or_empty, opt_bool, opt_f64, opt_i32, opt_str,
    opt_u32, register_cmd, reject_unknown_keys, req_str, req_usize, story_part, story_part_and_id,
    u32_to_usize,
};
use crate::error::CommandError;
use crate::selection::{DocumentSelection, OrderedSelection};
use crate::session::EditorSession;

const MAX_TWIPS_SIGNED: i32 = 31_680;
const MAX_PAGE_SIZE_TWIPS: i32 = 63_360;

#[derive(Clone, Copy)]
enum RunPropTarget {
    Bold,
    Italic,
    Underline,
    Strike,
    DoubleStrike,
    Caps,
    SmallCaps,
    Subscript,
    Superscript,
}

pub(super) fn register(entries: &mut BTreeMap<&'static str, RegisteredCommand>) {
    register_cmd(
        entries,
        "text.bold",
        true,
        false,
        can_text_bold,
        exec_text_bold,
    );
    register_cmd(
        entries,
        "text.italic",
        true,
        false,
        can_text_italic,
        exec_text_italic,
    );
    register_cmd(
        entries,
        "text.underline",
        true,
        false,
        can_text_underline,
        exec_text_underline,
    );
    register_cmd(
        entries,
        "text.strike",
        true,
        false,
        can_text_strike,
        exec_text_strike,
    );
    register_cmd(
        entries,
        "text.doubleStrike",
        true,
        false,
        can_text_double_strike,
        exec_text_double_strike,
    );
    register_cmd(
        entries,
        "text.caps",
        true,
        false,
        can_text_caps,
        exec_text_caps,
    );
    register_cmd(
        entries,
        "text.smallCaps",
        true,
        false,
        can_text_small_caps,
        exec_text_small_caps,
    );
    register_cmd(
        entries,
        "text.letterSpacing",
        true,
        false,
        can_format_text,
        exec_text_letter_spacing,
    );
    register_cmd(
        entries,
        "text.position",
        true,
        false,
        can_format_text,
        exec_text_position,
    );
    register_cmd(
        entries,
        "text.subscript",
        true,
        false,
        can_text_subscript,
        exec_text_subscript,
    );
    register_cmd(
        entries,
        "text.superscript",
        true,
        false,
        can_text_superscript,
        exec_text_superscript,
    );
    register_cmd(
        entries,
        "text.color",
        true,
        false,
        can_format_text,
        exec_text_color,
    );
    register_cmd(
        entries,
        "text.highlight",
        true,
        false,
        can_format_text,
        exec_text_highlight,
    );
    register_cmd(
        entries,
        "text.fontFamily",
        true,
        false,
        can_format_text,
        exec_text_font_family,
    );
    register_cmd(
        entries,
        "text.fontSize",
        true,
        false,
        can_format_text,
        exec_text_font_size,
    );
    register_cmd(
        entries,
        "text.openType",
        true,
        true,
        can_format_text,
        exec_text_open_type,
    );
    register_cmd(
        entries,
        "text.fontVariations",
        true,
        true,
        can_format_text,
        exec_text_font_variations,
    );
    register_cmd(
        entries,
        "text.clearFormatting",
        true,
        true,
        can_format_text,
        exec_text_clear_formatting,
    );
    register_cmd(
        entries,
        "format.emphasisMark",
        true,
        true,
        can_format_text,
        exec_format_emphasis_mark,
    );
    register_cmd(
        entries,
        "format.ruby",
        true,
        true,
        can_format_text,
        exec_format_ruby,
    );

    register_cmd(
        entries,
        "paragraph.align",
        true,
        false,
        can_format_text,
        exec_paragraph_align,
    );
    register_cmd(
        entries,
        "paragraph.lineSpacing",
        true,
        false,
        can_format_text,
        exec_paragraph_line_spacing,
    );
    register_cmd(
        entries,
        "paragraph.indent",
        true,
        false,
        can_format_text,
        exec_paragraph_indent,
    );
    register_cmd(
        entries,
        "paragraph.borders",
        true,
        true,
        can_format_text,
        exec_paragraph_borders,
    );
    register_cmd(
        entries,
        "paragraph.dropCap",
        true,
        true,
        can_format_text,
        exec_paragraph_drop_cap,
    );
    register_cmd(
        entries,
        "paragraph.shading",
        true,
        false,
        can_format_text,
        exec_paragraph_shading,
    );
    register_cmd(
        entries,
        "paragraph.listToggle",
        true,
        true,
        can_list_toggle,
        exec_paragraph_list_toggle,
    );
    register_cmd(
        entries,
        "paragraph.listLevelUp",
        true,
        true,
        can_list_level_up,
        exec_paragraph_list_level_up,
    );
    register_cmd(
        entries,
        "paragraph.listLevelDown",
        true,
        true,
        can_list_level_down,
        exec_paragraph_list_level_down,
    );
    register_cmd(
        entries,
        "list.multilevel",
        true,
        true,
        can_format_text,
        exec_list_multilevel,
    );
    register_cmd(
        entries,
        "list.chapterNumbering",
        true,
        true,
        can_format_text,
        exec_list_chapter_numbering,
    );
    register_cmd(
        entries,
        "list.restartNumbering",
        true,
        true,
        can_restart_numbering,
        exec_list_restart_numbering,
    );
    register_cmd(
        entries,
        "list.continueNumbering",
        true,
        true,
        can_continue_numbering,
        exec_list_continue_numbering,
    );
    register_cmd(
        entries,
        "list.setNumberingValue",
        true,
        true,
        can_restart_numbering,
        exec_list_set_numbering_value,
    );
    register_cmd(
        entries,
        "list.listStyles",
        false,
        false,
        can_list_styles,
        exec_list_list_styles,
    );
    register_cmd(
        entries,
        "paragraph.contextualSpacing",
        true,
        false,
        can_contextual_spacing,
        exec_paragraph_contextual_spacing,
    );
    register_cmd(
        entries,
        "paragraph.pagination",
        true,
        false,
        can_format_text,
        exec_paragraph_pagination,
    );
    register_cmd(
        entries,
        "paragraph.tabs",
        true,
        true,
        can_format_text,
        exec_paragraph_tabs,
    );

    register_cmd(
        entries,
        "section.pageSize",
        true,
        true,
        can_format_text,
        exec_section_page_size,
    );
    register_cmd(
        entries,
        "section.orientation",
        true,
        true,
        can_format_text,
        exec_section_orientation,
    );
    register_cmd(
        entries,
        "section.margins",
        true,
        true,
        can_format_text,
        exec_section_margins,
    );
    register_cmd(
        entries,
        "section.pageBreak",
        true,
        true,
        can_section_break,
        exec_section_page_break,
    );
    register_cmd(
        entries,
        "section.continuousBreak",
        true,
        true,
        can_section_break,
        exec_section_continuous_break,
    );
    register_cmd(
        entries,
        "section.evenPageBreak",
        true,
        true,
        can_section_break,
        exec_section_even_page_break,
    );
    register_cmd(
        entries,
        "section.oddPageBreak",
        true,
        true,
        can_section_break,
        exec_section_odd_page_break,
    );
    register_cmd(
        entries,
        "section.pageSetupExtended",
        true,
        true,
        can_format_text,
        exec_section_page_setup_extended,
    );
    register_cmd(
        entries,
        "section.columns",
        true,
        true,
        can_format_text,
        exec_section_columns,
    );
    register_cmd(
        entries,
        "layout.lineNumbers",
        true,
        true,
        can_line_numbers,
        exec_layout_line_numbers,
    );
    register_cmd(
        entries,
        "paragraph.suppressLineNumbers",
        true,
        false,
        can_suppress_line_numbers,
        exec_paragraph_suppress_line_numbers,
    );
    register_cmd(
        entries,
        "paragraph.suppressAutoHyphens",
        true,
        true,
        can_suppress_auto_hyphens,
        exec_paragraph_suppress_auto_hyphens,
    );
    register_cmd(
        entries,
        "paragraph.format",
        true,
        false,
        can_format_text,
        exec_paragraph_format,
    );
    register_cmd(
        entries,
        "section.pageBorders",
        true,
        true,
        can_format_text,
        exec_section_page_borders,
    );
    register_cmd(
        entries,
        "doc.setParagraphComposer",
        true,
        true,
        can_set_paragraph_composer,
        exec_doc_set_paragraph_composer,
    );
}

fn can_set_paragraph_composer(session: &EditorSession) -> super::CanExecuteState {
    let prot = read_document_protection(session.package());
    if prot.enforced && prot.edit != DocumentProtectionEdit::None {
        return localized_disabled(session, "disabledReason.viewing");
    }
    let tracking = read_tracking_settings(session.package());
    if tracking.track_revisions || tracking.restricted_to_tracked_changes {
        return localized_disabled(session, "disabledReason.trackedOnly");
    }
    let active = read_paragraph_composer(session.package()) == ParagraphComposerMode::MultiLine;
    enabled_state(active)
}

fn exec_doc_set_paragraph_composer(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &["mode"])?;
    let mode_raw = req_str(map, "mode")?;
    let mode = match mode_raw {
        "greedy" => ParagraphComposerMode::Greedy,
        "multiLine" => ParagraphComposerMode::MultiLine,
        _ => {
            return Err(CommandError::BadRequest(format!(
                "invalid paragraph composer mode `{mode_raw}`"
            )));
        }
    };
    session.apply_lifecycle_op(
        &LifecycleOp::SetParagraphComposer(mode),
        TransactionOptions::interactive(),
    )?;
    let mode_label = match mode {
        ParagraphComposerMode::Greedy => "greedy",
        ParagraphComposerMode::MultiLine => "multiLine",
    };
    Ok((true, json!({ "mode": mode_label })))
}

fn can_format_text(session: &EditorSession) -> super::CanExecuteState {
    if let Some(reason_key) = check_selection_editable(session) {
        return localized_disabled(session, reason_key);
    }
    enabled_state(false)
}

fn can_text_bold(session: &EditorSession) -> super::CanExecuteState {
    can_toggle_run(session, RunPropTarget::Bold)
}

fn can_text_italic(session: &EditorSession) -> super::CanExecuteState {
    can_toggle_run(session, RunPropTarget::Italic)
}

fn can_text_underline(session: &EditorSession) -> super::CanExecuteState {
    can_toggle_run(session, RunPropTarget::Underline)
}

fn can_text_strike(session: &EditorSession) -> super::CanExecuteState {
    can_toggle_run(session, RunPropTarget::Strike)
}

fn can_text_double_strike(session: &EditorSession) -> super::CanExecuteState {
    can_toggle_run(session, RunPropTarget::DoubleStrike)
}

fn can_text_caps(session: &EditorSession) -> super::CanExecuteState {
    can_toggle_run(session, RunPropTarget::Caps)
}

fn can_text_small_caps(session: &EditorSession) -> super::CanExecuteState {
    can_toggle_run(session, RunPropTarget::SmallCaps)
}

fn can_text_subscript(session: &EditorSession) -> super::CanExecuteState {
    can_toggle_run(session, RunPropTarget::Subscript)
}

fn can_text_superscript(session: &EditorSession) -> super::CanExecuteState {
    can_toggle_run(session, RunPropTarget::Superscript)
}

fn can_toggle_run(session: &EditorSession, target: RunPropTarget) -> super::CanExecuteState {
    if let Some(reason_key) = check_selection_editable(session) {
        return localized_disabled(session, reason_key);
    }
    let active = is_run_target_active(session, target);
    enabled_state(active)
}

fn can_list_toggle(session: &EditorSession) -> super::CanExecuteState {
    if let Some(reason_key) = check_selection_editable(session) {
        return localized_disabled(session, reason_key);
    }
    let story = session.selection().story();
    let ordered = session.ordered_selection();
    let active = session
        .find_story_element(story, ordered.start.paragraph_id)
        .and_then(extract_paragraph_num_pr)
        .is_some();
    enabled_state(active)
}

fn can_list_level_up(session: &EditorSession) -> super::CanExecuteState {
    if let Some(reason_key) = check_selection_editable(session) {
        return localized_disabled(session, reason_key);
    }
    let story = session.selection().story();
    let ordered = session.ordered_selection();
    let Some(para) = session.find_story_element(story, ordered.start.paragraph_id) else {
        return localized_disabled(session, "disabledReason.unavailable");
    };
    match extract_paragraph_num_pr(para) {
        Some((_, level)) if level > 0 => enabled_state(false),
        _ => localized_disabled(session, "disabledReason.outermostLevel"),
    }
}

fn can_list_level_down(session: &EditorSession) -> super::CanExecuteState {
    if let Some(reason_key) = check_selection_editable(session) {
        return localized_disabled(session, reason_key);
    }
    let story = session.selection().story();
    let ordered = session.ordered_selection();
    let Some(para) = session.find_story_element(story, ordered.start.paragraph_id) else {
        return localized_disabled(session, "disabledReason.unavailable");
    };
    match extract_paragraph_num_pr(para) {
        Some((_, level)) if level < 8 => enabled_state(false),
        Some(_) => localized_disabled(session, "disabledReason.cannotIndentFurther"),
        None => localized_disabled(session, "disabledReason.unavailable"),
    }
}

fn active_paragraph_num_id(session: &EditorSession) -> Option<String> {
    if !matches!(session.selection().story(), StoryScope::Body) {
        return None;
    }
    let ordered = session.ordered_selection();
    let para = session.find_story_element(&StoryScope::Body, ordered.start.paragraph_id)?;
    let cascade = build_cascade(session);
    resolve_para_with_cascade(&cascade, para)
        .num_id
        .as_deref()
        .filter(|&id| id != "0")
        .map(str::to_owned)
}

fn can_restart_numbering(session: &EditorSession) -> super::CanExecuteState {
    if let Some(reason_key) = check_selection_editable(session) {
        return localized_disabled(session, reason_key);
    }
    if active_paragraph_num_id(session).is_some() {
        enabled_state(false)
    } else {
        localized_disabled(session, "disabledReason.unavailable")
    }
}

fn has_preceding_matching_list(session: &EditorSession, current_num_id: &str) -> bool {
    let defs = list_numbering_definitions(session.package());
    let Some(target_abs) = defs
        .iter()
        .find(|d| d.num_id == current_num_id)
        .map(|d| d.abstract_num_id.as_str())
    else {
        return false;
    };
    let num_to_abs: BTreeMap<&str, &str> = defs
        .iter()
        .map(|d| (d.num_id.as_str(), d.abstract_num_id.as_str()))
        .collect();
    let ordered = session.ordered_selection();
    let Some(part) = story_part(session.package(), &StoryScope::Body) else {
        return false;
    };
    let cascade = build_cascade(session);
    let paras = collect_story_paragraphs(part);
    let Some(idx) = paras
        .iter()
        .position(|&pid| pid == ordered.start.paragraph_id)
    else {
        return false;
    };
    paras[..idx].iter().any(|&pid| {
        find_element_in_part(part, pid).is_some_and(|p| {
            resolve_para_with_cascade(&cascade, p)
                .num_id
                .as_deref()
                .and_then(|nid| num_to_abs.get(nid).copied())
                == Some(target_abs)
        })
    })
}

fn can_continue_numbering(session: &EditorSession) -> super::CanExecuteState {
    if let Some(reason_key) = check_selection_editable(session) {
        return localized_disabled(session, reason_key);
    }
    let Some(num_id) = active_paragraph_num_id(session) else {
        return localized_disabled(session, "disabledReason.unavailable");
    };
    if has_preceding_matching_list(session, &num_id) {
        enabled_state(false)
    } else {
        localized_disabled(session, "disabledReason.unavailable")
    }
}

fn can_list_styles(_session: &EditorSession) -> super::CanExecuteState {
    enabled_state(false)
}

fn can_contextual_spacing(session: &EditorSession) -> super::CanExecuteState {
    if let Some(reason_key) = check_selection_editable(session) {
        return localized_disabled(session, reason_key);
    }
    let story = session.selection().story();
    let ordered = session.ordered_selection();
    let cascade = build_cascade(session);
    let active = session
        .find_story_element(story, ordered.start.paragraph_id)
        .is_some_and(|para| resolve_para_with_cascade(&cascade, para).contextual_spacing());
    enabled_state(active)
}

fn can_section_break(session: &EditorSession) -> super::CanExecuteState {
    if !matches!(session.selection().story(), StoryScope::Body) {
        return localized_disabled(session, "disabledReason.bodyOnlySectionBreak");
    }
    can_format_text(session)
}

fn can_line_numbers(session: &EditorSession) -> super::CanExecuteState {
    if let Some(reason_key) = check_selection_editable(session) {
        return localized_disabled(session, reason_key);
    }
    let active =
        read_section_line_numbering(session.package(), body_anchor_paragraph(session)).is_some();
    enabled_state(active)
}

fn can_suppress_line_numbers(session: &EditorSession) -> super::CanExecuteState {
    if let Some(reason_key) = check_selection_editable(session) {
        return localized_disabled(session, reason_key);
    }
    let story = session.selection().story();
    let ordered = session.ordered_selection();
    let cascade = build_cascade(session);
    let active = session
        .find_story_element(story, ordered.start.paragraph_id)
        .is_some_and(|para| resolve_para_with_cascade(&cascade, para).suppress_line_numbers());
    enabled_state(active)
}

fn can_suppress_auto_hyphens(session: &EditorSession) -> super::CanExecuteState {
    if let Some(reason_key) = check_selection_editable(session) {
        return localized_disabled(session, reason_key);
    }
    let story = session.selection().story();
    let ordered = session.ordered_selection();
    let cascade = build_cascade(session);
    let active = session
        .find_story_element(story, ordered.start.paragraph_id)
        .is_some_and(|para| resolve_para_with_cascade(&cascade, para).suppress_auto_hyphens());
    enabled_state(active)
}

fn exec_text_bold(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let explicit = opt_bool(map, "value")?;
    let desired = explicit.unwrap_or_else(|| !is_run_target_active(session, RunPropTarget::Bold));
    apply_run_transform(session, |props, inherited| {
        let base_bold = inherited.is_bold();
        remove_props(props, &["b", "bCs"]);
        if desired != base_bold {
            if desired {
                props.push(OoxmlProperty::flag("b"));
            } else {
                props.push(OoxmlProperty::val("b", "0"));
            }
        } else if desired {
            props.push(OoxmlProperty::flag("b"));
        }
    })?;
    Ok((true, json!({ "active": desired })))
}

fn exec_text_italic(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let explicit = opt_bool(map, "value")?;
    let desired = explicit.unwrap_or_else(|| !is_run_target_active(session, RunPropTarget::Italic));
    apply_run_transform(session, |props, inherited| {
        let base = inherited.is_italic();
        remove_props(props, &["i", "iCs"]);
        if desired != base {
            if desired {
                props.push(OoxmlProperty::flag("i"));
            } else {
                props.push(OoxmlProperty::val("i", "0"));
            }
        } else if desired {
            props.push(OoxmlProperty::flag("i"));
        }
    })?;
    Ok((true, json!({ "active": desired })))
}

fn exec_text_underline(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let desired_val: String = match map.get("value") {
        None | Some(Value::Null) => {
            if is_run_target_active(session, RunPropTarget::Underline) {
                "none".to_owned()
            } else {
                "single".to_owned()
            }
        }
        Some(Value::Bool(true)) => "single".to_owned(),
        Some(Value::Bool(false)) => "none".to_owned(),
        Some(Value::String(s)) => validate_underline_val(s)?,
        Some(_) => {
            return Err(CommandError::BadRequest(
                "`value` must be boolean or underline pattern string".to_owned(),
            ));
        }
    };
    let active = desired_val != "none";
    apply_run_transform(session, |props, inherited| {
        remove_props(props, &["u"]);
        if desired_val != "none" || inherited.underline != UnderlineStyle::None {
            props.push(OoxmlProperty::val("u", desired_val.as_str()));
        }
    })?;
    Ok((true, json!({ "active": active, "style": desired_val })))
}

fn exec_text_strike(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let explicit = opt_bool(map, "value")?;
    let desired = explicit.unwrap_or_else(|| !is_run_target_active(session, RunPropTarget::Strike));
    apply_run_transform(session, |props, inherited| {
        set_on_off_run_prop(props, "strike", desired, inherited.is_strike());
    })?;
    Ok((true, json!({ "active": desired })))
}

fn exec_text_double_strike(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let explicit = opt_bool(map, "value")?;
    let desired =
        explicit.unwrap_or_else(|| !is_run_target_active(session, RunPropTarget::DoubleStrike));
    apply_run_transform(session, |props, inherited| {
        set_on_off_run_prop(props, "dstrike", desired, inherited.is_double_strike());
    })?;
    Ok((true, json!({ "active": desired })))
}

fn exec_text_caps(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let explicit = opt_bool(map, "value")?;
    let desired = explicit.unwrap_or_else(|| !is_run_target_active(session, RunPropTarget::Caps));
    apply_run_transform(session, |props, inherited| {
        set_on_off_run_prop(props, "caps", desired, inherited.is_caps());
        if desired {
            clear_mutually_exclusive_caps(props, "smallCaps", inherited.is_small_caps());
        }
    })?;
    Ok((true, json!({ "active": desired })))
}

fn exec_text_small_caps(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let explicit = opt_bool(map, "value")?;
    let desired =
        explicit.unwrap_or_else(|| !is_run_target_active(session, RunPropTarget::SmallCaps));
    apply_run_transform(session, |props, inherited| {
        set_on_off_run_prop(props, "smallCaps", desired, inherited.is_small_caps());
        if desired {
            clear_mutually_exclusive_caps(props, "caps", inherited.is_caps());
        }
    })?;
    Ok((true, json!({ "active": desired })))
}

fn set_on_off_run_prop(props: &mut Vec<OoxmlProperty>, name: &str, desired: bool, inherited: bool) {
    remove_props(props, &[name]);
    if desired != inherited {
        if desired {
            props.push(OoxmlProperty::flag(name));
        } else {
            props.push(OoxmlProperty::val(name, "0"));
        }
    } else if desired {
        props.push(OoxmlProperty::flag(name));
    }
}

fn clear_mutually_exclusive_caps(
    props: &mut Vec<OoxmlProperty>,
    other_name: &str,
    other_inherited: bool,
) {
    let had_falsy_override = props.iter().any(|p| {
        p.local_name == other_name
            && p.attributes
                .get("val")
                .is_some_and(|v| matches!(v.as_str(), "0" | "false" | "off"))
    });
    remove_props(props, &[other_name]);
    if other_inherited || had_falsy_override {
        props.push(OoxmlProperty::val(other_name, "0"));
    }
}

fn exec_text_letter_spacing(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let twips_opt = parse_opt_signed_twips(map, "twips", "pt")?.or(parse_opt_signed_twips(
        map,
        "spacingTwips",
        "spacingPt",
    )?);
    apply_run_transform(session, |props, inherited| {
        remove_props(props, &["spacing"]);
        if let Some(tw) = twips_opt
            && (tw != 0 || inherited.letter_spacing_pt.abs() > f32::EPSILON)
        {
            props.push(OoxmlProperty::val("spacing", tw.to_string()));
        }
    })?;
    Ok((true, json!({ "twips": twips_opt })))
}

fn exec_text_position(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let twips_opt = parse_opt_signed_twips(map, "twips", "pt")?.or(parse_opt_signed_twips(
        map,
        "positionTwips",
        "positionPt",
    )?);
    // OOXML w:position/@w:val uses half-points (1 half-point = 10 twips).
    let hp_opt = twips_opt.map(|tw| (f64::from(tw) / 10.0).round() as i32);
    apply_run_transform(session, |props, inherited| {
        remove_props(props, &["position"]);
        if let Some(hp) = hp_opt
            && (hp != 0 || inherited.baseline_shift_pt.abs() > f32::EPSILON)
        {
            props.push(OoxmlProperty::val("position", hp.to_string()));
        }
    })?;
    Ok((true, json!({ "twips": twips_opt, "halfPoints": hp_opt })))
}

struct OpenTypeCommandPatch {
    ligatures: Option<Option<OpenTypeLigatures>>,
    num_form: Option<OpenTypeNumForm>,
    num_spacing: Option<OpenTypeNumSpacing>,
    contextual_alternates: Option<Option<bool>>,
    stylistic_sets: Option<u32>,
    char_scale_pct: Option<Option<u16>>,
    kerning_min_half_pt: Option<Option<u32>>,
}

impl OpenTypeCommandPatch {
    fn apply_to(&self, base: &OpenTypeFeatureSettings) -> OpenTypeFeatureSettings {
        let mut out = *base;
        if let Some(lig) = self.ligatures {
            out.ligatures = lig;
        }
        if let Some(nf) = self.num_form {
            out.num_form = nf;
        }
        if let Some(ns) = self.num_spacing {
            out.num_spacing = ns;
        }
        if let Some(ca) = self.contextual_alternates {
            out.contextual_alternates = ca;
        }
        if let Some(ss) = self.stylistic_sets {
            out.stylistic_sets = ss;
        }
        out.sanitized()
    }
}

fn parse_ligatures_opt(
    map: &Map<String, Value>,
) -> Result<Option<Option<OpenTypeLigatures>>, CommandError> {
    if !map.contains_key("ligatures") {
        return Ok(None);
    }
    let Some(raw) = opt_str(map, "ligatures")? else {
        return Ok(Some(None));
    };
    let trimmed = raw.trim();
    let parsed = match OpenTypeLigatures::from_w14_str(trimmed) {
        Some(v) => v,
        None => match trimmed {
            "standard_contextual" | "standardAndContextual" => {
                OpenTypeLigatures::StandardContextual
            }
            "discretionary" => OpenTypeLigatures::Discretional,
            other => {
                return Err(CommandError::BadRequest(format!(
                    "invalid `ligatures` value `{other}`"
                )));
            }
        },
    };
    Ok(Some(Some(parsed)))
}

fn parse_num_form_opt(map: &Map<String, Value>) -> Result<Option<OpenTypeNumForm>, CommandError> {
    if !map.contains_key("numForm") {
        return Ok(None);
    }
    let Some(raw) = opt_str(map, "numForm")? else {
        return Ok(Some(OpenTypeNumForm::Default));
    };
    let parsed = match raw.trim() {
        "default" => OpenTypeNumForm::Default,
        "lining" => OpenTypeNumForm::Lining,
        "oldStyle" | "oldstyle" | "old_style" => OpenTypeNumForm::OldStyle,
        other => {
            return Err(CommandError::BadRequest(format!(
                "invalid `numForm` value `{other}`"
            )));
        }
    };
    Ok(Some(parsed))
}

fn parse_num_spacing_opt(
    map: &Map<String, Value>,
) -> Result<Option<OpenTypeNumSpacing>, CommandError> {
    if !map.contains_key("numSpacing") {
        return Ok(None);
    }
    let Some(raw) = opt_str(map, "numSpacing")? else {
        return Ok(Some(OpenTypeNumSpacing::Default));
    };
    let parsed = match raw.trim() {
        "default" => OpenTypeNumSpacing::Default,
        "proportional" => OpenTypeNumSpacing::Proportional,
        "tabular" => OpenTypeNumSpacing::Tabular,
        other => {
            return Err(CommandError::BadRequest(format!(
                "invalid `numSpacing` value `{other}`"
            )));
        }
    };
    Ok(Some(parsed))
}

fn parse_stylistic_sets_item(item: &Value) -> Result<u32, CommandError> {
    if let Some(tag) = item.as_str() {
        let rest = tag.strip_prefix("ss").ok_or_else(|| {
            CommandError::BadRequest(format!("invalid stylistic set tag `{tag}`"))
        })?;
        if rest.len() != 2 || !rest.bytes().all(|b| b.is_ascii_digit()) {
            return Err(CommandError::BadRequest(format!(
                "invalid stylistic set tag `{tag}`"
            )));
        }
        let num = rest
            .parse::<u32>()
            .map_err(|_| CommandError::BadRequest(format!("invalid stylistic set tag `{tag}`")))?;
        if !(1..=20).contains(&num) {
            return Err(CommandError::BadRequest(format!(
                "stylistic set `{tag}` must be ss01..=ss20"
            )));
        }
        return Ok(1u32 << (num - 1));
    }
    if let Some(num) = item.as_u64()
        && (1..=20).contains(&num)
    {
        return Ok(1u32 << (num as u32 - 1));
    }
    Err(CommandError::BadRequest(
        "`stylisticSets` items must be strings `ss01`..`ss20` or integers 1..=20".to_owned(),
    ))
}

fn parse_stylistic_sets_opt(map: &Map<String, Value>) -> Result<Option<u32>, CommandError> {
    let Some(val) = map.get("stylisticSets") else {
        return Ok(None);
    };
    if val.is_null() {
        return Ok(Some(0));
    }
    if let Some(mask) = val.as_u64() {
        if mask > 0x000F_FFFF {
            return Err(CommandError::BadRequest(
                "`stylisticSets` bitmask out of 20-bit range".to_owned(),
            ));
        }
        return Ok(Some(mask as u32));
    }
    let Some(arr) = val.as_array() else {
        return Err(CommandError::BadRequest(
            "`stylisticSets` must be an array, integer mask, or null".to_owned(),
        ));
    };
    let mut mask = 0u32;
    for item in arr {
        mask |= parse_stylistic_sets_item(item)?;
    }
    Ok(Some(mask))
}

fn parse_char_scale_pct_opt(map: &Map<String, Value>) -> Result<Option<Option<u16>>, CommandError> {
    if !map.contains_key("charScalePct") {
        return Ok(None);
    }
    let Some(raw) = opt_i32(map, "charScalePct")? else {
        return Ok(Some(None));
    };
    if !(1..=600).contains(&raw) {
        return Err(CommandError::BadRequest(format!(
            "`charScalePct` {raw} must be in 1..=600"
        )));
    }
    Ok(Some(Some(raw as u16)))
}

fn parse_kerning_min_opt(map: &Map<String, Value>) -> Result<Option<Option<u32>>, CommandError> {
    if !map.contains_key("kerningMinPt") {
        return Ok(None);
    }
    let Some(pt) = opt_f64(map, "kerningMinPt")? else {
        return Ok(Some(None));
    };
    if !pt.is_finite() || !(0.0..=1638.0).contains(&pt) {
        return Err(CommandError::BadRequest(format!(
            "`kerningMinPt` {pt} must be finite and in 0..=1638"
        )));
    }
    Ok(Some(Some((pt * 2.0).round() as u32)))
}

fn parse_open_type_patch(params: &Value) -> Result<OpenTypeCommandPatch, CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(
        map,
        &[
            "ligatures",
            "numForm",
            "numSpacing",
            "contextualAlternates",
            "stylisticSets",
            "charScalePct",
            "kerningMinPt",
        ],
    )?;
    let contextual_alternates = if map.contains_key("contextualAlternates") {
        Some(opt_bool(map, "contextualAlternates")?)
    } else {
        None
    };
    Ok(OpenTypeCommandPatch {
        ligatures: parse_ligatures_opt(map)?,
        num_form: parse_num_form_opt(map)?,
        num_spacing: parse_num_spacing_opt(map)?,
        contextual_alternates,
        stylistic_sets: parse_stylistic_sets_opt(map)?,
        char_scale_pct: parse_char_scale_pct_opt(map)?,
        kerning_min_half_pt: parse_kerning_min_opt(map)?,
    })
}

fn apply_scale_kern_props(
    props: &mut Vec<OoxmlProperty>,
    char_scale_pct: Option<Option<u16>>,
    kerning_min_half_pt: Option<Option<u32>>,
) {
    if let Some(scale_opt) = char_scale_pct {
        remove_props(props, &["w"]);
        if let Some(pct) = scale_opt {
            props.push(OoxmlProperty::val("w", pct.to_string()));
        }
    }
    if let Some(kern_opt) = kerning_min_half_pt {
        remove_props(props, &["kern"]);
        if let Some(hp) = kern_opt {
            props.push(OoxmlProperty::val("kern", hp.to_string()));
        }
    }
}

fn collapsed_caret_base_opentype(
    session: &EditorSession,
    story: &StoryScope,
    ordered: &OrderedSelection,
) -> OpenTypeFeatureSettings {
    if let Some(pending) = session.pending_run_opentype() {
        return *pending;
    }
    let final_off = session.projected_to_final_caret(
        story,
        ordered.start.paragraph_id,
        u32_to_usize(ordered.start.utf16_offset),
    );
    let Some(part) = story_part(session.package(), story) else {
        return OpenTypeFeatureSettings::default();
    };
    let Some(para) = find_element_in_part(part, ordered.start.paragraph_id) else {
        return OpenTypeFeatureSettings::default();
    };
    let rpr = run_elem_at_offset(para, final_off)
        .and_then(|r| {
            r.children
                .iter()
                .find_map(|c| c.as_element().filter(|e| e.is_wml("rPr")))
        })
        .or_else(|| {
            para.children
                .iter()
                .find_map(|c| c.as_element().filter(|e| e.is_wml("pPr")))
                .and_then(|ppr| {
                    ppr.children
                        .iter()
                        .find_map(|c| c.as_element().filter(|e| e.is_wml("rPr")))
                })
        });
    rpr.map_or_else(OpenTypeFeatureSettings::default, |el| read_rpr_opentype(el))
}

fn build_open_type_ops_for_selection(
    session: &EditorSession,
    story: &StoryScope,
    ordered: &OrderedSelection,
    patch: &OpenTypeCommandPatch,
) -> Result<Vec<TreeDocOp>, CommandError> {
    let ranges = selected_run_ranges(session, story, ordered)?;
    let part = story_part(session.package(), story)
        .ok_or_else(|| CommandError::BadRequest("active story missing".to_owned()))?;
    let mut ops = Vec::new();
    for (pid, range_s, range_e) in ranges {
        if range_s >= range_e {
            continue;
        }
        let Some(para) = find_element_in_part(part, pid) else {
            continue;
        };
        let slices = run_slices_in_range(para, range_s, range_e);
        if slices.is_empty() {
            ops.push(TreeDocOp::SetRunTypography {
                paragraph_id: pid,
                start: range_s,
                end: range_e,
                opentype: Some(patch.apply_to(&OpenTypeFeatureSettings::default())),
                variations: None,
                char_scale_pct: patch.char_scale_pct,
                kerning_min_half_pt: patch.kerning_min_half_pt,
            });
            continue;
        }
        for (s, e, run_elem) in slices {
            let existing = run_elem
                .children
                .iter()
                .find_map(|c| c.as_element().filter(|el| el.is_wml("rPr")))
                .map_or_else(OpenTypeFeatureSettings::default, |el| read_rpr_opentype(el));
            ops.push(TreeDocOp::SetRunTypography {
                paragraph_id: pid,
                start: s,
                end: e,
                opentype: Some(patch.apply_to(&existing)),
                variations: None,
                char_scale_pct: patch.char_scale_pct,
                kerning_min_half_pt: patch.kerning_min_half_pt,
            });
        }
    }
    Ok(ops)
}

fn exec_text_open_type(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let patch = parse_open_type_patch(params)?;
    let story = session.selection().story().clone();
    let ordered = session.ordered_selection();
    if session.selection().is_collapsed() {
        let base_ot = collapsed_caret_base_opentype(session, &story, &ordered);
        let next_ot = patch.apply_to(&base_ot);
        if patch.char_scale_pct.is_some() || patch.kerning_min_half_pt.is_some() {
            apply_run_transform(session, |props, _| {
                apply_scale_kern_props(props, patch.char_scale_pct, patch.kerning_min_half_pt);
            })?;
        }
        session.set_pending_run_opentype(Some(next_ot));
        return Ok((
            true,
            json!({
                "stylisticSets": next_ot.stylistic_sets,
                "charScalePct": patch.char_scale_pct.flatten(),
            }),
        ));
    }
    let ops = build_open_type_ops_for_selection(session, &story, &ordered, &patch)?;
    if !ops.is_empty() {
        session.transact_story(story, ops, TransactionOptions::interactive())?;
    }
    session.set_pending_run_props(None);
    Ok((
        true,
        json!({
            "charScalePct": patch.char_scale_pct.flatten(),
            "kerningMinHalfPt": patch.kerning_min_half_pt.flatten(),
        }),
    ))
}

fn parse_variation_axes_param(params: &Value) -> Result<Vec<FontVariationCoord>, CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &["axes"])?;
    let arr = map
        .get("axes")
        .and_then(Value::as_array)
        .ok_or_else(|| CommandError::BadRequest("missing required `axes` array".to_owned()))?;
    if arr.len() > MAX_VARIATION_AXES {
        return Err(CommandError::BadRequest(format!(
            "`axes` length {} exceeds MAX_VARIATION_AXES ({MAX_VARIATION_AXES})",
            arr.len()
        )));
    }
    let mut coords = Vec::with_capacity(arr.len());
    let mut seen = BTreeSet::new();
    for item in arr {
        let item_map = item.as_object().ok_or_else(|| {
            CommandError::BadRequest("each axis entry must be a JSON object".to_owned())
        })?;
        reject_unknown_keys(item_map, &["tag", "value"])?;
        let tag_str = item_map
            .get("tag")
            .and_then(Value::as_str)
            .ok_or_else(|| CommandError::BadRequest("axis `tag` must be a string".to_owned()))?;
        let tag_bytes: [u8; 4] = tag_str.as_bytes().try_into().map_err(|_| {
            CommandError::BadRequest(format!("axis `tag` `{tag_str}` must be 4 ASCII bytes"))
        })?;
        let val = item_map
            .get("value")
            .and_then(Value::as_f64)
            .ok_or_else(|| CommandError::BadRequest("axis `value` must be a number".to_owned()))?;
        if !val.is_finite() {
            return Err(CommandError::BadRequest(
                "axis `value` must be finite".to_owned(),
            ));
        }
        let coord = FontVariationCoord::new(tag_bytes, val as f32)
            .map_err(|e| CommandError::BadRequest(e.to_string()))?;
        if !seen.insert(coord.tag) {
            return Err(CommandError::BadRequest(format!(
                "duplicate variation axis tag `{}`",
                coord.tag_str()
            )));
        }
        coords.push(coord);
    }
    Ok(coords)
}

fn exec_text_font_variations(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let coords = parse_variation_axes_param(params)?;
    let story = session.selection().story().clone();
    let ordered = session.ordered_selection();
    let serialized: Vec<Value> = coords
        .iter()
        .map(|c| json!({ "tag": c.tag_str(), "value": c.value }))
        .collect();
    if session.selection().is_collapsed() {
        session.set_pending_run_variations(Some(coords));
        return Ok((true, json!({ "axes": serialized })));
    }
    let ranges = selected_run_ranges(session, &story, &ordered)?;
    let ops: Vec<TreeDocOp> = ranges
        .into_iter()
        .filter(|(_, s, e)| *s < *e)
        .map(|(pid, s, e)| TreeDocOp::SetRunTypography {
            paragraph_id: pid,
            start: s,
            end: e,
            opentype: None,
            variations: Some(coords.clone()),
            char_scale_pct: None,
            kerning_min_half_pt: None,
        })
        .collect();
    if !ops.is_empty() {
        session.transact_story(story, ops, TransactionOptions::interactive())?;
    }
    session.set_pending_run_props(None);
    Ok((true, json!({ "axes": serialized })))
}

fn parse_emphasis_mark_param(raw: &str) -> Result<EmphasisMark, CommandError> {
    EmphasisMark::from_wml(raw)
        .ok_or_else(|| CommandError::BadRequest(format!("invalid emphasis mark `{raw}`")))
}

fn exec_format_emphasis_mark(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &["mark"])?;
    let mark_raw = req_str(map, "mark")?;
    let mark = parse_emphasis_mark_param(mark_raw)?;
    let story = session.selection().story().clone();
    let ordered = session.ordered_selection();
    if session.selection().is_collapsed() {
        apply_run_transform(session, |props, _| {
            remove_props(props, &["em"]);
            if mark != EmphasisMark::None {
                props.push(OoxmlProperty::val("em", mark.as_wml()));
            }
        })?;
        return Ok((true, json!({ "mark": mark.as_wml() })));
    }
    let ranges = selected_run_ranges(session, &story, &ordered)?;
    let ops: Vec<TreeDocOp> = ranges
        .into_iter()
        .filter(|(_, s, e)| *s < *e)
        .map(|(paragraph_id, start, end)| TreeDocOp::SetEmphasisMark {
            paragraph_id,
            start,
            end,
            mark,
        })
        .collect();
    if !ops.is_empty() {
        session.transact_story(story, ops, TransactionOptions::interactive())?;
    }
    session.set_pending_run_props(None);
    Ok((true, json!({ "mark": mark.as_wml() })))
}

fn parse_ruby_align_param(raw: &str) -> Result<RubyAlign, CommandError> {
    RubyAlign::from_wml(raw)
        .ok_or_else(|| CommandError::BadRequest(format!("invalid rubyAlign `{raw}`")))
}

fn utf16_slice(text: &str, start_u16: usize, end_u16: usize) -> String {
    let mut out = String::new();
    let mut pos = 0usize;
    for ch in text.chars() {
        let len = ch.len_utf16();
        let next = pos + len;
        if next > start_u16 && pos < end_u16 {
            out.push(ch);
        }
        pos = next;
    }
    out
}

fn find_ruby_node_near_offset(elem: &OoxmlElement, target_u16: usize, cursor: &mut usize) -> Option<NodeId> {
    for child in &elem.children {
        let Some(ce) = child.as_element() else {
            continue;
        };
        if ce.is_wml("pPr")
            || ce.is_wml("rPr")
            || ce.is_wml("del")
            || ce.is_wml("moveFrom")
            || ce.is_wml("instrText")
            || ce.is_wml("delInstrText")
        {
            continue;
        }
        if ce.kind == NodeKind::Ruby || ce.is_wml("ruby") {
            let start = *cursor;
            *cursor += 1;
            if target_u16 == start || target_u16 == start + 1 {
                return Some(ce.id);
            }
            continue;
        }
        if ce.is_wml("t") {
            for n in &ce.children {
                if let OoxmlNode::Text(t) = n {
                    *cursor += t.value.encode_utf16().count();
                }
            }
            continue;
        }
        if is_unit_atom_elem(ce) || ce.is_wml("pict") {
            *cursor += 1;
            continue;
        }
        if let Some(found) = find_ruby_node_near_offset(ce, target_u16, cursor) {
            return Some(found);
        }
    }
    None
}

fn parse_ruby_spec_from_map(
    map: &Map<String, Value>,
    default_base: Option<String>,
) -> Result<RubySpec, CommandError> {
    let rt_text = req_str(map, "rubyText")?.to_owned();
    if rt_text.is_empty() || rt_text.chars().count() > 256 {
        return Err(CommandError::BadRequest(
            "`rubyText` must be 1..=256 characters".to_owned(),
        ));
    }
    let base_text = match opt_str(map, "baseText")? {
        Some(s) => {
            if s.is_empty() || s.chars().count() > 256 {
                return Err(CommandError::BadRequest(
                    "`baseText` must be 1..=256 characters".to_owned(),
                ));
            }
            Some(s.to_owned())
        }
        None => default_base,
    };
    let align = match opt_str(map, "align")? {
        Some(raw) => parse_ruby_align_param(raw)?,
        None => RubyAlign::Center,
    };
    let hps_u32 = opt_u32(map, "hps")?.unwrap_or(10);
    if hps_u32 == 0 || hps_u32 > 400 {
        return Err(CommandError::BadRequest(
            "`hps` must be 1..=400 half-points".to_owned(),
        ));
    }
    let hps_raise_i32 = opt_i32(map, "hpsRaise")?.unwrap_or(18);
    if !(0..=800).contains(&hps_raise_i32) {
        return Err(CommandError::BadRequest(
            "`hpsRaise` must be 0..=800 half-points".to_owned(),
        ));
    }
    let hps_base_u32 = opt_u32(map, "hpsBaseText")?.unwrap_or(20);
    if hps_base_u32 == 0 || hps_base_u32 > 800 {
        return Err(CommandError::BadRequest(
            "`hpsBaseText` must be 1..=800 half-points".to_owned(),
        ));
    }
    let lid = opt_str(map, "lid")?.unwrap_or("ja-JP").to_owned();
    if lid.is_empty() || lid.len() > 32 {
        return Err(CommandError::BadRequest(
            "`lid` must be 1..=32 bytes".to_owned(),
        ));
    }
    Ok(RubySpec {
        rt_text,
        base_text,
        align,
        hps: hps_u32 as u16,
        hps_raise: hps_raise_i32 as u16,
        hps_base_text: hps_base_u32 as u16,
        lid,
    })
}

fn resolve_ruby_target_node_id(
    map: &Map<String, Value>,
    para: &OoxmlElement,
    caret_final: usize,
) -> Result<NodeId, CommandError> {
    if let Some(val) = map.get("rubyNodeId") {
        let raw = val.as_u64().ok_or_else(|| {
            CommandError::BadRequest("`rubyNodeId` must be an unsigned integer".to_owned())
        })?;
        return Ok(NodeId(raw));
    }
    let mut cursor = 0usize;
    find_ruby_node_near_offset(para, caret_final, &mut cursor).ok_or_else(|| {
        CommandError::BadRequest("no `<w:ruby>` element found at caret".to_owned())
    })
}

fn exec_format_ruby(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(
        map,
        &[
            "action",
            "rubyText",
            "baseText",
            "align",
            "hps",
            "hpsRaise",
            "hpsBaseText",
            "lid",
            "rubyNodeId",
        ],
    )?;
    let action = opt_str(map, "action")?.unwrap_or("insert");
    let story = session.selection().story().clone();
    let ordered = session.ordered_selection();
    if ordered.start.paragraph_id != ordered.end.paragraph_id {
        return Err(CommandError::BadRequest(
            "ruby operations require a single-paragraph selection".to_owned(),
        ));
    }
    let pid = ordered.start.paragraph_id;
    let start = session.projected_to_final_caret(&story, pid, u32_to_usize(ordered.start.utf16_offset));
    let end = session.projected_to_final_caret(&story, pid, u32_to_usize(ordered.end.utf16_offset));
    let part = story_part(session.package(), &story)
        .ok_or_else(|| CommandError::BadRequest("active story missing".to_owned()))?;
    let para = find_element_in_part(part, pid)
        .ok_or_else(|| CommandError::BadRequest("target paragraph missing".to_owned()))?;

    let op = match action {
        "insert" => {
            let default_base = (start < end).then(|| {
                let text = project_final_paragraph_text(para);
                utf16_slice(&text, start, end)
            });
            let spec = parse_ruby_spec_from_map(map, default_base)?;
            TreeDocOp::InsertRuby {
                paragraph_id: pid,
                start,
                end,
                spec,
            }
        }
        "update" => {
            let ruby_node_id = resolve_ruby_target_node_id(map, para, start)?;
            let spec = parse_ruby_spec_from_map(map, None)?;
            TreeDocOp::UpdateRuby {
                paragraph_id: pid,
                ruby_node_id,
                spec,
            }
        }
        "remove" => {
            let ruby_node_id = resolve_ruby_target_node_id(map, para, start)?;
            TreeDocOp::RemoveRuby {
                paragraph_id: pid,
                ruby_node_id,
            }
        }
        _ => {
            return Err(CommandError::BadRequest(format!(
                "invalid ruby action `{action}`"
            )));
        }
    };
    session.transact_story(story, vec![op], TransactionOptions::interactive())?;
    session.set_pending_run_props(None);
    Ok((true, json!({ "action": action })))
}

fn exec_text_subscript(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let desired = opt_bool(map, "value")?
        .unwrap_or_else(|| !is_run_target_active(session, RunPropTarget::Subscript));
    apply_vert_align(session, desired, "subscript")
}

fn exec_text_superscript(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let desired = opt_bool(map, "value")?
        .unwrap_or_else(|| !is_run_target_active(session, RunPropTarget::Superscript));
    apply_vert_align(session, desired, "superscript")
}

fn apply_vert_align(
    session: &mut EditorSession,
    desired: bool,
    mode: &str,
) -> Result<(bool, Value), CommandError> {
    apply_run_transform(session, |props, inherited| {
        remove_props(props, &["vertAlign"]);
        if desired {
            props.push(OoxmlProperty::val("vertAlign", mode));
        } else if inherited.vertical_align != VerticalAlign::Baseline {
            props.push(OoxmlProperty::val("vertAlign", "baseline"));
        }
    })?;
    Ok((true, json!({ "active": desired })))
}

fn exec_text_color(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let normalized = match opt_str(map, "color")? {
        None => None,
        Some(raw) => Some(validate_hex_or_auto(raw)?),
    };
    apply_run_transform(session, |props, _| {
        remove_props(props, &["color"]);
        if let Some(hex) = &normalized {
            props.push(OoxmlProperty::val("color", hex.as_str()));
        }
    })?;
    Ok((true, json!({ "color": normalized })))
}

fn exec_text_highlight(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let normalized = match opt_str(map, "color")? {
        None | Some("none") => None,
        Some(raw) => Some(validate_highlight_name(raw)?),
    };
    apply_run_transform(session, |props, _| {
        remove_props(props, &["highlight"]);
        if let Some(name) = normalized {
            props.push(OoxmlProperty::val("highlight", name));
        }
    })?;
    Ok((true, json!({ "color": normalized })))
}

fn exec_text_font_family(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let family = match opt_str(map, "family")?.or(opt_str(map, "font")?) {
        None => None,
        Some(f) => {
            let trimmed = f.trim();
            if trimmed.is_empty() || trimmed.len() > 256 || !is_xml_safe(trimmed) {
                return Err(CommandError::BadRequest(
                    "invalid font family name".to_owned(),
                ));
            }
            Some(trimmed.to_owned())
        }
    };
    apply_run_transform(session, |props, _| {
        remove_props(props, &["rFonts"]);
        if let Some(fam) = &family {
            props.push(OoxmlProperty::with_attrs(
                "rFonts",
                [
                    ("ascii", fam.as_str()),
                    ("hAnsi", fam.as_str()),
                    ("cs", fam.as_str()),
                    ("eastAsia", fam.as_str()),
                ],
            ));
        }
    })?;
    Ok((true, json!({ "family": family })))
}

fn exec_text_font_size(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let raw_pt = opt_f64(map, "sizePt")?.or(opt_f64(map, "size")?);
    let half_points: Option<u32> = match raw_pt {
        None => None,
        Some(pt) => {
            if !pt.is_finite() || !(1.0..=1638.0).contains(&pt) {
                return Err(CommandError::BadRequest(
                    "font size must be within 1.0..=1638.0 pt".to_owned(),
                ));
            }
            Some((pt * 2.0).round() as u32)
        }
    };
    apply_run_transform(session, |props, _| {
        remove_props(props, &["sz", "szCs"]);
        if let Some(hp) = half_points {
            let val = hp.to_string();
            props.push(OoxmlProperty::val("sz", val.as_str()));
            props.push(OoxmlProperty::val("szCs", val.as_str()));
        }
    })?;
    Ok((true, json!({ "halfPoints": half_points })))
}

fn exec_text_clear_formatting(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let _ = obj_or_empty(params)?;
    let story = session.selection().story().clone();
    let is_collapsed = session.selection().is_collapsed();
    let ordered = session.ordered_selection();
    session.set_pending_run_props(None);
    session.set_pending_run_opentype(None);
    session.set_pending_run_variations(None);
    if is_collapsed {
        let is_empty = story_part(session.package(), &story)
            .and_then(|part| find_element_in_part(part, ordered.start.paragraph_id))
            .is_some_and(|p| project_final_paragraph_text(p).is_empty());
        if is_empty {
            session.transact_story(
                story,
                [
                    TreeDocOp::SetParagraphMarkProperties {
                        paragraph_id: ordered.start.paragraph_id,
                        properties: Vec::new(),
                    },
                    TreeDocOp::ClearParagraphMarkTypography {
                        paragraph_id: ordered.start.paragraph_id,
                    },
                ],
                TransactionOptions::interactive(),
            )?;
        }
        return Ok((true, json!({})));
    }
    let ranges = selected_run_ranges(session, &story, &ordered)?;
    let mut ops = Vec::with_capacity(ranges.len() * 2);
    for (paragraph_id, start, end) in ranges {
        if start >= end {
            continue;
        }
        ops.push(TreeDocOp::SetRunProperties {
            paragraph_id,
            start,
            end,
            properties: Vec::new(),
        });
        ops.push(TreeDocOp::SetRunTypography {
            paragraph_id,
            start,
            end,
            opentype: Some(OpenTypeFeatureSettings::default()),
            variations: Some(Vec::new()),
            char_scale_pct: Some(None),
            kerning_min_half_pt: Some(None),
        });
    }
    if ops.is_empty() {
        return Ok((false, json!({})));
    }
    session.transact_story(story, ops, TransactionOptions::interactive())?;
    Ok((true, json!({})))
}

fn parse_wml_alignment(raw: &str) -> Result<&'static str, CommandError> {
    match raw {
        "left" | "start" => Ok("left"),
        "center" => Ok("center"),
        "right" | "end" => Ok("right"),
        "both" | "justify" => Ok("both"),
        "distribute" => Ok("distribute"),
        other => Err(CommandError::BadRequest(format!(
            "unsupported paragraph alignment `{other}`"
        ))),
    }
}

fn exec_paragraph_align(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let raw = opt_str(map, "align")?.unwrap_or("left");
    let wml_jc = parse_wml_alignment(raw)?;
    apply_paragraph_transform(session, |props| {
        remove_props(props, &["jc"]);
        props.push(OoxmlProperty::val("jc", wml_jc));
    })?;
    Ok((true, json!({ "align": wml_jc })))
}

fn exec_paragraph_line_spacing(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let rule = opt_str(map, "lineRule")?;
    let line = opt_f64(map, "line")?;
    let multiple = opt_f64(map, "multiple")?;
    let before_twips = parse_opt_twips(map, "beforeTwips", "beforePt")?;
    let after_twips = parse_opt_twips(map, "afterTwips", "afterPt")?;

    let (line_val, line_rule): (Option<i64>, Option<&'static str>) = match (multiple, line, rule) {
        (Some(mult), _, _) => {
            if !mult.is_finite() || mult <= 0.0 || mult > 100.0 {
                return Err(CommandError::BadRequest("invalid line multiple".to_owned()));
            }
            (Some((mult * 240.0).round() as i64), Some("auto"))
        }
        (None, Some(raw_line), r) => {
            if !raw_line.is_finite() || raw_line <= 0.0 || raw_line > MAX_TWIPS_SIGNED as f64 {
                return Err(CommandError::BadRequest("invalid line spacing".to_owned()));
            }
            let r_str = match r.unwrap_or("auto") {
                "auto" => "auto",
                "exact" => "exact",
                "atLeast" => "atLeast",
                other => {
                    return Err(CommandError::BadRequest(format!(
                        "invalid lineRule `{other}`"
                    )));
                }
            };
            (Some(raw_line.round() as i64), Some(r_str))
        }
        _ => (None, None),
    };

    apply_paragraph_transform(session, |props| {
        let mut attrs: BTreeMap<String, String> = props
            .iter()
            .find(|p| p.local_name == "spacing")
            .map(|p| p.attributes.clone())
            .unwrap_or_default();
        if let Some(l) = line_val {
            attrs.insert("line".to_owned(), l.to_string());
        }
        if let Some(r) = line_rule {
            attrs.insert("lineRule".to_owned(), r.to_owned());
        }
        if let Some(b) = before_twips {
            attrs.insert("before".to_owned(), b.max(0).to_string());
        }
        if let Some(a) = after_twips {
            attrs.insert("after".to_owned(), a.max(0).to_string());
        }
        remove_props(props, &["spacing"]);
        if !attrs.is_empty() {
            props.push(OoxmlProperty {
                local_name: "spacing".to_owned(),
                attributes: attrs,
            });
        }
    })?;
    Ok((true, json!({})))
}

fn exec_paragraph_indent(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let left_twips = parse_opt_signed_twips(map, "leftTwips", "leftPt")?;
    let right_twips = parse_opt_signed_twips(map, "rightTwips", "rightPt")?;
    let first_line_twips = parse_opt_signed_twips(map, "firstLineTwips", "firstLinePt")?;
    let hanging_twips = parse_opt_signed_twips(map, "hangingTwips", "hangingPt")?;
    let delta_twips = parse_opt_signed_twips(map, "deltaTwips", "deltaPt")?;

    apply_paragraph_transform(session, |props| {
        let mut attrs: BTreeMap<String, String> = props
            .iter()
            .find(|p| p.local_name == "ind")
            .map(|p| p.attributes.clone())
            .unwrap_or_default();
        if let Some(delta) = delta_twips {
            let cur: i32 = attrs.get("left").and_then(|s| s.parse().ok()).unwrap_or(0);
            let next = (cur + delta).clamp(0, MAX_TWIPS_SIGNED);
            attrs.insert("left".to_owned(), next.to_string());
        }
        if let Some(l) = left_twips {
            attrs.insert("left".to_owned(), l.to_string());
        }
        if let Some(r) = right_twips {
            attrs.insert("right".to_owned(), r.to_string());
        }
        if let Some(f) = first_line_twips {
            attrs.remove("hanging");
            attrs.insert("firstLine".to_owned(), f.max(0).to_string());
        }
        if let Some(h) = hanging_twips {
            attrs.remove("firstLine");
            attrs.insert("hanging".to_owned(), h.max(0).to_string());
        }
        remove_props(props, &["ind"]);
        if !attrs.is_empty() {
            props.push(OoxmlProperty {
                local_name: "ind".to_owned(),
                attributes: attrs,
            });
        }
    })?;
    Ok((true, json!({})))
}

fn exec_paragraph_borders(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let edges = parse_paragraph_border_edges(map)?;
    let story = session.selection().story().clone();
    let ordered = session.ordered_selection();
    let para_ids = selected_paragraphs(session, &story, &ordered)?;
    let ops: Vec<TreeDocOp> = para_ids
        .into_iter()
        .map(|paragraph_id| TreeDocOp::SetParagraphBorders {
            paragraph_id,
            edges: edges.clone(),
        })
        .collect();
    session.transact_story(story, ops, TransactionOptions::interactive())?;
    Ok((true, json!({})))
}

fn parse_drop_cap_params(map: &Map<String, Value>) -> Result<DropCapSpec, CommandError> {
    reject_unknown_keys(
        map,
        &["mode", "lines", "distancePt", "charCount", "fontFamily"],
    )?;
    let mode = match req_str(map, "mode")? {
        "none" => DropCapMode::None,
        "dropped" => DropCapMode::Dropped,
        "inMargin" => DropCapMode::InMargin,
        other => {
            return Err(CommandError::BadRequest(format!(
                "invalid dropCap mode `{other}` (expected none|dropped|inMargin)"
            )));
        }
    };
    let lines = match opt_i32(map, "lines")? {
        Some(v) => {
            if !(i32::from(DropCapSpec::MIN_LINES)..=i32::from(DropCapSpec::MAX_LINES)).contains(&v)
            {
                return Err(CommandError::BadRequest(format!(
                    "dropCap `lines` out of range (expected 1..=10, got {v})"
                )));
            }
            v as u8
        }
        None => DropCapSpec::DEFAULT_LINES,
    };
    let distance_twips = match opt_f64(map, "distancePt")? {
        Some(pt) => {
            if !pt.is_finite() || !(0.0..=72.0).contains(&pt) {
                return Err(CommandError::BadRequest(format!(
                    "dropCap `distancePt` out of range (expected 0..=72, got {pt})"
                )));
            }
            (pt * 20.0)
                .round()
                .clamp(0.0, f64::from(DropCapSpec::MAX_DISTANCE_TWIPS)) as i32
        }
        None => 0,
    };
    let char_count = match opt_i32(map, "charCount")? {
        Some(v) => {
            if !(i32::from(DropCapSpec::MIN_CHARS)..=i32::from(DropCapSpec::MAX_CHARS)).contains(&v)
            {
                return Err(CommandError::BadRequest(format!(
                    "dropCap `charCount` out of range (expected 1..=10, got {v})"
                )));
            }
            v as u8
        }
        None => DropCapSpec::MIN_CHARS,
    };
    let font_family = match map.get("fontFamily") {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) => {
            let trimmed = s.trim();
            if trimmed.is_empty() {
                return Err(CommandError::BadRequest(
                    "dropCap `fontFamily` must not be empty".to_owned(),
                ));
            }
            Some(trimmed.to_owned())
        }
        Some(_) => {
            return Err(CommandError::BadRequest(
                "dropCap `fontFamily` must be a string or null".to_owned(),
            ));
        }
    };
    let spec = DropCapSpec {
        mode,
        lines,
        distance_twips,
        char_count,
        font_family,
    };
    spec.validate()
        .map_err(|e| CommandError::BadRequest(e.to_string()))?;
    Ok(spec)
}

fn clamp_drop_cap_caret_after_tx(
    session: &mut EditorSession,
    story: &StoryScope,
    target_id: NodeId,
    next_para_before: Option<NodeId>,
    prev_offset: u32,
) -> Result<(), CommandError> {
    let Some((part_id, part)) = story_part_and_id(session.package(), story) else {
        return Ok(());
    };
    let surviving_id = if find_element_in_part(part, target_id).is_some() {
        target_id
    } else if let Some(next_id) =
        next_para_before.filter(|id| find_element_in_part(part, *id).is_some())
    {
        next_id
    } else {
        return Ok(());
    };
    let Some(el) = find_element_in_part(part, surviving_id) else {
        return Ok(());
    };
    let max_u16 = project_final_paragraph_text(el).encode_utf16().count() as u32;
    let clamped = if surviving_id == target_id {
        prev_offset.min(max_u16)
    } else {
        0
    };
    let pos = CaretPosition {
        part_id,
        paragraph_id: surviving_id,
        utf16_offset: clamped,
    };
    session.set_selection(DocumentSelection::collapsed(story.clone(), pos))
}

fn exec_paragraph_drop_cap(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let spec = parse_drop_cap_params(map)?;
    let story = session.selection().story().clone();
    let ordered = session.ordered_selection();
    let target_id = ordered.start.paragraph_id;
    let prev_offset = ordered.start.utf16_offset;
    let next_para_before = {
        let part = story_part(session.package(), &story)
            .ok_or_else(|| CommandError::BadRequest("story part unavailable".to_owned()))?;
        let paras = collect_story_paragraphs(part);
        paras
            .iter()
            .position(|pid| *pid == target_id)
            .and_then(|idx| paras.get(idx + 1).copied())
    };
    let mode_label = match spec.mode {
        DropCapMode::None => "none",
        DropCapMode::Dropped => "dropped",
        DropCapMode::InMargin => "inMargin",
    };
    let distance_pt = f64::from(spec.distance_twips) / 20.0;
    let result_json = json!({
        "mode": mode_label,
        "lines": spec.lines,
        "distancePt": distance_pt,
        "charCount": spec.char_count,
        "fontFamily": spec.font_family,
    });
    session.transact_story(
        story.clone(),
        [TreeDocOp::SetDropCap {
            paragraph_id: target_id,
            spec,
        }],
        TransactionOptions::interactive(),
    )?;
    clamp_drop_cap_caret_after_tx(session, &story, target_id, next_para_before, prev_offset)?;
    Ok((true, result_json))
}

fn exec_paragraph_shading(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let fill = match opt_str(map, "fill")? {
        None | Some("clear") | Some("auto") => None,
        Some(raw) => Some(validate_hex_rgb(raw)?),
    };
    let color = opt_str(map, "color")?.unwrap_or("auto").to_owned();
    let val = opt_str(map, "val")?.unwrap_or("clear").to_owned();
    apply_paragraph_transform(session, |props| {
        remove_props(props, &["shd"]);
        if let Some(fill_hex) = &fill {
            props.push(OoxmlProperty::with_attrs(
                "shd",
                [
                    ("val", val.as_str()),
                    ("color", color.as_str()),
                    ("fill", fill_hex.as_str()),
                ],
            ));
        }
    })?;
    Ok((true, json!({ "fill": fill })))
}

fn exec_paragraph_list_toggle(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let kind = match opt_str(map, "kind")? {
        None | Some("bullet") => ListKind::Bullet,
        Some("ordered") | Some("number") | Some("numbered") => ListKind::Ordered,
        Some(other) => {
            return Err(CommandError::BadRequest(format!(
                "unsupported list kind `{other}`"
            )));
        }
    };
    let story = session.selection().story().clone();
    let ordered = session.ordered_selection();
    let para_ids = selected_paragraphs(session, &story, &ordered)?;
    let all_in_list = {
        let part = story_part(session.package(), &story)
            .ok_or_else(|| CommandError::BadRequest("active story missing".to_owned()))?;
        para_ids.iter().all(|pid| {
            find_element_in_part(part, *pid)
                .and_then(extract_paragraph_num_pr)
                .is_some()
        })
    };
    let ops: Vec<TreeDocOp> = if all_in_list {
        para_ids
            .into_iter()
            .map(|pid| TreeDocOp::SetListNumbering {
                paragraph_id: pid,
                num_id: None,
                level: None,
                list_kind: None,
            })
            .collect()
    } else {
        let num_id = choose_num_id_for_kind(session, kind);
        para_ids
            .into_iter()
            .map(|pid| TreeDocOp::SetListNumbering {
                paragraph_id: pid,
                num_id: Some(num_id.clone()),
                level: Some(0),
                list_kind: Some(kind),
            })
            .collect()
    };
    session.transact_story(story, ops, TransactionOptions::interactive())?;
    Ok((true, json!({ "active": !all_in_list })))
}

fn exec_paragraph_list_level_up(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let _ = obj_or_empty(params)?;
    shift_list_level(session, -1)
}

fn exec_paragraph_list_level_down(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let _ = obj_or_empty(params)?;
    shift_list_level(session, 1)
}

fn shift_list_level(session: &mut EditorSession, delta: i8) -> Result<(bool, Value), CommandError> {
    let story = session.selection().story().clone();
    let ordered = session.ordered_selection();
    let para_ids = selected_paragraphs(session, &story, &ordered)?;
    let part = story_part(session.package(), &story)
        .ok_or_else(|| CommandError::BadRequest("active story missing".to_owned()))?;
    let mut ops = Vec::with_capacity(para_ids.len());
    for pid in para_ids {
        let Some(para) = find_element_in_part(part, pid) else {
            continue;
        };
        let Some((_, cur)) = extract_paragraph_num_pr(para) else {
            return Err(CommandError::Rejected(StoreRejection::InvalidOperation(
                localized_reason(session, "disabledReason.unavailable"),
            )));
        };
        let next = cur as i16 + i16::from(delta);
        if next < 0 {
            return Err(CommandError::Rejected(StoreRejection::InvalidOperation(
                localized_reason(session, "disabledReason.outermostLevel"),
            )));
        }
        if next > 8 {
            return Err(CommandError::Rejected(StoreRejection::InvalidOperation(
                localized_reason(session, "disabledReason.cannotIndentFurther"),
            )));
        }
        ops.push(TreeDocOp::SetListLevel {
            paragraph_id: pid,
            level: next as u8,
        });
    }
    if ops.is_empty() {
        return Ok((false, json!({})));
    }
    session.transact_story(story, ops, TransactionOptions::interactive())?;
    Ok((true, json!({})))
}

fn parse_level_spec_from_json(raw: &Value) -> Result<MultilevelListLevelSpec, CommandError> {
    let map = raw
        .as_object()
        .ok_or_else(|| CommandError::BadRequest("each level must be a JSON object".to_owned()))?;
    let ilvl_u32 = opt_u32(map, "ilvl")?.ok_or_else(|| {
        CommandError::BadRequest("level entry requires integer `ilvl`".to_owned())
    })?;
    let ilvl = u8::try_from(ilvl_u32)
        .ok()
        .filter(|&v| v <= 8)
        .ok_or_else(|| CommandError::BadRequest("`ilvl` must be 0..=8".to_owned()))?;
    let start = opt_u32(map, "start")?.unwrap_or(1);
    let num_fmt = opt_str(map, "numFmt")?.unwrap_or("decimal").to_owned();
    let custom_format = opt_str(map, "customFormat")?.map(str::to_owned);
    let lvl_text = match opt_str(map, "lvlText")? {
        Some(t) => t.to_owned(),
        None => format!("%{}.", ilvl + 1),
    };
    let lvl_jc = opt_str(map, "lvlJc")?.unwrap_or("left").to_owned();
    let suff = opt_str(map, "suff")?.unwrap_or("tab").to_owned();
    let is_lgl = opt_bool(map, "isLgl")?.unwrap_or(false);
    let lvl_restart =
        match opt_u32(map, "lvlRestart")? {
            Some(v) => Some(u8::try_from(v).ok().filter(|&r| r <= 9).ok_or_else(|| {
                CommandError::BadRequest("`lvlRestart` must be 0..=9".to_owned())
            })?),
            None => None,
        };
    let linked_style_id = opt_str(map, "linkedStyleId")?.map(str::to_owned);
    let indent_left_twips =
        opt_i32(map, "indentLeftTwips")?.unwrap_or_else(|| 360 * (i32::from(ilvl) + 1));
    let hanging_twips = opt_i32(map, "hangingTwips")?.unwrap_or(360);
    Ok(MultilevelListLevelSpec {
        ilvl,
        start,
        num_fmt,
        custom_format,
        lvl_text,
        lvl_jc,
        suff,
        is_lgl,
        lvl_restart,
        linked_style_id,
        indent_left_twips,
        hanging_twips,
    })
}

fn parse_multilevel_spec_from_map(
    map: &Map<String, Value>,
    default_preset: &str,
) -> Result<MultilevelListSpec, CommandError> {
    let spec_obj = map.get("spec").and_then(Value::as_object).unwrap_or(map);
    let mut spec = if let Some(levels_val) = spec_obj.get("levels") {
        let arr = levels_val.as_array().ok_or_else(|| {
            CommandError::BadRequest("`levels` must be an array of level specs".to_owned())
        })?;
        let mut levels = Vec::with_capacity(arr.len());
        for item in arr {
            levels.push(parse_level_spec_from_json(item)?);
        }
        MultilevelListSpec {
            name: None,
            style_id: None,
            levels,
        }
    } else {
        let preset_id = opt_str(spec_obj, "preset")?.unwrap_or(default_preset);
        MultilevelListSpec::preset(preset_id).ok_or_else(|| {
            CommandError::BadRequest(format!("unsupported multilevel preset `{preset_id}`"))
        })?
    };
    if let Some(name) = opt_str(spec_obj, "name")? {
        spec.name = Some(name.to_owned());
    }
    if let Some(style_id) = opt_str(spec_obj, "styleId")? {
        spec.style_id = Some(style_id.to_owned());
    }
    Ok(spec)
}

fn exec_define_multilevel_common(
    session: &mut EditorSession,
    params: &Value,
    default_preset: &str,
    default_apply_if_unlinked: bool,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let spec = parse_multilevel_spec_from_map(map, default_preset)?;
    let initial_level_u32 = opt_u32(map, "initialLevel")?.unwrap_or(0);
    let initial_level = u8::try_from(initial_level_u32)
        .ok()
        .filter(|&v| v <= 8)
        .ok_or_else(|| CommandError::BadRequest("`initialLevel` must be 0..=8".to_owned()))?;
    let has_linked_styles = spec.levels.iter().any(|l| l.linked_style_id.is_some());
    let apply_to_sel = opt_bool(map, "applyToSelection")?
        .unwrap_or(default_apply_if_unlinked && !has_linked_styles);

    let apply_to_paragraphs = if apply_to_sel {
        let story = session.selection().story().clone();
        if !matches!(story, StoryScope::Body) {
            return Err(CommandError::Rejected(StoreRejection::InvalidOperation(
                localized_reason(session, "disabledReason.unavailable"),
            )));
        }
        let ordered = session.ordered_selection();
        selected_paragraphs(session, &story, &ordered)?
    } else {
        Vec::new()
    };

    let before_nums: BTreeSet<String> = list_numbering_definitions(session.package())
        .into_iter()
        .map(|d| d.num_id)
        .collect();

    session.apply_lifecycle_op(
        &LifecycleOp::DefineMultilevelList {
            spec: spec.clone(),
            apply_to_paragraphs,
            initial_level,
        },
        TransactionOptions::interactive(),
    )?;

    let created = list_numbering_definitions(session.package())
        .into_iter()
        .find(|d| !before_nums.contains(&d.num_id));
    Ok((
        true,
        json!({
            "numId": created.as_ref().map(|d| d.num_id.as_str()),
            "abstractNumId": created.as_ref().map(|d| d.abstract_num_id.as_str()),
            "styleId": spec.style_id,
        }),
    ))
}

fn exec_list_multilevel(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    exec_define_multilevel_common(session, params, "decimalOutline", true)
}

fn exec_list_chapter_numbering(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    exec_define_multilevel_common(session, params, "headingChapter", false)
}

fn exec_set_list_value_common(
    session: &mut EditorSession,
    restart: bool,
    start_value: u32,
) -> Result<(bool, Value), CommandError> {
    if !matches!(session.selection().story(), StoryScope::Body) {
        return Err(CommandError::Rejected(StoreRejection::InvalidOperation(
            localized_reason(session, "disabledReason.unavailable"),
        )));
    }
    let paragraph_id = session.ordered_selection().start.paragraph_id;
    let change = session.apply_lifecycle_op(
        &LifecycleOp::SetListNumberingValue {
            paragraph_id,
            restart,
            start_value,
        },
        TransactionOptions::interactive(),
    )?;
    let changed = !change.dirty_nodes.is_empty() || !change.touched_parts.is_empty();
    Ok((
        changed,
        json!({
            "paragraphId": paragraph_id.0,
            "restart": restart,
            "startAt": start_value,
        }),
    ))
}

fn exec_list_restart_numbering(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let start_value = opt_u32(map, "startAt")?
        .or(opt_u32(map, "startValue")?)
        .unwrap_or(1);
    exec_set_list_value_common(session, true, start_value)
}

fn exec_list_continue_numbering(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let _ = obj_or_empty(params)?;
    exec_set_list_value_common(session, false, 0)
}

fn exec_list_set_numbering_value(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let restart = opt_bool(map, "restart")?.unwrap_or(true);
    let start_value = opt_u32(map, "startAt")?
        .or(opt_u32(map, "startValue")?)
        .unwrap_or(1);
    exec_set_list_value_common(session, restart, start_value)
}

fn exec_list_list_styles(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let _ = obj_or_empty(params)?;
    let defs = list_numbering_definitions(session.package());
    let list_styles: Vec<Value> = defs
        .iter()
        .filter(|d| d.style_id.is_some())
        .map(|d| {
            json!({
                "styleId": d.style_id,
                "name": d.name,
                "numId": d.num_id,
                "abstractNumId": d.abstract_num_id,
            })
        })
        .collect();
    let definitions: Vec<Value> = defs
        .iter()
        .map(|d| {
            json!({
                "numId": d.num_id,
                "abstractNumId": d.abstract_num_id,
                "name": d.name,
                "styleId": d.style_id,
                "multiLevelType": d.multi_level_type,
                "linkedStyles": d.linked_styles.iter().map(|(ilvl, sid)| json!({ "ilvl": ilvl, "styleId": sid })).collect::<Vec<_>>(),
                "levels": d.levels,
            })
        })
        .collect();
    Ok((
        false,
        json!({
            "listStyles": list_styles,
            "definitions": definitions,
        }),
    ))
}

fn exec_paragraph_contextual_spacing(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let story = session.selection().story().clone();
    let ordered = session.ordered_selection();
    let cascade = build_cascade(session);
    let cur = story_part(session.package(), &story)
        .and_then(|part| find_element_in_part(part, ordered.start.paragraph_id))
        .is_some_and(|para| resolve_para_with_cascade(&cascade, para).contextual_spacing());
    let desired = opt_bool(map, "value")?.unwrap_or(!cur);
    apply_paragraph_transform(session, |props| {
        remove_props(props, &["contextualSpacing"]);
        if desired {
            props.push(OoxmlProperty::flag("contextualSpacing"));
        } else {
            props.push(OoxmlProperty::val("contextualSpacing", "0"));
        }
    })?;
    Ok((true, json!({ "active": desired })))
}

fn exec_paragraph_pagination(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let widow_control = opt_bool(map, "widowControl")?;
    let keep_next = opt_bool(map, "keepNext")?;
    let keep_lines = opt_bool(map, "keepLines")?;
    let page_break_before = opt_bool(map, "pageBreakBefore")?;
    if [widow_control, keep_next, keep_lines, page_break_before]
        .iter()
        .all(Option::is_none)
    {
        return Err(CommandError::BadRequest(
            "paragraph.pagination requires at least one pagination flag".to_owned(),
        ));
    }
    let flags = [
        ("widowControl", widow_control),
        ("keepNext", keep_next),
        ("keepLines", keep_lines),
        ("pageBreakBefore", page_break_before),
    ];
    apply_paragraph_transform(session, |props| {
        for (name, val_opt) in flags {
            if let Some(enabled) = val_opt {
                remove_props(props, &[name]);
                if enabled {
                    props.push(OoxmlProperty::flag(name));
                } else {
                    props.push(OoxmlProperty::val(name, "0"));
                }
            }
        }
    })?;
    Ok((
        true,
        json!({
            "widowControl": widow_control,
            "keepNext": keep_next,
            "keepLines": keep_lines,
            "pageBreakBefore": page_break_before,
        }),
    ))
}

const MAX_TAB_STOPS_PER_PARAGRAPH: usize = 128;

fn exec_paragraph_tabs(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let stops = parse_tab_stops(map)?;
    let in_force = parse_i32_array(map, "inForcePositionsTwips")?;
    let story = session.selection().story().clone();
    let ordered = session.ordered_selection();
    let para_ids = selected_paragraphs(session, &story, &ordered)?;
    let ops: Vec<TreeDocOp> = para_ids
        .into_iter()
        .map(|pid| TreeDocOp::SetParagraphTabStops {
            paragraph_id: pid,
            stops: stops.clone(),
            in_force_positions_twips: in_force.clone(),
        })
        .collect();
    let changed = !ops.is_empty();
    if changed {
        session.transact_story(story, ops, TransactionOptions::interactive())?;
    }
    Ok((changed, json!({ "stopCount": stops.len() })))
}

fn parse_tab_stops(
    map: &serde_json::Map<String, Value>,
) -> Result<Vec<TabStopWrite>, CommandError> {
    let Some(raw) = map.get("stops") else {
        return Ok(Vec::new());
    };
    if raw.is_null() {
        return Ok(Vec::new());
    }
    let arr = raw
        .as_array()
        .ok_or_else(|| CommandError::BadRequest("`stops` must be an array".to_owned()))?;
    parse_tab_stops_array(arr)
}

pub(super) fn parse_tab_stops_array(arr: &[Value]) -> Result<Vec<TabStopWrite>, CommandError> {
    if arr.len() > MAX_TAB_STOPS_PER_PARAGRAPH {
        return Err(CommandError::BadRequest(format!(
            "too many tab stops (max {MAX_TAB_STOPS_PER_PARAGRAPH})"
        )));
    }
    arr.iter().map(parse_single_tab_stop).collect()
}

fn parse_single_tab_stop(value: &Value) -> Result<TabStopWrite, CommandError> {
    let obj = value
        .as_object()
        .ok_or_else(|| CommandError::BadRequest("tab stop entry must be an object".to_owned()))?;
    let position_twips = obj
        .get("positionTwips")
        .and_then(Value::as_i64)
        .and_then(|n| i32::try_from(n).ok())
        .ok_or_else(|| {
            CommandError::BadRequest("`positionTwips` must be a 32-bit integer".to_owned())
        })?;
    let alignment = match opt_str(obj, "alignment")?.unwrap_or("left") {
        "left" => TabAlignment::Left,
        "center" => TabAlignment::Center,
        "right" => TabAlignment::Right,
        "decimal" => TabAlignment::Decimal,
        "bar" => TabAlignment::Bar,
        "clear" => TabAlignment::Clear,
        "num" => TabAlignment::Num,
        other => {
            return Err(CommandError::BadRequest(format!(
                "unsupported tab alignment `{other}`"
            )));
        }
    };
    let leader = match opt_str(obj, "leader")?.unwrap_or("none") {
        "none" => TabLeader::None,
        "dot" => TabLeader::Dot,
        "hyphen" => TabLeader::Hyphen,
        "underscore" => TabLeader::Underscore,
        "heavy" => TabLeader::Heavy,
        "middleDot" => TabLeader::MiddleDot,
        other => {
            return Err(CommandError::BadRequest(format!(
                "unsupported tab leader `{other}`"
            )));
        }
    };
    Ok(TabStopWrite {
        position_twips,
        alignment,
        leader,
    })
}

fn parse_i32_array(
    map: &serde_json::Map<String, Value>,
    field: &str,
) -> Result<Vec<i32>, CommandError> {
    let Some(raw) = map.get(field) else {
        return Ok(Vec::new());
    };
    if raw.is_null() {
        return Ok(Vec::new());
    }
    let arr = raw
        .as_array()
        .ok_or_else(|| CommandError::BadRequest(format!("`{field}` must be an array")))?;
    if arr.len() > MAX_TAB_STOPS_PER_PARAGRAPH {
        return Err(CommandError::BadRequest(format!(
            "too many `{field}` entries (max {MAX_TAB_STOPS_PER_PARAGRAPH})"
        )));
    }
    arr.iter()
        .map(|entry| {
            entry
                .as_i64()
                .and_then(|n| i32::try_from(n).ok())
                .ok_or_else(|| {
                    CommandError::BadRequest(format!("`{field}` elements must be 32-bit integers"))
                })
        })
        .collect()
}

fn exec_section_page_size(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let (preset_w, preset_h) = match opt_str(map, "preset")? {
        None => (None, None),
        Some(id) => {
            let spec = rocx_store::paper_format_by_id(id).ok_or_else(|| {
                CommandError::BadRequest(format!("unsupported pageSize preset `{id}`"))
            })?;
            (
                Some(spec.width_twips as i32),
                Some(spec.height_twips as i32),
            )
        }
    };
    let width = parse_opt_page_twips(map, "widthTwips", "widthPt")?.or(preset_w);
    let height = parse_opt_page_twips(map, "heightTwips", "heightPt")?.or(preset_h);
    if width.is_none() && height.is_none() {
        return Err(CommandError::BadRequest(
            "section.pageSize requires preset or width/height".to_owned(),
        ));
    }
    let anchor = body_anchor_paragraph(session);
    session.transact_story(
        StoryScope::Body,
        [TreeDocOp::SetSectionProperties {
            page_width_twips: width,
            page_height_twips: height,
            orientation: None,
            margin_top_twips: None,
            margin_right_twips: None,
            margin_bottom_twips: None,
            margin_left_twips: None,
            anchor_paragraph_id: anchor,
        }],
        TransactionOptions::interactive(),
    )?;
    Ok((true, json!({})))
}

fn parse_orientation_opt(raw: Option<&str>) -> Result<Option<PageOrientation>, CommandError> {
    match raw {
        None => Ok(None),
        Some("portrait") => Ok(Some(PageOrientation::Portrait)),
        Some("landscape") => Ok(Some(PageOrientation::Landscape)),
        Some(other) => Err(CommandError::BadRequest(format!(
            "unsupported orientation `{other}`"
        ))),
    }
}

fn exec_section_orientation(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let orient = parse_orientation_opt(Some(super::req_str(map, "orientation")?))?
        .ok_or_else(|| CommandError::BadRequest("missing orientation".to_owned()))?;
    let (cur_w, cur_h) = current_body_page_dims(session);
    let (next_w, next_h) = match orient {
        PageOrientation::Portrait => (cur_w.min(cur_h), cur_w.max(cur_h)),
        PageOrientation::Landscape => (cur_w.max(cur_h), cur_w.min(cur_h)),
    };
    let anchor = body_anchor_paragraph(session);
    session.transact_story(
        StoryScope::Body,
        [TreeDocOp::SetSectionProperties {
            page_width_twips: Some(next_w),
            page_height_twips: Some(next_h),
            orientation: Some(orient),
            margin_top_twips: None,
            margin_right_twips: None,
            margin_bottom_twips: None,
            margin_left_twips: None,
            anchor_paragraph_id: anchor,
        }],
        TransactionOptions::interactive(),
    )?;
    Ok((true, json!({ "widthTwips": next_w, "heightTwips": next_h })))
}

fn exec_section_margins(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let top = parse_opt_twips(map, "topTwips", "topPt")?;
    let right = parse_opt_twips(map, "rightTwips", "rightPt")?;
    let bottom = parse_opt_twips(map, "bottomTwips", "bottomPt")?;
    let left = parse_opt_twips(map, "leftTwips", "leftPt")?;
    if [top, right, bottom, left].iter().all(Option::is_none) {
        return Err(CommandError::BadRequest(
            "section.margins requires at least one margin parameter".to_owned(),
        ));
    }
    let anchor = body_anchor_paragraph(session);
    session.transact_story(
        StoryScope::Body,
        [TreeDocOp::SetSectionProperties {
            page_width_twips: None,
            page_height_twips: None,
            orientation: None,
            margin_top_twips: top,
            margin_right_twips: right,
            margin_bottom_twips: bottom,
            margin_left_twips: left,
            anchor_paragraph_id: anchor,
        }],
        TransactionOptions::interactive(),
    )?;
    Ok((true, json!({})))
}

fn exec_section_page_break(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let _ = obj_or_empty(params)?;
    insert_section_break(session, SectionBreakType::NextPage)
}

fn exec_section_continuous_break(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let _ = obj_or_empty(params)?;
    insert_section_break(session, SectionBreakType::Continuous)
}

fn exec_section_even_page_break(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let _ = obj_or_empty(params)?;
    insert_section_break(session, SectionBreakType::EvenPage)
}

fn exec_section_odd_page_break(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let _ = obj_or_empty(params)?;
    insert_section_break(session, SectionBreakType::OddPage)
}

fn section_command_anchor(
    session: &EditorSession,
    map: &serde_json::Map<String, Value>,
) -> Result<Option<NodeId>, CommandError> {
    let whole_doc = opt_bool(map, "wholeDocument")?.unwrap_or(false);
    Ok(if whole_doc {
        None
    } else {
        body_anchor_paragraph(session)
    })
}

fn parse_vertical_align(raw: Option<&str>) -> Result<Option<SectionVerticalAlign>, CommandError> {
    match raw {
        None => Ok(None),
        Some("top") => Ok(Some(SectionVerticalAlign::Top)),
        Some("center") => Ok(Some(SectionVerticalAlign::Center)),
        Some("both" | "justified") => Ok(Some(SectionVerticalAlign::Both)),
        Some("bottom") => Ok(Some(SectionVerticalAlign::Bottom)),
        Some(other) => Err(CommandError::BadRequest(format!(
            "unsupported verticalAlign `{other}`"
        ))),
    }
}

struct PageSetupExtendedArgs {
    setup: SectionPageSetupSpec,
    mirror_margins: Option<bool>,
    has_sect_prop: bool,
}

fn parse_opt_columns_spec(
    map: &serde_json::Map<String, Value>,
) -> Result<Option<SectionColumnsSpec>, CommandError> {
    match map.get("columns") {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Object(col_map)) => Ok(Some(parse_columns_spec(col_map)?)),
        Some(_) => Err(CommandError::BadRequest(
            "`columns` must be an object".to_owned(),
        )),
    }
}

fn parse_page_setup_extended_args(
    session: &EditorSession,
    map: &serde_json::Map<String, Value>,
) -> Result<PageSetupExtendedArgs, CommandError> {
    let page_width_twips = parse_opt_page_twips(map, "pageWidthTwips", "pageWidthPt")?;
    let page_height_twips = parse_opt_page_twips(map, "pageHeightTwips", "pageHeightPt")?;
    let orientation = parse_orientation_opt(opt_str(map, "orientation")?)?;
    let margin_top_twips = parse_opt_twips(map, "marginTopTwips", "marginTopPt")?;
    let margin_right_twips = parse_opt_twips(map, "marginRightTwips", "marginRightPt")?;
    let margin_bottom_twips = parse_opt_twips(map, "marginBottomTwips", "marginBottomPt")?;
    let margin_left_twips = parse_opt_twips(map, "marginLeftTwips", "marginLeftPt")?;
    let gutter_twips = parse_opt_twips(map, "gutterTwips", "gutterPt")?;
    let rtl_gutter = opt_bool(map, "rtlGutter")?;
    let mirror_margins = opt_bool(map, "mirrorMargins")?;
    let vertical_align = parse_vertical_align(opt_str(map, "verticalAlign")?)?;
    let columns = parse_opt_columns_spec(map)?;
    let has_sect_prop = [
        page_width_twips.is_some(),
        page_height_twips.is_some(),
        orientation.is_some(),
        margin_top_twips.is_some(),
        margin_right_twips.is_some(),
        margin_bottom_twips.is_some(),
        margin_left_twips.is_some(),
        gutter_twips.is_some(),
        rtl_gutter.is_some(),
        vertical_align.is_some(),
        columns.is_some(),
    ]
    .into_iter()
    .any(|present| present);
    if !has_sect_prop && mirror_margins.is_none() {
        return Err(CommandError::BadRequest(
            "section.pageSetupExtended requires at least one parameter".to_owned(),
        ));
    }
    let anchor_paragraph_id = section_command_anchor(session, map)?;
    Ok(PageSetupExtendedArgs {
        setup: SectionPageSetupSpec {
            page_width_twips,
            page_height_twips,
            orientation,
            margin_top_twips,
            margin_right_twips,
            margin_bottom_twips,
            margin_left_twips,
            header_distance_twips: None,
            footer_distance_twips: None,
            gutter_twips,
            rtl_gutter,
            vertical_align,
            columns,
            page_borders: None,
            anchor_paragraph_id,
            section_index: None,
        },
        mirror_margins,
        has_sect_prop,
    })
}

fn exec_section_page_setup_extended(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let args = parse_page_setup_extended_args(session, map)?;
    let sect_op = TreeDocOp::SetSectionPageSetup(Box::new(args.setup));

    if args.has_sect_prop
        && let Some(mm) = args.mirror_margins
    {
        let sel_mark = Some(session.final_selection_mark());
        session.with_atomic_package_undo(StoryScope::Body, sel_mark, |store| {
            store.transact_story(
                StoryScope::Body,
                [sect_op],
                TransactionOptions::interactive(),
            )?;
            store.apply_lifecycle_op(
                &LifecycleOp::SetMirrorMargins(mm),
                TransactionOptions::interactive(),
            )?;
            Ok(((), sel_mark))
        })?;
    } else if args.has_sect_prop {
        session.transact_story(
            StoryScope::Body,
            [sect_op],
            TransactionOptions::interactive(),
        )?;
    } else if let Some(mm) = args.mirror_margins {
        session.apply_lifecycle_op(
            &LifecycleOp::SetMirrorMargins(mm),
            TransactionOptions::interactive(),
        )?;
    }
    Ok((true, json!({})))
}

fn parse_custom_column_entries(
    map: &serde_json::Map<String, Value>,
    equal_width: bool,
    count: usize,
) -> Result<Vec<SectionColumnEntry>, CommandError> {
    let Some(raw_cols) = map.get("cols") else {
        if !equal_width {
            return Err(CommandError::BadRequest(
                "custom unequal columns require a `cols` array".to_owned(),
            ));
        }
        return Ok(Vec::new());
    };
    let arr = raw_cols
        .as_array()
        .ok_or_else(|| CommandError::BadRequest("`cols` must be an array".to_owned()))?;
    if !equal_width && arr.len() != count {
        return Err(CommandError::BadRequest(format!(
            "`cols` length {} must match column count {count}",
            arr.len()
        )));
    }
    let mut entries = Vec::with_capacity(arr.len());
    for item in arr {
        let obj = item
            .as_object()
            .ok_or_else(|| CommandError::BadRequest("column entry must be an object".to_owned()))?;
        let width_twips = parse_opt_page_twips(obj, "widthTwips", "widthPt")?.ok_or_else(|| {
            CommandError::BadRequest("column entry requires `widthTwips` or `widthPt`".to_owned())
        })?;
        let space_twips = parse_opt_twips(obj, "spaceTwips", "spacePt")?;
        entries.push(SectionColumnEntry {
            width_twips,
            space_twips,
        });
    }
    Ok(entries)
}

fn parse_columns_spec(
    map: &serde_json::Map<String, Value>,
) -> Result<SectionColumnsSpec, CommandError> {
    let count = req_usize(map, "count")?;
    if count == 0 || count > MAX_SECTION_COLUMNS {
        return Err(CommandError::BadRequest(format!(
            "column count `{count}` must be 1..={MAX_SECTION_COLUMNS}"
        )));
    }
    let space_twips = parse_opt_twips(map, "spaceTwips", "spacePt")?;
    let equal_width = opt_bool(map, "equalWidth")?.unwrap_or(true);
    let separator = opt_bool(map, "separator")?.unwrap_or(false);
    let custom_cols = parse_custom_column_entries(map, equal_width, count)?;
    Ok(SectionColumnsSpec {
        count,
        space_twips,
        equal_width,
        separator,
        custom_cols,
    })
}

fn exec_section_columns(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let cols = parse_columns_spec(map)?;
    let count = cols.count;
    let anchor = section_command_anchor(session, map)?;
    session.transact_story(
        StoryScope::Body,
        [TreeDocOp::SetSectionExtendedProperties {
            gutter_twips: None,
            rtl_gutter: None,
            vertical_align: None,
            columns: Some(cols),
            page_borders: None,
            anchor_paragraph_id: anchor,
        }],
        TransactionOptions::interactive(),
    )?;
    Ok((true, json!({ "count": count })))
}

fn parse_line_numbering_spec(
    map: &Map<String, Value>,
    restart: LineNumberRestart,
) -> Result<LineNumberingSpec, CommandError> {
    let start = opt_u32(map, "start")?.unwrap_or(1);
    let count_raw = opt_u32(map, "countBy")?.unwrap_or(1);
    let count_by = u16::try_from(count_raw).map_err(|_| {
        CommandError::BadRequest(format!("lineNumbers `countBy` out of range: {count_raw}"))
    })?;
    let distance_twips = opt_i32(map, "distanceTwips")?;
    let spec = LineNumberingSpec {
        count_by,
        start,
        distance_twips,
        restart,
    };
    spec.validate()
        .map_err(|e| CommandError::BadRequest(e.to_string()))?;
    Ok(spec)
}

fn exec_layout_line_numbers(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(
        map,
        &["mode", "start", "countBy", "distanceTwips", "wholeDocument"],
    )?;
    let mode = req_str(map, "mode")?;
    if mode == "options" {
        return Ok((false, json!({ "mode": "options" })));
    }
    let anchor = section_command_anchor(session, map)?;
    let spec = match mode {
        "none" => None,
        "continuous" => Some(parse_line_numbering_spec(
            map,
            LineNumberRestart::Continuous,
        )?),
        "restartPage" => Some(parse_line_numbering_spec(map, LineNumberRestart::NewPage)?),
        "restartSection" => Some(parse_line_numbering_spec(
            map,
            LineNumberRestart::NewSection,
        )?),
        other => {
            return Err(CommandError::BadRequest(format!(
                "invalid lineNumbers mode `{other}` (expected none|continuous|restartPage|restartSection|options)"
            )));
        }
    };
    session.transact_story(
        StoryScope::Body,
        [TreeDocOp::SetSectionLineNumbering {
            anchor_paragraph_id: anchor,
            spec,
        }],
        TransactionOptions::interactive(),
    )?;
    Ok((true, json!({ "mode": mode })))
}

fn exec_paragraph_suppress_line_numbers(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &["suppress"])?;
    let story = session.selection().story().clone();
    let ordered = session.ordered_selection();
    let suppress = match opt_bool(map, "suppress")? {
        Some(v) => v,
        None => {
            let cascade = build_cascade(session);
            let current = story_part(session.package(), &story)
                .and_then(|part| find_element_in_part(part, ordered.start.paragraph_id))
                .is_some_and(|para| {
                    resolve_para_with_cascade(&cascade, para).suppress_line_numbers()
                });
            !current
        }
    };
    let changed = apply_paragraph_transform_with_line_numbers(session, Some(suppress), |_| {})?;
    Ok((changed, json!({ "suppress": suppress })))
}

fn exec_paragraph_suppress_auto_hyphens(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &["suppress"])?;
    let story = session.selection().story().clone();
    let ordered = session.ordered_selection();
    let suppress = match opt_bool(map, "suppress")? {
        Some(v) => v,
        None => {
            let cascade = build_cascade(session);
            let current = story_part(session.package(), &story)
                .and_then(|part| find_element_in_part(part, ordered.start.paragraph_id))
                .is_some_and(|para| {
                    resolve_para_with_cascade(&cascade, para).suppress_auto_hyphens()
                });
            !current
        }
    };
    let changed = apply_paragraph_transform_with_overrides(session, None, Some(suppress), |_| {})?;
    Ok((changed, json!({ "suppress": suppress })))
}

fn apply_boolean_ppr_flag(props: &mut Vec<OoxmlProperty>, name: &str, val_opt: Option<bool>) {
    if let Some(enabled) = val_opt {
        remove_props(props, &[name]);
        if enabled {
            props.push(OoxmlProperty::flag(name));
        } else {
            props.push(OoxmlProperty::val(name, "0"));
        }
    }
}

fn exec_paragraph_format(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(
        map,
        &[
            "align",
            "widowControl",
            "keepNext",
            "keepLines",
            "pageBreakBefore",
            "contextualSpacing",
            "suppressLineNumbers",
            "suppressAutoHyphens",
            "outlineLevel",
            "bidi",
        ],
    )?;
    let align = opt_str(map, "align")?
        .map(parse_wml_alignment)
        .transpose()?;
    let widow_control = opt_bool(map, "widowControl")?;
    let keep_next = opt_bool(map, "keepNext")?;
    let keep_lines = opt_bool(map, "keepLines")?;
    let page_break_before = opt_bool(map, "pageBreakBefore")?;
    let contextual_spacing = opt_bool(map, "contextualSpacing")?;
    let suppress_line_numbers = opt_bool(map, "suppressLineNumbers")?;
    let suppress_auto_hyphens = opt_bool(map, "suppressAutoHyphens")?;
    let bidi = opt_bool(map, "bidi")?;
    let outline_patch: Option<Option<u8>> = match map.get("outlineLevel") {
        None => None,
        Some(Value::Null) => Some(None),
        Some(val) => {
            let n = val.as_u64().ok_or_else(|| {
                CommandError::BadRequest("outlineLevel must be an integer 0..=9 or null".to_owned())
            })?;
            if n > 9 {
                return Err(CommandError::BadRequest(
                    "outlineLevel must be in 0..=9".to_owned(),
                ));
            }
            Some((n <= 8).then_some(n as u8))
        }
    };
    if align.is_none()
        && outline_patch.is_none()
        && [
            widow_control,
            keep_next,
            keep_lines,
            page_break_before,
            contextual_spacing,
            suppress_line_numbers,
            suppress_auto_hyphens,
            bidi,
        ]
        .iter()
        .all(Option::is_none)
    {
        return Err(CommandError::BadRequest(
            "paragraph.format requires at least one formatting field".to_owned(),
        ));
    }

    let changed = apply_paragraph_transform_with_overrides(
        session,
        suppress_line_numbers,
        suppress_auto_hyphens,
        |props| {
            if let Some(jc) = align {
                remove_props(props, &["jc"]);
                props.push(OoxmlProperty::val("jc", jc));
            }
            if let Some(patch) = outline_patch {
                remove_props(props, &["outlineLvl"]);
                if let Some(lvl) = patch {
                    props.push(OoxmlProperty::val("outlineLvl", lvl.to_string()));
                }
            }
            for (name, flag) in [
                ("widowControl", widow_control),
                ("keepNext", keep_next),
                ("keepLines", keep_lines),
                ("pageBreakBefore", page_break_before),
                ("contextualSpacing", contextual_spacing),
                ("bidi", bidi),
            ] {
                apply_boolean_ppr_flag(props, name, flag);
            }
        },
    )?;
    Ok((
        changed,
        json!({
            "align": align,
            "widowControl": widow_control,
            "keepNext": keep_next,
            "keepLines": keep_lines,
            "pageBreakBefore": page_break_before,
            "contextualSpacing": contextual_spacing,
            "suppressLineNumbers": suppress_line_numbers,
            "suppressAutoHyphens": suppress_auto_hyphens,
            "outlineLevel": outline_patch.flatten(),
            "bidi": bidi,
        }),
    ))
}

fn parse_page_borders_spec(
    map: &serde_json::Map<String, Value>,
) -> Result<PageBordersSpec, CommandError> {
    let offset_from = match opt_str(map, "offsetFrom")?.unwrap_or("page") {
        "page" => PageBordersOffset::Page,
        "text" => PageBordersOffset::Text,
        other => {
            return Err(CommandError::BadRequest(format!(
                "unsupported pageBorders offsetFrom `{other}`"
            )));
        }
    };
    let display = match opt_str(map, "display")?.unwrap_or("allPages") {
        "allPages" => PageBordersDisplay::AllPages,
        "firstPage" => PageBordersDisplay::FirstPage,
        "notFirstPage" => PageBordersDisplay::NotFirstPage,
        other => {
            return Err(CommandError::BadRequest(format!(
                "unsupported pageBorders display `{other}`"
            )));
        }
    };
    let z_order = match opt_str(map, "zOrder")?.unwrap_or("front") {
        "front" => PageBordersZOrder::Front,
        "back" => PageBordersZOrder::Back,
        other => {
            return Err(CommandError::BadRequest(format!(
                "unsupported pageBorders zOrder `{other}`"
            )));
        }
    };
    let edges = parse_border_edges(map, false)?;
    Ok(PageBordersSpec {
        edges,
        offset_from,
        display,
        z_order,
    })
}

fn exec_section_page_borders(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let spec = parse_page_borders_spec(map)?;
    let anchor = section_command_anchor(session, map)?;
    session.transact_story(
        StoryScope::Body,
        [TreeDocOp::SetSectionExtendedProperties {
            gutter_twips: None,
            rtl_gutter: None,
            vertical_align: None,
            columns: None,
            page_borders: Some(Box::new(spec)),
            anchor_paragraph_id: anchor,
        }],
        TransactionOptions::interactive(),
    )?;
    Ok((true, json!({})))
}

fn insert_section_break(
    session: &mut EditorSession,
    break_type: SectionBreakType,
) -> Result<(bool, Value), CommandError> {
    let story = session.selection().story().clone();
    if !matches!(story, StoryScope::Body) {
        return Err(CommandError::Rejected(StoreRejection::InvalidOperation(
            localized_reason(session, "disabledReason.bodyOnlySectionBreak"),
        )));
    }
    let is_collapsed = session.selection().is_collapsed();
    let ordered = session.ordered_selection();
    let mut ops = if is_collapsed {
        Vec::new()
    } else {
        session.build_delete_selection_ops(&StoryScope::Body, &ordered)?
    };
    let head_id = ordered.start.paragraph_id;
    let already_has_sect = story_part(session.package(), &StoryScope::Body)
        .and_then(|p| find_element_in_part(p, head_id))
        .is_some_and(paragraph_has_sect_pr);

    let final_split_off = session.projected_to_final_caret(
        &StoryScope::Body,
        head_id,
        u32_to_usize(ordered.start.utf16_offset),
    );
    ops.push(TreeDocOp::SplitParagraph {
        paragraph_id: head_id,
        offset: final_split_off,
        tail_style_id: None,
    });
    let change =
        session.transact_story(StoryScope::Body, ops, TransactionOptions::interactive())?;
    let tail_id = find_new_tail_paragraph(session, &change.created_nodes, head_id);
    let mark_para = if already_has_sect { tail_id } else { head_id };
    session.transact_story(
        StoryScope::Body,
        [TreeDocOp::SetSectionMark {
            paragraph_id: mark_para,
            break_type: Some(break_type),
        }],
        TransactionOptions::interactive(),
    )?;
    let part_id = session.package().main_part_id().clone();
    session.set_selection(DocumentSelection::collapsed(
        StoryScope::Body,
        CaretPosition {
            part_id,
            paragraph_id: tail_id,
            utf16_offset: 0,
        },
    ))?;
    Ok((
        true,
        json!({ "sectionParagraphId": mark_para.0, "caretParagraphId": tail_id.0 }),
    ))
}

pub(crate) fn build_cascade(session: &EditorSession) -> Arc<StyleCascade> {
    session.style_cascade()
}

pub(crate) fn resolve_para_with_cascade(
    cascade: &StyleCascade,
    para: &OoxmlElement,
) -> ResolvedParagraphStyle {
    let ppr = para
        .children
        .iter()
        .find_map(|c| c.as_element().filter(|e| e.is_wml("pPr")));
    let p_style_id = ppr.and_then(|p| {
        p.children
            .iter()
            .find_map(|c| c.as_element().filter(|e| e.is_wml("pStyle")))
            .and_then(|e| e.wml_attr("val"))
    });
    cascade.resolve_paragraph(p_style_id, ppr.map(|v| &**v), None)
}

fn rpr_r_style_id(rpr: &OoxmlElement) -> Option<&str> {
    rpr.children
        .iter()
        .find_map(|c| c.as_element().filter(|e| e.is_wml("rStyle")))
        .and_then(|e| e.wml_attr("val"))
}

fn run_r_style_id(run: &OoxmlElement) -> Option<&str> {
    run.children
        .iter()
        .find_map(|c| c.as_element().filter(|e| e.is_wml("rPr")))
        .and_then(|r| rpr_r_style_id(r))
}

fn para_mark_r_style_id(para: &OoxmlElement) -> Option<&str> {
    para.children
        .iter()
        .find_map(|c| c.as_element().filter(|e| e.is_wml("pPr")))
        .and_then(|ppr| {
            ppr.children
                .iter()
                .find_map(|c| c.as_element().filter(|e| e.is_wml("rPr")))
        })
        .and_then(|r| rpr_r_style_id(r))
}

fn resolve_run_with_cascade(
    cascade: &StyleCascade,
    para_resolved: &ResolvedParagraphStyle,
    run: &OoxmlElement,
) -> ResolvedRunStyle {
    let rpr = run
        .children
        .iter()
        .find_map(|c| c.as_element().filter(|e| e.is_wml("rPr")));
    let r_style_id = run_r_style_id(run);
    cascade.resolve_run(
        &para_resolved.default_run_style,
        r_style_id,
        rpr.map(|v| &**v),
    )
}

fn resolve_run_inherited_with_cascade(
    cascade: &StyleCascade,
    para_resolved: &ResolvedParagraphStyle,
    run: &OoxmlElement,
) -> ResolvedRunStyle {
    cascade.resolve_run(&para_resolved.default_run_style, run_r_style_id(run), None)
}

fn collapsed_r_style_id<'a>(
    props: &'a [OoxmlProperty],
    para: &'a OoxmlElement,
    final_off: usize,
) -> Option<&'a str> {
    if let Some(rstyle) = props.iter().find(|p| p.local_name == "rStyle") {
        return rstyle.attributes.get("val").map(String::as_str);
    }
    run_elem_at_offset(para, final_off)
        .and_then(run_r_style_id)
        .or_else(|| para_mark_r_style_id(para))
}

fn is_run_target_active(session: &EditorSession, target: RunPropTarget) -> bool {
    let story = session.selection().story();
    let is_collapsed = session.selection().is_collapsed();
    let ordered = session.ordered_selection();
    let Some(part) = story_part(session.package(), story) else {
        return is_collapsed
            && session
                .pending_run_props()
                .is_some_and(|p| pending_prop_active(p, target));
    };
    let Some(para) = find_element_in_part(part, ordered.start.paragraph_id) else {
        return is_collapsed
            && session
                .pending_run_props()
                .is_some_and(|p| pending_prop_active(p, target));
    };
    let cascade = build_cascade(session);
    let para_resolved = resolve_para_with_cascade(&cascade, para);
    if is_collapsed {
        let final_off = session.projected_to_final_caret(
            story,
            ordered.start.paragraph_id,
            u32_to_usize(ordered.start.utf16_offset),
        );
        if let Some(pending) = session.pending_run_props() {
            let r_style_id = collapsed_r_style_id(pending, para, final_off);
            let resolved = cascade.resolve_run_with_props(
                &para_resolved.default_run_style,
                r_style_id,
                pending,
            );
            return resolved_run_target_active(&resolved, target);
        }
        let resolved = run_elem_at_offset(para, final_off)
            .map(|r| resolve_run_with_cascade(&cascade, &para_resolved, r))
            .unwrap_or_else(|| para_resolved.mark_run_style().clone());
        return resolved_run_target_active(&resolved, target);
    }
    let ranges = selected_run_ranges(session, story, &ordered).unwrap_or_default();
    let mut all_runs = Vec::new();
    for (pid, s, e) in ranges {
        if let Some(p) = find_element_in_part(part, pid) {
            all_runs.extend(overlapping_run_elements(p, s, e));
        }
    }
    if all_runs.is_empty() {
        return resolved_run_target_active(para_resolved.mark_run_style(), target);
    }
    all_runs.into_iter().all(|r| {
        resolved_run_target_active(
            &resolve_run_with_cascade(&cascade, &para_resolved, r),
            target,
        )
    })
}

fn resolved_run_target_active(style: &ResolvedRunStyle, target: RunPropTarget) -> bool {
    match target {
        RunPropTarget::Bold => style.is_bold(),
        RunPropTarget::Italic => style.is_italic(),
        RunPropTarget::Underline => style.underline != UnderlineStyle::None,
        RunPropTarget::Strike => style.is_strike(),
        RunPropTarget::DoubleStrike => style.is_double_strike(),
        RunPropTarget::Caps => style.is_caps(),
        RunPropTarget::SmallCaps => style.is_small_caps(),
        RunPropTarget::Subscript => style.vertical_align == VerticalAlign::Subscript,
        RunPropTarget::Superscript => style.vertical_align == VerticalAlign::Superscript,
    }
}

fn pending_prop_active(props: &[OoxmlProperty], target: RunPropTarget) -> bool {
    match target {
        RunPropTarget::Bold => prop_bool_active(props, "b"),
        RunPropTarget::Italic => prop_bool_active(props, "i"),
        RunPropTarget::Underline => props
            .iter()
            .find(|p| p.local_name == "u")
            .is_some_and(|p| p.attributes.get("val").is_some_and(|v| v != "none")),
        RunPropTarget::Strike => prop_bool_active(props, "strike"),
        RunPropTarget::DoubleStrike => prop_bool_active(props, "dstrike"),
        RunPropTarget::Caps => prop_bool_active(props, "caps"),
        RunPropTarget::SmallCaps => prop_bool_active(props, "smallCaps"),
        RunPropTarget::Subscript => props
            .iter()
            .find(|p| p.local_name == "vertAlign")
            .is_some_and(|p| p.attributes.get("val").is_some_and(|v| v == "subscript")),
        RunPropTarget::Superscript => props
            .iter()
            .find(|p| p.local_name == "vertAlign")
            .is_some_and(|p| p.attributes.get("val").is_some_and(|v| v == "superscript")),
    }
}

fn prop_bool_active(props: &[OoxmlProperty], name: &str) -> bool {
    props
        .iter()
        .find(|p| p.local_name == name)
        .is_some_and(|p| {
            p.attributes
                .get("val")
                .is_none_or(|v| !matches!(v.as_str(), "0" | "false" | "off"))
        })
}

struct RunFormatWrite {
    paragraph_id: NodeId,
    start: usize,
    end: usize,
    properties: Vec<OoxmlProperty>,
}

fn apply_run_transform<F>(session: &mut EditorSession, mut transform: F) -> Result<(), CommandError>
where
    F: FnMut(&mut Vec<OoxmlProperty>, &ResolvedRunStyle),
{
    let story = session.selection().story().clone();
    let is_collapsed = session.selection().is_collapsed();
    let ordered = session.ordered_selection();
    let cascade = build_cascade(session);
    let tracked = session.tracked_authoring_config_opt();

    if is_collapsed {
        let final_off = session.projected_to_final_caret(
            &story,
            ordered.start.paragraph_id,
            u32_to_usize(ordered.start.utf16_offset),
        );
        let (para_empty, inherited, mut next_props) = {
            let part = story_part(session.package(), &story)
                .ok_or_else(|| CommandError::BadRequest("active story missing".to_owned()))?;
            let para = find_element_in_part(part, ordered.start.paragraph_id)
                .ok_or_else(|| CommandError::BadRequest("caret paragraph missing".to_owned()))?;
            let p_resolved = resolve_para_with_cascade(&cascade, para);
            let base_props = session
                .pending_run_props()
                .map(ToOwned::to_owned)
                .unwrap_or_else(|| extract_run_d8_props_at_offset(para, final_off));
            let r_style_id = collapsed_r_style_id(&base_props, para, final_off);
            let inherited = cascade.resolve_run(&p_resolved.default_run_style, r_style_id, None);
            (
                project_final_paragraph_text(para).is_empty(),
                inherited,
                base_props,
            )
        };
        transform(&mut next_props, &inherited);
        session.set_pending_run_props(Some(next_props.clone()));
        if para_empty && tracked.is_none() {
            session.transact_story(
                story,
                [TreeDocOp::SetParagraphMarkProperties {
                    paragraph_id: ordered.start.paragraph_id,
                    properties: next_props,
                }],
                TransactionOptions::interactive(),
            )?;
        }
        return Ok(());
    }

    let writes = build_multi_run_writes(session, &story, &ordered, &cascade, &mut transform)?;
    if !writes.is_empty() {
        if let Some(cfg) = tracked {
            let part_id = ordered.start.part_id.clone();
            let sel_mark = Some(session.final_selection_mark());
            session.with_atomic_package_undo(story, sel_mark, |store| {
                for w in writes {
                    TrackedAuthoringEngine::set_run_properties(
                        store,
                        &part_id,
                        w.paragraph_id,
                        w.start,
                        w.end,
                        w.properties,
                        &cfg,
                    )?;
                }
                Ok(((), sel_mark))
            })?;
        } else {
            let ops: Vec<TreeDocOp> = writes
                .into_iter()
                .map(|w| TreeDocOp::SetRunProperties {
                    paragraph_id: w.paragraph_id,
                    start: w.start,
                    end: w.end,
                    properties: w.properties,
                })
                .collect();
            session.transact_story(story, ops, TransactionOptions::interactive())?;
        }
    }
    session.set_pending_run_props(None);
    Ok(())
}

fn build_multi_run_writes<F>(
    session: &EditorSession,
    story: &StoryScope,
    ordered: &OrderedSelection,
    cascade: &StyleCascade,
    transform: &mut F,
) -> Result<Vec<RunFormatWrite>, CommandError>
where
    F: FnMut(&mut Vec<OoxmlProperty>, &ResolvedRunStyle),
{
    let ranges = selected_run_ranges(session, story, ordered)?;
    let part = story_part(session.package(), story)
        .ok_or_else(|| CommandError::BadRequest("active story missing".to_owned()))?;
    let mut writes = Vec::new();
    for (pid, range_s, range_e) in ranges {
        let Some(para) = find_element_in_part(part, pid) else {
            continue;
        };
        let p_resolved = resolve_para_with_cascade(cascade, para);
        let slices = run_slices_in_range(para, range_s, range_e);
        if slices.is_empty() {
            let mut next = Vec::new();
            transform(&mut next, p_resolved.mark_run_style());
            writes.push(RunFormatWrite {
                paragraph_id: pid,
                start: range_s,
                end: range_e,
                properties: next,
            });
            continue;
        }
        for (s, e, run_elem) in slices {
            let inherited = resolve_run_inherited_with_cascade(cascade, &p_resolved, run_elem);
            let mut props = extract_run_elem_d8_props(run_elem);
            transform(&mut props, &inherited);
            writes.push(RunFormatWrite {
                paragraph_id: pid,
                start: s,
                end: e,
                properties: props,
            });
        }
    }
    Ok(writes)
}

pub(crate) fn apply_paragraph_transform<F>(
    session: &mut EditorSession,
    transform: F,
) -> Result<(), CommandError>
where
    F: FnMut(&mut Vec<OoxmlProperty>),
{
    apply_paragraph_transform_with_line_numbers(session, None, transform).map(|_| ())
}

fn apply_paragraph_transform_with_line_numbers<F>(
    session: &mut EditorSession,
    suppress_line_numbers: Option<bool>,
    transform: F,
) -> Result<bool, CommandError>
where
    F: FnMut(&mut Vec<OoxmlProperty>),
{
    apply_paragraph_transform_with_overrides(session, suppress_line_numbers, None, transform)
}

fn apply_paragraph_transform_with_overrides<F>(
    session: &mut EditorSession,
    suppress_line_numbers: Option<bool>,
    suppress_auto_hyphens: Option<bool>,
    mut transform: F,
) -> Result<bool, CommandError>
where
    F: FnMut(&mut Vec<OoxmlProperty>),
{
    let story = session.selection().story().clone();
    let ordered = session.ordered_selection();
    let para_ids = selected_paragraphs(session, &story, &ordered)?;
    let tracked = session.tracked_authoring_config_opt();
    if tracked.is_some() && suppress_auto_hyphens.is_some() {
        return Err(CommandError::Rejected(
            StoreRejection::TrackedChangesUnsupported,
        ));
    }
    let writes: Vec<(NodeId, Vec<OoxmlProperty>)> = {
        let part = story_part(session.package(), &story)
            .ok_or_else(|| CommandError::BadRequest("active story missing".to_owned()))?;
        let mut out = Vec::with_capacity(para_ids.len());
        for pid in para_ids {
            let Some(para) = find_element_in_part(part, pid) else {
                continue;
            };
            let mut props = extract_paragraph_d8(para);
            transform(&mut props);
            out.push((pid, props));
        }
        out
    };
    if writes.is_empty() {
        return Ok(false);
    }
    if let Some(cfg) = tracked {
        let part_id = ordered.start.part_id.clone();
        let sel_mark = Some(session.final_selection_mark());
        session.with_atomic_package_undo(story, sel_mark, |store| {
            for (pid, props) in writes {
                TrackedAuthoringEngine::set_paragraph_properties_with_line_numbers(
                    store,
                    &part_id,
                    pid,
                    props,
                    suppress_line_numbers,
                    &cfg,
                )?;
            }
            Ok(((), sel_mark))
        })?;
    } else {
        let ops: Vec<TreeDocOp> = writes
            .into_iter()
            .map(
                |(paragraph_id, properties)| TreeDocOp::SetParagraphProperties {
                    paragraph_id,
                    properties,
                    suppress_line_numbers,
                    suppress_auto_hyphens,
                },
            )
            .collect();
        session.transact_story(story, ops, TransactionOptions::interactive())?;
    }
    Ok(true)
}

pub(crate) fn selected_paragraphs(
    session: &EditorSession,
    story: &StoryScope,
    ordered: &OrderedSelection,
) -> Result<Vec<NodeId>, CommandError> {
    let part = story_part(session.package(), story)
        .ok_or_else(|| CommandError::BadRequest("active story missing".to_owned()))?;
    let all = collect_story_paragraphs(part);
    let Some(start_idx) = all.iter().position(|&id| id == ordered.start.paragraph_id) else {
        return Ok(vec![ordered.start.paragraph_id]);
    };
    let end_idx = all
        .iter()
        .position(|&id| id == ordered.end.paragraph_id)
        .unwrap_or(start_idx);
    let (lo, hi) = if start_idx <= end_idx {
        (start_idx, end_idx)
    } else {
        (end_idx, start_idx)
    };
    Ok(all[lo..=hi].to_vec())
}

pub(crate) fn selected_run_ranges(
    session: &EditorSession,
    story: &StoryScope,
    ordered: &OrderedSelection,
) -> Result<Vec<(NodeId, usize, usize)>, CommandError> {
    if ordered.start.paragraph_id == ordered.end.paragraph_id {
        let s = u32_to_usize(ordered.start.utf16_offset);
        let e = u32_to_usize(ordered.end.utf16_offset);
        return Ok(session
            .projected_to_final_ranges(story, ordered.start.paragraph_id, s, e)
            .into_iter()
            .map(|(fs, fe)| (ordered.start.paragraph_id, fs, fe))
            .collect());
    }
    let pids = selected_paragraphs(session, story, ordered)?;
    let part = story_part(session.package(), story)
        .ok_or_else(|| CommandError::BadRequest("active story missing".to_owned()))?;
    let mut ranges = Vec::new();
    for (idx, &pid) in pids.iter().enumerate() {
        let Some(para) = find_element_in_part(part, pid) else {
            continue;
        };
        if idx == 0 {
            let proj_len = session.project_paragraph_text(para).encode_utf16().count();
            let s = u32_to_usize(ordered.start.utf16_offset);
            for (fs, fe) in session.projected_to_final_ranges(story, pid, s, proj_len) {
                ranges.push((pid, fs, fe));
            }
        } else if idx + 1 == pids.len() {
            let e = u32_to_usize(ordered.end.utf16_offset);
            for (fs, fe) in session.projected_to_final_ranges(story, pid, 0, e) {
                ranges.push((pid, fs, fe));
            }
        } else {
            let final_len = project_final_paragraph_text(para).encode_utf16().count();
            if final_len > 0 {
                ranges.push((pid, 0, final_len));
            }
        }
    }
    Ok(ranges)
}

pub(crate) fn extract_run_d8_props_at_offset(
    para: &OoxmlElement,
    offset: usize,
) -> Vec<OoxmlProperty> {
    if let Some(run) = run_elem_at_offset(para, offset) {
        return extract_run_elem_d8_props(run);
    }
    para.children
        .iter()
        .find_map(|c| c.as_element().filter(|e| e.is_wml("pPr")))
        .and_then(|ppr| {
            ppr.children
                .iter()
                .find_map(|c| c.as_element().filter(|e| e.is_wml("rPr")))
        })
        .map(|el| extract_d8_from_rpr(el))
        .unwrap_or_default()
}

pub(crate) fn extract_run_elem_d8_props(run: &OoxmlElement) -> Vec<OoxmlProperty> {
    run.children
        .iter()
        .find_map(|c| c.as_element().filter(|e| e.is_wml("rPr")))
        .map(|el| extract_d8_from_rpr(el))
        .unwrap_or_default()
}

pub(crate) fn extract_paragraph_d8(para: &OoxmlElement) -> Vec<OoxmlProperty> {
    let Some(ppr) = para
        .children
        .iter()
        .find_map(|c| c.as_element().filter(|e| e.is_wml("pPr")))
    else {
        return Vec::new();
    };
    ppr.children
        .iter()
        .filter_map(|c| {
            let elem = c.as_element()?;
            if elem.namespace != XmlNamespace::Wml
                || !ACCEPTED_PARAGRAPH_PROPERTIES.contains(&elem.local_name.as_ref())
            {
                return None;
            }
            Some(OoxmlProperty::with_attrs(
                elem.local_name.as_ref(),
                elem.attributes
                    .iter()
                    .map(|a| (a.local_name.as_ref(), a.value.as_ref())),
            ))
        })
        .collect()
}

pub(crate) fn remove_props(props: &mut Vec<OoxmlProperty>, names: &[&str]) {
    props.retain(|p| !names.contains(&p.local_name.as_str()));
}

pub(crate) fn run_elem_at_offset(para: &OoxmlElement, offset: usize) -> Option<&OoxmlElement> {
    let slices = collect_paragraph_runs_utf16(para);
    if let Some((_, _, run)) = slices.iter().find(|(s, e, _)| offset >= *s && offset < *e) {
        return Some(*run);
    }
    slices
        .iter()
        .rfind(|(s, e, _)| offset >= *s && offset <= *e)
        .or_else(|| slices.last())
        .map(|(_, _, run)| *run)
}

pub(crate) fn overlapping_run_elements(
    para: &OoxmlElement,
    start: usize,
    end: usize,
) -> Vec<&OoxmlElement> {
    collect_paragraph_runs_utf16(para)
        .into_iter()
        .filter(|(s, e, _)| *s < end && *e > start)
        .map(|(_, _, r)| r)
        .collect()
}

pub(crate) fn run_slices_in_range(
    para: &OoxmlElement,
    start: usize,
    end: usize,
) -> Vec<(usize, usize, &OoxmlElement)> {
    collect_paragraph_runs_utf16(para)
        .into_iter()
        .filter_map(|(s, e, run)| {
            let cs = s.max(start);
            let ce = e.min(end);
            (cs < ce).then_some((cs, ce, run))
        })
        .collect()
}

fn collect_paragraph_runs_utf16(para: &OoxmlElement) -> Vec<(usize, usize, &OoxmlElement)> {
    let mut out = Vec::new();
    let mut cursor = 0usize;
    walk_inline_runs(&para.children, &mut cursor, &mut out);
    out
}

fn walk_inline_runs<'a>(
    nodes: &'a [OoxmlNode],
    cursor: &mut usize,
    out: &mut Vec<(usize, usize, &'a OoxmlElement)>,
) {
    for node in nodes {
        let Some(elem) = node.as_element() else {
            continue;
        };
        if is_run_like(elem) {
            let s = *cursor;
            let len = run_final_utf16_len(elem);
            *cursor += len;
            out.push((s, *cursor, elem));
        } else if is_unit_atom_elem(elem) {
            *cursor += 1;
        } else if !is_skipped_inline_container(elem) {
            walk_inline_runs(&elem.children, cursor, out);
        }
    }
}

fn is_run_like(elem: &OoxmlElement) -> bool {
    elem.kind == NodeKind::Run || (elem.kind == NodeKind::Generic && elem.is_wml("r"))
}

fn is_skipped_inline_container(elem: &OoxmlElement) -> bool {
    matches!(
        elem.kind,
        NodeKind::RunProperties
            | NodeKind::ParagraphProperties
            | NodeKind::ContentControlProperties
            | NodeKind::RevisionDelete
            | NodeKind::RevisionMoveFrom
            | NodeKind::FldChar
            | NodeKind::BookmarkStart
            | NodeKind::BookmarkEnd
            | NodeKind::CommentReference
    ) || elem.kind.is_range_marker_kind()
        || (elem.namespace == XmlNamespace::Wml
            && matches!(
                elem.local_name.as_ref(),
                "pPr"
                    | "rPr"
                    | "sdtPr"
                    | "sdtEndPr"
                    | "del"
                    | "moveFrom"
                    | "delText"
                    | "delInstrText"
                    | "instrText"
                    | "fldChar"
                    | "bookmarkStart"
                    | "bookmarkEnd"
                    | "commentRangeStart"
                    | "commentRangeEnd"
                    | "proofErr"
            ))
}

fn is_unit_atom_elem(elem: &OoxmlElement) -> bool {
    matches!(
        elem.kind,
        NodeKind::Tab
            | NodeKind::HardBreak
            | NodeKind::Drawing
            | NodeKind::EmbeddedObject
            | NodeKind::NoteReference
            | NodeKind::Ruby
    ) || (elem.namespace == XmlNamespace::Wml
        && matches!(
            elem.local_name.as_ref(),
            "tab"
                | "br"
                | "cr"
                | "drawing"
                | "object"
                | "footnoteReference"
                | "endnoteReference"
                | "noBreakHyphen"
                | "softHyphen"
                | "sym"
                | "ruby"
        ))
}

fn run_final_utf16_len(run: &OoxmlElement) -> usize {
    fn walk_run(elem: &OoxmlElement, depth: usize) -> usize {
        if depth > 32 || is_skipped_inline_container(elem) {
            return 0;
        }
        if elem.kind == NodeKind::Text || (elem.kind == NodeKind::Generic && elem.is_wml("t")) {
            return elem
                .children
                .iter()
                .filter_map(OoxmlNode::as_text)
                .map(|t| t.value.encode_utf16().count())
                .sum();
        }
        if is_unit_atom_elem(elem) {
            return 1;
        }
        elem.children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .map(|c| walk_run(c, depth + 1))
            .sum()
    }
    run.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .map(|c| walk_run(c, 0))
        .sum()
}

pub(crate) fn extract_paragraph_num_pr(para: &OoxmlElement) -> Option<(String, u8)> {
    let ppr = para
        .children
        .iter()
        .find_map(|c| c.as_element().filter(|e| e.is_wml("pPr")))?;
    let num_pr = ppr
        .children
        .iter()
        .find_map(|c| c.as_element().filter(|e| e.is_wml("numPr")))?;
    let num_id = num_pr
        .children
        .iter()
        .find_map(|c| {
            c.as_element()
                .filter(|e| e.is_wml("numId"))
                .and_then(|e| e.wml_attr("val"))
        })?
        .to_owned();
    if num_id == "0" {
        return None;
    }
    let ilvl = num_pr
        .children
        .iter()
        .find_map(|c| {
            c.as_element()
                .filter(|e| e.is_wml("ilvl"))
                .and_then(|e| e.wml_attr("val"))
                .and_then(|v| v.parse::<u8>().ok())
        })
        .unwrap_or(0);
    Some((num_id, ilvl.min(8)))
}

fn collect_abstract_bullet_kinds(num_part: &rocx_store::OoxmlPart) -> BTreeMap<String, bool> {
    let mut abs_kinds: BTreeMap<String, bool> = BTreeMap::new();
    for child in &num_part.root.children {
        let Some(elem) = child.as_element() else {
            continue;
        };
        if elem.is_wml("abstractNum")
            && let Some(abs_id) = elem.wml_attr("abstractNumId")
        {
            let is_bullet = elem.children.iter().any(|c| {
                c.as_element().is_some_and(|lvl| {
                    lvl.is_wml("lvl")
                        && lvl.children.iter().any(|lc| {
                            lc.as_element().is_some_and(|nf| {
                                nf.is_wml("numFmt") && nf.wml_attr("val") == Some("bullet")
                            })
                        })
                })
            });
            abs_kinds.insert(abs_id.to_owned(), is_bullet);
        }
    }
    abs_kinds
}

pub(crate) fn num_id_list_kind(session: &EditorSession, num_id: &str) -> Option<ListKind> {
    let num_part_id = rocx_contracts::PartId::new("word/numbering.xml").ok()?;
    let num_part = session.package().part(&num_part_id)?;
    let abs_ref = num_part.root.children.iter().find_map(|child| {
        let elem = child.as_element()?;
        if !elem.is_wml("num") || elem.wml_attr("numId") != Some(num_id) {
            return None;
        }
        elem.children.iter().find_map(|c| {
            c.as_element()
                .filter(|e| e.is_wml("abstractNumId"))
                .and_then(|e| e.wml_attr("val"))
        })
    })?;
    let is_bullet = num_part
        .root
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|elem| elem.is_wml("abstractNum") && elem.wml_attr("abstractNumId") == Some(abs_ref))
        .is_some_and(|elem| {
            elem.children.iter().any(|c| {
                c.as_element().is_some_and(|lvl| {
                    lvl.is_wml("lvl")
                        && lvl.children.iter().any(|lc| {
                            lc.as_element().is_some_and(|nf| {
                                nf.is_wml("numFmt") && nf.wml_attr("val") == Some("bullet")
                            })
                        })
                })
            })
        });
    Some(if is_bullet {
        ListKind::Bullet
    } else {
        ListKind::Ordered
    })
}

fn choose_num_id_for_kind(session: &EditorSession, kind: ListKind) -> String {
    let Ok(num_part_id) = rocx_contracts::PartId::new("word/numbering.xml") else {
        return "1".to_owned();
    };
    let Some(num_part) = session.package().part(&num_part_id) else {
        return "1".to_owned();
    };
    let mut max_id = 0u32;
    let abs_kinds = collect_abstract_bullet_kinds(num_part);
    for child in &num_part.root.children {
        let Some(elem) = child.as_element() else {
            continue;
        };
        if elem.is_wml("num")
            && let Some(nid_str) = elem.wml_attr("numId")
        {
            if let Ok(n) = nid_str.parse::<u32>() {
                max_id = max_id.max(n);
            }
            let abs_ref = elem.children.iter().find_map(|c| {
                c.as_element()
                    .filter(|e| e.is_wml("abstractNumId"))
                    .and_then(|e| e.wml_attr("val"))
            });
            if let Some(abs_id) = abs_ref
                && let Some(&is_bullet) = abs_kinds.get(abs_id)
                && is_bullet == matches!(kind, ListKind::Bullet)
            {
                return nid_str.to_owned();
            }
        }
    }
    (max_id + 1).to_string()
}

pub(super) fn body_anchor_paragraph(session: &EditorSession) -> Option<NodeId> {
    matches!(session.selection().story(), StoryScope::Body)
        .then_some(session.ordered_selection().start.paragraph_id)
}

fn current_body_page_dims(session: &EditorSession) -> (i32, i32) {
    let body = &session.package().main_part().root;
    let body_elem = body
        .children
        .iter()
        .find_map(|c| c.as_element().filter(|e| e.is_wml("body")));
    let sect = body_elem.and_then(|b| {
        b.children
            .iter()
            .find_map(|c| c.as_element().filter(|e| e.is_wml("sectPr")))
    });
    let pg_sz = sect.and_then(|s| {
        s.children
            .iter()
            .find_map(|c| c.as_element().filter(|e| e.is_wml("pgSz")))
    });
    let w = pg_sz
        .and_then(|e| e.wml_attr("w"))
        .and_then(|s| s.parse::<i32>().ok())
        .unwrap_or(12_240);
    let h = pg_sz
        .and_then(|e| e.wml_attr("h"))
        .and_then(|s| s.parse::<i32>().ok())
        .unwrap_or(15_840);
    (w, h)
}

pub(super) fn paragraph_has_sect_pr(para: &OoxmlElement) -> bool {
    para.children
        .iter()
        .find_map(|c| c.as_element().filter(|e| e.is_wml("pPr")))
        .is_some_and(|ppr| {
            ppr.children
                .iter()
                .any(|c| c.as_element().is_some_and(|e| e.is_wml("sectPr")))
        })
}

pub(super) fn find_new_tail_paragraph_in_part(
    part: &rocx_store::OoxmlPart,
    created: &[NodeId],
    head_id: NodeId,
) -> NodeId {
    for &cid in created {
        if let Some(elem) = find_element_in_part(part, cid)
            && elem.kind == NodeKind::Paragraph
        {
            return cid;
        }
    }
    let paras = collect_story_paragraphs(part);
    if let Some(pos) = paras.iter().position(|&id| id == head_id)
        && let Some(&next) = paras.get(pos + 1)
    {
        return next;
    }
    head_id
}

fn find_new_tail_paragraph(session: &EditorSession, created: &[NodeId], head_id: NodeId) -> NodeId {
    find_new_tail_paragraph_in_part(session.package().main_part(), created, head_id)
}

fn parse_opt_twips(
    map: &serde_json::Map<String, Value>,
    twips_key: &str,
    pt_key: &str,
) -> Result<Option<i32>, CommandError> {
    if let Some(t) = opt_i32(map, twips_key)? {
        if !(0..=MAX_TWIPS_SIGNED).contains(&t) {
            return Err(CommandError::BadRequest(format!(
                "`{twips_key}` must be 0..={MAX_TWIPS_SIGNED}"
            )));
        }
        return Ok(Some(t));
    }
    if let Some(pt) = opt_f64(map, pt_key)? {
        if !pt.is_finite() || pt < 0.0 || pt > (MAX_TWIPS_SIGNED as f64) / 20.0 {
            return Err(CommandError::BadRequest(format!("invalid `{pt_key}`")));
        }
        return Ok(Some((pt * 20.0).round() as i32));
    }
    Ok(None)
}

fn parse_opt_signed_twips(
    map: &serde_json::Map<String, Value>,
    twips_key: &str,
    pt_key: &str,
) -> Result<Option<i32>, CommandError> {
    if let Some(t) = opt_i32(map, twips_key)? {
        if !(-MAX_TWIPS_SIGNED..=MAX_TWIPS_SIGNED).contains(&t) {
            return Err(CommandError::BadRequest(format!(
                "`{twips_key}` out of twips range"
            )));
        }
        return Ok(Some(t));
    }
    if let Some(pt) = opt_f64(map, pt_key)? {
        let twips = (pt * 20.0).round();
        if !pt.is_finite() || !(-MAX_TWIPS_SIGNED as f64..=MAX_TWIPS_SIGNED as f64).contains(&twips)
        {
            return Err(CommandError::BadRequest(format!("invalid `{pt_key}`")));
        }
        return Ok(Some(twips as i32));
    }
    Ok(None)
}

fn parse_opt_page_twips(
    map: &serde_json::Map<String, Value>,
    twips_key: &str,
    pt_key: &str,
) -> Result<Option<i32>, CommandError> {
    if let Some(t) = opt_i32(map, twips_key)? {
        if !(1..=MAX_PAGE_SIZE_TWIPS).contains(&t) {
            return Err(CommandError::BadRequest(format!(
                "`{twips_key}` must be 1..={MAX_PAGE_SIZE_TWIPS}"
            )));
        }
        return Ok(Some(t));
    }
    if let Some(pt) = opt_f64(map, pt_key)? {
        if !pt.is_finite() || pt <= 0.0 || pt > (MAX_PAGE_SIZE_TWIPS as f64) / 20.0 {
            return Err(CommandError::BadRequest(format!("invalid `{pt_key}`")));
        }
        return Ok(Some(((pt * 20.0).round() as i32).max(1)));
    }
    Ok(None)
}

fn parse_paragraph_border_edges(
    map: &serde_json::Map<String, Value>,
) -> Result<Vec<BorderEdgeWrite>, CommandError> {
    parse_border_edges(map, true)
}

fn parse_border_edge_name(
    raw: &str,
    allow_between_bar: bool,
) -> Result<BorderEdgeName, CommandError> {
    match raw {
        "top" => Ok(BorderEdgeName::Top),
        "left" => Ok(BorderEdgeName::Left),
        "bottom" => Ok(BorderEdgeName::Bottom),
        "right" => Ok(BorderEdgeName::Right),
        "between" if allow_between_bar => Ok(BorderEdgeName::Between),
        "bar" if allow_between_bar => Ok(BorderEdgeName::Bar),
        other => Err(CommandError::BadRequest(format!(
            "unsupported border edge `{other}`"
        ))),
    }
}

fn parse_border_edges(
    map: &serde_json::Map<String, Value>,
    allow_between_bar: bool,
) -> Result<Vec<BorderEdgeWrite>, CommandError> {
    let Some(raw) = map.get("edges") else {
        return Ok(Vec::new());
    };
    let arr = raw
        .as_array()
        .ok_or_else(|| CommandError::BadRequest("`edges` must be an array".to_owned()))?;
    parse_border_edges_array(arr, allow_between_bar)
}

pub(super) fn parse_border_edges_array(
    arr: &[Value],
    allow_between_bar: bool,
) -> Result<Vec<BorderEdgeWrite>, CommandError> {
    let mut out = Vec::with_capacity(arr.len());
    for item in arr {
        let obj = item
            .as_object()
            .ok_or_else(|| CommandError::BadRequest("border edge must be object".to_owned()))?;
        let edge = parse_border_edge_name(super::req_str(obj, "edge")?, allow_between_bar)?;
        let val = super::req_str(obj, "val")?;
        let size_eighths_pt = super::opt_u32(obj, "sizeEighthsPt")?;
        if size_eighths_pt.is_some_and(|sz| sz > 255) {
            return Err(CommandError::BadRequest(
                "`sizeEighthsPt` must be <= 255".to_owned(),
            ));
        }
        let space_pt = super::opt_u32(obj, "spacePt")?;
        if space_pt.is_some_and(|sp| sp > 31) {
            return Err(CommandError::BadRequest(
                "`spacePt` must be <= 31".to_owned(),
            ));
        }
        let mut bw = BorderEdgeWrite::new(edge, val);
        bw.size_eighths_pt = size_eighths_pt;
        bw.space_pt = space_pt;
        bw.color = opt_str(obj, "color")?
            .map(validate_hex_or_auto)
            .transpose()?;
        out.push(bw);
    }
    Ok(out)
}

fn validate_underline_val(raw: &str) -> Result<String, CommandError> {
    match raw {
        "single" | "words" | "double" | "thick" | "dotted" | "dottedHeavy" | "dash"
        | "dashedHeavy" | "dashLong" | "dashLongHeavy" | "dotDash" | "dashDotHeavy"
        | "dotDotDash" | "dashDotDotHeavy" | "wave" | "wavyHeavy" | "wavyDouble" | "none" => {
            Ok(raw.to_owned())
        }
        _ => Err(CommandError::BadRequest(format!(
            "unsupported underline pattern `{raw}`"
        ))),
    }
}

pub(crate) fn validate_hex_or_auto(raw: &str) -> Result<String, CommandError> {
    if raw == "auto" {
        return Ok("auto".to_owned());
    }
    validate_hex_rgb(raw)
}

pub(crate) fn validate_hex_rgb(raw: &str) -> Result<String, CommandError> {
    let trimmed = raw.strip_prefix('#').unwrap_or(raw);
    if trimmed.len() == 6 && trimmed.bytes().all(|b| b.is_ascii_hexdigit()) {
        Ok(trimmed.to_ascii_uppercase())
    } else {
        Err(CommandError::BadRequest(format!(
            "color `{raw}` must be 6-hex RGB"
        )))
    }
}

fn validate_highlight_name(raw: &str) -> Result<&'static str, CommandError> {
    match raw {
        "black" => Ok("black"),
        "blue" => Ok("blue"),
        "cyan" => Ok("cyan"),
        "green" => Ok("green"),
        "magenta" => Ok("magenta"),
        "red" => Ok("red"),
        "yellow" => Ok("yellow"),
        "white" => Ok("white"),
        "darkBlue" => Ok("darkBlue"),
        "darkCyan" => Ok("darkCyan"),
        "darkGreen" => Ok("darkGreen"),
        "darkMagenta" => Ok("darkMagenta"),
        "darkRed" => Ok("darkRed"),
        "darkYellow" => Ok("darkYellow"),
        "darkGray" => Ok("darkGray"),
        "lightGray" => Ok("lightGray"),
        _ => Err(CommandError::BadRequest(format!(
            "unsupported highlight color `{raw}`"
        ))),
    }
}

pub(crate) fn is_xml_safe(s: &str) -> bool {
    !s.chars()
        .any(|c| matches!(c, '\u{0}'..='\u{8}' | '\u{b}' | '\u{c}' | '\u{e}'..='\u{1f}'))
}

#[cfg(test)]
mod tests {
    use rocx_contracts::CommandId;
    use rocx_store::serialize_ooxml_part;
    use serde_json::json;

    use crate::commands::CommandRequest;
    use crate::error::CommandError;
    use crate::session::{EditorSession, SessionConfig};
    use crate::slots::{execute_slot, slot_state};

    #[test]
    fn paragraph_tabs_replaces_and_validates_tab_stops() {
        let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
        assert!(slot_state(&session, "format.tabs").enabled);

        let out = session
            .execute_command(CommandRequest::new(
                CommandId::new("paragraph.tabs").unwrap(),
                json!({
                    "stops": [{ "positionTwips": 1440, "alignment": "center", "leader": "dot" }],
                    "inForcePositionsTwips": [720]
                }),
            ))
            .unwrap();
        assert!(out.changed);

        let xml = String::from_utf8(serialize_ooxml_part(session.package().main_part()).unwrap())
            .unwrap();
        assert!(
            xml.contains(
                r#"<w:tabs><w:tab w:pos="720" w:val="clear"/><w:tab w:leader="dot" w:pos="1440" w:val="center"/></w:tabs>"#
            ),
            "unexpected tabs xml: {xml}"
        );

        session
            .execute_command(CommandRequest::new(
                CommandId::new("edit.undo").unwrap(),
                json!({}),
            ))
            .unwrap();
        let xml_undone =
            String::from_utf8(serialize_ooxml_part(session.package().main_part()).unwrap())
                .unwrap();
        assert!(!xml_undone.contains("<w:tabs"));

        // Supports `num` alignment + `middleDot` leader via format.tabs slot as well.
        execute_slot(
            &mut session,
            "format.tabs",
            Some(json!({
                "stops": [{ "positionTwips": 2160, "alignment": "num", "leader": "middleDot" }]
            })),
        )
        .unwrap();
        let xml_num =
            String::from_utf8(serialize_ooxml_part(session.package().main_part()).unwrap())
                .unwrap();
        assert!(xml_num.contains(r#"<w:tab w:leader="middleDot" w:pos="2160" w:val="num"/>"#));

        // Out-of-range twips trigger CommandError::Rejected.
        let err = session
            .execute_command(CommandRequest::new(
                CommandId::new("paragraph.tabs").unwrap(),
                json!({
                    "stops": [{ "positionTwips": 40_000, "alignment": "left" }]
                }),
            ))
            .expect_err("out-of-range twips must reject");
        assert!(matches!(err, CommandError::Rejected(_)), "got {err:?}");

        let err_clear = session
            .execute_command(CommandRequest::new(
                CommandId::new("paragraph.tabs").unwrap(),
                json!({
                    "stops": [],
                    "inForcePositionsTwips": [-40_000]
                }),
            ))
            .expect_err("out-of-range inForcePositionsTwips must reject");
        assert!(
            matches!(err_clear, CommandError::Rejected(_)),
            "got {err_clear:?}"
        );
    }

    #[test]
    fn extended_character_and_pagination_commands_roundtrip_and_undo() {
        let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
        session
            .execute_command(CommandRequest::new(
                CommandId::new("edit.insertText").unwrap(),
                json!({ "text": "Hello" }),
            ))
            .unwrap();
        let part_id = session.package().main_part_id().clone();
        let para_id = super::collect_story_paragraphs(session.package().main_part())[0];
        session
            .set_selection(
                crate::selection::DocumentSelection::new(
                    rocx_store::StoryScope::Body,
                    rocx_layout::CaretPosition {
                        part_id: part_id.clone(),
                        paragraph_id: para_id,
                        utf16_offset: 0,
                    },
                    rocx_layout::CaretPosition {
                        part_id,
                        paragraph_id: para_id,
                        utf16_offset: 5,
                    },
                )
                .unwrap(),
            )
            .unwrap();

        verify_extended_char_commands(&mut session);
        verify_pagination_roundtrip_and_undo(&mut session);
        verify_collapsed_pending_extended_props(&mut session, para_id);
        rocx_store::validate_package_invariants(session.package()).expect("valid docx invariants");
    }

    fn verify_extended_char_commands(session: &mut EditorSession) {
        session
            .execute_command(CommandRequest::new(
                CommandId::new("text.caps").unwrap(),
                json!({ "value": true }),
            ))
            .unwrap();
        assert!(
            session
                .can_execute(&CommandId::new("text.caps").unwrap())
                .active
        );
        assert!(
            !session
                .can_execute(&CommandId::new("text.smallCaps").unwrap())
                .active
        );

        session
            .execute_command(CommandRequest::new(
                CommandId::new("text.smallCaps").unwrap(),
                json!({ "value": true }),
            ))
            .unwrap();
        assert!(
            !session
                .can_execute(&CommandId::new("text.caps").unwrap())
                .active
        );
        assert!(
            session
                .can_execute(&CommandId::new("text.smallCaps").unwrap())
                .active
        );

        session
            .execute_command(CommandRequest::new(
                CommandId::new("text.doubleStrike").unwrap(),
                json!({ "value": true }),
            ))
            .unwrap();
        assert!(
            session
                .can_execute(&CommandId::new("text.doubleStrike").unwrap())
                .active
        );

        session
            .execute_command(CommandRequest::new(
                CommandId::new("text.letterSpacing").unwrap(),
                json!({ "twips": 40 }),
            ))
            .unwrap();
        session
            .execute_command(CommandRequest::new(
                CommandId::new("text.position").unwrap(),
                json!({ "twips": -60 }),
            ))
            .unwrap();
        let xml = String::from_utf8(serialize_ooxml_part(session.package().main_part()).unwrap())
            .unwrap();
        assert!(xml.contains("<w:smallCaps/>"), "missing smallCaps: {xml}");
        assert!(xml.contains("<w:dstrike/>"), "missing dstrike: {xml}");
        assert!(
            xml.contains(r#"<w:spacing w:val="40"/>"#),
            "missing spacing: {xml}"
        );
        assert!(
            xml.contains(r#"<w:position w:val="-6"/>"#),
            "missing position: {xml}"
        );

        for bad in [31_681, -31_681] {
            let err_ls = session
                .execute_command(CommandRequest::new(
                    CommandId::new("text.letterSpacing").unwrap(),
                    json!({ "twips": bad }),
                ))
                .expect_err("out-of-range letterSpacing must fail");
            assert!(matches!(err_ls, CommandError::BadRequest(_)));
            let err_pos = session
                .execute_command(CommandRequest::new(
                    CommandId::new("text.position").unwrap(),
                    json!({ "twips": bad }),
                ))
                .expect_err("out-of-range position must fail");
            assert!(matches!(err_pos, CommandError::BadRequest(_)));
        }
        let err_pt = session
            .execute_command(CommandRequest::new(
                CommandId::new("text.letterSpacing").unwrap(),
                json!({ "pt": 2000.0 }),
            ))
            .expect_err("out-of-range pt must fail");
        assert!(matches!(err_pt, CommandError::BadRequest(_)));
    }

    fn verify_pagination_roundtrip_and_undo(session: &mut EditorSession) {
        session
            .execute_command(CommandRequest::new(
                CommandId::new("paragraph.pagination").unwrap(),
                json!({
                    "widowControl": false,
                    "keepNext": true,
                    "keepLines": true,
                    "pageBreakBefore": true
                }),
            ))
            .unwrap();
        let xml_pag =
            String::from_utf8(serialize_ooxml_part(session.package().main_part()).unwrap())
                .unwrap();
        assert!(
            xml_pag.contains(r#"<w:widowControl w:val="0"/>"#),
            "got {xml_pag}"
        );
        assert!(xml_pag.contains("<w:keepNext/>"), "got {xml_pag}");
        assert!(xml_pag.contains("<w:keepLines/>"), "got {xml_pag}");
        assert!(xml_pag.contains("<w:pageBreakBefore/>"), "got {xml_pag}");

        session
            .execute_command(CommandRequest::new(
                CommandId::new("edit.undo").unwrap(),
                json!({}),
            ))
            .unwrap();
        let xml_undone =
            String::from_utf8(serialize_ooxml_part(session.package().main_part()).unwrap())
                .unwrap();
        assert!(!xml_undone.contains("<w:keepNext/>"));
        assert!(!xml_undone.contains("<w:keepLines/>"));
        assert!(!xml_undone.contains("<w:pageBreakBefore/>"));

        session
            .execute_command(CommandRequest::new(
                CommandId::new("edit.redo").unwrap(),
                json!({}),
            ))
            .unwrap();
        let xml_redone =
            String::from_utf8(serialize_ooxml_part(session.package().main_part()).unwrap())
                .unwrap();
        assert!(xml_redone.contains("<w:keepNext/>"));
        assert!(xml_redone.contains("<w:keepLines/>"));
        assert!(xml_redone.contains("<w:pageBreakBefore/>"));

        let err_empty_pag = session
            .execute_command(CommandRequest::new(
                CommandId::new("paragraph.pagination").unwrap(),
                json!({}),
            ))
            .expect_err("empty pagination must fail");
        assert!(matches!(err_empty_pag, CommandError::BadRequest(_)));
        session
            .execute_command(CommandRequest::new(
                CommandId::new("paragraph.pagination").unwrap(),
                json!({ "keepNext": false }),
            ))
            .unwrap();
        let xml_partial =
            String::from_utf8(serialize_ooxml_part(session.package().main_part()).unwrap())
                .unwrap();
        assert!(xml_partial.contains(r#"<w:keepNext w:val="0"/>"#));
        assert!(xml_partial.contains("<w:keepLines/>"));
    }

    fn verify_collapsed_pending_extended_props(
        session: &mut EditorSession,
        para_id: rocx_contracts::NodeId,
    ) {
        session
            .execute_command(CommandRequest::new(
                CommandId::new("text.letterSpacing").unwrap(),
                json!({}),
            ))
            .unwrap();
        session
            .execute_command(CommandRequest::new(
                CommandId::new("text.position").unwrap(),
                json!({}),
            ))
            .unwrap();
        session
            .set_selection(crate::selection::DocumentSelection::collapsed(
                rocx_store::StoryScope::Body,
                rocx_layout::CaretPosition {
                    part_id: session.package().main_part_id().clone(),
                    paragraph_id: para_id,
                    utf16_offset: 0,
                },
            ))
            .unwrap();
        session
            .execute_command(CommandRequest::new(
                CommandId::new("text.caps").unwrap(),
                json!({ "value": true }),
            ))
            .unwrap();
        assert!(
            session
                .can_execute(&CommandId::new("text.caps").unwrap())
                .active
        );
        session
            .execute_command(CommandRequest::new(
                CommandId::new("text.smallCaps").unwrap(),
                json!({ "value": true }),
            ))
            .unwrap();
        assert!(
            !session
                .can_execute(&CommandId::new("text.caps").unwrap())
                .active
        );
        assert!(
            session
                .can_execute(&CommandId::new("text.smallCaps").unwrap())
                .active
        );
        session
            .execute_command(CommandRequest::new(
                CommandId::new("text.doubleStrike").unwrap(),
                json!({ "value": true }),
            ))
            .unwrap();
        assert!(
            session
                .can_execute(&CommandId::new("text.doubleStrike").unwrap())
                .active
        );
    }

    #[test]
    fn extended_character_and_pagination_track_changes_roundtrip() {
        let mut tracked_session = EditorSession::new_blank(SessionConfig::default()).unwrap();
        tracked_session
            .execute_command(CommandRequest::new(
                CommandId::new("edit.insertText").unwrap(),
                json!({ "text": "Tracked" }),
            ))
            .unwrap();
        let t_part_id = tracked_session.package().main_part_id().clone();
        let t_para_id = super::collect_story_paragraphs(tracked_session.package().main_part())[0];
        tracked_session
            .set_selection(
                crate::selection::DocumentSelection::new(
                    rocx_store::StoryScope::Body,
                    rocx_layout::CaretPosition {
                        part_id: t_part_id.clone(),
                        paragraph_id: t_para_id,
                        utf16_offset: 0,
                    },
                    rocx_layout::CaretPosition {
                        part_id: t_part_id,
                        paragraph_id: t_para_id,
                        utf16_offset: 7,
                    },
                )
                .unwrap(),
            )
            .unwrap();
        tracked_session
            .execute_command(CommandRequest::new(
                CommandId::new("review.toggleTrackChanges").unwrap(),
                json!({ "enabled": true }),
            ))
            .unwrap();
        for (cmd, params) in [
            ("text.caps", json!({ "value": true })),
            ("text.doubleStrike", json!({ "value": true })),
            ("text.letterSpacing", json!({ "pt": 1.5 })),
            ("text.position", json!({ "pt": 2.5 })),
            (
                "paragraph.pagination",
                json!({ "keepNext": true, "widowControl": false }),
            ),
        ] {
            tracked_session
                .execute_command(CommandRequest::new(CommandId::new(cmd).unwrap(), params))
                .unwrap();
        }
        assert!(
            tracked_session
                .can_execute(&CommandId::new("text.caps").unwrap())
                .active
        );
        assert!(
            tracked_session
                .can_execute(&CommandId::new("text.doubleStrike").unwrap())
                .active
        );
        let tracked_xml =
            String::from_utf8(serialize_ooxml_part(tracked_session.package().main_part()).unwrap())
                .unwrap();
        assert!(tracked_xml.contains("<w:rPrChange"));
        assert!(tracked_xml.contains("<w:pPrChange"));
        rocx_store::validate_package_invariants(tracked_session.package())
            .expect("tracked docx invariants");
    }

    fn session_with_style_and_body(styles_inner: &str, body_inner: &str) -> EditorSession {
        let ct = format!(
            r#"<Types xmlns="{}"><Default Extension="rels" ContentType="{}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{}"/><Override PartName="/word/styles.xml" ContentType="{}"/></Types>"#,
            rocx_store::OPC_CONTENT_TYPES_NS,
            rocx_store::CONTENT_TYPE_RELS,
            rocx_store::CONTENT_TYPE_DOCUMENT_MAIN,
            rocx_store::CONTENT_TYPE_STYLES,
        );
        let root_rels = format!(
            r#"<Relationships xmlns="{}"><Relationship Id="rId1" Type="{}" Target="word/document.xml"/></Relationships>"#,
            rocx_store::OPC_RELS_NS,
            rocx_store::REL_TYPE_OFFICE_DOCUMENT,
        );
        let doc_rels = format!(
            r#"<Relationships xmlns="{}"><Relationship Id="rId1" Type="{}" Target="styles.xml"/></Relationships>"#,
            rocx_store::OPC_RELS_NS,
            rocx_store::REL_TYPE_STYLES,
        );
        let doc_xml = format!(
            r#"<w:document xmlns:w="{}"><w:body>{body_inner}</w:body></w:document>"#,
            rocx_store::WML_NS,
        );
        let styles_xml = format!(
            r#"<w:styles xmlns:w="{}">{styles_inner}</w:styles>"#,
            rocx_store::WML_NS,
        );
        let bytes = rocx_store::write_zip_deterministic(&[
            ("[Content_Types].xml".to_owned(), ct.as_bytes()),
            ("_rels/.rels".to_owned(), root_rels.as_bytes()),
            (
                "word/_rels/document.xml.rels".to_owned(),
                doc_rels.as_bytes(),
            ),
            ("word/document.xml".to_owned(), doc_xml.as_bytes()),
            ("word/styles.xml".to_owned(), styles_xml.as_bytes()),
        ])
        .unwrap();
        let (pkg, _) =
            rocx_store::OoxmlPackage::from_bytes(&bytes, &rocx_contracts::ResourceLimits::DEFAULT)
                .unwrap();
        EditorSession::from_package(pkg, None, SessionConfig::default()).unwrap()
    }

    #[test]
    fn extended_character_caps_mutual_exclusivity_under_style_inheritance() {
        let styles = r#"
            <w:style w:type="paragraph" w:styleId="SmallCapsStyle">
                <w:name w:val="SmallCapsStyle"/>
                <w:rPr><w:smallCaps/></w:rPr>
            </w:style>
            <w:style w:type="paragraph" w:styleId="CapsStyle">
                <w:name w:val="CapsStyle"/>
                <w:rPr><w:caps/></w:rPr>
            </w:style>
        "#;
        let body = r#"
            <w:p><w:pPr><w:pStyle w:val="SmallCapsStyle"/></w:pPr><w:r><w:rPr><w:smallCaps/></w:rPr><w:t>Both</w:t></w:r></w:p>
            <w:p><w:pPr><w:pStyle w:val="SmallCapsStyle"/></w:pPr><w:r><w:rPr><w:smallCaps w:val="0"/></w:rPr><w:t>Suppressed</w:t></w:r></w:p>
            <w:p><w:pPr><w:pStyle w:val="CapsStyle"/></w:pPr><w:r><w:rPr><w:caps/></w:rPr><w:t>SymBoth</w:t></w:r></w:p>
            <w:p><w:pPr><w:pStyle w:val="CapsStyle"/></w:pPr><w:r><w:rPr><w:caps w:val="0"/></w:rPr><w:t>SymSuppressed</w:t></w:r></w:p>
        "#;
        let mut session = session_with_style_and_body(styles, body);
        let part_id = session.package().main_part_id().clone();
        let paras = super::collect_story_paragraphs(session.package().main_part());

        // Case 1 & 2: Style sets smallCaps; run has direct <w:smallCaps/> or <w:smallCaps w:val="0"/>.
        for (idx, len) in [(0usize, 4u32), (1usize, 10u32)] {
            session
                .set_selection(
                    crate::selection::DocumentSelection::new(
                        rocx_store::StoryScope::Body,
                        rocx_layout::CaretPosition {
                            part_id: part_id.clone(),
                            paragraph_id: paras[idx],
                            utf16_offset: 0,
                        },
                        rocx_layout::CaretPosition {
                            part_id: part_id.clone(),
                            paragraph_id: paras[idx],
                            utf16_offset: len,
                        },
                    )
                    .unwrap(),
                )
                .unwrap();
            session
                .execute_command(CommandRequest::new(
                    CommandId::new("text.caps").unwrap(),
                    json!({ "value": true }),
                ))
                .unwrap();
            assert!(
                session
                    .can_execute(&CommandId::new("text.caps").unwrap())
                    .active,
                "para {idx}: caps should be active"
            );
            assert!(
                !session
                    .can_execute(&CommandId::new("text.smallCaps").unwrap())
                    .active,
                "para {idx}: smallCaps must be suppressed despite style inheritance"
            );
        }

        // Case 3 & 4 (symmetric): Style sets caps; run has direct <w:caps/> or <w:caps w:val="0"/>.
        for (idx, len) in [(2usize, 7u32), (3usize, 13u32)] {
            session
                .set_selection(
                    crate::selection::DocumentSelection::new(
                        rocx_store::StoryScope::Body,
                        rocx_layout::CaretPosition {
                            part_id: part_id.clone(),
                            paragraph_id: paras[idx],
                            utf16_offset: 0,
                        },
                        rocx_layout::CaretPosition {
                            part_id: part_id.clone(),
                            paragraph_id: paras[idx],
                            utf16_offset: len,
                        },
                    )
                    .unwrap(),
                )
                .unwrap();
            session
                .execute_command(CommandRequest::new(
                    CommandId::new("text.smallCaps").unwrap(),
                    json!({ "value": true }),
                ))
                .unwrap();
            assert!(
                session
                    .can_execute(&CommandId::new("text.smallCaps").unwrap())
                    .active,
                "para {idx}: smallCaps should be active"
            );
            assert!(
                !session
                    .can_execute(&CommandId::new("text.caps").unwrap())
                    .active,
                "para {idx}: caps must be suppressed despite style inheritance"
            );
        }
    }

    #[test]
    fn style_inherited_run_toggles_preserve_suppression_and_avoid_spurious_zero() {
        let styles = r#"
            <w:style w:type="paragraph" w:styleId="CapsPara">
                <w:name w:val="CapsPara"/>
                <w:rPr><w:caps/></w:rPr>
            </w:style>
            <w:style w:type="character" w:styleId="CharCaps">
                <w:name w:val="CharCaps"/>
                <w:rPr><w:caps/></w:rPr>
            </w:style>
        "#;
        let body = r#"
            <w:p><w:pPr><w:pStyle w:val="CapsPara"/></w:pPr><w:r><w:rPr><w:caps w:val="0"/></w:rPr><w:t>ParaSuppressed</w:t></w:r></w:p>
            <w:p><w:r><w:rPr><w:rStyle w:val="CharCaps"/><w:caps w:val="0"/></w:rPr><w:t>CharSuppressed</w:t></w:r></w:p>
            <w:p><w:r><w:rPr><w:smallCaps/></w:rPr><w:t>DirectSmallA</w:t></w:r></w:p>
            <w:p><w:r><w:rPr><w:smallCaps/></w:rPr><w:t>DirectSmallB</w:t></w:r></w:p>
            <w:p><w:r><w:t>Plain</w:t></w:r></w:p>
        "#;
        let mut session = session_with_style_and_body(styles, body);
        let part_id = session.package().main_part_id().clone();
        let paras = super::collect_story_paragraphs(session.package().main_part());

        // (a1) Paragraph style sets <w:caps/>, run has <w:caps w:val="0"/> -> text.caps { value: false } preserves caps = false.
        session
            .set_selection(
                crate::selection::DocumentSelection::new(
                    rocx_store::StoryScope::Body,
                    rocx_layout::CaretPosition {
                        part_id: part_id.clone(),
                        paragraph_id: paras[0],
                        utf16_offset: 0,
                    },
                    rocx_layout::CaretPosition {
                        part_id: part_id.clone(),
                        paragraph_id: paras[0],
                        utf16_offset: 14,
                    },
                )
                .unwrap(),
            )
            .unwrap();
        session
            .execute_command(CommandRequest::new(
                CommandId::new("text.caps").unwrap(),
                json!({ "value": false }),
            ))
            .unwrap();
        assert!(
            !session
                .can_execute(&CommandId::new("text.caps").unwrap())
                .active,
            "para 0: caps must stay false after confirming false"
        );

        // (a2) Character style <w:rStyle w:val="CharCaps"/> sets <w:caps/>, run has <w:caps w:val="0"/>.
        session
            .set_selection(
                crate::selection::DocumentSelection::new(
                    rocx_store::StoryScope::Body,
                    rocx_layout::CaretPosition {
                        part_id: part_id.clone(),
                        paragraph_id: paras[1],
                        utf16_offset: 0,
                    },
                    rocx_layout::CaretPosition {
                        part_id: part_id.clone(),
                        paragraph_id: paras[1],
                        utf16_offset: 14,
                    },
                )
                .unwrap(),
            )
            .unwrap();
        session
            .execute_command(CommandRequest::new(
                CommandId::new("text.caps").unwrap(),
                json!({ "value": false }),
            ))
            .unwrap();
        assert!(
            !session
                .can_execute(&CommandId::new("text.caps").unwrap())
                .active,
            "para 1 ranged: caps must stay false under rStyle"
        );

        // Collapsed caret on the <w:rStyle w:val="CharCaps"/> run with <w:caps w:val="0"/>:
        session
            .set_selection(crate::selection::DocumentSelection::collapsed(
                rocx_store::StoryScope::Body,
                rocx_layout::CaretPosition {
                    part_id: part_id.clone(),
                    paragraph_id: paras[1],
                    utf16_offset: 2,
                },
            ))
            .unwrap();
        session
            .execute_command(CommandRequest::new(
                CommandId::new("text.caps").unwrap(),
                json!({ "value": false }),
            ))
            .unwrap();
        let pending = session
            .pending_run_props()
            .expect("collapsed caret sets pending_run_props");
        assert!(
            pending.iter().any(|p| p.local_name == "caps"
                && p.attributes.get("val").map(String::as_str) == Some("0")),
            "collapsed caret under rStyle must preserve <w:caps w:val=\"0\"/>, got {pending:?}"
        );

        // (b) Direct-only <w:smallCaps/> without style:
        // Toggling text.caps removes <w:smallCaps/> cleanly without emitting <w:smallCaps w:val="0"/>.
        session
            .set_selection(
                crate::selection::DocumentSelection::new(
                    rocx_store::StoryScope::Body,
                    rocx_layout::CaretPosition {
                        part_id: part_id.clone(),
                        paragraph_id: paras[2],
                        utf16_offset: 0,
                    },
                    rocx_layout::CaretPosition {
                        part_id: part_id.clone(),
                        paragraph_id: paras[2],
                        utf16_offset: 12,
                    },
                )
                .unwrap(),
            )
            .unwrap();
        session
            .execute_command(CommandRequest::new(
                CommandId::new("text.caps").unwrap(),
                json!({}),
            ))
            .unwrap();
        let para2_el =
            super::find_element_in_part(session.package().main_part(), paras[2]).unwrap();
        let para2_xml = format!("{para2_el:?}");
        assert!(
            !para2_xml.contains("smallCaps"),
            "direct smallCaps must be removed cleanly without w:val=\"0\": {para2_xml}"
        );

        // Toggling text.smallCaps off on direct-only <w:smallCaps/> removes it without emitting w:val="0".
        session
            .set_selection(
                crate::selection::DocumentSelection::new(
                    rocx_store::StoryScope::Body,
                    rocx_layout::CaretPosition {
                        part_id: part_id.clone(),
                        paragraph_id: paras[3],
                        utf16_offset: 0,
                    },
                    rocx_layout::CaretPosition {
                        part_id: part_id.clone(),
                        paragraph_id: paras[3],
                        utf16_offset: 12,
                    },
                )
                .unwrap(),
            )
            .unwrap();
        session
            .execute_command(CommandRequest::new(
                CommandId::new("text.smallCaps").unwrap(),
                json!({}),
            ))
            .unwrap();
        let para3_el =
            super::find_element_in_part(session.package().main_part(), paras[3]).unwrap();
        let para3_xml = format!("{para3_el:?}");
        assert!(
            !para3_xml.contains("smallCaps"),
            "toggling off direct smallCaps must remove it cleanly without w:val=\"0\": {para3_xml}"
        );

        // (c) prop_bool_active treats "off" as false, and collapsed caret after style.apply sees CharCaps.
        assert!(!super::prop_bool_active(
            &[rocx_store::OoxmlProperty::val("caps", "off")],
            "caps"
        ));
        session
            .set_selection(crate::selection::DocumentSelection::collapsed(
                rocx_store::StoryScope::Body,
                rocx_layout::CaretPosition {
                    part_id: part_id.clone(),
                    paragraph_id: paras[4],
                    utf16_offset: 2,
                },
            ))
            .unwrap();
        session
            .execute_command(CommandRequest::new(
                CommandId::new("style.apply").unwrap(),
                json!({ "styleId": "CharCaps" }),
            ))
            .unwrap();
        assert!(
            session
                .can_execute(&CommandId::new("text.caps").unwrap())
                .active,
            "collapsed caret after style.apply(CharCaps) must report caps active"
        );
        session
            .execute_command(CommandRequest::new(
                CommandId::new("text.caps").unwrap(),
                json!({}),
            ))
            .unwrap();
        assert!(
            !session
                .can_execute(&CommandId::new("text.caps").unwrap())
                .active,
            "toggling text.caps after style.apply(CharCaps) must turn caps off"
        );
    }

    #[test]
    fn section_page_setup_extended_handles_simultaneous_gutter_and_margin_swaps_and_columns() {
        let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();

        // Start with wide gutter (7200) and normal 1in (1440) margins on 12240pt-wide Letter.
        session
            .execute_command(CommandRequest::new(
                CommandId::new("section.pageSetupExtended").unwrap(),
                json!({ "gutterTwips": 7200 }),
            ))
            .unwrap();

        // Simultaneous gutter decrease (7200 -> 0) + margin widen (1440 -> 5000 each) + columns + mirrorMargins.
        session
            .execute_command(CommandRequest::new(
                CommandId::new("section.pageSetupExtended").unwrap(),
                json!({
                    "pageWidthTwips": 12240,
                    "pageHeightTwips": 15840,
                    "orientation": "portrait",
                    "marginTopTwips": 1080,
                    "marginRightTwips": 5000,
                    "marginBottomTwips": 1080,
                    "marginLeftTwips": 5000,
                    "gutterTwips": 0,
                    "rtlGutter": true,
                    "mirrorMargins": true,
                    "verticalAlign": "center",
                    "columns": {
                        "count": 2,
                        "spaceTwips": 360,
                        "equalWidth": true,
                        "separator": true
                    }
                }),
            ))
            .expect("gutter decrease + margin widen must succeed atomically");

        let xml_a = String::from_utf8(serialize_ooxml_part(session.package().main_part()).unwrap())
            .unwrap();
        assert!(xml_a.contains(r#"w:left="5000""#), "{xml_a}");
        assert!(xml_a.contains(r#"w:right="5000""#), "{xml_a}");
        assert!(xml_a.contains(r#"w:gutter="0""#), "{xml_a}");
        assert!(xml_a.contains(r#"w:num="2""#), "{xml_a}");
        assert!(xml_a.contains(r#"w:sep="1""#), "{xml_a}");

        // Simultaneous gutter increase (0 -> 7200) + margin narrow (5000 -> 1440 each).
        session
            .execute_command(CommandRequest::new(
                CommandId::new("section.pageSetupExtended").unwrap(),
                json!({
                    "marginLeftTwips": 1440,
                    "marginRightTwips": 1440,
                    "gutterTwips": 7200,
                    "mirrorMargins": false,
                }),
            ))
            .expect("gutter increase + margin narrow must succeed atomically");

        let xml_b = String::from_utf8(serialize_ooxml_part(session.package().main_part()).unwrap())
            .unwrap();
        assert!(xml_b.contains(r#"w:left="1440""#), "{xml_b}");
        assert!(xml_b.contains(r#"w:right="1440""#), "{xml_b}");
        assert!(xml_b.contains(r#"w:gutter="7200""#), "{xml_b}");

        // Single undo restores the 5000/5000/0 state + mirrorMargins=true in one step.
        session
            .execute_command(CommandRequest::new(
                CommandId::new("edit.undo").unwrap(),
                json!({}),
            ))
            .unwrap();
        let xml_undo =
            String::from_utf8(serialize_ooxml_part(session.package().main_part()).unwrap())
                .unwrap();
        assert!(xml_undo.contains(r#"w:left="5000""#), "{xml_undo}");
        assert!(xml_undo.contains(r#"w:gutter="0""#), "{xml_undo}");

        // Invalid simultaneous margins + gutter >= page width must fail cleanly without mutating state.
        let err = session
            .execute_command(CommandRequest::new(
                CommandId::new("section.pageSetupExtended").unwrap(),
                json!({
                    "marginLeftTwips": 6000,
                    "marginRightTwips": 6000,
                    "gutterTwips": 1000,
                    "mirrorMargins": false,
                }),
            ))
            .expect_err("oversized margins + gutter must fail");
        assert!(matches!(err, CommandError::Rejected(_)));
        let xml_after_err =
            String::from_utf8(serialize_ooxml_part(session.package().main_part()).unwrap())
                .unwrap();
        assert!(
            xml_after_err.contains(r#"w:left="5000""#),
            "{xml_after_err}"
        );
        assert!(xml_after_err.contains(r#"w:gutter="0""#), "{xml_after_err}");
    }

    #[test]
    fn font_advanced_typography_commands_roundtrip() {
        use rocx_contracts::{
            FontVariationCoord, OpenTypeLigatures, OpenTypeNumForm, OpenTypeNumSpacing,
        };
        use rocx_fonts::FontCapabilities;
        use rocx_store::{
            OoxmlNode, ops::find_element_in_part, read_rpr_opentype, read_rpr_variations,
        };

        let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
        session
            .execute_command(CommandRequest::new(
                CommandId::new("edit.insertText").unwrap(),
                json!({ "text": "Typography" }),
            ))
            .expect("insert text");
        let pid = session.store().body().index().paragraphs()[0];
        session
            .execute_command(CommandRequest::new(
                CommandId::new("doc.setSelection").unwrap(),
                json!({ "nodeId": pid.0, "anchorOffset": 0, "focusOffset": 10 }),
            ))
            .expect("select text");

        // 1) font.capabilities inspects bundled Carlito.
        let cap_out = session
            .execute_command(CommandRequest::new(
                CommandId::new("font.capabilities").unwrap(),
                json!({ "family": "Carlito" }),
            ))
            .expect("font.capabilities succeeds");
        let caps: FontCapabilities =
            serde_json::from_value(cap_out.data).expect("deserialize FontCapabilities");
        assert_eq!(caps.family, "Carlito");
        assert!(caps.open_type_features.iter().any(|f| &f.tag == b"liga"));

        // 2) text.openType sets w14 features, charScalePct, and kerningMinPt.
        session
            .execute_command(CommandRequest::new(
                CommandId::new("text.openType").unwrap(),
                json!({
                    "ligatures": "standardContextual",
                    "numForm": "oldStyle",
                    "numSpacing": "tabular",
                    "contextualAlternates": true,
                    "stylisticSets": ["ss01", "ss04"],
                    "charScalePct": 120,
                    "kerningMinPt": 10.5
                }),
            ))
            .expect("text.openType succeeds");

        // 3) text.fontVariations sets axes and rejects invalid tags/counts.
        session
            .execute_command(CommandRequest::new(
                CommandId::new("text.fontVariations").unwrap(),
                json!({
                    "axes": [
                        { "tag": "wght", "value": 650.0 },
                        { "tag": "wdth", "value": 95.0 }
                    ]
                }),
            ))
            .expect("text.fontVariations succeeds");

        let para = find_element_in_part(session.package().main_part(), pid).unwrap();
        let rpr = para
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.is_wml("r"))
            .unwrap()
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.is_wml("rPr"))
            .unwrap();
        let ot = read_rpr_opentype(rpr);
        assert_eq!(ot.ligatures, Some(OpenTypeLigatures::StandardContextual));
        assert_eq!(ot.num_form, OpenTypeNumForm::OldStyle);
        assert_eq!(ot.num_spacing, OpenTypeNumSpacing::Tabular);
        assert_eq!(ot.contextual_alternates, Some(true));
        assert_eq!(ot.stylistic_sets, (1 << 0) | (1 << 3));
        assert_eq!(
            read_rpr_variations(rpr),
            vec![
                FontVariationCoord::new(*b"wght", 650.0).unwrap(),
                FontVariationCoord::new(*b"wdth", 95.0).unwrap(),
            ]
        );

        // Invalid inputs rejected cleanly.
        assert!(
            session
                .execute_command(CommandRequest::new(
                    CommandId::new("text.openType").unwrap(),
                    json!({ "charScalePct": 700 }),
                ))
                .is_err()
        );
        assert!(
            session
                .execute_command(CommandRequest::new(
                    CommandId::new("text.fontVariations").unwrap(),
                    json!({ "axes": [{ "tag": "bad", "value": 400.0 }] }),
                ))
                .is_err()
        );

        // Empty axes clears variable font coordinates.
        session
            .execute_command(CommandRequest::new(
                CommandId::new("text.fontVariations").unwrap(),
                json!({ "axes": [] }),
            ))
            .expect("clear axes");
        let para_cleared = find_element_in_part(session.package().main_part(), pid).unwrap();
        let rpr_cleared = para_cleared
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.is_wml("r"))
            .unwrap()
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.is_wml("rPr"))
            .unwrap();
        assert!(read_rpr_variations(rpr_cleared).is_empty());

        // Collapsed caret queues pending OpenType & variable axes onto subsequently typed text.
        session
            .execute_command(CommandRequest::new(
                CommandId::new("doc.setSelection").unwrap(),
                json!({ "nodeId": pid.0, "anchorOffset": 10, "focusOffset": 10 }),
            ))
            .unwrap();
        session
            .execute_command(CommandRequest::new(
                CommandId::new("text.openType").unwrap(),
                json!({ "ligatures": "historical", "charScalePct": 110 }),
            ))
            .expect("collapsed openType");
        session
            .execute_command(CommandRequest::new(
                CommandId::new("text.fontVariations").unwrap(),
                json!({ "axes": [{ "tag": "wght", "value": 550.0 }] }),
            ))
            .expect("collapsed variations");
        session
            .execute_command(CommandRequest::new(
                CommandId::new("edit.insertText").unwrap(),
                json!({ "text": "Tail" }),
            ))
            .expect("insert text with pending typography");
        let para_tail = find_element_in_part(session.package().main_part(), pid).unwrap();
        let last_rpr = para_tail
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .rfind(|e| e.is_wml("r"))
            .unwrap()
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.is_wml("rPr"))
            .unwrap();
        assert_eq!(
            read_rpr_opentype(last_rpr).ligatures,
            Some(OpenTypeLigatures::Historical)
        );
        assert_eq!(
            read_rpr_variations(last_rpr),
            vec![FontVariationCoord::new(*b"wght", 550.0).unwrap()]
        );

        // Tracked Changes blocks text.openType and text.fontVariations cleanly.
        session
            .execute_command(CommandRequest::new(
                CommandId::new("review.toggleTrackChanges").unwrap(),
                json!({ "enabled": true }),
            ))
            .expect("enable track changes");
        assert!(
            session
                .execute_command(CommandRequest::new(
                    CommandId::new("text.openType").unwrap(),
                    json!({ "ligatures": "none" }),
                ))
                .is_err()
        );
        assert!(
            session
                .execute_command(CommandRequest::new(
                    CommandId::new("text.fontVariations").unwrap(),
                    json!({ "axes": [] }),
                ))
                .is_err()
        );
    }

    #[test]
    fn drop_cap_command_and_dialog_validate_and_dispatch() {
        use crate::slots::{CLASSIC_MENUS, ClassicMenuItem, RIBBON_TABS, execute_slot, slot_state};
        use rocx_contracts::{DropCapMode, DropCapSpec, ResourceLimits};
        use rocx_store::{OoxmlPackage, WML_NS, read_drop_cap_spec, write_zip_deterministic};

        let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
        session
            .execute_command(CommandRequest::new(
                CommandId::new("edit.insertText").unwrap(),
                json!({ "text": "Drop cap paragraph" }),
            ))
            .unwrap();

        // Slot registered in Ribbon Insert tab & Classic Format menu.
        assert!(slot_state(&session, "insert.dropCap").enabled);
        let in_insert_ribbon = RIBBON_TABS
            .iter()
            .find(|t| t.id == "insert")
            .expect("insert tab")
            .groups
            .iter()
            .any(|g| g.slots.contains(&"insert.dropCap"));
        assert!(
            in_insert_ribbon,
            "insert.dropCap must be in Insert ribbon tab"
        );
        let in_format_classic = CLASSIC_MENUS
            .iter()
            .find(|m| m.id == "format")
            .expect("format classic menu")
            .items
            .iter()
            .any(|it| matches!(it, ClassicMenuItem::Slot("insert.dropCap")));
        assert!(
            in_format_classic,
            "insert.dropCap must be in Classic Format menu"
        );

        // Bounds validation rejects invalid payloads cleanly.
        for bad in [
            json!({}),
            json!({ "mode": "bogus" }),
            json!({ "mode": "dropped", "lines": 0 }),
            json!({ "mode": "dropped", "lines": 11 }),
            json!({ "mode": "dropped", "distancePt": -1.0 }),
            json!({ "mode": "dropped", "distancePt": 73.0 }),
            json!({ "mode": "dropped", "charCount": 0 }),
            json!({ "mode": "dropped", "charCount": 11 }),
            json!({ "mode": "dropped", "fontFamily": "" }),
        ] {
            assert!(
                session
                    .execute_command(CommandRequest::new(
                        CommandId::new("paragraph.dropCap").unwrap(),
                        bad.clone(),
                    ))
                    .is_err(),
                "expected invalid dropCap payload to reject: {bad}"
            );
        }

        // Valid execution via slot & command.
        execute_slot(
            &mut session,
            "insert.dropCap",
            Some(json!({
                "mode": "dropped",
                "lines": 3,
                "distancePt": 7.2,
                "charCount": 1,
                "fontFamily": "Georgia"
            })),
        )
        .expect("execute insert.dropCap slot");

        let paras = super::collect_story_paragraphs(session.package().main_part());
        assert_eq!(paras.len(), 2);
        let frame_el =
            super::find_element_in_part(session.package().main_part(), paras[0]).unwrap();
        assert_eq!(
            read_drop_cap_spec(frame_el),
            Some(DropCapSpec {
                mode: DropCapMode::Dropped,
                lines: 3,
                distance_twips: 144,
                char_count: 1,
                font_family: Some("Georgia".to_owned()),
            })
        );

        // Remove drop cap via command.
        session
            .execute_command(CommandRequest::new(
                CommandId::new("paragraph.dropCap").unwrap(),
                json!({ "mode": "none" }),
            ))
            .expect("remove dropCap");
        assert_eq!(
            super::collect_story_paragraphs(session.package().main_part()).len(),
            1
        );

        // Honors read-only protection.
        let ro_doc = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:document xmlns:w="{WML_NS}"><w:body><w:p><w:r><w:t>Locked doc</w:t></w:r></w:p></w:body></w:document>"#
        );
        let ro_settings = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:settings xmlns:w="{WML_NS}"><w:documentProtection w:edit="readOnly" w:enforcement="1"/></w:settings>"#
        );
        let ct = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="{}"><Default Extension="rels" ContentType="{}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{}"/><Override PartName="/word/settings.xml" ContentType="{}"/></Types>"#,
            rocx_store::OPC_CONTENT_TYPES_NS,
            rocx_store::CONTENT_TYPE_RELS,
            rocx_store::CONTENT_TYPE_DOCUMENT_MAIN,
            rocx_store::CONTENT_TYPE_SETTINGS
        );
        let root_rels = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{}"><Relationship Id="rId1" Type="{}" Target="word/document.xml"/></Relationships>"#,
            rocx_store::OPC_RELS_NS,
            rocx_store::REL_TYPE_OFFICE_DOCUMENT
        );
        let doc_rels = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{}"><Relationship Id="rId1" Type="{}" Target="settings.xml"/></Relationships>"#,
            rocx_store::OPC_RELS_NS,
            rocx_store::REL_TYPE_SETTINGS
        );
        let zip = write_zip_deterministic(&[
            ("[Content_Types].xml".to_owned(), ct.as_bytes()),
            ("_rels/.rels".to_owned(), root_rels.as_bytes()),
            (
                "word/_rels/document.xml.rels".to_owned(),
                doc_rels.as_bytes(),
            ),
            ("word/document.xml".to_owned(), ro_doc.as_bytes()),
            ("word/settings.xml".to_owned(), ro_settings.as_bytes()),
        ])
        .unwrap();
        let (ro_pkg, _) = OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT).unwrap();
        let mut ro_session =
            EditorSession::from_package(ro_pkg, None, SessionConfig::default()).unwrap();
        assert!(!slot_state(&ro_session, "insert.dropCap").enabled);
        assert!(
            ro_session
                .execute_command(CommandRequest::new(
                    CommandId::new("paragraph.dropCap").unwrap(),
                    json!({ "mode": "dropped", "lines": 3, "distancePt": 0.0, "charCount": 1 }),
                ))
                .is_err()
        );
    }

    #[test]
    fn doc_set_paragraph_composer_command_validates_and_respects_protection() {
        use rocx_contracts::{ParagraphComposerMode, ResourceLimits};
        use rocx_store::{OoxmlPackage, WML_NS, read_paragraph_composer, write_zip_deterministic};

        use crate::slots::{CLASSIC_MENUS, ClassicMenuItem, RIBBON_TABS, execute_slot, slot_state};

        let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
        assert_eq!(
            read_paragraph_composer(session.package()),
            ParagraphComposerMode::Greedy
        );
        let init_slot = slot_state(&session, "layout.paragraphComposer");
        assert!(init_slot.enabled);
        assert!(!init_slot.active);

        let in_layout_ribbon = RIBBON_TABS
            .iter()
            .find(|t| t.id == "layout")
            .expect("layout tab")
            .groups
            .iter()
            .any(|g| g.slots.contains(&"layout.paragraphComposer"));
        assert!(
            in_layout_ribbon,
            "layout.paragraphComposer must be in Layout ribbon tab"
        );
        let in_format_menu = CLASSIC_MENUS
            .iter()
            .find(|m| m.id == "format")
            .expect("format menu")
            .items
            .iter()
            .any(|it| matches!(it, ClassicMenuItem::Slot("layout.paragraphComposer")));
        assert!(
            in_format_menu,
            "layout.paragraphComposer must be in Classic Format menu"
        );

        // Invalid tokens reject cleanly.
        for bad in [
            json!({ "mode": "bogus" }),
            json!({ "mode": 123 }),
            json!({ "mode": null }),
            json!({ "mode": "multiLine", "extra": true }),
        ] {
            assert!(
                session
                    .execute_command(CommandRequest::new(
                        CommandId::new("doc.setParagraphComposer").unwrap(),
                        bad.clone(),
                    ))
                    .is_err(),
                "expected invalid payload to reject: {bad}"
            );
        }

        // Command sets MultiLine and toggles back via slot.
        session
            .execute_command(CommandRequest::new(
                CommandId::new("doc.setParagraphComposer").unwrap(),
                json!({ "mode": "multiLine" }),
            ))
            .expect("set multiLine");
        assert_eq!(
            read_paragraph_composer(session.package()),
            ParagraphComposerMode::MultiLine
        );
        assert!(slot_state(&session, "layout.paragraphComposer").active);

        execute_slot(&mut session, "layout.paragraphComposer", None)
            .expect("toggle composer slot to greedy");
        assert_eq!(
            read_paragraph_composer(session.package()),
            ParagraphComposerMode::Greedy
        );
        assert!(!slot_state(&session, "layout.paragraphComposer").active);

        execute_slot(&mut session, "layout.paragraphComposer", None)
            .expect("toggle composer slot back to multiLine");
        assert_eq!(
            read_paragraph_composer(session.package()),
            ParagraphComposerMode::MultiLine
        );
        assert!(slot_state(&session, "layout.paragraphComposer").active);

        // Honors ReadOnly protection.
        let ro_doc = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:document xmlns:w="{WML_NS}"><w:body><w:p><w:r><w:t>Locked</w:t></w:r></w:p></w:body></w:document>"#
        );
        let ro_settings = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:settings xmlns:w="{WML_NS}"><w:documentProtection w:edit="readOnly" w:enforcement="1"/></w:settings>"#
        );
        let ct = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="{}"><Default Extension="rels" ContentType="{}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{}"/><Override PartName="/word/settings.xml" ContentType="{}"/></Types>"#,
            rocx_store::OPC_CONTENT_TYPES_NS,
            rocx_store::CONTENT_TYPE_RELS,
            rocx_store::CONTENT_TYPE_DOCUMENT_MAIN,
            rocx_store::CONTENT_TYPE_SETTINGS
        );
        let root_rels = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{}"><Relationship Id="rId1" Type="{}" Target="word/document.xml"/></Relationships>"#,
            rocx_store::OPC_RELS_NS,
            rocx_store::REL_TYPE_OFFICE_DOCUMENT
        );
        let doc_rels = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{}"><Relationship Id="rId1" Type="{}" Target="settings.xml"/></Relationships>"#,
            rocx_store::OPC_RELS_NS,
            rocx_store::REL_TYPE_SETTINGS
        );
        let zip = write_zip_deterministic(&[
            ("[Content_Types].xml".to_owned(), ct.as_bytes()),
            ("_rels/.rels".to_owned(), root_rels.as_bytes()),
            (
                "word/_rels/document.xml.rels".to_owned(),
                doc_rels.as_bytes(),
            ),
            ("word/document.xml".to_owned(), ro_doc.as_bytes()),
            ("word/settings.xml".to_owned(), ro_settings.as_bytes()),
        ])
        .unwrap();
        let (ro_pkg, _) = OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT).unwrap();
        let mut ro_session =
            EditorSession::from_package(ro_pkg, None, SessionConfig::default()).unwrap();
        assert!(!slot_state(&ro_session, "layout.paragraphComposer").enabled);
        assert!(
            ro_session
                .execute_command(CommandRequest::new(
                    CommandId::new("doc.setParagraphComposer").unwrap(),
                    json!({ "mode": "multiLine" }),
                ))
                .is_err()
        );
    }

    #[test]
    fn clear_formatting_clears_opentype_variations_empty_mark_and_pending_state() {
        use rocx_contracts::{FontVariationCoord, OpenTypeFeatureSettings, ResourceLimits};
        use rocx_store::{
            MC_NS, OoxmlNode, OoxmlPackage, ROCX_EXT_NS, W14_NS, WML_NS, ops::find_element_in_part,
            read_rpr_opentype, read_rpr_variations, validate_package_invariants,
            write_zip_deterministic,
        };

        // (a) Non-collapsed selection with w14:* + rocx:fontVars + w:w + w:kern + bold.
        let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
        session
            .execute_command(CommandRequest::new(
                CommandId::new("edit.insertText").unwrap(),
                json!({ "text": "Styled" }),
            ))
            .expect("insert text");
        let pid = session.store().body().index().paragraphs()[0];
        session
            .execute_command(CommandRequest::new(
                CommandId::new("doc.setSelection").unwrap(),
                json!({ "nodeId": pid.0, "anchorOffset": 0, "focusOffset": 6 }),
            ))
            .expect("select text");
        session
            .execute_command(CommandRequest::new(
                CommandId::new("text.bold").unwrap(),
                json!({ "value": true }),
            ))
            .expect("bold");
        session
            .execute_command(CommandRequest::new(
                CommandId::new("text.openType").unwrap(),
                json!({
                    "ligatures": "standardContextual",
                    "numForm": "oldStyle",
                    "numSpacing": "tabular",
                    "contextualAlternates": true,
                    "stylisticSets": ["ss01", "ss04"],
                    "charScalePct": 120,
                    "kerningMinPt": 10.5
                }),
            ))
            .expect("openType");
        session
            .execute_command(CommandRequest::new(
                CommandId::new("text.fontVariations").unwrap(),
                json!({ "axes": [{ "tag": "wght", "value": 650.0 }] }),
            ))
            .expect("variations");

        session
            .execute_command(CommandRequest::new(
                CommandId::new("text.clearFormatting").unwrap(),
                json!({}),
            ))
            .expect("clearFormatting on range");

        let para = find_element_in_part(session.package().main_part(), pid).unwrap();
        let run = para
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.is_wml("r"))
            .unwrap();
        let rpr = run
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.is_wml("rPr"));
        assert!(
            rpr.is_none_or(|el| {
                read_rpr_opentype(el) == OpenTypeFeatureSettings::default()
                    && read_rpr_variations(el).is_empty()
                    && el.children.is_empty()
            }),
            "expected all OpenType, variation, and D8 props cleared, got: {rpr:?}"
        );
        validate_package_invariants(session.package()).expect("valid package after range clear");

        // (b) Collapsed caret resets pending_run_opentype and pending_run_variations.
        session
            .execute_command(CommandRequest::new(
                CommandId::new("doc.setSelection").unwrap(),
                json!({ "nodeId": pid.0, "anchorOffset": 6, "focusOffset": 6 }),
            ))
            .expect("collapse at end");
        session
            .execute_command(CommandRequest::new(
                CommandId::new("text.openType").unwrap(),
                json!({ "ligatures": "historical" }),
            ))
            .expect("pending openType");
        session
            .execute_command(CommandRequest::new(
                CommandId::new("text.fontVariations").unwrap(),
                json!({ "axes": [{ "tag": "wght", "value": 550.0 }] }),
            ))
            .expect("pending variations");
        assert!(session.pending_run_opentype().is_some());
        assert_eq!(
            session.pending_run_variations(),
            Some(&[FontVariationCoord::new(*b"wght", 550.0).unwrap()][..])
        );
        session
            .execute_command(CommandRequest::new(
                CommandId::new("text.clearFormatting").unwrap(),
                json!({}),
            ))
            .expect("clearFormatting at collapsed caret");
        assert!(session.pending_run_props().is_none());
        assert!(session.pending_run_opentype().is_none());
        assert!(session.pending_run_variations().is_none());

        // (c) Empty paragraph mark with <w:pPr><w:rPr> carrying w14:* and rocx:fontVars.
        let doc_xml = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:document xmlns:w="{WML_NS}" xmlns:mc="{MC_NS}" xmlns:w14="{W14_NS}" xmlns:rocx="{ROCX_EXT_NS}" mc:Ignorable="w14 rocx">
  <w:body>
    <w:p>
      <w:pPr>
        <w:rPr>
          <w:b/>
          <w:w w:val="120"/>
          <w14:ligatures w14:val="standard"/>
          <w14:cntxtAlts w14:val="1"/>
          <rocx:fontVars><rocx:axis tag="wght" val="700"/></rocx:fontVars>
        </w:rPr>
      </w:pPr>
    </w:p>
  </w:body>
</w:document>"#
        );
        let ct = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="{}"><Default Extension="rels" ContentType="{}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{}"/></Types>"#,
            rocx_store::OPC_CONTENT_TYPES_NS,
            rocx_store::CONTENT_TYPE_RELS,
            rocx_store::CONTENT_TYPE_DOCUMENT_MAIN
        );
        let root_rels = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{}"><Relationship Id="rId1" Type="{}" Target="word/document.xml"/></Relationships>"#,
            rocx_store::OPC_RELS_NS,
            rocx_store::REL_TYPE_OFFICE_DOCUMENT
        );
        let zip = write_zip_deterministic(&[
            ("[Content_Types].xml".to_owned(), ct.as_bytes()),
            ("_rels/.rels".to_owned(), root_rels.as_bytes()),
            ("word/document.xml".to_owned(), doc_xml.as_bytes()),
        ])
        .unwrap();
        let (pkg, _) = OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT).unwrap();
        let mut empty_session =
            EditorSession::from_package(pkg, None, SessionConfig::default()).unwrap();
        let empty_pid = empty_session.store().body().index().paragraphs()[0];
        empty_session
            .execute_command(CommandRequest::new(
                CommandId::new("text.clearFormatting").unwrap(),
                json!({}),
            ))
            .expect("clearFormatting on empty paragraph mark");
        let empty_para =
            find_element_in_part(empty_session.package().main_part(), empty_pid).unwrap();
        let mark_rpr = empty_para
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.is_wml("pPr"))
            .and_then(|ppr| {
                ppr.children
                    .iter()
                    .filter_map(OoxmlNode::as_element)
                    .find(|e| e.is_wml("rPr"))
            });
        assert!(
            mark_rpr.is_none_or(|el| {
                read_rpr_opentype(el) == OpenTypeFeatureSettings::default()
                    && read_rpr_variations(el).is_empty()
                    && el.children.is_empty()
            }),
            "expected empty paragraph mark rPr typography cleared, got: {mark_rpr:?}"
        );
        validate_package_invariants(empty_session.package())
            .expect("valid package after empty paragraph mark clear");
    }

    #[test]
    fn line_numbers_paint_and_command_round_trip() {
        use crate::slots::{RIBBON_TABS, execute_slot, slot_descriptor};
        use rocx_contracts::{LineNumberRestart, LineNumberingSpec};
        use rocx_store::{
            OoxmlNode, StoryScope, TransactionOptions, TreeDocOp,
            ops::{find_element_in_part, read_section_line_numbering},
            validate_package_invariants,
        };

        let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
        let p0 = session.store().body().index().paragraphs()[0];
        let part_id = session.package().main_part_id().clone();
        session
            .transact_story(
                StoryScope::Body,
                [TreeDocOp::InsertText {
                    paragraph_id: p0,
                    offset: 0,
                    text: "Line numbered paragraph".to_owned(),
                }],
                TransactionOptions::interactive(),
            )
            .unwrap();

        // Slot registered in Layout -> Page Setup Ribbon group.
        assert!(slot_descriptor("layout.lineNumbers").is_some());
        let layout_tab = RIBBON_TABS.iter().find(|t| t.id == "layout").unwrap();
        let page_setup_grp = layout_tab
            .groups
            .iter()
            .find(|g| g.id == "layout.pageSetup")
            .unwrap();
        assert!(page_setup_grp.slots.contains(&"layout.lineNumbers"));

        // Execute layout.lineNumbers via slot & command across modes.
        assert!(
            execute_slot(
                &mut session,
                "layout.lineNumbers",
                Some(json!("continuous"))
            )
            .unwrap()
            .changed
        );
        assert_eq!(
            read_section_line_numbering(session.package(), Some(p0)),
            Some(LineNumberingSpec {
                count_by: 1,
                start: 1,
                distance_twips: None,
                restart: LineNumberRestart::Continuous,
            })
        );

        session
            .execute_command(CommandRequest::new(
                CommandId::new("layout.lineNumbers").unwrap(),
                json!({
                    "mode": "restartSection",
                    "start": 5,
                    "countBy": 2,
                    "distanceTwips": 360
                }),
            ))
            .unwrap();
        assert_eq!(
            read_section_line_numbering(session.package(), Some(p0)),
            Some(LineNumberingSpec {
                count_by: 2,
                start: 5,
                distance_twips: Some(360),
                restart: LineNumberRestart::NewSection,
            })
        );

        // Execute paragraph.suppressLineNumbers true -> false.
        session
            .execute_command(CommandRequest::new(
                CommandId::new("paragraph.suppressLineNumbers").unwrap(),
                json!({ "suppress": true }),
            ))
            .unwrap();
        let cascade1 = super::build_cascade(&session);
        let p0_el = find_element_in_part(session.package().part(&part_id).unwrap(), p0).unwrap();
        let p0_ppr = p0_el
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.is_wml("pPr"));
        assert!(
            cascade1
                .resolve_paragraph(None, p0_ppr.map(std::sync::Arc::as_ref), None)
                .suppress_line_numbers()
        );

        session
            .execute_command(CommandRequest::new(
                CommandId::new("paragraph.suppressLineNumbers").unwrap(),
                json!({ "suppress": false }),
            ))
            .unwrap();
        let cascade2 = super::build_cascade(&session);
        let p0_el2 = find_element_in_part(session.package().part(&part_id).unwrap(), p0).unwrap();
        let p0_ppr2 = p0_el2
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.is_wml("pPr"));
        assert!(
            !cascade2
                .resolve_paragraph(None, p0_ppr2.map(std::sync::Arc::as_ref), None)
                .suppress_line_numbers()
        );

        // Turn off line numbering via mode="none".
        execute_slot(&mut session, "layout.lineNumbers", Some(json!("none"))).unwrap();
        assert_eq!(
            read_section_line_numbering(session.package(), Some(p0)),
            None
        );
        validate_package_invariants(session.package()).expect("valid package");
    }

    #[test]
    fn suppress_line_numbers_preserves_existing_paragraph_d8_properties() {
        use rocx_store::{OoxmlNode, ops::find_element_in_part, validate_package_invariants};

        let styles = r#"
            <w:style w:type="paragraph" w:default="1" w:styleId="Normal">
                <w:name w:val="Normal"/>
            </w:style>
            <w:style w:type="paragraph" w:styleId="KeepHeading">
                <w:name w:val="KeepHeading"/>
                <w:basedOn w:val="Normal"/>
            </w:style>
        "#;
        let body = r#"
            <w:p>
                <w:pPr>
                    <w:pStyle w:val="KeepHeading"/>
                    <w:keepNext/>
                    <w:spacing w:before="240" w:after="120"/>
                    <w:jc w:val="center"/>
                </w:pPr>
                <w:r><w:t>Formatted paragraph</w:t></w:r>
            </w:p>
        "#;
        let mut session = session_with_style_and_body(styles, body);
        let p0 = super::collect_story_paragraphs(session.package().main_part())[0];

        let assert_props_intact = |sess: &EditorSession| {
            let para = find_element_in_part(sess.package().main_part(), p0).unwrap();
            let ppr = para
                .children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .find(|e| e.is_wml("pPr"))
                .expect("pPr must exist");
            let child_attr = |local: &str, attr: &str| {
                ppr.children
                    .iter()
                    .filter_map(OoxmlNode::as_element)
                    .find(|e| e.is_wml(local))
                    .and_then(|e| e.wml_attr(attr))
                    .map(str::to_owned)
            };
            let has_child = |local: &str| {
                ppr.children
                    .iter()
                    .filter_map(OoxmlNode::as_element)
                    .any(|e| e.is_wml(local))
            };
            assert_eq!(child_attr("pStyle", "val").as_deref(), Some("KeepHeading"));
            assert_eq!(child_attr("jc", "val").as_deref(), Some("center"));
            assert_eq!(child_attr("spacing", "before").as_deref(), Some("240"));
            assert_eq!(child_attr("spacing", "after").as_deref(), Some("120"));
            assert!(has_child("keepNext"), "keepNext must be preserved");
        };

        assert_props_intact(&session);

        session
            .execute_command(CommandRequest::new(
                CommandId::new("paragraph.suppressLineNumbers").unwrap(),
                json!({ "suppress": true }),
            ))
            .unwrap();
        assert_props_intact(&session);
        assert!(
            session
                .can_execute(&CommandId::new("paragraph.suppressLineNumbers").unwrap())
                .active
        );

        session
            .execute_command(CommandRequest::new(
                CommandId::new("paragraph.suppressLineNumbers").unwrap(),
                json!({ "suppress": false }),
            ))
            .unwrap();
        assert_props_intact(&session);
        assert!(
            !session
                .can_execute(&CommandId::new("paragraph.suppressLineNumbers").unwrap())
                .active
        );
        let xml = String::from_utf8(serialize_ooxml_part(session.package().main_part()).unwrap())
            .unwrap();
        assert!(!xml.contains("suppressLineNumbers"));

        // Undo restores suppression while preserving D8 props; redo clears again.
        session
            .execute_command(CommandRequest::new(
                CommandId::new("edit.undo").unwrap(),
                json!({}),
            ))
            .unwrap();
        assert_props_intact(&session);
        assert!(
            session
                .can_execute(&CommandId::new("paragraph.suppressLineNumbers").unwrap())
                .active
        );

        session
            .execute_command(CommandRequest::new(
                CommandId::new("edit.redo").unwrap(),
                json!({}),
            ))
            .unwrap();
        assert_props_intact(&session);
        assert!(
            !session
                .can_execute(&CommandId::new("paragraph.suppressLineNumbers").unwrap())
                .active
        );
        validate_package_invariants(session.package()).expect("valid package");
    }

    #[test]
    fn suppress_line_numbers_overrides_inherited_style_and_re_suppresses() {
        use rocx_store::validate_package_invariants;

        let styles = r#"
            <w:style w:type="paragraph" w:default="1" w:styleId="Normal">
                <w:name w:val="Normal"/>
            </w:style>
            <w:style w:type="paragraph" w:styleId="NoLineNums">
                <w:name w:val="NoLineNums"/>
                <w:basedOn w:val="Normal"/>
                <w:pPr><w:suppressLineNumbers/></w:pPr>
            </w:style>
        "#;
        let body = r#"
            <w:p>
                <w:pPr>
                    <w:pStyle w:val="NoLineNums"/>
                    <w:jc w:val="right"/>
                </w:pPr>
                <w:r><w:t>Styled line</w:t></w:r>
            </w:p>
            <w:sectPr>
                <w:lnNumType w:countBy="1" w:start="1" w:restart="newPage"/>
                <w:pgSz w:w="12240" w:h="15840"/>
                <w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/>
            </w:sectPr>
        "#;
        let mut session = session_with_style_and_body(styles, body);

        // Inherited suppression starts active; layout omits line numbers.
        assert!(
            session
                .can_execute(&CommandId::new("paragraph.suppressLineNumbers").unwrap())
                .active
        );
        let initial_layout = session.ensure_layout().expect("initial layout");
        assert!(initial_layout.pages[0].line_numbers.is_empty());

        // Un-suppressing emits <w:suppressLineNumbers w:val="0"/> and layout emits line 1.
        session
            .execute_command(CommandRequest::new(
                CommandId::new("paragraph.suppressLineNumbers").unwrap(),
                json!({ "suppress": false }),
            ))
            .unwrap();
        let xml_unsuppressed =
            String::from_utf8(serialize_ooxml_part(session.package().main_part()).unwrap())
                .unwrap();
        assert!(
            xml_unsuppressed.contains(r#"<w:suppressLineNumbers w:val="0"/>"#),
            "expected explicit override, got: {xml_unsuppressed}"
        );
        assert!(xml_unsuppressed.contains(r#"<w:pStyle w:val="NoLineNums"/>"#));
        assert!(xml_unsuppressed.contains(r#"<w:jc w:val="right"/>"#));
        assert!(
            !session
                .can_execute(&CommandId::new("paragraph.suppressLineNumbers").unwrap())
                .active
        );
        let unsuppressed_layout = session.ensure_layout().expect("unsuppressed layout");
        let nums: Vec<u32> = unsuppressed_layout.pages[0]
            .line_numbers
            .iter()
            .map(|n| n.number)
            .collect();
        assert_eq!(nums, vec![1]);

        // Toggling without explicit param re-suppresses and omits line numbers again.
        session
            .execute_command(CommandRequest::new(
                CommandId::new("paragraph.suppressLineNumbers").unwrap(),
                json!({}),
            ))
            .unwrap();
        assert!(
            session
                .can_execute(&CommandId::new("paragraph.suppressLineNumbers").unwrap())
                .active
        );
        let re_suppressed_layout = session.ensure_layout().expect("re-suppressed layout");
        assert!(re_suppressed_layout.pages[0].line_numbers.is_empty());
        let xml_resuppressed =
            String::from_utf8(serialize_ooxml_part(session.package().main_part()).unwrap())
                .unwrap();
        assert!(xml_resuppressed.contains(r#"<w:pStyle w:val="NoLineNums"/>"#));
        assert!(xml_resuppressed.contains(r#"<w:jc w:val="right"/>"#));
        validate_package_invariants(session.package()).expect("valid package");
    }

    #[test]
    fn suppress_line_numbers_records_ppr_change_under_track_changes() {
        use rocx_store::{
            OoxmlProperty, StoryScope, TransactionOptions, TreeDocOp, validate_package_invariants,
        };

        let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
        let p0 = super::collect_story_paragraphs(session.package().main_part())[0];
        session
            .transact_story(
                StoryScope::Body,
                [
                    TreeDocOp::InsertText {
                        paragraph_id: p0,
                        offset: 0,
                        text: "Tracked line".to_owned(),
                    },
                    TreeDocOp::SetParagraphProperties {
                        paragraph_id: p0,
                        properties: vec![
                            OoxmlProperty::val("jc", "center"),
                            OoxmlProperty::flag("keepNext"),
                        ],
                        suppress_line_numbers: None,
                        suppress_auto_hyphens: None,
                    },
                ],
                TransactionOptions::interactive(),
            )
            .unwrap();

        session
            .execute_command(CommandRequest::new(
                CommandId::new("review.toggleTrackChanges").unwrap(),
                json!({ "enabled": true }),
            ))
            .unwrap();

        session
            .execute_command(CommandRequest::new(
                CommandId::new("paragraph.suppressLineNumbers").unwrap(),
                json!({ "suppress": true }),
            ))
            .unwrap();
        let xml_tracked =
            String::from_utf8(serialize_ooxml_part(session.package().main_part()).unwrap())
                .unwrap();
        assert!(
            xml_tracked.contains("<w:pPrChange"),
            "expected <w:pPrChange> under Track Changes, got: {xml_tracked}"
        );
        assert!(xml_tracked.contains("<w:suppressLineNumbers/>"));
        assert!(xml_tracked.contains(r#"<w:jc w:val="center"/>"#));
        assert!(xml_tracked.contains("<w:keepNext/>"));
        assert!(
            session
                .can_execute(&CommandId::new("paragraph.suppressLineNumbers").unwrap())
                .active
        );

        session
            .execute_command(CommandRequest::new(
                CommandId::new("paragraph.suppressLineNumbers").unwrap(),
                json!({ "suppress": false }),
            ))
            .unwrap();
        let xml_cleared =
            String::from_utf8(serialize_ooxml_part(session.package().main_part()).unwrap())
                .unwrap();
        assert!(xml_cleared.contains("<w:pPrChange"));
        assert!(xml_cleared.contains(r#"<w:jc w:val="center"/>"#));
        assert!(xml_cleared.contains("<w:keepNext/>"));
        assert!(
            !session
                .can_execute(&CommandId::new("paragraph.suppressLineNumbers").unwrap())
                .active
        );
        let para_after_clear =
            rocx_store::ops::find_element_in_part(session.package().main_part(), p0).unwrap();
        let ppr_after_clear = para_after_clear
            .children
            .iter()
            .filter_map(rocx_store::OoxmlNode::as_element)
            .find(|e| e.is_wml("pPr"))
            .unwrap();
        assert!(
            !ppr_after_clear
                .children
                .iter()
                .filter_map(rocx_store::OoxmlNode::as_element)
                .any(|e| e.is_wml("suppressLineNumbers"))
        );
        assert!(
            ppr_after_clear
                .children
                .iter()
                .filter_map(rocx_store::OoxmlNode::as_element)
                .any(|e| e.is_wml("pPrChange"))
        );

        session
            .execute_command(CommandRequest::new(
                CommandId::new("edit.undo").unwrap(),
                json!({}),
            ))
            .unwrap();
        assert!(
            session
                .can_execute(&CommandId::new("paragraph.suppressLineNumbers").unwrap())
                .active
        );
        session
            .execute_command(CommandRequest::new(
                CommandId::new("edit.redo").unwrap(),
                json!({}),
            ))
            .unwrap();
        assert!(
            !session
                .can_execute(&CommandId::new("paragraph.suppressLineNumbers").unwrap())
                .active
        );
        validate_package_invariants(session.package()).expect("valid package");
    }

    #[test]
    fn list_restart_and_continue_enablement_transitions() {
        use rocx_layout::CaretPosition;
        use rocx_store::{
            DocumentProtectionEdit, LifecycleOp, MultilevelListSpec, StoryScope, TransactionOptions,
        };

        use crate::DocumentSelection;

        let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
        let restart_cmd = CommandId::new("list.restartNumbering").unwrap();
        let continue_cmd = CommandId::new("list.continueNumbering").unwrap();

        // Plain paragraph: both restart and continue are disabled.
        assert!(!session.can_execute(&restart_cmd).enabled);
        assert!(!session.can_execute(&continue_cmd).enabled);

        // Insert 3 paragraphs: p0 (list), p1 (break), p2 (list).
        session
            .execute_command(CommandRequest::new(
                CommandId::new("edit.insertText").unwrap(),
                json!({ "text": "Item 1" }),
            ))
            .unwrap();
        session
            .execute_command(CommandRequest::new(
                CommandId::new("edit.splitParagraph").unwrap(),
                json!({}),
            ))
            .unwrap();
        session
            .execute_command(CommandRequest::new(
                CommandId::new("edit.insertText").unwrap(),
                json!({ "text": "Break" }),
            ))
            .unwrap();
        session
            .execute_command(CommandRequest::new(
                CommandId::new("edit.splitParagraph").unwrap(),
                json!({}),
            ))
            .unwrap();
        session
            .execute_command(CommandRequest::new(
                CommandId::new("edit.insertText").unwrap(),
                json!({ "text": "Item 2" }),
            ))
            .unwrap();

        let p0 = session.store().body().index().paragraphs()[0];
        let p1 = session.store().body().index().paragraphs()[1];
        let p2 = session.store().body().index().paragraphs()[2];
        let part_id = session.package().main_part_id().clone();

        // Apply multilevel list to p0 and p2 via lifecycle op so p0 is first and p2 has preceding p0.
        session
            .apply_lifecycle_op(
                &LifecycleOp::DefineMultilevelList {
                    spec: MultilevelListSpec::preset("decimalOutline").unwrap(),
                    apply_to_paragraphs: vec![p0, p2],
                    initial_level: 0,
                },
                TransactionOptions::interactive(),
            )
            .unwrap();

        // Caret on p0: restart enabled, continue disabled (no preceding matching list).
        session
            .set_selection(DocumentSelection::collapsed(
                StoryScope::Body,
                CaretPosition {
                    part_id: part_id.clone(),
                    paragraph_id: p0,
                    utf16_offset: 0,
                },
            ))
            .unwrap();
        assert!(session.can_execute(&restart_cmd).enabled);
        assert!(!session.can_execute(&continue_cmd).enabled);

        // Caret on p1 (non-list break): both disabled.
        session
            .set_selection(DocumentSelection::collapsed(
                StoryScope::Body,
                CaretPosition {
                    part_id: part_id.clone(),
                    paragraph_id: p1,
                    utf16_offset: 0,
                },
            ))
            .unwrap();
        assert!(!session.can_execute(&restart_cmd).enabled);
        assert!(!session.can_execute(&continue_cmd).enabled);

        // Caret on p2: both restart and continue enabled (p0 precedes p2 with same abstractNumId).
        session
            .set_selection(DocumentSelection::collapsed(
                StoryScope::Body,
                CaretPosition {
                    part_id: part_id.clone(),
                    paragraph_id: p2,
                    utf16_offset: 0,
                },
            ))
            .unwrap();
        assert!(session.can_execute(&restart_cmd).enabled);
        assert!(session.can_execute(&continue_cmd).enabled);

        // Read-only protection disables both.
        session
            .apply_lifecycle_op(
                &LifecycleOp::SetDocumentProtection {
                    edit: DocumentProtectionEdit::ReadOnly,
                    enforced: true,
                    formatting_restrictions: None,
                },
                TransactionOptions::interactive(),
            )
            .unwrap();
        assert!(!session.can_execute(&restart_cmd).enabled);
        assert!(!session.can_execute(&continue_cmd).enabled);
    }

    #[test]
    fn m19_paragraph_suppress_auto_hyphens_and_format_round_trip() {
        use rocx_store::{StoreRejection, validate_package_invariants};

        let styles = r#"
            <w:style w:type="paragraph" w:default="1" w:styleId="Normal">
                <w:name w:val="Normal"/>
            </w:style>
            <w:style w:type="paragraph" w:styleId="HyphenOff">
                <w:name w:val="HyphenOff"/>
                <w:basedOn w:val="Normal"/>
                <w:pPr><w:suppressAutoHyphens/></w:pPr>
            </w:style>
        "#;
        let body = r#"
            <w:p>
                <w:pPr><w:pStyle w:val="HyphenOff"/></w:pPr>
                <w:r><w:t>Antidisestablishmentarianism</w:t></w:r>
            </w:p>
            <w:sectPr/>
        "#;
        let mut session = session_with_style_and_body(styles, body);

        let sup_cmd = CommandId::new("paragraph.suppressAutoHyphens").unwrap();
        assert!(session.can_execute(&sup_cmd).active);

        // Parameterless toggle turns inherited suppressAutoHyphens off (<w:suppressAutoHyphens w:val="0"/>).
        session
            .execute_command(CommandRequest::new(sup_cmd.clone(), json!({})))
            .expect("toggle off");
        assert!(!session.can_execute(&sup_cmd).active);
        let xml_off =
            String::from_utf8(serialize_ooxml_part(session.package().main_part()).unwrap())
                .unwrap();
        assert!(xml_off.contains(r#"<w:suppressAutoHyphens w:val="0"/>"#));

        // Undo / redo round-trip.
        session
            .execute_command(CommandRequest::new(
                CommandId::new("edit.undo").unwrap(),
                json!({}),
            ))
            .unwrap();
        assert!(session.can_execute(&sup_cmd).active);
        session
            .execute_command(CommandRequest::new(
                CommandId::new("edit.redo").unwrap(),
                json!({}),
            ))
            .unwrap();
        assert!(!session.can_execute(&sup_cmd).active);

        // paragraph.format applies alignment, pagination flags, contextualSpacing, suppressLineNumbers, and suppressAutoHyphens together.
        let fmt_cmd = CommandId::new("paragraph.format").unwrap();
        assert!(
            session
                .execute_command(CommandRequest::new(fmt_cmd.clone(), json!({})))
                .is_err()
        );
        assert!(
            session
                .execute_command(CommandRequest::new(
                    fmt_cmd.clone(),
                    json!({ "align": "diagonal" })
                ))
                .is_err()
        );
        session
            .execute_command(CommandRequest::new(
                fmt_cmd.clone(),
                json!({
                    "align": "justify",
                    "widowControl": true,
                    "keepNext": true,
                    "keepLines": true,
                    "pageBreakBefore": false,
                    "contextualSpacing": true,
                    "suppressLineNumbers": true,
                    "suppressAutoHyphens": true
                }),
            ))
            .expect("paragraph.format");
        let xml_fmt =
            String::from_utf8(serialize_ooxml_part(session.package().main_part()).unwrap())
                .unwrap();
        assert!(xml_fmt.contains(r#"<w:jc w:val="both"/>"#));
        assert!(xml_fmt.contains("<w:keepNext/>"));
        assert!(xml_fmt.contains("<w:suppressLineNumbers/>"));
        assert!(xml_fmt.contains("<w:suppressAutoHyphens/>"));

        // Track Changes cleanly rejects suppressAutoHyphens rather than silently dropping it.
        session
            .execute_command(CommandRequest::new(
                CommandId::new("review.toggleTrackChanges").unwrap(),
                json!({ "enabled": true }),
            ))
            .unwrap();
        assert!(!session.can_execute(&sup_cmd).enabled);
        assert_eq!(
            session.can_execute(&sup_cmd).reason_key,
            Some("disabledReason.trackedOnly")
        );
        assert!(matches!(
            session.execute_command(CommandRequest::new(sup_cmd, json!({ "suppress": false }))),
            Err(CommandError::Rejected(
                StoreRejection::TrackedChangesUnsupported
            ))
        ));
        assert!(matches!(
            session.execute_command(CommandRequest::new(
                fmt_cmd,
                json!({ "suppressAutoHyphens": false })
            )),
            Err(CommandError::Rejected(
                StoreRejection::TrackedChangesUnsupported
            ))
        ));

        validate_package_invariants(session.package()).expect("valid package");
    }

    #[test]
    fn paragraph_format_sets_outline_level_and_bidi() {
        let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
        let fmt_cmd = CommandId::new("paragraph.format").unwrap();
        session
            .execute_command(CommandRequest::new(
                fmt_cmd.clone(),
                json!({ "outlineLevel": 2, "bidi": true }),
            ))
            .expect("set outlineLevel and bidi");
        let xml = String::from_utf8(serialize_ooxml_part(session.package().main_part()).unwrap())
            .unwrap();
        assert!(xml.contains(r#"<w:outlineLvl w:val="2"/>"#));
        assert!(xml.contains("<w:bidi/>"));

        // Passing 9 or null clears outlineLvl cleanly.
        session
            .execute_command(CommandRequest::new(
                fmt_cmd,
                json!({ "outlineLevel": 9, "bidi": false }),
            ))
            .expect("clear outlineLevel and bidi");
        let cleared_xml =
            String::from_utf8(serialize_ooxml_part(session.package().main_part()).unwrap())
                .unwrap();
        assert!(!cleared_xml.contains("outlineLvl"));
        assert!(cleared_xml.contains(r#"<w:bidi w:val="0"/>"#));
    }

    #[test]
    fn format_emphasis_mark_and_ruby_commands_with_undo() {
        use rocx_store::validate_package_invariants;
        let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
        let part_id = session.package().main_part_id().clone();
        let pid = session.selection().focus().paragraph_id;
        session
            .execute_command(CommandRequest::new(
                CommandId::new("edit.insertText").unwrap(),
                json!({ "text": "東京タワー" }),
            ))
            .expect("insert base text");
        session
            .set_selection(
                crate::selection::DocumentSelection::new(
                    rocx_store::StoryScope::Body,
                    rocx_layout::CaretPosition {
                        part_id: part_id.clone(),
                        paragraph_id: pid,
                        utf16_offset: 0,
                    },
                    rocx_layout::CaretPosition {
                        part_id: part_id.clone(),
                        paragraph_id: pid,
                        utf16_offset: 2,
                    },
                )
                .unwrap(),
            )
            .expect("select 東京");

        let em_cmd = CommandId::new("format.emphasisMark").unwrap();
        session
            .execute_command(CommandRequest::new(em_cmd.clone(), json!({ "mark": "dot" })))
            .expect("set dot emphasisMark");
        let xml_em =
            String::from_utf8(serialize_ooxml_part(session.package().main_part()).unwrap())
                .unwrap();
        assert!(xml_em.contains(r#"<w:em w:val="dot"/>"#));

        assert!(session.execute_command(CommandRequest::new(em_cmd.clone(), json!({ "mark": "bogus" }))).is_err());

        let ruby_cmd = CommandId::new("format.ruby").unwrap();
        session
            .execute_command(CommandRequest::new(
                ruby_cmd.clone(),
                json!({
                    "rubyText": "とうきょう",
                    "align": "distributeSpace",
                    "hps": 10,
                    "hpsRaise": 18,
                    "hpsBaseText": 20,
                    "lid": "ja-JP"
                }),
            ))
            .expect("insert ruby from selection");
        let xml_ruby =
            String::from_utf8(serialize_ooxml_part(session.package().main_part()).unwrap())
                .unwrap();
        assert!(xml_ruby.contains("<w:ruby>"));
        assert!(xml_ruby.contains("とうきょう"));
        assert!(xml_ruby.contains("東京"));

        // Collapse caret onto ruby atom (offset 0) -> update then remove without passing explicit rubyNodeId!
        session
            .set_selection(crate::selection::DocumentSelection::collapsed(
                rocx_store::StoryScope::Body,
                rocx_layout::CaretPosition {
                    part_id,
                    paragraph_id: pid,
                    utf16_offset: 0,
                },
            ))
            .expect("caret at ruby");
        session
            .execute_command(CommandRequest::new(
                ruby_cmd.clone(),
                json!({
                    "action": "update",
                    "rubyText": "トウキョウ",
                    "align": "center"
                }),
            ))
            .expect("update ruby at caret");
        let xml_updated =
            String::from_utf8(serialize_ooxml_part(session.package().main_part()).unwrap())
                .unwrap();
        assert!(xml_updated.contains("トウキョウ"));
        assert!(xml_updated.contains(r#"<w:rubyAlign w:val="center"/>"#));

        session
            .execute_command(CommandRequest::new(ruby_cmd.clone(), json!({ "action": "remove" })))
            .expect("remove ruby at caret");
        let xml_removed =
            String::from_utf8(serialize_ooxml_part(session.package().main_part()).unwrap())
                .unwrap();
        assert!(!xml_removed.contains("<w:ruby>"));
        assert!(xml_removed.contains("東京"));

        // Undo remove restores ruby.
        session
            .execute_command(CommandRequest::new(
                CommandId::new("edit.undo").unwrap(),
                json!({}),
            ))
            .expect("undo remove");
        let xml_undone =
            String::from_utf8(serialize_ooxml_part(session.package().main_part()).unwrap())
                .unwrap();
        assert!(xml_undone.contains("<w:ruby>"));

        // Collapsed emphasis mark queues pending run props for next typed text.
        session
            .execute_command(CommandRequest::new(em_cmd, json!({ "mark": "circle" })))
            .expect("pending circle");
        session
            .execute_command(CommandRequest::new(
                CommandId::new("edit.insertText").unwrap(),
                json!({ "text": "Z" }),
            ))
            .expect("insert Z with pending em");
        let xml_pending =
            String::from_utf8(serialize_ooxml_part(session.package().main_part()).unwrap())
                .unwrap();
        assert!(xml_pending.contains(r#"<w:em w:val="circle"/>"#));

        // Invalid ruby parameters reject cleanly.
        assert!(
            session
                .execute_command(CommandRequest::new(
                    ruby_cmd,
                    json!({ "rubyText": "x", "align": "badAlign" }),
                ))
                .is_err()
        );
        validate_package_invariants(session.package()).expect("valid package");
    }

    #[test]
    fn formatting_utf16_offsets_and_ruby_lookup_handle_unit_atoms_after_ruby() {
        use rocx_contracts::ResourceLimits;
        use rocx_store::{
            CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, OPC_CONTENT_TYPES_NS, OPC_RELS_NS,
            OoxmlPackage, REL_TYPE_OFFICE_DOCUMENT, WML_NS, validate_package_invariants,
            write_zip_deterministic,
        };
        let doc_xml = format!(
            r#"<w:document xmlns:w="{WML_NS}">
                <w:body>
                    <w:p>
                        <w:r><w:t>A</w:t><w:softHyphen/><w:footnoteReference w:id="1"/></w:r>
                        <w:r>
                            <w:ruby>
                                <w:rubyPr><w:rubyAlign w:val="center"/><w:hps w:val="10"/><w:hpsRaise w:val="18"/><w:hpsBaseText w:val="20"/><w:lid w:val="ja-JP"/></w:rubyPr>
                                <w:rt><w:r><w:t>かん</w:t></w:r></w:rt>
                                <w:rubyBase><w:r><w:t>漢</w:t></w:r></w:rubyBase>
                            </w:ruby>
                        </w:r>
                        <w:r><w:t>Tail</w:t></w:r>
                    </w:p>
                    <w:sectPr/>
                </w:body>
            </w:document>"#
        );
        let ct = format!(
            r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/></Types>"#
        );
        let rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
        );
        let bytes = write_zip_deterministic(&[
            ("[Content_Types].xml".to_owned(), ct.as_bytes()),
            ("_rels/.rels".to_owned(), rels.as_bytes()),
            ("word/document.xml".to_owned(), doc_xml.as_bytes()),
        ])
        .unwrap();
        let (pkg, _) = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).unwrap();
        let mut session = EditorSession::from_package(pkg, None, SessionConfig::default())
            .expect("session");
        let pid = session.store().body().index().paragraphs()[0];
        let part_id = session.package().main_part().part_id.clone();

        // Offsets: 0='A', 1=softHyphen, 2=footnoteReference, 3=ruby, 4..8="Tail".
        session
            .set_selection(
                crate::selection::DocumentSelection::new(
                    rocx_store::StoryScope::Body,
                    rocx_layout::CaretPosition {
                        part_id: part_id.clone(),
                        paragraph_id: pid,
                        utf16_offset: 4,
                    },
                    rocx_layout::CaretPosition {
                        part_id: part_id.clone(),
                        paragraph_id: pid,
                        utf16_offset: 8,
                    },
                )
                .unwrap(),
            )
            .expect("select Tail after ruby");
        session
            .execute_command(CommandRequest::new(
                CommandId::new("text.bold").unwrap(),
                json!({ "value": true }),
            ))
            .expect("bold Tail");
        let bold_xml =
            String::from_utf8(serialize_ooxml_part(session.package().main_part()).unwrap())
                .unwrap();
        assert_eq!(bold_xml.matches("<w:b/>").count(), 1);
        assert!(bold_xml.contains("<w:b/></w:rPr><w:t>Tail</w:t>"));

        // Caret at offset 3 (preceded by softHyphen and footnoteReference) resolves ruby cleanly.
        session
            .set_selection(crate::selection::DocumentSelection::collapsed(
                rocx_store::StoryScope::Body,
                rocx_layout::CaretPosition {
                    part_id,
                    paragraph_id: pid,
                    utf16_offset: 3,
                },
            ))
            .expect("caret at ruby after softHyphen and footnoteReference");
        session
            .execute_command(CommandRequest::new(
                CommandId::new("format.ruby").unwrap(),
                json!({ "action": "update", "rubyText": "カン" }),
            ))
            .expect("update ruby after softHyphen and footnoteReference");
        let updated_xml =
            String::from_utf8(serialize_ooxml_part(session.package().main_part()).unwrap())
                .unwrap();
        assert!(updated_xml.contains("カン"));
        validate_package_invariants(session.package()).expect("valid package");
    }
}
