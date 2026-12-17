use super::{
    BTreeMap, BlockDelContext, BodyScanAcc, CellSummaryAcc, MAX_INLINE_DEPTH,
    MAX_QUERY_RESPONSE_BYTES, MAX_WALK_DEPTH, MarkupFilter, MarkupViewMode, NodeId, NodeKind,
    ObjectBookmarkEntry, ObjectFieldEntry, ObjectHyperlinkEntry, ObjectSectionEntry, OoxmlElement,
    OoxmlNode, OoxmlPackage, PartId, PartIndex, QueryProjCtx, ResolvedParagraphStyle, RgbColor,
    RunCollectCtx, StyleCascade, TableWalkState, TablesBudget, UnderlineStyle, Value, XmlNamespace,
    block_del_context_indexed, elem_is_del, elem_is_ins, elem_is_move_from, elem_is_move_to,
    is_container_elem, json, json_escaped_char_len, leaf_char_atom, list_styles,
    project_paragraph_text_in_context, serialized_json_bytes, should_suppress_elem,
    truncate_to_json_bytes,
};

pub(super) fn slice_utf16_span(text: &str, u16_start: usize, u16_end: usize) -> &str {
    if u16_start >= u16_end || text.is_empty() {
        return "";
    }
    let mut byte_start = text.len();
    let mut byte_end = text.len();
    let mut utf16_pos = 0usize;
    for (byte_idx, ch) in text.char_indices() {
        let next_utf16 = utf16_pos.saturating_add(ch.len_utf16());
        if byte_start == text.len() && next_utf16 > u16_start {
            byte_start = byte_idx;
        }
        if utf16_pos >= u16_end {
            byte_end = byte_idx;
            break;
        }
        utf16_pos = next_utf16;
    }
    if byte_start >= byte_end {
        ""
    } else {
        &text[byte_start..byte_end]
    }
}

pub(super) fn resolve_para_for_mode(
    cascade: &StyleCascade,
    para: &OoxmlElement,
    mode: MarkupViewMode,
) -> ResolvedParagraphStyle {
    let ppr = find_direct_ppr(para);
    let p_style_id = ppr.and_then(|p| {
        p.children
            .iter()
            .find_map(|c| c.as_element().filter(|e| e.is_wml("pStyle")))
            .and_then(|e| e.wml_attr("val"))
    });
    cascade.resolve_paragraph_for_markup_mode(p_style_id, ppr, None, mode)
}

pub(super) fn find_direct_ppr(para: &OoxmlElement) -> Option<&OoxmlElement> {
    para.children
        .iter()
        .find_map(|c| c.as_element().filter(|e| e.is_wml("pPr")))
        .map(std::ops::Deref::deref)
}

pub(super) fn build_style_heading_fallbacks(pkg: &OoxmlPackage) -> BTreeMap<String, u8> {
    let mut map = BTreeMap::new();
    for def in list_styles(pkg) {
        if let Some(lvl) = heading_level_from_style_label(&def.style_id)
            .or_else(|| heading_level_from_style_label(&def.name))
        {
            map.insert(def.style_id, lvl);
        }
    }
    map
}

pub(super) fn heading_level_from_style_label(label: &str) -> Option<u8> {
    let norm = label.trim().to_ascii_lowercase();
    let suffix = norm
        .strip_prefix("heading")
        .map(str::trim)
        .filter(|s| !s.is_empty())?;
    let n = suffix.parse::<u8>().ok()?;
    (1..=9).contains(&n).then_some(n)
}

pub(super) fn resolve_paragraph_heading_level(
    para: &OoxmlElement,
    resolved: &ResolvedParagraphStyle,
    style_fallbacks: &BTreeMap<String, u8>,
) -> Option<u8> {
    if let Some(lvl) = resolved.outline_level {
        return (lvl <= 8).then_some(lvl + 1);
    }
    if direct_ppr_disables_outline(para) {
        return None;
    }
    let style_id = resolved.style_id.as_deref()?;
    style_fallbacks
        .get(style_id)
        .copied()
        .or_else(|| heading_level_from_style_label(style_id))
}

pub(super) fn direct_ppr_disables_outline(para: &OoxmlElement) -> bool {
    let Some(ppr) = find_direct_ppr(para) else {
        return false;
    };
    ppr.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("outlineLvl"))
        .and_then(|e| e.wml_attr("val"))
        .and_then(|v| v.trim().parse::<u8>().ok())
        .is_some_and(|lvl| lvl >= 9)
}

pub(super) fn collect_paragraph_runs(
    para: &OoxmlElement,
    ctx: &RunCollectCtx<'_>,
    block_ctx: BlockDelContext,
) -> Vec<Value> {
    if !block_ctx.visible {
        return Vec::new();
    }
    let mut runs = Vec::new();
    walk_runs_in_nodes(
        &para.children,
        0,
        ctx,
        true,
        block_ctx.allow_del_text,
        &mut runs,
    );
    runs
}

pub(super) fn walk_runs_in_nodes(
    nodes: &[OoxmlNode],
    depth: usize,
    ctx: &RunCollectCtx<'_>,
    in_proj: bool,
    allow_del: bool,
    out: &mut Vec<Value>,
) {
    if depth > MAX_INLINE_DEPTH || !in_proj {
        return;
    }
    for elem in nodes.iter().filter_map(OoxmlNode::as_element) {
        walk_run_elem(elem, depth, ctx, allow_del, out);
    }
}

pub(super) fn walk_run_elem(
    elem: &OoxmlElement,
    depth: usize,
    ctx: &RunCollectCtx<'_>,
    allow_del: bool,
    out: &mut Vec<Value>,
) {
    if depth > MAX_INLINE_DEPTH || elem.is_wml("txbxContent") || should_suppress_elem(elem) {
        return;
    }
    if elem_is_ins(elem) || elem_is_move_to(elem) || elem_is_del(elem) || elem_is_move_from(elem) {
        let is_ins_like = elem_is_ins(elem) || elem_is_move_to(elem);
        let author = elem.wml_attr("author").unwrap_or("");
        let (show, next_allow_del) =
            revision_visibility(ctx.mode, ctx.filter, is_ins_like, author, allow_del);
        if show {
            walk_runs_in_nodes(&elem.children, depth + 1, ctx, true, next_allow_del, out);
        }
        return;
    }
    if elem.kind == NodeKind::Run || (elem.kind == NodeKind::Generic && elem.is_wml("r")) {
        let mut text = String::new();
        collect_run_text(&elem.children, 0, allow_del, &mut text);
        if !text.is_empty() {
            out.push(build_run_json(elem, text, ctx));
        }
        return;
    }
    if elem.kind == NodeKind::ContentControl {
        if let Some(content) = elem
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|c| {
                c.kind == NodeKind::ContentControlContent
                    || (c.kind == NodeKind::Generic && c.is_wml("sdtContent"))
            })
        {
            walk_runs_in_nodes(&content.children, depth + 1, ctx, true, allow_del, out);
        }
        return;
    }
    if is_container_elem(elem) {
        walk_runs_in_nodes(&elem.children, depth + 1, ctx, true, allow_del, out);
    } else if let Some(ch) = leaf_char_atom(elem) {
        out.push(run_style_to_json(
            ch.to_string(),
            &ctx.para_style.default_run_style,
        ));
    }
}

pub(super) fn revision_visibility(
    mode: MarkupViewMode,
    filter: &MarkupFilter,
    is_ins_like: bool,
    author: &str,
    allow_del: bool,
) -> (bool, bool) {
    match mode {
        MarkupViewMode::NoMarkup | MarkupViewMode::SimpleMarkup => (is_ins_like, false),
        MarkupViewMode::Original => (!is_ins_like, !is_ins_like),
        MarkupViewMode::AllMarkup => {
            if is_ins_like {
                (true, allow_del)
            } else {
                let visible = filter.show_insertions_deletions && filter.is_author_visible(author);
                (visible, true)
            }
        }
    }
}

pub(super) fn collect_run_text(
    nodes: &[OoxmlNode],
    depth: usize,
    allow_del: bool,
    out: &mut String,
) {
    if depth > MAX_INLINE_DEPTH {
        return;
    }
    for elem in nodes.iter().filter_map(OoxmlNode::as_element) {
        if elem.is_wml("txbxContent") || should_suppress_elem(elem) {
            continue;
        }
        if elem.kind == NodeKind::DeletedText
            || (elem.kind == NodeKind::Generic && elem.is_wml("delText"))
        {
            if allow_del {
                push_node_text(elem, out);
            }
        } else if elem.kind == NodeKind::Text
            || (elem.kind == NodeKind::Generic && elem.is_wml("t"))
        {
            push_node_text(elem, out);
        } else if let Some(ch) = leaf_char_atom(elem) {
            out.push(ch);
        } else if is_container_elem(elem) {
            collect_run_text(&elem.children, depth + 1, allow_del, out);
        }
    }
}

pub(super) fn push_node_text(elem: &OoxmlElement, out: &mut String) {
    for child in &elem.children {
        if let Some(t) = child.as_text() {
            out.push_str(&t.value);
        }
    }
}

pub(super) fn build_run_json(run: &OoxmlElement, text: String, ctx: &RunCollectCtx<'_>) -> Value {
    let rpr = run
        .children
        .iter()
        .find_map(|c| c.as_element().filter(|e| e.is_wml("rPr")))
        .map(std::ops::Deref::deref);
    let r_style_id = rpr.and_then(|r| {
        r.children
            .iter()
            .find_map(|c| c.as_element().filter(|e| e.is_wml("rStyle")))
            .and_then(|e| e.wml_attr("val"))
    });
    let resolved = ctx.cascade.resolve_run_for_markup_mode(
        &ctx.para_style.default_run_style,
        r_style_id,
        rpr,
        ctx.mode,
    );
    run_style_to_json(text, &resolved)
}

pub(super) fn run_style_to_json(text: String, style: &rocx_layout::ResolvedRunStyle) -> Value {
    let color = style.color.map(format_rgb_hex);
    json!({
        "text": text,
        "bold": style.is_bold(),
        "italic": style.is_italic(),
        "underline": style.underline != UnderlineStyle::None,
        "strike": style.is_strike(),
        "fontFamily": style.font_family.as_deref(),
        "fontSizePt": f64::from(style.font_size_pt),
        "color": color,
    })
}

pub(super) fn format_rgb_hex(c: RgbColor) -> String {
    format!("{:02X}{:02X}{:02X}", c.r, c.g, c.b)
}

pub(super) fn append_projected_table(
    tables: &mut Vec<Value>,
    tbl: &OoxmlElement,
    index: usize,
    ctx: &QueryProjCtx<'_>,
    budget: &mut TablesBudget,
) -> bool {
    let sep = usize::from(!tables.is_empty());
    let available = MAX_QUERY_RESPONSE_BYTES.saturating_sub(budget.used_bytes.saturating_add(sep));
    if !tables.is_empty() && (budget.remaining_cells == 0 || available <= 160) {
        return false;
    }

    let row_elems: Vec<&OoxmlElement> = tbl
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .filter(|e| e.kind == NodeKind::TableRow || e.is_wml("tr"))
        .map(std::ops::Deref::deref)
        .collect();
    let row_count = row_elems.len();
    let col_count = compute_table_col_count(tbl, &row_elems);

    let mut state = TableWalkState {
        rows_json: Vec::with_capacity(row_count),
        emitted_in_table: 0,
        table_used_bytes: 128,
        cells_truncated: false,
        response_capped: false,
    };
    let is_first_table = tables.is_empty();
    for tr in row_elems {
        collect_table_row_cells(tr, ctx, is_first_table, available, budget, &mut state);
        if state.cells_truncated {
            break;
        }
    }

    if !is_first_table && state.emitted_in_table == 0 && state.response_capped {
        return false;
    }

    let table_val = json!({
        "index": index,
        "nodeId": tbl.id.0,
        "rowCount": row_count,
        "colCount": col_count,
        "rows": state.rows_json,
        "cellsTruncated": state.cells_truncated,
    });
    let actual_bytes = serialized_json_bytes(&table_val).saturating_add(sep);
    if !is_first_table && budget.used_bytes.saturating_add(actual_bytes) > MAX_QUERY_RESPONSE_BYTES
    {
        return false;
    }
    budget.used_bytes = budget.used_bytes.saturating_add(actual_bytes);
    tables.push(table_val);
    !state.response_capped
}

pub(super) fn collect_table_row_cells(
    tr: &OoxmlElement,
    ctx: &QueryProjCtx<'_>,
    is_first_table: bool,
    available: usize,
    budget: &mut TablesBudget,
    state: &mut TableWalkState,
) {
    let mut row_cells = Vec::new();
    for child in &tr.children {
        let Some(tc) = child
            .as_element()
            .filter(|e| e.kind == NodeKind::TableCell || e.is_wml("tc"))
        else {
            continue;
        };
        if state.emitted_in_table >= budget.per_table_max_cells || budget.remaining_cells == 0 {
            state.cells_truncated = true;
            if budget.remaining_cells == 0 {
                state.response_capped = true;
            }
            break;
        }
        let cell_summary = collect_cell_summary(tc, ctx, MAX_QUERY_RESPONSE_BYTES);
        let mut cell_val = json!({
            "paragraphIndices": cell_summary.paragraph_indices,
            "text": cell_summary.text,
        });
        let row_open = if row_cells.is_empty() { 3 } else { 0 };
        let cell_sep = usize::from(!row_cells.is_empty());
        let cell_bytes = serialized_json_bytes(&cell_val)
            .saturating_add(cell_sep)
            .saturating_add(row_open);
        if state.table_used_bytes.saturating_add(cell_bytes) > available {
            state.cells_truncated = true;
            state.response_capped = true;
            if is_first_table && state.emitted_in_table == 0 {
                let cell_budget = available
                    .saturating_sub(state.table_used_bytes)
                    .saturating_sub(row_open);
                truncate_single_cell_json(&mut cell_val, cell_budget);
                state.emitted_in_table += 1;
                budget.remaining_cells -= 1;
                row_cells.push(cell_val);
            }
            break;
        }
        state.table_used_bytes = state.table_used_bytes.saturating_add(cell_bytes);
        state.emitted_in_table += 1;
        budget.remaining_cells -= 1;
        row_cells.push(cell_val);
        if cell_summary.text_truncated {
            state.cells_truncated = true;
            state.response_capped = true;
            break;
        }
    }
    if !row_cells.is_empty() {
        state.rows_json.push(Value::Array(row_cells));
    }
}

pub(super) fn truncate_single_cell_json(cell: &mut Value, budget: usize) {
    let Value::Object(obj) = cell else {
        return;
    };
    let text_budget = budget.saturating_sub(128);
    if let Some(Value::String(s)) = obj.get("text") {
        let clipped = truncate_to_json_bytes(s, text_budget);
        obj.insert("text".to_owned(), Value::String(clipped));
    }
    while serde_json::to_vec(obj).map_or(true, |v| v.len() > budget) {
        if let Some(Value::String(s)) = obj.get("text")
            && !s.is_empty()
        {
            let half = s.chars().map(json_escaped_char_len).sum::<usize>() / 2;
            let clipped = truncate_to_json_bytes(s, half);
            obj.insert("text".to_owned(), Value::String(clipped));
            continue;
        }
        if let Some(Value::Array(indices)) = obj.get_mut("paragraphIndices")
            && !indices.is_empty()
        {
            let new_len = indices.len() / 2;
            indices.truncate(new_len);
            continue;
        }
        break;
    }
}

pub(super) fn compute_table_col_count(tbl: &OoxmlElement, rows: &[&OoxmlElement]) -> usize {
    let grid_cols = tbl
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("tblGrid"))
        .map_or(0, |grid| {
            grid.children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .filter(|e| e.is_wml("gridCol"))
                .count()
        });
    let max_row_cols = rows
        .iter()
        .map(|tr| {
            tr.children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .filter(|e| e.kind == NodeKind::TableCell || e.is_wml("tc"))
                .map(|tc| cell_grid_span(tc))
                .fold(0usize, usize::saturating_add)
        })
        .max()
        .unwrap_or(0);
    grid_cols.max(max_row_cols)
}

pub(super) fn cell_grid_span(tc: &OoxmlElement) -> usize {
    tc.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("tcPr"))
        .and_then(|tcpr| {
            tcpr.children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .find(|e| e.is_wml("gridSpan"))
        })
        .and_then(|gs| gs.wml_attr("val"))
        .and_then(|v| v.trim().parse::<usize>().ok())
        .map_or(1, |n| n.max(1))
}

pub(super) fn collect_cell_summary(
    tc: &OoxmlElement,
    ctx: &QueryProjCtx<'_>,
    max_text_bytes: usize,
) -> CellSummaryAcc {
    let mut acc = CellSummaryAcc {
        paragraph_indices: Vec::new(),
        text: String::new(),
        emitted_any: false,
        text_truncated: false,
    };
    walk_cell_paragraphs(&tc.children, 0, ctx, max_text_bytes, &mut acc);
    acc
}

pub(super) fn walk_cell_paragraphs(
    nodes: &[OoxmlNode],
    depth: usize,
    ctx: &QueryProjCtx<'_>,
    max_text_bytes: usize,
    acc: &mut CellSummaryAcc,
) {
    if depth > MAX_WALK_DEPTH || acc.text_truncated {
        return;
    }
    for elem in nodes.iter().filter_map(OoxmlNode::as_element) {
        if acc.text_truncated {
            break;
        }
        if elem.kind == NodeKind::Table || elem.is_wml("txbxContent") {
            continue;
        }
        if elem.kind == NodeKind::Paragraph {
            let del_ctx =
                block_del_context_indexed(ctx.part, ctx.index, elem.id, ctx.mode, ctx.filter);
            if del_ctx.visible {
                if let Some(ord) = ctx.index.paragraph_ordinal(elem.id) {
                    acc.paragraph_indices.push(ord);
                }
                if acc.emitted_any {
                    if acc.text.len() < max_text_bytes {
                        acc.text.push('\n');
                    } else {
                        acc.text_truncated = true;
                        break;
                    }
                }
                acc.emitted_any = true;
                let p_text = project_paragraph_text_in_context(elem, ctx.mode, ctx.filter, del_ctx);
                let remaining = max_text_bytes.saturating_sub(acc.text.len());
                if p_text.len() <= remaining {
                    acc.text.push_str(&p_text);
                } else {
                    acc.text
                        .push_str(&truncate_to_json_bytes(&p_text, remaining));
                    acc.text_truncated = true;
                    break;
                }
            }
            continue;
        }
        walk_cell_paragraphs(&elem.children, depth + 1, ctx, max_text_bytes, acc);
    }
}

pub(super) fn find_first_paragraph_in(root: &OoxmlElement) -> Option<NodeId> {
    let mut stack = vec![root];
    while let Some(elem) = stack.pop() {
        if elem.kind == NodeKind::Paragraph || elem.is_wml("p") {
            return Some(elem.id);
        }
        for child in elem.children.iter().rev() {
            if let Some(ce) = child.as_element() {
                stack.push(ce);
            }
        }
    }
    None
}

pub(super) fn enclosing_paragraph_id(index: &PartIndex, mut node_id: NodeId) -> Option<NodeId> {
    for _ in 0..512 {
        if index.paragraph_ordinal(node_id).is_some() {
            return Some(node_id);
        }
        node_id = index.parent_of(node_id)?;
    }
    None
}

pub(super) fn extract_drawing_name_and_alt(drawing: &OoxmlElement) -> (String, Option<String>) {
    let mut stack = vec![drawing];
    while let Some(elem) = stack.pop() {
        if elem.kind == NodeKind::DrawingDocPr
            || (elem.namespace == XmlNamespace::Wp && elem.local_name.as_ref() == "docPr")
        {
            let name = elem
                .attr(&XmlNamespace::None, "name")
                .unwrap_or("Image")
                .to_owned();
            let alt = elem
                .attr(&XmlNamespace::None, "descr")
                .filter(|s| !s.is_empty())
                .map(str::to_owned);
            return (name, alt);
        }
        for child in elem.children.iter().rev() {
            if let Some(ce) = child.as_element() {
                stack.push(ce);
            }
        }
    }
    ("Image".to_owned(), None)
}

pub(super) fn collect_plain_inline_text(root: &OoxmlElement, max_chars: usize) -> String {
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
                for ch in el.children.iter().rev() {
                    stack.push(ch.clone());
                }
            }
        }
    }
    out
}

pub(super) fn sect_break_type(sect_pr: &OoxmlElement) -> String {
    sect_pr
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("type"))
        .and_then(|e| e.wml_attr("val"))
        .unwrap_or("nextPage")
        .to_owned()
}

pub(super) fn scan_bookmark_or_link(
    elem: &OoxmlElement,
    cur_para: Option<NodeId>,
    pkg: &OoxmlPackage,
    main_id: &PartId,
    acc: &mut BodyScanAcc,
) -> bool {
    if elem.is_wml("bookmarkStart") {
        if let Some(name) = elem.wml_attr("name")
            && !name.is_empty()
            && name != "_GoBack"
        {
            acc.bookmarks.push(ObjectBookmarkEntry {
                id: elem.wml_attr("id").map(str::to_owned),
                name: name.to_owned(),
                paragraph_id: cur_para,
            });
        }
        return true;
    }
    if elem.is_wml("hyperlink") {
        if let Some(pid) = cur_para {
            let rel_target = elem
                .attr(&XmlNamespace::Rels, "id")
                .and_then(|rid| pkg.relationships().find_by_id(Some(main_id), rid))
                .map(|r| r.raw_target.clone());
            let anchor_target = elem.wml_attr("anchor").map(|a| format!("#{a}"));
            acc.hyperlinks.push(ObjectHyperlinkEntry {
                node_id: elem.id,
                paragraph_id: pid,
                target: rel_target.or(anchor_target).unwrap_or_default(),
                text: collect_plain_inline_text(elem, 120),
            });
        }
        return true;
    }
    false
}

pub(super) fn scan_field_element(elem: &OoxmlElement, pid: NodeId, acc: &mut BodyScanAcc) -> bool {
    if elem.is_wml("fldSimple") {
        let instr = elem.wml_attr("instr").unwrap_or("").trim().to_owned();
        acc.fields.push(ObjectFieldEntry {
            kind: "simple",
            instruction: instr,
            paragraph_id: pid,
        });
        return true;
    }
    if elem.is_wml("fldChar") {
        match elem.wml_attr("fldCharType") {
            Some("begin") => acc.active_complex_field = Some((pid, String::new())),
            Some("separate" | "end") => {
                if let Some((f_pid, instr)) = acc.active_complex_field.take() {
                    acc.fields.push(ObjectFieldEntry {
                        kind: "complex",
                        instruction: instr.trim().to_owned(),
                        paragraph_id: f_pid,
                    });
                }
            }
            _ => {}
        }
        return true;
    }
    if elem.is_wml("instrText") {
        if let Some((_, ref mut buf)) = acc.active_complex_field {
            buf.push_str(&collect_plain_inline_text(elem, 200));
        }
        return true;
    }
    false
}

pub(super) fn handle_body_scan_element(
    elem: &OoxmlElement,
    cur_para: Option<NodeId>,
    pkg: &OoxmlPackage,
    main_id: &PartId,
    acc: &mut BodyScanAcc,
) {
    if elem.is_wml("p") {
        if acc.pending_section_start {
            acc.sections.push(ObjectSectionEntry {
                number: acc.sections.len() + 1,
                paragraph_id: Some(elem.id),
                break_type: std::mem::take(&mut acc.pending_section_break),
            });
            acc.pending_section_start = false;
        }
        return;
    }
    if elem.is_wml("sectPr") && cur_para.is_some() {
        acc.pending_section_start = true;
        acc.pending_section_break = sect_break_type(elem);
        return;
    }
    if scan_bookmark_or_link(elem, cur_para, pkg, main_id, acc) {
        return;
    }
    let Some(pid) = cur_para else {
        return;
    };
    if scan_field_element(elem, pid, acc) {
        return;
    }
    if let Some(id) = elem
        .wml_attr("id")
        .and_then(|s| s.trim().parse::<i32>().ok())
    {
        if elem.is_wml("footnoteReference") {
            acc.footnote_refs.entry(id).or_insert(pid);
            return;
        }
        if elem.is_wml("endnoteReference") {
            acc.endnote_refs.entry(id).or_insert(pid);
            return;
        }
    }
    if (elem.is_wml("commentRangeStart") || elem.is_wml("commentReference"))
        && let Some(cid) = elem.wml_attr("id")
    {
        acc.comment_anchors.entry(cid.to_owned()).or_insert(pid);
    }
}
