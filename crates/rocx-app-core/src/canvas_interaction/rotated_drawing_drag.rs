use super::{
    CommandError, CommandId, CommandRequest, CropRectFraction, DrawingHandleKind, EMU_PER_POINT,
    EditorSession, MIN_DRAWING_EXTENT_PT, NodeId, commit_crop_handle_drag,
    commit_drawing_drag_constrained, compute_crop_horizontal, compute_crop_vertical,
    drawing_handle_positions_for_drawing, drawing_is_floating, find_drawing_box,
    hit_test_drawing_handle_for_drawing, json, preview_crop_drag, preview_drawing_drag,
    preview_drawing_drag_constrained, read_existing_drawing_crop, read_existing_drawing_extent_emu,
};

/// Angular increment in degrees applied when `Ctrl` is held during rotation.
pub const ROTATION_SNAP_STEP_DEG: f64 = 5.0;

/// Handle layout and hit-testing options shared by rotated drawing helpers.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DrawingHandleLayoutOpts {
    pub is_floating: bool,
    pub zoom: f64,
    pub crop_mode: bool,
    pub is_shape: bool,
}

/// Parameters for committing any drawing handle drag in its original unrotated frame.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DrawingDragCommitArgs {
    pub drawing_id: NodeId,
    pub kind: DrawingHandleKind,
    pub unrotated_rect: kurbo::Rect,
    pub rotation_deg: f64,
    pub start_page_pt: (f64, f64),
    pub page_delta_pt: (f64, f64),
    pub constrain: bool,
}

/// Normalizes an angle in degrees into `[0.0, 360.0)`, clamping non-finite inputs to `0.0`.
#[must_use]
pub fn normalize_rotation_deg(deg: f64) -> f64 {
    if !deg.is_finite() {
        return 0.0;
    }
    let n = deg.rem_euclid(360.0);
    if n.abs() < 1e-6 || (360.0 - n).abs() < 1e-6 {
        0.0
    } else {
        n
    }
}

/// Returns `true` when `angle_deg` represents a non-zero rotation modulo `360°`.
#[must_use]
pub fn is_non_zero_rotation(angle_deg: f64) -> bool {
    let n = normalize_rotation_deg(angle_deg);
    n > 1e-6 && (360.0 - n) > 1e-6
}

/// Normalizes `deg` and optionally snaps it to the nearest [`ROTATION_SNAP_STEP_DEG`] multiple.
#[must_use]
pub fn snap_rotation_deg(deg: f64, snap_5_deg: bool) -> f64 {
    if !deg.is_finite() {
        return 0.0;
    }
    if snap_5_deg {
        normalize_rotation_deg((deg / ROTATION_SNAP_STEP_DEG).round() * ROTATION_SNAP_STEP_DEG)
    } else {
        normalize_rotation_deg(deg)
    }
}

/// Converts degrees into OOXML `ST_Angle` (`1/60,000`th of a degree) in `[0, 21_600_000)`.
#[must_use]
pub fn rotation_deg_to_60k(deg: f64) -> i32 {
    ((normalize_rotation_deg(deg) * 60_000.0).round() as i32).rem_euclid(21_600_000)
}

/// Rotates a 2D vector clockwise by `angle_deg` in Y-down page coordinates.
#[must_use]
pub fn rotate_vec(v: (f64, f64), angle_deg: f64) -> (f64, f64) {
    let (sin, cos) = angle_deg.to_radians().sin_cos();
    (v.0 * cos - v.1 * sin, v.0 * sin + v.1 * cos)
}

/// Rotates `pt` clockwise around `center` by `angle_deg` in Y-down page coordinates.
#[must_use]
pub fn rotate_point_around(pt: (f64, f64), center: kurbo::Point, angle_deg: f64) -> (f64, f64) {
    let (rx, ry) = rotate_vec((pt.0 - center.x, pt.1 - center.y), angle_deg);
    (center.x + rx, center.y + ry)
}

/// Computes the axis-aligned bounding-box size `(rot_w, rot_h)` of a `w × h` frame rotated by `angle_deg`.
#[must_use]
pub fn rotated_aabb_size(w: f64, h: f64, angle_deg: f64) -> (f64, f64) {
    let (sin, cos) = angle_deg.to_radians().sin_cos();
    let c = cos.abs();
    let s = sin.abs();
    (w * c + h * s, w * s + h * c)
}

/// Computes handle positions around `unrotated_rect`, rotated clockwise by `rotation_deg` around its center.
#[must_use]
pub fn drawing_handle_positions_rotated(
    unrotated_rect: kurbo::Rect,
    rotation_deg: f64,
    opts: DrawingHandleLayoutOpts,
) -> Vec<(DrawingHandleKind, (f64, f64))> {
    let mut handles = drawing_handle_positions_for_drawing(
        unrotated_rect,
        opts.is_floating,
        opts.zoom,
        opts.crop_mode,
        opts.is_shape,
    );
    if is_non_zero_rotation(rotation_deg) {
        let center = unrotated_rect.center();
        for (_, pt) in &mut handles {
            *pt = rotate_point_around(*pt, center, rotation_deg);
        }
    }
    handles
}

/// Hit-tests drawing overlay handles around the rotated original `unrotated_rect` frame.
#[must_use]
pub fn hit_test_drawing_handle_rotated(
    unrotated_rect: kurbo::Rect,
    rotation_deg: f64,
    page_pt: (f64, f64),
    opts: DrawingHandleLayoutOpts,
) -> Option<DrawingHandleKind> {
    let local_pt = if is_non_zero_rotation(rotation_deg) {
        rotate_point_around(page_pt, unrotated_rect.center(), -rotation_deg)
    } else {
        page_pt
    };
    hit_test_drawing_handle_for_drawing(
        unrotated_rect,
        opts.is_floating,
        local_pt,
        opts.zoom,
        opts.crop_mode,
        opts.is_shape,
    )
}

/// Computes the target rotation angle in `[0.0, 360.0)` during a polar rotation handle drag.
#[must_use]
pub fn preview_drawing_rotation_deg(
    initial_rect: kurbo::Rect,
    base_rotation_deg: f64,
    start_page_pt: (f64, f64),
    current_page_pt: (f64, f64),
    snap_5_deg: bool,
) -> f64 {
    let center = initial_rect.center();
    if !center.x.is_finite()
        || !center.y.is_finite()
        || !base_rotation_deg.is_finite()
        || !start_page_pt.0.is_finite()
        || !start_page_pt.1.is_finite()
        || !current_page_pt.0.is_finite()
        || !current_page_pt.1.is_finite()
    {
        return snap_rotation_deg(base_rotation_deg, false);
    }
    let (sx, sy) = (start_page_pt.0 - center.x, start_page_pt.1 - center.y);
    let (cx, cy) = (current_page_pt.0 - center.x, current_page_pt.1 - center.y);
    if sx.hypot(sy) < 1e-3 || cx.hypot(cy) < 1e-3 {
        return snap_rotation_deg(base_rotation_deg, snap_5_deg);
    }
    let delta_deg = (cy.atan2(cx) - sy.atan2(sx)).to_degrees();
    snap_rotation_deg(base_rotation_deg + delta_deg, snap_5_deg)
}

fn shift_rect_from_local_preview(
    unrotated_rect: kurbo::Rect,
    local_preview: kurbo::Rect,
    rotation_deg: f64,
) -> kurbo::Rect {
    let c0 = unrotated_rect.center();
    let dc_local = (
        local_preview.center().x - c0.x,
        local_preview.center().y - c0.y,
    );
    let dc_page = rotate_vec(dc_local, rotation_deg);
    let half_w = local_preview.width() * 0.5;
    let half_h = local_preview.height() * 0.5;
    let cx = c0.x + dc_page.0;
    let cy = c0.y + dc_page.1;
    kurbo::Rect::new(cx - half_w, cy - half_h, cx + half_w, cy + half_h)
}

/// Computes the updated unrotated frame when dragging a handle on a rotated drawing.
#[must_use]
pub fn preview_drawing_drag_rotated(
    unrotated_rect: kurbo::Rect,
    rotation_deg: f64,
    kind: DrawingHandleKind,
    page_delta_pt: (f64, f64),
    constrain_proportions: bool,
) -> kurbo::Rect {
    if !is_non_zero_rotation(rotation_deg) {
        return preview_drawing_drag_constrained(
            unrotated_rect,
            kind,
            page_delta_pt,
            constrain_proportions,
        );
    }
    let dx = if page_delta_pt.0.is_finite() {
        page_delta_pt.0
    } else {
        0.0
    };
    let dy = if page_delta_pt.1.is_finite() {
        page_delta_pt.1
    } else {
        0.0
    };
    if kind == DrawingHandleKind::Anchor {
        return kurbo::Rect::new(
            unrotated_rect.x0 + dx,
            unrotated_rect.y0 + dy,
            unrotated_rect.x1 + dx,
            unrotated_rect.y1 + dy,
        );
    }
    if kind == DrawingHandleKind::Rotate {
        return unrotated_rect;
    }
    let local_delta = rotate_vec((dx, dy), -rotation_deg);
    let local_preview = if kind.is_resize_handle() {
        preview_drawing_drag_constrained(unrotated_rect, kind, local_delta, constrain_proportions)
    } else {
        preview_drawing_drag(unrotated_rect, kind, local_delta)
    };
    shift_rect_from_local_preview(unrotated_rect, local_preview, rotation_deg)
}

/// Computes the updated unrotated frame when dragging a crop handle on a rotated drawing.
#[must_use]
pub fn preview_crop_drag_rotated(
    unrotated_rect: kurbo::Rect,
    rotation_deg: f64,
    kind: DrawingHandleKind,
    page_delta_pt: (f64, f64),
    crop: CropRectFraction,
) -> kurbo::Rect {
    if !is_non_zero_rotation(rotation_deg) {
        return preview_crop_drag(unrotated_rect, kind, page_delta_pt, crop);
    }
    let dx = if page_delta_pt.0.is_finite() {
        page_delta_pt.0
    } else {
        0.0
    };
    let dy = if page_delta_pt.1.is_finite() {
        page_delta_pt.1
    } else {
        0.0
    };
    let local_delta = rotate_vec((dx, dy), -rotation_deg);
    let local_preview = preview_crop_drag(unrotated_rect, kind, local_delta, crop);
    shift_rect_from_local_preview(unrotated_rect, local_preview, rotation_deg)
}

/// Commits an atomic `image.transform` command using polar angle delta around `initial_rect.center()`.
pub fn commit_drawing_rotation_drag(
    session: &mut EditorSession,
    drawing_id: NodeId,
    initial_rect: kurbo::Rect,
    start_page_pt: (f64, f64),
    current_page_pt: (f64, f64),
    snap_5_deg: bool,
) -> Result<bool, CommandError> {
    let base_deg = session
        .cached_layout()
        .and_then(|l| find_drawing_box(l, drawing_id))
        .map_or(0.0, |d| d.rotation_deg);
    let target_deg = preview_drawing_rotation_deg(
        initial_rect,
        base_deg,
        start_page_pt,
        current_page_pt,
        snap_5_deg,
    );
    let rotation_60k = rotation_deg_to_60k(target_deg);
    let out = session.execute_command(CommandRequest::new(
        CommandId::new("image.transform")?,
        json!({
            "drawingId": drawing_id.0,
            "rotation60k": rotation_60k
        }),
    ))?;
    Ok(out.changed)
}

fn rotated_anchor_offset_emu(
    center: (f64, f64),
    w_pt: f64,
    h_pt: f64,
    rotation_deg: f64,
) -> (i64, i64) {
    let (rot_w, rot_h) = rotated_aabb_size(w_pt, h_pt, rotation_deg);
    let x_emu = ((center.0 - 0.5 * rot_w).max(0.0) * EMU_PER_POINT).round() as i64;
    let y_emu = ((center.1 - 0.5 * rot_h).max(0.0) * EMU_PER_POINT).round() as i64;
    (x_emu, y_emu)
}

fn commit_crop_handle_drag_rotated(
    session: &mut EditorSession,
    drawing_id: NodeId,
    kind: DrawingHandleKind,
    unrotated_rect: kurbo::Rect,
    rotation_deg: f64,
    local_delta: (f64, f64),
) -> Result<bool, CommandError> {
    let (cur_w_emu, cur_h_emu) =
        read_existing_drawing_extent_emu(session, drawing_id, unrotated_rect);
    let (cur_left, cur_top, cur_right, cur_bottom) =
        read_existing_drawing_crop(session, drawing_id);
    let width_pt = if unrotated_rect.width().is_finite() {
        unrotated_rect.width().max(1.0)
    } else {
        1.0
    };
    let height_pt = if unrotated_rect.height().is_finite() {
        unrotated_rect.height().max(1.0)
    } else {
        1.0
    };
    let (left, right, new_width_emu) = compute_crop_horizontal(
        kind,
        cur_left,
        cur_right,
        local_delta.0,
        width_pt,
        cur_w_emu,
    );
    let (top, bottom, new_height_emu) = compute_crop_vertical(
        kind,
        cur_top,
        cur_bottom,
        local_delta.1,
        height_pt,
        cur_h_emu,
    );
    let mut params = json!({
        "drawingId": drawing_id.0,
        "left": left,
        "top": top,
        "right": right,
        "bottom": bottom,
        "widthEmu": new_width_emu,
        "heightEmu": new_height_emu,
    });
    if drawing_is_floating(session, drawing_id) {
        let dw_pt = (cur_w_emu - new_width_emu) as f64 / EMU_PER_POINT;
        let dh_pt = (cur_h_emu - new_height_emu) as f64 / EMU_PER_POINT;
        let moves_left = matches!(
            kind,
            DrawingHandleKind::CropLeft
                | DrawingHandleKind::CropTopLeft
                | DrawingHandleKind::CropBottomLeft
        );
        let moves_right = matches!(
            kind,
            DrawingHandleKind::CropRight
                | DrawingHandleKind::CropTopRight
                | DrawingHandleKind::CropBottomRight
        );
        let moves_top = matches!(
            kind,
            DrawingHandleKind::CropTop
                | DrawingHandleKind::CropTopLeft
                | DrawingHandleKind::CropTopRight
        );
        let moves_bottom = matches!(
            kind,
            DrawingHandleKind::CropBottom
                | DrawingHandleKind::CropBottomLeft
                | DrawingHandleKind::CropBottomRight
        );
        let dcx_local = if moves_left {
            0.5 * dw_pt
        } else if moves_right {
            -0.5 * dw_pt
        } else {
            0.0
        };
        let dcy_local = if moves_top {
            0.5 * dh_pt
        } else if moves_bottom {
            -0.5 * dh_pt
        } else {
            0.0
        };
        let dc_page = rotate_vec((dcx_local, dcy_local), rotation_deg);
        let c0 = unrotated_rect.center();
        let (ox_emu, oy_emu) = rotated_anchor_offset_emu(
            (c0.x + dc_page.0, c0.y + dc_page.1),
            new_width_emu as f64 / EMU_PER_POINT,
            new_height_emu as f64 / EMU_PER_POINT,
            rotation_deg,
        );
        if let Some(obj) = params.as_object_mut() {
            obj.insert(
                "position".to_owned(),
                json!({
                    "relativeFromH": "page",
                    "offsetXEmu": ox_emu,
                    "relativeFromV": "page",
                    "offsetYEmu": oy_emu,
                }),
            );
        }
    }
    let out =
        session.execute_command(CommandRequest::new(CommandId::new("image.crop")?, params))?;
    Ok(out.changed)
}

/// Commits an atomic drawing drag using the original unrotated image frame as reference.
pub fn commit_drawing_drag_rotated(
    session: &mut EditorSession,
    args: DrawingDragCommitArgs,
) -> Result<bool, CommandError> {
    if args.kind == DrawingHandleKind::Rotate {
        let current = (
            args.start_page_pt.0 + args.page_delta_pt.0,
            args.start_page_pt.1 + args.page_delta_pt.1,
        );
        return commit_drawing_rotation_drag(
            session,
            args.drawing_id,
            args.unrotated_rect,
            args.start_page_pt,
            current,
            args.constrain,
        );
    }
    if !is_non_zero_rotation(args.rotation_deg) {
        return commit_drawing_drag_constrained(
            session,
            args.drawing_id,
            args.kind,
            args.unrotated_rect,
            args.page_delta_pt,
            args.constrain,
        );
    }
    if args.kind.is_resize_handle() {
        let preview = preview_drawing_drag_rotated(
            args.unrotated_rect,
            args.rotation_deg,
            args.kind,
            args.page_delta_pt,
            args.constrain,
        );
        let w_pt = preview.width().max(MIN_DRAWING_EXTENT_PT);
        let h_pt = preview.height().max(MIN_DRAWING_EXTENT_PT);
        let width_emu = (w_pt * EMU_PER_POINT).round() as i64;
        let height_emu = (h_pt * EMU_PER_POINT).round() as i64;
        let params = if drawing_is_floating(session, args.drawing_id) {
            let (ox_emu, oy_emu) = rotated_anchor_offset_emu(
                (preview.center().x, preview.center().y),
                w_pt,
                h_pt,
                args.rotation_deg,
            );
            json!({
                "drawingId": args.drawing_id.0,
                "widthEmu": width_emu,
                "heightEmu": height_emu,
                "position": {
                    "relativeFromH": "page",
                    "offsetXEmu": ox_emu,
                    "relativeFromV": "page",
                    "offsetYEmu": oy_emu,
                }
            })
        } else {
            json!({
                "drawingId": args.drawing_id.0,
                "widthEmu": width_emu,
                "heightEmu": height_emu,
            })
        };
        let out = session
            .execute_command(CommandRequest::new(CommandId::new("image.resize")?, params))?;
        return Ok(out.changed);
    }
    if args.kind.is_crop_handle() {
        let dx = if args.page_delta_pt.0.is_finite() {
            args.page_delta_pt.0
        } else {
            0.0
        };
        let dy = if args.page_delta_pt.1.is_finite() {
            args.page_delta_pt.1
        } else {
            0.0
        };
        let local_delta = rotate_vec((dx, dy), -args.rotation_deg);
        return commit_crop_handle_drag_rotated(
            session,
            args.drawing_id,
            args.kind,
            args.unrotated_rect,
            args.rotation_deg,
            local_delta,
        );
    }
    if args.kind == DrawingHandleKind::Anchor {
        let dx = if args.page_delta_pt.0.is_finite() {
            args.page_delta_pt.0
        } else {
            0.0
        };
        let dy = if args.page_delta_pt.1.is_finite() {
            args.page_delta_pt.1
        } else {
            0.0
        };
        let c0 = args.unrotated_rect.center();
        let (ox_emu, oy_emu) = rotated_anchor_offset_emu(
            (c0.x + dx, c0.y + dy),
            args.unrotated_rect.width(),
            args.unrotated_rect.height(),
            args.rotation_deg,
        );
        let out = session.execute_command(CommandRequest::new(
            CommandId::new("image.position")?,
            json!({
                "drawingId": args.drawing_id.0,
                "relativeFromH": "page",
                "offsetXEmu": ox_emu,
                "relativeFromV": "page",
                "offsetYEmu": oy_emu,
            }),
        ))?;
        return Ok(out.changed);
    }
    commit_crop_handle_drag(
        session,
        args.drawing_id,
        args.kind,
        args.unrotated_rect,
        args.page_delta_pt,
    )
}
