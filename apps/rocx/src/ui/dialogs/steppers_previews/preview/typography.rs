use super::*;
use kurbo::{Affine, PathEl};
use rocx_fonts::{FontFallbackSpec, FontRegistry, ShapingOptions, shape_run};

pub(super) fn options(
    st: &FontDialogState,
    spec: &FontPreviewSpec,
    cat: &Catalog,
) -> ShapingOptions {
    if spec.clear_formatting {
        return ShapingOptions::default();
    }
    let kern = eval_pt_clamped(&st.kerning_min_pt_text, LengthUnit::Pt, 0., 1638., 0.);
    let mut opts = ShapingOptions {
        font_size_pt: spec.size_pt,
        char_scale_pct: crate::ui::dialogs::parse_bounded_percent(
            &st.char_scale_pct_text,
            1.,
            600.,
            cat,
        )
        .unwrap_or(100.)
        .round(),
        tracking_pt: spec.letter_spacing_pt,
        kerning_min_pt: (kern > 0.).then_some(kern),
        bold: spec.bold,
        italic: spec.italic,
        small_caps: spec.small_caps,
        all_caps: spec.all_caps,
        ..Default::default()
    };
    opts.opentype.ligatures = st.ligatures;
    opts.opentype.num_form = st.num_form;
    opts.opentype.num_spacing = st.num_spacing;
    opts.opentype.contextual_alternates = st.contextual_alternates;
    opts.opentype.stylistic_sets = st.stylistic_sets;
    opts.with_variations(&st.variation_values);
    opts
}

pub(super) fn sample(
    fonts: &FontRegistry,
    spec: &FontPreviewSpec,
    opts: &ShapingOptions,
    draw_px: f32,
    ink: Hsla,
) -> AnyElement {
    let family = FontFallbackSpec {
        ascii: Some(&spec.family),
        ..Default::default()
    };
    let Ok(run) = shape_run(
        fonts,
        "AV To office Ag 0123456789",
        &family,
        false,
        icu_properties::props::Script::Latin,
        opts,
    ) else {
        return div()
            .text_color(ink)
            .text_size(px(draw_px))
            .child(spec.sample_text.clone())
            .into_any_element();
    };
    // Shape at the requested size so kerning thresholds are independent of preview zoom.
    let zoom = f64::from(draw_px) / opts.font_size_pt;
    let mut x = 0.;
    let mut outlines = Vec::new();
    for span in &run.font_spans {
        for glyph in &run.glyphs[span.glyph_start..span.glyph_end] {
            if let Some(path) = fonts.glyph_outline_styled_with_variations(
                span.font_key,
                glyph.glyph_id,
                draw_px,
                span.synthesis,
                opts.active_variations(),
            ) {
                let transform =
                    Affine::translate(((x + glyph.x_offset_pt) * zoom, -glyph.y_offset_pt * zoom))
                        * Affine::scale_non_uniform(opts.char_scale_pct / 100., 1.);
                outlines.push(transform * path);
            }
            x += glyph.x_advance_pt;
        }
    }
    canvas(
        |_, _, _| (),
        move |bounds: Bounds<Pixels>, _, window, _| {
            let at = |p: kurbo::Point| {
                point(
                    bounds.origin.x + px(p.x as f32),
                    bounds.origin.y + px(draw_px + p.y as f32),
                )
            };
            for outline in outlines {
                let mut builder = PathBuilder::fill();
                for el in outline.elements().iter().copied() {
                    match el {
                        PathEl::MoveTo(p) => builder.move_to(at(p)),
                        PathEl::LineTo(p) => builder.line_to(at(p)),
                        PathEl::QuadTo(c, p) => builder.curve_to(at(p), at(c)),
                        PathEl::CurveTo(a, b, p) => builder.cubic_bezier_to(at(p), at(a), at(b)),
                        PathEl::ClosePath => builder.close(),
                    }
                }
                if let Ok(path) = builder.build() {
                    window.paint_path(path, ink);
                }
            }
        },
    )
    .w(px((run.width_pt * zoom).max(1.) as f32))
    .h(px(draw_px * 1.3))
    .flex_none()
    .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;
    use rocx_contracts::{
        FontVariationCoord, OpenTypeLigatures, OpenTypeNumForm, OpenTypeNumSpacing,
    };
    #[test]
    fn advanced_font_preview_uses_live_settings() {
        let cat = rocx_i18n::catalog(rocx_i18n::Locale::En);
        let mut st = FontDialogState {
            char_scale_pct_text: "145%".into(),
            kerning_min_pt_text: "9 pt".into(),
            ligatures: Some(OpenTypeLigatures::Standard),
            num_form: OpenTypeNumForm::OldStyle,
            num_spacing: OpenTypeNumSpacing::Tabular,
            contextual_alternates: Some(false),
            stylistic_sets: 5,
            variation_values: vec![FontVariationCoord {
                tag: *b"wght",
                value: 650.,
            }],
            ..Default::default()
        };
        let opts = options(&st, &build_font_preview_spec(&st, cat), cat);
        assert_eq!(opts.char_scale_pct, 145.);
        assert_eq!(opts.kerning_min_pt, Some(9.));
        assert_eq!(opts.opentype.ligatures, st.ligatures);
        assert_eq!(opts.opentype.num_form, st.num_form);
        assert_eq!(opts.opentype.num_spacing, st.num_spacing);
        assert_eq!(opts.opentype.contextual_alternates, Some(false));
        assert_eq!(opts.opentype.stylistic_sets, 5);
        assert_eq!(opts.active_variations(), st.variation_values);
        st.clear_formatting = true;
        assert_eq!(
            options(&st, &build_font_preview_spec(&st, cat), cat),
            ShapingOptions::default()
        );
    }
}
