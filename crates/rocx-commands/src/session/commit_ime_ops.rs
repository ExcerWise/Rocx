use super::{
    Any, Arc, BlockBox, CaretPosition, CommandError, DocumentId, DocumentLayout, EngineError,
    FormatId, ImeCommitOps, ImeModelChangeSpec, ImpactClass, MAX_SPLIT_RATIO,
    MAX_TEXT_SUMMARY_DEPTH, MAX_ZOOM, MIN_SPLIT_RATIO, MIN_ZOOM, MarkupFilter, MarkupViewMode,
    ModelChange, MultiParaDeletePlan, NEXT_SESSION_DOC_SEQ, NEXT_SIBLING_BACKUP_SEQ, NodeId,
    NodeKind, OoxmlElement, OoxmlPackage, OrderedSelection, Ordering, ParagraphBox,
    ParagraphOffsetMap, PartId, PartIndex, Path, PathBuf, REL_TYPE_THEME, Rect, RedactionMark,
    RedactionStyle, RedactionTarget, RevisionId, StoreRejection, StoryScope,
    SuspendedRedactionMark, TargetMode, TextCountSummary, TrackedAuthoringConfig,
    TrackedAuthoringEngine, TrackedDeleteView, TransactionOptions, TransactionOrigin, TreeDocOp,
    TreePackageStore, ViewTransition, WordCountMethod, collect_visible_para_text,
    count_words_in_text, find_element_in_part, find_element_opt_index, find_element_with_index,
    inspect_hwpx_save_loss, inspect_markdown_save_loss, inspect_odt_save_loss,
    project_final_paragraph_text, selection_rects,
};

/// Returns `true` when `fmt` is a natively editable and directly saveable document format.
#[must_use]
pub(crate) const fn is_native_editable_format(fmt: &FormatId) -> bool {
    matches!(
        fmt,
        FormatId::Docx
            | FormatId::Dotx
            | FormatId::Docm
            | FormatId::Dotm
            | FormatId::Markdown
            | FormatId::Odt
            | FormatId::Fodt
            | FormatId::Hwpx
    )
}

pub(super) fn theme_part_root(pkg: &OoxmlPackage) -> Option<&Arc<OoxmlElement>> {
    let main_id = pkg.main_part_id();
    for rel in pkg.relationships().for_owner(Some(main_id)) {
        if rel.rel_type == REL_TYPE_THEME
            && rel.target_mode == TargetMode::Internal
            && let Some(target) = &rel.resolved_target
            && let Some(part) = pkg.part(target)
        {
            return Some(&part.root);
        }
    }
    PartId::new("word/theme/theme1.xml")
        .ok()
        .and_then(|id| pkg.part(&id))
        .map(|p| &p.root)
}

pub(super) fn infer_save_format_from_path(path: &Path) -> FormatId {
    match path
        .extension()
        .and_then(|s| s.to_str())
        .map(str::to_ascii_lowercase)
        .as_deref()
    {
        Some("dotx") => FormatId::Dotx,
        Some("docm") => FormatId::Docm,
        Some("dotm") => FormatId::Dotm,
        Some("md" | "markdown") => FormatId::Markdown,
        Some("odt") => FormatId::Odt,
        Some("fodt") => FormatId::Fodt,
        Some("hwpx") => FormatId::Hwpx,
        _ => FormatId::Docx,
    }
}

pub(super) fn inspect_save_loss_categories(fmt: &FormatId, pkg: &OoxmlPackage) -> Vec<String> {
    match fmt {
        FormatId::Markdown => inspect_markdown_save_loss(pkg)
            .categories
            .into_iter()
            .map(|cat| cat.as_str().to_owned())
            .collect(),
        FormatId::Odt | FormatId::Fodt => inspect_odt_save_loss(pkg)
            .categories
            .into_iter()
            .map(|cat| cat.as_str().to_owned())
            .collect(),
        FormatId::Hwpx => inspect_hwpx_save_loss(pkg)
            .categories
            .into_iter()
            .map(|cat| cat.as_str().to_owned())
            .collect(),
        FormatId::Docx | FormatId::Dotx if rocx_store::has_vba_macros(pkg) => {
            vec!["embeddedObjectsAndMacros".to_owned()]
        }
        _ => Vec::new(),
    }
}

#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
pub(super) fn points_to_raster_pixels(pt: f64, scale: f64) -> Result<u32, CommandError> {
    if !pt.is_finite() || pt <= 0.0 || !scale.is_finite() || scale <= 0.0 {
        return Err(CommandError::Engine(EngineError::InvalidDimension(
            "invalid page dimensions or scale for rasterization".to_owned(),
        )));
    }
    let scaled = (pt * scale).ceil().max(1.0);
    if !scaled.is_finite() || scaled > f64::from(u32::MAX) {
        return Err(CommandError::Engine(EngineError::InvalidDimension(
            "rasterized page dimensions overflow u32".to_owned(),
        )));
    }
    Ok(scaled as u32)
}

/// Resolves queued [`RedactionMark`] entries against `layout` into `(page_index, rect_pt, style)`
/// tuples covering paragraph ranges, block/table nodes, content controls, inline drawing spacers,
/// floating anchors, explicit page rectangles, and style-redacted paragraphs (using
/// `RedactionStyle::Black` for style-redacted bars).
#[must_use]
pub fn resolve_redaction_rects_for_layout(
    layout: &DocumentLayout,
    main_part_id: &PartId,
    marks: &[RedactionMark],
) -> Vec<(usize, Rect, RedactionStyle)> {
    resolve_redaction_rects_for_layout_with_style(
        layout,
        main_part_id,
        marks,
        RedactionStyle::Black,
    )
}

/// Resolves queued [`RedactionMark`] entries and style-redacted paragraphs against `layout`
/// into `(page_index, rect_pt, style)` tuples.
#[must_use]
pub fn resolve_redaction_rects_for_layout_with_style(
    layout: &DocumentLayout,
    main_part_id: &PartId,
    marks: &[RedactionMark],
    style_redaction_bar: RedactionStyle,
) -> Vec<(usize, Rect, RedactionStyle)> {
    let mut out = Vec::new();
    for mark in marks {
        match &mark.target {
            RedactionTarget::ParagraphRange {
                part_id,
                paragraph_id,
                utf16_start,
                utf16_end,
            } => {
                let start = CaretPosition {
                    part_id: part_id.clone(),
                    paragraph_id: *paragraph_id,
                    utf16_offset: *utf16_start,
                };
                let end = CaretPosition {
                    part_id: part_id.clone(),
                    paragraph_id: *paragraph_id,
                    utf16_offset: *utf16_end,
                };
                for sr in selection_rects(layout, &start, &end) {
                    if sr.rect.width() > 0.0 && sr.rect.height() > 0.0 {
                        out.push((sr.page_index, sr.rect, mark.style));
                    }
                }
            }
            RedactionTarget::BlockNode { part_id, node_id } => {
                let mut rects = Vec::new();
                collect_block_node_rects(layout, main_part_id, part_id, *node_id, &mut rects);
                for (page_index, rect) in rects {
                    if rect.width() > 0.0 && rect.height() > 0.0 {
                        out.push((page_index, rect, mark.style));
                    }
                }
            }
            RedactionTarget::PageRect {
                page_index,
                x_pt,
                y_pt,
                width_pt,
                height_pt,
            } => {
                if *page_index < layout.pages.len()
                    && x_pt.is_finite()
                    && y_pt.is_finite()
                    && width_pt.is_finite()
                    && height_pt.is_finite()
                    && *width_pt > 0.0
                    && *height_pt > 0.0
                {
                    let rect = Rect::new(*x_pt, *y_pt, *x_pt + *width_pt, *y_pt + *height_pt);
                    out.push((*page_index, rect, mark.style));
                }
            }
        }
    }
    for page in layout.pages.iter() {
        let mut style_rects = Vec::new();
        for col in page.columns.iter() {
            collect_style_redacted_rects_in_slice(&col.blocks, page.page_index, &mut style_rects);
        }
        collect_style_redacted_rects_in_slice(&page.footnotes, page.page_index, &mut style_rects);
        collect_style_redacted_rects_in_slice(&page.endnotes, page.page_index, &mut style_rects);
        for hf in page.headers.iter().chain(page.footers.iter()) {
            collect_style_redacted_rects_in_slice(&hf.blocks, page.page_index, &mut style_rects);
        }
        for anchor in page.floating_anchors.iter() {
            if let Some(drawing) = &anchor.drawing {
                collect_style_redacted_rects_in_slice(
                    &drawing.textbox_blocks,
                    page.page_index,
                    &mut style_rects,
                );
            }
        }
        for (page_index, rect) in style_rects {
            if rect.width() > 0.0 && rect.height() > 0.0 {
                out.push((page_index, rect, style_redaction_bar));
            }
        }
    }
    out
}

fn collect_style_redacted_rects_in_slice(
    blocks: &[BlockBox],
    page_index: usize,
    out: &mut Vec<(usize, Rect)>,
) {
    for blk in blocks {
        match blk {
            BlockBox::Paragraph(para) => {
                if para.redacted {
                    if para.lines.is_empty() {
                        let h = if para.empty_line_height_pt.is_finite()
                            && para.empty_line_height_pt > 0.0
                        {
                            para.empty_line_height_pt.max(11.0)
                        } else {
                            11.0
                        };
                        let x0 = para.content_rect.x0;
                        let x1 = para.content_rect.x1;
                        let y0 = para.content_rect.y0;
                        if x0.is_finite() && x1.is_finite() && y0.is_finite() && x1 > x0 {
                            out.push((page_index, Rect::new(x0, y0, x1, y0 + h)));
                        }
                    } else {
                        for line in para.lines.iter() {
                            if line.rect.width() > 0.0 && line.rect.height() > 0.0 {
                                out.push((page_index, line.rect));
                            }
                        }
                    }
                }
                for line in para.lines.iter() {
                    for spacer in line.spacers.iter() {
                        if let rocx_layout::InlineSpacerKind::InlineDrawing(Some(db)) = &spacer.kind
                        {
                            collect_style_redacted_rects_in_slice(
                                &db.textbox_blocks,
                                page_index,
                                out,
                            );
                        }
                    }
                }
            }
            BlockBox::Table(table) => {
                for row in table.rows.iter() {
                    for cell in row.cells.iter() {
                        collect_style_redacted_rects_in_slice(&cell.blocks, page_index, out);
                    }
                }
            }
            BlockBox::SubDocument(_) => {}
        }
    }
}

pub(super) fn collect_block_node_rects(
    layout: &DocumentLayout,
    main_part_id: &PartId,
    part_id: &PartId,
    node_id: NodeId,
    out: &mut Vec<(usize, Rect)>,
) {
    for page in layout.pages.iter() {
        for col in page.columns.iter() {
            collect_block_rects_in_slice(&col.blocks, part_id, node_id, page.page_index, out);
        }
        collect_block_rects_in_slice(&page.footnotes, part_id, node_id, page.page_index, out);
        collect_block_rects_in_slice(&page.endnotes, part_id, node_id, page.page_index, out);
        for hf in page.headers.iter().chain(page.footers.iter()) {
            collect_block_rects_in_slice(&hf.blocks, part_id, node_id, page.page_index, out);
        }
        for anchor in page.floating_anchors.iter() {
            let matches_drawing = anchor
                .drawing
                .as_ref()
                .is_some_and(|d| &d.part_id == part_id && d.node_id == node_id);
            let matches_anchor = part_id == main_part_id && anchor.node_id == node_id;
            if matches_drawing || matches_anchor {
                out.push((page.page_index, anchor.rect));
            }
            if let Some(drawing) = &anchor.drawing {
                collect_block_rects_in_slice(
                    &drawing.textbox_blocks,
                    part_id,
                    node_id,
                    page.page_index,
                    out,
                );
            }
        }
    }
}

pub(super) fn collect_block_rects_in_slice(
    blocks: &[BlockBox],
    part_id: &PartId,
    node_id: NodeId,
    page_index: usize,
    out: &mut Vec<(usize, Rect)>,
) {
    for blk in blocks {
        if blk.part_id() == part_id && blk.node_id() == node_id {
            out.push((page_index, blk.rect()));
        }
        match blk {
            BlockBox::Paragraph(para) => {
                for sdt in para.sdt_controls.iter() {
                    if &para.part_id == part_id && sdt.node_id == node_id {
                        out.push((page_index, sdt.rect));
                    }
                }
                collect_spacer_rects_in_para(para, part_id, node_id, page_index, out);
            }
            BlockBox::Table(table) => {
                for row in table.rows.iter() {
                    if &table.part_id == part_id && row.node_id == node_id {
                        out.push((page_index, row.rect));
                    }
                    for cell in row.cells.iter() {
                        if &table.part_id == part_id && cell.node_id == node_id {
                            out.push((page_index, cell.rect));
                        }
                        collect_block_rects_in_slice(
                            &cell.blocks,
                            part_id,
                            node_id,
                            page_index,
                            out,
                        );
                    }
                }
            }
            BlockBox::SubDocument(_) => {}
        }
    }
}

pub(super) fn collect_spacer_rects_in_para(
    para: &ParagraphBox,
    part_id: &PartId,
    node_id: NodeId,
    page_index: usize,
    out: &mut Vec<(usize, Rect)>,
) {
    for line in para.lines.iter() {
        for spacer in line.spacers.iter() {
            if &spacer.part_id == part_id && spacer.node_id == node_id {
                let rect = Rect::new(
                    spacer.x_pt,
                    spacer.y_pt,
                    spacer.x_pt + spacer.width_pt,
                    spacer.y_pt + spacer.height_pt,
                );
                out.push((page_index, rect));
            }
            if let rocx_layout::InlineSpacerKind::InlineDrawing(Some(db)) = &spacer.kind {
                collect_block_rects_in_slice(&db.textbox_blocks, part_id, node_id, page_index, out);
            }
        }
    }
}

pub(super) fn canonicalize_version_target_path(path: &Path) -> Option<PathBuf> {
    if let Ok(canon) = std::fs::canonicalize(path) {
        return Some(canon);
    }
    if let Some(name) = path.file_name() {
        let parent = match path.parent() {
            Some(p) if !p.as_os_str().is_empty() => p,
            _ => Path::new("."),
        };
        if let Ok(canon_parent) = std::fs::canonicalize(parent) {
            return Some(canon_parent.join(name));
        }
    }
    (!path.as_os_str().is_empty()).then(|| path.to_path_buf())
}

pub(super) fn remap_caret_endpoint(
    part: &rocx_store::OoxmlPart,
    pos: CaretPosition,
    from_mode: MarkupViewMode,
    from_filter: &MarkupFilter,
    to_mode: MarkupViewMode,
    to_filter: &MarkupFilter,
) -> CaretPosition {
    let Some(para) = find_element_in_part(part, pos.paragraph_id) else {
        return pos;
    };
    let from_map = ParagraphOffsetMap::build_in_part(part, para, from_mode, from_filter);
    let to_map = ParagraphOffsetMap::build_in_part(part, para, to_mode, to_filter);
    let final_off =
        from_map.proj_to_final_insert(usize::try_from(pos.utf16_offset).unwrap_or(usize::MAX));
    let mapped = to_map.final_to_proj(final_off);
    CaretPosition {
        part_id: pos.part_id,
        paragraph_id: pos.paragraph_id,
        utf16_offset: u32::try_from(mapped).unwrap_or(u32::MAX),
    }
}

pub(super) fn try_restore_suspended_mark(
    pkg: &OoxmlPackage,
    body_index: &PartIndex,
    current_rev: RevisionId,
    to_mode: MarkupViewMode,
    to_filter: &MarkupFilter,
    entry: &mut SuspendedRedactionMark,
) -> bool {
    if entry.source_mode == to_mode && &entry.source_filter == to_filter {
        if entry.source_revision == current_rev {
            return true;
        }
        return clamp_paragraph_range_to_view(
            pkg,
            body_index,
            &mut entry.mark.target,
            to_mode,
            to_filter,
        );
    }
    let entry_view = ViewTransition {
        from_mode: entry.source_mode,
        from_filter: &entry.source_filter,
        to_mode,
        to_filter,
    };
    remap_paragraph_range_between_views(pkg, body_index, &mut entry.mark.target, &entry_view)
}

pub(super) fn clamp_paragraph_range_to_view(
    pkg: &OoxmlPackage,
    body_index: &PartIndex,
    target: &mut RedactionTarget,
    mode: MarkupViewMode,
    filter: &MarkupFilter,
) -> bool {
    let RedactionTarget::ParagraphRange {
        part_id,
        paragraph_id,
        utf16_start,
        utf16_end,
    } = target
    else {
        return true;
    };
    let Some(part) = pkg.part(part_id) else {
        return false;
    };
    let index = (part_id == pkg.main_part_id()).then_some(body_index);
    let Some(para) = find_element_opt_index(part, index, *paragraph_id) else {
        return false;
    };
    let map = ParagraphOffsetMap::build_opt_indexed(part, index, para, mode, filter);
    let max_u32 = u32::try_from(map.total_proj()).unwrap_or(u32::MAX);
    *utf16_start = (*utf16_start).min(max_u32);
    *utf16_end = (*utf16_end).min(max_u32);
    *utf16_start < *utf16_end
}

pub(super) fn remap_paragraph_range_between_views(
    pkg: &OoxmlPackage,
    body_index: &PartIndex,
    target: &mut RedactionTarget,
    view: &ViewTransition<'_>,
) -> bool {
    let RedactionTarget::ParagraphRange {
        part_id,
        paragraph_id,
        utf16_start,
        utf16_end,
    } = target
    else {
        return true;
    };
    let Some(part) = pkg.part(part_id) else {
        return true;
    };
    let index = (part_id == pkg.main_part_id()).then_some(body_index);
    let Some(para) = find_element_opt_index(part, index, *paragraph_id) else {
        return true;
    };
    let from_map =
        ParagraphOffsetMap::build_opt_indexed(part, index, para, view.from_mode, view.from_filter);
    let final_ranges = from_map.proj_to_final_ranges(
        usize::try_from(*utf16_start).unwrap_or(usize::MAX),
        usize::try_from(*utf16_end).unwrap_or(usize::MAX),
    );
    if final_ranges.is_empty() {
        return false;
    }
    let to_map =
        ParagraphOffsetMap::build_opt_indexed(part, index, para, view.to_mode, view.to_filter);
    let proj_ranges = to_map.final_to_proj_ranges(&final_ranges);
    let (Some(&(first_s, _)), Some(&(_, last_e))) = (proj_ranges.first(), proj_ranges.last())
    else {
        return false;
    };
    if first_s >= last_e {
        return false;
    }
    *utf16_start = u32::try_from(first_s).unwrap_or(u32::MAX);
    *utf16_end = u32::try_from(last_e).unwrap_or(u32::MAX);
    true
}

pub(super) fn format_panic_payload(payload: &Box<dyn Any + Send>) -> &str {
    if let Some(msg) = payload.downcast_ref::<&str>() {
        msg
    } else if let Some(msg) = payload.downcast_ref::<String>() {
        msg.as_str()
    } else {
        "unexpected panic"
    }
}

pub(super) fn next_session_document_id() -> Result<DocumentId, CommandError> {
    let seq = NEXT_SESSION_DOC_SEQ.fetch_add(1, Ordering::Relaxed);
    let pid = std::process::id();
    let mut rand_bytes = [0u8; 8];
    let entropy = if getrandom::fill(&mut rand_bytes).is_ok() {
        u64::from_le_bytes(rand_bytes)
    } else {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos() as u64)
    };
    DocumentId::new(format!("session-{pid}-{seq}-{entropy:016x}")).map_err(CommandError::from)
}

pub(super) fn build_sibling_backup_path(source_path: &Path) -> Option<PathBuf> {
    let parent = source_path.parent()?;
    let file_name = source_path.file_name()?.to_string_lossy();
    let seq = NEXT_SIBLING_BACKUP_SEQ.fetch_add(1, Ordering::Relaxed);
    Some(parent.join(format!(
        ".{file_name}.rocx-orig-{}-{seq}.bak",
        std::process::id()
    )))
}

pub(super) fn extract_display_name(path: Option<&Path>) -> Option<String> {
    path.and_then(|p| p.file_name())
        .map(|n| n.to_string_lossy().into_owned())
}

pub(super) fn resolve_extension_hint<'a>(
    extension_hint: Option<&'a str>,
    display_name: Option<&'a str>,
) -> Option<&'a str> {
    if let Some(hint) = extension_hint.map(str::trim).filter(|s| !s.is_empty()) {
        return Some(hint);
    }
    display_name
        .and_then(|name| Path::new(name.trim()).extension())
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
}

pub(super) fn validate_zoom(zoom: f64) -> Result<f64, CommandError> {
    if !zoom.is_finite() || zoom <= 0.0 {
        return Err(CommandError::BadRequest(format!(
            "zoom must be a finite positive number, got {zoom}"
        )));
    }
    Ok(zoom.clamp(MIN_ZOOM, MAX_ZOOM))
}

pub(super) fn validate_split_ratio(ratio: f64) -> Result<f64, CommandError> {
    if !ratio.is_finite() {
        return Err(CommandError::BadRequest(format!(
            "split ratio must be a finite number, got {ratio}"
        )));
    }
    Ok(ratio.clamp(MIN_SPLIT_RATIO, MAX_SPLIT_RATIO))
}

pub(super) fn merge_model_changes(prev: Option<ModelChange>, next: ModelChange) -> ModelChange {
    let Some(mut acc) = prev else {
        return next;
    };
    acc.to_revision = next.to_revision;
    acc.origin = next.origin;
    acc.impact = acc.impact.max(next.impact);
    acc.dirty_nodes.extend(next.dirty_nodes);
    acc.created_nodes.extend(next.created_nodes);
    acc.deleted_nodes.extend(next.deleted_nodes);
    for tp in next.touched_parts {
        if !acc.touched_parts.contains(&tp) {
            acc.touched_parts.push(tp);
        }
    }
    acc.story = next.story;
    acc.selection = next.selection;
    acc
}

pub(super) fn opt_arc_ptr_eq(a: Option<&Arc<OoxmlElement>>, b: Option<&Arc<OoxmlElement>>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(x), Some(y)) => Arc::ptr_eq(x, y),
        _ => false,
    }
}

/// Computes visible word and character totals across the main body using UAX #29 (excluding `<w:vanish/>`).
#[must_use]
pub fn compute_package_text_summary(pkg: &OoxmlPackage) -> TextCountSummary {
    compute_package_text_summary_with_method(pkg, WordCountMethod::Uax29)
}

/// Computes visible word and character totals across the main body with an explicit [`WordCountMethod`].
#[must_use]
pub fn compute_package_text_summary_with_method(
    pkg: &OoxmlPackage,
    method: WordCountMethod,
) -> TextCountSummary {
    let mut summary = TextCountSummary::default();
    let mut scratch = String::new();
    collect_summary_in_elem(&pkg.main_part().root, 0, method, &mut scratch, &mut summary);
    summary
}

pub(super) fn collect_summary_in_elem(
    elem: &OoxmlElement,
    depth: usize,
    method: WordCountMethod,
    scratch: &mut String,
    summary: &mut TextCountSummary,
) {
    if depth > MAX_TEXT_SUMMARY_DEPTH {
        return;
    }
    if elem.kind == NodeKind::Paragraph {
        scratch.clear();
        collect_visible_para_text(&elem.children, 0, scratch);
        summary.word_count = summary
            .word_count
            .saturating_add(count_words_in_text(scratch, method));
        for ch in scratch.chars() {
            if !matches!(ch, '\n' | '\u{000C}' | '\u{FFFC}') {
                summary.char_count = summary.char_count.saturating_add(1);
            }
            if !ch.is_whitespace() && ch != '\u{FFFC}' {
                summary.char_count_no_spaces = summary.char_count_no_spaces.saturating_add(1);
            }
        }
        return;
    }
    if matches!(
        elem.kind,
        NodeKind::ParagraphProperties
            | NodeKind::RunProperties
            | NodeKind::RevisionDelete
            | NodeKind::RevisionMoveFrom
    ) || elem.is_wml("sectPr")
    {
        return;
    }
    for child in &elem.children {
        if let Some(child_elem) = child.as_element() {
            collect_summary_in_elem(child_elem, depth + 1, method, scratch, summary);
        }
    }
}

pub(super) fn build_ime_model_change(spec: ImeModelChangeSpec) -> ModelChange {
    let impact = if !matches!(spec.story, StoryScope::Body) {
        ImpactClass::Global
    } else if spec.multi_para {
        ImpactClass::FlowStructural
    } else {
        ImpactClass::TextLocal
    };
    ModelChange {
        from_revision: spec.from_revision,
        to_revision: spec.to_revision,
        origin: TransactionOrigin::Local,
        impact,
        dirty_nodes: vec![spec.paragraph_id],
        created_nodes: Vec::new(),
        deleted_nodes: Vec::new(),
        touched_parts: vec![spec.part_id],
        story: Some(spec.story),
        selection: spec.selection,
    }
}

pub(super) fn commit_ime_ops_in_store(
    store: &mut TreePackageStore,
    spec: &ImeCommitOps<'_>,
) -> Result<(), CommandError> {
    if !spec.text.is_empty() {
        if let Some(cfg) = spec.tracked {
            TrackedAuthoringEngine::insert_text(
                store,
                spec.part_id,
                spec.paragraph_id,
                spec.insert_off,
                spec.text,
                cfg,
            )?;
        } else {
            store.transact_story(
                spec.story.clone(),
                [TreeDocOp::InsertText {
                    paragraph_id: spec.paragraph_id,
                    offset: spec.insert_off,
                    text: spec.text.to_owned(),
                }],
                TransactionOptions::with_history(false),
            )?;
        }
    }
    if let Some(props) = spec.pending
        && !spec.text.is_empty()
    {
        let end = spec.insert_off + spec.text.encode_utf16().count();
        if let Some(cfg) = spec.tracked {
            TrackedAuthoringEngine::set_run_properties(
                store,
                spec.part_id,
                spec.paragraph_id,
                spec.insert_off,
                end,
                props.to_vec(),
                cfg,
            )?;
        } else {
            store.transact_story(
                spec.story.clone(),
                [TreeDocOp::SetRunProperties {
                    paragraph_id: spec.paragraph_id,
                    start: spec.insert_off,
                    end,
                    properties: props.to_vec(),
                }],
                TransactionOptions::with_history(false),
            )?;
        }
    }
    if !spec.text.is_empty()
        && spec.tracked.is_none()
        && (spec.pending_opentype.is_some() || spec.pending_variations.is_some())
    {
        let end = spec.insert_off + spec.text.encode_utf16().count();
        store.transact_story(
            spec.story.clone(),
            [TreeDocOp::SetRunTypography {
                paragraph_id: spec.paragraph_id,
                start: spec.insert_off,
                end,
                opentype: spec.pending_opentype.cloned(),
                variations: spec.pending_variations.map(ToOwned::to_owned),
                char_scale_pct: None,
                kerning_min_half_pt: None,
            }],
            TransactionOptions::with_history(false),
        )?;
    }
    Ok(())
}

pub(crate) fn delete_non_collapsed_in_store(
    store: &mut TreePackageStore,
    story: &StoryScope,
    ordered: &OrderedSelection,
    view: TrackedDeleteView<'_>,
) -> Result<(NodeId, usize), CommandError> {
    delete_non_collapsed_in_store_with_opts(
        store,
        story,
        ordered,
        view,
        TransactionOptions::with_history(false),
    )
}

pub(crate) fn delete_non_collapsed_in_store_with_opts(
    store: &mut TreePackageStore,
    story: &StoryScope,
    ordered: &OrderedSelection,
    view: TrackedDeleteView<'_>,
    untracked_opts: TransactionOptions,
) -> Result<(NodeId, usize), CommandError> {
    if ordered.start.paragraph_id == ordered.end.paragraph_id {
        return delete_single_para_in_store(store, story, ordered, view, untracked_opts);
    }
    let plan = plan_multi_para_delete(store, story, ordered, view.mode, view.filter)?;
    if let Some(cfg) = view.tracked {
        apply_multi_para_tracked_delete(store, &plan, cfg)?;
    } else {
        let ops = build_multi_para_untracked_ops(&plan);
        if !ops.is_empty() {
            store.transact_story(story.clone(), ops, untracked_opts)?;
        }
    }
    Ok((plan.start_para, plan.start_final_caret))
}

pub(super) fn delete_single_para_in_store(
    store: &mut TreePackageStore,
    story: &StoryScope,
    ordered: &OrderedSelection,
    view: TrackedDeleteView<'_>,
    untracked_opts: TransactionOptions,
) -> Result<(NodeId, usize), CommandError> {
    let pid = ordered.start.paragraph_id;
    let s_proj = usize::try_from(ordered.start.utf16_offset).unwrap_or(0);
    let e_proj = usize::try_from(ordered.end.utf16_offset).unwrap_or(0);
    let story_store = store.story_store(story.clone())?;
    let part_id = story_store.target_part_id().clone();
    let part = story_store
        .package()
        .part(&part_id)
        .ok_or_else(|| CommandError::BadRequest(format!("missing story part `{part_id}`")))?;
    let index = story_store.index();
    let para = find_element_with_index(part, index, pid).ok_or(StoreRejection::NodeNotFound)?;
    let map = ParagraphOffsetMap::build_indexed(part, index, para, view.mode, view.filter);
    let ranges = map.proj_to_final_ranges(s_proj, e_proj);
    let final_caret = ranges
        .first()
        .map_or_else(|| map.proj_to_final_insert(s_proj), |r| r.0);
    if ranges.is_empty() {
        return Ok((pid, final_caret));
    }
    if let Some(cfg) = view.tracked {
        for (fs, fe) in ranges.into_iter().rev() {
            TrackedAuthoringEngine::delete_range(store, &part_id, pid, fs, fe, cfg)?;
        }
    } else {
        let ops: Vec<TreeDocOp> = ranges
            .into_iter()
            .rev()
            .map(|(fs, fe)| TreeDocOp::DeleteText {
                paragraph_id: pid,
                start: fs,
                end: fe,
            })
            .collect();
        store.transact_story(story.clone(), ops, untracked_opts)?;
    }
    Ok((pid, final_caret))
}

pub(super) fn plan_multi_para_delete(
    store: &mut TreePackageStore,
    story: &StoryScope,
    ordered: &OrderedSelection,
    mode: MarkupViewMode,
    filter: &MarkupFilter,
) -> Result<MultiParaDeletePlan, CommandError> {
    let story_store = store.story_store(story.clone())?;
    let part_id = story_store.target_part_id().clone();
    let part = story_store
        .package()
        .part(&part_id)
        .ok_or_else(|| CommandError::BadRequest(format!("missing story part `{part_id}`")))?;
    let index = story_store.index();
    let loc_start = index
        .location(ordered.start.paragraph_id)
        .ok_or(StoreRejection::NodeNotFound)?;
    let loc_end = index
        .location(ordered.end.paragraph_id)
        .ok_or(StoreRejection::NodeNotFound)?;
    if loc_start.parent != loc_end.parent
        || loc_start.parent.is_none()
        || loc_start.child_index >= loc_end.child_index
    {
        return Err(StoreRejection::NotAdjacentSiblings.into());
    }
    let parent_id = loc_start
        .parent
        .ok_or(StoreRejection::NotAdjacentSiblings)?;
    let parent = find_element_in_part(part, parent_id).ok_or(StoreRejection::NodeNotFound)?;

    let start_para = find_element_with_index(part, index, ordered.start.paragraph_id)
        .ok_or(StoreRejection::NodeNotFound)?;
    let start_map = ParagraphOffsetMap::build_indexed(part, index, start_para, mode, filter);
    let s_proj = usize::try_from(ordered.start.utf16_offset).unwrap_or(0);
    let start_tail_ranges = start_map.proj_to_final_ranges(s_proj, start_map.total_proj());
    let start_final_caret = start_tail_ranges
        .first()
        .map_or_else(|| start_map.proj_to_final_insert(s_proj), |r| r.0);

    let end_para = find_element_with_index(part, index, ordered.end.paragraph_id)
        .ok_or(StoreRejection::NodeNotFound)?;
    let end_map = ParagraphOffsetMap::build_indexed(part, index, end_para, mode, filter);
    let e_proj = usize::try_from(ordered.end.utf16_offset).unwrap_or(0);
    let end_head_ranges = end_map.proj_to_final_ranges(0, e_proj);

    let mut mid_blocks = Vec::new();
    for child in &parent.children[loc_start.child_index + 1..loc_end.child_index] {
        let Some(elem) = child.as_element() else {
            continue;
        };
        if !matches!(elem.kind, NodeKind::Paragraph | NodeKind::Table) {
            return Err(StoreRejection::NotAdjacentSiblings.into());
        }
        let len16 = if elem.kind == NodeKind::Paragraph {
            project_final_paragraph_text(elem).encode_utf16().count()
        } else {
            0
        };
        mid_blocks.push((elem.id, elem.kind, len16));
    }

    Ok(MultiParaDeletePlan {
        part_id,
        start_para: ordered.start.paragraph_id,
        start_final_caret,
        start_tail_ranges,
        mid_blocks,
        end_para: ordered.end.paragraph_id,
        end_head_ranges,
    })
}

pub(super) fn apply_multi_para_tracked_delete(
    store: &mut TreePackageStore,
    plan: &MultiParaDeletePlan,
    cfg: &TrackedAuthoringConfig,
) -> Result<(), CommandError> {
    if plan
        .mid_blocks
        .iter()
        .any(|(_, kind, _)| *kind != NodeKind::Paragraph)
    {
        return Err(StoreRejection::TrackedChangesUnsupported.into());
    }
    for &(fs, fe) in plan.start_tail_ranges.iter().rev() {
        TrackedAuthoringEngine::delete_range(store, &plan.part_id, plan.start_para, fs, fe, cfg)?;
    }
    for &(mid_id, _, len16) in &plan.mid_blocks {
        if len16 > 0 {
            TrackedAuthoringEngine::delete_range(store, &plan.part_id, mid_id, 0, len16, cfg)?;
        }
    }
    for &(fs, fe) in plan.end_head_ranges.iter().rev() {
        TrackedAuthoringEngine::delete_range(store, &plan.part_id, plan.end_para, fs, fe, cfg)?;
    }
    let mut chain = Vec::with_capacity(plan.mid_blocks.len() + 2);
    chain.push(plan.start_para);
    chain.extend(plan.mid_blocks.iter().map(|&(id, _, _)| id));
    chain.push(plan.end_para);
    for pair in chain.windows(2) {
        TrackedAuthoringEngine::join_paragraphs(store, &plan.part_id, pair[0], pair[1], cfg)?;
    }
    Ok(())
}

pub(super) fn build_multi_para_untracked_ops(plan: &MultiParaDeletePlan) -> Vec<TreeDocOp> {
    let mut ops = Vec::new();
    for &(fs, fe) in plan.start_tail_ranges.iter().rev() {
        ops.push(TreeDocOp::DeleteText {
            paragraph_id: plan.start_para,
            start: fs,
            end: fe,
        });
    }
    for &(fs, fe) in plan.end_head_ranges.iter().rev() {
        ops.push(TreeDocOp::DeleteText {
            paragraph_id: plan.end_para,
            start: fs,
            end: fe,
        });
    }
    for &(block_id, _, _) in plan.mid_blocks.iter().rev() {
        ops.push(TreeDocOp::DeleteBlock { block_id });
    }
    ops.push(TreeDocOp::JoinParagraphs {
        first_id: plan.start_para,
        second_id: plan.end_para,
    });
    ops
}

pub(crate) fn build_selection_delete_ops_in_store(
    store: &mut TreePackageStore,
    story: &StoryScope,
    ordered: &OrderedSelection,
    mode: MarkupViewMode,
    filter: &MarkupFilter,
) -> Result<Vec<TreeDocOp>, CommandError> {
    if ordered.start.paragraph_id == ordered.end.paragraph_id {
        let s_proj = usize::try_from(ordered.start.utf16_offset).unwrap_or(0);
        let e_proj = usize::try_from(ordered.end.utf16_offset).unwrap_or(0);
        if s_proj >= e_proj {
            return Ok(Vec::new());
        }
        let story_store = store.story_store(story.clone())?;
        let part = story_store
            .package()
            .part(story_store.target_part_id())
            .ok_or_else(|| CommandError::BadRequest("missing story part".to_owned()))?;
        let index = story_store.index();
        let para = find_element_with_index(part, index, ordered.start.paragraph_id)
            .ok_or(StoreRejection::NodeNotFound)?;
        let ranges = ParagraphOffsetMap::build_indexed(part, index, para, mode, filter)
            .proj_to_final_ranges(s_proj, e_proj);
        return Ok(ranges
            .into_iter()
            .rev()
            .map(|(fs, fe)| TreeDocOp::DeleteText {
                paragraph_id: ordered.start.paragraph_id,
                start: fs,
                end: fe,
            })
            .collect());
    }
    let plan = plan_multi_para_delete(store, story, ordered, mode, filter)?;
    Ok(build_multi_para_untracked_ops(&plan))
}
