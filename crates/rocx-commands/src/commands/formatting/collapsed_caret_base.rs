use super::{
    BTreeMap, CommandError, DocumentProtectionEdit, EditorSession, LifecycleOp, Map, OoxmlProperty,
    OpenTypeCommandPatch, OpenTypeFeatureSettings, OpenTypeLigatures, OpenTypeNumForm,
    OpenTypeNumSpacing, OrderedSelection, ParagraphComposerMode, RunPropTarget, StoryScope,
    TransactionOptions, UnderlineStyle, Value, apply_run_transform, body_anchor_paragraph,
    build_cascade, check_selection_editable, collect_story_paragraphs, enabled_state,
    extract_paragraph_num_pr, find_element_in_part, is_run_target_active, json,
    list_numbering_definitions, localized_disabled, obj_or_empty, opt_bool, opt_f64, opt_i32,
    opt_str, parse_opt_signed_twips, read_document_protection, read_paragraph_composer,
    read_rpr_opentype, read_section_line_numbering, read_tracking_settings, reject_unknown_keys,
    remove_props, req_str, resolve_para_with_cascade, run_elem_at_offset, story_part, u32_to_usize,
    validate_underline_val,
};

pub(super) fn can_set_paragraph_composer(session: &EditorSession) -> super::super::CanExecuteState {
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

pub(super) fn exec_doc_set_paragraph_composer(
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

pub(super) fn can_format_text(session: &EditorSession) -> super::super::CanExecuteState {
    if let Some(reason_key) = check_selection_editable(session) {
        return localized_disabled(session, reason_key);
    }
    enabled_state(false)
}

pub(super) fn can_text_bold(session: &EditorSession) -> super::super::CanExecuteState {
    can_toggle_run(session, RunPropTarget::Bold)
}

pub(super) fn can_text_italic(session: &EditorSession) -> super::super::CanExecuteState {
    can_toggle_run(session, RunPropTarget::Italic)
}

pub(super) fn can_text_underline(session: &EditorSession) -> super::super::CanExecuteState {
    can_toggle_run(session, RunPropTarget::Underline)
}

pub(super) fn can_text_strike(session: &EditorSession) -> super::super::CanExecuteState {
    can_toggle_run(session, RunPropTarget::Strike)
}

pub(super) fn can_text_double_strike(session: &EditorSession) -> super::super::CanExecuteState {
    can_toggle_run(session, RunPropTarget::DoubleStrike)
}

pub(super) fn can_text_caps(session: &EditorSession) -> super::super::CanExecuteState {
    can_toggle_run(session, RunPropTarget::Caps)
}

pub(super) fn can_text_small_caps(session: &EditorSession) -> super::super::CanExecuteState {
    can_toggle_run(session, RunPropTarget::SmallCaps)
}

pub(super) fn can_text_subscript(session: &EditorSession) -> super::super::CanExecuteState {
    can_toggle_run(session, RunPropTarget::Subscript)
}

pub(super) fn can_text_superscript(session: &EditorSession) -> super::super::CanExecuteState {
    can_toggle_run(session, RunPropTarget::Superscript)
}

pub(super) fn can_toggle_run(
    session: &EditorSession,
    target: RunPropTarget,
) -> super::super::CanExecuteState {
    if let Some(reason_key) = check_selection_editable(session) {
        return localized_disabled(session, reason_key);
    }
    let active = is_run_target_active(session, target);
    enabled_state(active)
}

pub(super) fn can_list_toggle(session: &EditorSession) -> super::super::CanExecuteState {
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

pub(super) fn can_list_level_up(session: &EditorSession) -> super::super::CanExecuteState {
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

pub(super) fn can_list_level_down(session: &EditorSession) -> super::super::CanExecuteState {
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

pub(super) fn active_paragraph_num_id(session: &EditorSession) -> Option<String> {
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

pub(super) fn can_restart_numbering(session: &EditorSession) -> super::super::CanExecuteState {
    if let Some(reason_key) = check_selection_editable(session) {
        return localized_disabled(session, reason_key);
    }
    if active_paragraph_num_id(session).is_some() {
        enabled_state(false)
    } else {
        localized_disabled(session, "disabledReason.unavailable")
    }
}

pub(super) fn has_preceding_matching_list(session: &EditorSession, current_num_id: &str) -> bool {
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

pub(super) fn can_continue_numbering(session: &EditorSession) -> super::super::CanExecuteState {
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

pub(super) fn can_list_styles(_session: &EditorSession) -> super::super::CanExecuteState {
    enabled_state(false)
}

pub(super) fn can_contextual_spacing(session: &EditorSession) -> super::super::CanExecuteState {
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

pub(super) fn can_section_break(session: &EditorSession) -> super::super::CanExecuteState {
    if !matches!(session.selection().story(), StoryScope::Body) {
        return localized_disabled(session, "disabledReason.bodyOnlySectionBreak");
    }
    can_format_text(session)
}

pub(super) fn can_line_numbers(session: &EditorSession) -> super::super::CanExecuteState {
    if let Some(reason_key) = check_selection_editable(session) {
        return localized_disabled(session, reason_key);
    }
    let active =
        read_section_line_numbering(session.package(), body_anchor_paragraph(session)).is_some();
    enabled_state(active)
}

pub(super) fn can_suppress_line_numbers(session: &EditorSession) -> super::super::CanExecuteState {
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

pub(super) fn can_suppress_auto_hyphens(session: &EditorSession) -> super::super::CanExecuteState {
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

pub(super) fn exec_text_bold(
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

pub(super) fn exec_text_italic(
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

pub(super) fn exec_text_underline(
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

pub(super) fn exec_text_strike(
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

pub(super) fn exec_text_double_strike(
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

pub(super) fn exec_text_caps(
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

pub(super) fn exec_text_small_caps(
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

pub(super) fn set_on_off_run_prop(
    props: &mut Vec<OoxmlProperty>,
    name: &str,
    desired: bool,
    inherited: bool,
) {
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

pub(super) fn clear_mutually_exclusive_caps(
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

pub(super) fn exec_text_letter_spacing(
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

pub(super) fn exec_text_position(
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

pub(super) fn parse_ligatures_opt(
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

pub(super) fn parse_num_form_opt(
    map: &Map<String, Value>,
) -> Result<Option<OpenTypeNumForm>, CommandError> {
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

pub(super) fn parse_num_spacing_opt(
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

pub(super) fn parse_stylistic_sets_item(item: &Value) -> Result<u32, CommandError> {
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

pub(super) fn parse_stylistic_sets_opt(
    map: &Map<String, Value>,
) -> Result<Option<u32>, CommandError> {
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

pub(super) fn parse_char_scale_pct_opt(
    map: &Map<String, Value>,
) -> Result<Option<Option<u16>>, CommandError> {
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

pub(super) fn parse_kerning_min_opt(
    map: &Map<String, Value>,
) -> Result<Option<Option<u32>>, CommandError> {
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

pub(super) fn parse_open_type_patch(params: &Value) -> Result<OpenTypeCommandPatch, CommandError> {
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

pub(super) fn apply_scale_kern_props(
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

pub(super) fn collapsed_caret_base_opentype(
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
