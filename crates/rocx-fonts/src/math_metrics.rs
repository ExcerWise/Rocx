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
        let rule_t = if em > 0.0 {
            (0.055 * em).max(0.6)
        } else {
            0.0
        };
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
            superscript_bottom_max_with_subscript_pt: s(cached.superscript_bottom_max_with_subscript),
            space_after_script_pt: s(cached.space_after_script),
            upper_limit_gap_min_pt: s(cached.upper_limit_gap_min),
            upper_limit_baseline_rise_min_pt: s(cached.upper_limit_baseline_rise_min),
            lower_limit_gap_min_pt: s(cached.lower_limit_gap_min),
            lower_limit_baseline_drop_min_pt: s(cached.lower_limit_baseline_drop_min),
            stack_top_shift_up_pt: s(cached.stack_top_shift_up),
            stack_top_display_style_shift_up_pt: s(cached.stack_top_display_style_shift_up),
            stack_bottom_shift_down_pt: s(cached.stack_bottom_shift_down),
            stack_bottom_display_style_shift_down_pt: s(cached.stack_bottom_display_style_shift_down),
            stack_gap_min_pt: s(cached.stack_gap_min),
            stack_display_style_gap_min_pt: s(cached.stack_display_style_gap_min),
            fraction_numerator_shift_up_pt: s(cached.fraction_numerator_shift_up),
            fraction_numerator_display_style_shift_up_pt: s(
                cached.fraction_numerator_display_style_shift_up,
            ),
            fraction_denominator_shift_down_pt: s(cached.fraction_denominator_shift_down),
            fraction_denominator_display_style_shift_down_pt: s(
                cached.fraction_denominator_display_style_shift_down,
            ),
            fraction_numerator_gap_min_pt: s(cached.fraction_numerator_gap_min),
            fraction_num_display_style_gap_min_pt: s(cached.fraction_num_display_style_gap_min),
            fraction_rule_thickness_pt: s(cached.fraction_rule_thickness).max(0.4),
            fraction_denominator_gap_min_pt: s(cached.fraction_denominator_gap_min),
            fraction_denom_display_style_gap_min_pt: s(
                cached.fraction_denom_display_style_gap_min,
            ),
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
        math_italic_correction_from_table(
            &math,
            GlyphId::new(glyph_id),
            size_pt / f64::from(upem),
        )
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
        if !cand.trim().is_empty() && !out.iter().any(|existing: &&str| existing.eq_ignore_ascii_case(cand)) {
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
                    glyph_metrics.advance_width(GlyphId::new(gid)).unwrap_or(0.0),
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
    let italics_correction_pt = (f64::from(val_i32(assembly.italics_correction())) * scale).max(0.0);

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
        let count = if part.is_extender { extender_repeats } else { 1 };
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
mod tests {
    use skrifa::raw::TableProvider;
    use skrifa::{FontRef, MetadataProvider};

    use super::{
        MAX_MATH_ASSEMBLED_PARTS, MathFontMetrics, MathStretchAxis, MathStretchedGlyph,
    };
    use crate::{DiscoveryMode, FontFallbackSpec, FontRegistry};

    const CARLITO_TTF: &[u8] = include_bytes!("../assets/Carlito-Regular.ttf");

    fn build_synthetic_math_table(
        paren_gid: u16,
        ext_gid: u16,
        swapped_cambria_len: bool,
    ) -> Vec<u8> {
        // Build a valid OpenType MATH table in big-endian bytes.
        let mut buf: Vec<u8> = Vec::new();
        // Header: version 1.0 (4B) + 3 u16 offsets (constants=10, glyphInfo, variants)
        buf.extend_from_slice(&0x0001_0000u32.to_be_bytes());
        let constants_offset_pos = buf.len();
        buf.extend_from_slice(&0u16.to_be_bytes());
        let glyph_info_offset_pos = buf.len();
        buf.extend_from_slice(&0u16.to_be_bytes());
        let variants_offset_pos = buf.len();
        buf.extend_from_slice(&0u16.to_be_bytes());

        // MathConstants
        let constants_off = buf.len() as u16;
        buf.extend_from_slice(&72i16.to_be_bytes()); // scriptPercentScaleDown
        buf.extend_from_slice(&58i16.to_be_bytes()); // scriptScriptPercentScaleDown
        let (delim_min, disp_min) = if swapped_cambria_len {
            (3000u16, 2500u16)
        } else {
            (1800u16, 2600u16)
        };
        buf.extend_from_slice(&delim_min.to_be_bytes()); // delimitedSubFormulaMinHeight
        buf.extend_from_slice(&disp_min.to_be_bytes()); // displayOperatorMinHeight

        // 51 MathValueRecords (4 bytes each: i16 value + u16 device offset=0)
        // Indices match read-fonts VALUE_RECORD_ORDER:
        // 0: math_leading, 1: axis_height, 2: accent_base_height, 3: flattened_accent_base_height,
        // 4: subscript_shift_down, ..., 7: superscript_shift_up, ..., 11: sub_superscript_gap_min,
        // 28: fraction_numerator_shift_up, 29: fraction_numerator_display_style_shift_up,
        // 30: fraction_denominator_shift_down, 31: fraction_denominator_display_style_shift_down,
        // 33: fraction_num_display_style_gap_min, 34: fraction_rule_thickness,
        // 36: fraction_denom_display_style_gap_min,
        // 45: radical_vertical_gap, 46: radical_display_style_vertical_gap,
        // 47: radical_rule_thickness, 48: radical_extra_ascender
        for idx in 0..51i16 {
            let val: i16 = match idx {
                1 => 512,  // axis_height -> 512 / 2048 = 0.25 em
                2 => 920,  // accent_base_height
                4 => 400,  // subscript_shift_down
                7 => 750,  // superscript_shift_up
                11 => 200, // sub_superscript_gap_min
                28 => 820, // fraction_numerator_shift_up
                29 => 1200,
                30 => 680,
                31 => 1100,
                33 => 240,
                34 => 100, // fraction_rule_thickness
                36 => 240,
                45 => 220, // radical_vertical_gap
                46 => 300,
                47 => 110,
                48 => 160,
                _ => 150 + idx,
            };
            buf.extend_from_slice(&val.to_be_bytes());
            buf.extend_from_slice(&0u16.to_be_bytes());
        }
        buf.extend_from_slice(&60i16.to_be_bytes()); // radicalDegreeBottomRaisePercent

        // MathGlyphInfo
        let glyph_info_off = buf.len() as u16;
        let italics_rel_pos = buf.len();
        buf.extend_from_slice(&0u16.to_be_bytes());
        let top_acc_rel_pos = buf.len();
        buf.extend_from_slice(&0u16.to_be_bytes());
        let ext_cov_rel_pos = buf.len();
        buf.extend_from_slice(&0u16.to_be_bytes());
        buf.extend_from_slice(&0u16.to_be_bytes()); // kernInfo null

        // ItalicsCorrectionInfo
        let italics_off = buf.len() as u16;
        buf.extend_from_slice(&8u16.to_be_bytes()); // coverage offset (4 + 4*1 = 8)
        buf.extend_from_slice(&1u16.to_be_bytes()); // count = 1
        buf.extend_from_slice(&180i16.to_be_bytes()); // correction value
        buf.extend_from_slice(&0u16.to_be_bytes()); // device null
        // Coverage format 1: [1, 1, paren_gid]
        buf.extend_from_slice(&1u16.to_be_bytes());
        buf.extend_from_slice(&1u16.to_be_bytes());
        buf.extend_from_slice(&paren_gid.to_be_bytes());

        // TopAccentAttachment
        let top_acc_off = buf.len() as u16;
        buf.extend_from_slice(&8u16.to_be_bytes()); // coverage offset
        buf.extend_from_slice(&1u16.to_be_bytes());
        buf.extend_from_slice(&640i16.to_be_bytes()); // top accent x
        buf.extend_from_slice(&0u16.to_be_bytes());
        buf.extend_from_slice(&1u16.to_be_bytes());
        buf.extend_from_slice(&1u16.to_be_bytes());
        buf.extend_from_slice(&paren_gid.to_be_bytes());

        // ExtendedShapeCoverage
        let ext_cov_off = buf.len() as u16;
        buf.extend_from_slice(&1u16.to_be_bytes());
        buf.extend_from_slice(&1u16.to_be_bytes());
        buf.extend_from_slice(&paren_gid.to_be_bytes());

        // MathVariants
        let variants_off = buf.len() as u16;
        buf.extend_from_slice(&100u16.to_be_bytes()); // minConnectorOverlap
        let vert_cov_rel_pos = buf.len();
        buf.extend_from_slice(&0u16.to_be_bytes()); // vertGlyphCoverage
        buf.extend_from_slice(&0u16.to_be_bytes()); // horizGlyphCoverage null
        buf.extend_from_slice(&1u16.to_be_bytes()); // vertGlyphCount = 1
        buf.extend_from_slice(&0u16.to_be_bytes()); // horizGlyphCount = 0
        let vert_const_rel_pos = buf.len();
        buf.extend_from_slice(&0u16.to_be_bytes()); // vertGlyphConstruction[0]

        let vert_cov_off = buf.len() as u16;
        buf.extend_from_slice(&1u16.to_be_bytes());
        buf.extend_from_slice(&1u16.to_be_bytes());
        buf.extend_from_slice(&paren_gid.to_be_bytes());

        let vert_const_off = buf.len() as u16;
        let assembly_rel_pos = buf.len();
        buf.extend_from_slice(&0u16.to_be_bytes()); // glyphAssembly offset
        buf.extend_from_slice(&2u16.to_be_bytes()); // variantCount = 2
        // Variant 0
        buf.extend_from_slice(&paren_gid.to_be_bytes());
        buf.extend_from_slice(&2048u16.to_be_bytes()); // 1.0 em
        // Variant 1
        buf.extend_from_slice(&ext_gid.to_be_bytes());
        buf.extend_from_slice(&3072u16.to_be_bytes()); // 1.5 em

        let assembly_off = buf.len() as u16;
        buf.extend_from_slice(&90i16.to_be_bytes()); // italics correction
        buf.extend_from_slice(&0u16.to_be_bytes()); // device null
        buf.extend_from_slice(&3u16.to_be_bytes()); // partCount = 3 (bot, extender, top)
        // Part 0: bottom cap (advance 1000, end connector 250)
        buf.extend_from_slice(&paren_gid.to_be_bytes());
        buf.extend_from_slice(&0u16.to_be_bytes());
        buf.extend_from_slice(&250u16.to_be_bytes());
        buf.extend_from_slice(&1000u16.to_be_bytes());
        buf.extend_from_slice(&0u16.to_be_bytes());
        // Part 1: extender (advance 1000, start 250, end 250, flag=1)
        buf.extend_from_slice(&ext_gid.to_be_bytes());
        buf.extend_from_slice(&250u16.to_be_bytes());
        buf.extend_from_slice(&250u16.to_be_bytes());
        buf.extend_from_slice(&1000u16.to_be_bytes());
        buf.extend_from_slice(&1u16.to_be_bytes());
        // Part 2: top cap (advance 1000, start connector 250)
        buf.extend_from_slice(&paren_gid.to_be_bytes());
        buf.extend_from_slice(&250u16.to_be_bytes());
        buf.extend_from_slice(&0u16.to_be_bytes());
        buf.extend_from_slice(&1000u16.to_be_bytes());
        buf.extend_from_slice(&0u16.to_be_bytes());

        if swapped_cambria_len && buf.len() < 25_722 {
            buf.resize(25_722, 0);
        }

        write_u16(&mut buf, constants_offset_pos, constants_off);
        write_u16(&mut buf, glyph_info_offset_pos, glyph_info_off);
        write_u16(&mut buf, variants_offset_pos, variants_off);
        write_u16(&mut buf, italics_rel_pos, italics_off - glyph_info_off);
        write_u16(&mut buf, top_acc_rel_pos, top_acc_off - glyph_info_off);
        write_u16(&mut buf, ext_cov_rel_pos, ext_cov_off - glyph_info_off);
        write_u16(&mut buf, vert_cov_rel_pos, vert_cov_off - variants_off);
        write_u16(&mut buf, vert_const_rel_pos, vert_const_off - variants_off);
        write_u16(&mut buf, assembly_rel_pos, assembly_off - vert_const_off);
        buf
    }

    fn write_u16(buf: &mut [u8], pos: usize, val: u16) {
        buf[pos..pos + 2].copy_from_slice(&val.to_be_bytes());
    }

    fn inject_sfnt_table(base_ttf: &[u8], tag: [u8; 4], table_bytes: &[u8]) -> Vec<u8> {
        let num_tables = u16::from_be_bytes([base_ttf[4], base_ttf[5]]) as usize;
        let mut records: Vec<([u8; 4], Vec<u8>)> = Vec::with_capacity(num_tables + 1);
        for i in 0..num_tables {
            let off = 12 + i * 16;
            let rec_tag: [u8; 4] = base_ttf[off..off + 4].try_into().unwrap();
            let t_off = u32::from_be_bytes(base_ttf[off + 8..off + 12].try_into().unwrap()) as usize;
            let t_len =
                u32::from_be_bytes(base_ttf[off + 12..off + 16].try_into().unwrap()) as usize;
            records.push((rec_tag, base_ttf[t_off..t_off + t_len].to_vec()));
        }
        records.retain(|(t, _)| *t != tag);
        records.push((tag, table_bytes.to_vec()));
        records.sort_by_key(|(t, _)| *t);

        let new_count = records.len() as u16;
        let mut out = Vec::new();
        out.extend_from_slice(&base_ttf[0..4]);
        out.extend_from_slice(&new_count.to_be_bytes());
        let max_pow2 = (new_count as usize).next_power_of_two() >> 1;
        let search_range = (max_pow2.max(1) * 16) as u16;
        let entry_selector = max_pow2.max(1).trailing_zeros() as u16;
        let range_shift = new_count * 16 - search_range;
        out.extend_from_slice(&search_range.to_be_bytes());
        out.extend_from_slice(&entry_selector.to_be_bytes());
        out.extend_from_slice(&range_shift.to_be_bytes());

        let dir_start = out.len();
        out.resize(dir_start + records.len() * 16, 0);
        for (idx, (rec_tag, data)) in records.iter().enumerate() {
            let t_off = out.len() as u32;
            let t_len = data.len() as u32;
            out.extend_from_slice(data);
            while out.len() % 4 != 0 {
                out.push(0);
            }
            let rec_pos = dir_start + idx * 16;
            out[rec_pos..rec_pos + 4].copy_from_slice(rec_tag);
            out[rec_pos + 4..rec_pos + 8].copy_from_slice(&0u32.to_be_bytes());
            out[rec_pos + 8..rec_pos + 12].copy_from_slice(&t_off.to_be_bytes());
            out[rec_pos + 12..rec_pos + 16].copy_from_slice(&t_len.to_be_bytes());
        }
        out
    }

    #[test]
    fn heuristic_fallback_handles_missing_table_and_nonpositive_sizes() {
        let reg = FontRegistry::new(DiscoveryMode::BundledOnly);
        let spec = FontFallbackSpec {
            ascii: Some("Cambria Math"),
            h_ansi: Some("Cambria Math"),
            ..Default::default()
        };
        let metrics = reg.math_metrics_for_spec(&spec, 12.0);
        assert!(!metrics.has_math_table);
        assert!((metrics.axis_height_pt - 3.12).abs() < 1e-6);
        assert!((metrics.script_percent_scale_down - 0.70).abs() < 1e-6);

        let zero_m = MathFontMetrics::heuristic(0.0);
        assert_eq!(zero_m.size_pt, 0.0);
        assert_eq!(zero_m.axis_height_pt, 0.0);
        assert_eq!(MathFontMetrics::heuristic(f64::NAN).size_pt, 0.0);
    }

    #[test]
    fn synthetic_opentype_math_table_parses_constants_variants_and_assembly() {
        let base_ref = FontRef::from_index(CARLITO_TTF, 0).unwrap();
        let upem = f64::from(base_ref.head().unwrap().units_per_em());
        assert_eq!(upem, 2048.0);
        let paren_gid = base_ref.charmap().map('(').unwrap().to_u32() as u16;
        let ext_gid = base_ref.charmap().map('|').unwrap().to_u32() as u16;

        let math_bytes = build_synthetic_math_table(paren_gid, ext_gid, false);
        let synth_ttf = inject_sfnt_table(CARLITO_TTF, *b"MATH", &math_bytes);

        let mut reg = FontRegistry::new(DiscoveryMode::BundledOnly);
        let key = reg
            .register_font_bytes(Some("Synthetic Math"), synth_ttf, 0)
            .expect("register synthetic MATH font");

        let spec = FontFallbackSpec {
            ascii: Some("Synthetic Math"),
            ..Default::default()
        };
        let m = reg.math_metrics_for_spec(&spec, 20.0);
        assert!(m.has_math_table);
        assert_eq!(m.font_key, Some(key));
        // axis_height = 512 / 2048 * 20 = 5.0
        assert!((m.axis_height_pt - 5.0).abs() < 1e-6);
        assert!((m.script_percent_scale_down - 0.72).abs() < 1e-6);
        assert!((m.script_script_percent_scale_down - 0.58).abs() < 1e-6);
        assert!((m.fraction_rule_thickness_pt - (100.0 / 2048.0 * 20.0)).abs() < 1e-6);
        assert!((m.radical_degree_bottom_raise_percent - 0.60).abs() < 1e-6);
        assert!(reg.math_metrics_for_face(key, 0.0).size_pt == 0.0);

        // Glyph info: italic correction, top accent attachment, extended shape.
        let ic = reg.math_glyph_italic_correction(key, u32::from(paren_gid), 20.0);
        assert!((ic - (180.0 / 2048.0 * 20.0)).abs() < 1e-6);
        let top_acc = reg
            .math_glyph_top_accent_attachment(key, u32::from(paren_gid), 20.0)
            .expect("top accent");
        assert!((top_acc - (640.0 / 2048.0 * 20.0)).abs() < 1e-6);
        assert!(reg.math_glyph_is_extended_shape(key, u32::from(paren_gid)));
        assert!(!reg.math_glyph_is_extended_shape(key, u32::from(ext_gid)));

        // Variant selection: target 24pt at 20pt em -> 1.2 em -> selects 1.5em variant (30pt).
        let var = reg
            .stretch_math_glyph(key, '(', MathStretchAxis::Vertical, 20.0, 24.0)
            .expect("variant");
        match var {
            MathStretchedGlyph::Variant {
                glyph_id,
                advance_pt,
                advance_width_pt,
                ..
            } => {
                assert_eq!(glyph_id, u32::from(ext_gid));
                assert!((advance_pt - 30.0).abs() < 1e-6);
                assert!(advance_width_pt > 0.0);
            }
            MathStretchedGlyph::Assembly(_) => panic!("expected discrete size variant"),
        }

        // Piecewise assembly: target 48pt -> exceeds largest variant (30pt) -> assembles parts!
        let asm = reg
            .stretch_math_glyph(key, '(', MathStretchAxis::Vertical, 20.0, 48.0)
            .expect("assembly");
        match asm {
            MathStretchedGlyph::Assembly(a) => {
                assert!(a.parts.len() >= 4 && a.parts.len() <= MAX_MATH_ASSEMBLED_PARTS);
                assert!(a.total_advance_pt >= 47.9);
                assert!(a.italics_correction_pt > 0.0);
            }
            MathStretchedGlyph::Variant { .. } => panic!("expected piecewise assembly"),
        }
    }

    #[test]
    fn swapped_cambria_min_heights_and_malformed_math_table_are_safe() {
        let base_ref = FontRef::from_index(CARLITO_TTF, 0).unwrap();
        let paren_gid = base_ref.charmap().map('(').unwrap().to_u32() as u16;
        let ext_gid = base_ref.charmap().map('|').unwrap().to_u32() as u16;

        let swapped_bytes = build_synthetic_math_table(paren_gid, ext_gid, true);
        let swapped_ttf = inject_sfnt_table(CARLITO_TTF, *b"MATH", &swapped_bytes);
        let truncated_ttf = inject_sfnt_table(CARLITO_TTF, *b"MATH", &[0u8; 6]);

        let mut reg = FontRegistry::new(DiscoveryMode::BundledOnly);
        let swapped_key = reg
            .register_font_bytes(Some("Cambria Swapped Sim"), swapped_ttf, 0)
            .expect("register swapped");
        let m = reg.math_metrics_for_face(swapped_key, 20.48);
        assert!(m.has_math_table);
        // Swapped back: delimited = 2500 (25pt), display_operator = 3000 (30pt)
        assert!((m.delimited_sub_formula_min_height_pt - 25.0).abs() < 1e-3);
        assert!((m.display_operator_min_height_pt - 30.0).abs() < 1e-3);

        let bad_key = reg
            .register_font_bytes(Some("Malformed Math"), truncated_ttf, 0)
            .expect("register malformed");
        let bad_m = reg.math_metrics_for_face(bad_key, 12.0);
        assert!(!bad_m.has_math_table);
        assert!(
            reg.stretch_math_glyph(bad_key, '(', MathStretchAxis::Vertical, 12.0, 30.0)
                .is_none()
        );
        assert_eq!(reg.math_glyph_italic_correction(bad_key, 1, 12.0), 0.0);
        assert!(
            reg.math_glyph_top_accent_attachment(bad_key, 1, 12.0)
                .is_none()
        );
        assert!(!reg.math_glyph_is_extended_shape(bad_key, 1));
    }
}
