use super::{
    Arc, ArcBytes, CandidateFace, FAUX_BOLD_EM_RATIO, FontData, FontError, FontFallbackSpec,
    FontRegistry, FontVariationCoord, OpenTypeLigatures, OpenTypeNumForm, OpenTypeNumSpacing,
    SMALL_CAPS_SCALE, Script, ShapedGlyph, ShapedRun, ShapingOptions, SmallCapsSegment, SubRun,
    SubRunShapeCtx, is_combining_or_ignorable, shape_run,
};

pub(super) fn shape_sub_run_into(
    registry: &FontRegistry,
    cand: &CandidateFace,
    sub: &SubRun,
    is_rtl: bool,
    script: Script,
    opts: &ShapingOptions,
    out: &mut ShapedRun,
) -> Result<(), FontError> {
    let vars = opts.active_variations();
    let owned_hf;
    let cached_hf;
    let hf_font: &harfrust::Font = if vars.is_empty() {
        cached_hf = registry
            .cached_harfrust_font(cand.face.key)
            .ok_or_else(|| FontError::FontNotFound(cand.requested_family.clone()))?;
        &cached_hf
    } else {
        let (bytes, face_index) = registry
            .font_bytes(cand.face.key)
            .ok_or_else(|| FontError::FontNotFound(cand.requested_family.clone()))?;
        owned_hf = make_harfrust_font(&bytes, face_index, vars)?;
        &owned_hf
    };
    let ctx = SubRunShapeCtx {
        cand,
        hf_font,
        is_rtl,
        script,
        opts,
    };

    if opts.all_caps {
        shape_chunk(&ctx, &sub.chars, opts.font_size_pt, false, out)
    } else if opts.small_caps && !cand.supports_smcp {
        shape_synthetic_small_caps(&ctx, &sub.chars, out)
    } else {
        let use_smcp = opts.small_caps && cand.supports_smcp;
        shape_chunk(&ctx, &sub.chars, opts.font_size_pt, use_smcp, out)
    }
}

pub(super) fn shape_synthetic_small_caps(
    ctx: &SubRunShapeCtx<'_>,
    chars: &[(u32, char)],
    out: &mut ShapedRun,
) -> Result<(), FontError> {
    let mut segments: Vec<SmallCapsSegment> = Vec::new();

    for &(cluster_utf16, ch) in chars {
        let is_lower = if is_combining_or_ignorable(ch) {
            segments.last().is_some_and(|seg| seg.is_lower)
        } else {
            ch.is_lowercase()
        };
        if segments.last().is_none_or(|seg| seg.is_lower != is_lower) {
            segments.push(SmallCapsSegment {
                is_lower,
                chars: Vec::new(),
            });
        }
        let seg = segments.last_mut().expect("segment just pushed");
        if is_lower {
            for upper in ch.to_uppercase() {
                seg.chars.push((cluster_utf16, upper));
            }
        } else {
            seg.chars.push((cluster_utf16, ch));
        }
    }

    if ctx.is_rtl && segments.len() > 1 {
        segments.reverse();
    }

    for seg in &segments {
        let size = if seg.is_lower {
            ctx.opts.font_size_pt * SMALL_CAPS_SCALE
        } else {
            ctx.opts.font_size_pt
        };
        shape_chunk(ctx, &seg.chars, size, false, out)?;
    }

    Ok(())
}

pub(super) fn shape_chunk(
    ctx: &SubRunShapeCtx<'_>,
    chars: &[(u32, char)],
    effective_size_pt: f64,
    use_smcp: bool,
    out: &mut ShapedRun,
) -> Result<(), FontError> {
    let mut buffer = harfrust::Buffer::new();
    buffer.set_direction(if ctx.opts.vertical {
        harfrust::Direction::TopToBottom
    } else if ctx.is_rtl {
        harfrust::Direction::RightToLeft
    } else {
        harfrust::Direction::LeftToRight
    });
    let tag = harfrust::Tag::from_be_bytes(crate::script::script_iso15924_tag(ctx.script));
    if let Some(hf_script) = harfrust::Script::from_iso15924_tag(tag) {
        buffer.set_script(Some(hf_script));
    }

    for &(cluster_utf16, ch) in chars {
        buffer.push(ch as u32, cluster_utf16);
    }

    let features = build_opentype_features(ctx.opts, use_smcp);
    let shaper_font = harfrust::ShaperFont::new(ctx.hf_font);
    let shape_opts = harfrust::ShapeOptions::new()
        .features(&features)
        .point_size(Some(effective_size_pt as f32));

    harfrust::shape(&shaper_font, &mut buffer, shape_opts).map_err(|err| {
        FontError::InvalidFontData(format!(
            "harfrust shaping failed for `{}`: {err:?}",
            ctx.cand.face.family
        ))
    })?;

    append_shaped_buffer(ctx.cand, &buffer, effective_size_pt, ctx.opts, out);
    Ok(())
}

pub(super) fn ligature_flags(lig: OpenTypeLigatures) -> (bool, bool, bool, bool) {
    match lig {
        OpenTypeLigatures::None => (false, false, false, false),
        OpenTypeLigatures::Standard => (true, false, false, false),
        OpenTypeLigatures::Contextual => (false, true, false, false),
        OpenTypeLigatures::Historical => (false, false, true, false),
        OpenTypeLigatures::Discretional => (false, false, false, true),
        OpenTypeLigatures::StandardContextual => (true, true, false, false),
        OpenTypeLigatures::StandardHistorical => (true, false, true, false),
        OpenTypeLigatures::ContextualHistorical => (false, true, true, false),
        OpenTypeLigatures::StandardDiscretional => (true, false, false, true),
        OpenTypeLigatures::ContextualDiscretional => (false, true, false, true),
        OpenTypeLigatures::HistoricalDiscretional => (false, false, true, true),
        OpenTypeLigatures::StandardContextualHistorical => (true, true, true, false),
        OpenTypeLigatures::StandardContextualDiscretional => (true, true, false, true),
        OpenTypeLigatures::StandardHistoricalDiscretional => (true, false, true, true),
        OpenTypeLigatures::ContextualHistoricalDiscretional => (false, true, true, true),
        OpenTypeLigatures::All => (true, true, true, true),
    }
}

pub(super) fn push_feature(features: &mut Vec<harfrust::Feature>, tag: &[u8; 4], value: u32) {
    features.push(harfrust::Feature::new(harfrust::Tag::new(tag), value, ..));
}

pub(super) fn build_opentype_features(
    opts: &ShapingOptions,
    use_smcp: bool,
) -> Vec<harfrust::Feature> {
    let mut features = Vec::new();
    match opts.opentype.ligatures {
        Some(lig) => {
            let (std_lig, ctx_lig, hist_lig, disc_lig) = ligature_flags(lig);
            push_feature(&mut features, b"liga", u32::from(std_lig));
            push_feature(&mut features, b"clig", u32::from(ctx_lig));
            push_feature(&mut features, b"hlig", u32::from(hist_lig));
            push_feature(&mut features, b"dlig", u32::from(disc_lig));
        }
        None => {
            let liga_val = u32::from(opts.optional_ligatures);
            push_feature(&mut features, b"liga", liga_val);
            push_feature(&mut features, b"clig", liga_val);
        }
    }

    let calt_val = u32::from(
        opts.opentype
            .contextual_alternates
            .unwrap_or(opts.optional_ligatures),
    );
    push_feature(&mut features, b"calt", calt_val);

    let kern_val = u32::from(
        opts.kerning_min_pt
            .is_some_and(|min_pt| opts.font_size_pt >= min_pt),
    );
    push_feature(&mut features, b"kern", kern_val);

    match opts.opentype.num_form {
        OpenTypeNumForm::Default => {}
        OpenTypeNumForm::Lining => {
            push_feature(&mut features, b"lnum", 1);
            push_feature(&mut features, b"onum", 0);
        }
        OpenTypeNumForm::OldStyle => {
            push_feature(&mut features, b"lnum", 0);
            push_feature(&mut features, b"onum", 1);
        }
    }

    match opts.opentype.num_spacing {
        OpenTypeNumSpacing::Default => {}
        OpenTypeNumSpacing::Proportional => {
            push_feature(&mut features, b"pnum", 1);
            push_feature(&mut features, b"tnum", 0);
        }
        OpenTypeNumSpacing::Tabular => {
            push_feature(&mut features, b"pnum", 0);
            push_feature(&mut features, b"tnum", 1);
        }
    }

    let ss_mask = opts.opentype.masked_stylistic_sets();
    for idx in 0..20_u8 {
        if (ss_mask & (1 << idx)) != 0 {
            let num = idx + 1;
            let tag = [b's', b's', b'0' + (num / 10), b'0' + (num % 10)];
            push_feature(&mut features, &tag, 1);
        }
    }

    if use_smcp {
        push_feature(&mut features, b"smcp", 1);
    }
    if opts.vertical {
        push_feature(&mut features, b"vert", 1);
        push_feature(&mut features, b"vkrn", kern_val);
        if opts.use_vrt2 {
            push_feature(&mut features, b"vrt2", 1);
        }
    }
    features
}

/// Returns true if `font_spec` shapes `ch` to a distinct vertical presentation glyph under `vert`.
#[must_use]
pub fn font_substitutes_vert(
    registry: &FontRegistry,
    font_spec: &FontFallbackSpec<'_>,
    ch: char,
    script: Script,
    opts: &ShapingOptions,
) -> bool {
    let mut utf8 = [0u8; 4];
    let text = ch.encode_utf8(&mut utf8);
    let horz_opts = ShapingOptions {
        vertical: false,
        use_vrt2: false,
        optional_ligatures: false,
        kerning_min_pt: None,
        ..*opts
    };
    let vert_opts = ShapingOptions {
        vertical: true,
        use_vrt2: false,
        ..horz_opts
    };
    let Ok(horz) = shape_run(registry, text, font_spec, false, script, &horz_opts) else {
        return false;
    };
    let Ok(vert) = shape_run(registry, text, font_spec, false, script, &vert_opts) else {
        return false;
    };
    horz.glyphs.len() == 1
        && vert.glyphs.len() == 1
        && vert.glyphs[0].glyph_id != 0
        && vert.glyphs[0].glyph_id != horz.glyphs[0].glyph_id
}

pub(super) fn append_shaped_buffer(
    cand: &CandidateFace,
    buffer: &harfrust::Buffer,
    effective_size_pt: f64,
    opts: &ShapingOptions,
    out: &mut ShapedRun,
) {
    let unit_to_pt = effective_size_pt / f64::from(cand.upem);
    let char_scale = opts.char_scale_pct / 100.0;

    for (info, pos) in buffer
        .glyph_infos()
        .iter()
        .zip(buffer.glyph_positions().iter())
    {
        let (x_advance_pt, y_advance_pt, x_offset_pt, y_offset_pt) = if opts.vertical {
            let base_y_adv = if pos.y_advance != 0 {
                f64::from(pos.y_advance) * unit_to_pt
            } else {
                // Fallback vertical pitch when font lacks usable `vmtx`/`vhea` advance.
                -(cand.line_metrics.0 + cand.line_metrics.1).max(effective_size_pt)
            };
            let tracking = if base_y_adv != 0.0 {
                opts.tracking_pt
            } else {
                0.0
            };
            let y_adv = base_y_adv * char_scale - tracking;
            let x_adv = f64::from(pos.x_advance) * unit_to_pt;
            let x_off = f64::from(pos.x_offset) * unit_to_pt * char_scale;
            let y_off = f64::from(pos.y_offset) * unit_to_pt;
            (x_adv, y_adv, x_off, y_off)
        } else {
            let base_x_adv = f64::from(pos.x_advance) * unit_to_pt;
            let faux_bold_extra = if cand.face.faux_bold && base_x_adv > 0.0 {
                effective_size_pt * FAUX_BOLD_EM_RATIO
            } else {
                0.0
            };
            let tracking = if pos.x_advance != 0 {
                opts.tracking_pt
            } else {
                0.0
            };
            let x_adv = (base_x_adv + faux_bold_extra) * char_scale + tracking;
            let y_adv = f64::from(pos.y_advance) * unit_to_pt;
            let x_off = f64::from(pos.x_offset) * unit_to_pt * char_scale;
            let y_off = f64::from(pos.y_offset) * unit_to_pt;
            out.width_pt += x_adv;
            (x_adv, y_adv, x_off, y_off)
        };

        out.glyphs.push(ShapedGlyph {
            glyph_id: info.glyph_id,
            cluster_utf16: info.cluster,
            x_advance_pt,
            y_advance_pt,
            x_offset_pt,
            y_offset_pt,
        });
    }
}

pub(crate) fn make_harfrust_font(
    bytes: &FontData,
    face_index: u32,
    variations: &[FontVariationCoord],
) -> Result<harfrust::Font, FontError> {
    let blob = match bytes {
        FontData::Static(slice) => harfrust::font::Blob::from(*slice),
        FontData::Owned(arc) => {
            let shared: Arc<dyn AsRef<[u8]> + Send + Sync> = Arc::new(ArcBytes(Arc::clone(arc)));
            harfrust::font::Blob::from(shared)
        }
    };
    let font = harfrust::Font::new(blob, face_index).ok_or_else(|| {
        FontError::InvalidFontData(format!(
            "failed to load harfrust font at index {face_index}"
        ))
    })?;
    if variations.is_empty() {
        return Ok(font);
    }
    let vars = variations
        .iter()
        .filter(|coord| coord.value.is_finite())
        .map(|coord| (harfrust::Tag::new(&coord.tag), coord.value));
    Ok(font.instance_builder().variations(vars).build())
}
