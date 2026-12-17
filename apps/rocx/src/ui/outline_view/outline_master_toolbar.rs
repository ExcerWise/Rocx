use super::*;

/// Truncates `full_text` to its first visual line when `first_line_only` is enabled,
/// returning `(display_text, is_truncated)`.
#[must_use]
pub fn first_line_display(full_text: &str, first_line_only: bool) -> (String, bool) {
    if !first_line_only {
        return (full_text.to_owned(), false);
    }
    let line_end = full_text.find(['\n', '\r', '\u{000C}']);
    let head = line_end.map_or(full_text, |idx| &full_text[..idx]);
    let has_later_line = line_end.is_some();

    let mut char_end = head.len();
    let mut over_limit = false;
    for (char_count, (byte_idx, _)) in head.char_indices().enumerate() {
        if char_count == FIRST_LINE_MAX_CHARS {
            char_end = byte_idx;
            over_limit = true;
            break;
        }
    }

    if has_later_line || over_limit {
        let mut truncated = head[..char_end].trim_end().to_owned();
        truncated.push('…');
        (truncated, true)
    } else {
        (full_text.to_owned(), false)
    }
}

/// Computes minimal UTF-16 deletion range and insertion slice to transform `old_text` into `new_text`.
#[must_use]
pub fn compute_utf16_text_diff(old_text: &str, new_text: &str) -> (usize, usize, String) {
    let sanitized_new: String = new_text
        .chars()
        .filter(|c| !matches!(c, '\r' | '\n'))
        .collect();
    let mut prefix_bytes = 0usize;
    let mut prefix_utf16 = 0usize;
    for (oc, nc) in old_text.chars().zip(sanitized_new.chars()) {
        if oc != nc {
            break;
        }
        prefix_bytes += oc.len_utf8();
        prefix_utf16 += oc.len_utf16();
    }

    let old_tail = &old_text[prefix_bytes..];
    let new_tail = &sanitized_new[prefix_bytes..];
    let mut suffix_bytes = 0usize;
    for (oc, nc) in old_tail.chars().rev().zip(new_tail.chars().rev()) {
        if oc != nc {
            break;
        }
        suffix_bytes += oc.len_utf8();
    }

    let old_mid_end = old_text.len().saturating_sub(suffix_bytes);
    let new_mid_end = sanitized_new.len().saturating_sub(suffix_bytes);
    let del_utf16_len = old_text[prefix_bytes..old_mid_end].encode_utf16().count();
    let insert_slice = sanitized_new[prefix_bytes..new_mid_end].to_owned();
    (prefix_utf16, prefix_utf16 + del_utf16_len, insert_slice)
}

pub(super) fn find_body_element(pkg: &OoxmlPackage) -> Option<&OoxmlElement> {
    pkg.main_part()
        .root
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.kind == NodeKind::Body || e.is_wml("body"))
        .map(std::ops::Deref::deref)
}

pub(super) fn find_direct_ppr(para: &OoxmlElement) -> Option<&OoxmlElement> {
    para.children
        .iter()
        .find_map(|c| c.as_element().filter(|e| e.is_wml("pPr")))
        .map(std::ops::Deref::deref)
}

pub(super) fn resolve_para_entry(
    para: &OoxmlElement,
    body_child_index: usize,
    cascade: &StyleCascade,
    fallbacks: &BTreeMap<String, u8>,
) -> RawOutlineEntry {
    let ppr = find_direct_ppr(para);
    let p_style_id = ppr.and_then(|pr| {
        pr.children
            .iter()
            .find_map(|c| c.as_element().filter(|e| e.is_wml("pStyle")))
            .and_then(|e| e.wml_attr("val"))
    });
    let resolved = cascade.resolve_paragraph(p_style_id, ppr, None);
    let level = resolve_paragraph_outline_level(para, cascade, fallbacks);
    let full_text = project_final_paragraph_text(para);
    let font_size_half_pt = (resolved.default_run_style.font_size_pt * 2.0).round() as u32;
    let color_hex = resolved
        .default_run_style
        .color
        .map(|c| format!("{:02X}{:02X}{:02X}", c.r, c.g, c.b));

    RawOutlineEntry {
        node_id: para.id,
        body_child_index,
        level,
        full_text,
        style_id: resolved.style_id.as_deref().map(str::to_owned),
        is_table: false,
        subdoc_target: None,
        subdoc_rel_id: None,
        bold: resolved.default_run_style.is_bold(),
        italic: resolved.default_run_style.is_italic(),
        font_size_half_pt: (font_size_half_pt > 0).then_some(font_size_half_pt),
        color_hex,
    }
}

pub(super) fn format_outline_table_label(cat: &Catalog, rows: usize, cols: usize) -> String {
    let rows_s = rows.to_string();
    let cols_s = cols.to_string();
    cat.format(
        "outline.tableRow",
        &[("rows", rows_s.as_str()), ("cols", cols_s.as_str())],
    )
    .unwrap_or_else(|_| format!("Table ({rows}×{cols})"))
}

pub(super) fn summarize_table_entry(
    tbl: &OoxmlElement,
    body_child_index: usize,
    cat: &Catalog,
) -> RawOutlineEntry {
    let rows = tbl
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .filter(|e| e.kind == NodeKind::TableRow || e.is_wml("tr"))
        .count();
    let cols = tbl
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.kind == NodeKind::TableRow || e.is_wml("tr"))
        .map_or(0, |tr| {
            tr.children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .filter(|e| e.kind == NodeKind::TableCell || e.is_wml("tc"))
                .count()
        });
    RawOutlineEntry {
        node_id: tbl.id,
        body_child_index,
        level: None,
        full_text: format_outline_table_label(cat, rows, cols),
        style_id: None,
        is_table: true,
        subdoc_target: None,
        subdoc_rel_id: None,
        bold: false,
        italic: false,
        font_size_half_pt: None,
        color_hex: None,
    }
}

pub(super) fn summarize_subdoc_entry(
    elem: &OoxmlElement,
    body_child_index: usize,
    subdocs: &BTreeMap<NodeId, MasterSubDocEntry>,
) -> RawOutlineEntry {
    let (target_path, rel_id) = subdocs.get(&elem.id).map_or_else(
        || ("missing subdocument target".to_owned(), String::new()),
        |e| (e.target_path.clone(), e.rel_id.clone()),
    );
    RawOutlineEntry {
        node_id: elem.id,
        body_child_index,
        level: None,
        full_text: target_path.clone(),
        style_id: None,
        is_table: false,
        subdoc_target: Some(target_path),
        subdoc_rel_id: Some(rel_id),
        bold: false,
        italic: false,
        font_size_half_pt: None,
        color_hex: None,
    }
}

pub(super) fn collect_subdocs_in_elem<'a>(
    elem: &'a OoxmlElement,
    depth: usize,
    out: &mut Vec<&'a OoxmlElement>,
) {
    if depth > 16 {
        return;
    }
    for child in &elem.children {
        if let Some(ce) = child.as_element() {
            if ce.kind == NodeKind::SubDoc || ce.is_wml("subDoc") {
                out.push(ce);
            } else {
                collect_subdocs_in_elem(ce, depth + 1, out);
            }
        }
    }
}

pub(super) fn collect_raw_entries_from_elem(
    elem: &OoxmlElement,
    body_child_index: usize,
    ctx: &OutlineCollectCtx<'_>,
    out: &mut Vec<RawOutlineEntry>,
    depth: usize,
) {
    if depth > 16 {
        return;
    }
    if elem.kind == NodeKind::Paragraph || elem.is_wml("p") {
        let mut embedded_subdocs = Vec::new();
        collect_subdocs_in_elem(elem, 0, &mut embedded_subdocs);
        if embedded_subdocs.is_empty() {
            out.push(resolve_para_entry(
                elem,
                body_child_index,
                ctx.cascade,
                ctx.fallbacks,
            ));
        } else {
            let para_entry = resolve_para_entry(elem, body_child_index, ctx.cascade, ctx.fallbacks);
            if !para_entry.full_text.trim().is_empty() {
                out.push(para_entry);
            }
            for sd in embedded_subdocs {
                out.push(summarize_subdoc_entry(sd, body_child_index, ctx.subdocs));
            }
        }
    } else if elem.kind == NodeKind::Table {
        out.push(summarize_table_entry(elem, body_child_index, ctx.cat));
    } else if elem.kind == NodeKind::SubDoc || elem.is_wml("subDoc") {
        out.push(summarize_subdoc_entry(elem, body_child_index, ctx.subdocs));
    } else if (elem.kind == NodeKind::ContentControl || elem.is_wml("sdt"))
        && let Some(content) = elem
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|c| c.kind == NodeKind::ContentControlContent || c.is_wml("sdtContent"))
    {
        for child in &content.children {
            if let Some(ce) = child.as_element() {
                collect_raw_entries_from_elem(ce, body_child_index, ctx, out, depth + 1);
            }
        }
    }
}

pub(super) fn collect_raw_outline_entries(
    pkg: &OoxmlPackage,
    cat: &Catalog,
) -> Vec<RawOutlineEntry> {
    let Some(body) = find_body_element(pkg) else {
        return Vec::new();
    };
    let theme = ThemeCatalog::from_package(pkg);
    let compat = CompatibilityProfile::from_package(pkg);
    let cascade = StyleCascade::from_package(pkg, &theme, &compat);
    let fallbacks = build_style_heading_fallbacks(pkg);
    let subdocs: BTreeMap<NodeId, MasterSubDocEntry> = list_master_subdocs(pkg)
        .into_iter()
        .map(|e| (e.node_id, e))
        .collect();
    let ctx = OutlineCollectCtx {
        cascade: &cascade,
        fallbacks: &fallbacks,
        subdocs: &subdocs,
        cat,
    };

    let mut out = Vec::new();
    for (idx, child) in body.children.iter().enumerate() {
        let Some(ce) = child.as_element() else {
            continue;
        };
        if ce.is_wml("sectPr") {
            break;
        }
        collect_raw_entries_from_elem(ce, idx, &ctx, &mut out, 0);
    }
    out
}

pub(super) fn entry_has_subordinate_children(entries: &[RawOutlineEntry], idx: usize) -> bool {
    let Some(level) = entries[idx].level else {
        return false;
    };
    entries
        .get(idx + 1)
        .is_some_and(|next| next.level.is_none_or(|next_lvl| next_lvl > level))
}

pub(super) fn is_hidden_by_show_level(level: Option<u8>, show_level: Option<u8>) -> bool {
    let Some(max_level) = show_level else {
        return false;
    };
    match level {
        Some(lvl) => lvl > max_level,
        None => true,
    }
}

/// Pure deterministic tree projection converting `pkg` + `state` into visible [`OutlineRow`]s.
#[must_use]
pub fn build_outline_rows(pkg: &OoxmlPackage, state: &OutlineViewState) -> Vec<OutlineRow> {
    build_outline_rows_localized(pkg, state, Locale::En)
}

/// Locale-aware tree projection converting `pkg` + `state` + `locale` into visible [`OutlineRow`]s.
#[must_use]
pub fn build_outline_rows_localized(
    pkg: &OoxmlPackage,
    state: &OutlineViewState,
    locale: Locale,
) -> Vec<OutlineRow> {
    let entries = collect_raw_outline_entries(pkg, catalog(locale));
    let mut rows = Vec::with_capacity(entries.len());
    let mut collapsed_until_level: Option<u8> = None;

    for (idx, entry) in entries.iter().enumerate() {
        if let Some(limit_lvl) = collapsed_until_level {
            if let Some(lvl) = entry.level
                && lvl <= limit_lvl
            {
                collapsed_until_level = None;
            } else {
                continue;
            }
        }

        let has_children = entry_has_subordinate_children(&entries, idx);
        let is_collapsed =
            entry.level.is_some() && state.collapsed_headings.contains(&entry.node_id);
        if is_collapsed && let Some(lvl) = entry.level {
            collapsed_until_level = Some(lvl);
        }

        if is_hidden_by_show_level(entry.level, state.show_level) {
            continue;
        }

        let (text, is_truncated) = first_line_display(&entry.full_text, state.show_first_line_only);
        rows.push(OutlineRow {
            node_id: entry.node_id,
            body_child_index: entry.body_child_index,
            level: entry.level,
            text,
            full_text: entry.full_text.clone(),
            style_id: entry.style_id.clone(),
            has_children,
            is_collapsed,
            is_truncated,
            is_table: entry.is_table,
            subdoc_target: entry.subdoc_target.clone(),
            subdoc_rel_id: entry.subdoc_rel_id.clone(),
            bold: entry.bold,
            italic: entry.italic,
            font_size_half_pt: entry.font_size_half_pt,
            color_hex: entry.color_hex.clone(),
        });
    }

    rows
}

pub(super) fn element_contains_node(root: &OoxmlElement, target: NodeId) -> bool {
    let mut stack = vec![root];
    while let Some(elem) = stack.pop() {
        if elem.id == target {
            return true;
        }
        for child in &elem.children {
            match child {
                OoxmlNode::Element(ce) => stack.push(ce),
                OoxmlNode::Text(t) if t.id == target => return true,
                OoxmlNode::Text(_) => {}
            }
        }
    }
    false
}

/// Resolves the active [`OutlineRow::node_id`] for `session`'s current selection.
#[must_use]
pub fn resolve_selected_outline_row_id(
    session: &EditorSession,
    rows: &[OutlineRow],
) -> Option<NodeId> {
    if !matches!(session.selection().story(), StoryScope::Body) {
        return rows.first().map(|r| r.node_id);
    }
    let ordered_id = session.ordered_selection().start.paragraph_id;
    if rows.iter().any(|r| r.node_id == ordered_id) {
        return Some(ordered_id);
    }
    let part = session.package().main_part();
    if let Some(table_row) = rows.iter().filter(|r| r.is_table).find(|r| {
        find_element_in_part(part, r.node_id)
            .is_some_and(|tbl| element_contains_node(tbl, ordered_id))
    }) {
        return Some(table_row.node_id);
    }
    if let Some(subdoc_row) = rows.iter().filter(|r| r.subdoc_target.is_some()).find(|r| {
        find_element_in_part(part, ordered_id).is_some_and(|p| element_contains_node(p, r.node_id))
    }) {
        return Some(subdoc_row.node_id);
    }
    rows.first().map(|r| r.node_id)
}

pub(super) fn direct_body_block_id_for_node(pkg: &OoxmlPackage, target: NodeId) -> Option<NodeId> {
    let body = find_body_element(pkg)?;
    for child in &body.children {
        let Some(ce) = child.as_element() else {
            continue;
        };
        if ce.is_wml("sectPr") {
            break;
        }
        if ce.id == target || element_contains_node(ce, target) {
            return Some(ce.id);
        }
    }
    None
}

pub(super) fn ordered_master_subdocs_meta(session: &EditorSession) -> Vec<(String, bool, bool)> {
    if session.is_master_expanded() {
        session
            .master_expansion_state()
            .entries
            .iter()
            .map(|e| (e.rel_id.clone(), e.locked, e.os_read_only))
            .collect()
    } else {
        list_master_subdocs(session.package())
            .into_iter()
            .map(|e| {
                (
                    e.rel_id.clone(),
                    session.subdoc_lock_state(&e.rel_id),
                    false,
                )
            })
            .collect()
    }
}

/// Computes Master Document toolbar capabilities for Outline View from `session`, `state`, `rows`, and `selected_node_id`.
#[must_use]
pub fn compute_outline_master_toolbar_caps(
    session: &EditorSession,
    state: &OutlineViewState,
    rows: &[OutlineRow],
    selected_node_id: Option<NodeId>,
) -> OutlineMasterToolbarCaps {
    let expanded = session.is_master_expanded();
    let ordered = ordered_master_subdocs_meta(session);
    let selected_row = selected_node_id.and_then(|id| rows.iter().find(|r| r.node_id == id));

    let active_node = selected_node_id.or_else(|| {
        matches!(session.selection().story(), StoryScope::Body)
            .then(|| session.ordered_selection().start.paragraph_id)
    });

    let active_rel_id = if expanded {
        active_node
            .and_then(|nid| session.owning_subdoc_for_node(nid))
            .map(|e| e.rel_id.clone())
            .or_else(|| {
                state
                    .last_selected_subdoc_rel_id
                    .as_deref()
                    .filter(|rid| ordered.iter().any(|(r, _, _)| r == rid))
                    .map(str::to_owned)
            })
            .or_else(|| {
                ordered
                    .iter()
                    .find(|(r, _, _)| state.selected_subdoc_rel_ids.contains(r))
                    .map(|(r, _, _)| r.clone())
            })
    } else {
        selected_row
            .and_then(|r| r.subdoc_rel_id.clone())
            .or_else(|| {
                state
                    .last_selected_subdoc_rel_id
                    .as_deref()
                    .filter(|rid| ordered.iter().any(|(r, _, _)| r == rid))
                    .map(str::to_owned)
            })
            .or_else(|| {
                ordered
                    .iter()
                    .find(|(r, _, _)| state.selected_subdoc_rel_ids.contains(r))
                    .map(|(r, _, _)| r.clone())
            })
    };

    let active_locked = active_rel_id
        .as_deref()
        .is_some_and(|rid| session.subdoc_lock_state(rid));

    let can_expand_collapse = slot_state(session, "master.expandCollapse").enabled;
    let insert_after_block_id =
        active_node.and_then(|nid| direct_body_block_id_for_node(session.package(), nid));
    let can_insert = !expanded && slot_state(session, "master.insertSubDocument").enabled;

    let create_start_block_id = if selected_row.is_some_and(|r| r.subdoc_target.is_some()) {
        None
    } else {
        insert_after_block_id
            .filter(|&bid| !expanded || session.owning_subdoc_for_node(bid).is_none())
    };
    let can_create =
        create_start_block_id.is_some() && slot_state(session, "master.createSubDocument").enabled;

    let unlink_rel_id = if !expanded && slot_state(session, "master.unlinkSubDocument").enabled {
        active_rel_id
            .as_deref()
            .filter(|rid| !session.subdoc_lock_state(rid))
            .map(str::to_owned)
    } else {
        None
    };
    let can_unlink = unlink_rel_id.is_some();

    let mut selected_indices = Vec::new();
    for (idx, (rid, locked, os_ro)) in ordered.iter().enumerate() {
        if state.selected_subdoc_rel_ids.contains(rid) {
            if *locked || *os_ro {
                selected_indices.clear();
                break;
            }
            selected_indices.push(idx);
        }
    }
    let merge_rel_ids = if selected_indices.len() >= 2
        && selected_indices.windows(2).all(|w| w[0] + 1 == w[1])
        && slot_state(session, "master.mergeSubDocuments").enabled
    {
        selected_indices
            .into_iter()
            .map(|i| ordered[i].0.clone())
            .collect()
    } else {
        Vec::new()
    };
    let can_merge = merge_rel_ids.len() >= 2;

    let split_node_id = if expanded {
        insert_after_block_id.filter(|&bid| {
            session.owning_subdoc_for_node(bid).is_some_and(|entry| {
                !entry.locked
                    && !entry.os_read_only
                    && entry.owned_block_ids.len() >= 2
                    && entry
                        .owned_block_ids
                        .iter()
                        .position(|&id| id == bid)
                        .is_some_and(|pos| pos > 0)
            })
        })
    } else {
        None
    };
    let can_split = split_node_id.is_some()
        && CommandId::new("master.splitSubDocument")
            .is_ok_and(|cid| session.can_execute(&cid).enabled);

    let can_toggle_lock = active_rel_id.is_some()
        && CommandId::new("master.setSubDocumentLock")
            .is_ok_and(|cid| session.can_execute(&cid).enabled);

    OutlineMasterToolbarCaps {
        expanded,
        can_expand_collapse,
        can_create,
        create_start_block_id,
        can_insert,
        insert_after_block_id,
        can_unlink,
        unlink_rel_id,
        can_merge,
        merge_rel_ids,
        can_split,
        split_node_id,
        can_toggle_lock,
        active_rel_id,
        active_locked,
    }
}

pub(super) fn outline_slot_btn(
    id: &'static str,
    icon: IconName,
    label: String,
    state: &SlotState,
    on_slot: &SlotDispatcher,
) -> AnyElement {
    let tip = if !state.enabled && !state.disabled_reason.is_empty() {
        format!("{label} — {}", state.disabled_reason)
    } else {
        label.clone()
    };
    let dispatch = Rc::clone(on_slot);
    Button::new(SharedString::from(format!("outline-tb-{id}")))
        .icon(lucide_15_icon(icon))
        .label(label)
        .tooltip(tip)
        .disabled(!state.enabled)
        .small()
        .ghost()
        .on_click(move |_, window, cx| {
            dispatch(id, None, window, cx);
        })
        .into_any_element()
}

pub(super) fn render_show_level_dropdown(
    state: &OutlineViewState,
    cat: &Catalog,
    on_set_show_level: &OutlineLevelDispatcher,
) -> AnyElement {
    let active_label = match state.show_level {
        None => cat.translate("outline.allLevels"),
        Some(lvl) => {
            let s = lvl.to_string();
            cat.format("outline.levelN", &[("level", s.as_str())])
                .unwrap_or_else(|_| format!("Level {lvl}"))
        }
    };
    let show_lbl = cat.translate("outline.showLevel");
    let all_lbl = cat.translate("outline.allLevels");
    let current = state.show_level;
    let dispatch = Rc::clone(on_set_show_level);
    let level_labels: Vec<(u8, String)> = (1u8..=9u8)
        .map(|lvl| {
            let s = lvl.to_string();
            let text = cat
                .format("outline.levelN", &[("level", s.as_str())])
                .unwrap_or_else(|_| format!("Level {lvl}"));
            (lvl, text)
        })
        .collect();

    Button::new("outline-tb-show-level")
        .label(format!("{show_lbl}: {active_label}"))
        .small()
        .outline()
        .dropdown_menu(move |mut menu, _, _| {
            let d_all = Rc::clone(&dispatch);
            menu = menu.item(
                PopupMenuItem::new(all_lbl.clone())
                    .checked(current.is_none())
                    .on_click(move |_, window, cx| d_all(None, window, cx)),
            );
            menu = menu.separator();
            for (lvl, text) in &level_labels {
                let d_lvl = Rc::clone(&dispatch);
                let target = *lvl;
                menu = menu.item(
                    PopupMenuItem::new(text.clone())
                        .checked(current == Some(target))
                        .on_click(move |_, window, cx| d_lvl(Some(target), window, cx)),
                );
            }
            menu
        })
        .into_any_element()
}
