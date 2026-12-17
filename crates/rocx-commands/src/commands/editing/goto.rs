use super::{
    BlockBox, CaretPosition, CommandError, DocumentSelection, EditorSession, GoToSelector, NodeId,
    OoxmlProperty, StoryScope, Value, build_cascade, caret_at, collect_document_object_inventory,
    find_element_in_part, insert_text_with_optional_props, is_valid_xml_text, is_xml_safe, json,
    obj_or_empty, opt_bool, opt_str, opt_u32, opt_u64, project_final_paragraph_text,
    reject_unknown_keys, resolve_para_with_cascade,
};

pub(super) fn parse_symbol_codepoint(raw: &Value) -> Result<String, CommandError> {
    let cp_u64 = match raw {
        Value::Number(n) => n.as_u64().ok_or_else(|| {
            CommandError::BadRequest("`codePoint` must be a non-negative Unicode scalar".to_owned())
        })?,
        Value::String(s) => {
            let trimmed = s.trim();
            let hex = trimmed
                .strip_prefix("U+")
                .or_else(|| trimmed.strip_prefix("u+"))
                .or_else(|| trimmed.strip_prefix("0x"))
                .or_else(|| trimmed.strip_prefix("0X"))
                .unwrap_or(trimmed);
            u64::from_str_radix(hex, 16).map_err(|_| {
                CommandError::BadRequest(format!("invalid Unicode codePoint `{trimmed}`"))
            })?
        }
        _ => {
            return Err(CommandError::BadRequest(
                "`codePoint` must be an integer or U+XXXX hex string".to_owned(),
            ));
        }
    };
    let cp_u32 = u32::try_from(cp_u64).map_err(|_| {
        CommandError::BadRequest(format!("codePoint {cp_u64} exceeds Unicode range"))
    })?;
    let ch = char::from_u32(cp_u32).ok_or_else(|| {
        CommandError::BadRequest(format!("invalid Unicode scalar U+{cp_u32:04X}"))
    })?;
    if ch.is_control() {
        return Err(CommandError::BadRequest(
            "control characters cannot be inserted as symbols".to_owned(),
        ));
    }
    let s = ch.to_string();
    if !is_valid_xml_text(&s) {
        return Err(CommandError::BadRequest(
            "symbol contains invalid XML 1.0 characters".to_owned(),
        ));
    }
    Ok(s)
}

pub(super) fn resolve_symbol_text(
    map: &serde_json::Map<String, Value>,
) -> Result<String, CommandError> {
    let str_val = match (opt_str(map, "symbol")?, opt_str(map, "text")?) {
        (Some(a), Some(b)) if a != b => {
            return Err(CommandError::BadRequest(
                "conflicting `symbol` and `text` parameters".to_owned(),
            ));
        }
        (Some(a), _) | (None, Some(a)) => Some(a),
        (None, None) => None,
    };
    if let Some(s) = str_val {
        if s.is_empty() || s.len() > 64 || s.chars().count() > 16 {
            return Err(CommandError::BadRequest(
                "`symbol` must be 1..=16 characters (<= 64 bytes)".to_owned(),
            ));
        }
        if s.chars().any(char::is_control) || !is_valid_xml_text(s) {
            return Err(CommandError::BadRequest(
                "`symbol` contains control or invalid XML 1.0 characters".to_owned(),
            ));
        }
        return Ok(s.to_owned());
    }
    if let Some(raw_cp) = map.get("codePoint").filter(|v| !v.is_null()) {
        return parse_symbol_codepoint(raw_cp);
    }
    Err(CommandError::BadRequest(
        "insert.symbol requires `symbol` or `codePoint`".to_owned(),
    ))
}

pub(super) fn exec_insert_symbol(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(
        map,
        &["symbol", "text", "codePoint", "font", "replaceSelection"],
    )?;
    let symbol = resolve_symbol_text(map)?;
    let replace_selection = opt_bool(map, "replaceSelection")?.unwrap_or(true);
    let font_prop = match opt_str(map, "font")? {
        None => None,
        Some(f) => {
            let trimmed = f.trim();
            if trimmed.is_empty() || trimmed.len() > 256 || !is_xml_safe(trimmed) {
                return Err(CommandError::BadRequest(
                    "invalid symbol font family name".to_owned(),
                ));
            }
            Some(OoxmlProperty::with_attrs(
                "rFonts",
                [
                    ("ascii", trimmed),
                    ("hAnsi", trimmed),
                    ("cs", trimmed),
                    ("eastAsia", trimmed),
                ],
            ))
        }
    };
    let (_, next_proj) =
        insert_text_with_optional_props(session, &symbol, replace_selection, font_prop)?;
    Ok((true, json!({ "symbol": symbol, "utf16Offset": next_proj })))
}

pub(super) fn parse_goto_direction(dir: &str) -> Result<GoToSelector, CommandError> {
    match dir {
        "next" => Ok(GoToSelector::Relative(1)),
        "prev" | "previous" => Ok(GoToSelector::Relative(-1)),
        other => Err(CommandError::BadRequest(format!(
            "unsupported goTo direction `{other}`"
        ))),
    }
}

pub(super) fn parse_goto_value(
    val: &Value,
    is_bookmark: bool,
) -> Result<GoToSelector, CommandError> {
    if let Some(n) = val.as_i64() {
        if n <= 0 {
            return Err(CommandError::BadRequest(format!(
                "goTo target number {n} must be >= 1"
            )));
        }
        return usize::try_from(n)
            .map(GoToSelector::Absolute)
            .map_err(|_| CommandError::BadRequest("goTo target number overflow".to_owned()));
    }
    let Some(raw) = val.as_str() else {
        return Err(CommandError::BadRequest(
            "`value` must be a string or positive integer".to_owned(),
        ));
    };
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(CommandError::BadRequest(
            "goTo `value` must not be empty".to_owned(),
        ));
    }
    if is_bookmark {
        let bm = trimmed.strip_prefix('#').unwrap_or(trimmed).trim();
        if bm.is_empty() {
            return Err(CommandError::BadRequest(
                "bookmark name must not be empty".to_owned(),
            ));
        }
        return Ok(GoToSelector::Name(bm.to_owned()));
    }
    if trimmed.starts_with('+') || trimmed.starts_with('-') {
        let delta = trimmed.parse::<isize>().map_err(|_| {
            CommandError::BadRequest(format!("invalid relative goTo offset `{trimmed}`"))
        })?;
        return Ok(GoToSelector::Relative(delta));
    }
    let n = trimmed
        .parse::<usize>()
        .map_err(|_| CommandError::BadRequest(format!("invalid goTo target number `{trimmed}`")))?;
    if n == 0 {
        return Err(CommandError::BadRequest(
            "goTo target number must be >= 1".to_owned(),
        ));
    }
    Ok(GoToSelector::Absolute(n))
}

pub(super) fn parse_goto_selector(
    map: &serde_json::Map<String, Value>,
    is_bookmark: bool,
) -> Result<GoToSelector, CommandError> {
    if let Some(name) = opt_str(map, "name")? {
        let trimmed = name.trim().strip_prefix('#').unwrap_or(name.trim());
        if trimmed.is_empty() {
            return Err(CommandError::BadRequest(
                "goTo `name` must not be empty".to_owned(),
            ));
        }
        return Ok(GoToSelector::Name(trimmed.to_owned()));
    }
    if let Some(val) = map.get("value").filter(|v| !v.is_null()) {
        return parse_goto_value(val, is_bookmark);
    }
    if let Some(dir) = opt_str(map, "direction")? {
        return parse_goto_direction(dir);
    }
    Ok(GoToSelector::Relative(1))
}

pub(super) fn first_paragraph_in_blocks(blocks: &[BlockBox]) -> Option<NodeId> {
    for block in blocks {
        match block {
            BlockBox::Paragraph(p) => return Some(p.paragraph_id),
            BlockBox::Table(t) => {
                for row in t.rows.iter() {
                    for cell in row.cells.iter() {
                        if let Some(pid) = first_paragraph_in_blocks(&cell.blocks) {
                            return Some(pid);
                        }
                    }
                }
            }
            BlockBox::SubDocument(_) => {}
        }
    }
    None
}

pub(super) fn collect_layout_lines(blocks: &[BlockBox], out: &mut Vec<(NodeId, u32)>) {
    for block in blocks {
        match block {
            BlockBox::Paragraph(p) => {
                if p.lines.is_empty() {
                    out.push((p.paragraph_id, 0));
                } else {
                    for line in p.lines.iter() {
                        out.push((p.paragraph_id, line.utf16_start));
                    }
                }
            }
            BlockBox::Table(t) => {
                for row in t.rows.iter() {
                    for cell in row.cells.iter() {
                        collect_layout_lines(&cell.blocks, out);
                    }
                }
            }
            BlockBox::SubDocument(_) => {}
        }
    }
}

pub(super) fn collect_heading_paragraphs(session: &EditorSession) -> Vec<NodeId> {
    let pkg = session.package();
    let body_part = pkg.main_part();
    let body_idx = session.store().body().index();
    let cascade = build_cascade(session);
    let mut headings = Vec::new();
    for &pid in body_idx.paragraphs() {
        let Some(para) = find_element_in_part(body_part, pid) else {
            continue;
        };
        let resolved = resolve_para_with_cascade(&cascade, para);
        if resolved.outline_level.is_some_and(|lvl| lvl <= 8) {
            headings.push(pid);
        }
    }
    headings
}

pub(super) fn step_relative_index(current_idx: usize, len: usize, delta: isize) -> usize {
    if delta >= 0 {
        current_idx
            .saturating_add(delta.cast_unsigned())
            .min(len.saturating_sub(1))
    } else {
        current_idx.saturating_sub(delta.unsigned_abs())
    }
}

pub(super) fn resolve_relative_ordered_target(
    targets: &[NodeId],
    body_idx: &rocx_store::PartIndex,
    focus_pid: NodeId,
    delta: isize,
) -> NodeId {
    let mut ordered: Vec<(usize, NodeId)> = targets
        .iter()
        .copied()
        .map(|pid| (body_idx.paragraph_ordinal(pid).unwrap_or(0), pid))
        .collect();
    ordered.sort_by_key(|&(ord, _)| ord);
    let focus_ord = body_idx.paragraph_ordinal(focus_pid).unwrap_or(0);
    let last_idx = ordered.len().saturating_sub(1);
    let idx = if delta > 0 {
        let step = delta.cast_unsigned() - 1;
        ordered
            .iter()
            .position(|&(ord, _)| ord > focus_ord)
            .map_or(last_idx, |next_idx| {
                next_idx.saturating_add(step).min(last_idx)
            })
    } else if delta < 0 {
        let step = delta.unsigned_abs() - 1;
        ordered
            .iter()
            .rposition(|&(ord, _)| ord < focus_ord)
            .map_or(0, |prev_idx| prev_idx.saturating_sub(step))
    } else {
        ordered
            .iter()
            .position(|&(ord, _)| ord >= focus_ord)
            .unwrap_or(last_idx)
    };
    ordered[idx].1
}

pub(super) fn resolve_ordered_target(
    targets: &[NodeId],
    body_idx: &rocx_store::PartIndex,
    focus_pid: NodeId,
    selector: &GoToSelector,
    kind_label: &str,
) -> Result<NodeId, CommandError> {
    if targets.is_empty() {
        return Err(CommandError::BadRequest(format!(
            "document has no {kind_label} targets"
        )));
    }
    match selector {
        GoToSelector::Absolute(n) => {
            if *n == 0 || *n > targets.len() {
                return Err(CommandError::BadRequest(format!(
                    "{kind_label} {n} out of range (1..={})",
                    targets.len()
                )));
            }
            Ok(targets[*n - 1])
        }
        GoToSelector::Relative(delta) => Ok(resolve_relative_ordered_target(
            targets, body_idx, focus_pid, *delta,
        )),
        GoToSelector::Name(_) => Err(CommandError::BadRequest(format!(
            "named lookup is not supported for `{kind_label}`"
        ))),
    }
}

pub(super) fn resolve_goto_page(
    session: &mut EditorSession,
    selector: &GoToSelector,
) -> Result<(NodeId, u32), CommandError> {
    let focus = session.selection().focus();
    let fallback_pid = session
        .store()
        .body()
        .index()
        .paragraphs()
        .first()
        .copied()
        .ok_or_else(|| CommandError::BadRequest("document has no paragraphs".to_owned()))?;
    let layout = session.ensure_layout()?;
    if layout.pages.is_empty() {
        return Err(CommandError::BadRequest(
            "document has no laid-out pages".to_owned(),
        ));
    }
    let cur_page = caret_at(layout, &focus).map_or(0, |c| c.page_index);
    let page_idx = match selector {
        GoToSelector::Absolute(n) => {
            if *n == 0 || *n > layout.pages.len() {
                return Err(CommandError::BadRequest(format!(
                    "page {n} out of range (1..={})",
                    layout.pages.len()
                )));
            }
            *n - 1
        }
        GoToSelector::Relative(delta) => step_relative_index(cur_page, layout.pages.len(), *delta),
        GoToSelector::Name(_) => {
            return Err(CommandError::BadRequest(
                "named lookup is not supported for `page`".to_owned(),
            ));
        }
    };
    let page = &layout.pages[page_idx];
    let pid = page
        .columns
        .iter()
        .find_map(|c| first_paragraph_in_blocks(&c.blocks))
        .unwrap_or(fallback_pid);
    Ok((pid, 0))
}

pub(super) fn resolve_goto_line(
    session: &mut EditorSession,
    selector: &GoToSelector,
) -> Result<(NodeId, u32), CommandError> {
    let focus = session.selection().focus();
    let layout = session.ensure_layout()?;
    let mut lines = Vec::new();
    for page in layout.pages.iter() {
        for col in page.columns.iter() {
            collect_layout_lines(&col.blocks, &mut lines);
        }
    }
    if lines.is_empty() {
        return Err(CommandError::BadRequest(
            "document has no laid-out lines".to_owned(),
        ));
    }
    let idx = match selector {
        GoToSelector::Absolute(n) => {
            if *n == 0 || *n > lines.len() {
                return Err(CommandError::BadRequest(format!(
                    "line {n} out of range (1..={})",
                    lines.len()
                )));
            }
            *n - 1
        }
        GoToSelector::Relative(delta) => {
            let cur = lines
                .iter()
                .rposition(|&(pid, off)| pid == focus.paragraph_id && off <= focus.utf16_offset)
                .unwrap_or(0);
            step_relative_index(cur, lines.len(), *delta)
        }
        GoToSelector::Name(_) => {
            return Err(CommandError::BadRequest(
                "named lookup is not supported for `line`".to_owned(),
            ));
        }
    };
    Ok(lines[idx])
}

pub(super) fn resolve_goto_bookmark(
    session: &EditorSession,
    selector: &GoToSelector,
    focus_pid: NodeId,
) -> Result<NodeId, CommandError> {
    let inv = collect_document_object_inventory(session);
    if inv.bookmarks.is_empty() {
        return Err(CommandError::BadRequest(
            "document has no bookmarks".to_owned(),
        ));
    }
    let fallback_pid = session.store().body().index().paragraphs().first().copied();
    if let GoToSelector::Name(name) = selector {
        let found = inv
            .bookmarks
            .iter()
            .find(|b| b.name == *name)
            .or_else(|| {
                inv.bookmarks
                    .iter()
                    .find(|b| b.name.eq_ignore_ascii_case(name))
            })
            .ok_or_else(|| CommandError::BadRequest(format!("bookmark `{name}` not found")))?;
        return found.paragraph_id.or(fallback_pid).ok_or_else(|| {
            CommandError::BadRequest(format!("bookmark `{name}` has no target paragraph"))
        });
    }
    let targets: Vec<NodeId> = inv
        .bookmarks
        .iter()
        .filter_map(|b| b.paragraph_id.or(fallback_pid))
        .collect();
    resolve_ordered_target(
        &targets,
        session.store().body().index(),
        focus_pid,
        selector,
        "bookmark",
    )
}

pub(super) fn resolve_goto_inventory_target(
    session: &EditorSession,
    kind: &str,
    selector: &GoToSelector,
    focus_pid: NodeId,
) -> Result<NodeId, CommandError> {
    let inv = collect_document_object_inventory(session);
    let targets: Vec<NodeId> = match kind {
        "section" => inv.sections.iter().filter_map(|s| s.paragraph_id).collect(),
        "table" => inv.tables.iter().filter_map(|t| t.paragraph_id).collect(),
        "graphic" | "image" => inv.images.iter().filter_map(|i| i.paragraph_id).collect(),
        "comment" => inv.comments.iter().filter_map(|c| c.paragraph_id).collect(),
        "footnote" => inv
            .footnotes
            .iter()
            .filter_map(|f| f.ref_paragraph_id.or(f.paragraph_id))
            .collect(),
        "endnote" => inv
            .endnotes
            .iter()
            .filter_map(|e| e.ref_paragraph_id.or(e.paragraph_id))
            .collect(),
        "hyperlink" => inv.hyperlinks.iter().map(|h| h.paragraph_id).collect(),
        "field" => inv.fields.iter().map(|f| f.paragraph_id).collect(),
        "heading" => collect_heading_paragraphs(session),
        "paragraph" => session.store().body().index().paragraphs().to_vec(),
        other => {
            return Err(CommandError::BadRequest(format!(
                "unsupported goTo kind `{other}`"
            )));
        }
    };
    resolve_ordered_target(
        &targets,
        session.store().body().index(),
        focus_pid,
        selector,
        kind,
    )
}

pub(super) fn resolve_goto_kind(
    map: &serde_json::Map<String, Value>,
) -> Result<&str, CommandError> {
    match (opt_str(map, "kind")?, opt_str(map, "target")?) {
        (Some(a), Some(b)) if a != b => Err(CommandError::BadRequest(
            "conflicting `kind` and `target` parameters".to_owned(),
        )),
        (Some(a), _) | (None, Some(a)) => Ok(a),
        (None, None) => Err(CommandError::BadRequest(
            "nav.goTo requires `kind` or `paragraphId`".to_owned(),
        )),
    }
}

pub(super) fn exec_nav_go_to(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(
        map,
        &[
            "kind",
            "target",
            "value",
            "direction",
            "name",
            "nodeId",
            "paragraphId",
            "utf16Offset",
        ],
    )?;

    let body_part_id = session.package().main_part_id().clone();
    let focus_pid = session.selection().focus().paragraph_id;

    let (kind_out, target_pid, target_off) = if let Some(pid_u64) = opt_u64(map, "paragraphId")? {
        let pid = NodeId(pid_u64);
        if session
            .store()
            .body()
            .index()
            .paragraph_ordinal(pid)
            .is_none()
        {
            return Err(CommandError::BadRequest(format!(
                "paragraphId {pid_u64} not found in body"
            )));
        }
        let body_part = session.package().main_part();
        let text = find_element_in_part(body_part, pid)
            .map(project_final_paragraph_text)
            .unwrap_or_default();
        let raw_off = opt_u32(map, "utf16Offset")?.unwrap_or(0);
        let clamped = DocumentSelection::clamp_utf16_to_valid_boundary(&text, raw_off);
        let kind_label = opt_str(map, "kind")?.unwrap_or("paragraph");
        (kind_label, pid, clamped)
    } else {
        let kind = resolve_goto_kind(map)?;
        let selector = parse_goto_selector(map, kind == "bookmark")?;
        let (pid, off) = match kind {
            "page" => resolve_goto_page(session, &selector)?,
            "line" => resolve_goto_line(session, &selector)?,
            "bookmark" => (resolve_goto_bookmark(session, &selector, focus_pid)?, 0),
            _ => (
                resolve_goto_inventory_target(session, kind, &selector, focus_pid)?,
                0,
            ),
        };
        (kind, pid, off)
    };

    let caret = CaretPosition {
        part_id: body_part_id,
        paragraph_id: target_pid,
        utf16_offset: target_off,
    };
    session.set_selection(DocumentSelection::collapsed(
        StoryScope::Body,
        caret.clone(),
    ))?;
    let page_index = session
        .ensure_layout()
        .ok()
        .and_then(|l| caret_at(l, &caret).map(|c| c.page_index));

    Ok((
        false,
        json!({
            "kind": kind_out,
            "paragraphId": target_pid.0,
            "utf16Offset": target_off,
            "pageIndex": page_index,
        }),
    ))
}
