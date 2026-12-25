use super::*;

/// Collects categorized document objects via `doc.listObjects` and computes per-heading
/// word/character counts against `layout` (when available).
#[must_use]
pub fn collect_object_navigator(
    session: &mut EditorSession,
    layout: Option<&DocumentLayout>,
) -> ObjectNavigatorModel {
    let payload = CommandId::new("doc.listObjects")
        .ok()
        .and_then(|id| {
            session
                .execute_command(CommandRequest::new(id, json!({})))
                .ok()
        })
        .map(|out| out.data)
        .unwrap_or(Value::Null);

    let maps = layout.map(index_layout_pages).unwrap_or_default();
    let page_map = &maps.para_pages;
    let subdoc_pages = &maps.subdoc_pages;
    let field_instrs = scan_body_field_instructions(session.package().main_part());
    let m18_scan = collect_m18_navigator_buckets(session.package(), &maps);
    let mut counts = BTreeMap::new();
    let mut categories = Vec::with_capacity(NavigatorObjectKind::ALL.len());
    for kind in NavigatorObjectKind::ALL {
        let items = match kind {
            NavigatorObjectKind::ShapesAndTextBoxes => m18_scan.shapes.clone(),
            NavigatorObjectKind::SmartArt => m18_scan.smart_art.clone(),
            NavigatorObjectKind::Equations => m18_scan.equations.clone(),
            NavigatorObjectKind::MediaOle => m18_scan.media_ole.clone(),
            NavigatorObjectKind::FormControls => m18_scan.form_controls.clone(),
            NavigatorObjectKind::Captions => {
                collect_caption_items(session, layout, &field_instrs, page_map)
            }
            NavigatorObjectKind::IndexEntries => {
                collect_index_entry_items(layout, &field_instrs, page_map)
            }
            NavigatorObjectKind::Citations => {
                collect_citation_items(session, &field_instrs, page_map)
            }
            NavigatorObjectKind::Subdocuments => {
                collect_subdocument_items(session, subdoc_pages, page_map)
            }
            _ => parse_category_items(&payload, kind, &maps),
        };
        let total_count = match kind {
            NavigatorObjectKind::ShapesAndTextBoxes
            | NavigatorObjectKind::SmartArt
            | NavigatorObjectKind::Equations
            | NavigatorObjectKind::MediaOle
            | NavigatorObjectKind::FormControls
            | NavigatorObjectKind::Captions
            | NavigatorObjectKind::IndexEntries
            | NavigatorObjectKind::Citations
            | NavigatorObjectKind::Subdocuments => items.len(),
            _ => payload
                .get("counts")
                .and_then(|c| c.get(kind.json_key()))
                .and_then(Value::as_u64)
                .and_then(|v| usize::try_from(v).ok())
                .unwrap_or(items.len()),
        };
        counts.insert(kind, total_count);
        categories.push(NavigatorCategoryGroup {
            kind,
            items,
            total_count,
        });
    }

    let truncated = payload
        .get("truncated")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let heading_stats = layout
        .map(|l| compute_heading_word_char_stats(session, l))
        .unwrap_or_default();

    ObjectNavigatorModel {
        categories,
        counts,
        heading_stats,
        truncated,
    }
}

/// Jumps the editor caret to `item` via `nav.goTo`, returning resolved target `pageIndex` if available.
pub fn jump_to_navigator_object(
    session: &mut EditorSession,
    item: &NavigatorObjectItem,
) -> Result<Option<usize>, CommandError> {
    if matches!(
        item.kind,
        NavigatorObjectKind::ShapesAndTextBoxes
            | NavigatorObjectKind::SmartArt
            | NavigatorObjectKind::Equations
            | NavigatorObjectKind::MediaOle
            | NavigatorObjectKind::FormControls
    ) {
        return jump_to_m18_navigator_item(session, item);
    }
    if matches!(
        item.kind,
        NavigatorObjectKind::Captions
            | NavigatorObjectKind::IndexEntries
            | NavigatorObjectKind::Citations
            | NavigatorObjectKind::Subdocuments
    ) {
        let pid = item.target_paragraph_id.ok_or_else(|| {
            CommandError::BadRequest(format!(
                "{} item has no target paragraph",
                item.kind.goto_kind()
            ))
        })?;
        let cmd_id = CommandId::new("nav.goTo")?;
        let outcome = session.execute_command(CommandRequest::new(
            cmd_id,
            json!({ "kind": item.kind.goto_kind(), "paragraphId": pid.0 }),
        ))?;
        let page_index = item.page_index.or_else(|| {
            outcome
                .data
                .get("pageIndex")
                .and_then(Value::as_u64)
                .and_then(|v| usize::try_from(v).ok())
        });
        return Ok(page_index);
    }
    let params = match (item.kind, item.bookmark_name.as_deref()) {
        (NavigatorObjectKind::Bookmarks, Some(name)) if !name.is_empty() => {
            json!({ "kind": "bookmark", "name": name })
        }
        _ => json!({ "kind": item.kind.goto_kind(), "value": item.index + 1 }),
    };
    let cmd_id = CommandId::new("nav.goTo")?;
    let outcome = session.execute_command(CommandRequest::new(cmd_id, params))?;
    if item.kind == NavigatorObjectKind::Images
        && let Some(nid) = item.target_node_id
    {
        let mut sel = session.selection().clone();
        sel.set_selected_drawing(Some(nid));
        let _ = session.set_selection(sel);
    }
    let page_index = item.page_index.or_else(|| {
        outcome
            .data
            .get("pageIndex")
            .and_then(Value::as_u64)
            .and_then(|v| usize::try_from(v).ok())
    });
    Ok(page_index)
}

pub(super) fn jump_to_m18_navigator_item(
    session: &mut EditorSession,
    item: &NavigatorObjectItem,
) -> Result<Option<usize>, CommandError> {
    let part_id = item
        .target_part_id
        .clone()
        .unwrap_or_else(|| session.package().main_part_id().clone());
    if let Some(target_node) = item.target_node_id {
        let exists = session
            .package()
            .part(&part_id)
            .is_some_and(|p| find_element_in_part(p, target_node).is_some());
        if !exists {
            return Err(CommandError::BadRequest(format!(
                "{} target `{target_node:?}` no longer exists",
                item.kind.goto_kind()
            )));
        }
    }
    let pid = item.target_paragraph_id.ok_or_else(|| {
        CommandError::BadRequest(format!(
            "{} item has no target paragraph",
            item.kind.goto_kind()
        ))
    })?;
    let mut page_index = item.page_index;
    if part_id == *session.package().main_part_id() {
        let cmd_id = CommandId::new("nav.goTo")?;
        let outcome = session.execute_command(CommandRequest::new(
            cmd_id,
            json!({ "kind": item.kind.goto_kind(), "paragraphId": pid.0 }),
        ))?;
        page_index = page_index.or_else(|| {
            outcome
                .data
                .get("pageIndex")
                .and_then(Value::as_u64)
                .and_then(|v| usize::try_from(v).ok())
        });
    } else if let Some(scope) = part_id_to_story_scope(session.package(), &part_id) {
        let caret = CaretPosition {
            part_id,
            paragraph_id: pid,
            utf16_offset: 0,
        };
        session.set_selection(DocumentSelection::collapsed(scope, caret))?;
    }
    match item.kind {
        NavigatorObjectKind::ShapesAndTextBoxes
        | NavigatorObjectKind::SmartArt
        | NavigatorObjectKind::MediaOle => {
            let mut sel = session.selection().clone();
            sel.set_selected_drawing(item.target_node_id);
            let _ = session.set_selection(sel);
        }
        NavigatorObjectKind::FormControls => {
            let mut sel = session.selection().clone();
            sel.set_selected_sdt(item.target_node_id);
            let _ = session.set_selection(sel);
        }
        _ => {}
    }
    Ok(page_index)
}

pub(super) fn story_part_ids_ordered(pkg: &OoxmlPackage) -> Vec<PartId> {
    let main_id = pkg.main_part_id().clone();
    let mut out = vec![main_id.clone()];
    for part_id in pkg.parts().keys() {
        if *part_id != main_id
            && !part_id.as_str().ends_with(".rels")
            && part_id_to_story_scope(pkg, part_id).is_some()
        {
            out.push(part_id.clone());
        }
    }
    out
}

pub(super) fn collect_m18_navigator_buckets(
    pkg: &OoxmlPackage,
    maps: &LayoutPageMaps,
) -> M18NavigatorBuckets {
    let mut buckets = M18NavigatorBuckets::default();
    for part_id in story_part_ids_ordered(pkg) {
        let Some(part) = pkg.part(&part_id) else {
            continue;
        };
        scan_m18_part_element(pkg, &part_id, &part.root, None, maps, &mut buckets);
    }
    for ctl in list_document_content_controls(pkg) {
        buckets.form_controls.push(build_form_control_nav_item(
            pkg,
            &ctl,
            buckets.form_controls.len(),
            &maps.para_pages,
        ));
    }
    buckets
}

pub(super) fn scan_m18_part_element(
    pkg: &OoxmlPackage,
    part_id: &PartId,
    elem: &OoxmlElement,
    cur_para: Option<NodeId>,
    maps: &LayoutPageMaps,
    buckets: &mut M18NavigatorBuckets,
) {
    let next_para = if elem.kind == NodeKind::Paragraph || elem.is_wml("p") {
        Some(elem.id)
    } else {
        cur_para
    };
    if elem.namespace == XmlNamespace::Omml
        && matches!(elem.local_name.as_ref(), "oMathPara" | "oMath")
    {
        let page_index = maps.resolve_page(Some(elem.id), next_para);
        let latex = omml_to_latex(elem);
        let label = if latex.trim().is_empty() {
            format!("Equation #{}", buckets.equations.len() + 1)
        } else {
            truncate_label(&latex)
        };
        buckets.equations.push(NavigatorObjectItem {
            kind: NavigatorObjectKind::Equations,
            index: buckets.equations.len(),
            label,
            detail: page_badge(page_index),
            target_paragraph_id: next_para,
            target_node_id: Some(elem.id),
            target_part_id: Some(part_id.clone()),
            bookmark_name: None,
            page_index,
        });
        return;
    }
    if elem.kind == NodeKind::Drawing || elem.kind == NodeKind::EmbeddedObject {
        record_m18_drawing_or_media(pkg, part_id, elem, next_para, maps, buckets);
    }
    for ch in &elem.children {
        if let Some(ce) = ch.as_element() {
            scan_m18_part_element(pkg, part_id, ce, next_para, maps, buckets);
        }
    }
}

pub(super) fn record_m18_drawing_or_media(
    pkg: &OoxmlPackage,
    part_id: &PartId,
    elem: &OoxmlElement,
    cur_para: Option<NodeId>,
    maps: &LayoutPageMaps,
    buckets: &mut M18NavigatorBuckets,
) {
    let page_index = maps.resolve_page(Some(elem.id), cur_para);
    if let Some(summary) = read_embedded_object_summary(pkg, part_id, elem, cur_para) {
        let lbl = if summary.label.trim().is_empty() {
            format!("{} #{}", summary.kind_badge, buckets.media_ole.len() + 1)
        } else {
            truncate_label(&summary.label)
        };
        let pg = page_badge(page_index);
        let detail = if pg.is_empty() {
            summary.kind_badge
        } else {
            format!("{} · {pg}", summary.kind_badge)
        };
        buckets.media_ole.push(NavigatorObjectItem {
            kind: NavigatorObjectKind::MediaOle,
            index: buckets.media_ole.len(),
            label: lbl,
            detail,
            target_paragraph_id: cur_para,
            target_node_id: Some(elem.id),
            target_part_id: Some(part_id.clone()),
            bookmark_name: None,
            page_index,
        });
        return;
    }
    if elem.kind != NodeKind::Drawing {
        return;
    }
    if let Some(spec) = read_smartart_spec(pkg, part_id, elem.id) {
        let first_lbl = spec
            .nodes
            .first()
            .map(|n| n.label.trim())
            .filter(|s| !s.is_empty());
        let raw = first_lbl.unwrap_or(spec.layout.as_id_str());
        buckets.smart_art.push(NavigatorObjectItem {
            kind: NavigatorObjectKind::SmartArt,
            index: buckets.smart_art.len(),
            label: truncate_label(raw),
            detail: page_badge(page_index),
            target_paragraph_id: cur_para,
            target_node_id: Some(elem.id),
            target_part_id: Some(part_id.clone()),
            bookmark_name: None,
            page_index,
        });
        return;
    }
    if let Some(shape) = read_shape_summary(pkg, part_id, elem.id) {
        let text = shape.body_text.trim();
        let raw = if !text.is_empty() {
            text
        } else if !shape.name.trim().is_empty() {
            shape.name.trim()
        } else if let Some(ref p) = shape.raw_preset {
            p.as_str()
        } else {
            "Shape"
        };
        buckets.shapes.push(NavigatorObjectItem {
            kind: NavigatorObjectKind::ShapesAndTextBoxes,
            index: buckets.shapes.len(),
            label: truncate_label(raw),
            detail: page_badge(page_index),
            target_paragraph_id: cur_para,
            target_node_id: Some(elem.id),
            target_part_id: Some(part_id.clone()),
            bookmark_name: None,
            page_index,
        });
    }
}

pub(super) fn build_form_control_nav_item(
    pkg: &OoxmlPackage,
    ctl: &ContentControlSummary,
    index: usize,
    page_map: &BTreeMap<NodeId, usize>,
) -> NavigatorObjectItem {
    let target_pid = pkg
        .part(&ctl.part_id)
        .and_then(|p| find_control_paragraph(p, ctl.sdt_id));
    let page_index = target_pid.and_then(|pid| page_map.get(&pid).copied());
    let kind_name = match &ctl.kind {
        ContentControlKind::PlainText => "Plain Text",
        ContentControlKind::RichText => "Rich Text",
        ContentControlKind::Checkbox { .. } => "Checkbox",
        ContentControlKind::Dropdown {
            combo_box: true, ..
        } => "Combo Box",
        ContentControlKind::Dropdown {
            combo_box: false, ..
        } => "Drop-Down",
        ContentControlKind::Date { .. } => "Date",
        ContentControlKind::Picture => "Picture",
        ContentControlKind::SignatureLine => "Signature Line",
        ContentControlKind::Group => "Group",
        ContentControlKind::Equation => "Equation",
        ContentControlKind::Citation => "Citation",
        ContentControlKind::Bibliography => "Bibliography",
        ContentControlKind::DocPartObj { .. } => "Building Block",
        ContentControlKind::DocPartList { .. } => "Building Block Gallery",
        ContentControlKind::RepeatingSection { .. } => "Repeating Section",
        ContentControlKind::RepeatingSectionItem => "Repeating Section Item",
    };
    let label = ctl
        .alias
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or_else(|| ctl.tag.as_deref().map(str::trim).filter(|s| !s.is_empty()))
        .map_or_else(|| format!("{kind_name} #{}", index + 1), truncate_label);
    let state_txt = match &ctl.kind {
        ContentControlKind::Checkbox { checked } => {
            if *checked {
                "[x]"
            } else {
                "[ ]"
            }
        }
        _ => ctl.current_value.trim(),
    };
    let pg = page_badge(page_index);
    let detail = match (state_txt.is_empty(), pg.is_empty()) {
        (false, false) => format!("{state_txt} · {pg}"),
        (false, true) => truncate_label(state_txt),
        (true, false) => pg,
        (true, true) => kind_name.to_owned(),
    };
    NavigatorObjectItem {
        kind: NavigatorObjectKind::FormControls,
        index,
        label,
        detail,
        target_paragraph_id: target_pid,
        target_node_id: Some(ctl.sdt_id),
        target_part_id: Some(ctl.part_id.clone()),
        bookmark_name: None,
        page_index,
    }
}

pub(super) fn find_control_paragraph(part: &OoxmlPart, target_id: NodeId) -> Option<NodeId> {
    fn walk_enclosing(
        elem: &OoxmlElement,
        target: NodeId,
        cur_p: Option<NodeId>,
    ) -> Option<NodeId> {
        let next_p = if elem.kind == NodeKind::Paragraph {
            Some(elem.id)
        } else {
            cur_p
        };
        if elem.id == target {
            return next_p;
        }
        elem.children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find_map(|c| walk_enclosing(c, target, next_p))
    }
    find_element_in_part(part, target_id)
        .and_then(first_paragraph_in_block)
        .or_else(|| walk_enclosing(&part.root, target_id, None))
}

/// Computes LibreOffice v25.8 style per-heading word & character counts across the section
/// owned by each heading (`start` up to the next heading of equal or higher level).
#[must_use]
pub fn compute_heading_word_char_stats(
    session: &EditorSession,
    layout: &DocumentLayout,
) -> Vec<HeadingCountStats> {
    let body_paragraphs = session.store().body().index().paragraphs();
    let main_part = session.package().main_part();

    let mut para_ord = BTreeMap::new();
    let mut prefix_words = Vec::with_capacity(body_paragraphs.len() + 1);
    let mut prefix_chars = Vec::with_capacity(body_paragraphs.len() + 1);
    prefix_words.push(0_usize);
    prefix_chars.push(0_usize);

    let method = session.word_count_method();
    for (ord, &pid) in body_paragraphs.iter().enumerate() {
        para_ord.insert(pid, ord);
        let (w, c) = find_element_in_part(main_part, pid).map_or((0, 0), |elem| {
            let text = project_final_paragraph_text(elem);
            (count_words_in_text(&text, method), text.chars().count())
        });
        let prev_w = prefix_words.last().copied().unwrap_or(0);
        let prev_c = prefix_chars.last().copied().unwrap_or(0);
        prefix_words.push(prev_w.saturating_add(w));
        prefix_chars.push(prev_c.saturating_add(c));
    }

    let headings: Vec<_> = layout
        .toc_entries
        .iter()
        .filter(|entry| entry.tc_identifier.is_none() && (1..=9).contains(&entry.level))
        .collect();

    let mut stats = Vec::with_capacity(headings.len());
    for (idx, h) in headings.iter().enumerate() {
        let Some(&start_ord) = para_ord.get(&h.target_paragraph_id) else {
            stats.push(HeadingCountStats {
                target_paragraph_id: h.target_paragraph_id,
                title: h.title.clone(),
                level: h.level,
                word_count: 0,
                char_count: 0,
            });
            continue;
        };
        let end_ord = headings
            .iter()
            .skip(idx + 1)
            .find_map(|next| {
                let next_ord = para_ord.get(&next.target_paragraph_id).copied()?;
                (next.level <= h.level && next_ord > start_ord).then_some(next_ord)
            })
            .unwrap_or(body_paragraphs.len());

        let word_count = prefix_words[end_ord].saturating_sub(prefix_words[start_ord]);
        let char_count = prefix_chars[end_ord].saturating_sub(prefix_chars[start_ord]);
        stats.push(HeadingCountStats {
            target_paragraph_id: h.target_paragraph_id,
            title: h.title.clone(),
            level: h.level,
            word_count,
            char_count,
        });
    }
    stats
}

pub(super) fn index_layout_pages(layout: &DocumentLayout) -> LayoutPageMaps {
    let mut maps = LayoutPageMaps::default();
    for page in layout.pages.iter() {
        for col in page.columns.iter() {
            index_blocks_pages(&col.blocks, page.page_index, 0, &mut maps);
        }
        for anc in page.floating_anchors.iter() {
            maps.drawing_pages
                .entry(anc.node_id)
                .or_insert(page.page_index);
            if let Some(db) = anc.drawing.as_ref() {
                maps.drawing_pages
                    .entry(db.node_id)
                    .or_insert(page.page_index);
                index_blocks_pages(&db.textbox_blocks, page.page_index, 1, &mut maps);
            }
        }
        index_blocks_pages(&page.footnotes, page.page_index, 0, &mut maps);
        index_blocks_pages(&page.endnotes, page.page_index, 0, &mut maps);
    }
    maps
}

pub(super) fn index_blocks_pages(
    blocks: &[BlockBox],
    page_index: usize,
    depth: usize,
    maps: &mut LayoutPageMaps,
) {
    if depth >= MAX_BLOCK_DEPTH {
        return;
    }
    for block in blocks {
        match block {
            BlockBox::Paragraph(para) => {
                maps.para_pages
                    .entry(para.paragraph_id)
                    .or_insert(page_index);
                for line in para.lines.iter() {
                    for sp in line.spacers.iter() {
                        match &sp.kind {
                            InlineSpacerKind::InlineDrawing(opt_db) => {
                                maps.drawing_pages.entry(sp.node_id).or_insert(page_index);
                                if let Some(db) = opt_db {
                                    maps.drawing_pages.entry(db.node_id).or_insert(page_index);
                                    index_blocks_pages(
                                        &db.textbox_blocks,
                                        page_index,
                                        depth + 1,
                                        maps,
                                    );
                                }
                            }
                            InlineSpacerKind::AttachmentCard(card) => {
                                maps.drawing_pages.entry(sp.node_id).or_insert(page_index);
                                maps.drawing_pages.entry(card.node_id).or_insert(page_index);
                            }
                            InlineSpacerKind::Equation(_) => {
                                maps.drawing_pages.entry(sp.node_id).or_insert(page_index);
                            }
                            _ => {}
                        }
                    }
                }
            }
            BlockBox::Table(table) => {
                for row in table.rows.iter() {
                    for cell in row.cells.iter() {
                        index_blocks_pages(&cell.blocks, page_index, depth + 1, maps);
                    }
                }
            }
            BlockBox::SubDocument(subdoc) => {
                maps.subdoc_pages
                    .entry(subdoc.node_id)
                    .or_insert(page_index);
            }
        }
    }
}

pub(super) fn collect_inline_text(root: &OoxmlElement, max_chars: usize) -> String {
    let mut out = String::new();
    let mut stack = vec![OoxmlNode::Element(std::sync::Arc::new(root.clone()))];
    while let Some(node) = stack.pop() {
        match node {
            OoxmlNode::Text(t) => {
                for ch in t.value.chars() {
                    if out.chars().count() >= max_chars {
                        return out;
                    }
                    out.push(ch);
                }
            }
            OoxmlNode::Element(el) => {
                for child in el.children.iter().rev() {
                    stack.push(child.clone());
                }
            }
        }
    }
    out
}

pub(crate) fn scan_body_field_instructions(part: &OoxmlPart) -> Vec<(NodeId, String)> {
    let mut out = Vec::new();
    let mut frames: Vec<(NodeId, String, bool)> = Vec::new();
    let mut stack: Vec<(&OoxmlElement, Option<NodeId>)> = vec![(&part.root, None)];

    while let Some((elem, cur_para)) = stack.pop() {
        if elem.is_wml("del")
            || elem.is_wml("moveFrom")
            || elem.is_wml("delInstrText")
            || matches!(
                elem.kind,
                NodeKind::RevisionDelete | NodeKind::RevisionMoveFrom
            )
        {
            continue;
        }
        let next_para = if elem.kind == NodeKind::Paragraph || elem.is_wml("p") {
            Some(elem.id)
        } else {
            cur_para
        };
        if let Some(pid) = cur_para {
            if elem.is_wml("fldSimple") {
                if let Some(instr) = elem.wml_attr("instr").map(str::trim)
                    && !instr.is_empty()
                {
                    out.push((pid, instr.to_owned()));
                }
            } else if elem.is_wml("fldChar") {
                match elem.wml_attr("fldCharType") {
                    Some("begin") => frames.push((pid, String::new(), true)),
                    Some("separate") => {
                        if let Some(top) = frames.last_mut() {
                            top.2 = false;
                        }
                    }
                    Some("end") => {
                        if let Some((f_pid, instr, _)) = frames.pop() {
                            let trimmed = instr.trim().to_owned();
                            if !trimmed.is_empty() {
                                out.push((f_pid, trimmed));
                            }
                        }
                    }
                    _ => {}
                }
            } else if elem.is_wml("instrText")
                && let Some((_, buf, true)) = frames.last_mut()
            {
                buf.push_str(&collect_inline_text(elem, 256));
            }
        }
        for child in elem.children.iter().rev() {
            if let Some(ce) = child.as_element() {
                stack.push((ce, next_para));
            }
        }
    }
    out
}
