use super::{
    Arc, BUNDLED_FALLBACK_FAMILIES, CandidateFace, DiscoveryMode, EngineError, FontData, FontError,
    FontFallbackSpec, FontRef, FontRegistry, FontResolveQuery, FontWeight, GlyphSynthesis,
    MAX_CHAR_SCALE_PCT, MAX_FALLBACK_CHAIN, MAX_PARAGRAPH_SHAPE_BYTES, MAX_SHAPE_FONT_SIZE_PT,
    MAX_TRACKING_PT, MetadataProvider, ResolvedFace, SYMBOL_FALLBACK_FAMILIES,
    SYSTEM_ARABIC_FALLBACKS, SYSTEM_EA_FALLBACKS, SYSTEM_HANGUL_FALLBACKS, SYSTEM_HEBREW_FALLBACKS,
    SYSTEM_SYMBOL_FALLBACKS, Script, ShapedFontSpan, ShapedRun, ShapingOptions, SubRun,
    SymbolEncoding, detect_symbol_encoding, remap_symbol_char, shape_sub_run_into,
    word_line_metrics_override,
};

/// Shapes `text` deterministically using `harfrust` with symbol PUA remapping, per-codepoint
/// fallback splitting, OpenType feature control, and Word line-metric overrides.
pub fn shape_run(
    registry: &FontRegistry,
    text: &str,
    font_spec: &FontFallbackSpec<'_>,
    is_rtl: bool,
    script: Script,
    opts: &ShapingOptions,
) -> Result<ShapedRun, FontError> {
    validate_shape_inputs(text, opts)?;

    let primary_slot = font_spec.effective_slot_for_run(text, script, is_rtl);
    let primary_requested = font_spec.family_for_slot(primary_slot);
    let symbol_encoding = detect_symbol_encoding(primary_requested);
    let weight = if opts.bold {
        FontWeight::BOLD
    } else {
        FontWeight::NORMAL
    };
    let custom_families = registry.registered_custom_families();
    let fallback_tail = build_fallback_tail(registry.mode(), script, symbol_encoding);
    let family_names = build_candidate_family_names(
        registry,
        font_spec,
        primary_slot,
        &fallback_tail,
        &custom_families,
    );

    // Lazily resolve the primary candidate first; >99% of runs only need candidate 0.
    let mut primary_cand: Option<(usize, CandidateFace)> = None;
    for (idx, family) in family_names.iter().enumerate() {
        let Some(face) = registry.resolve(&FontResolveQuery {
            family,
            weight,
            italic: opts.italic,
            fallback_chain: &[],
        }) else {
            continue;
        };
        if let Some(cand) = inspect_candidate(registry, face, family, weight, opts.font_size_pt) {
            primary_cand = Some((idx, cand));
            break;
        }
    }

    let Some((first_idx, primary)) = primary_cand else {
        return Err(FontError::FontNotFound(format!(
            "no font face resolved for `{}`",
            font_spec.family_for_slot(primary_slot)
        )));
    };

    if text.is_empty() {
        return Ok(empty_shaped_run(&primary));
    }

    let remap_enc = symbol_encoding.filter(|_| !primary.is_native_symbol);

    // Fast path: check if candidate 0 covers every effective char without resolving fallback faces.
    if let Some(primary_chars) =
        try_build_single_face_chars(registry, &primary, text, remap_enc, opts.all_caps)
    {
        let mut run = ShapedRun {
            font_key: primary.face.key,
            synthesis: GlyphSynthesis {
                faux_bold: primary.face.faux_bold,
                faux_italic: primary.face.faux_italic,
            },
            is_vertical: opts.vertical,
            width_pt: 0.0,
            ascent_pt: primary.line_metrics.0,
            descent_pt: primary.line_metrics.1,
            line_gap_pt: primary.line_metrics.2,
            glyphs: Vec::with_capacity(primary_chars.len()),
            font_spans: Vec::with_capacity(1),
        };
        let sub = SubRun {
            cand_idx: 0,
            chars: primary_chars,
        };
        shape_sub_run_into(registry, &primary, &sub, is_rtl, script, opts, &mut run)?;
        let glyph_end = run.glyphs.len();
        if glyph_end > 0 {
            run.font_spans.push(ShapedFontSpan {
                glyph_start: 0,
                glyph_end,
                font_key: primary.face.key,
                synthesis: GlyphSynthesis {
                    faux_bold: primary.face.faux_bold,
                    faux_italic: primary.face.faux_italic,
                },
            });
        }
        return Ok(run);
    }

    // Fallback path: lazily resolve remaining candidate faces and split into sub-runs.
    let mut candidates = vec![primary];
    for family in &family_names[first_idx + 1..] {
        let Some(face) = registry.resolve(&FontResolveQuery {
            family,
            weight,
            italic: opts.italic,
            fallback_chain: &[],
        }) else {
            continue;
        };
        if candidates
            .iter()
            .any(|existing: &CandidateFace| existing.face.key == face.key)
        {
            continue;
        }
        if let Some(cand) = inspect_candidate(registry, face, family, weight, opts.font_size_pt) {
            candidates.push(cand);
        }
    }

    let mut sub_runs = build_sub_runs(registry, &candidates, text, remap_enc, opts.all_caps);

    let primary_idx = sub_runs.first().map_or(0, |sr| sr.cand_idx);
    let run_face = &candidates[primary_idx];
    let mut run = ShapedRun {
        font_key: run_face.face.key,
        synthesis: GlyphSynthesis {
            faux_bold: run_face.face.faux_bold,
            faux_italic: run_face.face.faux_italic,
        },
        is_vertical: opts.vertical,
        width_pt: 0.0,
        ascent_pt: run_face.line_metrics.0,
        descent_pt: run_face.line_metrics.1,
        line_gap_pt: run_face.line_metrics.2,
        glyphs: Vec::with_capacity(text.chars().count()),
        font_spans: Vec::with_capacity(sub_runs.len()),
    };

    if is_rtl && sub_runs.len() > 1 {
        sub_runs.reverse();
    }

    for sub in &sub_runs {
        let cand = &candidates[sub.cand_idx];
        run.ascent_pt = run.ascent_pt.max(cand.line_metrics.0);
        run.descent_pt = run.descent_pt.max(cand.line_metrics.1);
        run.line_gap_pt = run.line_gap_pt.max(cand.line_metrics.2);
        let glyph_start = run.glyphs.len();
        shape_sub_run_into(registry, cand, sub, is_rtl, script, opts, &mut run)?;
        let glyph_end = run.glyphs.len();
        if glyph_end > glyph_start {
            push_font_span(
                &mut run.font_spans,
                ShapedFontSpan {
                    glyph_start,
                    glyph_end,
                    font_key: cand.face.key,
                    synthesis: GlyphSynthesis {
                        faux_bold: cand.face.faux_bold,
                        faux_italic: cand.face.faux_italic,
                    },
                },
            );
        }
    }

    Ok(run)
}

fn try_build_single_face_chars(
    registry: &FontRegistry,
    primary: &CandidateFace,
    text: &str,
    remap_enc: Option<SymbolEncoding>,
    all_caps: bool,
) -> Option<Vec<(u32, char)>> {
    let (bytes, face_index) = registry.font_bytes(primary.face.key)?;
    let font_ref = FontRef::from_index(bytes.as_slice(), face_index).ok()?;
    let charmap = font_ref.charmap();

    let cap = if text.is_ascii() {
        text.len()
    } else {
        text.len() / 2
    };
    let mut chars = Vec::with_capacity(cap);
    let mut utf16_offset: u32 = 0;

    for ch in text.chars() {
        let char_utf16 = ch.len_utf16() as u32;
        if let Some(enc) = remap_enc {
            let eff_ch = remap_symbol_char(enc, ch);
            if !single_face_accepts(&charmap, eff_ch, !chars.is_empty()) {
                return None;
            }
            chars.push((utf16_offset, eff_ch));
        } else if all_caps {
            for upper in ch.to_uppercase() {
                if !single_face_accepts(&charmap, upper, !chars.is_empty()) {
                    return None;
                }
                chars.push((utf16_offset, upper));
            }
        } else {
            if !single_face_accepts(&charmap, ch, !chars.is_empty()) {
                return None;
            }
            chars.push((utf16_offset, ch));
        }
        utf16_offset = utf16_offset.saturating_add(char_utf16);
    }

    Some(chars)
}

#[inline]
fn single_face_accepts(charmap: &skrifa::charmap::Charmap<'_>, ch: char, has_prior: bool) -> bool {
    if has_prior && is_combining_or_ignorable(ch) {
        return true;
    }
    charmap.map(ch).is_some()
}

pub(super) fn push_font_span(spans: &mut Vec<ShapedFontSpan>, span: ShapedFontSpan) {
    if let Some(last) = spans.last_mut()
        && last.glyph_end == span.glyph_start
        && last.font_key == span.font_key
        && last.synthesis == span.synthesis
    {
        last.glyph_end = span.glyph_end;
        return;
    }
    spans.push(span);
}

pub(super) fn empty_shaped_run(primary: &CandidateFace) -> ShapedRun {
    ShapedRun {
        font_key: primary.face.key,
        synthesis: GlyphSynthesis {
            faux_bold: primary.face.faux_bold,
            faux_italic: primary.face.faux_italic,
        },
        is_vertical: false,
        width_pt: 0.0,
        ascent_pt: primary.line_metrics.0,
        descent_pt: primary.line_metrics.1,
        line_gap_pt: primary.line_metrics.2,
        glyphs: Vec::new(),
        font_spans: Vec::new(),
    }
}

pub(super) fn validate_shape_inputs(text: &str, opts: &ShapingOptions) -> Result<(), FontError> {
    if text.len() > MAX_PARAGRAPH_SHAPE_BYTES {
        return Err(FontError::ResourceLimitExceeded(format!(
            "paragraph shape input ({} bytes) exceeds MAX_PARAGRAPH_SHAPE_BYTES ({MAX_PARAGRAPH_SHAPE_BYTES})",
            text.len()
        )));
    }
    if !opts.font_size_pt.is_finite()
        || opts.font_size_pt < 0.0
        || opts.font_size_pt > MAX_SHAPE_FONT_SIZE_PT
    {
        return Err(FontError::Contract(EngineError::InvalidDimension(format!(
            "invalid shaping font_size_pt: {}",
            opts.font_size_pt
        ))));
    }
    if !opts.char_scale_pct.is_finite()
        || opts.char_scale_pct < 0.0
        || opts.char_scale_pct > MAX_CHAR_SCALE_PCT
    {
        return Err(FontError::Contract(EngineError::InvalidDimension(format!(
            "invalid char_scale_pct: {}",
            opts.char_scale_pct
        ))));
    }
    if !opts.tracking_pt.is_finite() || opts.tracking_pt.abs() > MAX_TRACKING_PT {
        return Err(FontError::Contract(EngineError::InvalidDimension(format!(
            "invalid tracking_pt: {}",
            opts.tracking_pt
        ))));
    }
    for coord in opts.active_variations() {
        if !coord.value.is_finite() {
            return Err(FontError::Contract(EngineError::InvalidDimension(format!(
                "invalid non-finite variation coordinate for `{}`",
                coord.tag_str()
            ))));
        }
    }
    Ok(())
}

pub(super) fn has_latin_slot(font_spec: &FontFallbackSpec<'_>) -> bool {
    font_spec
        .ascii
        .map(str::trim)
        .is_some_and(|s| !s.is_empty())
        || font_spec
            .h_ansi
            .map(str::trim)
            .is_some_and(|s| !s.is_empty())
}

pub(super) fn contains_ascii_ci(haystack: &str, needle: &str) -> bool {
    let h = haystack.as_bytes();
    let n = needle.as_bytes();
    if n.is_empty() || n.len() > h.len() {
        return false;
    }
    h.windows(n.len()).any(|w| w.eq_ignore_ascii_case(n))
}

/// Returns ordered fallback family names matching the typographic classification of `requested`.
///
/// Checks sans-serif before serif so names like `"Vestas Sans Standard"` or `"sans-serif"` do not
/// falsely match `"serif"`.
pub(crate) fn classified_fallback_families(
    requested: &str,
    mode: DiscoveryMode,
) -> &'static [&'static str] {
    const MONO_SYS: &[&str] = &["Courier New", "Consolas", "Liberation Mono"];
    const MONO_BUNDLED: &[&str] = &["Liberation Mono"];
    const SANS_SYS: &[&str] = &["Calibri", "Arial", "Carlito", "Liberation Sans"];
    const SANS_BUNDLED: &[&str] = &["Carlito", "Liberation Sans"];
    const SERIF_SYS: &[&str] = &["Times New Roman", "Cambria", "Liberation Serif", "Caladea"];
    const SERIF_BUNDLED: &[&str] = &["Liberation Serif", "Caladea"];

    const MONO_TOKENS: &[&str] = &[
        "mono",
        "courier",
        "consolas",
        "console",
        "code",
        "menlo",
        "inconsolata",
        "fixed",
        "typewriter",
    ];
    const SANS_TOKENS: &[&str] = &[
        "sans",
        "gothic",
        "grotesk",
        "grotesque",
        "helvetica",
        "arial",
        "calibri",
        "segoe",
        "tahoma",
        "verdana",
        "trebuchet",
        "roboto",
        "inter",
        "lato",
        "montserrat",
        "futura",
        "avenir",
        "frutiger",
        "myriad",
        "gill",
        "din",
        "aptos",
        "carlito",
        "selawik",
    ];
    const SERIF_TOKENS: &[&str] = &[
        "serif",
        "roman",
        "times",
        "georgia",
        "cambria",
        "garamond",
        "palatino",
        "baskerville",
        "caslon",
        "minion",
        "century",
        "didot",
        "bodoni",
        "caladea",
        "book antiqua",
        "bookman",
    ];

    if MONO_TOKENS
        .iter()
        .any(|tok| contains_ascii_ci(requested, tok))
    {
        return if mode == DiscoveryMode::BundledAndSystem {
            MONO_SYS
        } else {
            MONO_BUNDLED
        };
    }
    if SANS_TOKENS
        .iter()
        .any(|tok| contains_ascii_ci(requested, tok))
    {
        return if mode == DiscoveryMode::BundledAndSystem {
            SANS_SYS
        } else {
            SANS_BUNDLED
        };
    }
    if SERIF_TOKENS
        .iter()
        .any(|tok| contains_ascii_ci(requested, tok))
    {
        return if mode == DiscoveryMode::BundledAndSystem {
            SERIF_SYS
        } else {
            SERIF_BUNDLED
        };
    }
    &[]
}

pub(super) fn build_candidate_family_names<'a>(
    registry: &FontRegistry,
    font_spec: &FontFallbackSpec<'a>,
    primary_slot: crate::script::WordFontSlot,
    fallback_tail: &[&'a str],
    custom_families: &'a [Arc<str>],
) -> Vec<&'a str> {
    use crate::script::WordFontSlot;

    let mut family_names: Vec<&'a str> = Vec::with_capacity(MAX_FALLBACK_CHAIN);
    if matches!(primary_slot, WordFontSlot::Ascii | WordFontSlot::HighAnsi)
        && has_latin_slot(font_spec)
    {
        let latin_order = match primary_slot {
            WordFontSlot::Ascii => [font_spec.ascii, font_spec.h_ansi],
            _ => [font_spec.h_ansi, font_spec.ascii],
        };
        for cand in latin_order {
            if let Some(name) = cand.map(str::trim).filter(|s| !s.is_empty()) {
                push_unique_families(&mut family_names, &[name], MAX_FALLBACK_CHAIN);
            }
        }
        let primary_requested = font_spec.family_for_slot(primary_slot);
        let classified = classified_fallback_families(primary_requested, registry.mode());
        push_unique_families(&mut family_names, classified, MAX_FALLBACK_CHAIN);
        push_unique_families(&mut family_names, fallback_tail, MAX_FALLBACK_CHAIN);
        for cand in [font_spec.east_asia, font_spec.cs] {
            if let Some(name) = cand.map(str::trim).filter(|s| !s.is_empty()) {
                push_unique_families(&mut family_names, &[name], MAX_FALLBACK_CHAIN);
            }
        }
    } else {
        family_names = font_spec.candidate_families(primary_slot);
        push_unique_families(&mut family_names, fallback_tail, MAX_FALLBACK_CHAIN);
    }
    for custom in custom_families {
        if family_names.len() >= MAX_FALLBACK_CHAIN {
            break;
        }
        let name: &str = custom.as_ref();
        if !family_names
            .iter()
            .any(|existing| existing.eq_ignore_ascii_case(name))
        {
            family_names.push(name);
        }
    }
    family_names
}

pub(super) fn build_fallback_tail(
    mode: DiscoveryMode,
    script: Script,
    symbol_encoding: Option<SymbolEncoding>,
) -> Vec<&'static str> {
    let mut names = Vec::new();
    if mode == DiscoveryMode::BundledAndSystem {
        let sys = system_fallbacks_for(script, symbol_encoding);
        // Reserve room within MAX_FALLBACK_CHAIN for all 7 bundled metric-twin families.
        let sys_cap = MAX_FALLBACK_CHAIN.saturating_sub(BUNDLED_FALLBACK_FAMILIES.len() + 4);
        push_unique_families(&mut names, sys, sys_cap);
    }

    let bundled = if symbol_encoding.is_some() {
        SYMBOL_FALLBACK_FAMILIES
    } else {
        BUNDLED_FALLBACK_FAMILIES
    };
    push_unique_families(&mut names, bundled, MAX_FALLBACK_CHAIN);
    names
}

pub(super) fn system_fallbacks_for(
    script: Script,
    symbol_encoding: Option<SymbolEncoding>,
) -> &'static [&'static str] {
    if symbol_encoding.is_some() {
        return SYSTEM_SYMBOL_FALLBACKS;
    }
    match script {
        Script::Arabic => SYSTEM_ARABIC_FALLBACKS,
        Script::Hebrew => SYSTEM_HEBREW_FALLBACKS,
        Script::Han | Script::Hiragana | Script::Katakana => SYSTEM_EA_FALLBACKS,
        Script::Hangul => SYSTEM_HANGUL_FALLBACKS,
        Script::Common => SYSTEM_SYMBOL_FALLBACKS,
        _ => &[],
    }
}

pub(super) fn push_unique_families<'a>(dest: &mut Vec<&'a str>, extra: &[&'a str], limit: usize) {
    let effective_limit = limit.min(MAX_FALLBACK_CHAIN);
    for &name in extra {
        if dest.len() >= effective_limit {
            break;
        }
        if !dest
            .iter()
            .any(|existing| existing.eq_ignore_ascii_case(name))
        {
            dest.push(name);
        }
    }
}

pub(super) fn inspect_candidate(
    registry: &FontRegistry,
    face: ResolvedFace,
    requested_family: &str,
    weight: FontWeight,
    font_size_pt: f64,
) -> Option<CandidateFace> {
    let meta = registry.face_meta(face.key)?;
    let is_native_symbol = detect_symbol_encoding(&face.family).is_some()
        || meta.is_symbol_charmap
        || requested_family.eq_ignore_ascii_case(&face.family)
            && detect_symbol_encoding(requested_family).is_some();
    let line_metrics =
        compute_line_metrics_from_meta(meta, &face, requested_family, weight.0, font_size_pt);

    Some(CandidateFace {
        face,
        requested_family: requested_family.to_owned(),
        is_native_symbol,
        supports_smcp: meta.supports_smcp,
        upem: meta.upem,
        line_metrics,
    })
}

#[cfg(test)]
pub(crate) fn compute_line_metrics(
    font_ref: &FontRef<'_>,
    face: &ResolvedFace,
    requested_family: &str,
    weight: u16,
    font_size_pt: f64,
    upem: u16,
) -> (f64, f64, f64) {
    use skrifa::raw::TableProvider as _;

    let hhea_metrics = font_ref.hhea().ok().and_then(|hhea| {
        let asc = f64::from(hhea.ascender().to_i16());
        let desc = f64::from(hhea.descender().to_i16());
        let gap = f64::from(hhea.line_gap().to_i16());
        (asc != 0.0 || desc != 0.0).then_some((asc.max(0.0), (-desc).max(0.0), gap.max(0.0)))
    });
    let win_metrics = font_ref.os2().ok().map(|os2| {
        let win_asc = f64::from(os2.us_win_ascent());
        let win_desc = f64::from(os2.us_win_descent());
        let use_typo_metrics = (os2.fs_selection().bits() & 0x0080) != 0;
        (win_asc, win_desc, use_typo_metrics)
    });
    let meta = crate::registry::CachedFaceMeta {
        upem,
        is_symbol_charmap: false,
        supports_smcp: false,
        hhea_metrics,
        win_metrics,
    };
    compute_line_metrics_from_meta(meta, face, requested_family, weight, font_size_pt)
}

pub(crate) fn compute_line_metrics_from_meta(
    meta: crate::registry::CachedFaceMeta,
    face: &ResolvedFace,
    requested_family: &str,
    weight: u16,
    font_size_pt: f64,
) -> (f64, f64, f64) {
    if !font_size_pt.is_finite() || font_size_pt <= 0.0 || meta.upem == 0 {
        return (0.0, 0.0, 0.0);
    }

    if let Some(ov) = face
        .metric_scale_to_requested
        .or_else(|| word_line_metrics_override(requested_family, weight))
        .or_else(|| word_line_metrics_override(&face.family, weight))
    {
        return (
            ov.ascent_ratio * font_size_pt,
            ov.descent_ratio * font_size_pt,
            ov.line_gap_ratio * font_size_pt,
        );
    }

    let scale = font_size_pt / f64::from(meta.upem);

    // When OS/2 USE_TYPO_METRICS (bit 7) is clear, Word/Windows GDI positions baselines
    // using usWinAscent/usWinDescent rather than hhea ascender (notably Calibri's large hhea lineGap).
    if let Some((win_asc, win_desc, use_typo_metrics)) = meta.win_metrics
        && !use_typo_metrics
        && (win_asc > 0.0 || win_desc > 0.0)
    {
        let win_total = win_asc + win_desc;
        let ext_gap = meta.hhea_metrics.map_or(0.0, |(h_asc, h_desc, h_gap)| {
            (h_asc + h_desc + h_gap - win_total).max(0.0)
        });
        return (win_asc * scale, win_desc * scale, ext_gap * scale);
    }

    if let Some((asc, desc, gap)) = meta.hhea_metrics {
        return (asc * scale, desc * scale, gap * scale);
    }

    if let Some((win_asc, win_desc, _)) = meta.win_metrics {
        return ((win_asc * scale).max(0.0), (win_desc * scale).max(0.0), 0.0);
    }

    (font_size_pt * 0.8, font_size_pt * 0.2, 0.0)
}

pub(super) fn push_sub_run_char(
    charmaps: &[Option<skrifa::charmap::Charmap<'_>>],
    sub_runs: &mut Vec<SubRun>,
    utf16_offset: u32,
    eff_ch: char,
) {
    let current_idx = sub_runs.last().map(|sr| sr.cand_idx);
    let cand_idx = select_candidate_for_char(charmaps, eff_ch, current_idx);

    if let Some(last) = sub_runs.last_mut()
        && last.cand_idx == cand_idx
    {
        last.chars.push((utf16_offset, eff_ch));
    } else {
        sub_runs.push(SubRun {
            cand_idx,
            chars: vec![(utf16_offset, eff_ch)],
        });
    }
}

pub(super) fn build_sub_runs(
    registry: &FontRegistry,
    candidates: &[CandidateFace],
    text: &str,
    remap_enc: Option<SymbolEncoding>,
    all_caps: bool,
) -> Vec<SubRun> {
    let loaded: Vec<Option<(FontData, u32)>> = candidates
        .iter()
        .map(|cand| registry.font_bytes(cand.face.key))
        .collect();
    let charmaps: Vec<Option<skrifa::charmap::Charmap<'_>>> = loaded
        .iter()
        .map(|entry| {
            let (bytes, face_index) = entry.as_ref()?;
            let font_ref = FontRef::from_index(bytes.as_slice(), *face_index).ok()?;
            Some(font_ref.charmap())
        })
        .collect();

    let mut sub_runs: Vec<SubRun> = Vec::new();
    let mut utf16_offset: u32 = 0;

    for ch in text.chars() {
        let char_utf16 = ch.len_utf16() as u32;
        if let Some(enc) = remap_enc {
            let eff_ch = remap_symbol_char(enc, ch);
            push_sub_run_char(&charmaps, &mut sub_runs, utf16_offset, eff_ch);
        } else if all_caps {
            for upper in ch.to_uppercase() {
                push_sub_run_char(&charmaps, &mut sub_runs, utf16_offset, upper);
            }
        } else {
            push_sub_run_char(&charmaps, &mut sub_runs, utf16_offset, ch);
        }
        utf16_offset = utf16_offset.saturating_add(char_utf16);
    }

    sub_runs
}

pub(super) fn select_candidate_for_char(
    charmaps: &[Option<skrifa::charmap::Charmap<'_>>],
    ch: char,
    current_idx: Option<usize>,
) -> usize {
    if is_combining_or_ignorable(ch)
        && let Some(idx) = current_idx
    {
        return idx;
    }

    if let Some(idx) = current_idx
        && charmaps
            .get(idx)
            .and_then(Option::as_ref)
            .is_some_and(|cm| cm.map(ch).is_some())
    {
        return idx;
    }

    for (idx, cm) in charmaps.iter().enumerate() {
        if cm.as_ref().is_some_and(|m| m.map(ch).is_some()) {
            return idx;
        }
    }

    current_idx.unwrap_or(0)
}

pub(super) fn is_combining_or_ignorable(ch: char) -> bool {
    crate::script::char_script(ch) == Script::Inherited
        || matches!(
            ch,
            '\u{200B}'..='\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}'
        )
}
