use super::*;

/// Converts `(r, g, b)` to uppercase 6-digit hex without `#`.
#[must_use]
pub fn rgb_to_hex(r: u8, g: u8, b: u8) -> String {
    format!("{r:02X}{g:02X}{b:02X}")
}

/// Parses `"#RRGGBB"`, `"RRGGBB"`, or `#`-prefixed `"#RGB"` into `(r, g, b)`.
#[must_use]
pub fn parse_hex_rgb(raw: &str) -> Option<(u8, u8, u8)> {
    let trimmed = raw.trim();
    let has_hash = trimmed.starts_with('#');
    let hex = trimmed.strip_prefix('#').unwrap_or(trimmed);
    if !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    match hex.len() {
        6 => {
            let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
            let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
            let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
            Some((r, g, b))
        }
        3 if has_hash => {
            let r = u8::from_str_radix(&hex[0..1], 16).ok()? * 17;
            let g = u8::from_str_radix(&hex[1..2], 16).ok()? * 17;
            let b = u8::from_str_radix(&hex[2..3], 16).ok()? * 17;
            Some((r, g, b))
        }
        _ => None,
    }
}

/// Parses an RGB channel value from decimal (`0..=255`) or `#`-prefixed hex (`#0`..`#ff`).
#[must_use]
pub fn parse_color_channel_u8(raw: &str) -> Option<u8> {
    let trimmed = raw.trim();
    if let Some(hex) = trimmed.strip_prefix('#') {
        if hex.is_empty() || hex.len() > 2 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        return u8::from_str_radix(hex, 16).ok();
    }
    trimmed
        .parse::<u16>()
        .ok()
        .filter(|&v| v <= 255)
        .map(|v| v as u8)
}

/// Parses a continuous channel value (e.g. Hue `0..=360`, S/L `0..=100`) from decimal or `#`-prefixed hex.
#[must_use]
pub fn parse_color_channel_f32(raw: &str, max: f32) -> Option<f32> {
    let trimmed = raw.trim();
    if let Some(hex) = trimmed.strip_prefix('#') {
        if hex.is_empty() || hex.len() > 3 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        let val = u32::from_str_radix(hex, 16).ok()? as f32;
        return (val <= max).then_some(val);
    }
    trimmed
        .parse::<f32>()
        .ok()
        .filter(|v| v.is_finite() && (0.0..=max).contains(v))
}

/// Converts `(r, g, b)` (`0..=255`) into `(h [0..360), s [0..100], l [0..100])`.
#[must_use]
pub fn rgb_to_hsl(r: u8, g: u8, b: u8) -> (f32, f32, f32) {
    let rf = f32::from(r) / 255.0;
    let gf = f32::from(g) / 255.0;
    let bf = f32::from(b) / 255.0;
    let max = rf.max(gf).max(bf);
    let min = rf.min(gf).min(bf);
    let l = (max + min) * 0.5;
    let d = max - min;
    if d <= 1e-6 {
        return (0.0, 0.0, l * 100.0);
    }
    let s = if l > 0.5 {
        d / (2.0 - max - min)
    } else {
        d / (max + min)
    };
    let mut h = if (max - rf).abs() <= 1e-6 {
        (gf - bf) / d + if gf < bf { 6.0 } else { 0.0 }
    } else if (max - gf).abs() <= 1e-6 {
        (bf - rf) / d + 2.0
    } else {
        (rf - gf) / d + 4.0
    };
    h *= 60.0;
    (
        h.rem_euclid(360.0),
        (s * 100.0).clamp(0.0, 100.0),
        (l * 100.0).clamp(0.0, 100.0),
    )
}

pub(super) fn hue_to_rgb_component(p: f32, q: f32, mut t: f32) -> f32 {
    if t < 0.0 {
        t += 1.0;
    }
    if t > 1.0 {
        t -= 1.0;
    }
    if t < 1.0 / 6.0 {
        p + (q - p) * 6.0 * t
    } else if t < 0.5 {
        q
    } else if t < 2.0 / 3.0 {
        p + (q - p) * (2.0 / 3.0 - t) * 6.0
    } else {
        p
    }
}

/// Converts `(h [0..360), s [0..100], l [0..100])` into `(r, g, b)` (`0..=255`).
#[must_use]
pub fn hsl_to_rgb(h: f32, s: f32, l: f32) -> (u8, u8, u8) {
    let h_norm = h.rem_euclid(360.0) / 360.0;
    let s_norm = s.clamp(0.0, 100.0) / 100.0;
    let l_norm = l.clamp(0.0, 100.0) / 100.0;
    if s_norm <= 1e-6 {
        let v = (l_norm * 255.0).round().clamp(0.0, 255.0) as u8;
        return (v, v, v);
    }
    let q = if l_norm < 0.5 {
        l_norm * (1.0 + s_norm)
    } else {
        l_norm + s_norm - l_norm * s_norm
    };
    let p = 2.0 * l_norm - q;
    let r = (hue_to_rgb_component(p, q, h_norm + 1.0 / 3.0) * 255.0)
        .round()
        .clamp(0.0, 255.0) as u8;
    let g = (hue_to_rgb_component(p, q, h_norm) * 255.0)
        .round()
        .clamp(0.0, 255.0) as u8;
    let b = (hue_to_rgb_component(p, q, h_norm - 1.0 / 3.0) * 255.0)
        .round()
        .clamp(0.0, 255.0) as u8;
    (r, g, b)
}

/// Converts `(r, g, b)` (`0..=255`) into `(h [0..360), s [0..1], v [0..1])`.
#[must_use]
pub fn rgb_to_hsv(r: u8, g: u8, b: u8) -> (f32, f32, f32) {
    let rf = f32::from(r) / 255.0;
    let gf = f32::from(g) / 255.0;
    let bf = f32::from(b) / 255.0;
    let max = rf.max(gf).max(bf);
    let min = rf.min(gf).min(bf);
    let d = max - min;
    let s = if max <= 1e-6 { 0.0 } else { d / max };
    let h = if d <= 1e-6 {
        0.0
    } else if (max - rf).abs() <= 1e-6 {
        60.0 * (((gf - bf) / d).rem_euclid(6.0))
    } else if (max - gf).abs() <= 1e-6 {
        60.0 * ((bf - rf) / d + 2.0)
    } else {
        60.0 * ((rf - gf) / d + 4.0)
    };
    (h.rem_euclid(360.0), s.clamp(0.0, 1.0), max.clamp(0.0, 1.0))
}

/// Converts `(h [0..360), s [0..1], v [0..1])` into `(r, g, b)` (`0..=255`).
#[must_use]
pub fn hsv_to_rgb(h: f32, s: f32, v: f32) -> (u8, u8, u8) {
    let h_deg = h.rem_euclid(360.0);
    let s_c = s.clamp(0.0, 1.0);
    let v_c = v.clamp(0.0, 1.0);
    let c = v_c * s_c;
    let x = c * (1.0 - ((h_deg / 60.0) % 2.0 - 1.0).abs());
    let m = v_c - c;
    let (r1, g1, b1) = match (h_deg / 60.0).floor() as i32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    (
        ((r1 + m) * 255.0).round().clamp(0.0, 255.0) as u8,
        ((g1 + m) * 255.0).round().clamp(0.0, 255.0) as u8,
        ((b1 + m) * 255.0).round().clamp(0.0, 255.0) as u8,
    )
}

/// Maps any `(r, g, b)` color to the nearest OOXML `ST_HighlightColor` token.
#[must_use]
pub fn nearest_highlight_token(r: u8, g: u8, b: u8) -> &'static str {
    const PALETTE: &[(&str, u8, u8, u8)] = &[
        ("yellow", 255, 255, 0),
        ("green", 0, 255, 0),
        ("cyan", 0, 255, 255),
        ("magenta", 255, 0, 255),
        ("blue", 0, 0, 255),
        ("red", 255, 0, 0),
        ("darkBlue", 0, 0, 128),
        ("darkCyan", 0, 128, 128),
        ("darkGreen", 0, 128, 0),
        ("darkMagenta", 128, 0, 128),
        ("darkRed", 128, 0, 0),
        ("darkYellow", 128, 128, 0),
        ("darkGray", 128, 128, 128),
        ("lightGray", 211, 211, 211),
        ("black", 0, 0, 0),
        ("white", 255, 255, 255),
    ];
    let mut best_name = "yellow";
    let mut best_dist = i64::MAX;
    for &(name, pr, pg, pb) in PALETTE {
        let dr = i64::from(r) - i64::from(pr);
        let dg = i64::from(g) - i64::from(pg);
        let db = i64::from(b) - i64::from(pb);
        let dist = dr * dr + dg * dg + db * db;
        if dist < best_dist {
            best_dist = dist;
            best_name = name;
        }
    }
    best_name
}

pub(super) fn hsla_from_rgb(r: u8, g: u8, b: u8) -> Hsla {
    let packed = (u32::from(r) << 16) | (u32::from(g) << 8) | u32::from(b);
    rgb(packed).into()
}

pub(super) fn render_sv_square(
    st: &ColorPickerDialogState,
    weak: WeakEntity<AppWorkspaceView>,
) -> AnyElement {
    let hue = st.h;
    let marker_s = st.sv_s;
    let marker_v = st.sv_v;
    let bounds_cell = Rc::new(std::cell::Cell::new(Bounds::<Pixels>::default()));
    let bounds_paint = Rc::clone(&bounds_cell);
    let w_down = weak.clone();
    let w_move = weak.clone();
    let w_up = weak;
    let b_down = Rc::clone(&bounds_cell);
    let b_move = Rc::clone(&bounds_cell);

    div()
        .id("cp-sv-square")
        .w(px(COLOR_PICKER_SV_WIDTH_PX))
        .h(px(COLOR_PICKER_SV_HEIGHT_PX))
        .flex_shrink_0()
        .rounded_sm()
        .overflow_hidden()
        .border_1()
        .border_color(rgb(0x9CA3AF))
        .child(
            canvas(
                move |bounds, _, _| {
                    bounds_paint.set(bounds);
                },
                move |bounds, _, window, _| {
                    let cols = 32usize;
                    let rows = 24usize;
                    let cell_w = f32::from(bounds.size.width) / (cols as f32);
                    let cell_h = f32::from(bounds.size.height) / (rows as f32);
                    for row in 0..rows {
                        let v = 1.0 - ((row as f32 + 0.5) / (rows as f32));
                        for col in 0..cols {
                            let s = (col as f32 + 0.5) / (cols as f32);
                            let (cr, cg, cb) = hsv_to_rgb(hue, s, v);
                            let quad_bounds = Bounds::new(
                                point(
                                    bounds.origin.x + px(col as f32 * cell_w),
                                    bounds.origin.y + px(row as f32 * cell_h),
                                ),
                                size(px(cell_w + 0.75), px(cell_h + 0.75)),
                            );
                            window.paint_quad(fill(quad_bounds, hsla_from_rgb(cr, cg, cb)));
                        }
                    }
                    let mx = bounds.origin.x + px(marker_s * f32::from(bounds.size.width));
                    let my = bounds.origin.y + px((1.0 - marker_v) * f32::from(bounds.size.height));
                    let outer =
                        Bounds::new(point(mx - px(5.0), my - px(5.0)), size(px(10.0), px(10.0)));
                    let inner =
                        Bounds::new(point(mx - px(3.0), my - px(3.0)), size(px(6.0), px(6.0)));
                    window.paint_quad(fill(outer, rgb(0xFFFFFF)));
                    window.paint_quad(fill(inner, rgb(0x111827)));
                },
            )
            .size_full(),
        )
        .on_mouse_down(
            MouseButton::Left,
            move |ev: &MouseDownEvent, window, app| {
                let b = b_down.get();
                update_sv_from_pointer(&w_down, b, ev.position, true, window, app);
            },
        )
        .on_mouse_move(move |ev: &MouseMoveEvent, window, app| {
            let b = b_move.get();
            update_sv_from_pointer(&w_move, b, ev.position, false, window, app);
        })
        .on_mouse_up(MouseButton::Left, move |_, _, app| {
            let _ = w_up.update(app, |view, _| {
                view.dialog_host.color_picker.dragging_sv = false;
            });
        })
        .into_any_element()
}

pub(super) fn update_sv_from_pointer(
    weak: &WeakEntity<AppWorkspaceView>,
    bounds: Bounds<Pixels>,
    pos: gpui_kit::Point<Pixels>,
    start_drag: bool,
    window: &mut Window,
    app: &mut App,
) {
    let w = f32::from(bounds.size.width);
    let h = f32::from(bounds.size.height);
    if w <= 1.0 || h <= 1.0 {
        return;
    }
    let sx = ((f32::from(pos.x) - f32::from(bounds.origin.x)) / w).clamp(0.0, 1.0);
    let vy = (1.0 - (f32::from(pos.y) - f32::from(bounds.origin.y)) / h).clamp(0.0, 1.0);
    let _ = weak.update(app, |view, cx| {
        if start_drag {
            view.dialog_host.color_picker.dragging_sv = true;
        } else if !view.dialog_host.color_picker.dragging_sv {
            return;
        }
        let hue = view.dialog_host.color_picker.h;
        view.dialog_host.color_picker.set_from_hsv(hue, sx, vy);
        sync_color_picker_inputs(view, window, cx);
        cx.notify();
    });
}

pub(super) fn channel_fraction(st: &ColorPickerDialogState, ch: ColorChannel) -> f32 {
    match ch {
        ColorChannel::Red => f32::from(st.r) / 255.0,
        ColorChannel::Green => f32::from(st.g) / 255.0,
        ColorChannel::Blue => f32::from(st.b) / 255.0,
        ColorChannel::Hue => (st.h / 360.0).clamp(0.0, 1.0),
        ColorChannel::Saturation => (st.s / 100.0).clamp(0.0, 1.0),
        ColorChannel::Lightness => (st.l / 100.0).clamp(0.0, 1.0),
    }
}

pub(super) fn channel_sample_rgb(
    st: &ColorPickerDialogState,
    ch: ColorChannel,
    t: f32,
) -> (u8, u8, u8) {
    let tc = t.clamp(0.0, 1.0);
    match ch {
        ColorChannel::Red => ((tc * 255.0).round() as u8, st.g, st.b),
        ColorChannel::Green => (st.r, (tc * 255.0).round() as u8, st.b),
        ColorChannel::Blue => (st.r, st.g, (tc * 255.0).round() as u8),
        ColorChannel::Hue => hsv_to_rgb(tc * 359.9, 1.0, 1.0),
        ColorChannel::Saturation => hsl_to_rgb(st.h, tc * 100.0, st.l),
        ColorChannel::Lightness => hsl_to_rgb(st.h, st.s, tc * 100.0),
    }
}

pub(super) fn render_channel_bar(
    id: &'static str,
    channel: ColorChannel,
    st: &ColorPickerDialogState,
    weak: WeakEntity<AppWorkspaceView>,
) -> AnyElement {
    let frac = channel_fraction(st, channel).clamp(0.0, 1.0);
    let snapshot = st.clone();
    let bounds_cell = Rc::new(std::cell::Cell::new(Bounds::<Pixels>::default()));
    let bounds_paint = Rc::clone(&bounds_cell);
    let w_down = weak.clone();
    let w_move = weak.clone();
    let w_up = weak;
    let b_down = Rc::clone(&bounds_cell);
    let b_move = Rc::clone(&bounds_cell);

    div()
        .id(id)
        .flex_1()
        .min_w(px(COLOR_PICKER_CHANNEL_BAR_MIN_WIDTH_PX))
        .h(px(18.0))
        .rounded_xs()
        .overflow_hidden()
        .border_1()
        .border_color(rgb(0x9CA3AF))
        .child(
            canvas(
                move |bounds, _, _| bounds_paint.set(bounds),
                move |bounds, _, window, _| {
                    let steps = 24usize;
                    let w_px = f32::from(bounds.size.width);
                    let seg_w = w_px / (steps as f32);
                    for i in 0..steps {
                        let t = (i as f32 + 0.5) / (steps as f32);
                        let (cr, cg, cb) = channel_sample_rgb(&snapshot, channel, t);
                        let seg_bounds = Bounds::new(
                            point(bounds.origin.x + px(i as f32 * seg_w), bounds.origin.y),
                            size(px(seg_w + 0.75), bounds.size.height),
                        );
                        window.paint_quad(fill(seg_bounds, hsla_from_rgb(cr, cg, cb)));
                    }
                    let tx_rel = (frac * w_px).clamp(3.0, (w_px - 3.0).max(3.0));
                    let tx = bounds.origin.x + px(tx_rel);
                    let outer_thumb = Bounds::new(
                        point(tx - px(3.0), bounds.origin.y),
                        size(px(6.0), bounds.size.height),
                    );
                    let inner_thumb = Bounds::new(
                        point(tx - px(2.0), bounds.origin.y + px(1.0)),
                        size(px(4.0), (bounds.size.height - px(2.0)).max(px(1.0))),
                    );
                    window.paint_quad(fill(outer_thumb, rgb(0x111827)));
                    window.paint_quad(fill(inner_thumb, rgb(0xFFFFFF)));
                },
            )
            .size_full(),
        )
        .on_mouse_down(
            MouseButton::Left,
            move |ev: &MouseDownEvent, window, app| {
                update_channel_from_pointer(
                    &w_down,
                    channel,
                    b_down.get(),
                    ev.position,
                    true,
                    window,
                    app,
                );
            },
        )
        .on_mouse_move(move |ev: &MouseMoveEvent, window, app| {
            update_channel_from_pointer(
                &w_move,
                channel,
                b_move.get(),
                ev.position,
                false,
                window,
                app,
            );
        })
        .on_mouse_up(MouseButton::Left, move |_, _, app| {
            let _ = w_up.update(app, |view, _| {
                view.dialog_host.color_picker.dragging_channel = None;
            });
        })
        .into_any_element()
}

pub(super) fn update_channel_from_pointer(
    weak: &WeakEntity<AppWorkspaceView>,
    channel: ColorChannel,
    bounds: Bounds<Pixels>,
    pos: gpui_kit::Point<Pixels>,
    start_drag: bool,
    window: &mut Window,
    app: &mut App,
) {
    let w = f32::from(bounds.size.width);
    if w <= 1.0 {
        return;
    }
    let t = ((f32::from(pos.x) - f32::from(bounds.origin.x)) / w).clamp(0.0, 1.0);
    let _ = weak.update(app, |view, cx| {
        if start_drag {
            view.dialog_host.color_picker.dragging_channel = Some(channel);
        } else if view.dialog_host.color_picker.dragging_channel != Some(channel) {
            return;
        }
        let cp = &mut view.dialog_host.color_picker;
        match channel {
            ColorChannel::Red => cp.set_from_rgb((t * 255.0).round() as u8, cp.g, cp.b),
            ColorChannel::Green => cp.set_from_rgb(cp.r, (t * 255.0).round() as u8, cp.b),
            ColorChannel::Blue => cp.set_from_rgb(cp.r, cp.g, (t * 255.0).round() as u8),
            ColorChannel::Hue => cp.set_from_hsv(t * 359.9, cp.sv_s, cp.sv_v),
            ColorChannel::Saturation => cp.set_from_hsl(cp.h, t * 100.0, cp.l),
            ColorChannel::Lightness => cp.set_from_hsl(cp.h, cp.s, t * 100.0),
        }
        sync_color_picker_inputs(view, window, cx);
        cx.notify();
    });
}

/// Synchronizes all Color Picker text inputs (`cp.hex`, `cp.r`, `cp.g`, `cp.b`, `cp.h`, `cp.s`, `cp.l`)
/// from `view.dialog_host.color_picker`.
pub(crate) fn sync_color_picker_inputs(
    view: &mut AppWorkspaceView,
    window: &mut Window,
    cx: &mut Context<AppWorkspaceView>,
) {
    sync_color_picker_inputs_except(view, None, window, cx);
}

pub(super) fn sync_color_picker_inputs_except(
    view: &mut AppWorkspaceView,
    skip_key: Option<&str>,
    window: &mut Window,
    cx: &mut Context<AppWorkspaceView>,
) {
    view.dialog_host.color_picker.syncing_inputs = true;
    let cp = view.dialog_host.color_picker.clone();
    let pairs = [
        ("cp.hex", cp.hex_text.as_str()),
        ("cp.r", cp.r_text.as_str()),
        ("cp.g", cp.g_text.as_str()),
        ("cp.b", cp.b_text.as_str()),
        ("cp.h", cp.h_text.as_str()),
        ("cp.s", cp.s_text.as_str()),
        ("cp.l", cp.l_text.as_str()),
    ];
    for (k, val) in pairs {
        if skip_key == Some(k) {
            continue;
        }
        view.dialog_host.set_input_text(k, val, window, cx);
    }
    view.dialog_host.color_picker.syncing_inputs = false;
}

/// Handles a user edit in one of the Color Picker inputs and keeps sibling fields synchronized.
pub(crate) fn apply_color_picker_input_change(
    view: &mut AppWorkspaceView,
    key: &str,
    val: &str,
    window: &mut Window,
    cx: &mut Context<AppWorkspaceView>,
) {
    if view.dialog_host.color_picker.syncing_inputs {
        return;
    }
    let cp = &mut view.dialog_host.color_picker;
    match key {
        "cp.hex" => {
            cp.hex_text = val.to_owned();
            if cp.set_from_hex(val) {
                sync_color_picker_inputs_except(view, Some(key), window, cx);
            }
        }
        "cp.r" | "cp.g" | "cp.b" => {
            if let Some(v) = parse_color_channel_u8(val) {
                let (mut r, mut g, mut b) = (cp.r, cp.g, cp.b);
                match key {
                    "cp.r" => r = v,
                    "cp.g" => g = v,
                    _ => b = v,
                }
                cp.set_from_rgb(r, g, b);
                sync_color_picker_inputs_except(view, Some(key), window, cx);
            }
        }
        "cp.h" | "cp.s" | "cp.l" => {
            let max = if key == "cp.h" { 360.0 } else { 100.0 };
            if let Some(num) = parse_color_channel_f32(val, max) {
                let (mut h, mut s, mut l) = (cp.h, cp.s, cp.l);
                match key {
                    "cp.h" => h = num,
                    "cp.s" => s = num,
                    _ => l = num,
                }
                cp.set_from_hsl(h, s, l);
                sync_color_picker_inputs_except(view, Some(key), window, cx);
            }
        }
        _ => {}
    }
}

pub(super) fn step_color_channel_scroll(
    view: &mut AppWorkspaceView,
    input_key: &'static str,
    delta_steps: i32,
    window: &mut Window,
    cx: &mut Context<AppWorkspaceView>,
) {
    let cp = &mut view.dialog_host.color_picker;
    match input_key {
        "cp.r" => {
            let next = (i32::from(cp.r) + delta_steps).clamp(0, 255) as u8;
            cp.set_from_rgb(next, cp.g, cp.b);
        }
        "cp.g" => {
            let next = (i32::from(cp.g) + delta_steps).clamp(0, 255) as u8;
            cp.set_from_rgb(cp.r, next, cp.b);
        }
        "cp.b" => {
            let next = (i32::from(cp.b) + delta_steps).clamp(0, 255) as u8;
            cp.set_from_rgb(cp.r, cp.g, next);
        }
        "cp.h" => {
            let next = (cp.h + delta_steps as f32).clamp(0.0, 360.0);
            cp.set_from_hsl(next, cp.s, cp.l);
        }
        "cp.s" => {
            let next = (cp.s + delta_steps as f32).clamp(0.0, 100.0);
            cp.set_from_hsl(cp.h, next, cp.l);
        }
        "cp.l" => {
            let next = (cp.l + delta_steps as f32).clamp(0.0, 100.0);
            cp.set_from_hsl(cp.h, cp.s, next);
        }
        _ => return,
    }
    sync_color_picker_inputs(view, window, cx);
    cx.notify();
}

pub(super) fn channel_row(
    spec: ChannelRowSpec,
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cx: &App,
) -> AnyElement {
    let w_scroll = weak.clone();
    let input_key = spec.input_key;
    let input_box = div()
        .id(SharedString::from(format!("cp-scroll-{input_key}")))
        .flex_shrink_0()
        .on_scroll(move |ev: &ScrollEvent, window, app| {
            let dir = super::super::steppers_previews::scroll_direction_from_delta(ev.delta);
            if dir == 0 {
                return;
            }
            app.stop_propagation();
            window.prevent_default();
            let mult = if ev.modifiers.shift { 10 } else { 1 };
            let _ = w_scroll.update(app, |view, cx| {
                step_color_channel_scroll(view, input_key, dir * mult, window, cx);
            });
        })
        .child(input_control(
            &ws.dialog_host,
            input_key,
            COLOR_PICKER_CHANNEL_INPUT_WIDTH_PX,
        ));

    h_flex()
        .flex_row_dir(cx)
        .w_full()
        .min_w_0()
        .gap_2()
        .items_center()
        .child(
            div()
                .w(px(COLOR_PICKER_CHANNEL_LABEL_WIDTH_PX))
                .flex_shrink_0()
                .text_xs()
                .child(spec.label),
        )
        .child(render_channel_bar(
            spec.bar_id,
            spec.channel,
            &ws.dialog_host.color_picker,
            weak,
        ))
        .child(input_box)
        .into_any_element()
}
