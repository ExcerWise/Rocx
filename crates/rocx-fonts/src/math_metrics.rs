use std::sync::Arc;

use skrifa::instance::{LocationRef, Size};
use skrifa::raw::TableProvider;
use skrifa::raw::tables::math::{Math, MathConstants, PartFlags, StretchAxis};
use skrifa::{FontRef, GlyphId, MetadataProvider};

use crate::registry::{FontKey, FontRegistry, FontResolveQuery, FontWeight};
use crate::script::FontFallbackSpec;

/// Maximum `MathGlyphVariantRecord`s scanned per construction table.
pub const MAX_MATH_VARIANT_RECORDS: usize = 64;
/// Maximum raw `GlyphPartRecord`s inspected per `GlyphAssembly` table.
pub const MAX_MATH_ASSEMBLY_PARTS: usize = 64;
/// Maximum number of extender repetitions considered during piecewise assembly.
pub const MAX_MATH_ASSEMBLY_EXTENDER_REPEATS: usize = 256;
/// Maximum total emitted parts in an assembled glyph.
pub const MAX_MATH_ASSEMBLED_PARTS: usize = 512;

const MATH_FALLBACK_FAMILIES: &[&str] = &[
    "Cambria Math",
    "STIX Two Math",
    "Latin Modern Math",
    "DejaVu Math TeX Gyre",
    "Asana Math",
    "Libertinus Math",
];

/// Extension axis for stretchable math glyphs.
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MathStretchAxis {
    Vertical = 0,
    Horizontal = 1,
}

impl From<MathStretchAxis> for StretchAxis {
    fn from(axis: MathStretchAxis) -> Self {
        match axis {
            MathStretchAxis::Vertical => Self::Vertical,
            MathStretchAxis::Horizontal => Self::Horizontal,
        }
    }
}

/// Cached design-unit OpenType `MATH` constants for a single [`FontKey`].
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct CachedMathConstants {
    pub units_per_em: u16,
    pub script_percent_scale_down: i16,
    pub script_script_percent_scale_down: i16,
    pub delimited_sub_formula_min_height: u16,
    pub display_operator_min_height: u16,
    pub math_leading: i32,
    pub axis_height: i32,
    pub accent_base_height: i32,
    pub flattened_accent_base_height: i32,
    pub subscript_shift_down: i32,
    pub subscript_top_max: i32,
    pub subscript_baseline_drop_min: i32,
    pub superscript_shift_up: i32,
    pub superscript_shift_up_cramped: i32,
    pub superscript_bottom_min: i32,
    pub superscript_baseline_drop_max: i32,
    pub sub_superscript_gap_min: i32,
    pub superscript_bottom_max_with_subscript: i32,
    pub space_after_script: i32,
    pub upper_limit_gap_min: i32,
    pub upper_limit_baseline_rise_min: i32,
    pub lower_limit_gap_min: i32,
    pub lower_limit_baseline_drop_min: i32,
    pub stack_top_shift_up: i32,
    pub stack_top_display_style_shift_up: i32,
    pub stack_bottom_shift_down: i32,
    pub stack_bottom_display_style_shift_down: i32,
    pub stack_gap_min: i32,
    pub stack_display_style_gap_min: i32,
    pub fraction_numerator_shift_up: i32,
    pub fraction_numerator_display_style_shift_up: i32,
    pub fraction_denominator_shift_down: i32,
    pub fraction_denominator_display_style_shift_down: i32,
    pub fraction_numerator_gap_min: i32,
    pub fraction_num_display_style_gap_min: i32,
    pub fraction_rule_thickness: i32,
    pub fraction_denominator_gap_min: i32,
    pub fraction_denom_display_style_gap_min: i32,
    pub skewed_fraction_horizontal_gap: i32,
    pub skewed_fraction_vertical_gap: i32,
    pub overbar_vertical_gap: i32,
    pub overbar_rule_thickness: i32,
    pub overbar_extra_ascender: i32,
    pub underbar_vertical_gap: i32,
    pub underbar_rule_thickness: i32,
    pub underbar_extra_descender: i32,
    pub radical_vertical_gap: i32,
    pub radical_display_style_vertical_gap: i32,
    pub radical_rule_thickness: i32,
    pub radical_extra_ascender: i32,
    pub radical_kern_before_degree: i32,
    pub radical_kern_after_degree: i32,
    pub radical_degree_bottom_raise_percent: i16,
}

/// Scaled OpenType `MATH` typography constants in typographic points (`pt`),
/// with deterministic heuristic fallbacks when a font has no `MATH` table.
#[derive(Debug, Clone, PartialEq)]
pub struct MathFontMetrics {
    pub has_math_table: bool,
    pub font_key: Option<FontKey>,
    pub size_pt: f64,
    pub axis_height_pt: f64,
    pub math_leading_pt: f64,
    pub accent_base_height_pt: f64,
    pub flattened_accent_base_height_pt: f64,
    pub subscript_shift_down_pt: f64,
    pub subscript_top_max_pt: f64,
    pub subscript_baseline_drop_min_pt: f64,
    pub superscript_shift_up_pt: f64,
    pub superscript_shift_up_cramped_pt: f64,
    pub superscript_bottom_min_pt: f64,
    pub superscript_baseline_drop_max_pt: f64,
    pub sub_superscript_gap_min_pt: f64,
    pub superscript_bottom_max_with_subscript_pt: f64,
    pub space_after_script_pt: f64,
    pub upper_limit_gap_min_pt: f64,
    pub upper_limit_baseline_rise_min_pt: f64,
    pub lower_limit_gap_min_pt: f64,
    pub lower_limit_baseline_drop_min_pt: f64,
    pub stack_top_shift_up_pt: f64,
    pub stack_top_display_style_shift_up_pt: f64,
    pub stack_bottom_shift_down_pt: f64,
    pub stack_bottom_display_style_shift_down_pt: f64,
    pub stack_gap_min_pt: f64,
    pub stack_display_style_gap_min_pt: f64,
    pub fraction_numerator_shift_up_pt: f64,
    pub fraction_numerator_display_style_shift_up_pt: f64,
    pub fraction_denominator_shift_down_pt: f64,
    pub fraction_denominator_display_style_shift_down_pt: f64,
    pub fraction_numerator_gap_min_pt: f64,
    pub fraction_num_display_style_gap_min_pt: f64,
    pub fraction_rule_thickness_pt: f64,
    pub fraction_denominator_gap_min_pt: f64,
    pub fraction_denom_display_style_gap_min_pt: f64,
    pub skewed_fraction_horizontal_gap_pt: f64,
    pub skewed_fraction_vertical_gap_pt: f64,
    pub overbar_vertical_gap_pt: f64,
    pub overbar_rule_thickness_pt: f64,
    pub overbar_extra_ascender_pt: f64,
    pub underbar_vertical_gap_pt: f64,
    pub underbar_rule_thickness_pt: f64,
    pub underbar_extra_descender_pt: f64,
    pub radical_vertical_gap_pt: f64,
    pub radical_display_style_vertical_gap_pt: f64,
    pub radical_rule_thickness_pt: f64,
    pub radical_extra_ascender_pt: f64,
    pub radical_kern_before_degree_pt: f64,
    pub radical_kern_after_degree_pt: f64,
    pub radical_degree_bottom_raise_percent: f64,
    pub script_percent_scale_down: f64,
    pub script_script_percent_scale_down: f64,
    pub delimited_sub_formula_min_height_pt: f64,
    pub display_operator_min_height_pt: f64,
}

impl MathFontMetrics {
    /// Returns deterministic Word/TeX-calibrated heuristic math constants for `size_pt`.
    #[must_use]
    pub fn heuristic(size_pt: f64) -> Self {
        let em = if size_pt.is_finite() && size_pt > 0.0 {
            size_pt
        } else {
            0.0
        };
        let rule_t = if em > 0.0 { (0.055 * em).max(0.6) } else { 0.0 };
        Self {
            has_math_table: false,
            font_key: None,
            size_pt: em,
            axis_height_pt: 0.26 * em,
            math_leading_pt: 0.20 * em,
            accent_base_height_pt: 0.48 * em,
            flattened_accent_base_height_pt: 0.65 * em,
            subscript_shift_down_pt: 0.25 * em,
            subscript_top_max_pt: 0.40 * em,
            subscript_baseline_drop_min_pt: 0.10 * em,
            superscript_shift_up_pt: 0.42 * em,
            superscript_shift_up_cramped_pt: 0.34 * em,
            superscript_bottom_min_pt: 0.14 * em,
            superscript_baseline_drop_max_pt: 0.25 * em,
            sub_superscript_gap_min_pt: 0.10 * em,
            superscript_bottom_max_with_subscript_pt: 0.38 * em,
            space_after_script_pt: 0.05 * em,
            upper_limit_gap_min_pt: 0.12 * em,
            upper_limit_baseline_rise_min_pt: 0.20 * em,
            lower_limit_gap_min_pt: 0.12 * em,
            lower_limit_baseline_drop_min_pt: 0.25 * em,
            stack_top_shift_up_pt: 0.44 * em,
            stack_top_display_style_shift_up_pt: 0.62 * em,
            stack_bottom_shift_down_pt: 0.36 * em,
            stack_bottom_display_style_shift_down_pt: 0.54 * em,
            stack_gap_min_pt: 0.14 * em,
            stack_display_style_gap_min_pt: 0.22 * em,
            fraction_numerator_shift_up_pt: 0.42 * em,
            fraction_numerator_display_style_shift_up_pt: 0.64 * em,
            fraction_denominator_shift_down_pt: 0.36 * em,
            fraction_denominator_display_style_shift_down_pt: 0.56 * em,
            fraction_numerator_gap_min_pt: 0.10 * em,
            fraction_num_display_style_gap_min_pt: 0.14 * em,
            fraction_rule_thickness_pt: rule_t,
            fraction_denominator_gap_min_pt: 0.10 * em,
            fraction_denom_display_style_gap_min_pt: 0.14 * em,
            skewed_fraction_horizontal_gap_pt: 0.22 * em,
            skewed_fraction_vertical_gap_pt: 0.12 * em,
            overbar_vertical_gap_pt: 0.14 * em,
            overbar_rule_thickness_pt: rule_t,
            overbar_extra_ascender_pt: 0.05 * em,
            underbar_vertical_gap_pt: 0.14 * em,
            underbar_rule_thickness_pt: rule_t,
            underbar_extra_descender_pt: 0.05 * em,
            radical_vertical_gap_pt: 0.16 * em,
            radical_display_style_vertical_gap_pt: 0.18 * em,
            radical_rule_thickness_pt: rule_t,
            radical_extra_ascender_pt: 0.08 * em,
            radical_kern_before_degree_pt: 0.15 * em,
            radical_kern_after_degree_pt: -0.25 * em,
            radical_degree_bottom_raise_percent: 0.60,
            script_percent_scale_down: 0.70,
            script_script_percent_scale_down: 0.55,
            delimited_sub_formula_min_height_pt: 1.35 * em,
            display_operator_min_height_pt: 1.45 * em,
        }
    }

    fn from_cached(key: FontKey, cached: &CachedMathConstants, size_pt: f64) -> Self {
        if !size_pt.is_finite() || size_pt <= 0.0 || cached.units_per_em == 0 {
            let mut empty = Self::heuristic(0.0);
            empty.font_key = Some(key);
            return empty;
        }
        let scale = size_pt / f64::from(cached.units_per_em);
        let s = |v: i32| f64::from(v) * scale;
        let su = |v: u16| f64::from(v) * scale;
        let script_pct = clamp_scale_percent(cached.script_percent_scale_down, 0.70);
        let script_script_pct = clamp_scale_percent(cached.script_script_percent_scale_down, 0.55);
        let rad_raise = if (1..=100).contains(&cached.radical_degree_bottom_raise_percent) {
            f64::from(cached.radical_degree_bottom_raise_percent) / 100.0
        } else {
            0.60
        };
        Self {
            has_math_table: true,
            font_key: Some(key),
            size_pt,
            axis_height_pt: s(cached.axis_height),
            math_leading_pt: s(cached.math_leading),
            accent_base_height_pt: s(cached.accent_base_height),
            flattened_accent_base_height_pt: s(cached.flattened_accent_base_height),
            subscript_shift_down_pt: s(cached.subscript_shift_down),
            subscript_top_max_pt: s(cached.subscript_top_max),
            subscript_baseline_drop_min_pt: s(cached.subscript_baseline_drop_min),
            superscript_shift_up_pt: s(cached.superscript_shift_up),
            superscript_shift_up_cramped_pt: s(cached.superscript_shift_up_cramped),
            superscript_bottom_min_pt: s(cached.superscript_bottom_min),
            superscript_baseline_drop_max_pt: s(cached.superscript_baseline_drop_max),
            sub_superscript_gap_min_pt: s(cached.sub_superscript_gap_min),
            superscript_bottom_max_with_subscript_pt: s(
                cached.superscript_bottom_max_with_subscript
            ),
            space_after_script_pt: s(cached.space_after_script),
            upper_limit_gap_min_pt: s(cached.upper_limit_gap_min),
            upper_limit_baseline_rise_min_pt: s(cached.upper_limit_baseline_rise_min),
            lower_limit_gap_min_pt: s(cached.lower_limit_gap_min),
            lower_limit_baseline_drop_min_pt: s(cached.lower_limit_baseline_drop_min),
            stack_top_shift_up_pt: s(cached.stack_top_shift_up),
            stack_top_display_style_shift_up_pt: s(cached.stack_top_display_style_shift_up),
            stack_bottom_shift_down_pt: s(cached.stack_bottom_shift_down),
            stack_bottom_display_style_shift_down_pt: s(
                cached.stack_bottom_display_style_shift_down
            ),
            stack_gap_min_pt: s(cached.stack_gap_min),
            stack_display_style_gap_min_pt: s(cached.stack_display_style_gap_min),
            fraction_numerator_shift_up_pt: s(cached.fraction_numerator_shift_up),
            fraction_numerator_display_style_shift_up_pt: s(
                cached.fraction_numerator_display_style_shift_up
            ),
            fraction_denominator_shift_down_pt: s(cached.fraction_denominator_shift_down),
            fraction_denominator_display_style_shift_down_pt: s(
                cached.fraction_denominator_display_style_shift_down
            ),
            fraction_numerator_gap_min_pt: s(cached.fraction_numerator_gap_min),
            fraction_num_display_style_gap_min_pt: s(cached.fraction_num_display_style_gap_min),
            fraction_rule_thickness_pt: s(cached.fraction_rule_thickness).max(0.4),
            fraction_denominator_gap_min_pt: s(cached.fraction_denominator_gap_min),
            fraction_denom_display_style_gap_min_pt: s(cached.fraction_denom_display_style_gap_min),
            skewed_fraction_horizontal_gap_pt: s(cached.skewed_fraction_horizontal_gap),
            skewed_fraction_vertical_gap_pt: s(cached.skewed_fraction_vertical_gap),
            overbar_vertical_gap_pt: s(cached.overbar_vertical_gap),
            overbar_rule_thickness_pt: s(cached.overbar_rule_thickness).max(0.4),
            overbar_extra_ascender_pt: s(cached.overbar_extra_ascender),
            underbar_vertical_gap_pt: s(cached.underbar_vertical_gap),
            underbar_rule_thickness_pt: s(cached.underbar_rule_thickness).max(0.4),
            underbar_extra_descender_pt: s(cached.underbar_extra_descender),
            radical_vertical_gap_pt: s(cached.radical_vertical_gap),
            radical_display_style_vertical_gap_pt: s(cached.radical_display_style_vertical_gap),
            radical_rule_thickness_pt: s(cached.radical_rule_thickness).max(0.4),
            radical_extra_ascender_pt: s(cached.radical_extra_ascender),
            radical_kern_before_degree_pt: s(cached.radical_kern_before_degree),
            radical_kern_after_degree_pt: s(cached.radical_kern_after_degree),
            radical_degree_bottom_raise_percent: rad_raise,
            script_percent_scale_down: script_pct,
            script_script_percent_scale_down: script_script_pct,
            delimited_sub_formula_min_height_pt: su(cached.delimited_sub_formula_min_height)
                .max(1.1 * size_pt),
            display_operator_min_height_pt: su(cached.display_operator_min_height)
                .max(1.2 * size_pt),
        }
    }
}

fn clamp_scale_percent(raw_pct: i16, default_ratio: f64) -> f64 {
    if raw_pct <= 0 {
        default_ratio
    } else {
        (f64::from(raw_pct) / 100.0).clamp(0.30, 0.95)
    }
}

/// Single positioned part within a piecewise OpenType `MATH` glyph assembly.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MathGlyphPartPlacement {
    pub glyph_id: u32,
    pub offset_pt: f64,
    pub full_advance_pt: f64,
    pub advance_width_pt: f64,
}

/// Piecewise assembled glyph constructed from `MATH` `GlyphAssembly` part records.
#[derive(Debug, Clone, PartialEq)]
pub struct MathGlyphAssembly {
    pub font_key: FontKey,
    pub axis: MathStretchAxis,
    pub parts: Vec<MathGlyphPartPlacement>,
    pub total_advance_pt: f64,
    pub cross_advance_pt: f64,
    pub italics_correction_pt: f64,
}

/// Result of stretching a math delimiter, radical, or large operator via OpenType `MATH`.
#[derive(Debug, Clone, PartialEq)]
pub enum MathStretchedGlyph {
    Variant {
        font_key: FontKey,
        glyph_id: u32,
        advance_pt: f64,
        advance_width_pt: f64,
        italics_correction_pt: f64,
    },
    Assembly(MathGlyphAssembly),
}

#[derive(Debug, Clone, Copy)]
struct RawAssemblyPart {
    glyph_id: u32,
    start_connector_pt: f64,
    end_connector_pt: f64,
    full_advance_pt: f64,
    advance_width_pt: f64,
    is_extender: bool,
}

impl FontRegistry {
    /// Extracts scaled OpenType `MATH` table constants for `key` at `size_pt`, or returns
    /// [`MathFontMetrics::heuristic`] when `key` lacks a valid `MATH` table.
    #[must_use]
    pub fn math_metrics_for_face(&self, key: FontKey, size_pt: f64) -> MathFontMetrics {
        if let Some(cached) = self.cached_math_constants(key) {
            MathFontMetrics::from_cached(key, &cached, size_pt)
        } else {
            MathFontMetrics::heuristic(size_pt)
        }
    }

    /// Resolves the best available math face for `font_spec` and returns its scaled
    /// OpenType `MATH` constants (or heuristic fallback if no resolved face carries `MATH`).
    #[must_use]
    pub fn math_metrics_for_spec(
        &self,
        font_spec: &FontFallbackSpec<'_>,
        size_pt: f64,
    ) -> MathFontMetrics {
        for cand in candidate_math_families(font_spec) {
            if let Some(resolved) = self.resolve(&FontResolveQuery {
                family: cand,
                weight: FontWeight::NORMAL,
                italic: false,
                fallback_chain: &[],
            }) && let Some(cached) = self.cached_math_constants(resolved.key)
            {
                return MathFontMetrics::from_cached(resolved.key, &cached, size_pt);
            }
        }
        MathFontMetrics::heuristic(size_pt)
    }

    /// Looks up an OpenType `MATH` size variant or piecewise `GlyphAssembly` for `ch` along `axis`.
    #[must_use]
    pub fn stretch_math_glyph(
        &self,
        key: FontKey,
        ch: char,
        axis: MathStretchAxis,
        size_pt: f64,
        target_extent_pt: f64,
    ) -> Option<MathStretchedGlyph> {
        if !size_pt.is_finite() || size_pt <= 0.0 || !target_extent_pt.is_finite() {
            return None;
        }
        let (bytes, face_index) = self.font_bytes(key)?;
        let font_ref = FontRef::from_index(bytes.as_slice(), face_index).ok()?;
        let upem = font_ref.head().ok()?.units_per_em();
        if upem == 0 {
            return None;
        }
        let math = font_ref.math().ok()?;
        let variants = math.math_variants().ok()?;
        let base_gid = font_ref.charmap().map(ch)?;
        let construction = variants.glyph_construction(base_gid, axis.into())?;
        let scale = size_pt / f64::from(upem);
        let metrics = font_ref.glyph_metrics(Size::new(size_pt as f32), LocationRef::default());

        let mut best_fallback_variant: Option<(u32, f64)> = None;
        for rec in construction
            .math_glyph_variant_records()
            .iter()
            .take(MAX_MATH_VARIANT_RECORDS)
        {
            let gid = u32::from(rec.variant_glyph().to_u16());
            let adv = f64::from(rec.advance_measurement().to_u16()) * scale;
            if adv >= target_extent_pt {
                let adv_w = f64::from(metrics.advance_width(GlyphId::new(gid)).unwrap_or(0.0));
                let ic = math_italic_correction_from_table(&math, GlyphId::new(gid), scale);
                return Some(MathStretchedGlyph::Variant {
                    font_key: key,
                    glyph_id: gid,
                    advance_pt: adv,
                    advance_width_pt: adv_w,
                    italics_correction_pt: ic,
                });
            }
            if best_fallback_variant.is_none_or(|(_, prev)| adv > prev) {
                best_fallback_variant = Some((gid, adv));
            }
        }

        if let Some(Ok(assembly)) = construction.glyph_assembly()
            && let Some(assembled) = assemble_math_glyph(
                key,
                axis,
                &assembly,
                f64::from(variants.min_connector_overlap().to_u16()) * scale,
                scale,
                target_extent_pt,
                &metrics,
            )
        {
            return Some(MathStretchedGlyph::Assembly(assembled));
        }

        if let Some((gid, adv)) = best_fallback_variant
            && adv > 0.0
            && adv >= 0.85 * target_extent_pt
        {
            let adv_w = f64::from(metrics.advance_width(GlyphId::new(gid)).unwrap_or(0.0));
            let ic = math_italic_correction_from_table(&math, GlyphId::new(gid), scale);
            return Some(MathStretchedGlyph::Variant {
                font_key: key,
                glyph_id: gid,
                advance_pt: adv,
                advance_width_pt: adv_w,
                italics_correction_pt: ic,
            });
        }

        None
    }

    /// Returns the OpenType `MATH` italics correction for `glyph_id` in points, or `0.0`.
    #[must_use]
    pub fn math_glyph_italic_correction(&self, key: FontKey, glyph_id: u32, size_pt: f64) -> f64 {
        if !size_pt.is_finite() || size_pt <= 0.0 {
            return 0.0;
        }
        let Some((bytes, face_index)) = self.font_bytes(key) else {
            return 0.0;
        };
        let Ok(font_ref) = FontRef::from_index(bytes.as_slice(), face_index) else {
            return 0.0;
        };
        let Ok(head) = font_ref.head() else {
            return 0.0;
        };
        let upem = head.units_per_em();
        if upem == 0 {
            return 0.0;
        }
        let Ok(math) = font_ref.math() else {
            return 0.0;
        };
        math_italic_correction_from_table(&math, GlyphId::new(glyph_id), size_pt / f64::from(upem))
    }

    /// Returns the OpenType `MATH` horizontal top-accent anchor for `glyph_id` in points.
    #[must_use]
    pub fn math_glyph_top_accent_attachment(
        &self,
        key: FontKey,
        glyph_id: u32,
        size_pt: f64,
    ) -> Option<f64> {
        if !size_pt.is_finite() || size_pt <= 0.0 {
            return None;
        }
        let (bytes, face_index) = self.font_bytes(key)?;
        let font_ref = FontRef::from_index(bytes.as_slice(), face_index).ok()?;
        let upem = font_ref.head().ok()?.units_per_em();
        if upem == 0 {
            return None;
        }
        let math = font_ref.math().ok()?;
        let info = math.math_glyph_info().ok()?;
        let attach = info.math_top_accent_attachment()?.ok()?;
        let raw = attach.attachment(GlyphId::new(glyph_id))?;
        Some(f64::from(raw) * (size_pt / f64::from(upem)))
    }

    /// Returns whether `glyph_id` is marked as an extended shape in `MathGlyphInfo`.
    #[must_use]
    pub fn math_glyph_is_extended_shape(&self, key: FontKey, glyph_id: u32) -> bool {
        let Some((bytes, face_index)) = self.font_bytes(key) else {
            return false;
        };
        let Ok(font_ref) = FontRef::from_index(bytes.as_slice(), face_index) else {
            return false;
        };
        let Ok(math) = font_ref.math() else {
            return false;
        };
        let Ok(info) = math.math_glyph_info() else {
            return false;
        };
        info.is_extended_shape(GlyphId::new(glyph_id))
    }

    pub(crate) fn cached_math_constants(&self, key: FontKey) -> Option<Arc<CachedMathConstants>> {
        if let Ok(guard) = self.math_cache.read()
            && let Some(cached) = guard.get(&key)
        {
            return cached.clone();
        }
        let parsed = self.parse_math_constants(key).map(Arc::new);
        if let Ok(mut guard) = self.math_cache.write()
            && guard.len() < crate::limits::MAX_REGISTERED_FACES
        {
            guard.insert(key, parsed.clone());
        }
        parsed
    }

    fn parse_math_constants(&self, key: FontKey) -> Option<CachedMathConstants> {
        let (bytes, face_index) = self.font_bytes(key)?;
        let font_ref = FontRef::from_index(bytes.as_slice(), face_index).ok()?;
        let upem = font_ref.head().ok()?.units_per_em();
        if upem == 0 {
            return None;
        }
        let math = font_ref.math().ok()?;
        let constants = math.math_constants().ok()?;
        let swapped = math.has_swapped_min_heights();
        Some(extract_cached_constants(&constants, upem, swapped))
    }
}

fn candidate_math_families<'a>(spec: &'a FontFallbackSpec<'a>) -> Vec<&'a str> {
    let mut out = Vec::with_capacity(10);
    for cand in [spec.ascii, spec.h_ansi, spec.cs, spec.east_asia, spec.hint]
        .into_iter()
        .flatten()
        .chain(MATH_FALLBACK_FAMILIES.iter().copied())
    {
        if !cand.trim().is_empty()
            && !out
                .iter()
                .any(|existing: &&str| existing.eq_ignore_ascii_case(cand))
        {
            out.push(cand);
        }
    }
    out
}

fn math_italic_correction_from_table(math: &Math<'_>, glyph_id: GlyphId, scale: f64) -> f64 {
    let Ok(info) = math.math_glyph_info() else {
        return 0.0;
    };
    let Some(Ok(ic_table)) = info.math_italics_correction_info() else {
        return 0.0;
    };
    ic_table
        .correction(glyph_id)
        .map_or(0.0, |v| (f64::from(v) * scale).max(0.0))
}

fn val_i32(rec: &skrifa::raw::tables::math::MathValueRecord) -> i32 {
    i32::from(rec.value().to_i16())
}

fn extract_cached_constants(
    c: &MathConstants<'_>,
    units_per_em: u16,
    swapped_min_heights: bool,
) -> CachedMathConstants {
    let raw_delim_min = c.delimited_sub_formula_min_height().to_u16();
    let raw_disp_min = c.display_operator_min_height().to_u16();
    let (delimited_sub_formula_min_height, display_operator_min_height) = if swapped_min_heights {
        (raw_disp_min, raw_delim_min)
    } else {
        (raw_delim_min, raw_disp_min)
    };
    CachedMathConstants {
        units_per_em,
        script_percent_scale_down: c.script_percent_scale_down(),
        script_script_percent_scale_down: c.script_script_percent_scale_down(),
        delimited_sub_formula_min_height,
        display_operator_min_height,
        math_leading: val_i32(c.math_leading()),
        axis_height: val_i32(c.axis_height()),
        accent_base_height: val_i32(c.accent_base_height()),
        flattened_accent_base_height: val_i32(c.flattened_accent_base_height()),
        subscript_shift_down: val_i32(c.subscript_shift_down()),
        subscript_top_max: val_i32(c.subscript_top_max()),
        subscript_baseline_drop_min: val_i32(c.subscript_baseline_drop_min()),
        superscript_shift_up: val_i32(c.superscript_shift_up()),
        superscript_shift_up_cramped: val_i32(c.superscript_shift_up_cramped()),
        superscript_bottom_min: val_i32(c.superscript_bottom_min()),
        superscript_baseline_drop_max: val_i32(c.superscript_baseline_drop_max()),
        sub_superscript_gap_min: val_i32(c.sub_superscript_gap_min()),
        superscript_bottom_max_with_subscript: val_i32(c.superscript_bottom_max_with_subscript()),
        space_after_script: val_i32(c.space_after_script()),
        upper_limit_gap_min: val_i32(c.upper_limit_gap_min()),
        upper_limit_baseline_rise_min: val_i32(c.upper_limit_baseline_rise_min()),
        lower_limit_gap_min: val_i32(c.lower_limit_gap_min()),
        lower_limit_baseline_drop_min: val_i32(c.lower_limit_baseline_drop_min()),
        stack_top_shift_up: val_i32(c.stack_top_shift_up()),
        stack_top_display_style_shift_up: val_i32(c.stack_top_display_style_shift_up()),
        stack_bottom_shift_down: val_i32(c.stack_bottom_shift_down()),
        stack_bottom_display_style_shift_down: val_i32(c.stack_bottom_display_style_shift_down()),
        stack_gap_min: val_i32(c.stack_gap_min()),
        stack_display_style_gap_min: val_i32(c.stack_display_style_gap_min()),
        fraction_numerator_shift_up: val_i32(c.fraction_numerator_shift_up()),
        fraction_numerator_display_style_shift_up: val_i32(
            c.fraction_numerator_display_style_shift_up(),
        ),
        fraction_denominator_shift_down: val_i32(c.fraction_denominator_shift_down()),
        fraction_denominator_display_style_shift_down: val_i32(
            c.fraction_denominator_display_style_shift_down(),
        ),
        fraction_numerator_gap_min: val_i32(c.fraction_numerator_gap_min()),
        fraction_num_display_style_gap_min: val_i32(c.fraction_num_display_style_gap_min()),
        fraction_rule_thickness: val_i32(c.fraction_rule_thickness()),
        fraction_denominator_gap_min: val_i32(c.fraction_denominator_gap_min()),
        fraction_denom_display_style_gap_min: val_i32(c.fraction_denom_display_style_gap_min()),
        skewed_fraction_horizontal_gap: val_i32(c.skewed_fraction_horizontal_gap()),
        skewed_fraction_vertical_gap: val_i32(c.skewed_fraction_vertical_gap()),
        overbar_vertical_gap: val_i32(c.overbar_vertical_gap()),
        overbar_rule_thickness: val_i32(c.overbar_rule_thickness()),
        overbar_extra_ascender: val_i32(c.overbar_extra_ascender()),
        underbar_vertical_gap: val_i32(c.underbar_vertical_gap()),
        underbar_rule_thickness: val_i32(c.underbar_rule_thickness()),
        underbar_extra_descender: val_i32(c.underbar_extra_descender()),
        radical_vertical_gap: val_i32(c.radical_vertical_gap()),
        radical_display_style_vertical_gap: val_i32(c.radical_display_style_vertical_gap()),
        radical_rule_thickness: val_i32(c.radical_rule_thickness()),
        radical_extra_ascender: val_i32(c.radical_extra_ascender()),
        radical_kern_before_degree: val_i32(c.radical_kern_before_degree()),
        radical_kern_after_degree: val_i32(c.radical_kern_after_degree()),
        radical_degree_bottom_raise_percent: c.radical_degree_bottom_raise_percent(),
    }
}

fn assemble_math_glyph(
    font_key: FontKey,
    axis: MathStretchAxis,
    assembly: &skrifa::raw::tables::math::GlyphAssembly<'_>,
    min_overlap_pt: f64,
    scale: f64,
    target_extent_pt: f64,
    glyph_metrics: &skrifa::metrics::GlyphMetrics<'_>,
) -> Option<MathGlyphAssembly> {
    let raw_records = assembly.part_records();
    if raw_records.is_empty() || raw_records.len() > MAX_MATH_ASSEMBLY_PARTS {
        return None;
    }
    let parts: Vec<RawAssemblyPart> = raw_records
        .iter()
        .map(|p| {
            let gid = u32::from(p.glyph_id().to_u16());
            RawAssemblyPart {
                glyph_id: gid,
                start_connector_pt: f64::from(p.start_connector_length().to_u16()) * scale,
                end_connector_pt: f64::from(p.end_connector_length().to_u16()) * scale,
                full_advance_pt: f64::from(p.full_advance().to_u16()) * scale,
                advance_width_pt: f64::from(
                    glyph_metrics
                        .advance_width(GlyphId::new(gid))
                        .unwrap_or(0.0),
                ),
                is_extender: p.part_flags().contains(PartFlags::EXTENDER_FLAG),
            }
        })
        .collect();

    let has_extender = parts.iter().any(|p| p.is_extender);
    let mut best_seq: Option<(Vec<RawAssemblyPart>, f64, f64)> = None;
    let mut prev_max_len = -1.0_f64;

    let max_repeats = if has_extender {
        MAX_MATH_ASSEMBLY_EXTENDER_REPEATS
    } else {
        0
    };
    for repeats in 0..=max_repeats {
        let seq = expand_assembly_parts(&parts, repeats)?;
        if seq.is_empty() {
            continue;
        }
        let (min_len, max_len) = assembly_length_bounds(&seq, min_overlap_pt);
        best_seq = Some((seq, min_len, max_len));
        if max_len >= target_extent_pt {
            break;
        }
        if repeats > 0 && max_len <= prev_max_len + 1e-6 {
            return None;
        }
        prev_max_len = max_len;
    }

    let (seq, min_len, max_len) = best_seq?;
    let placements = place_assembly_parts(&seq, min_overlap_pt, min_len, max_len, target_extent_pt);
    let total_advance_pt = placements
        .last()
        .map_or(0.0, |p| p.offset_pt + p.full_advance_pt);
    let cross_advance_pt = placements
        .iter()
        .map(|p| p.advance_width_pt)
        .fold(0.0_f64, f64::max);
    let italics_correction_pt =
        (f64::from(val_i32(assembly.italics_correction())) * scale).max(0.0);

    Some(MathGlyphAssembly {
        font_key,
        axis,
        parts: placements,
        total_advance_pt,
        cross_advance_pt,
        italics_correction_pt,
    })
}

fn expand_assembly_parts(
    parts: &[RawAssemblyPart],
    extender_repeats: usize,
) -> Option<Vec<RawAssemblyPart>> {
    let mut seq = Vec::new();
    for &part in parts {
        let count = if part.is_extender {
            extender_repeats
        } else {
            1
        };
        if seq.len().saturating_add(count) > MAX_MATH_ASSEMBLED_PARTS {
            return None;
        }
        for _ in 0..count {
            seq.push(part);
        }
    }
    Some(seq)
}

fn joint_overlap_bounds(
    left: &RawAssemblyPart,
    right: &RawAssemblyPart,
    min_overlap_pt: f64,
) -> (f64, f64) {
    let max_ov = left
        .end_connector_pt
        .min(right.start_connector_pt)
        .min(left.full_advance_pt)
        .min(right.full_advance_pt)
        .max(0.0);
    let min_ov = min_overlap_pt.min(max_ov).max(0.0);
    (min_ov, max_ov)
}

fn assembly_length_bounds(seq: &[RawAssemblyPart], min_overlap_pt: f64) -> (f64, f64) {
    let uncompressed: f64 = seq.iter().map(|p| p.full_advance_pt).sum();
    let mut min_ov_sum = 0.0_f64;
    let mut max_ov_sum = 0.0_f64;
    for pair in seq.windows(2) {
        let (min_ov, max_ov) = joint_overlap_bounds(&pair[0], &pair[1], min_overlap_pt);
        min_ov_sum += min_ov;
        max_ov_sum += max_ov;
    }
    (
        (uncompressed - max_ov_sum).max(0.0),
        (uncompressed - min_ov_sum).max(0.0),
    )
}

fn place_assembly_parts(
    seq: &[RawAssemblyPart],
    min_overlap_pt: f64,
    min_len: f64,
    max_len: f64,
    target_extent_pt: f64,
) -> Vec<MathGlyphPartPlacement> {
    let slack = (max_len - min_len).max(0.0);
    let t = if target_extent_pt >= max_len || slack <= 1e-9 {
        0.0
    } else if target_extent_pt <= min_len {
        1.0
    } else {
        ((max_len - target_extent_pt) / slack).clamp(0.0, 1.0)
    };
    let mut out = Vec::with_capacity(seq.len());
    let mut offset = 0.0_f64;
    for (idx, part) in seq.iter().enumerate() {
        out.push(MathGlyphPartPlacement {
            glyph_id: part.glyph_id,
            offset_pt: offset,
            full_advance_pt: part.full_advance_pt,
            advance_width_pt: part.advance_width_pt,
        });
        if let Some(next) = seq.get(idx + 1) {
            let (min_ov, max_ov) = joint_overlap_bounds(part, next, min_overlap_pt);
            let overlap = min_ov + t * (max_ov - min_ov);
            offset += (part.full_advance_pt - overlap).max(0.0);
        }
    }
    out
}

#[cfg(test)]
mod tests;
