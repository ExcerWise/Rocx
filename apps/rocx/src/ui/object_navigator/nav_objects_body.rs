use super::*;

pub(super) fn collect_caption_items(
    session: &EditorSession,
    layout: Option<&DocumentLayout>,
    field_instrs: &[(NodeId, String)],
    page_map: &BTreeMap<NodeId, usize>,
) -> Vec<NavigatorObjectItem> {
    if let Some(l) = layout {
        return l
            .caption_entries
            .iter()
            .enumerate()
            .map(|(index, cap)| {
                let raw_label = if cap.text.trim().is_empty() {
                    format!("{} {}", cap.label, cap.seq_value)
                } else {
                    cap.text.clone()
                };
                NavigatorObjectItem {
                    kind: NavigatorObjectKind::Captions,
                    index,
                    label: truncate_label(&raw_label),
                    detail: page_badge(Some(cap.page_index)),
                    target_paragraph_id: Some(cap.paragraph_id),
                    target_node_id: None,
                    target_part_id: None,
                    bookmark_name: cap.bookmark.clone(),
                    page_index: Some(cap.page_index),
                }
            })
            .collect();
    }
    let main_part = session.package().main_part();
    let mut seq_counts: BTreeMap<String, usize> = BTreeMap::new();
    let mut items = Vec::new();
    for (pid, instr) in field_instrs {
        if let FieldKind::Seq { identifier, .. } = parse_field_instruction(instr) {
            let count = seq_counts.entry(identifier.clone()).or_insert(0);
            *count += 1;
            let text = find_element_in_part(main_part, *pid)
                .map(project_final_paragraph_text)
                .unwrap_or_default();
            let raw_label = if text.trim().is_empty() {
                format!("{identifier} {count}")
            } else {
                text
            };
            let page_index = page_map.get(pid).copied();
            items.push(NavigatorObjectItem {
                kind: NavigatorObjectKind::Captions,
                index: items.len(),
                label: truncate_label(&raw_label),
                detail: page_badge(page_index),
                target_paragraph_id: Some(*pid),
                target_node_id: None,
                target_part_id: None,
                bookmark_name: None,
                page_index,
            });
        }
    }
    items
}

pub(super) fn collect_index_entry_items(
    layout: Option<&DocumentLayout>,
    field_instrs: &[(NodeId, String)],
    page_map: &BTreeMap<NodeId, usize>,
) -> Vec<NavigatorObjectItem> {
    if let Some(l) = layout {
        return l
            .index_entries
            .iter()
            .enumerate()
            .map(|(index, entry)| {
                let raw_label = if entry.text.trim().is_empty() {
                    entry.main_entry.as_str()
                } else {
                    entry.text.as_str()
                };
                let pg = page_badge(Some(entry.page_index));
                let detail = match entry.cross_ref_text.as_deref().map(str::trim) {
                    Some(xref) if !xref.is_empty() && !pg.is_empty() => format!("{xref} · {pg}"),
                    Some(xref) if !xref.is_empty() => truncate_label(xref),
                    _ => pg,
                };
                NavigatorObjectItem {
                    kind: NavigatorObjectKind::IndexEntries,
                    index,
                    label: truncate_label(raw_label),
                    detail,
                    target_paragraph_id: Some(entry.paragraph_id),
                    target_node_id: None,
                    target_part_id: None,
                    bookmark_name: None,
                    page_index: Some(entry.page_index),
                }
            })
            .collect();
    }
    let mut items = Vec::new();
    for (pid, instr) in field_instrs {
        if let FieldKind::Xe {
            text,
            main_entry,
            cross_ref_text,
            ..
        } = parse_field_instruction(instr)
        {
            let raw_label = if text.trim().is_empty() {
                main_entry
            } else {
                text
            };
            let page_index = page_map.get(pid).copied();
            let pg = page_badge(page_index);
            let detail = match cross_ref_text.as_deref().map(str::trim) {
                Some(xref) if !xref.is_empty() && !pg.is_empty() => format!("{xref} · {pg}"),
                Some(xref) if !xref.is_empty() => truncate_label(xref),
                _ => pg,
            };
            items.push(NavigatorObjectItem {
                kind: NavigatorObjectKind::IndexEntries,
                index: items.len(),
                label: truncate_label(&raw_label),
                detail,
                target_paragraph_id: Some(*pid),
                target_node_id: None,
                target_part_id: None,
                bookmark_name: None,
                page_index,
            });
        }
    }
    items
}

pub(super) fn collect_citation_items(
    session: &EditorSession,
    field_instrs: &[(NodeId, String)],
    page_map: &BTreeMap<NodeId, usize>,
) -> Vec<NavigatorObjectItem> {
    let bib = read_bibliography_from_package(session.package());
    let mut tag_ordinals: BTreeMap<String, usize> = BTreeMap::new();
    let mut items = Vec::new();
    for (pid, instr) in field_instrs {
        if let FieldKind::Citation {
            tag,
            pages,
            suppress_author,
            suppress_year,
            suppress_title,
        } = parse_field_instruction(instr)
        {
            let next_ord = tag_ordinals.len() + 1;
            let ieee_idx = *tag_ordinals.entry(tag.clone()).or_insert(next_ord);
            let display = bib.sources.get(&tag).map_or_else(
                || tag.clone(),
                |src| {
                    format_inline_citation(
                        src,
                        bib.selected_style,
                        Some(ieee_idx),
                        pages.as_deref(),
                        suppress_author,
                        suppress_year,
                        suppress_title,
                    )
                },
            );
            let page_index = page_map.get(pid).copied();
            items.push(NavigatorObjectItem {
                kind: NavigatorObjectKind::Citations,
                index: items.len(),
                label: truncate_label(&display),
                detail: page_badge(page_index),
                target_paragraph_id: Some(*pid),
                target_node_id: None,
                target_part_id: None,
                bookmark_name: None,
                page_index,
            });
        }
    }
    items
}

pub(super) fn first_paragraph_in_block(elem: &OoxmlElement) -> Option<NodeId> {
    if elem.kind == NodeKind::Paragraph || elem.is_wml("p") {
        return Some(elem.id);
    }
    let mut stack = vec![elem];
    while let Some(cur) = stack.pop() {
        if cur.kind == NodeKind::Paragraph || cur.is_wml("p") {
            return Some(cur.id);
        }
        for child in cur.children.iter().rev() {
            if let Some(ce) = child.as_element() {
                stack.push(ce);
            }
        }
    }
    None
}

pub(super) fn collect_subdoc_ids_in_elem(elem: &OoxmlElement, depth: usize, out: &mut Vec<NodeId>) {
    if depth > 16 {
        return;
    }
    for child in &elem.children {
        if let Some(ce) = child.as_element() {
            if ce.kind == NodeKind::SubDoc || ce.is_wml("subDoc") {
                out.push(ce.id);
            } else {
                collect_subdoc_ids_in_elem(ce, depth + 1, out);
            }
        }
    }
}

pub(super) fn walk_subdoc_target_block(
    el: &OoxmlElement,
    depth: usize,
    last_para: &mut Option<NodeId>,
    leading_subdocs: &mut Vec<NodeId>,
    map: &mut BTreeMap<NodeId, NodeId>,
) {
    if depth > 16 || el.is_wml("sectPr") {
        return;
    }
    if el.kind == NodeKind::SubDoc || el.is_wml("subDoc") {
        if let Some(pid) = *last_para {
            map.insert(el.id, pid);
        } else {
            leading_subdocs.push(el.id);
        }
        return;
    }
    if el.kind == NodeKind::Paragraph || el.is_wml("p") {
        let mut subdocs_in_para = Vec::new();
        collect_subdoc_ids_in_elem(el, 0, &mut subdocs_in_para);
        let has_text = !project_final_paragraph_text(el).trim().is_empty();
        if !subdocs_in_para.is_empty() && !has_text {
            for sid in subdocs_in_para {
                if let Some(pid) = *last_para {
                    map.insert(sid, pid);
                } else {
                    leading_subdocs.push(sid);
                }
            }
            return;
        }
        for sid in leading_subdocs.drain(..) {
            map.insert(sid, el.id);
        }
        for sid in subdocs_in_para {
            map.insert(sid, el.id);
        }
        *last_para = Some(el.id);
        return;
    }
    if (el.kind == NodeKind::ContentControl || el.is_wml("sdt"))
        && let Some(content) = el
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|c| c.kind == NodeKind::ContentControlContent || c.is_wml("sdtContent"))
    {
        for child in &content.children {
            if let Some(ce) = child.as_element() {
                walk_subdoc_target_block(ce, depth + 1, last_para, leading_subdocs, map);
            }
        }
        return;
    }
    if let Some(pid) = first_paragraph_in_block(el) {
        for sid in leading_subdocs.drain(..) {
            map.insert(sid, pid);
        }
        *last_para = Some(pid);
    }
}

pub(super) fn resolve_subdoc_target_paragraphs(
    session: &EditorSession,
) -> BTreeMap<NodeId, NodeId> {
    let mut map = BTreeMap::new();
    let Some(body) = session
        .package()
        .main_part()
        .root
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.kind == NodeKind::Body || e.is_wml("body"))
    else {
        return map;
    };

    let mut last_para: Option<NodeId> = None;
    let mut leading_subdocs: Vec<NodeId> = Vec::new();
    for child in &body.children {
        if let Some(el) = child.as_element() {
            walk_subdoc_target_block(el, 0, &mut last_para, &mut leading_subdocs, &mut map);
        }
    }
    map
}

pub(super) fn collect_subdocument_items(
    session: &EditorSession,
    subdoc_pages: &BTreeMap<NodeId, usize>,
    page_map: &BTreeMap<NodeId, usize>,
) -> Vec<NavigatorObjectItem> {
    let subdocs = list_master_subdocs(session.package());
    if subdocs.is_empty() {
        return Vec::new();
    }
    let target_paras = resolve_subdoc_target_paragraphs(session);
    subdocs
        .into_iter()
        .enumerate()
        .map(|(index, entry)| {
            let target_pid = target_paras.get(&entry.node_id).copied();
            let page_index = subdoc_pages
                .get(&entry.node_id)
                .copied()
                .or_else(|| target_pid.and_then(|pid| page_map.get(&pid).copied()));
            let raw_label = if entry.target_path.trim().is_empty() {
                format!("#{}", index + 1)
            } else {
                entry.target_path
            };
            NavigatorObjectItem {
                kind: NavigatorObjectKind::Subdocuments,
                index,
                label: truncate_label(&raw_label),
                detail: page_badge(page_index),
                target_paragraph_id: target_pid,
                target_node_id: None,
                target_part_id: None,
                bookmark_name: None,
                page_index,
            }
        })
        .collect()
}

pub(super) fn parse_category_items(
    payload: &Value,
    kind: NavigatorObjectKind,
    maps: &LayoutPageMaps,
) -> Vec<NavigatorObjectItem> {
    let Some(arr) = payload.get(kind.json_key()).and_then(Value::as_array) else {
        return Vec::new();
    };
    arr.iter()
        .enumerate()
        .map(|(fallback_idx, entry)| parse_single_item(kind, fallback_idx, entry, maps))
        .collect()
}

pub(super) fn parse_node_id(entry: &Value, key: &str) -> Option<NodeId> {
    entry.get(key).and_then(Value::as_u64).map(NodeId)
}

pub(super) fn truncate_label(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.chars().count() <= MAX_LABEL_CHARS {
        return trimmed.to_owned();
    }
    let mut out: String = trimmed.chars().take(MAX_LABEL_CHARS - 1).collect();
    out.push('…');
    out
}

pub(super) fn page_badge(page_index: Option<usize>) -> String {
    page_index.map_or_else(String::new, |p| format!("p. {}", p + 1))
}

pub(super) fn parse_single_item(
    kind: NavigatorObjectKind,
    fallback_idx: usize,
    entry: &Value,
    maps: &LayoutPageMaps,
) -> NavigatorObjectItem {
    let index = entry
        .get("index")
        .and_then(Value::as_u64)
        .and_then(|v| usize::try_from(v).ok())
        .unwrap_or(fallback_idx);
    let target_pid = match kind {
        NavigatorObjectKind::Footnotes | NavigatorObjectKind::Endnotes => {
            parse_node_id(entry, "refParagraphId").or_else(|| parse_node_id(entry, "paragraphId"))
        }
        _ => parse_node_id(entry, "paragraphId"),
    };
    let target_node_id = parse_node_id(entry, "nodeId");
    let page_index = maps.resolve_page(target_node_id, target_pid);
    let (label, detail, bookmark_name) = format_item_text(kind, index, entry, page_index);
    NavigatorObjectItem {
        kind,
        index,
        label,
        detail,
        target_paragraph_id: target_pid,
        target_node_id,
        target_part_id: None,
        bookmark_name,
        page_index,
    }
}

pub(super) fn str_field<'a>(entry: &'a Value, key: &str) -> &'a str {
    entry.get(key).and_then(Value::as_str).unwrap_or("")
}

pub(super) fn format_item_text(
    kind: NavigatorObjectKind,
    index: usize,
    entry: &Value,
    page_index: Option<usize>,
) -> (String, String, Option<String>) {
    let num = index + 1;
    let pg = page_badge(page_index);
    match kind {
        NavigatorObjectKind::Tables => {
            let rows = entry.get("rows").and_then(Value::as_u64).unwrap_or(0);
            let cols = entry.get("cols").and_then(Value::as_u64).unwrap_or(0);
            (format!("#{num} ({rows}×{cols})"), pg, None)
        }
        NavigatorObjectKind::Images => {
            let name = str_field(entry, "name").trim();
            let alt = str_field(entry, "altText").trim();
            let lbl = if !name.is_empty() {
                truncate_label(name)
            } else if !alt.is_empty() {
                truncate_label(alt)
            } else {
                format!("#{num}")
            };
            (lbl, pg, None)
        }
        NavigatorObjectKind::Bookmarks => {
            let name = str_field(entry, "name").trim();
            let lbl = if name.is_empty() {
                format!("#{num}")
            } else {
                truncate_label(name)
            };
            (lbl, pg, (!name.is_empty()).then(|| name.to_owned()))
        }
        NavigatorObjectKind::Sections => {
            let sec_num = entry
                .get("number")
                .and_then(Value::as_u64)
                .unwrap_or(num as u64);
            let brk = str_field(entry, "breakType");
            let detail = if brk.is_empty() {
                pg
            } else if pg.is_empty() {
                brk.to_owned()
            } else {
                format!("{brk} · {pg}")
            };
            (format!("#{sec_num}"), detail, None)
        }
        NavigatorObjectKind::Hyperlinks => {
            let text = str_field(entry, "text").trim();
            let target = str_field(entry, "target").trim();
            let lbl = if !text.is_empty() {
                truncate_label(text)
            } else if !target.is_empty() {
                truncate_label(target)
            } else {
                format!("#{num}")
            };
            let detail = if !target.is_empty() {
                truncate_label(target)
            } else {
                pg
            };
            (lbl, detail, None)
        }
        NavigatorObjectKind::Footnotes | NavigatorObjectKind::Endnotes => {
            let note_id = entry
                .get("noteId")
                .and_then(Value::as_i64)
                .unwrap_or(num as i64);
            let preview = str_field(entry, "preview").trim();
            let lbl = if preview.is_empty() {
                format!("[{note_id}]")
            } else {
                format!("[{note_id}] {}", truncate_label(preview))
            };
            (lbl, pg, None)
        }
        NavigatorObjectKind::Comments => {
            let author = str_field(entry, "author").trim();
            let preview = str_field(entry, "preview").trim();
            let lbl = match (author.is_empty(), preview.is_empty()) {
                (false, false) => format!("{author}: {}", truncate_label(preview)),
                (false, true) => author.to_owned(),
                (true, false) => truncate_label(preview),
                (true, true) => format!("#{num}"),
            };
            (lbl, pg, None)
        }
        NavigatorObjectKind::Fields => {
            let fkind = str_field(entry, "kind").trim();
            let instr = str_field(entry, "instruction").trim();
            let lbl = if !instr.is_empty() {
                truncate_label(instr)
            } else if !fkind.is_empty() {
                fkind.to_owned()
            } else {
                format!("#{num}")
            };
            (lbl, pg, None)
        }
        NavigatorObjectKind::Captions
        | NavigatorObjectKind::IndexEntries
        | NavigatorObjectKind::Citations
        | NavigatorObjectKind::Subdocuments
        | NavigatorObjectKind::ShapesAndTextBoxes
        | NavigatorObjectKind::SmartArt
        | NavigatorObjectKind::Equations
        | NavigatorObjectKind::MediaOle
        | NavigatorObjectKind::FormControls => {
            let text = str_field(entry, "label").trim();
            let lbl = if text.is_empty() {
                format!("#{num}")
            } else {
                truncate_label(text)
            };
            (lbl, pg, None)
        }
    }
}

/// Renders the categorized collapsible Object Navigator tree for `NavigationTabKind::Objects`.
#[must_use]
pub fn render_nav_objects_body(
    model: &ObjectNavigatorModel,
    collapsed: &BTreeSet<NavigatorObjectKind>,
    vis: &FeatureVisibility,
    cat: &Catalog,
    on_toggle_category: NavigatorCategoryToggleCallback,
    on_jump_object: NavigatorObjectJumpCallback,
    cx: &App,
) -> AnyElement {
    let mut list = v_flex()
        .flex_1()
        .min_h_0()
        .w_full()
        .overflow_y_scrollbar()
        .py_2()
        .pl_2()
        .pr(px(nav_scroll_content_padding_right_px(8.0)))
        .gap_1();

    let visible_categories: Vec<_> = model
        .categories
        .iter()
        .filter(|g| vis.is_navigator_kind_visible(g.kind))
        .collect();
    let visible_total: usize = visible_categories.iter().map(|g| g.items.len()).sum();

    if visible_total == 0 {
        return list
            .child(
                div()
                    .p_2()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(cat.translate("navigator.empty")),
            )
            .into_any_element();
    }

    for group in visible_categories {
        let kind = group.kind;
        let is_collapsed = collapsed.contains(&kind) || group.items.is_empty();
        let chevron = if is_collapsed {
            IconName::ChevronRight
        } else {
            IconName::ChevronDown
        };
        let toggle_cb = Rc::clone(&on_toggle_category);
        let category_header = div()
            .id(SharedString::from(format!(
                "nav-obj-cat-{}",
                kind.json_key()
            )))
            .px_2()
            .py_1()
            .rounded_sm()
            .when(!group.items.is_empty(), |el| el.cursor_pointer())
            .on_click(move |_, window, cx| toggle_cb(kind, window, cx))
            .child(
                h_flex()
                    .w_full()
                    .min_w_0()
                    .flex_row_dir(cx)
                    .justify_between()
                    .items_center()
                    .gap_1p5()
                    .child(
                        h_flex()
                            .flex_1()
                            .flex_row_dir(cx)
                            .items_center()
                            .gap_1p5()
                            .min_w_0()
                            .child(lucide_15_icon(chevron).size(px(12.0)))
                            .child(lucide_15_icon(kind.icon()).size(px(13.0)))
                            .child(
                                div()
                                    .min_w_0()
                                    .text_xs()
                                    .font_weight(FontWeight::MEDIUM)
                                    .truncate()
                                    .child(cat.translate(kind.i18n_key())),
                            ),
                    )
                    .child(
                        div()
                            .flex_none()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(format!("{}", group.total_count)),
                    ),
            );
        list = list.child(category_header);

        if !is_collapsed {
            for (idx, item) in group.items.iter().enumerate() {
                let jump_cb = Rc::clone(&on_jump_object);
                let item_cloned = item.clone();
                let detail = item.detail.clone();
                list = list.child(
                    div()
                        .id(SharedString::from(format!(
                            "nav-obj-item-{}-{idx}",
                            kind.json_key()
                        )))
                        .px_2()
                        .py_0p5()
                        .ps(px(22.0), cx)
                        .rounded_sm()
                        .cursor_pointer()
                        .on_click(move |_, window, cx| jump_cb(item_cloned.clone(), window, cx))
                        .child(
                            h_flex()
                                .w_full()
                                .min_w_0()
                                .flex_row_dir(cx)
                                .justify_between()
                                .items_center()
                                .gap_2()
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .text_xs()
                                        .truncate()
                                        .child(item.label.clone()),
                                )
                                .when(!detail.is_empty(), |row| {
                                    row.child(
                                        div()
                                            .flex_none()
                                            .text_xs()
                                            .text_color(cx.theme().muted_foreground)
                                            .child(detail),
                                    )
                                }),
                        ),
                );
            }
        }
    }

    list.into_any_element()
}
