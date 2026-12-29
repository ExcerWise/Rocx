use super::{
    AnchorPlacement, Arc, BlockBox, BorderBox, DrawingBox, DrawingStyleExtras, EmphasisMark,
    GradientStop, HeaderFooterBox, InlineSpacerKind, LayoutEffectSink, LayoutHasher,
    LayoutQueryIndexData, LineBox, PageBackground, PageCommentAnchor, PageLayout, ParagraphBox,
    PositionedCommentHighlight, PositionedProofSpan, PositionedRun, ProofSpan, RgbColor,
    RubyLayoutBox, SdtControlBox, SectionColumnBox, ShadingBox, ShapeFill, TableBox, TextDirection,
    VerticalLayoutMode, VerticalRunOrientation, VmlBackgroundFill, WatermarkBox, hash_drawing_box,
    hash_spacer_kind,
};

pub(super) fn index_layout_blocks(
    blocks: &[BlockBox],
    page_index: usize,
    data: &mut LayoutQueryIndexData,
    depth: usize,
) {
    if depth >= 8 {
        return;
    }
    for blk in blocks {
        match blk {
            BlockBox::Paragraph(p) => {
                let pages = data.para_pages.entry(p.paragraph_id).or_default();
                if pages.last() != Some(&page_index) {
                    pages.push(page_index);
                }
                for line in p.lines.iter() {
                    for sp in line.spacers.iter() {
                        if let InlineSpacerKind::InlineDrawing(Some(d)) = &sp.kind {
                            index_drawing_box(d, page_index, data, depth + 1);
                        }
                    }
                }
            }
            BlockBox::Table(t) => {
                data.has_tables = true;
                for row in t.rows.iter() {
                    for cell in row.cells.iter() {
                        index_layout_blocks(&cell.blocks, page_index, data, depth + 1);
                    }
                }
            }
            BlockBox::SubDocument(_) => {}
        }
    }
}

pub(super) fn build_layout_query_index(pages: &[Arc<PageLayout>]) -> LayoutQueryIndexData {
    let mut data = LayoutQueryIndexData::default();
    for (page_index, page) in pages.iter().enumerate() {
        for col in page.columns.iter() {
            index_layout_blocks(&col.blocks, page_index, &mut data, 0);
        }
        index_layout_blocks(&page.footnotes, page_index, &mut data, 0);
        index_layout_blocks(&page.endnotes, page_index, &mut data, 0);
        for hf in page.headers.iter().chain(page.footers.iter()) {
            index_layout_blocks(&hf.blocks, page_index, &mut data, 0);
        }
        for anc in page.floating_anchors.iter() {
            if let Some(d) = anc.drawing.as_deref() {
                index_drawing_box(d, page_index, &mut data, 0);
            }
        }
    }
    data
}

pub(super) fn index_drawing_box(
    d: &DrawingBox,
    page_index: usize,
    data: &mut LayoutQueryIndexData,
    depth: usize,
) {
    index_layout_blocks(&d.textbox_blocks, page_index, data, depth);
    for shape in d.diagram_shapes.iter() {
        if let Some(extras) = shape.style_extras.as_deref()
            && !extras.composite_textbox_blocks.is_empty()
        {
            index_layout_blocks(&extras.composite_textbox_blocks, page_index, data, depth);
        }
    }
}

/// Translates geometric coordinates inside [`DrawingStyleExtras`] by `(dx, dy)` in page points.
pub fn shift_drawing_style_extras(extras: &mut DrawingStyleExtras, dx: f64, dy: f64) {
    if dx == 0.0 && dy == 0.0 {
        return;
    }
    let tr = kurbo::Affine::translate((dx, dy));
    for sub in &mut extras.subpaths {
        sub.path.apply_affine(tr);
    }
    if !extras.arrowheads.is_empty() {
        crate::smartart::shift_diagram_shapes(&mut extras.arrowheads, dx, dy);
    }
    if let Some(coeffs) = extras.composite_textbox_transform.as_mut() {
        *coeffs = (tr * kurbo::Affine::new(*coeffs)).as_coeffs();
    } else if !extras.composite_textbox_blocks.is_empty() {
        let mut blks: Vec<BlockBox> = extras.composite_textbox_blocks.iter().cloned().collect();
        crate::section::shift_blocks_xy(&mut blks, dx, dy);
        extras.composite_textbox_blocks = Arc::from(blks);
    }
}

/// Shifts all coordinates inside [`RubyLayoutBox`] by `(dx, dy)` in page points.
pub(crate) fn shift_ruby_layout_box(ruby: &mut RubyLayoutBox, dx: f64, dy: f64) {
    if dx == 0.0 && dy == 0.0 {
        return;
    }
    ruby.rect = kurbo::Rect::new(
        ruby.rect.x0 + dx,
        ruby.rect.y0 + dy,
        ruby.rect.x1 + dx,
        ruby.rect.y1 + dy,
    );
    for r in Arc::make_mut(&mut ruby.base_runs)
        .iter_mut()
        .chain(Arc::make_mut(&mut ruby.rt_runs).iter_mut())
    {
        r.x_pt += dx;
        r.baseline_y_pt += dy;
        for g in Arc::make_mut(&mut r.glyphs) {
            g.x_pt += dx as f32;
            g.y_pt += dy as f32;
        }
    }
}

pub(super) fn hash_column(h: &mut LayoutHasher, col: &SectionColumnBox) {
    h.write_u64(col.column_index as u64);
    h.write_rect(col.rect);
    hash_blocks(h, &col.blocks);
}

pub(super) fn hash_blocks(h: &mut LayoutHasher, blocks: &[BlockBox]) {
    h.write_u64(blocks.len() as u64);
    for block in blocks {
        match block {
            BlockBox::Paragraph(p) => {
                h.write_u8(0);
                hash_paragraph(h, p);
            }
            BlockBox::Table(t) => {
                h.write_u8(1);
                hash_table(h, t);
            }
            BlockBox::SubDocument(s) => {
                h.write_u8(2);
                h.write_str(s.part_id.as_str());
                h.write_u64(s.node_id.0);
                h.write_str(&s.rel_id);
                h.write_str(&s.target_path);
                h.write_rect(s.rect);
                h.write_u8(u8::from(s.locked));
            }
        }
    }
}

pub(super) fn hash_paragraph(h: &mut LayoutHasher, p: &ParagraphBox) {
    h.write_str(p.part_id.as_str());
    h.write_u64(p.paragraph_id.0);
    h.write_str(p.style_id.as_deref().unwrap_or(""));
    h.write_rect(p.rect);
    h.write_rect(p.content_rect);
    h.write_u32(p.utf16_len);
    h.write_u8(u8::from(p.is_rtl));
    h.write_f64(p.empty_line_height_pt);
    h.write_f64(p.empty_baseline_y_pt);
    h.write_f64(p.empty_caret_x_pt);
    h.write_f64(p.space_before_collapsed_pt);
    h.write_f64(p.space_after_collapsed_pt);
    h.write_u8(u8::from(p.contextual_spacing_applied));
    h.write_u8(u8::from(p.keep_next));
    h.write_u8(u8::from(p.keep_lines));
    h.write_u8(u8::from(p.page_break_before));
    h.write_u8(u8::from(p.redacted));
    if p.vertical_mode != VerticalLayoutMode::Horizontal {
        h.write_u8(p.vertical_mode as u8);
    }
    h.write_u64(p.lines.len() as u64);
    for line in p.lines.iter() {
        hash_line(h, line);
    }
    hash_borders(h, &p.borders);
    hash_shadings(h, &p.shadings);
    h.write_u64(p.proof_spans.len() as u64);
    for sp in p.proof_spans.iter() {
        hash_proof_span(h, sp);
    }
    h.write_u64(p.proof_squiggles.len() as u64);
    for sq in p.proof_squiggles.iter() {
        hash_positioned_proof_span(h, sq);
    }
    hash_sdt_controls(h, &p.sdt_controls);
}

pub(super) fn hash_line(h: &mut LayoutHasher, line: &LineBox) {
    h.write_u64(line.line_index as u64);
    h.write_rect(line.rect);
    h.write_f64(line.baseline_y_pt);
    h.write_f64(line.ascent_pt);
    h.write_f64(line.descent_pt);
    h.write_u8(u8::from(line.is_rtl));
    h.write_u8(u8::from(line.is_last_line_of_paragraph));
    h.write_u8(u8::from(line.ended_by_manual_break));
    h.write_u8(u8::from(line.ended_by_page_break));
    h.write_u32(line.utf16_start);
    h.write_u32(line.utf16_end);
    h.write_u64(line.runs.len() as u64);
    for run in line.runs.iter() {
        hash_run(h, run);
    }
    h.write_u64(line.spacers.len() as u64);
    for sp in line.spacers.iter() {
        h.write_str(sp.part_id.as_str());
        h.write_u64(sp.paragraph_id.0);
        h.write_u64(sp.node_id.0);
        h.write_u32(sp.utf16_start);
        h.write_u32(sp.utf16_len);
        h.write_u8(u8::from(sp.is_rtl));
        h.write_f64(sp.x_pt);
        h.write_f64(sp.y_pt);
        h.write_f64(sp.width_pt);
        h.write_f64(sp.height_pt);
        hash_spacer_kind(h, &sp.kind);
    }
    h.write_u64(line.tab_leaders.len() as u64);
    for tl in line.tab_leaders.iter() {
        h.write_rect(tl.rect);
        h.write_f64(tl.baseline_y_pt);
        h.write_u8(tl.leader as u8);
        h.write_u32(tl.leader_char as u32);
        h.write_f64(tl.offset_pt);
        h.write_f64(tl.advance_pt);
        h.write_u64(tl.glyph_count as u64);
        h.write_u64(tl.font_key.0);
        h.write_f32(tl.font_size_pt);
        h.write_u8(u8::from(tl.synthesis.faux_bold));
        h.write_u8(u8::from(tl.synthesis.faux_italic));
        h.write_u32(tl.glyph_id);
        h.write_rgb(tl.color);
    }
    hash_shadings(h, &line.shadings);
    hash_borders(h, &line.inline_borders);
    h.write_u64(line.formatting_marks.len() as u64);
    for mark in line.formatting_marks.iter() {
        h.write_u8(mark.kind as u8);
        h.write_f64(mark.x_pt);
        h.write_f64(mark.baseline_y_pt);
        h.write_f64(mark.font_size_pt);
        h.write_f64(mark.advance_pt);
    }
    h.write_u64(line.proof_squiggles.len() as u64);
    for sq in line.proof_squiggles.iter() {
        hash_positioned_proof_span(h, sq);
    }
    h.write_u8(u8::from(line.has_change_bar));
    match line.change_bar_author_color {
        Some(c) => {
            h.write_u8(1);
            h.write_u8(c.0);
        }
        None => h.write_u8(0),
    }
    if line.ended_with_hyphen {
        h.write_u8(1);
    }
    match line.list_bullet_image.as_deref() {
        None => h.write_u8(0),
        Some(img) => {
            h.write_u8(1);
            h.write_str(img.numbering_part_id.as_str());
            h.write_str(&img.rel_id);
            h.write_rect(img.rect);
        }
    }
    if line.vertical_mode != VerticalLayoutMode::Horizontal {
        h.write_u8(line.vertical_mode as u8);
    }
}

pub(super) fn hash_comment_highlights(
    h: &mut LayoutHasher,
    highlights: &[PositionedCommentHighlight],
) {
    h.write_u64(highlights.len() as u64);
    for ch in highlights {
        h.write_str(&ch.comment_id);
        h.write_f64(ch.x_pt);
        h.write_f64(ch.y_pt);
        h.write_f64(ch.width_pt);
        h.write_f64(ch.height_pt);
        h.write_u8(ch.author_color.0);
    }
}

pub(super) fn hash_comment_anchors(h: &mut LayoutHasher, anchors: &[PageCommentAnchor]) {
    h.write_u64(anchors.len() as u64);
    for ca in anchors {
        h.write_str(&ca.comment_id);
        h.write_str(ca.part_id.as_str());
        h.write_u64(ca.paragraph_id.0);
        h.write_f64(ca.anchor_y_pt);
    }
}

pub(super) fn hash_run(h: &mut LayoutHasher, run: &PositionedRun) {
    h.write_u64(run.paragraph_id.0);
    h.write_u32(run.utf16_start);
    h.write_u32(run.utf16_len);
    h.write_u8(u8::from(run.is_rtl));
    h.write_f64(run.x_pt);
    h.write_f64(run.baseline_y_pt);
    h.write_f64(run.width_pt);
    h.write_u64(run.font_key.0);
    h.write_f32(run.font_size_pt);
    h.write_u8(u8::from(run.synthesis.faux_bold));
    h.write_u8(u8::from(run.synthesis.faux_italic));
    h.write_rgb(run.color);
    h.write_u8(run.underline as u8);
    hash_opt_rgb(h, run.underline_color);
    h.write_u8(u8::from(run.strike));
    h.write_u8(u8::from(run.double_strike));
    h.write_f32(run.baseline_shift_pt);
    h.write_u8(run.vertical_align as u8);
    h.write_u8(run.kind as u8);
    match run.revision_decoration {
        Some(dec) => {
            h.write_u8(1);
            h.write_u8(dec.kind as u8);
            h.write_u8(dec.author_color.0);
        }
        None => h.write_u8(0),
    }
    hash_opt_str(h, run.hyperlink_target.as_deref().map(String::as_str));
    let var_coords = run.variation_coords();
    if var_coords.is_empty() {
        h.write_u8(0);
    } else {
        h.write_u8(1);
        h.write_u64(var_coords.len() as u64);
        for coord in var_coords {
            h.write_bytes(&coord.tag);
            h.write_f32(coord.value);
        }
    }
    h.write_u64(run.glyphs.len() as u64);
    for g in run.glyphs.iter() {
        h.write_u32(g.glyph_id);
        h.write_u32(g.cluster_utf16);
        h.write_f32(g.x_pt);
        h.write_f32(g.y_pt);
        h.write_f32(g.advance_pt);
        h.write_u16(g.utf16_len);
    }
    if run.vertical_orientation != VerticalRunOrientation::Horizontal {
        h.write_u8(run.vertical_orientation as u8);
    }
    if run.emphasis_mark != EmphasisMark::None {
        h.write_u8(run.emphasis_mark as u8);
    }
    if !run.legacy_effects.is_empty() {
        h.write_u8(0xEB);
        h.write_u8(run.legacy_effects.0);
    }
    if let Some(fx) = run.text_effects() {
        h.write_u8(0xEC);
        fx.update_hash(&mut LayoutEffectSink(h));
    }
}

pub(super) fn hash_table(h: &mut LayoutHasher, t: &TableBox) {
    h.write_str(t.part_id.as_str());
    h.write_u64(t.node_id.0);
    h.write_rect(t.rect);
    h.write_u64(t.rows.len() as u64);
    for row in t.rows.iter() {
        h.write_u64(row.node_id.0);
        h.write_rect(row.rect);
        h.write_u8(u8::from(row.is_repeated_header));
        h.write_u64(row.cells.len() as u64);
        for cell in row.cells.iter() {
            h.write_u64(cell.node_id.0);
            h.write_u64(cell.col_index as u64);
            h.write_u64(cell.grid_span as u64);
            h.write_u64(cell.row_span as u64);
            h.write_rect(cell.rect);
            hash_blocks(h, &cell.blocks);
            if cell.text_direction != TextDirection::LrTb {
                h.write_u8(cell.text_direction as u8);
            }
            if let Some(rev) = cell.revision_decoration {
                h.write_u8(0xED);
                h.write_u8(rev.kind as u8);
                h.write_u8(rev.author_color.0);
            }
        }
    }
    hash_borders(h, &t.borders);
    hash_shadings(h, &t.shadings);
    hash_opt_str(h, t.caption.as_deref());
    hash_opt_str(h, t.description.as_deref());
}

pub(super) fn hash_borders(h: &mut LayoutHasher, borders: &[BorderBox]) {
    h.write_u64(borders.len() as u64);
    for b in borders {
        h.write_u8(b.edge as u8);
        h.write_rect(b.rect);
        h.write_str(&b.style_val);
        h.write_f64(b.width_pt);
        h.write_rgb(b.color);
        h.write_u8(u8::from(b.shadow));
    }
}

pub(super) fn hash_shadings(h: &mut LayoutHasher, shadings: &[ShadingBox]) {
    h.write_u64(shadings.len() as u64);
    for s in shadings {
        h.write_u8(s.kind as u8);
        h.write_rect(s.rect);
        h.write_rgb(s.color);
        if let Some(pat) = s.pattern {
            h.write_u8(0xE8);
            h.write_u8(pat.pattern as u8);
            h.write_rgb(pat.fg_color);
        }
    }
}

pub(super) fn hash_gradient_stops(h: &mut LayoutHasher, stops: &[GradientStop]) {
    h.write_u64(stops.len() as u64);
    for st in stops {
        h.write_f64(st.pos);
        h.write_rgb(st.color);
        h.write_f32(st.alpha);
    }
}

pub(super) fn hash_shape_fill(h: &mut LayoutHasher, fill: &ShapeFill) {
    match fill {
        ShapeFill::LinearGradient { angle_deg, stops } => {
            h.write_u8(1);
            h.write_f64(*angle_deg);
            hash_gradient_stops(h, stops);
        }
        ShapeFill::RadialGradient {
            center_x,
            center_y,
            stops,
        } => {
            h.write_u8(2);
            h.write_f64(*center_x);
            h.write_f64(*center_y);
            hash_gradient_stops(h, stops);
        }
        ShapeFill::Pattern {
            preset,
            fg_color,
            fg_alpha,
            bg_color,
            bg_alpha,
        } => {
            h.write_u8(3);
            h.write_str(preset);
            h.write_rgb(*fg_color);
            h.write_f32(*fg_alpha);
            h.write_rgb(*bg_color);
            h.write_f32(*bg_alpha);
        }
        ShapeFill::Blip {
            part_id,
            rel_id,
            stretch_fill_rect,
            crop,
            opacity,
            tile,
        } => {
            h.write_u8(4);
            h.write_str(part_id.as_str());
            h.write_str(rel_id);
            match stretch_fill_rect {
                None => h.write_u8(0),
                Some(fr) => {
                    h.write_u8(1);
                    for v in fr {
                        h.write_f64(*v);
                    }
                }
            }
            h.write_f64(crop.left);
            h.write_f64(crop.top);
            h.write_f64(crop.right);
            h.write_f64(crop.bottom);
            h.write_f32(*opacity);
            h.write_u8(u8::from(*tile));
        }
        ShapeFill::VmlPatternImage {
            part_id,
            rel_id,
            fg_color,
            fg_alpha,
            bg_color,
            bg_alpha,
        } => {
            h.write_u8(5);
            h.write_str(part_id.as_str());
            h.write_str(rel_id);
            h.write_rgb(*fg_color);
            h.write_f32(*fg_alpha);
            h.write_rgb(*bg_color);
            h.write_f32(*bg_alpha);
        }
    }
}

pub(super) fn hash_page_background(h: &mut LayoutHasher, bg: &PageBackground) {
    h.write_rgb(bg.base_color);
    match &bg.fill {
        None => h.write_u8(0),
        Some(VmlBackgroundFill::PatternImage {
            part_id,
            rel_id,
            fg_color,
            bg_color,
        }) => {
            h.write_u8(1);
            h.write_str(part_id.as_str());
            h.write_str(rel_id);
            h.write_rgb(*fg_color);
            h.write_rgb(*bg_color);
        }
        Some(VmlBackgroundFill::FrameImage { part_id, rel_id }) => {
            h.write_u8(2);
            h.write_str(part_id.as_str());
            h.write_str(rel_id);
        }
        Some(VmlBackgroundFill::TileImage { part_id, rel_id }) => {
            h.write_u8(3);
            h.write_str(part_id.as_str());
            h.write_str(rel_id);
        }
        Some(VmlBackgroundFill::LinearGradient {
            angle_deg,
            focus,
            stops,
        }) => {
            h.write_u8(4);
            h.write_f64(*angle_deg);
            h.write_f64(*focus);
            hash_gradient_stops(h, stops);
        }
        Some(VmlBackgroundFill::RadialGradient {
            center_x,
            center_y,
            stops,
        }) => {
            h.write_u8(5);
            h.write_f64(*center_x);
            h.write_f64(*center_y);
            hash_gradient_stops(h, stops);
        }
    }
}

pub(super) fn hash_header_footers(h: &mut LayoutHasher, items: &[HeaderFooterBox]) {
    h.write_u64(items.len() as u64);
    for hf in items {
        h.write_u8(hf.role as u8);
        h.write_str(hf.part_id.as_str());
        h.write_rect(hf.rect);
        hash_blocks(h, &hf.blocks);
    }
}

pub(super) fn hash_watermarks(h: &mut LayoutHasher, items: &[WatermarkBox]) {
    h.write_u64(items.len() as u64);
    for wm in items {
        h.write_str(&wm.text);
        h.write_str(&wm.font_family);
        h.write_f32(wm.font_size_pt);
        h.write_rgb(wm.color);
        h.write_f32(wm.opacity);
        h.write_f64(wm.rotation_deg);
        h.write_rect(wm.rect);
    }
}

pub(super) fn hash_anchors(h: &mut LayoutHasher, anchors: &[AnchorPlacement]) {
    h.write_u64(anchors.len() as u64);
    for a in anchors {
        h.write_u64(a.node_id.0);
        h.write_rect(a.rect);
        h.write_u8(u8::from(a.behind_doc));
        h.write_u8(u8::from(a.allow_overlap));
        h.write_u64(a.wrap_polygon_pt.len() as u64);
        for pt in a.wrap_polygon_pt.iter() {
            h.write_f64(pt.x);
            h.write_f64(pt.y);
        }
        match a.drawing.as_deref() {
            None => h.write_u8(0),
            Some(drawing) => {
                h.write_u8(1);
                hash_drawing_box(h, drawing);
            }
        }
    }
}

pub(super) fn hash_opt_rgb(h: &mut LayoutHasher, color: Option<RgbColor>) {
    match color {
        None => h.write_u8(0),
        Some(c) => {
            h.write_u8(1);
            h.write_rgb(c);
        }
    }
}

pub(super) fn hash_opt_str(h: &mut LayoutHasher, s: Option<&str>) {
    match s {
        None => h.write_u8(0),
        Some(text) => {
            h.write_u8(1);
            h.write_str(text);
        }
    }
}

pub(super) fn hash_proof_span(h: &mut LayoutHasher, sp: &ProofSpan) {
    h.write_u64(sp.paragraph_id.0);
    h.write_u32(sp.utf16_start);
    h.write_u32(sp.utf16_end);
    h.write_u8(sp.category as u8);
    h.write_u8(sp.severity as u8);
    h.write_str(&sp.code);
    h.write_str(&sp.message);
    h.write_u64(sp.suggestions.len() as u64);
    for sug in &sp.suggestions {
        h.write_str(sug);
    }
}

pub(super) fn hash_positioned_proof_span(h: &mut LayoutHasher, sq: &PositionedProofSpan) {
    h.write_u64(sq.line_index as u64);
    h.write_f64(sq.x_pt);
    h.write_f64(sq.width_pt);
    h.write_f64(sq.baseline_y_pt);
    hash_proof_span(h, &sq.span);
}

pub(super) fn hash_sdt_controls(h: &mut LayoutHasher, controls: &[SdtControlBox]) {
    h.write_u64(controls.len() as u64);
    for ctl in controls {
        h.write_u64(ctl.node_id.0);
        h.write_str(&ctl.control_kind);
        hash_opt_str(h, ctl.alias.as_deref());
        hash_opt_str(h, ctl.tag.as_deref());
        h.write_str(&ctl.display_value);
        match ctl.checked {
            None => h.write_u8(0),
            Some(false) => h.write_u8(1),
            Some(true) => h.write_u8(2),
        }
        match ctl.utf16_range {
            None => h.write_u8(0),
            Some((start, end)) => {
                h.write_u8(1);
                h.write_u32(start);
                h.write_u32(end);
            }
        }
        h.write_f64(ctl.rect.x0);
        h.write_f64(ctl.rect.y0);
        h.write_f64(ctl.rect.x1);
        h.write_f64(ctl.rect.y1);
        h.write_u8(match ctl.lock {
            rocx_store::ContentControlLock::Unlocked => 0,
            rocx_store::ContentControlLock::ContentLocked => 1,
            rocx_store::ContentControlLock::SdtLocked => 2,
            rocx_store::ContentControlLock::SdtContentLocked => 3,
        });
        h.write_u8(u8::from(ctl.is_placeholder));
        h.write_u64(ctl.items.len() as u64);
        for (disp, val) in ctl.items.iter() {
            h.write_str(disp);
            h.write_str(val);
        }
        hash_opt_str(h, ctl.date_format.as_deref());
        match ctl.tab_index {
            None => h.write_u8(0),
            Some(t) => {
                h.write_u8(1);
                h.write_u32(t);
            }
        }
        hash_opt_str(h, ctl.validation_error.as_deref());
    }
}

pub(super) fn hash_bez_path(h: &mut LayoutHasher, path: &kurbo::BezPath) {
    let els = path.elements();
    h.write_u64(els.len() as u64);
    for el in els {
        match *el {
            kurbo::PathEl::MoveTo(p) => {
                h.write_u8(0);
                h.write_f64(p.x);
                h.write_f64(p.y);
            }
            kurbo::PathEl::LineTo(p) => {
                h.write_u8(1);
                h.write_f64(p.x);
                h.write_f64(p.y);
            }
            kurbo::PathEl::QuadTo(p1, p2) => {
                h.write_u8(2);
                h.write_f64(p1.x);
                h.write_f64(p1.y);
                h.write_f64(p2.x);
                h.write_f64(p2.y);
            }
            kurbo::PathEl::CurveTo(p1, p2, p3) => {
                h.write_u8(3);
                h.write_f64(p1.x);
                h.write_f64(p1.y);
                h.write_f64(p2.x);
                h.write_f64(p2.y);
                h.write_f64(p3.x);
                h.write_f64(p3.y);
            }
            kurbo::PathEl::ClosePath => h.write_u8(4),
        }
    }
}

pub(super) fn hash_opt_rgba(h: &mut LayoutHasher, c: Option<[u8; 4]>) {
    match c {
        None => h.write_u8(0),
        Some(rgba) => {
            h.write_u8(1);
            h.write_bytes(&rgba);
        }
    }
}
