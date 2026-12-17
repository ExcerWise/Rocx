use super::{
    ACTIVE_COMMENT_HIGHLIGHT_ALPHA, AUTHOR_MARKUP_PALETTE, AuthorColorIndex, BTreeMap, BTreeSet,
    BlockBox, COMMENT_HIGHLIGHT_ALPHA, CompatibilityProfile, DisplayCommand, DocumentLayout,
    DocumentViewMode, FidelityDiagnostics, FontFallbackSpec, FontRegistry, GridConfig,
    LANGUAGE_TAG_PALETTE, LanguageTagPaintState, MAX_BLOCK_DEPTH, MarkupViewMode, OoxmlPackage,
    PageDisplayList, PageLayout, PagePdfSemantics, PaintCtx, PaintError, PaintOptions,
    PdfBlockRole, PositionedGlyph, Rgba8, STYLE_SPOTLIGHT_PALETTE, SdtControlBox,
    SemanticCollector, ShapingOptions, StrokeDash, StyleCascade, ThemeCatalog,
    adapt_color_for_dark_canvas, adapt_paper_color_for_dark_canvas, build_language_tag_paint_state,
    collect_document_style_spotlight_indices, emit_shaped_watermark_run, fill_positive_rect,
    is_finite_positive_rect, normalize_bcp47_tag, pack_synthesis_flags, paint_blocks,
    paint_border_box, paint_comment_highlights, paint_floating_anchors, paint_page_background,
    paint_page_border_box, paint_page_overlays, paint_page_visual_aids_behind_text,
    paint_run_decorations, paint_watermark, push_glyph_run, rgb_to_rgba8, segment_paragraph_runs,
    shape_run, shows_markup_overlays,
};

/// Returns a deterministic Style Spotlight color for `style_id` using FNV-1a hashing.
#[must_use]
pub fn style_spotlight_color(style_id: &str) -> Rgba8 {
    const FNV_OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
    const FNV_PRIME: u64 = 0x0100_0000_01b3;
    let mut hash = FNV_OFFSET;
    for &b in style_id.as_bytes() {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(FNV_PRIME);
    }
    STYLE_SPOTLIGHT_PALETTE[(hash as usize) % STYLE_SPOTLIGHT_PALETTE.len()]
}

/// Returns the deterministic Language Tag color at `index` (wrapped modulo 12).
#[must_use]
pub const fn language_tag_color(index: usize) -> Rgba8 {
    LANGUAGE_TAG_PALETTE[index % LANGUAGE_TAG_PALETTE.len()]
}

/// Assigns a distinct palette color to each unique non-main BCP-47 tag in sorted order.
#[must_use]
pub fn language_tag_color_map(non_main_langs: &[String]) -> BTreeMap<String, Rgba8> {
    let mut unique = BTreeSet::new();
    for raw in non_main_langs {
        unique.insert(normalize_bcp47_tag(raw));
    }
    unique
        .into_iter()
        .enumerate()
        .map(|(idx, tag)| (tag, language_tag_color(idx)))
        .collect()
}

/// Returns the deterministic reviewer markup color for `idx` (wrapped modulo 8).
#[must_use]
pub const fn author_markup_color(idx: AuthorColorIndex) -> Rgba8 {
    AUTHOR_MARKUP_PALETTE[idx.index() as usize]
}

/// Returns the semi-transparent comment highlight fill color for `idx`.
///
/// Uses stronger opacity when `selected` is `true` for the active comment thread.
#[must_use]
pub const fn comment_highlight_fill(idx: AuthorColorIndex, selected: bool) -> Rgba8 {
    let base = author_markup_color(idx);
    let alpha = if selected {
        ACTIVE_COMMENT_HIGHLIGHT_ALPHA
    } else {
        COMMENT_HIGHLIGHT_ALPHA
    };
    Rgba8::rgba(base.r, base.g, base.b, alpha)
}

pub(super) fn resolve_line_number_color(
    layout: &DocumentLayout,
    pkg: &OoxmlPackage,
    dark_canvas: bool,
) -> Rgba8 {
    let default_color = Rgba8::rgb(0x66, 0x66, 0x66);
    if !layout.pages.iter().any(|p| !p.line_numbers.is_empty()) {
        return default_color;
    }
    let compat = CompatibilityProfile::from_package(pkg);
    let theme = ThemeCatalog::from_package(pkg);
    let cascade = StyleCascade::from_package(pkg, &theme, &compat);
    let base = cascade
        .resolve_line_number_character_style()
        .and_then(|s| s.color)
        .map_or(default_color, rgb_to_rgba8);
    adapt_color_for_dark_canvas(base, dark_canvas)
}

pub(super) const fn suppresses_page_chrome(mode: DocumentViewMode) -> bool {
    matches!(mode, DocumentViewMode::WebLayout | DocumentViewMode::Draft)
}

/// Converts a laid-out [`DocumentLayout`] into per-page [`PageDisplayList`]s.
///
/// Pages are painted in Word's canonical Z-order:
/// paper background -> page borders -> watermarks & behind-text floating anchors ->
/// headers/footers -> column separators & body columns -> footnote/endnote separators & notes ->
/// in-front floating anchors -> selection highlights -> proofing squiggles (when enabled).
pub fn paint_document_layout(
    layout: &DocumentLayout,
    pkg: &OoxmlPackage,
    fonts: &FontRegistry,
    options: &PaintOptions,
) -> Result<Vec<PageDisplayList>, PaintError> {
    let style_spotlight_indices = if options.visual_aids.show_style_spotlight {
        collect_document_style_spotlight_indices(layout)
    } else {
        BTreeMap::new()
    };
    let language_tag = if options.visual_aids.show_language_tags {
        build_language_tag_paint_state(layout, pkg)
    } else {
        LanguageTagPaintState::default()
    };
    let line_number_color = resolve_line_number_color(layout, pkg, options.dark_canvas);
    let mut ctx = PaintCtx {
        pkg,
        fonts,
        options,
        view_mode: layout.view_mode,
        page_background: layout.page_background.as_ref(),
        media_cache: BTreeMap::new(),
        filtered_raster_cache: BTreeMap::new(),
        semantics: None,
        diagnostics: None,
        style_spotlight_indices,
        language_tag,
        line_number_color,
        active_text_warp: None,
    };
    let mut pages = Vec::with_capacity(layout.pages.len());
    for page in layout.pages.iter() {
        pages.push(paint_single_page(&mut ctx, page)?);
    }
    Ok(pages)
}

/// Converts a single laid-out page at `page_index` into a [`PageDisplayList`] without semantic sidecars.
pub fn paint_single_page_layout(
    layout: &DocumentLayout,
    page_index: usize,
    pkg: &OoxmlPackage,
    fonts: &FontRegistry,
    options: &PaintOptions,
) -> Result<PageDisplayList, PaintError> {
    let page = layout.pages.get(page_index).ok_or_else(|| {
        PaintError::Engine(rocx_contracts::EngineError::InvalidDimension(format!(
            "page_index {page_index} out of bounds ({} pages)",
            layout.pages.len()
        )))
    })?;
    let style_spotlight_indices = if options.visual_aids.show_style_spotlight {
        collect_document_style_spotlight_indices(layout)
    } else {
        BTreeMap::new()
    };
    let language_tag = if options.visual_aids.show_language_tags {
        build_language_tag_paint_state(layout, pkg)
    } else {
        LanguageTagPaintState::default()
    };
    let line_number_color = resolve_line_number_color(layout, pkg, options.dark_canvas);
    let mut ctx = PaintCtx {
        pkg,
        fonts,
        options,
        view_mode: layout.view_mode,
        page_background: layout.page_background.as_ref(),
        media_cache: BTreeMap::new(),
        filtered_raster_cache: BTreeMap::new(),
        semantics: None,
        diagnostics: None,
        style_spotlight_indices,
        language_tag,
        line_number_color,
        active_text_warp: None,
    };
    paint_single_page(&mut ctx, page)
}

/// Converts a laid-out [`DocumentLayout`] into per-page [`PageDisplayList`]s plus [`PagePdfSemantics`] sidecars.
pub fn paint_document_layout_with_semantics(
    layout: &DocumentLayout,
    pkg: &OoxmlPackage,
    fonts: &FontRegistry,
    options: &PaintOptions,
) -> Result<(Vec<PageDisplayList>, Vec<PagePdfSemantics>), PaintError> {
    let (pages, semantics, _) =
        paint_document_layout_with_semantics_inner(layout, pkg, fonts, options, false)?;
    Ok((pages, semantics))
}

/// Converts a laid-out [`DocumentLayout`] into per-page [`PageDisplayList`]s, [`PagePdfSemantics`]
/// sidecars, and PII-free [`FidelityDiagnostics`] counters.
pub fn paint_document_layout_with_diagnostics(
    layout: &DocumentLayout,
    pkg: &OoxmlPackage,
    fonts: &FontRegistry,
    options: &PaintOptions,
) -> Result<
    (
        Vec<PageDisplayList>,
        Vec<PagePdfSemantics>,
        FidelityDiagnostics,
    ),
    PaintError,
> {
    paint_document_layout_with_semantics_inner(layout, pkg, fonts, options, true)
}

pub(super) fn paint_document_layout_with_semantics_inner(
    layout: &DocumentLayout,
    pkg: &OoxmlPackage,
    fonts: &FontRegistry,
    options: &PaintOptions,
    collect_diagnostics: bool,
) -> Result<
    (
        Vec<PageDisplayList>,
        Vec<PagePdfSemantics>,
        FidelityDiagnostics,
    ),
    PaintError,
> {
    let style_spotlight_indices = if options.visual_aids.show_style_spotlight {
        collect_document_style_spotlight_indices(layout)
    } else {
        BTreeMap::new()
    };
    let language_tag = if options.visual_aids.show_language_tags {
        build_language_tag_paint_state(layout, pkg)
    } else {
        LanguageTagPaintState::default()
    };
    let line_number_color = resolve_line_number_color(layout, pkg, options.dark_canvas);
    let mut ctx = PaintCtx {
        pkg,
        fonts,
        options,
        view_mode: layout.view_mode,
        page_background: layout.page_background.as_ref(),
        media_cache: BTreeMap::new(),
        filtered_raster_cache: BTreeMap::new(),
        semantics: Some(SemanticCollector::new(layout, pkg)),
        diagnostics: collect_diagnostics.then(FidelityDiagnostics::new),
        style_spotlight_indices,
        language_tag,
        line_number_color,
        active_text_warp: None,
    };
    let mut pages = Vec::with_capacity(layout.pages.len());
    let mut semantics = Vec::with_capacity(layout.pages.len());
    for page in layout.pages.iter() {
        if let Some(sem) = ctx.semantics.as_mut() {
            sem.start_page();
        }
        pages.push(paint_single_page(&mut ctx, page)?);
        if let Some(sem) = ctx.semantics.as_mut() {
            semantics.push(sem.finish_page());
        }
    }
    Ok((pages, semantics, ctx.diagnostics.unwrap_or_default()))
}

pub(super) fn paint_single_page(
    ctx: &mut PaintCtx<'_>,
    page: &PageLayout,
) -> Result<PageDisplayList, PaintError> {
    let mut list = PageDisplayList::new(page.page_index, page.width_pt, page.height_pt)?;
    list.paper_tray_id = page.paper_tray_id;
    let suppress_chrome = suppresses_page_chrome(ctx.view_mode);
    let has_balloons = !suppress_chrome
        && ctx.options.show_comment_balloons
        && ctx.options.markup_mode == MarkupViewMode::AllMarkup
        && !page.comment_balloons.is_empty();
    let markup_w = if has_balloons {
        (page.width_pt * 0.24).clamp(130.0, 185.0)
    } else {
        0.0
    };
    let content_scale = if has_balloons {
        (page.width_pt - markup_w) / page.width_pt
    } else {
        1.0
    };

    if has_balloons {
        let outer_start = list.commands.len();
        let page_rect = kurbo::Rect::new(0.0, 0.0, page.width_pt, page.height_pt);
        list.push(DisplayCommand::FillRect {
            rect: page_rect,
            color: adapt_paper_color_for_dark_canvas(
                ctx.options.paper_color,
                ctx.options.dark_canvas,
            ),
        });
        if let Some(sem) = ctx.semantics.as_mut() {
            sem.record_artifact_span(outer_start, list.commands.len());
        }
        list.push(DisplayCommand::PushTransform(kurbo::Affine::scale(
            content_scale,
        )));
    }

    paint_page_backdrop_and_chrome(ctx, page, suppress_chrome, &mut list)?;
    paint_floating_anchors(ctx, &page.floating_anchors, true, &mut list)?;
    paint_page_comment_highlights(ctx, page, &mut list);
    if !suppress_chrome {
        paint_page_headers_and_footers(ctx, page, &mut list)?;
    }

    // 5. Column separators and body column flow blocks.
    let dark_canvas = ctx.options.dark_canvas;
    let csep_start = list.commands.len();
    for sep in page.column_separators.iter() {
        paint_border_box(
            sep,
            suppress_chrome,
            dark_canvas,
            ctx.diagnostics.as_mut(),
            &mut list,
        );
    }
    if let Some(sem) = ctx.semantics.as_mut() {
        sem.record_artifact_span(csep_start, list.commands.len());
    }
    for col in page.columns.iter() {
        paint_blocks(ctx, &col.blocks, 0, &mut list)?;
    }

    // 6. Footnote/endnote separators and note blocks.
    let nsep_start = list.commands.len();
    for sep in page.note_separators.iter() {
        paint_border_box(
            sep,
            suppress_chrome,
            dark_canvas,
            ctx.diagnostics.as_mut(),
            &mut list,
        );
    }
    if let Some(sem) = ctx.semantics.as_mut() {
        sem.record_artifact_span(nsep_start, list.commands.len());
    }
    paint_blocks(ctx, &page.note_separator_blocks, 0, &mut list)?;
    paint_blocks(ctx, &page.footnotes, 0, &mut list)?;
    paint_blocks(ctx, &page.endnotes, 0, &mut list)?;

    // 7. In-front floating anchors.
    paint_floating_anchors(ctx, &page.floating_anchors, false, &mut list)?;

    // 7b. Page-level borders when `zOrder="front"` (OOXML default).
    if !suppress_chrome && page.page_borders_in_front && !page.page_borders.is_empty() {
        let pborder_start = list.commands.len();
        for border in page.page_borders.iter() {
            paint_page_border_box(
                border,
                page.width_pt,
                page.height_pt,
                dark_canvas,
                ctx.diagnostics.as_mut(),
                &mut list,
            );
        }
        if let Some(sem) = ctx.semantics.as_mut() {
            sem.record_artifact_span(pborder_start, list.commands.len());
        }
    }

    // 8. Selection highlights, margin change bars, proofing squiggles, and formatting/break overlays.
    paint_page_overlays(ctx, page, suppress_chrome, &mut list);

    if has_balloons {
        list.push(DisplayCommand::PopTransform);
        paint_comment_balloons_margin(ctx, page, markup_w, content_scale, &mut list);
    }

    Ok(list)
}

pub(super) fn paint_comment_balloons_margin(
    ctx: &mut PaintCtx<'_>,
    page: &PageLayout,
    markup_w: f64,
    scale: f64,
    list: &mut PageDisplayList,
) {
    let start_idx = list.commands.len();
    let dark = ctx.options.dark_canvas;
    let divider_x = (page.width_pt - markup_w).max(0.0);
    let divider_color = adapt_color_for_dark_canvas(Rgba8::rgb(0xCC, 0xCC, 0xCC), dark);
    list.push(DisplayCommand::FillRect {
        rect: kurbo::Rect::new(divider_x, 0.0, divider_x + 0.5, page.height_pt),
        color: divider_color,
    });

    let card_x0 = (divider_x + 8.0).min(page.width_pt - 24.0);
    let card_x1 = (page.width_pt - 8.0).max(card_x0 + 24.0);
    let mut ordered: Vec<&rocx_layout::CommentBalloonBox> = page.comment_balloons.iter().collect();
    ordered.sort_by(|a, b| {
        a.anchor_y_pt
            .total_cmp(&b.anchor_y_pt)
            .then_with(|| a.comment_id.cmp(&b.comment_id))
    });

    let mut cursor_y = (18.0 * scale).max(12.0);
    for balloon in ordered {
        let card_h = (balloon.content_height_pt + 10.0).max(24.0);
        let anchor_y_scaled =
            (balloon.anchor_y_pt * scale).clamp(12.0, page.height_pt - card_h - 6.0);
        let card_y0 = anchor_y_scaled.max(cursor_y);
        let card_y1 = (card_y0 + card_h).min(page.height_pt - 6.0);
        if card_y1 <= card_y0 + 12.0 {
            continue;
        }
        cursor_y = card_y1 + 6.0;

        let accent = author_markup_color(balloon.author_color);
        let tint = Rgba8::rgba(accent.r, accent.g, accent.b, if dark { 42 } else { 22 });
        let card_rect = kurbo::Rect::new(card_x0, card_y0, card_x1, card_y1);

        // Dashed connector line from anchor position on scaled page to balloon left edge.
        let src_x = (balloon.anchor_x_pt * scale).clamp(0.0, divider_x);
        let src_y = (balloon.anchor_y_pt * scale).clamp(0.0, page.height_pt);
        let elbow_x = (divider_x + 2.0).min(card_x0);
        let mut conn = kurbo::BezPath::new();
        conn.move_to((src_x, src_y));
        conn.line_to((elbow_x, src_y));
        conn.line_to((card_x0, (card_y0 + 10.0).min(card_y1)));
        list.push(DisplayCommand::StrokePathStyled {
            path: conn,
            color: accent,
            width_pt: 0.75,
            dash: StrokeDash::Dashed,
        });

        list.push(DisplayCommand::FillRect {
            rect: card_rect,
            color: tint,
        });
        list.push(DisplayCommand::StrokeRect {
            rect: card_rect,
            color: accent,
            width_pt: 0.75,
        });

        let text_dx = (card_x0 + 5.0) as f32;
        let text_dy = (card_y0 + 5.0) as f32;
        let mut cur_line_baseline_y: Option<f64> = None;
        let mut line_link_floor = ctx
            .semantics
            .as_ref()
            .map_or(0, SemanticCollector::link_count);
        for run in balloon.runs.iter() {
            if f64::from(text_dy) + run.baseline_y_pt > card_y1 - 1.5 {
                continue;
            }
            if cur_line_baseline_y.is_none_or(|prev| (run.baseline_y_pt - prev).abs() > 0.5) {
                cur_line_baseline_y = Some(run.baseline_y_pt);
                line_link_floor = ctx
                    .semantics
                    .as_ref()
                    .map_or(0, SemanticCollector::link_count);
            }
            let color = adapt_color_for_dark_canvas(rgb_to_rgba8(run.color), dark);
            let flags = pack_synthesis_flags(run.synthesis);
            let glyphs: Vec<PositionedGlyph> = run
                .glyphs
                .iter()
                .map(|g| PositionedGlyph {
                    glyph_id: g.glyph_id,
                    x: g.x_pt + text_dx,
                    y: g.y_pt + text_dy,
                })
                .collect();
            let glyph_cmd_idx = list.commands.len();
            push_glyph_run(
                run.font_key.0,
                run.font_size_pt,
                color,
                flags,
                run.variation_coords(),
                glyphs,
                list,
            );
            let mut shifted_run = run.clone();
            shifted_run.x_pt += f64::from(text_dx);
            shifted_run.baseline_y_pt += f64::from(text_dy);
            paint_run_decorations(&shifted_run, color, 0.0, dark, list);
            if list.commands.len() > glyph_cmd_idx
                && let Some(sem) = ctx.semantics.as_mut()
            {
                sem.record_glyph_run(&shifted_run, glyph_cmd_idx);
                sem.record_link_run(
                    &shifted_run,
                    false,
                    glyph_cmd_idx,
                    list.commands.len(),
                    line_link_floor,
                );
            }
        }
    }
    if let Some(sem) = ctx.semantics.as_mut() {
        sem.record_artifact_span(start_idx, list.commands.len());
    }
}

pub(super) fn paint_page_backdrop_and_chrome(
    ctx: &mut PaintCtx<'_>,
    page: &PageLayout,
    suppress_chrome: bool,
    list: &mut PageDisplayList,
) -> Result<(), PaintError> {
    let dark_canvas = ctx.options.dark_canvas;
    // 1. Paper backdrop (and document `<w:background>` / `<v:background>` when active).
    let backdrop_start = list.commands.len();
    let page_rect = kurbo::Rect::new(0.0, 0.0, page.width_pt, page.height_pt);
    list.push(DisplayCommand::FillRect {
        rect: page_rect,
        color: adapt_paper_color_for_dark_canvas(ctx.options.paper_color, dark_canvas),
    });
    if !suppress_chrome
        && !dark_canvas
        && let Some(bg) = ctx.page_background
    {
        paint_page_background(ctx, page_rect, bg, list)?;
    }
    if let Some(sem) = ctx.semantics.as_mut() {
        sem.record_artifact_span(backdrop_start, list.commands.len());
    }
    if !suppress_chrome && !page.page_borders_in_front && !page.page_borders.is_empty() {
        // 2. Back page-level borders (`w:pgBorders/@w:zOrder="back"`).
        let pborder_start = list.commands.len();
        for border in page.page_borders.iter() {
            paint_page_border_box(
                border,
                page.width_pt,
                page.height_pt,
                dark_canvas,
                ctx.diagnostics.as_mut(),
                list,
            );
        }
        if let Some(sem) = ctx.semantics.as_mut() {
            sem.record_artifact_span(pborder_start, list.commands.len());
        }
    }

    // 2b. Behind-text canvas visual aids (gridlines, baseline grid, text & table boundaries).
    if ctx.view_mode != DocumentViewMode::Outline
        && ctx.options.visual_aids.any_behind_text_enabled()
    {
        let aid_start = list.commands.len();
        paint_page_visual_aids_behind_text(ctx, page, suppress_chrome, list);
        if let Some(sem) = ctx.semantics.as_mut() {
            sem.record_artifact_span(aid_start, list.commands.len());
        }
    }

    if !suppress_chrome {
        // 3. Watermark backdrops.
        let wm_start = list.commands.len();
        for wm in page.watermarks.iter() {
            paint_watermark(wm, ctx.fonts, dark_canvas, list)?;
        }
        if let Some(sem) = ctx.semantics.as_mut() {
            sem.record_artifact_span(wm_start, list.commands.len());
        }
    }
    Ok(())
}

pub(super) fn paint_page_comment_highlights(
    ctx: &mut PaintCtx<'_>,
    page: &PageLayout,
    list: &mut PageDisplayList,
) {
    if !shows_markup_overlays(ctx.options.markup_mode) {
        return;
    }
    if let Some(sem) = ctx.semantics.as_mut() {
        sem.record_comment_anchors(&page.comment_anchors);
    }
    if ctx.options.show_comment_highlights {
        let hl_start = list.commands.len();
        paint_comment_highlights(ctx.options, page, list);
        if let Some(sem) = ctx.semantics.as_mut() {
            sem.record_artifact_span(hl_start, list.commands.len());
        }
    }
}

pub(super) fn paint_page_headers_and_footers(
    ctx: &mut PaintCtx<'_>,
    page: &PageLayout,
    list: &mut PageDisplayList,
) -> Result<(), PaintError> {
    let hf_start = list.commands.len();
    if let Some(sem) = ctx.semantics.as_mut() {
        sem.begin_scope(PdfBlockRole::Artifact, hf_start, None);
    }
    for hf in page.headers.iter().chain(page.footers.iter()) {
        paint_blocks(ctx, &hf.blocks, 0, list)?;
    }
    if let Some(sem) = ctx.semantics.as_mut() {
        sem.end_scope(PdfBlockRole::Artifact, list.commands.len());
    }
    Ok(())
}

pub(super) fn collect_sdt_controls_from_blocks<'a>(
    blocks: &'a [BlockBox],
    depth: usize,
    out: &mut Vec<&'a SdtControlBox>,
) {
    if depth > MAX_BLOCK_DEPTH {
        return;
    }
    for blk in blocks {
        match blk {
            BlockBox::Paragraph(p) => out.extend(p.sdt_controls.iter()),
            BlockBox::Table(t) => {
                for row in t.rows.iter() {
                    for cell in row.cells.iter() {
                        collect_sdt_controls_from_blocks(&cell.blocks, depth + 1, out);
                    }
                }
            }
            _ => {}
        }
    }
}

pub(super) fn paint_page_form_chrome(
    options: &PaintOptions,
    page: &PageLayout,
    list: &mut PageDisplayList,
) {
    let mut controls = Vec::new();
    for hdr in page.headers.iter() {
        collect_sdt_controls_from_blocks(&hdr.blocks, 0, &mut controls);
    }
    for col in page.columns.iter() {
        collect_sdt_controls_from_blocks(&col.blocks, 0, &mut controls);
    }
    collect_sdt_controls_from_blocks(&page.note_separator_blocks, 0, &mut controls);
    collect_sdt_controls_from_blocks(&page.footnotes, 0, &mut controls);
    collect_sdt_controls_from_blocks(&page.endnotes, 0, &mut controls);
    for ftr in page.footers.iter() {
        collect_sdt_controls_from_blocks(&ftr.blocks, 0, &mut controls);
    }
    for ctl in controls {
        paint_single_form_control_chrome(options, ctl, list);
    }
}

pub(super) fn paint_single_form_control_chrome(
    options: &PaintOptions,
    ctl: &SdtControlBox,
    list: &mut PageDisplayList,
) {
    if !is_finite_positive_rect(ctl.rect) {
        return;
    }
    let frame = kurbo::Rect::new(
        ctl.rect.x0 - 1.5,
        ctl.rect.y0 - 0.5,
        ctl.rect.x1 + 1.5,
        ctl.rect.y1 + 0.5,
    );
    let has_error = ctl.validation_error.is_some();
    let is_focused = options.focused_sdt_id == Some(ctl.node_id);
    let dark = options.dark_canvas;

    if has_error {
        let err_color = if dark {
            Rgba8::rgb(244, 102, 102)
        } else {
            Rgba8::rgb(211, 47, 47)
        };
        list.push(DisplayCommand::StrokeRect {
            rect: frame,
            color: err_color,
            width_pt: 1.25,
        });
    } else if is_focused {
        let focus_fill = if dark {
            Rgba8::rgba(100, 165, 255, 28)
        } else {
            Rgba8::rgba(26, 115, 232, 22)
        };
        let focus_border = if dark {
            Rgba8::rgb(100, 165, 255)
        } else {
            Rgba8::rgb(26, 115, 232)
        };
        fill_positive_rect(frame, focus_fill, list);
        list.push(DisplayCommand::StrokeRect {
            rect: frame,
            color: focus_border,
            width_pt: 1.0,
        });
    } else if options.form_design_mode {
        let design_border = if dark {
            Rgba8::rgba(145, 160, 180, 185)
        } else {
            Rgba8::rgba(95, 110, 130, 185)
        };
        list.push(DisplayCommand::StrokeRect {
            rect: frame,
            color: design_border,
            width_pt: 0.75,
        });
    }

    if matches!(
        ctl.control_kind.as_ref(),
        "dropDownList" | "comboBox" | "date"
    ) && frame.width() >= 14.0
    {
        let cy = (frame.y0 + frame.y1) * 0.5;
        let rx = frame.x1 - 3.0;
        let mut tri = kurbo::BezPath::new();
        tri.move_to((rx - 6.0, cy - 1.5));
        tri.line_to((rx, cy - 1.5));
        tri.line_to((rx - 3.0, cy + 2.5));
        tri.close_path();
        let chevron_color = if dark {
            Rgba8::rgba(185, 195, 210, 210)
        } else {
            Rgba8::rgba(90, 100, 115, 210)
        };
        list.push(DisplayCommand::FillPath {
            path: tri,
            color: chevron_color,
        });
    }
}

pub(super) fn paint_page_line_numbers(
    ctx: &PaintCtx<'_>,
    page: &PageLayout,
    list: &mut PageDisplayList,
) {
    for ln in page.line_numbers.iter() {
        if !ln.x_pt.is_finite() || !ln.baseline_y_pt.is_finite() {
            continue;
        }
        let fallback = FontFallbackSpec {
            ascii: Some(ln.font_family.as_ref()),
            h_ansi: Some(ln.font_family.as_ref()),
            east_asia: None,
            cs: None,
            hint: None,
        };
        let opts = ShapingOptions {
            font_size_pt: f64::from(ln.font_size_pt),
            ..ShapingOptions::default()
        };
        let script_runs = segment_paragraph_runs(ln.text.as_ref(), false, &fallback);
        let mut pen_x = ln.x_pt;
        for sr in script_runs {
            let slice = &ln.text[sr.byte_range];
            if let Ok(shaped) = shape_run(ctx.fonts, slice, &fallback, false, sr.script, &opts) {
                emit_shaped_watermark_run(
                    &shaped,
                    pen_x,
                    ln.baseline_y_pt,
                    ln.font_size_pt,
                    ctx.line_number_color,
                    list,
                );
                pen_x += shaped.width_pt;
            }
        }
    }
}

pub(super) fn sanitize_spacing_pt(raw: f32, default_pt: f32) -> f64 {
    if raw.is_finite() {
        f64::from(raw.clamp(GridConfig::MIN_SPACING_PT, GridConfig::MAX_SPACING_PT))
    } else {
        f64::from(default_pt)
    }
}
