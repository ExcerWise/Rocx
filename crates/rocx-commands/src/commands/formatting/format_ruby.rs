use super::{
    BTreeMap, BTreeSet, CommandError, EditorSession, EmphasisMark, FontVariationCoord,
    MAX_TWIPS_SIGNED, MAX_VARIATION_AXES, Map, NodeId, NodeKind, OoxmlElement, OoxmlNode,
    OoxmlProperty, OpenTypeCommandPatch, OpenTypeFeatureSettings, OrderedSelection, RubyAlign,
    RubySpec, RunPropTarget, StoryScope, TransactionOptions, TreeDocOp, Value, VerticalAlign,
    apply_paragraph_transform, apply_run_transform, apply_scale_kern_props,
    collapsed_caret_base_opentype, find_element_in_part, is_run_target_active, is_unit_atom_elem,
    is_xml_safe, json, obj_or_empty, opt_bool, opt_f64, opt_i32, opt_str, opt_u32,
    parse_open_type_patch, parse_opt_signed_twips, parse_opt_twips, parse_paragraph_border_edges,
    project_final_paragraph_text, read_rpr_opentype, reject_unknown_keys, remove_props, req_str,
    run_slices_in_range, selected_paragraphs, selected_run_ranges, story_part, u32_to_usize,
    validate_hex_or_auto, validate_highlight_name,
};

pub(super) fn build_open_type_ops_for_selection(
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

pub(super) fn exec_text_open_type(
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

pub(super) fn parse_variation_axes_param(
    params: &Value,
) -> Result<Vec<FontVariationCoord>, CommandError> {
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

pub(super) fn exec_text_font_variations(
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

pub(super) fn parse_emphasis_mark_param(raw: &str) -> Result<EmphasisMark, CommandError> {
    EmphasisMark::from_wml(raw)
        .ok_or_else(|| CommandError::BadRequest(format!("invalid emphasis mark `{raw}`")))
}

pub(super) fn exec_format_emphasis_mark(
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

pub(super) fn parse_ruby_align_param(raw: &str) -> Result<RubyAlign, CommandError> {
    RubyAlign::from_wml(raw)
        .ok_or_else(|| CommandError::BadRequest(format!("invalid rubyAlign `{raw}`")))
}

pub(super) fn utf16_slice(text: &str, start_u16: usize, end_u16: usize) -> String {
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

pub(super) fn find_ruby_node_near_offset(
    elem: &OoxmlElement,
    target_u16: usize,
    cursor: &mut usize,
) -> Option<NodeId> {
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

pub(super) fn parse_ruby_spec_from_map(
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

pub(super) fn resolve_ruby_target_node_id(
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
    find_ruby_node_near_offset(para, caret_final, &mut cursor)
        .ok_or_else(|| CommandError::BadRequest("no `<w:ruby>` element found at caret".to_owned()))
}

pub(super) fn exec_format_ruby(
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
    let start =
        session.projected_to_final_caret(&story, pid, u32_to_usize(ordered.start.utf16_offset));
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

pub(super) fn exec_text_subscript(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let desired = opt_bool(map, "value")?
        .unwrap_or_else(|| !is_run_target_active(session, RunPropTarget::Subscript));
    apply_vert_align(session, desired, "subscript")
}

pub(super) fn exec_text_superscript(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let desired = opt_bool(map, "value")?
        .unwrap_or_else(|| !is_run_target_active(session, RunPropTarget::Superscript));
    apply_vert_align(session, desired, "superscript")
}

pub(super) fn apply_vert_align(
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

pub(super) fn exec_text_color(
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

pub(super) fn exec_text_highlight(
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

pub(super) fn exec_text_font_family(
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

pub(super) fn parse_font_size_str_pt(raw: &str) -> Result<f64, CommandError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(CommandError::BadRequest(
            "font size string must not be empty".to_owned(),
        ));
    }
    let unit_start = trimmed
        .rfind(|c: char| !c.is_ascii_alphabetic())
        .map_or(trimmed.len(), |idx| idx + 1);
    let num_part = trimmed[..unit_start].trim().replace(',', ".");
    let unit_part = trimmed[unit_start..].trim().to_ascii_lowercase();
    let val = num_part
        .parse::<f64>()
        .map_err(|_| CommandError::BadRequest(format!("invalid font size `{trimmed}`")))?;
    if !val.is_finite() {
        return Err(CommandError::BadRequest(
            "font size must be finite".to_owned(),
        ));
    }
    let factor = match unit_part.as_str() {
        "" | "pt" | "pts" | "point" | "points" => 1.0,
        "px" | "pixel" | "pixels" => 72.0 / 96.0,
        "cm" | "centimeter" | "centimeters" | "centimetre" | "centimetres" => 72.0 / 2.54,
        "mm" | "millimeter" | "millimeters" | "millimetre" | "millimetres" => 72.0 / 25.4,
        "in" | "inch" | "inches" => 72.0,
        "pc" | "pica" | "picas" => 12.0,
        "twip" | "twips" | "dxa" => 0.05,
        other => {
            return Err(CommandError::BadRequest(format!(
                "unsupported font size unit `{other}`"
            )));
        }
    };
    let pt = val * factor;
    if !pt.is_finite() || !(1.0 - 1e-2..=1638.0 + 1e-2).contains(&pt) {
        return Err(CommandError::BadRequest(
            "font size must be within 1.0..=1638.0 pt".to_owned(),
        ));
    }
    Ok(pt.clamp(1.0, 1638.0))
}

fn opt_font_size_value_pt(
    map: &Map<String, Value>,
    key: &str,
) -> Result<Option<f64>, CommandError> {
    match map.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Number(n)) => {
            let v = n
                .as_f64()
                .ok_or_else(|| CommandError::BadRequest(format!("invalid numeric `{key}`")))?;
            Ok(Some(v))
        }
        Some(Value::String(s)) => parse_font_size_str_pt(s).map(Some),
        Some(_) => Err(CommandError::BadRequest(format!(
            "`{key}` must be a number or unit string"
        ))),
    }
}

pub(super) fn exec_text_font_size(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let raw_pt = match opt_font_size_value_pt(map, "sizePt")? {
        Some(pt) => Some(pt),
        None => opt_font_size_value_pt(map, "size")?,
    };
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

pub(super) fn exec_text_clear_formatting(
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

pub(super) fn parse_wml_alignment(raw: &str) -> Result<&'static str, CommandError> {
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

pub(super) fn exec_paragraph_align(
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

pub(super) fn exec_paragraph_line_spacing(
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

pub(super) fn exec_paragraph_indent(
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

pub(super) fn exec_paragraph_borders(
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{SessionConfig, execute_slot};

    #[test]
    fn parse_font_size_str_pt_supports_units_and_rejects_invalid() {
        assert!((parse_font_size_str_pt("10cm").unwrap() - (720.0 / 2.54)).abs() < 1e-6);
        assert!((parse_font_size_str_pt("200px").unwrap() - 150.0).abs() < 1e-6);
        assert!((parse_font_size_str_pt("1in").unwrap() - 72.0).abs() < 1e-6);
        assert!((parse_font_size_str_pt("12pt").unwrap() - 12.0).abs() < 1e-6);
        assert!((parse_font_size_str_pt("14,5").unwrap() - 14.5).abs() < 1e-6);
        assert!((parse_font_size_str_pt("25.4 mm").unwrap() - 72.0).abs() < 1e-6);
        assert!((parse_font_size_str_pt("1pc").unwrap() - 12.0).abs() < 1e-6);
        assert!((parse_font_size_str_pt("200 twip").unwrap() - 10.0).abs() < 1e-6);
        assert!((parse_font_size_str_pt("0.995").unwrap() - 1.0).abs() < 1e-6);
        assert!((parse_font_size_str_pt("1638.005").unwrap() - 1638.0).abs() < 1e-6);
        assert!(parse_font_size_str_pt("").is_err());
        assert!(parse_font_size_str_pt("abc").is_err());
        assert!(parse_font_size_str_pt("12foo").is_err());
        assert!(parse_font_size_str_pt("0.5pt").is_err());
        assert!(parse_font_size_str_pt("2000pt").is_err());
    }

    #[test]
    fn exec_text_font_size_and_slot_accept_numbers_and_unit_strings() {
        let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank");

        let (_, out_num) = exec_text_font_size(&mut session, &json!({ "sizePt": 14.5 })).unwrap();
        assert_eq!(out_num["halfPoints"], json!(29));

        let (_, out_cm) = exec_text_font_size(&mut session, &json!({ "sizePt": "10cm" })).unwrap();
        assert_eq!(out_cm["halfPoints"], json!(567));

        let (_, out_px) = exec_text_font_size(&mut session, &json!({ "sizePt": "200px" })).unwrap();
        assert_eq!(out_px["halfPoints"], json!(300));

        let out_slot = execute_slot(&mut session, "font.size", Some(json!("1in"))).unwrap();
        assert_eq!(out_slot.data["halfPoints"], json!(144));

        assert!(exec_text_font_size(&mut session, &json!({ "sizePt": "invalid" })).is_err());
        assert!(exec_text_font_size(&mut session, &json!({ "sizePt": true })).is_err());
        assert!(exec_text_font_size(&mut session, &json!({ "sizePt": 2000.0 })).is_err());
    }
}
