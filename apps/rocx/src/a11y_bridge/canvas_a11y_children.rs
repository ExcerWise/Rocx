use super::{
    A11yBlockNode, A11yDocumentSnapshot, A11ySubtreeBuilder, A11ySubtreeSink, A11yTextRunSummary,
    A11yTextSelectionSummary, A11yTreeEmitter, BTreeMap, BTreeSet, Bounds, CaretPosition,
    DesktopChromeState, DocumentLayout, DocumentViewMode, DocumentViewportGeometry, EditorSession,
    HostChromeRouter, Locale, MAX_STYLE_CHAIN_DEPTH, NodeId, OoxmlElement, OoxmlNode, ParagraphBox,
    Pixels, PositionedRun, PositionedRunKind, ProjectionViewport, SnapshotCollector,
    StyleDefinition, TextPosition, TextSelection, XmlNamespace, catalog, point, px, size,
};

pub(super) fn translate_bounds(bounds: &mut Option<Bounds<Pixels>>, dx: Pixels, dy: Pixels) {
    if let Some(b) = bounds {
        b.origin.x += dx;
        b.origin.y += dy;
    }
}

pub(super) fn translate_block_node(node: &mut A11yBlockNode, dx: Pixels, dy: Pixels) {
    match node {
        A11yBlockNode::Heading { .. } => {}
        A11yBlockNode::List { items } => {
            for item in items {
                translate_bounds(&mut item.bounds_px, dx, dy);
            }
        }
        A11yBlockNode::Table { rows, .. } => {
            for row in rows {
                translate_bounds(&mut row.bounds_px, dx, dy);
                for cell in &mut row.cells {
                    translate_bounds(&mut cell.bounds_px, dx, dy);
                    for child in &mut cell.blocks {
                        translate_block_node(child, dx, dy);
                    }
                }
            }
        }
        A11yBlockNode::Paragraph { links, images, .. } => {
            for link in links {
                translate_bounds(&mut link.bounds_px, dx, dy);
            }
            for image in images {
                translate_bounds(&mut image.bounds_px, dx, dy);
            }
        }
    }
}

/// Returns `(feature_label_key, canonical_slot_id)` for a toggleable slot or command ID.
#[must_use]
pub fn toggle_announcement_slot_spec(
    slot_or_command_id: &str,
) -> Option<(&'static str, &'static str)> {
    match slot_or_command_id {
        "text.bold" => Some(("formattingBar.bold", "text.bold")),
        "text.italic" => Some(("formattingBar.italic", "text.italic")),
        "text.underline" => Some(("formattingBar.underline", "text.underline")),
        "text.strike" => Some(("formattingBar.strikethrough", "text.strike")),
        "text.subscript" => Some(("formattingBar.subscript", "text.subscript")),
        "text.superscript" => Some(("formattingBar.superscript", "text.superscript")),
        "paragraph.listBullet" => Some(("lists.bulletList", "paragraph.listBullet")),
        "paragraph.listOrdered" => Some(("lists.numberedList", "paragraph.listOrdered")),
        "view.ruler" => Some(("ruler.horizontal", "view.ruler")),
        "view.paragraphMarks" => Some(("formattingBar.paragraphMarks", "view.paragraphMarks")),
        "view.styleSpotlight" | "view.toggleStyleSpotlight" => {
            Some(("view.styleSpotlight", "view.styleSpotlight"))
        }
        "view.languageTags" | "view.toggleLanguageTags" => {
            Some(("view.languageTags", "view.languageTags"))
        }
        _ => None,
    }
}

/// Returns the `rocx-i18n` feature label key for a toggleable slot/command, if supported.
#[must_use]
pub fn toggle_feature_label_key(slot_or_command_id: &str) -> Option<&'static str> {
    toggle_announcement_slot_spec(slot_or_command_id).map(|(label_key, _)| label_key)
}

/// Resolves live slot state using the canonical `SlotId` and formats a localized toggle announcement.
#[must_use]
pub fn build_toggle_slot_announcement(
    session: &EditorSession,
    chrome: &DesktopChromeState,
    slot_or_command_id: &str,
) -> Option<String> {
    let (feature_key, canonical_slot_id) = toggle_announcement_slot_spec(slot_or_command_id)?;
    let active = HostChromeRouter::slot_state(session, chrome, canonical_slot_id).active;
    Some(format_toggle_announcement(
        session.locale(),
        feature_key,
        active,
    ))
}

/// Formats a localized `"<Feature> on"` / `"<Feature> off"` announcement.
#[must_use]
pub fn format_toggle_announcement(locale: Locale, feature_key: &str, active: bool) -> String {
    let cat = catalog(locale);
    let feature = cat.translate(feature_key);
    let template_key = if active {
        "a11y.liveToggleOn"
    } else {
        "a11y.liveToggleOff"
    };
    cat.format(template_key, &[("feature", &feature)])
        .unwrap_or_else(|_| {
            if active {
                format!("{feature} on")
            } else {
                format!("{feature} off")
            }
        })
}

/// Formats a localized `"View: <Mode>"` announcement.
#[must_use]
pub fn format_view_mode_announcement(locale: Locale, mode: DocumentViewMode) -> String {
    let cat = catalog(locale);
    let mode_key = match mode {
        DocumentViewMode::PrintLayout => "view.printLayout",
        DocumentViewMode::WebLayout => "view.webLayout",
        DocumentViewMode::Draft => "view.draftView",
        DocumentViewMode::Outline => "view.outlineView",
        DocumentViewMode::ReadMode => "view.readMode",
        DocumentViewMode::PrintPreview => "view.printPreview",
    };
    let mode_label = cat.translate(mode_key);
    cat.format("a11y.liveViewMode", &[("mode", &mode_label)])
        .unwrap_or_else(|_| format!("View: {mode_label}"))
}

/// Formats a localized Find/Replace match count announcement.
#[must_use]
pub fn format_find_count_announcement(locale: Locale, active_index: usize, total: usize) -> String {
    let cat = catalog(locale);
    if total == 0 {
        return cat.translate("navigation.find.noResults");
    }
    let current = active_index.min(total - 1) + 1;
    let cur_s = current.to_string();
    let tot_s = total.to_string();
    cat.format(
        "navigation.find.counter",
        &[("current", &cur_s), ("total", &tot_s)],
    )
    .unwrap_or_else(|_| format!("Result {current} of {total}"))
}

/// Builds visible AccessKit structure, text-run summaries, and scalar selection offsets from `session` + `layout`.
#[must_use]
pub fn build_a11y_document_snapshot(
    session: &EditorSession,
    layout: &DocumentLayout,
    visible_pages: &[usize],
    geometry: Option<&DocumentViewportGeometry>,
    canvas_origin_px: (f64, f64),
) -> A11yDocumentSnapshot {
    let mut collector = SnapshotCollector::new(
        session,
        layout,
        ProjectionViewport {
            geometry,
            origin_px: canvas_origin_px,
        },
    );
    let mut blocks = Vec::new();
    for &page_index in visible_pages {
        let Some(page) = layout.pages.get(page_index) else {
            continue;
        };
        blocks.extend(collector.collect_page(page));
    }

    let sel = session.selection();
    let anchor = resolve_selection_endpoint(&collector.runs, &sel.anchor());
    let focus = resolve_selection_endpoint(&collector.runs, &sel.focus());
    let selection = match (anchor, focus) {
        (
            Some((anchor_run_index, anchor_char_index)),
            Some((focus_run_index, focus_char_index)),
        ) => Some(A11yTextSelectionSummary {
            anchor_run_index,
            anchor_char_index,
            focus_run_index,
            focus_char_index,
        }),
        _ => None,
    };

    A11yDocumentSnapshot {
        runs: collector.runs,
        blocks,
        selection,
    }
}

/// Pushes AccessKit structural + leaf nodes and updates parent `children` and `TextSelection` inside `builder`.
pub fn emit_canvas_a11y_children(
    snapshot: &A11yDocumentSnapshot,
    os_scale: f32,
    builder: &mut A11ySubtreeBuilder,
) {
    emit_canvas_a11y_children_into(snapshot, os_scale, builder);
}

/// Generic emission entry point taking any [`A11ySubtreeSink`].
pub fn emit_canvas_a11y_children_into<S: A11ySubtreeSink>(
    snapshot: &A11yDocumentSnapshot,
    os_scale: f32,
    sink: &mut S,
) {
    let mut emitter = A11yTreeEmitter {
        snapshot,
        scale: f64::from(os_scale.max(0.5)),
        sink,
        next_seq: 0,
        text_run_ids: vec![None; snapshot.runs.len()],
    };

    let top_level_ids = if snapshot.blocks.is_empty() && !snapshot.runs.is_empty() {
        (0..snapshot.runs.len())
            .filter_map(|idx| emitter.emit_text_run(idx))
            .collect()
    } else {
        emitter.emit_block_list(&snapshot.blocks)
    };

    emitter.sink.parent_node().set_children(top_level_ids);

    if let Some(sel) = snapshot.selection
        && let (Some(anchor_id), Some(focus_id)) = (
            emitter
                .text_run_ids
                .get(sel.anchor_run_index)
                .copied()
                .flatten(),
            emitter
                .text_run_ids
                .get(sel.focus_run_index)
                .copied()
                .flatten(),
        )
    {
        emitter
            .sink
            .parent_node()
            .set_text_selection(TextSelection {
                anchor: TextPosition {
                    node: anchor_id,
                    character_index: sel.anchor_char_index,
                },
                focus: TextPosition {
                    node: focus_id,
                    character_index: sel.focus_char_index,
                },
            });
    }
}

pub(super) fn extract_direct_outline_level(para: &OoxmlElement) -> Option<u8> {
    let p_pr = para
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("pPr"))?;
    let ol = p_pr
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("outlineLvl"))?;
    let lvl = ol.wml_attr("val")?.trim().parse::<u8>().ok()?;
    (lvl < 9).then_some((lvl + 1).clamp(1, 6))
}

pub(super) fn resolve_style_heading_level(
    styles_by_id: &BTreeMap<String, StyleDefinition>,
    style_id: &str,
) -> Option<u8> {
    let mut chain = Vec::new();
    let mut visited = BTreeSet::new();
    let mut current = Some(style_id);
    while let Some(id) = current {
        if chain.len() >= MAX_STYLE_CHAIN_DEPTH || !visited.insert(id) {
            break;
        }
        let def = styles_by_id.get(id).or_else(|| {
            styles_by_id
                .values()
                .find(|candidate| candidate.style_id.eq_ignore_ascii_case(id))
        });
        let Some(def) = def else {
            break;
        };
        chain.push(def);
        current = def.based_on.as_deref();
    }

    for def in &chain {
        if let Some(prop) = def.p_pr.iter().find(|p| p.local_name == "outlineLvl")
            && let Some(val) = prop.attributes.get("val")
            && let Ok(lvl) = val.trim().parse::<u8>()
            && lvl < 9
        {
            return Some((lvl + 1).clamp(1, 6));
        }
    }
    for def in &chain {
        if let Some(lvl) = heading_level_from_style_label(&def.style_id)
            .or_else(|| heading_level_from_style_label(&def.name))
        {
            return Some(lvl);
        }
    }
    heading_level_from_style_label(style_id)
}

pub(super) fn heading_level_from_style_label(label: &str) -> Option<u8> {
    let norm = label.trim().to_ascii_lowercase();
    let suffix = norm
        .strip_prefix("heading")
        .map(str::trim)
        .filter(|s| !s.is_empty())?;
    let n = suffix.parse::<u8>().ok()?;
    (1..=6).contains(&n).then_some(n)
}

pub(super) fn paragraph_list_group_key(para: &ParagraphBox, elem: &OoxmlElement) -> Option<String> {
    if let Some(p_pr) = elem
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("pPr"))
        && let Some(num_pr) = p_pr
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.is_wml("numPr"))
        && let Some(num_id) = num_pr
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.is_wml("numId"))
            .and_then(|e| e.wml_attr("val"))
            .map(str::trim)
            .filter(|v| !v.is_empty() && *v != "0")
    {
        return Some(format!("num:{num_id}"));
    }
    let has_marker = para.lines.iter().any(|line| {
        line.runs
            .iter()
            .any(|run| run.kind == PositionedRunKind::ListMarker)
    });
    has_marker.then(|| format!("style:{}", para.style_id.as_deref().unwrap_or("")))
}

pub(super) fn extract_run_link_text(run: &PositionedRun, utf8_text: &str) -> String {
    let (start_u16, end_u16) = if run.glyphs.is_empty() {
        (
            run.utf16_start,
            run.utf16_start.saturating_add(run.utf16_len),
        )
    } else {
        let mut min_u16 = u32::MAX;
        let mut max_u16 = 0u32;
        for g in run.glyphs.iter() {
            min_u16 = min_u16.min(g.cluster_utf16);
            max_u16 = max_u16.max(g.cluster_utf16.saturating_add(u32::from(g.utf16_len)));
        }
        if min_u16 < max_u16 {
            (min_u16, max_u16)
        } else {
            (
                run.utf16_start,
                run.utf16_start.saturating_add(run.utf16_len),
            )
        }
    };
    slice_utf8_by_utf16_range(utf8_text, start_u16, end_u16).to_owned()
}

pub(super) fn slice_utf8_by_utf16_range(text: &str, start_u16: u32, end_u16: u32) -> &str {
    if start_u16 >= end_u16 || text.is_empty() {
        return "";
    }
    let s_target = start_u16 as usize;
    let e_target = end_u16 as usize;
    let mut u16_acc = 0usize;
    let mut start_b = None;
    let mut end_b = text.len();
    for (byte_idx, ch) in text.char_indices() {
        if start_b.is_none() && u16_acc >= s_target {
            start_b = Some(byte_idx);
        }
        if u16_acc >= e_target {
            end_b = byte_idx;
            break;
        }
        u16_acc += ch.len_utf16();
    }
    let Some(s) = start_b else {
        return "";
    };
    if s >= end_b { "" } else { &text[s..end_b] }
}

pub(super) fn extract_drawing_alt_or_name(root: &OoxmlElement) -> Option<String> {
    let mut stack = vec![root];
    let mut visited = 0usize;
    while let Some(el) = stack.pop() {
        visited += 1;
        if visited > 4_096 {
            return None;
        }
        if matches!(el.local_name.as_ref(), "docPr" | "cNvPr") {
            for attr_name in ["descr", "title", "name"] {
                if let Some(val) = el
                    .attr(&XmlNamespace::None, attr_name)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    return Some(val.to_owned());
                }
            }
        }
        for child in el.children.iter().rev() {
            if let Some(child_el) = child.as_element() {
                stack.push(child_el.as_ref());
            }
        }
    }
    None
}

pub(super) fn element_contains_node_id(root: &OoxmlElement, target: NodeId) -> bool {
    let mut stack = vec![root];
    let mut visited = 0usize;
    while let Some(el) = stack.pop() {
        visited += 1;
        if visited > 4_096 {
            return false;
        }
        if el.id == target {
            return true;
        }
        for child in el.children.iter().rev() {
            if let Some(ce) = child.as_element() {
                stack.push(ce.as_ref());
            }
        }
    }
    false
}

pub(super) fn union_bounds_opt(
    a: Option<Bounds<Pixels>>,
    b: Option<Bounds<Pixels>>,
) -> Option<Bounds<Pixels>> {
    match (a, b) {
        (Some(ba), Some(bb)) => {
            let x0 = f32::from(ba.origin.x).min(f32::from(bb.origin.x));
            let y0 = f32::from(ba.origin.y).min(f32::from(bb.origin.y));
            let x1 =
                f32::from(ba.origin.x + ba.size.width).max(f32::from(bb.origin.x + bb.size.width));
            let y1 = f32::from(ba.origin.y + ba.size.height)
                .max(f32::from(bb.origin.y + bb.size.height));
            Some(Bounds {
                origin: point(px(x0), px(y0)),
                size: size(px((x1 - x0).max(1.0)), px((y1 - y0).max(1.0))),
            })
        }
        (Some(ba), None) => Some(ba),
        (None, Some(bb)) => Some(bb),
        (None, None) => None,
    }
}

pub(super) fn resolve_selection_endpoint(
    runs: &[A11yTextRunSummary],
    pos: &CaretPosition,
) -> Option<(usize, usize)> {
    for (idx, run) in runs.iter().enumerate() {
        if run.part_id == pos.part_id && run.paragraph_id == pos.paragraph_id {
            let char_idx = utf16_offset_to_char_index(&run.utf8_text, pos.utf16_offset);
            return Some((idx, char_idx));
        }
    }
    None
}

pub(super) fn utf16_offset_to_char_index(text: &str, utf16_offset: u32) -> usize {
    let target = utf16_offset as usize;
    let mut u16_acc = 0usize;
    let mut char_idx = 0usize;
    for ch in text.chars() {
        if u16_acc >= target {
            return char_idx;
        }
        let next = u16_acc + ch.len_utf16();
        if target < next {
            return char_idx;
        }
        u16_acc = next;
        char_idx += 1;
    }
    char_idx
}
