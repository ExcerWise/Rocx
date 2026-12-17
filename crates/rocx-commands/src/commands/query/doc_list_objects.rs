use super::{
    BTreeMap, BTreeSet, BlockBox, BodyScanAcc, CommandError, CompatibilityProfile,
    DEFAULT_OBJECT_LIMIT, DocumentLayout, DocumentObjectInventory, EditorSession, MAX_OBJECT_LIMIT,
    NodeId, NodeKind, NoteKind, NumberFormat, NumberingResolver, ObjectCommentEntry,
    ObjectImageEntry, ObjectNoteEntry, ObjectTableEntry, OoxmlElement, OoxmlNode, PartIndex,
    StoryScope, StyleCascade, Value, block_del_context_indexed, build_cascade,
    build_style_heading_fallbacks, core_properties_to_json, enclosing_paragraph_id,
    extract_drawing_name_and_alt, find_element_with_index, find_first_paragraph_in,
    handle_body_scan_element, json, list_comments, obj_or_empty, opt_str, opt_usize,
    project_final_paragraph_text, project_paragraph_text_in_context, read_app_properties_summary,
    read_core_properties, read_custom_properties, read_drawing_decorative,
    read_first_section_page_number_start, reject_unknown_keys, resolve_para_for_mode,
    resolve_paragraph_heading_level, resolve_story,
};

pub(super) fn collect_note_objects(
    session: &EditorSession,
    note_kind: NoteKind,
    ref_map: &BTreeMap<i32, NodeId>,
) -> Vec<ObjectNoteEntry> {
    let scope = StoryScope::NotesPart { note_kind };
    let Ok((_, part, _)) = resolve_story(session, &scope) else {
        return Vec::new();
    };
    let elem_name = match note_kind {
        NoteKind::Footnote => "footnote",
        NoteKind::Endnote => "endnote",
    };
    let mut out = Vec::new();
    for child in &part.root.children {
        let Some(el) = child.as_element() else {
            continue;
        };
        if !el.is_wml(elem_name) {
            continue;
        }
        let Some(note_id) = el
            .wml_attr("id")
            .and_then(|s| s.trim().parse::<i32>().ok())
            .filter(|&id| id > 0)
        else {
            continue;
        };
        let para_id = find_first_paragraph_in(el);
        let preview = para_id
            .and_then(|pid| find_element_with_index(part, &PartIndex::build(part), pid))
            .map(project_final_paragraph_text)
            .unwrap_or_default();
        let preview_trimmed: String = preview.chars().take(120).collect();
        out.push(ObjectNoteEntry {
            note_id,
            paragraph_id: para_id,
            ref_paragraph_id: ref_map.get(&note_id).copied(),
            preview: preview_trimmed,
        });
    }
    out
}

pub(crate) fn collect_document_object_inventory(
    session: &EditorSession,
) -> DocumentObjectInventory {
    let pkg = session.package();
    let main_id = pkg.main_part_id();
    let body_part = pkg.main_part();
    let body_idx = session.store().body().index();
    let first_para = body_idx.paragraphs().first().copied();

    let mut tables = Vec::with_capacity(body_idx.tables().len());
    for &tbl_id in body_idx.tables() {
        let Some(tbl) = find_element_with_index(body_part, body_idx, tbl_id) else {
            continue;
        };
        let rows: Vec<&OoxmlElement> = tbl
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .map(AsRef::as_ref)
            .filter(|e| e.kind == NodeKind::TableRow || e.is_wml("tr"))
            .collect();
        let cols = rows
            .iter()
            .map(|r| {
                r.children
                    .iter()
                    .filter_map(OoxmlNode::as_element)
                    .filter(|e| e.kind == NodeKind::TableCell || e.is_wml("tc"))
                    .count()
            })
            .max()
            .unwrap_or(0);
        tables.push(ObjectTableEntry {
            node_id: tbl_id,
            paragraph_id: find_first_paragraph_in(tbl),
            rows: rows.len(),
            cols,
        });
    }

    let mut images = Vec::with_capacity(body_idx.drawings().len());
    for &drawing_id in body_idx.drawings() {
        let Some(drawing) = find_element_with_index(body_part, body_idx, drawing_id) else {
            continue;
        };
        let (name, alt_text) = extract_drawing_name_and_alt(drawing);
        images.push(ObjectImageEntry {
            node_id: drawing_id,
            paragraph_id: enclosing_paragraph_id(body_idx, drawing_id),
            name,
            alt_text,
            decorative: read_drawing_decorative(drawing),
        });
    }

    let mut acc = BodyScanAcc::new(first_para);
    let mut stack: Vec<(&OoxmlElement, Option<NodeId>)> = vec![(&body_part.root, None)];
    while let Some((elem, cur_para)) = stack.pop() {
        let next_para = if elem.kind == NodeKind::Paragraph || elem.is_wml("p") {
            Some(elem.id)
        } else {
            cur_para
        };
        handle_body_scan_element(elem, cur_para, pkg, main_id, &mut acc);
        for child in elem.children.iter().rev() {
            if let Some(ce) = child.as_element() {
                stack.push((ce, next_para));
            }
        }
    }

    let footnotes = collect_note_objects(session, NoteKind::Footnote, &acc.footnote_refs);
    let endnotes = collect_note_objects(session, NoteKind::Endnote, &acc.endnote_refs);
    let comments = list_comments(pkg)
        .into_iter()
        .map(|c| {
            let pid = acc.comment_anchors.get(&c.id).copied();
            let preview: String = c.text.chars().take(120).collect();
            ObjectCommentEntry {
                comment_id: c.id,
                author: c.author,
                paragraph_id: pid,
                preview,
            }
        })
        .collect();

    DocumentObjectInventory {
        tables,
        images,
        bookmarks: acc.bookmarks,
        sections: acc.sections,
        hyperlinks: acc.hyperlinks,
        footnotes,
        endnotes,
        comments,
        fields: acc.fields,
    }
}

pub(super) fn exec_doc_get_properties(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &[])?;

    let pkg = session.package();
    let core = read_core_properties(pkg);
    let custom = read_custom_properties(pkg);
    let first_page_number = read_first_section_page_number_start(pkg);
    let app = read_app_properties_summary(pkg);
    let snap = session.snapshot();
    let pages = session
        .ensure_layout()
        .map_or(snap.page_count, |l| l.total_pages());
    let body_idx = session.store().body().index();

    Ok((
        false,
        json!({
            "core": core_properties_to_json(&core),
            "custom": custom,
            "firstPageNumber": first_page_number,
            "app": {
                "application": app.application,
                "appVersion": app.app_version,
                "template": app.template,
                "company": app.company,
                "pages": app.pages,
                "words": app.words,
                "characters": app.characters,
                "charactersWithSpaces": app.characters_with_spaces,
                "paragraphs": app.paragraphs,
                "lines": app.lines,
            },
            "stats": {
                "pages": pages,
                "words": snap.word_count,
                "characters": snap.char_count,
                "charactersNoSpaces": snap.char_count_no_spaces,
                "paragraphs": body_idx.paragraphs().len(),
                "tables": body_idx.tables().len(),
                "images": body_idx.drawings().len(),
            },
        }),
    ))
}

pub(super) fn validate_object_kind_filter(
    kind: Option<&str>,
) -> Result<Option<&str>, CommandError> {
    let Some(k) = kind else {
        return Ok(None);
    };
    match k {
        "all" => Ok(None),
        "tables" | "images" | "bookmarks" | "sections" | "hyperlinks" | "footnotes"
        | "endnotes" | "comments" | "fields" => Ok(Some(k)),
        other => Err(CommandError::BadRequest(format!(
            "unsupported object kind filter `{other}`"
        ))),
    }
}

pub(super) fn take_capped_json<T>(
    include: bool,
    items: &[T],
    limit: usize,
    truncated: &mut bool,
    map_fn: impl Fn(usize, &T) -> Value,
) -> Vec<Value> {
    if !include {
        return Vec::new();
    }
    if items.len() > limit {
        *truncated = true;
    }
    items
        .iter()
        .take(limit)
        .enumerate()
        .map(|(i, item)| map_fn(i, item))
        .collect()
}

pub(super) fn exec_doc_list_objects(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &["kind", "limit"])?;
    let filter_kind = validate_object_kind_filter(opt_str(map, "kind")?)?;
    let limit = opt_usize(map, "limit")?
        .unwrap_or(DEFAULT_OBJECT_LIMIT)
        .min(MAX_OBJECT_LIMIT);

    let inv = collect_document_object_inventory(session);
    let mut truncated = false;
    let include = |k: &str| filter_kind.is_none_or(|f| f == k);

    let tables = take_capped_json(
        include("tables"),
        &inv.tables,
        limit,
        &mut truncated,
        |i, t| json!({ "index": i, "nodeId": t.node_id.0, "paragraphId": t.paragraph_id.map(|p| p.0), "rows": t.rows, "cols": t.cols }),
    );
    let images = take_capped_json(
        include("images"),
        &inv.images,
        limit,
        &mut truncated,
        |i, img| json!({ "index": i, "nodeId": img.node_id.0, "paragraphId": img.paragraph_id.map(|p| p.0), "name": img.name, "altText": img.alt_text, "decorative": img.decorative }),
    );
    let bookmarks = take_capped_json(
        include("bookmarks"),
        &inv.bookmarks,
        limit,
        &mut truncated,
        |i, bm| json!({ "index": i, "id": bm.id, "name": bm.name, "paragraphId": bm.paragraph_id.map(|p| p.0) }),
    );
    let sections = take_capped_json(
        include("sections"),
        &inv.sections,
        limit,
        &mut truncated,
        |i, sec| json!({ "index": i, "number": sec.number, "paragraphId": sec.paragraph_id.map(|p| p.0), "breakType": sec.break_type }),
    );
    let hyperlinks = take_capped_json(
        include("hyperlinks"),
        &inv.hyperlinks,
        limit,
        &mut truncated,
        |i, hl| json!({ "index": i, "nodeId": hl.node_id.0, "paragraphId": hl.paragraph_id.0, "target": hl.target, "text": hl.text }),
    );
    let footnotes = take_capped_json(
        include("footnotes"),
        &inv.footnotes,
        limit,
        &mut truncated,
        |i, f| json!({ "index": i, "noteId": f.note_id, "paragraphId": f.paragraph_id.map(|p| p.0), "refParagraphId": f.ref_paragraph_id.map(|p| p.0), "preview": f.preview }),
    );
    let endnotes = take_capped_json(
        include("endnotes"),
        &inv.endnotes,
        limit,
        &mut truncated,
        |i, e| json!({ "index": i, "noteId": e.note_id, "paragraphId": e.paragraph_id.map(|p| p.0), "refParagraphId": e.ref_paragraph_id.map(|p| p.0), "preview": e.preview }),
    );
    let comments = take_capped_json(
        include("comments"),
        &inv.comments,
        limit,
        &mut truncated,
        |i, c| json!({ "index": i, "commentId": c.comment_id, "author": c.author, "paragraphId": c.paragraph_id.map(|p| p.0), "preview": c.preview }),
    );
    let fields = take_capped_json(
        include("fields"),
        &inv.fields,
        limit,
        &mut truncated,
        |i, fld| json!({ "index": i, "kind": fld.kind, "instruction": fld.instruction, "paragraphId": fld.paragraph_id.0 }),
    );

    Ok((
        false,
        json!({
            "tables": tables,
            "images": images,
            "bookmarks": bookmarks,
            "sections": sections,
            "hyperlinks": hyperlinks,
            "footnotes": footnotes,
            "endnotes": endnotes,
            "comments": comments,
            "fields": fields,
            "counts": {
                "tables": inv.tables.len(),
                "images": inv.images.len(),
                "bookmarks": inv.bookmarks.len(),
                "sections": inv.sections.len(),
                "hyperlinks": inv.hyperlinks.len(),
                "footnotes": inv.footnotes.len(),
                "endnotes": inv.endnotes.len(),
                "comments": inv.comments.len(),
                "fields": inv.fields.len(),
            },
            "truncated": truncated,
        }),
    ))
}

pub(super) fn validate_xref_target_kind(kind: Option<&str>) -> Result<Option<&str>, CommandError> {
    let Some(k) = kind else {
        return Ok(None);
    };
    match k {
        "all" => Ok(None),
        "heading" | "bookmark" | "caption" | "numberedItem" | "footnote" | "endnote" => Ok(Some(k)),
        other => Err(CommandError::BadRequest(format!(
            "unsupported cross-reference targetKind `{other}`"
        ))),
    }
}

pub(super) fn record_block_para_pages(
    blocks: &[BlockBox],
    page_num: &str,
    out: &mut BTreeMap<NodeId, String>,
) {
    for block in blocks {
        match block {
            BlockBox::Paragraph(p) => {
                out.entry(p.paragraph_id)
                    .or_insert_with(|| page_num.to_owned());
            }
            BlockBox::Table(tbl) => {
                for row in tbl.rows.iter() {
                    for cell in row.cells.iter() {
                        record_block_para_pages(&cell.blocks, page_num, out);
                    }
                }
            }
            BlockBox::SubDocument(_) => {}
        }
    }
}

pub(super) fn collect_layout_para_pages(layout: &DocumentLayout) -> BTreeMap<NodeId, String> {
    let mut out = BTreeMap::new();
    for page in layout.pages.iter() {
        for col in page.columns.iter() {
            record_block_para_pages(&col.blocks, &page.formatted_page_number, &mut out);
        }
    }
    out
}

pub(super) fn collect_para_bookmark_map(inv: &DocumentObjectInventory) -> BTreeMap<NodeId, String> {
    let mut out = BTreeMap::new();
    for bm in &inv.bookmarks {
        if let Some(pid) = bm.paragraph_id {
            out.entry(pid).or_insert_with(|| bm.name.clone());
        }
    }
    out
}

pub(super) fn collect_xref_headings(
    session: &EditorSession,
    cascade: &StyleCascade,
    para_bms: &BTreeMap<NodeId, String>,
    para_pages: &BTreeMap<NodeId, String>,
    out: &mut Vec<Value>,
) {
    let main_part = session.package().main_part();
    let body_idx = session.store().body().index();
    let mode = session.markup_mode();
    let filter = session.markup_filter();
    let heading_fallbacks = build_style_heading_fallbacks(session.package());
    for &pid in body_idx.paragraphs() {
        let ctx = block_del_context_indexed(main_part, body_idx, pid, mode, filter);
        if !ctx.visible {
            continue;
        }
        let Some(para) = find_element_with_index(main_part, body_idx, pid) else {
            continue;
        };
        let para_style = resolve_para_for_mode(cascade, para, mode);
        let Some(level) = resolve_paragraph_heading_level(para, &para_style, &heading_fallbacks)
        else {
            continue;
        };
        let text = project_paragraph_text_in_context(para, mode, filter, ctx);
        out.push(json!({
            "targetKind": "heading",
            "paragraphId": pid.0,
            "level": level,
            "bookmark": para_bms.get(&pid),
            "display": text.trim(),
            "pageNumber": para_pages.get(&pid),
        }));
    }
}

pub(super) fn collect_xref_bookmarks(
    inv: &DocumentObjectInventory,
    para_pages: &BTreeMap<NodeId, String>,
    out: &mut Vec<Value>,
) {
    for bm in &inv.bookmarks {
        out.push(json!({
            "targetKind": "bookmark",
            "paragraphId": bm.paragraph_id.map(|p| p.0),
            "bookmark": bm.name,
            "display": bm.name,
            "pageNumber": bm.paragraph_id.and_then(|pid| para_pages.get(&pid)),
        }));
    }
}

pub(super) fn collect_xref_captions(
    layout: &DocumentLayout,
    label_filter: Option<&str>,
    out: &mut Vec<Value>,
) {
    for cap in layout.caption_entries.iter() {
        if let Some(f) = label_filter
            && !cap.label.eq_ignore_ascii_case(f)
        {
            continue;
        }
        out.push(json!({
            "targetKind": "caption",
            "paragraphId": cap.paragraph_id.0,
            "label": cap.label,
            "seqValue": cap.seq_value,
            "bookmark": cap.bookmark,
            "display": cap.text,
            "pageNumber": cap.page_number,
        }));
    }
}

pub(super) fn collect_xref_numbered_items(
    session: &EditorSession,
    cascade: &StyleCascade,
    para_bms: &BTreeMap<NodeId, String>,
    para_pages: &BTreeMap<NodeId, String>,
    out: &mut Vec<Value>,
) {
    let pkg = session.package();
    let main_part = pkg.main_part();
    let body_idx = session.store().body().index();
    let mode = session.markup_mode();
    let filter = session.markup_filter();
    let compat = CompatibilityProfile::from_package(pkg);
    let mut resolver = NumberingResolver::from_package(pkg, &compat, cascade);

    for &pid in body_idx.paragraphs() {
        let ctx = block_del_context_indexed(main_part, body_idx, pid, mode, filter);
        if !ctx.visible {
            continue;
        }
        let Some(para) = find_element_with_index(main_part, body_idx, pid) else {
            continue;
        };
        let para_style = resolve_para_for_mode(cascade, para, mode);
        let Some(num_id) = para_style.num_id.as_deref() else {
            continue;
        };
        let Some(item) = resolver.advance(num_id, para_style.ilvl.unwrap_or(0).min(8)) else {
            continue;
        };
        if matches!(item.num_fmt, NumberFormat::Bullet | NumberFormat::None) {
            continue;
        }
        let text = project_paragraph_text_in_context(para, mode, filter, ctx);
        let display = format!("{} {}", item.marker_text, text.trim());
        out.push(json!({
            "targetKind": "numberedItem",
            "paragraphId": pid.0,
            "label": item.marker_text,
            "bookmark": para_bms.get(&pid),
            "display": display.trim(),
            "pageNumber": para_pages.get(&pid),
        }));
    }
}

pub(super) fn collect_xref_notes(
    notes: &[ObjectNoteEntry],
    target_kind: &str,
    para_bms: &BTreeMap<NodeId, String>,
    para_pages: &BTreeMap<NodeId, String>,
    out: &mut Vec<Value>,
) {
    for (idx, note) in notes.iter().enumerate() {
        let ord = idx.saturating_add(1).to_string();
        let pid = note.ref_paragraph_id.or(note.paragraph_id);
        let display = if note.preview.trim().is_empty() {
            ord.clone()
        } else {
            format!("{ord} {}", note.preview.trim())
        };
        out.push(json!({
            "targetKind": target_kind,
            "noteId": note.note_id,
            "paragraphId": pid.map(|p| p.0),
            "refParagraphId": note.ref_paragraph_id.map(|p| p.0),
            "label": ord,
            "bookmark": note.ref_paragraph_id.and_then(|p| para_bms.get(&p)),
            "display": display,
            "pageNumber": note.ref_paragraph_id.and_then(|p| para_pages.get(&p)),
        }));
    }
}

pub(super) fn exec_doc_cross_reference_targets(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &["targetKind", "label"])?;
    let filter_kind = validate_xref_target_kind(opt_str(map, "targetKind")?)?;
    let label_filter = opt_str(map, "label")?
        .map(str::trim)
        .filter(|s| !s.is_empty());

    let layout = session.ensure_print_layout_arc()?;
    let inv = collect_document_object_inventory(session);
    let cascade = build_cascade(session);
    let para_bms = collect_para_bookmark_map(&inv);
    let para_pages = collect_layout_para_pages(&layout);

    let mut caption_labels = BTreeSet::from([
        "Equation".to_owned(),
        "Figure".to_owned(),
        "Table".to_owned(),
    ]);
    for cap in layout.caption_entries.iter() {
        caption_labels.insert(cap.label.clone());
    }

    let want = |k: &str| filter_kind.is_none_or(|f| f == k);
    let mut targets = Vec::new();
    if want("heading") {
        collect_xref_headings(session, &cascade, &para_bms, &para_pages, &mut targets);
    }
    if want("bookmark") {
        collect_xref_bookmarks(&inv, &para_pages, &mut targets);
    }
    if want("caption") {
        collect_xref_captions(&layout, label_filter, &mut targets);
    }
    if want("numberedItem") {
        collect_xref_numbered_items(session, &cascade, &para_bms, &para_pages, &mut targets);
    }
    if want("footnote") {
        collect_xref_notes(
            &inv.footnotes,
            "footnote",
            &para_bms,
            &para_pages,
            &mut targets,
        );
    }
    if want("endnote") {
        collect_xref_notes(
            &inv.endnotes,
            "endnote",
            &para_bms,
            &para_pages,
            &mut targets,
        );
    }

    let labels: Vec<String> = caption_labels.into_iter().collect();
    Ok((
        false,
        json!({
            "targets": targets,
            "captionLabels": labels,
        }),
    ))
}
