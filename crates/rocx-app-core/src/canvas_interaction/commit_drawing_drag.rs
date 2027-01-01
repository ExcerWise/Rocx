use super::{
    BTreeMap, BTreeSet, CanvasContextMenuSnapshot, CaretProofingCollect, CommandError, CommandId,
    CommandRequest, CommentService, CommentSpanWalk, CommentThread,
    ContextMenuComplianceDiagnostic, ContextMenuRuleDiagnostic, CropRectFraction,
    DocumentImeController, DrawingHandleKind, DrawingSnapGrid, EMU_PER_POINT, EditorSession,
    MAX_DIALOG_SUGGESTIONS, MIN_DRAWING_EXTENT_PT, NodeId, NodeKind, OoxmlElement, OoxmlNode,
    RevisionInventory, active_revision_node_at_selection, commit_crop_handle_drag,
    commit_drawing_rotation_drag, drawing_is_floating, expanded_uncropped_drawing_rect,
    find_hyperlink_at_caret, is_comment_authored_by_current_user, json, pick_comment_at_range,
    select_comment_span_range, selection_in_table, slice_utf16_str,
};

/// Computes live preview bounds during a drawing handle drag.
#[must_use]
pub fn preview_drawing_drag(
    initial_rect: kurbo::Rect,
    kind: DrawingHandleKind,
    delta_pt: (f64, f64),
) -> kurbo::Rect {
    let dx = if delta_pt.0.is_finite() {
        delta_pt.0
    } else {
        0.0
    };
    let dy = if delta_pt.1.is_finite() {
        delta_pt.1
    } else {
        0.0
    };
    match kind {
        DrawingHandleKind::TopLeft | DrawingHandleKind::CropTopLeft => kurbo::Rect::new(
            (initial_rect.x0 + dx).min(initial_rect.x1 - MIN_DRAWING_EXTENT_PT),
            (initial_rect.y0 + dy).min(initial_rect.y1 - MIN_DRAWING_EXTENT_PT),
            initial_rect.x1,
            initial_rect.y1,
        ),
        DrawingHandleKind::TopCenter | DrawingHandleKind::CropTop => kurbo::Rect::new(
            initial_rect.x0,
            (initial_rect.y0 + dy).min(initial_rect.y1 - MIN_DRAWING_EXTENT_PT),
            initial_rect.x1,
            initial_rect.y1,
        ),
        DrawingHandleKind::TopRight | DrawingHandleKind::CropTopRight => kurbo::Rect::new(
            initial_rect.x0,
            (initial_rect.y0 + dy).min(initial_rect.y1 - MIN_DRAWING_EXTENT_PT),
            (initial_rect.x1 + dx).max(initial_rect.x0 + MIN_DRAWING_EXTENT_PT),
            initial_rect.y1,
        ),
        DrawingHandleKind::MiddleLeft | DrawingHandleKind::CropLeft => kurbo::Rect::new(
            (initial_rect.x0 + dx).min(initial_rect.x1 - MIN_DRAWING_EXTENT_PT),
            initial_rect.y0,
            initial_rect.x1,
            initial_rect.y1,
        ),
        DrawingHandleKind::MiddleRight | DrawingHandleKind::CropRight => kurbo::Rect::new(
            initial_rect.x0,
            initial_rect.y0,
            (initial_rect.x1 + dx).max(initial_rect.x0 + MIN_DRAWING_EXTENT_PT),
            initial_rect.y1,
        ),
        DrawingHandleKind::BottomLeft | DrawingHandleKind::CropBottomLeft => kurbo::Rect::new(
            (initial_rect.x0 + dx).min(initial_rect.x1 - MIN_DRAWING_EXTENT_PT),
            initial_rect.y0,
            initial_rect.x1,
            (initial_rect.y1 + dy).max(initial_rect.y0 + MIN_DRAWING_EXTENT_PT),
        ),
        DrawingHandleKind::BottomCenter | DrawingHandleKind::CropBottom => kurbo::Rect::new(
            initial_rect.x0,
            initial_rect.y0,
            initial_rect.x1,
            (initial_rect.y1 + dy).max(initial_rect.y0 + MIN_DRAWING_EXTENT_PT),
        ),
        DrawingHandleKind::BottomRight | DrawingHandleKind::CropBottomRight => kurbo::Rect::new(
            initial_rect.x0,
            initial_rect.y0,
            (initial_rect.x1 + dx).max(initial_rect.x0 + MIN_DRAWING_EXTENT_PT),
            (initial_rect.y1 + dy).max(initial_rect.y0 + MIN_DRAWING_EXTENT_PT),
        ),
        DrawingHandleKind::Anchor => kurbo::Rect::new(
            initial_rect.x0 + dx,
            initial_rect.y0 + dy,
            initial_rect.x1 + dx,
            initial_rect.y1 + dy,
        ),
        DrawingHandleKind::Rotate => initial_rect,
    }
}

/// Computes live preview bounds during a crop handle drag, clamped inside the uncropped source frame.
#[must_use]
pub fn preview_crop_drag(
    initial_rect: kurbo::Rect,
    kind: DrawingHandleKind,
    delta_pt: (f64, f64),
    crop: CropRectFraction,
) -> kurbo::Rect {
    let raw = preview_drawing_drag(initial_rect, kind, delta_pt);
    if !kind.is_crop_handle() {
        return raw;
    }
    let uncropped = expanded_uncropped_drawing_rect(initial_rect, crop);
    let x0 = raw.x0.max(uncropped.x0).min(raw.x1 - MIN_DRAWING_EXTENT_PT);
    let y0 = raw.y0.max(uncropped.y0).min(raw.y1 - MIN_DRAWING_EXTENT_PT);
    let x1 = raw.x1.min(uncropped.x1).max(x0 + MIN_DRAWING_EXTENT_PT);
    let y1 = raw.y1.min(uncropped.y1).max(y0 + MIN_DRAWING_EXTENT_PT);
    kurbo::Rect::new(x0, y0, x1, y1)
}

/// Snaps a scalar coordinate in points to the nearest `grid_spacing_pt` multiple when `enabled`
/// is `true` and `alt_bypass` is `false`. Returns `val_pt` unchanged on non-finite or
/// non-positive spacing inputs.
#[must_use]
pub fn snap_pt_to_grid(val_pt: f64, grid_spacing_pt: f64, enabled: bool, alt_bypass: bool) -> f64 {
    if !enabled
        || alt_bypass
        || !val_pt.is_finite()
        || !grid_spacing_pt.is_finite()
        || grid_spacing_pt <= 0.0
    {
        return val_pt;
    }
    let snapped = (val_pt / grid_spacing_pt).round() * grid_spacing_pt;
    if snapped == 0.0 { 0.0 } else { snapped }
}

/// Snaps a 2D coordinate `(x_pt, y_pt)` in points to `grid_spacing_pt` when `enabled` is `true`
/// and `alt_bypass` is `false`.
#[must_use]
pub fn snap_point_to_grid(
    pt: (f64, f64),
    grid_spacing_pt: f64,
    enabled: bool,
    alt_bypass: bool,
) -> (f64, f64) {
    (
        snap_pt_to_grid(pt.0, grid_spacing_pt, enabled, alt_bypass),
        snap_pt_to_grid(pt.1, grid_spacing_pt, enabled, alt_bypass),
    )
}

/// Applies Snap-to-Grid relative to `grid.origin_pt` for floating drawings (non-rotating handles).
#[must_use]
pub fn snap_drawing_drag_delta_with_origin(
    initial_rect: kurbo::Rect,
    kind: DrawingHandleKind,
    raw_delta_pt: (f64, f64),
    is_floating: bool,
    grid: DrawingSnapGrid,
) -> (f64, f64) {
    if !is_floating || !grid.enabled || grid.alt_bypass || kind == DrawingHandleKind::Rotate {
        return raw_delta_pt;
    }
    let (ox, oy) = (
        if grid.origin_pt.0.is_finite() {
            grid.origin_pt.0
        } else {
            0.0
        },
        if grid.origin_pt.1.is_finite() {
            grid.origin_pt.1
        } else {
            0.0
        },
    );
    let snap_axis = |val: f64, origin: f64| -> f64 {
        origin + snap_pt_to_grid(val - origin, grid.spacing_pt, true, false)
    };
    let (dx, dy) = raw_delta_pt;
    let snap_x0 = snap_axis(initial_rect.x0 + dx, ox) - initial_rect.x0;
    let snap_x1 = snap_axis(initial_rect.x1 + dx, ox) - initial_rect.x1;
    let snap_y0 = snap_axis(initial_rect.y0 + dy, oy) - initial_rect.y0;
    let snap_y1 = snap_axis(initial_rect.y1 + dy, oy) - initial_rect.y1;
    match kind {
        DrawingHandleKind::Anchor => {
            let tx = snap_axis(initial_rect.x0 + dx, ox);
            let ty = snap_axis(initial_rect.y0 + dy, oy);
            (tx - initial_rect.x0, ty - initial_rect.y0)
        }
        DrawingHandleKind::TopLeft | DrawingHandleKind::CropTopLeft => (snap_x0, snap_y0),
        DrawingHandleKind::TopCenter | DrawingHandleKind::CropTop => (dx, snap_y0),
        DrawingHandleKind::TopRight | DrawingHandleKind::CropTopRight => (snap_x1, snap_y0),
        DrawingHandleKind::MiddleLeft | DrawingHandleKind::CropLeft => (snap_x0, dy),
        DrawingHandleKind::MiddleRight | DrawingHandleKind::CropRight => (snap_x1, dy),
        DrawingHandleKind::BottomLeft | DrawingHandleKind::CropBottomLeft => (snap_x0, snap_y1),
        DrawingHandleKind::BottomCenter | DrawingHandleKind::CropBottom => (dx, snap_y1),
        DrawingHandleKind::BottomRight | DrawingHandleKind::CropBottomRight => (snap_x1, snap_y1),
        DrawingHandleKind::Rotate => raw_delta_pt,
    }
}

/// Applies Snap-to-Grid to a raw drawing drag delta for floating drawings (non-rotating handles).
#[must_use]
pub fn snap_drawing_drag_delta(
    initial_rect: kurbo::Rect,
    kind: DrawingHandleKind,
    raw_delta_pt: (f64, f64),
    is_floating: bool,
    grid_spacing_pt: f64,
    enabled: bool,
    alt_bypass: bool,
) -> (f64, f64) {
    snap_drawing_drag_delta_with_origin(
        initial_rect,
        kind,
        raw_delta_pt,
        is_floating,
        DrawingSnapGrid {
            origin_pt: (0.0, 0.0),
            spacing_pt: grid_spacing_pt,
            enabled,
            alt_bypass,
        },
    )
}

/// Computes live preview bounds during a drawing handle drag with optional Snap-to-Grid.
#[must_use]
pub fn preview_drawing_drag_snapped(
    initial_rect: kurbo::Rect,
    kind: DrawingHandleKind,
    raw_delta_pt: (f64, f64),
    is_floating: bool,
    grid_spacing_pt: f64,
    enabled: bool,
    alt_bypass: bool,
) -> kurbo::Rect {
    let delta = snap_drawing_drag_delta(
        initial_rect,
        kind,
        raw_delta_pt,
        is_floating,
        grid_spacing_pt,
        enabled,
        alt_bypass,
    );
    preview_drawing_drag(initial_rect, kind, delta)
}

/// Computes live preview bounds during a drawing handle drag, optionally locking aspect ratio.
#[must_use]
pub fn preview_drawing_drag_constrained(
    initial_rect: kurbo::Rect,
    kind: DrawingHandleKind,
    delta_pt: (f64, f64),
    constrain_proportions: bool,
) -> kurbo::Rect {
    if !constrain_proportions || !kind.is_resize_handle() {
        return preview_drawing_drag(initial_rect, kind, delta_pt);
    }
    let w0 = initial_rect.width();
    let h0 = initial_rect.height();
    if !initial_rect.x0.is_finite()
        || !initial_rect.y0.is_finite()
        || !initial_rect.x1.is_finite()
        || !initial_rect.y1.is_finite()
        || !w0.is_finite()
        || !h0.is_finite()
        || w0 <= 0.0
        || h0 <= 0.0
    {
        return preview_drawing_drag(initial_rect, kind, delta_pt);
    }
    let dx = if delta_pt.0.is_finite() {
        delta_pt.0
    } else {
        0.0
    };
    let dy = if delta_pt.1.is_finite() {
        delta_pt.1
    } else {
        0.0
    };
    let s_min = (MIN_DRAWING_EXTENT_PT / w0).max(MIN_DRAWING_EXTENT_PT / h0);
    let dominant = |sx: f64, sy: f64| {
        if (sx - 1.0).abs() >= (sy - 1.0).abs() {
            sx
        } else {
            sy
        }
    };
    let raw_scale = match kind {
        DrawingHandleKind::TopLeft => dominant((w0 - dx) / w0, (h0 - dy) / h0),
        DrawingHandleKind::TopRight => dominant((w0 + dx) / w0, (h0 - dy) / h0),
        DrawingHandleKind::BottomLeft => dominant((w0 - dx) / w0, (h0 + dy) / h0),
        DrawingHandleKind::BottomRight => dominant((w0 + dx) / w0, (h0 + dy) / h0),
        DrawingHandleKind::TopCenter => (h0 - dy) / h0,
        DrawingHandleKind::BottomCenter => (h0 + dy) / h0,
        DrawingHandleKind::MiddleLeft => (w0 - dx) / w0,
        DrawingHandleKind::MiddleRight => (w0 + dx) / w0,
        _ => return preview_drawing_drag(initial_rect, kind, delta_pt),
    };
    let scale = raw_scale.max(s_min);
    let w = w0 * scale;
    let h = h0 * scale;
    let cx = 0.5 * (initial_rect.x0 + initial_rect.x1);
    let cy = 0.5 * (initial_rect.y0 + initial_rect.y1);
    match kind {
        DrawingHandleKind::TopLeft => kurbo::Rect::new(
            initial_rect.x1 - w,
            initial_rect.y1 - h,
            initial_rect.x1,
            initial_rect.y1,
        ),
        DrawingHandleKind::TopRight => kurbo::Rect::new(
            initial_rect.x0,
            initial_rect.y1 - h,
            initial_rect.x0 + w,
            initial_rect.y1,
        ),
        DrawingHandleKind::BottomLeft => kurbo::Rect::new(
            initial_rect.x1 - w,
            initial_rect.y0,
            initial_rect.x1,
            initial_rect.y0 + h,
        ),
        DrawingHandleKind::BottomRight => kurbo::Rect::new(
            initial_rect.x0,
            initial_rect.y0,
            initial_rect.x0 + w,
            initial_rect.y0 + h,
        ),
        DrawingHandleKind::TopCenter => kurbo::Rect::new(
            cx - 0.5 * w,
            initial_rect.y1 - h,
            cx + 0.5 * w,
            initial_rect.y1,
        ),
        DrawingHandleKind::BottomCenter => kurbo::Rect::new(
            cx - 0.5 * w,
            initial_rect.y0,
            cx + 0.5 * w,
            initial_rect.y0 + h,
        ),
        DrawingHandleKind::MiddleLeft => kurbo::Rect::new(
            initial_rect.x1 - w,
            cy - 0.5 * h,
            initial_rect.x1,
            cy + 0.5 * h,
        ),
        DrawingHandleKind::MiddleRight => kurbo::Rect::new(
            initial_rect.x0,
            cy - 0.5 * h,
            initial_rect.x0 + w,
            cy + 0.5 * h,
        ),
        _ => preview_drawing_drag(initial_rect, kind, delta_pt),
    }
}

/// Commits an atomic drawing resize/crop/rotate/anchor command after drag release.
pub fn commit_drawing_drag(
    session: &mut EditorSession,
    drawing_id: NodeId,
    kind: DrawingHandleKind,
    initial_rect: kurbo::Rect,
    delta_pt: (f64, f64),
) -> Result<bool, CommandError> {
    commit_drawing_drag_constrained(session, drawing_id, kind, initial_rect, delta_pt, false)
}

/// Commits an atomic drawing drag command, optionally locking resize proportions.
pub fn commit_drawing_drag_constrained(
    session: &mut EditorSession,
    drawing_id: NodeId,
    kind: DrawingHandleKind,
    initial_rect: kurbo::Rect,
    delta_pt: (f64, f64),
    constrain_proportions: bool,
) -> Result<bool, CommandError> {
    match kind {
        DrawingHandleKind::TopLeft
        | DrawingHandleKind::TopCenter
        | DrawingHandleKind::TopRight
        | DrawingHandleKind::MiddleLeft
        | DrawingHandleKind::MiddleRight
        | DrawingHandleKind::BottomLeft
        | DrawingHandleKind::BottomCenter
        | DrawingHandleKind::BottomRight => {
            let preview = preview_drawing_drag_constrained(
                initial_rect,
                kind,
                delta_pt,
                constrain_proportions,
            );
            let width_emu =
                ((preview.width().max(MIN_DRAWING_EXTENT_PT)) * EMU_PER_POINT).round() as i64;
            let height_emu =
                ((preview.height().max(MIN_DRAWING_EXTENT_PT)) * EMU_PER_POINT).round() as i64;
            let moves_origin = matches!(
                kind,
                DrawingHandleKind::TopLeft
                    | DrawingHandleKind::TopCenter
                    | DrawingHandleKind::TopRight
                    | DrawingHandleKind::MiddleLeft
                    | DrawingHandleKind::BottomLeft
            ) || (constrain_proportions
                && matches!(
                    kind,
                    DrawingHandleKind::BottomCenter | DrawingHandleKind::MiddleRight
                ));
            let params = if moves_origin && drawing_is_floating(session, drawing_id) {
                json!({
                    "drawingId": drawing_id.0,
                    "widthEmu": width_emu,
                    "heightEmu": height_emu,
                    "position": {
                        "relativeFromH": "page",
                        "offsetXEmu": (preview.x0.max(0.0) * EMU_PER_POINT).round() as i64,
                        "relativeFromV": "page",
                        "offsetYEmu": (preview.y0.max(0.0) * EMU_PER_POINT).round() as i64,
                    }
                })
            } else {
                json!({
                    "drawingId": drawing_id.0,
                    "widthEmu": width_emu,
                    "heightEmu": height_emu
                })
            };
            let out = session
                .execute_command(CommandRequest::new(CommandId::new("image.resize")?, params))?;
            Ok(out.changed)
        }
        DrawingHandleKind::Rotate => {
            let start = (initial_rect.center().x, initial_rect.y0 - 18.0);
            let current = (start.0 + delta_pt.0, start.1 + delta_pt.1);
            commit_drawing_rotation_drag(
                session,
                drawing_id,
                initial_rect,
                start,
                current,
                constrain_proportions,
            )
        }
        DrawingHandleKind::CropTopLeft
        | DrawingHandleKind::CropTop
        | DrawingHandleKind::CropTopRight
        | DrawingHandleKind::CropRight
        | DrawingHandleKind::CropBottomRight
        | DrawingHandleKind::CropBottom
        | DrawingHandleKind::CropBottomLeft
        | DrawingHandleKind::CropLeft => {
            commit_crop_handle_drag(session, drawing_id, kind, initial_rect, delta_pt)
        }
        DrawingHandleKind::Anchor => {
            let preview = preview_drawing_drag(initial_rect, kind, delta_pt);
            let out = session.execute_command(CommandRequest::new(
                CommandId::new("image.position")?,
                json!({
                    "drawingId": drawing_id.0,
                    "relativeFromH": "page",
                    "offsetXEmu": (preview.x0.max(0.0) * EMU_PER_POINT).round() as i64,
                    "relativeFromV": "page",
                    "offsetYEmu": (preview.y0.max(0.0) * EMU_PER_POINT).round() as i64,
                }),
            ))?;
            Ok(out.changed)
        }
    }
}

pub(super) fn parse_string_list_capped(val: &serde_json::Value, cap: usize) -> Vec<String> {
    val.as_array()
        .map(|arr| {
            arr.iter()
                .filter_map(|item| item.as_str().map(str::to_owned))
                .take(cap)
                .collect()
        })
        .unwrap_or_default()
}

pub(super) fn parse_context_menu_rule_diagnostic(
    span: &serde_json::Value,
    category: rocx_proof::ProofCategory,
) -> Option<ContextMenuRuleDiagnostic> {
    let paragraph_id = span["paragraphId"].as_u64()?;
    let utf16_start = u32::try_from(span["utf16Start"].as_u64()?).ok()?;
    let utf16_end = u32::try_from(span["utf16End"].as_u64()?).ok()?;
    let rule_code = span["code"].as_str()?.to_owned();
    let message = span["message"].as_str()?.to_owned();
    let suggestions = parse_string_list_capped(&span["suggestions"], MAX_DIALOG_SUGGESTIONS.min(5));
    Some(ContextMenuRuleDiagnostic {
        category,
        rule_code,
        message,
        paragraph_id,
        utf16_start,
        utf16_end,
        suggestions,
    })
}

pub(super) fn decode_utf16_slice_clean(units: &[u16]) -> String {
    char::decode_utf16(units.iter().copied())
        .filter_map(Result::ok)
        .collect()
}

pub(super) fn extract_compliance_context(
    text: Option<&str>,
    start: u32,
    end: u32,
) -> (String, String, String) {
    let Some(text) = text else {
        return (String::new(), String::new(), String::new());
    };
    let units: Vec<u16> = text.encode_utf16().collect();
    let s = (start as usize).min(units.len());
    let e = (end as usize).clamp(s, units.len());
    let ctx_before_start = s.saturating_sub(24);
    let ctx_after_end = (e + 24).min(units.len());
    let current_text = decode_utf16_slice_clean(&units[s..e]);
    let mut before = decode_utf16_slice_clean(&units[ctx_before_start..s]);
    if ctx_before_start > 0 {
        before.insert(0, '…');
    }
    let mut after = decode_utf16_slice_clean(&units[e..ctx_after_end]);
    if ctx_after_end < units.len() {
        after.push('…');
    }
    (current_text, before, after)
}

pub(super) fn parse_context_menu_compliance_diagnostic(
    span: &serde_json::Value,
    active_text: Option<&str>,
) -> Option<ContextMenuComplianceDiagnostic> {
    let paragraph_id = span["paragraphId"].as_u64()?;
    let utf16_start = u32::try_from(span["utf16Start"].as_u64()?).ok()?;
    let utf16_end = u32::try_from(span["utf16End"].as_u64()?).ok()?;
    let rule_id = span["code"].as_str()?.to_owned();
    let message = span["message"].as_str()?.to_owned();
    let meta: rocx_proof::ComplianceSpanMeta =
        serde_json::from_value(span["compliance"].clone()).ok()?;
    let suggestions = parse_string_list_capped(&span["suggestions"], MAX_DIALOG_SUGGESTIONS.min(5));
    let (current_text, context_before, context_after) =
        extract_compliance_context(active_text, utf16_start, utf16_end);
    Some(ContextMenuComplianceDiagnostic {
        paragraph_id,
        utf16_start,
        utf16_end,
        pack_id: meta.pack_id,
        rule_id,
        rule_title: meta.rule_title,
        domain: meta.domain,
        language: meta.language,
        message,
        source_ref: meta.source_ref,
        occurrence_hash: meta.occurrence_hash,
        current_text,
        context_before,
        context_after,
        suggestions,
        fix_action: meta.fix_action,
    })
}

pub(super) fn collect_caret_proofing_snapshot(session: &mut EditorSession) -> CaretProofingCollect {
    let mut out_collect = CaretProofingCollect {
        spelling_word: None,
        suggestions: Vec::new(),
        grammar_issue: None,
        compliance_issue: None,
    };

    let Ok(cmd) = CommandId::new("proof.suggestionsAtCaret") else {
        return out_collect;
    };
    let Ok(out) = session.execute_command(CommandRequest::new(cmd, json!({}))) else {
        return out_collect;
    };
    let active_text = DocumentImeController::active_paragraph_text(session);
    let Some(spans) = out.data["spans"].as_array() else {
        return out_collect;
    };
    let cap = MAX_DIALOG_SUGGESTIONS.min(5);
    for span in spans {
        let Ok(category) =
            serde_json::from_value::<rocx_proof::ProofCategory>(span["category"].clone())
        else {
            continue;
        };
        match category {
            rocx_proof::ProofCategory::Spelling => {
                if out_collect.spelling_word.is_none()
                    && let (Some(start), Some(end), Some(text)) = (
                        span["utf16Start"].as_u64(),
                        span["utf16End"].as_u64(),
                        active_text.as_deref(),
                    )
                {
                    out_collect.spelling_word = slice_utf16_str(text, start as usize, end as usize);
                    out_collect.suggestions = parse_string_list_capped(&span["suggestions"], cap);
                }
            }
            rocx_proof::ProofCategory::Compliance => {
                if out_collect.compliance_issue.is_none() {
                    out_collect.compliance_issue =
                        parse_context_menu_compliance_diagnostic(span, active_text.as_deref());
                }
            }
            rocx_proof::ProofCategory::Grammar | rocx_proof::ProofCategory::Style => {
                if out_collect.grammar_issue.is_none() {
                    out_collect.grammar_issue = parse_context_menu_rule_diagnostic(span, category);
                }
            }
        }
    }
    out_collect
}

pub(super) fn collect_caret_synonyms(session: &mut EditorSession) -> (Option<String>, Vec<String>) {
    let Ok(cmd) = CommandId::new("proof.thesaurusLookup") else {
        return (None, Vec::new());
    };
    let Ok(out) = session.execute_command(CommandRequest::new(cmd, json!({}))) else {
        return (None, Vec::new());
    };
    if out.data["found"].as_bool() != Some(true) {
        return (None, Vec::new());
    }
    let Some(query) = out.data["query"].as_str().map(str::to_owned) else {
        return (None, Vec::new());
    };
    let entry: Option<rocx_contracts::ThesaurusEntry> =
        serde_json::from_value(out.data["entry"].clone())
            .ok()
            .flatten();
    let Some(entry) = entry else {
        return (None, Vec::new());
    };
    let mut seen = BTreeSet::new();
    seen.insert(query.to_lowercase());
    let mut synonyms = Vec::new();
    for sense in entry.senses {
        for candidate in sense.synonyms {
            let trimmed = candidate.trim();
            if trimmed.is_empty() || !seen.insert(trimmed.to_lowercase()) {
                continue;
            }
            synonyms.push(trimmed.to_owned());
            if synonyms.len() >= 5 {
                return (Some(query), synonyms);
            }
        }
    }
    if synonyms.is_empty() {
        return (None, Vec::new());
    }
    (Some(query), synonyms)
}

/// Builds proofing suggestions and contextual flags at the active caret for `PopupMenu`.
#[must_use]
pub fn build_context_menu_snapshot(session: &mut EditorSession) -> CanvasContextMenuSnapshot {
    let proofing = collect_caret_proofing_snapshot(session);
    let (synonym_word, synonyms) = collect_caret_synonyms(session);

    let hyperlink_id = find_hyperlink_at_caret(session);
    let can_add_comment = can_execute_command(session, "comment.create");
    let (active_revision_group_id, can_accept_change, can_reject_change) =
        resolve_context_menu_revision_state(session);
    let (active_comment_id, active_comment_is_current_user, can_edit_comment, can_remove_comment) =
        resolve_context_menu_comment_state(session);
    let snap = session.snapshot();
    CanvasContextMenuSnapshot {
        spelling_word: proofing.spelling_word,
        suggestions: proofing.suggestions,
        grammar_issue: proofing.grammar_issue,
        compliance_issue: proofing.compliance_issue,
        synonym_word,
        synonyms,
        in_table: selection_in_table(session),
        has_selection: !session.selection().is_caret_collapsed()
            || session.selection().selected_drawing().is_some(),
        has_drawing: session.selection().selected_drawing().is_some(),
        has_hyperlink: hyperlink_id.is_some(),
        hyperlink_id,
        can_undo: snap.can_undo,
        can_redo: snap.can_redo,
        can_add_comment,
        active_revision_group_id,
        can_accept_change,
        can_reject_change,
        active_comment_id,
        active_comment_is_current_user,
        can_edit_comment,
        can_remove_comment,
    }
}

pub(super) fn can_execute_command(session: &EditorSession, command: &str) -> bool {
    CommandId::new(command)
        .ok()
        .is_some_and(|cmd| session.can_execute(&cmd).enabled)
}

pub(super) fn resolve_context_menu_revision_state(
    session: &EditorSession,
) -> (Option<u64>, bool, bool) {
    let Some((part_id, rev_node_id)) = active_revision_node_at_selection(session) else {
        return (None, false, false);
    };
    let Ok(inv) = RevisionInventory::scan(session.package()) else {
        return (None, false, false);
    };
    let filter = session.markup_filter();
    let Some(group) = inv.groups.iter().find(|g| {
        g.atoms
            .iter()
            .any(|a| a.part_id == part_id && a.node_id == rev_node_id)
    }) else {
        return (None, false, false);
    };
    if !group.is_visible(filter) {
        return (None, false, false);
    }
    let all_authors_visible = group
        .atoms
        .iter()
        .all(|atom| filter.is_author_visible(atom.author()));
    let resolvable = !group.locked && !group.revision_ids.is_empty() && all_authors_visible;
    let can_accept = resolvable && can_execute_command(session, "review.acceptChange");
    let can_reject = resolvable && can_execute_command(session, "review.rejectChange");
    (Some(group.group_id.0), can_accept, can_reject)
}

pub(super) fn resolve_context_menu_comment_state(
    session: &EditorSession,
) -> (Option<String>, bool, bool, bool) {
    let filter = session.markup_filter();
    if !filter.show_comments {
        return (None, false, false, false);
    }
    let Ok(threads) = CommentService::list_threads(session.package(), None) else {
        return (None, false, false, false);
    };
    let threads_by_id: BTreeMap<&str, &CommentThread> = threads
        .iter()
        .filter(|t| filter.is_author_visible(&t.root.author))
        .map(|t| (t.root.id.as_str(), t))
        .collect();
    if threads_by_id.is_empty() {
        return (None, false, false, false);
    }

    let focus = session.selection().focus();
    let Some(part) = session.package().part(&focus.part_id) else {
        return (None, false, false, false);
    };
    let mut open_at_entry = Vec::new();
    let Some(para) =
        find_para_collecting_open_comments(&part.root, focus.paragraph_id, &mut open_at_entry, 0)
    else {
        return (None, false, false, false);
    };

    let mut walk = CommentSpanWalk::new(session.markup_mode(), filter, &open_at_entry);
    walk.walk_paragraph(para);
    let range = select_comment_span_range(session, walk.cursor);
    let Some(thread) = pick_comment_at_range(
        &walk.spans,
        &threads_by_id,
        range,
        session.active_comment_id(),
    ) else {
        return (None, false, false, false);
    };

    let is_own = is_comment_authored_by_current_user(&thread.root.author, &session.author().name);
    let can_remove = can_execute_command(session, "comment.delete");
    let can_edit = is_own && can_execute_command(session, "comment.edit");
    (Some(thread.root.id.clone()), is_own, can_edit, can_remove)
}

pub(super) fn update_open_comment_stack(elem: &OoxmlElement, open: &mut Vec<String>) {
    let Some(cid) = elem.wml_attr("id") else {
        return;
    };
    if elem.kind == NodeKind::CommentRangeStart || elem.is_wml("commentRangeStart") {
        if !open.iter().any(|existing| existing == cid) {
            open.push(cid.to_owned());
        }
    } else if elem.kind == NodeKind::CommentRangeEnd || elem.is_wml("commentRangeEnd") {
        open.retain(|existing| existing != cid);
    }
}

pub(super) fn find_para_collecting_open_comments<'a>(
    elem: &'a OoxmlElement,
    target_para: NodeId,
    open: &mut Vec<String>,
    depth: usize,
) -> Option<&'a OoxmlElement> {
    if depth > 256 {
        return None;
    }
    if elem.id == target_para {
        return Some(elem);
    }
    if elem.is_wml("txbxContent") {
        let mut inner_open = Vec::new();
        for child in &elem.children {
            if let Some(ce) = child.as_element()
                && let Some(found) =
                    find_para_collecting_open_comments(ce, target_para, &mut inner_open, depth + 1)
            {
                *open = inner_open;
                return Some(found);
            }
        }
        return None;
    }
    update_open_comment_stack(elem, open);
    for child in &elem.children {
        if let Some(ce) = child.as_element()
            && let Some(found) =
                find_para_collecting_open_comments(ce, target_para, open, depth + 1)
        {
            return Some(found);
        }
    }
    None
}

pub(super) fn leaf_utf16_len(elem: &OoxmlElement, allow_del: bool) -> Option<usize> {
    let is_text = elem.kind == NodeKind::Text
        || (allow_del && elem.kind == NodeKind::DeletedText)
        || (elem.kind == NodeKind::Generic
            && (elem.is_wml("t") || (allow_del && elem.is_wml("delText"))));
    if is_text {
        let len = elem
            .children
            .iter()
            .filter_map(OoxmlNode::as_text)
            .map(|t| t.value.encode_utf16().count())
            .sum();
        return Some(len);
    }
    let is_unit = matches!(
        elem.kind,
        NodeKind::Tab
            | NodeKind::HardBreak
            | NodeKind::Drawing
            | NodeKind::EmbeddedObject
            | NodeKind::NoteReference
    ) || (elem.kind == NodeKind::Generic
        && (elem.is_wml("noBreakHyphen")
            || elem.is_wml("softHyphen")
            || elem.is_wml("sym")
            || elem.is_wml("object")));
    is_unit.then_some(1)
}
