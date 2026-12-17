use skrifa::raw::TableProvider;
use skrifa::{FontRef, MetadataProvider};

use super::{MAX_MATH_ASSEMBLED_PARTS, MathFontMetrics, MathStretchAxis, MathStretchedGlyph};
use crate::{DiscoveryMode, FontFallbackSpec, FontRegistry};

const CARLITO_TTF: &[u8] = include_bytes!("../../assets/Carlito-Regular.ttf");

fn build_synthetic_math_table(paren_gid: u16, ext_gid: u16, swapped_cambria_len: bool) -> Vec<u8> {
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
        let t_len = u32::from_be_bytes(base_ttf[off + 12..off + 16].try_into().unwrap()) as usize;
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
