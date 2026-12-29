use super::{
    CaretPosition, CommandError, DocumentSelection, EditorSession, LifecycleOp, LineNumberRestart,
    LineNumberingSpec, MAX_SECTION_COLUMNS, Map, NodeId, OoxmlProperty, PageBordersDisplay,
    PageBordersOffset, PageBordersSpec, PageBordersZOrder, PageOrientation, PageSetupExtendedArgs,
    SectionBreakType, SectionColumnEntry, SectionColumnsSpec, SectionPageSetupSpec,
    SectionVerticalAlign, StoreRejection, StoryScope, TransactionOptions, TreeDocOp, Value,
    apply_paragraph_transform_with_line_numbers, apply_paragraph_transform_with_overrides,
    body_anchor_paragraph, build_cascade, current_body_page_dims, find_element_in_part,
    find_new_tail_paragraph, json, localized_reason, obj_or_empty, opt_bool, opt_i32, opt_str,
    opt_u32, paragraph_has_sect_pr, parse_border_edges, parse_opt_page_twips, parse_opt_twips,
    parse_wml_alignment, reject_unknown_keys, remove_props, req_str, req_usize,
    resolve_para_with_cascade, story_part, u32_to_usize,
};

pub(super) fn read_page_setup(
    session: &mut EditorSession,
    _: &Value,
) -> Result<(bool, Value), CommandError> {
    let anchor = body_anchor_paragraph(session)
        .ok_or_else(|| CommandError::BadRequest("Select a body paragraph".into()))?;
    let (page, section) = rocx_store::ops::section::paragraph_page_setup(
        session.package().main_part(),
        session.store().body().index(),
        anchor,
    );
    let columns = section.as_ref().and_then(|s| {
        s.children
            .iter()
            .filter_map(rocx_store::OoxmlNode::as_element)
            .find(|e| e.is_wml("cols"))
    });
    let number = |attr| {
        columns
            .and_then(|c| c.wml_attr(attr))
            .and_then(|v| v.parse::<i32>().ok())
    };
    let presets: Map<String, Value> = ["letter", "a4", "legal", "a5", "b5", "tabloid"]
        .into_iter()
        .filter_map(|id| {
            let p = rocx_store::paper_format_by_id(id)?;
            Some((id.into(), json!([p.width_twips, p.height_twips])))
        })
        .collect();
    Ok((
        false,
        json!({
            "anchor": anchor.0.to_string(),
            "revision": session.store().revision().0.to_string(),
            "width": page.width, "height": page.height,
            "top": page.top, "right": page.right, "bottom": page.bottom, "left": page.left,
            "gutter": page.gutter, "columns": number("num").unwrap_or(1), "space": number("space"),
            "separator": matches!(columns.and_then(|c| c.wml_attr("sep")), Some("1"|"true"|"on")),
            "presets": presets,
        }),
    ))
}

pub(super) fn exec_section_page_size(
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

pub(super) fn parse_orientation_opt(
    raw: Option<&str>,
) -> Result<Option<PageOrientation>, CommandError> {
    match raw {
        None => Ok(None),
        Some("portrait") => Ok(Some(PageOrientation::Portrait)),
        Some("landscape") => Ok(Some(PageOrientation::Landscape)),
        Some(other) => Err(CommandError::BadRequest(format!(
            "unsupported orientation `{other}`"
        ))),
    }
}

pub(super) fn exec_section_orientation(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let orient = parse_orientation_opt(Some(super::super::req_str(map, "orientation")?))?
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

pub(super) fn exec_section_margins(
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

pub(super) fn exec_section_page_break(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let _ = obj_or_empty(params)?;
    insert_section_break(session, SectionBreakType::NextPage)
}

pub(super) fn exec_section_continuous_break(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let _ = obj_or_empty(params)?;
    insert_section_break(session, SectionBreakType::Continuous)
}

pub(super) fn exec_section_even_page_break(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let _ = obj_or_empty(params)?;
    insert_section_break(session, SectionBreakType::EvenPage)
}

pub(super) fn exec_section_odd_page_break(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let _ = obj_or_empty(params)?;
    insert_section_break(session, SectionBreakType::OddPage)
}

pub(super) fn section_command_anchor(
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

pub(super) fn parse_vertical_align(
    raw: Option<&str>,
) -> Result<Option<SectionVerticalAlign>, CommandError> {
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

pub(super) fn parse_opt_columns_spec(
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

pub(super) fn parse_page_setup_extended_args(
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

pub(super) fn exec_section_page_setup_extended(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    if let Some(expected) = opt_str(map, "expectedAnchor")?
        && (body_anchor_paragraph(session).is_none_or(|id| id.0.to_string() != expected)
            || opt_str(map, "expectedRevision")?
                != Some(session.store().revision().0.to_string().as_str()))
    {
        return Err(CommandError::BadRequest(
            "Section changed. Reopen Page Setup.".into(),
        ));
    }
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

pub(super) fn parse_custom_column_entries(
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

pub(super) fn parse_columns_spec(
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

pub(super) fn exec_section_columns(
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

pub(super) fn parse_line_numbering_spec(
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

pub(super) fn exec_layout_line_numbers(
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

pub(super) fn exec_paragraph_suppress_line_numbers(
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

pub(super) fn exec_paragraph_suppress_auto_hyphens(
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

pub(super) fn apply_boolean_ppr_flag(
    props: &mut Vec<OoxmlProperty>,
    name: &str,
    val_opt: Option<bool>,
) {
    if let Some(enabled) = val_opt {
        remove_props(props, &[name]);
        if enabled {
            props.push(OoxmlProperty::flag(name));
        } else {
            props.push(OoxmlProperty::val(name, "0"));
        }
    }
}

pub(super) fn exec_paragraph_format(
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

pub(super) fn parse_page_borders_spec(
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

pub(super) fn exec_section_page_borders(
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

pub(super) fn insert_section_break(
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
