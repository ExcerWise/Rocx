use super::{
    AttachmentCardKind, DiagramShapeBox, DrawingBox, DrawingStyleExtras, InlineAttachmentCard,
    InlineSpacerKind, LayoutEffectSink, LayoutHasher, MathLayoutBox, RubyLayoutBox,
    ShapeStrokeDash, TextOutlineJoin, hash_bez_path, hash_blocks, hash_opt_rgb, hash_opt_rgba,
    hash_run, hash_shadings, hash_shape_fill,
};

pub(super) fn hash_image_effects(h: &mut LayoutHasher, effects: &rocx_contracts::ImageEffectsSpec) {
    h.write_u8(effects.color_mode as u8);
    h.write_bytes(&effects.brightness.to_le_bytes());
    h.write_bytes(&effects.contrast.to_le_bytes());
    h.write_bytes(&effects.saturation.to_le_bytes());
    h.write_f32(effects.gamma);
    h.write_bytes(&effects.red_offset.to_le_bytes());
    h.write_bytes(&effects.green_offset.to_le_bytes());
    h.write_bytes(&effects.blue_offset.to_le_bytes());
    h.write_u8(effects.bilevel_threshold);
    match effects.duotone {
        None => h.write_u8(0),
        Some([c0, c1]) => {
            h.write_u8(1);
            h.write_bytes(&c0);
            h.write_bytes(&c1);
        }
    }
    hash_opt_rgba(h, effects.color_change_from);
    hash_opt_rgba(h, effects.color_change_to);
    hash_opt_rgba(h, effects.color_replace);
    h.write_bytes(&effects.hue_shift_deg.to_le_bytes());
    h.write_bytes(&effects.lum_shift.to_le_bytes());
    h.write_bytes(&effects.tint_hue_deg.to_le_bytes());
    h.write_bytes(&effects.tint_amount.to_le_bytes());
    h.write_f32(effects.blur_radius_px);
    h.write_u8(effects.artistic_effect as u8);
    h.write_bytes(&effects.artistic_param.to_le_bytes());
    h.write_bytes(&effects.artistic_param2.to_le_bytes());
}

pub(super) fn hash_diagram_shape_image(
    h: &mut LayoutHasher,
    img: &crate::smartart::DiagramShapeImage,
) {
    h.write_str(&img.embed_rel_id);
    match &img.source_part_id {
        None => h.write_u8(0),
        Some(pid) => {
            h.write_u8(1);
            h.write_str(pid.as_str());
        }
    }
    h.write_f64(img.crop.left);
    h.write_f64(img.crop.top);
    h.write_f64(img.crop.right);
    h.write_f64(img.crop.bottom);
    h.write_f32(img.opacity);
    h.write_f64(img.rotation_deg);
    h.write_u8(u8::from(img.flip_h));
    h.write_u8(u8::from(img.flip_v));
    match &img.image_effects {
        None => h.write_u8(0),
        Some(effects) => {
            h.write_u8(1);
            hash_image_effects(h, effects);
        }
    }
    match img.unrotated_image_rect {
        None => h.write_u8(0),
        Some(r) => {
            h.write_u8(1);
            h.write_rect(r);
        }
    }
}

pub(super) fn hash_drawing_box(h: &mut LayoutHasher, d: &DrawingBox) {
    h.write_u64(d.node_id.0);
    h.write_str(d.part_id.as_str());
    match d.embed_rel_id.as_deref() {
        None => h.write_u8(0),
        Some(rel_id) => {
            h.write_u8(1);
            h.write_str(rel_id);
        }
    }
    h.write_rect(d.rect);
    h.write_f64(d.rotation_deg);
    h.write_u8(u8::from(d.flip_h));
    h.write_u8(u8::from(d.flip_v));
    h.write_f32(d.opacity);
    h.write_f64(d.crop.left);
    h.write_f64(d.crop.top);
    h.write_f64(d.crop.right);
    h.write_f64(d.crop.bottom);
    match &d.vector_path {
        None => h.write_u8(0),
        Some(vp) => {
            h.write_u8(1);
            hash_bez_path(h, vp);
        }
    }
    hash_opt_rgb(h, d.fill_color);
    hash_opt_rgb(h, d.stroke_color);
    h.write_f64(d.stroke_width_pt);
    hash_blocks(h, &d.textbox_blocks);
    // Hash `image_effects` ONLY when `Some(_)` so existing golden hashes stay bit-identical.
    if let Some(effects) = &d.image_effects {
        h.write_u8(0xE1);
        hash_image_effects(h, effects);
    }
    // Hash `stroke_dash`, `linked_txbx_*`, and `has_overflow` ONLY when non-default so existing
    // golden hashes remain bit-identical.
    if d.stroke_dash != ShapeStrokeDash::Solid {
        h.write_u8(0xE2);
        h.write_u8(d.stroke_dash as u8);
    }
    if d.linked_txbx_id.is_some() || d.linked_txbx_seq.is_some() || d.has_overflow {
        h.write_u8(0xE3);
        let hash_opt = |hasher: &mut LayoutHasher, v: Option<u32>| match v {
            None => hasher.write_u8(0),
            Some(n) => {
                hasher.write_u8(1);
                hasher.write_bytes(&n.to_le_bytes());
            }
        };
        hash_opt(h, d.linked_txbx_id);
        hash_opt(h, d.linked_txbx_seq);
        h.write_u8(u8::from(d.has_overflow));
    }
    // Hash `diagram_shapes` ONLY when non-empty so existing golden hashes stay bit-identical.
    if !d.diagram_shapes.is_empty() {
        h.write_u8(0xE4);
        h.write_u64(d.diagram_shapes.len() as u64);
        for shape in d.diagram_shapes.iter() {
            hash_diagram_shape_box(h, shape);
        }
    }
    // Hash `attachment_card` ONLY when `Some` so non-media golden hashes stay bit-identical.
    if let Some(card) = &d.attachment_card {
        h.write_u8(0xE5);
        hash_attachment_card(h, card);
    }
    if let Some(fill) = &d.shape_fill {
        h.write_u8(0xE6);
        hash_shape_fill(h, fill);
    }
    if let Some(warp) = &d.text_warp {
        h.write_u8(0xEE);
        warp.update_hash(&mut LayoutEffectSink(h));
    }
    if let Some(extras) = &d.style_extras {
        h.write_u8(0xEF);
        hash_drawing_style_extras(h, extras);
    }
}

pub(super) fn hash_diagram_shape_box(h: &mut LayoutHasher, shape: &DiagramShapeBox) {
    h.write_rect(shape.rect);
    match &shape.vector_path {
        None => h.write_u8(0),
        Some(vp) => {
            h.write_u8(1);
            hash_bez_path(h, vp);
        }
    }
    hash_opt_rgb(h, shape.fill_color);
    hash_opt_rgb(h, shape.stroke_color);
    h.write_f64(shape.stroke_width_pt);
    h.write_u64(shape.runs.len() as u64);
    for run in &shape.runs {
        hash_run(h, run);
    }
    if let Some(fill) = &shape.shape_fill {
        h.write_u8(0xE6);
        hash_shape_fill(h, fill);
    }
    if shape.stroke_dash != ShapeStrokeDash::Solid {
        h.write_u8(0xEA);
        h.write_u8(shape.stroke_dash as u8);
    }
    if let Some(img) = &shape.image {
        h.write_u8(0xEB);
        hash_diagram_shape_image(h, img);
    }
    if let Some(warp) = &shape.text_warp {
        h.write_u8(0xED);
        warp.update_hash(&mut LayoutEffectSink(h));
    }
    if let Some(extras) = &shape.style_extras {
        h.write_u8(0xEF);
        hash_drawing_style_extras(h, extras);
    }
}

pub(super) fn hash_drawing_style_extras(h: &mut LayoutHasher, extras: &DrawingStyleExtras) {
    h.write_f32(extras.fill_alpha);
    h.write_f32(extras.stroke_alpha);
    match &extras.stroke_fill {
        None => h.write_u8(0),
        Some(f) => {
            h.write_u8(1);
            hash_shape_fill(h, f);
        }
    }
    h.write_u8(extras.stroke_cap as u8);
    match extras.stroke_join {
        TextOutlineJoin::Round => h.write_u8(0),
        TextOutlineJoin::Bevel => h.write_u8(1),
        TextOutlineJoin::Miter { limit } => {
            h.write_u8(2);
            h.write_f32(limit);
        }
    }
    h.write_u8(extras.stroke_compound as u8);
    match extras.stroke_prst_dash {
        None => h.write_u8(0),
        Some(d) => {
            h.write_u8(1);
            h.write_u8(d as u8);
        }
    }
    match &extras.stroke_custom_dash {
        None => h.write_u8(0),
        Some((segs, phase)) => {
            h.write_u8(1);
            h.write_f32(*phase);
            h.write_u64(segs.len() as u64);
            for &s in segs {
                h.write_f32(s);
            }
        }
    }
    h.write_u64(extras.subpaths.len() as u64);
    for sub in &extras.subpaths {
        h.write_u8(sub.fill_mode as u8);
        h.write_u8(u8::from(sub.stroke));
        hash_bez_path(h, &sub.path);
    }
    h.write_u64(extras.arrowheads.len() as u64);
    for ah in &extras.arrowheads {
        hash_diagram_shape_box(h, ah);
    }
    match &extras.effects {
        None => h.write_u8(0),
        Some(fx) => {
            h.write_u8(1);
            fx.update_hash(&mut LayoutEffectSink(h));
        }
    }
    if !extras.composite_textbox_blocks.is_empty() {
        h.write_u8(1);
        hash_blocks(h, &extras.composite_textbox_blocks);
    } else {
        h.write_u8(0);
    }
    if let Some(r) = extras.composite_textbox_rect {
        h.write_u8(1);
        h.write_rect(r);
    } else {
        h.write_u8(0);
    }
    if let Some(coeffs) = extras.composite_textbox_transform {
        h.write_u8(1);
        for c in coeffs {
            h.write_f64(c);
        }
    } else {
        h.write_u8(0);
    }
    if !extras.ink_strokes.is_empty() {
        h.write_u8(0xF0);
        h.write_u64(extras.ink_strokes.len() as u64);
        for stroke in extras.ink_strokes.iter() {
            h.write_f64(stroke.width_pt);
            h.write_u8(stroke.color.r);
            h.write_u8(stroke.color.g);
            h.write_u8(stroke.color.b);
            h.write_f32(stroke.alpha);
            h.write_u64(stroke.points_pt.len() as u64);
            for &(x, y) in &stroke.points_pt {
                h.write_f64(x);
                h.write_f64(y);
            }
        }
    }
}

pub(super) fn hash_attachment_card(h: &mut LayoutHasher, card: &InlineAttachmentCard) {
    h.write_u64(card.node_id.0);
    h.write_str(card.part_id.as_str());
    let kind_tag = match card.kind {
        AttachmentCardKind::OleObject => 0,
        AttachmentCardKind::Audio => 1,
        AttachmentCardKind::Video => 2,
        AttachmentCardKind::OnlineMedia => 3,
    };
    h.write_u8(kind_tag);
    h.write_str(&card.label);
    h.write_str(&card.kind_badge);
    h.write_str(&card.size_label);
    match &card.rel_id {
        None => h.write_u8(0),
        Some(rid) => {
            h.write_u8(1);
            h.write_str(rid);
        }
    }
    h.write_rect(card.rect);
    h.write_u64(card.runs.len() as u64);
    for run in card.runs.iter() {
        hash_run(h, run);
    }
}

pub(super) fn hash_spacer_kind(h: &mut LayoutHasher, kind: &InlineSpacerKind) {
    match kind {
        InlineSpacerKind::Tab => h.write_u8(0),
        InlineSpacerKind::InlineDrawing(opt) => {
            h.write_u8(1);
            match opt {
                None => h.write_u8(0),
                Some(db) => {
                    h.write_u8(1);
                    hash_drawing_box(h, db);
                }
            }
        }
        InlineSpacerKind::NoteReference {
            note_id,
            is_footnote,
        } => {
            h.write_u8(2);
            h.write_bytes(&note_id.to_le_bytes());
            h.write_u8(u8::from(*is_footnote));
        }
        InlineSpacerKind::Equation(opt) => {
            h.write_u8(3);
            match opt {
                None => h.write_u8(0),
                Some(mb) => {
                    h.write_u8(1);
                    hash_math_box(h, mb);
                }
            }
        }
        InlineSpacerKind::Hidden => h.write_u8(4),
        InlineSpacerKind::LineBreak => h.write_u8(5),
        InlineSpacerKind::PageBreak => h.write_u8(6),
        InlineSpacerKind::ColumnBreak => h.write_u8(7),
        InlineSpacerKind::AttachmentCard(card) => {
            h.write_u8(8);
            hash_attachment_card(h, card);
        }
        InlineSpacerKind::Ruby(opt) => {
            h.write_u8(9);
            match opt {
                None => h.write_u8(0),
                Some(rb) => {
                    h.write_u8(1);
                    hash_ruby_box(h, rb);
                }
            }
        }
    }
}

pub(super) fn hash_ruby_box(h: &mut LayoutHasher, rb: &RubyLayoutBox) {
    h.write_rect(rb.rect);
    h.write_f64(rb.inline_width_pt);
    h.write_f64(rb.ascent_pt);
    h.write_f64(rb.descent_pt);
    h.write_u8(rb.align as u8);
    h.write_f64(rb.raise_pt);
    h.write_u8(rb.vertical_mode as u8);
    h.write_str(&rb.base_text);
    h.write_str(&rb.rt_text);
    h.write_u64(rb.base_runs.len() as u64);
    for r in rb.base_runs.iter() {
        hash_run(h, r);
    }
    h.write_u64(rb.rt_runs.len() as u64);
    for r in rb.rt_runs.iter() {
        hash_run(h, r);
    }
}

pub(super) fn hash_math_box(h: &mut LayoutHasher, m: &MathLayoutBox) {
    h.write_rect(m.rect);
    h.write_f64(m.baseline_y_pt);
    h.write_f64(m.ascent_pt);
    h.write_f64(m.descent_pt);
    h.write_u64(m.runs.len() as u64);
    for run in m.runs.iter() {
        hash_run(h, run);
    }
    h.write_u64(m.rules.len() as u64);
    for rule in m.rules.iter() {
        h.write_rect(*rule);
    }
    h.write_u64(m.paths.len() as u64);
    for path in m.paths.iter() {
        hash_bez_path(h, path);
    }
    h.write_rgb(m.default_color);
    hash_shadings(h, &m.shadings);
}
