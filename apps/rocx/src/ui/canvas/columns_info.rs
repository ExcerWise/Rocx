use super::*;

pub(super) fn extract_cleared_tab_positions(p_pr: Option<&OoxmlElement>) -> Vec<i32> {
    let Some(pr) = p_pr else {
        return Vec::new();
    };
    let mut cleared = BTreeSet::new();
    for child in &pr.children {
        let Some(tabs) = child.as_element().filter(|e| e.is_wml("tabs")) else {
            continue;
        };
        for tab_node in &tabs.children {
            let Some(tab) = tab_node.as_element().filter(|e| e.is_wml("tab")) else {
                continue;
            };
            if tab.wml_attr("val") == Some("clear")
                && let Some(pos) = tab
                    .wml_attr("pos")
                    .and_then(|s| s.trim().parse::<i32>().ok())
            {
                cleared.insert(pos);
            }
        }
    }
    cleared.into_iter().collect()
}

pub(super) fn find_governing_sect_pr_in_body(
    main_part: &rocx_store::OoxmlPart,
    target_para_id: NodeId,
) -> Option<&OoxmlElement> {
    let body = main_part
        .root
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("body"))?;
    let mut seen_target = false;
    for child in &body.children {
        let Some(el) = child.as_element() else {
            continue;
        };
        if el.is_wml("sectPr") {
            return Some(el.as_ref());
        }
        if !seen_target && find_element_by_id(el, target_para_id, 0).is_some() {
            seen_target = true;
        }
        if seen_target
            && el.is_wml("p")
            && let Some(ppr) = el
                .children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .find(|c| c.is_wml("pPr"))
            && let Some(sect) = ppr
                .children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .find(|c| c.is_wml("sectPr"))
        {
            return Some(sect.as_ref());
        }
    }
    None
}

pub(super) fn extract_columns_info(
    active_page: &PageLayout,
    main_part: &rocx_store::OoxmlPart,
    caret_para_id: NodeId,
) -> Option<RulerColumnsInfo> {
    let mut bands: Vec<Vec<&rocx_layout::SectionColumnBox>> = Vec::new();
    for col in active_page.columns.iter() {
        if col.column_index == 0 || bands.is_empty() {
            bands.push(vec![col]);
        } else if let Some(last) = bands.last_mut() {
            last.push(col);
        }
    }
    let band = bands
        .iter()
        .find(|b| {
            b.iter()
                .any(|c| block_slice_contains_paragraph(&c.blocks, caret_para_id, 0))
        })
        .or_else(|| bands.last())?;
    if band.len() < 2 {
        return None;
    }

    let mut cols: Vec<RulerSectionColumn> = band
        .iter()
        .map(|c| RulerSectionColumn {
            x0_pt: c.rect.x0,
            x1_pt: c.rect.x1,
        })
        .collect();
    cols.sort_by(|a, b| a.x0_pt.total_cmp(&b.x0_pt));

    let sect_pr = find_governing_sect_pr_in_body(main_part, caret_para_id);
    let cols_elem = sect_pr.and_then(|s| {
        s.children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|c| c.is_wml("cols"))
    });
    let separator = cols_elem.and_then(|c| c.wml_attr("sep")).is_some_and(|v| {
        !matches!(
            v.trim().to_ascii_lowercase().as_str(),
            "0" | "false" | "off"
        )
    });
    let sec_bidi = sect_pr.is_some_and(|s| {
        s.children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .any(|c| c.is_wml("bidi") && c.wml_attr("val").is_none_or(|v| v != "0" && v != "false"))
    });
    let bidi = cols_elem
        .and_then(|c| c.wml_attr("bidi"))
        .map_or(sec_bidi, |v| {
            !matches!(
                v.trim().to_ascii_lowercase().as_str(),
                "0" | "false" | "off"
            )
        });
    let default_space_pt = cols_elem
        .and_then(|c| c.wml_attr("space"))
        .and_then(|s| s.trim().parse::<i64>().ok())
        .map_or(36.0, |tw| (tw as f64 / 20.0).max(0.0));

    Some(RulerColumnsInfo {
        cols,
        separator,
        bidi,
        default_space_pt,
    })
}

pub(super) fn find_innermost_table_in_blocks(
    blocks: &[BlockBox],
    target_para: NodeId,
    depth: usize,
) -> Option<&TableBox> {
    if depth >= 16 {
        return None;
    }
    for block in blocks {
        if let BlockBox::Table(tbl) = block
            && block_slice_contains_paragraph(std::slice::from_ref(block), target_para, depth)
        {
            for row in tbl.rows.iter() {
                for cell in row.cells.iter() {
                    if let Some(deeper) =
                        find_innermost_table_in_blocks(&cell.blocks, target_para, depth + 1)
                    {
                        return Some(deeper);
                    }
                }
            }
            return Some(tbl.as_ref());
        }
    }
    None
}

pub(super) fn find_active_table_on_page(
    page: &PageLayout,
    target_para: NodeId,
) -> Option<&TableBox> {
    page.columns
        .iter()
        .find_map(|c| find_innermost_table_in_blocks(&c.blocks, target_para, 0))
        .or_else(|| {
            page.headers
                .iter()
                .find_map(|h| find_innermost_table_in_blocks(&h.blocks, target_para, 0))
        })
        .or_else(|| {
            page.footers
                .iter()
                .find_map(|f| find_innermost_table_in_blocks(&f.blocks, target_para, 0))
        })
        .or_else(|| find_innermost_table_in_blocks(&page.footnotes, target_para, 0))
        .or_else(|| find_innermost_table_in_blocks(&page.endnotes, target_para, 0))
}

pub(super) fn read_xml_tbl_grid_widths_pt(
    part: Option<&rocx_store::OoxmlPart>,
    table_id: NodeId,
) -> Vec<f64> {
    let Some(tbl_elem) = part.and_then(|p| find_element_by_id(&p.root, table_id, 0)) else {
        return Vec::new();
    };
    let Some(grid) = tbl_elem
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("tblGrid"))
    else {
        return Vec::new();
    };
    grid.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .filter(|e| e.is_wml("gridCol"))
        .filter_map(|gc| gc.wml_attr("w").and_then(|s| s.trim().parse::<i64>().ok()))
        .map(|tw| (tw as f64 / 20.0).max(1.0))
        .collect()
}

pub(super) fn extract_active_table_info(
    active_page: &PageLayout,
    part: Option<&rocx_store::OoxmlPart>,
    caret_para_id: NodeId,
) -> (Option<RulerTableColumnsInfo>, Vec<RulerTableRowInfo>) {
    let Some(tbl) = find_active_table_on_page(active_page, caret_para_id) else {
        return (None, Vec::new());
    };
    let rows: Vec<RulerTableRowInfo> = tbl
        .rows
        .iter()
        .map(|r| RulerTableRowInfo {
            row_id: r.node_id,
            top_pt: r.rect.y0,
            bottom_pt: r.rect.y1,
        })
        .collect();

    let cell_max_cols = tbl
        .rows
        .iter()
        .flat_map(|r| r.cells.iter())
        .map(|c| c.col_index + c.grid_span)
        .max()
        .unwrap_or(0);
    let xml_grid = read_xml_tbl_grid_widths_pt(part, tbl.node_id);
    let num_cols = cell_max_cols.max(xml_grid.len());
    if num_cols == 0 {
        return (None, rows);
    }

    let mut widths: Vec<Option<f64>> = vec![None; num_cols];
    for row in tbl.rows.iter() {
        for cell in row.cells.iter() {
            if cell.grid_span == 1 && cell.col_index < num_cols && widths[cell.col_index].is_none()
            {
                let w = cell.rect.width();
                if w.is_finite() && w > 0.0 {
                    widths[cell.col_index] = Some(w);
                }
            }
        }
    }
    let resolved_sum: f64 = widths.iter().flatten().sum();
    let missing_count = widths.iter().filter(|w| w.is_none()).count();
    let fallback_w = if missing_count > 0 {
        ((tbl.rect.width() - resolved_sum).max(18.0 * missing_count as f64)) / missing_count as f64
    } else {
        18.0
    };
    let col_widths_pt: Vec<f64> = widths
        .into_iter()
        .enumerate()
        .map(|(i, opt)| {
            opt.or_else(|| xml_grid.get(i).copied())
                .unwrap_or(fallback_w)
                .max(1.0)
        })
        .collect();

    let cols_info = RulerTableColumnsInfo {
        table_id: tbl.node_id,
        left_pt: tbl.rect.x0,
        col_widths_pt,
    };
    (Some(cols_info), rows)
}

/// Converts alignment enum to the JSON wire string expected by `"paragraph.tabs"`.
#[must_use]
pub const fn tab_alignment_wire(alignment: TabStopAlignment) -> &'static str {
    match alignment {
        TabStopAlignment::Left => "left",
        TabStopAlignment::Center => "center",
        TabStopAlignment::Right => "right",
        TabStopAlignment::Decimal => "decimal",
        TabStopAlignment::Bar => "bar",
        TabStopAlignment::Clear => "clear",
        TabStopAlignment::Num => "num",
    }
}

/// Converts leader enum to the JSON wire string expected by `"paragraph.tabs"`.
#[must_use]
pub const fn tab_leader_wire(leader: TabStopLeader) -> &'static str {
    match leader {
        TabStopLeader::None => "none",
        TabStopLeader::Dot => "dot",
        TabStopLeader::Hyphen => "hyphen",
        TabStopLeader::Underscore => "underscore",
        TabStopLeader::Heavy => "heavy",
        TabStopLeader::MiddleDot => "middleDot",
    }
}

pub(super) fn page_contains_paragraph(page: &rocx_layout::PageLayout, target_id: NodeId) -> bool {
    page.columns
        .iter()
        .any(|col| block_slice_contains_paragraph(&col.blocks, target_id, 0))
        || page
            .headers
            .iter()
            .any(|h| block_slice_contains_paragraph(&h.blocks, target_id, 0))
        || page
            .footers
            .iter()
            .any(|f| block_slice_contains_paragraph(&f.blocks, target_id, 0))
        || block_slice_contains_paragraph(&page.footnotes, target_id, 0)
        || block_slice_contains_paragraph(&page.endnotes, target_id, 0)
}

pub(super) fn block_slice_contains_paragraph(
    blocks: &[BlockBox],
    target_id: NodeId,
    depth: usize,
) -> bool {
    if depth >= 16 {
        return false;
    }
    for block in blocks {
        match block {
            BlockBox::Paragraph(p) if p.paragraph_id == target_id => return true,
            BlockBox::Paragraph(_) => {}
            BlockBox::Table(tbl) => {
                for row in tbl.rows.iter() {
                    for cell in row.cells.iter() {
                        if block_slice_contains_paragraph(&cell.blocks, target_id, depth + 1) {
                            return true;
                        }
                    }
                }
            }
            BlockBox::SubDocument(_) => {}
        }
    }
    false
}

pub(super) fn find_element_by_id(
    elem: &OoxmlElement,
    target_id: NodeId,
    depth: usize,
) -> Option<&OoxmlElement> {
    if elem.id == target_id {
        return Some(elem);
    }
    if depth >= 256 {
        return None;
    }
    for child in &elem.children {
        if let Some(child_elem) = child.as_element()
            && let Some(found) = find_element_by_id(child_elem, target_id, depth + 1)
        {
            return Some(found);
        }
    }
    None
}

pub fn patch_tile_image_in_slices(
    slices: &mut [PaintTileSlice],
    key: crate::tile_cache::TileKey,
    image: &Arc<RenderImage>,
) -> bool {
    let mut updated = false;
    for slice in slices {
        if slice.scheduled.key == key {
            slice.image = Some(Arc::clone(image));
            updated = true;
        }
    }
    updated
}

pub(super) fn classify_extension_kind(resolved: &Path) -> Option<bool> {
    let ext = resolved
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)?;
    match ext.as_str() {
        "png" | "jpg" | "jpeg" | "webp" | "jxl" | "gif" | "bmp" | "tif" | "tiff" | "svg" => {
            Some(true)
        }
        "docx" | "dotx" | "doc" | "md" | "markdown" | "odt" | "fodt" | "hwpx" | "rtf" | "txt"
        | "html" | "htm" | "epub" | "wpd" | "wp" | "pdf" => Some(false),
        _ => None,
    }
}

pub(super) fn reject_dropped_path(
    path: &Path,
    reason: DroppedPathRejectionReason,
    detail: impl Into<String>,
) -> RejectedDroppedPath {
    RejectedDroppedPath {
        path: path.to_path_buf(),
        reason,
        detail: detail.into(),
    }
}

pub(super) fn validate_and_classify_single_drop(
    raw_path: &Path,
    sandbox: &PathSandbox,
) -> Result<DroppedFileKind, RejectedDroppedPath> {
    let resolved = sandbox.resolve_read_path(raw_path).map_err(|err| {
        let reason = if matches!(err, CommandError::SandboxViolation(_)) {
            DroppedPathRejectionReason::SandboxBlocked
        } else {
            DroppedPathRejectionReason::IoError
        };
        reject_dropped_path(raw_path, reason, err.to_string())
    })?;
    let raw_meta = std::fs::symlink_metadata(raw_path).map_err(|err| {
        reject_dropped_path(
            raw_path,
            DroppedPathRejectionReason::IoError,
            err.to_string(),
        )
    })?;
    if raw_meta.file_type().is_symlink() {
        return Err(reject_dropped_path(
            raw_path,
            DroppedPathRejectionReason::SymlinkRejected,
            "symbolic link rejected",
        ));
    }
    let res_meta = if resolved == raw_path {
        raw_meta.clone()
    } else {
        std::fs::symlink_metadata(&resolved).map_err(|err| {
            reject_dropped_path(
                raw_path,
                DroppedPathRejectionReason::IoError,
                err.to_string(),
            )
        })?
    };
    if res_meta.file_type().is_symlink() {
        return Err(reject_dropped_path(
            raw_path,
            DroppedPathRejectionReason::SymlinkRejected,
            "resolved symbolic link rejected",
        ));
    }
    if !raw_meta.file_type().is_file() || !res_meta.file_type().is_file() {
        return Err(reject_dropped_path(
            raw_path,
            DroppedPathRejectionReason::NotRegularFile,
            "dropped path is not a regular file",
        ));
    }
    let size_bytes = res_meta.len();
    if size_bytes > MAX_EXTERNAL_DROP_FILE_BYTES {
        return Err(reject_dropped_path(
            raw_path,
            DroppedPathRejectionReason::FileTooLarge {
                size_bytes,
                max_bytes: MAX_EXTERNAL_DROP_FILE_BYTES,
            },
            format!("file size {size_bytes} exceeds {MAX_EXTERNAL_DROP_FILE_BYTES} bytes"),
        ));
    }
    match classify_extension_kind(&resolved) {
        Some(true) => Ok(DroppedFileKind::Image(resolved)),
        Some(false) => Ok(DroppedFileKind::Document(resolved)),
        None => Err(reject_dropped_path(
            raw_path,
            DroppedPathRejectionReason::UnsupportedExtension,
            "unsupported file extension",
        )),
    }
}

/// Validates and classifies externally dropped OS `paths` against `sandbox`, rejecting symlinks,
/// non-regular files, outside-sandbox paths, files exceeding `32 MiB`, and unknown extensions.
#[must_use]
pub fn classify_dropped_paths(paths: &[PathBuf], sandbox: &PathSandbox) -> DroppedPathsPlan {
    let mut plan = DroppedPathsPlan::default();
    for raw_path in paths {
        match validate_and_classify_single_drop(raw_path, sandbox) {
            Ok(DroppedFileKind::Image(resolved)) => plan.images.push(resolved),
            Ok(DroppedFileKind::Document(resolved)) => plan.documents.push(resolved),
            Err(rejected) => plan.rejected.push(rejected),
        }
    }
    plan
}

pub(super) fn rejection_reason_key(reason: DroppedPathRejectionReason) -> &'static str {
    match reason {
        DroppedPathRejectionReason::SandboxBlocked => "canvas.dropReasonSandbox",
        DroppedPathRejectionReason::SymlinkRejected => "canvas.dropReasonSymlink",
        DroppedPathRejectionReason::NotRegularFile => "canvas.dropReasonNotFile",
        DroppedPathRejectionReason::FileTooLarge { .. } => "canvas.dropReasonTooLarge",
        DroppedPathRejectionReason::UnsupportedExtension => "canvas.dropReasonUnsupported",
        DroppedPathRejectionReason::IoError => "canvas.dropReasonIo",
    }
}

pub(super) fn truncate_drop_param(value: &str) -> &str {
    const MAX_PARAM_BYTES: usize = 96;
    if value.len() <= MAX_PARAM_BYTES {
        return value;
    }
    let mut end = MAX_PARAM_BYTES;
    while end > 0 && !value.is_char_boundary(end) {
        end -= 1;
    }
    &value[..end]
}

/// Formats a localized non-blocking summary banner for rejected dropped paths.
#[must_use]
pub fn format_rejected_drops_banner(rejected: &[RejectedDroppedPath], locale: Locale) -> String {
    let cat = catalog(locale);
    let Some(first) = rejected.first() else {
        return String::new();
    };
    let reason_text = cat.translate(rejection_reason_key(first.reason));
    if rejected.len() == 1 {
        let name = first
            .path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| first.path.display().to_string());
        let bounded_name = truncate_drop_param(&name);
        let bounded_reason = truncate_drop_param(&reason_text);
        cat.format(
            "canvas.dropRejectedSingle",
            &[("name", bounded_name), ("reason", bounded_reason)],
        )
        .unwrap_or_else(|_| cat.translate("canvas.dropRejectedSingle"))
    } else {
        let count_str = rejected.len().to_string();
        let bounded_reason = truncate_drop_param(&reason_text);
        cat.format(
            "canvas.dropRejectedMultiple",
            &[("count", &count_str), ("reason", bounded_reason)],
        )
        .unwrap_or_else(|_| cat.translate("canvas.dropRejectedMultiple"))
    }
}

/// Returns `true` when the platform text-drag-copy modifier (`Option` on macOS, `Ctrl` elsewhere) is held.
#[must_use]
pub const fn is_drag_copy_modifier(modifiers: &Modifiers) -> bool {
    if cfg!(target_os = "macos") {
        modifiers.alt
    } else {
        modifiers.control
    }
}

/// Returns `true` when `Ctrl` is held to constrain image proportions while resizing.
#[must_use]
pub const fn is_drawing_resize_constrain_modifier(modifiers: &Modifiers) -> bool {
    modifiers.control
}

/// Returns `true` when `Ctrl` is held to snap drawing rotation to 5° steps.
#[must_use]
pub const fn is_drawing_rotation_snap_modifier(modifiers: &Modifiers) -> bool {
    modifiers.control
}

/// Arms a [`TextMoveDragState`] if `(page_index, page_pt)` falls inside an editable non-collapsed
/// selection.
pub(crate) fn try_arm_text_move_drag(
    session: &mut EditorSession,
    page_index: usize,
    page_pt: (f64, f64),
    anchor_window_pt_px: (f64, f64),
    copy_mode: bool,
) -> Option<TextMoveDragState> {
    if !is_page_point_inside_active_selection(session, page_index, page_pt) {
        return None;
    }
    Some(TextMoveDragState {
        source_story: session.selection().story().clone(),
        source_selection: session.ordered_selection(),
        anchor_page_index: page_index,
        anchor_page_pt: page_pt,
        anchor_window_pt_px,
        current_window_pt_px: anchor_window_pt_px,
        activated: false,
        target_caret: None,
        copy_mode,
    })
}

/// Updates `drag` activation threshold (`>= 4 px`), live `copy_mode`, and projected drop caret.
pub(crate) fn update_text_move_drag(
    drag: &mut TextMoveDragState,
    session: &mut EditorSession,
    geometry: &DocumentViewportGeometry,
    origin_px: (f64, f64),
    window_pt_px: (f64, f64),
    copy_mode: bool,
) {
    drag.current_window_pt_px = window_pt_px;
    drag.copy_mode = copy_mode;
    let dist_px = (window_pt_px.0 - drag.anchor_window_pt_px.0)
        .hypot(window_pt_px.1 - drag.anchor_window_pt_px.1);
    if !drag.activated && dist_px >= TEXT_MOVE_ACTIVATION_THRESHOLD_PX {
        drag.activated = true;
    }
    if drag.activated {
        drag.target_caret = geometry
            .window_to_nearest_page_point(origin_px, (0.0, 0.0), window_pt_px)
            .and_then(|(page_idx, page_pt)| {
                project_text_move_target(
                    session,
                    &drag.source_story,
                    &drag.source_selection.start.part_id,
                    page_idx,
                    page_pt,
                )
            });
    }
}

/// Finalizes a `TextMove` pointer gesture: collapses on `< 4 px` click or commits atomic
/// `edit.moveRange` (ignoring self-drops when `!copy_mode`).
pub(crate) fn finish_text_move_drag(
    drag: TextMoveDragState,
    session: &mut EditorSession,
    geometry: &DocumentViewportGeometry,
    origin_px: (f64, f64),
    final_window_pt_px: Option<(f64, f64)>,
    copy_mode: bool,
) -> Result<TextMoveOutcome, CommandError> {
    if !drag.activated {
        let _ = hit_test_and_select_at_page_point(
            session,
            drag.anchor_page_index,
            drag.anchor_page_pt,
            false,
        );
        return Ok(TextMoveOutcome::CollapsedClick);
    }
    let resolved_target = final_window_pt_px
        .and_then(|wpt| geometry.window_to_nearest_page_point(origin_px, (0.0, 0.0), wpt))
        .and_then(|(page_idx, page_pt)| {
            project_text_move_target(
                session,
                &drag.source_story,
                &drag.source_selection.start.part_id,
                page_idx,
                page_pt,
            )
        })
        .or(drag.target_caret);
    let Some((target_pos, _)) = resolved_target else {
        return Ok(TextMoveOutcome::NoOp);
    };
    if is_text_move_self_drop(
        session,
        &drag.source_story,
        &drag.source_selection,
        &target_pos,
        copy_mode,
    ) {
        return Ok(TextMoveOutcome::NoOp);
    }
    let changed = commit_text_move_range(
        session,
        &drag.source_story,
        &drag.source_selection,
        &target_pos,
        copy_mode,
    )?;
    if !changed {
        return Ok(TextMoveOutcome::NoOp);
    }
    Ok(if copy_mode {
        TextMoveOutcome::Copied
    } else {
        TextMoveOutcome::Moved
    })
}

#[inline]
pub(super) fn should_select_sdt_control_on_canvas_click(control_kind: &str) -> bool {
    !is_legacy_form_control_kind(control_kind)
}

pub(super) fn classify_canvas_shortcut_route(req: &CommandRequest) -> CanvasShortcutRoute {
    match req.command.as_str() {
        "file.newBlank" => CanvasShortcutRoute::NewBlank,
        "file.save" => CanvasShortcutRoute::Save,
        "comment.create" if req.params["text"].as_str().is_none_or(str::is_empty) => {
            CanvasShortcutRoute::NewCommentComposer
        }
        "view.printPreview" => CanvasShortcutRoute::ActivateSlot("view.printPreview"),
        "view.toggleFullScreen" => CanvasShortcutRoute::ActivateSlot("view.fullScreen"),
        "view.toggleRibbonCollapsed" => CanvasShortcutRoute::ActivateSlot("view.ribbonCollapsed"),
        "insert.markIndexEntry" if req.params.as_object().is_some_and(|m| m.is_empty()) => {
            CanvasShortcutRoute::ActivateSlot("insert.markIndexEntry")
        }
        "insert.markTcEntry" if req.params.as_object().is_some_and(|m| m.is_empty()) => {
            CanvasShortcutRoute::ActivateSlot("insert.markTcEntry")
        }
        "insert.equation" if req.params.as_object().is_some_and(|m| m.is_empty()) => {
            CanvasShortcutRoute::ActivateSlot("insert.equation")
        }
        "proof.checkDocument" if req.params.as_object().is_none_or(|m| m.is_empty()) => {
            CanvasShortcutRoute::ActivateSlot("tools.spelling")
        }
        "proof.thesaurusLookup" if req.params.as_object().is_none_or(|m| m.is_empty()) => {
            CanvasShortcutRoute::ActivateSlot("tools.thesaurus")
        }
        _ => CanvasShortcutRoute::RunCommand,
    }
}

pub(super) fn dispatch_to_canvas_handling(dispatch: KeyDispatch) -> CanvasKeyDownHandling {
    match dispatch {
        // Printable keys, dead keys, AltGr, and IME text arrive via EntityInputHandler
        // (`WM_CHAR` on Windows / `NSTextInputClient::interpretKeyEvents:` on macOS).
        // Never insert text or prevent_default here so character input is delivered once.
        KeyDispatch::InsertText(_) | KeyDispatch::Ignored => {
            CanvasKeyDownHandling::LetInputHandlerDeliver
        }
        other => CanvasKeyDownHandling::Handle(other),
    }
}

pub(super) fn classify_canvas_keydown_with_keymap(
    keystroke: &gpui_kit::Keystroke,
    platform: rocx_commands::KeyPlatform,
    ime_active: bool,
    custom: &rocx_commands::CustomKeymap,
) -> CanvasKeyDownHandling {
    dispatch_to_canvas_handling(translate_keystroke_with_keymap(
        keystroke, platform, ime_active, custom,
    ))
}
