use super::{
    BTreeSet, CaretPosition, CommandError, DocumentSelection, DropCapMode, DropCapSpec,
    EditorSession, LifecycleOp, ListKind, MAX_TAB_STOPS_PER_PARAGRAPH, Map,
    MultilevelListLevelSpec, MultilevelListSpec, NodeId, OoxmlProperty, StoreRejection, StoryScope,
    TabAlignment, TabLeader, TabStopWrite, TransactionOptions, TreeDocOp, Value,
    apply_paragraph_transform, build_cascade, choose_num_id_for_kind, collect_story_paragraphs,
    extract_paragraph_num_pr, find_element_in_part, json, list_numbering_definitions,
    localized_reason, obj_or_empty, opt_bool, opt_f64, opt_i32, opt_str, opt_u32,
    project_final_paragraph_text, reject_unknown_keys, remove_props, req_str,
    resolve_para_with_cascade, selected_paragraphs, story_part, story_part_and_id,
    validate_hex_rgb,
};

pub(super) fn parse_drop_cap_params(map: &Map<String, Value>) -> Result<DropCapSpec, CommandError> {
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

pub(super) fn clamp_drop_cap_caret_after_tx(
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

pub(super) fn exec_paragraph_drop_cap(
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

pub(super) fn exec_paragraph_shading(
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

pub(super) fn exec_paragraph_list_toggle(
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

pub(super) fn exec_paragraph_list_level_up(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let _ = obj_or_empty(params)?;
    shift_list_level(session, -1)
}

pub(super) fn exec_paragraph_list_level_down(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let _ = obj_or_empty(params)?;
    shift_list_level(session, 1)
}

pub(super) fn shift_list_level(
    session: &mut EditorSession,
    delta: i8,
) -> Result<(bool, Value), CommandError> {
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

pub(super) fn parse_level_spec_from_json(
    raw: &Value,
) -> Result<MultilevelListLevelSpec, CommandError> {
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

pub(super) fn parse_multilevel_spec_from_map(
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

pub(super) fn exec_define_multilevel_common(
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

pub(super) fn exec_list_multilevel(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    exec_define_multilevel_common(session, params, "decimalOutline", true)
}

pub(super) fn exec_list_chapter_numbering(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    exec_define_multilevel_common(session, params, "headingChapter", false)
}

pub(super) fn exec_set_list_value_common(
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

pub(super) fn exec_list_restart_numbering(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let start_value = opt_u32(map, "startAt")?
        .or(opt_u32(map, "startValue")?)
        .unwrap_or(1);
    exec_set_list_value_common(session, true, start_value)
}

pub(super) fn exec_list_continue_numbering(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let _ = obj_or_empty(params)?;
    exec_set_list_value_common(session, false, 0)
}

pub(super) fn exec_list_set_numbering_value(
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

pub(super) fn exec_list_list_styles(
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

pub(super) fn exec_paragraph_contextual_spacing(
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

pub(super) fn exec_paragraph_pagination(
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

pub(super) fn exec_paragraph_tabs(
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

pub(super) fn parse_tab_stops(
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

pub(in super::super) fn parse_tab_stops_array(
    arr: &[Value],
) -> Result<Vec<TabStopWrite>, CommandError> {
    if arr.len() > MAX_TAB_STOPS_PER_PARAGRAPH {
        return Err(CommandError::BadRequest(format!(
            "too many tab stops (max {MAX_TAB_STOPS_PER_PARAGRAPH})"
        )));
    }
    arr.iter().map(parse_single_tab_stop).collect()
}

pub(super) fn parse_single_tab_stop(value: &Value) -> Result<TabStopWrite, CommandError> {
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

pub(super) fn parse_i32_array(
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
