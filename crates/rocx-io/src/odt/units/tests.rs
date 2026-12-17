use super::{
    OdfColor, OdfCropRect, OdfLength, OoxmlBorderSpec, OoxmlCropRect, eighth_pt_to_odf_pt,
    emu_to_odf_cm, emu_to_odf_in, emu_to_odf_pt, fo_clip_to_src_rect, format_odf_border,
    format_odf_length, half_points_to_odf_pt, odf_align_to_ooxml, odf_color_to_ooxml,
    odf_num_format_to_ooxml, odf_opacity_to_ooxml_alpha_mod, odf_radians_to_ooxml_rot,
    odf_underline_to_ooxml, ooxml_align_to_odf, ooxml_alpha_mod_to_odf_opacity, ooxml_color_to_odf,
    ooxml_highlight_to_rgb_hex, ooxml_num_format_to_odf, ooxml_rot_to_odf_draw_transform,
    ooxml_rot_to_odf_radians, ooxml_underline_to_odf, parse_color_token, parse_fo_clip,
    parse_odf_border, parse_odf_draw_transform_rot, parse_odf_length, parse_odf_length_eighth_pt,
    parse_odf_length_emu, parse_odf_length_half_points, parse_odf_length_pt,
    parse_odf_length_twips, resolve_odf_length_half_points, resolve_odf_length_pt,
    resolve_odf_length_twips, rgb_hex_to_ooxml_highlight, src_rect_to_fo_clip, twips_to_odf_cm,
    twips_to_odf_in, twips_to_odf_pt,
};

#[test]
fn converts_all_odf_length_units_to_twips_half_points_and_emu() {
    for (raw, twips, emu) in [
        ("12pt", 240, 152_400),
        ("1in", 1440, 914_400),
        ("2.54cm", 1440, 914_400),
        ("25.4mm", 1440, 914_400),
        ("1pc", 240, 152_400),
        ("1px", 15, 9_525),
        ("-0.5in", -720, -457_200),
        ("0pt", 0, 0),
    ] {
        assert_eq!(parse_odf_length_twips(raw), Some(twips));
        assert_eq!(parse_odf_length_emu(raw), Some(emu));
    }

    assert_eq!(parse_odf_length_emu("1cm"), Some(360_000));
    assert_eq!(parse_odf_length_emu("1mm"), Some(36_000));
    assert_eq!(parse_odf_length("150%"), Some(OdfLength::Percent(150.0)));
    assert_eq!(parse_odf_length_pt("150%"), None);
    assert_eq!(resolve_odf_length_pt("150%", 10.0), Some(15.0));
    assert_eq!(resolve_odf_length_pt("12pt", 10.0), Some(12.0));
    assert_eq!(resolve_odf_length_twips("50%", 1440), Some(720));
    assert_eq!(resolve_odf_length_twips("1in", 100), Some(1440));
    assert_eq!(parse_odf_length_half_points("12pt"), Some(24));
    assert_eq!(parse_odf_length_half_points("10.5PT"), Some(21));
    assert_eq!(resolve_odf_length_half_points("120%", 20), Some(24));
    assert_eq!(parse_odf_length_eighth_pt("0.75pt"), Some(6));
}

#[test]
fn rejects_non_finite_negative_unsigned_and_overflow_lengths() {
    for bad in [
        "",
        "12",
        "pt",
        "NaNpt",
        "infcm",
        "-infin",
        "12xx",
        "12 pt",
        "abcpt",
        "1e308in",
        "1e20pt",
        "12\u{00A0}pt",
    ] {
        assert_eq!(parse_odf_length_twips(bad), None, "expected None for {bad}");
        assert_eq!(parse_odf_length_emu(bad), None, "expected None for {bad}");
    }
    assert_eq!(parse_odf_length_half_points("-1pt"), None);
    assert_eq!(parse_odf_length_eighth_pt("-0.5pt"), None);
    assert_eq!(resolve_odf_length_pt("10pt", f64::NAN), None);
    assert_eq!(resolve_odf_length_pt("1e308%", 1_000.0), None);
    assert_eq!(resolve_odf_length_half_points("-50%", 20), None);
}

#[test]
fn formats_canonical_odf_length_strings() {
    assert_eq!(twips_to_odf_pt(240), "12pt");
    assert_eq!(twips_to_odf_pt(250), "12.5pt");
    assert_eq!(twips_to_odf_pt(0), "0pt");
    assert_eq!(twips_to_odf_pt(-720), "-36pt");
    assert_eq!(twips_to_odf_cm(1440), "2.54cm");
    assert_eq!(twips_to_odf_in(1440), "1in");
    assert_eq!(half_points_to_odf_pt(21), "10.5pt");
    assert_eq!(emu_to_odf_pt(12_700), "1pt");
    assert_eq!(emu_to_odf_cm(360_000), "1cm");
    assert_eq!(emu_to_odf_in(914_400), "1in");
    assert_eq!(eighth_pt_to_odf_pt(6), "0.75pt");
    assert_eq!(format_odf_length(-0.0, "pt"), Some("0pt".to_owned()));
    assert_eq!(format_odf_length(f64::NAN, "pt"), None);
    assert_eq!(format_odf_length(f64::INFINITY, "cm"), None);
}

#[test]
fn normalizes_colors_and_highlight_names() {
    assert_eq!(parse_color_token("auto"), Some(OdfColor::Auto));
    assert_eq!(
        parse_color_token("transparent"),
        Some(OdfColor::Transparent)
    );
    assert_eq!(
        parse_color_token("#1f4e79"),
        Some(OdfColor::Rgb([0x1F, 0x4E, 0x79]))
    );
    assert_eq!(odf_color_to_ooxml("#1f4e79"), Some("1F4E79".to_owned()));
    assert_eq!(odf_color_to_ooxml("transparent"), Some("auto".to_owned()));
    assert_eq!(ooxml_color_to_odf("1F4E79"), Some("#1f4e79".to_owned()));
    assert_eq!(ooxml_color_to_odf("auto"), Some("transparent".to_owned()));
    assert_eq!(parse_color_token("#12345"), None);
    assert_eq!(parse_color_token("zzzzzz"), None);

    assert_eq!(ooxml_highlight_to_rgb_hex("yellow"), Some("#ffff00"));
    assert_eq!(ooxml_highlight_to_rgb_hex("darkCyan"), Some("#008080"));
    assert_eq!(ooxml_highlight_to_rgb_hex("unknown"), None);
    assert_eq!(rgb_hex_to_ooxml_highlight("#ffff00"), Some("yellow"));
    assert_eq!(rgb_hex_to_ooxml_highlight("008080"), Some("darkCyan"));
    assert_eq!(rgb_hex_to_ooxml_highlight("#123456"), None);
}

#[test]
fn converts_borders_and_alignments() {
    assert_eq!(
        parse_odf_border("0.75pt solid #1f4e79"),
        Some(OoxmlBorderSpec {
            val: "single",
            sz_eighths_pt: 6,
            color: "1F4E79".to_owned(),
        })
    );
    assert_eq!(
        parse_odf_border("none"),
        Some(OoxmlBorderSpec {
            val: "none",
            sz_eighths_pt: 0,
            color: "auto".to_owned(),
        })
    );
    assert_eq!(
        parse_odf_border("1.5pt double"),
        Some(OoxmlBorderSpec {
            val: "double",
            sz_eighths_pt: 12,
            color: "auto".to_owned(),
        })
    );
    for (raw, expected) in [
        ("1pt dashed #000000", Some("dashed")),
        ("1pt dotted #000000", Some("dotted")),
        ("1pt bogus #000000", None),
        ("", None),
    ] {
        assert_eq!(parse_odf_border(raw).map(|b| b.val), expected);
    }

    assert_eq!(
        format_odf_border("single", Some(6), Some("000000")),
        "0.75pt solid #000000"
    );
    assert_eq!(format_odf_border("none", Some(6), Some("000000")), "none");
    assert_eq!(
        format_odf_border("double", None, Some("auto")),
        "0.5pt double #000000"
    );

    for (odf, wml) in [
        ("start", "left"),
        ("left", "left"),
        ("center", "center"),
        ("end", "right"),
        ("right", "right"),
        ("justify", "both"),
    ] {
        assert_eq!(odf_align_to_ooxml(odf), Some(wml));
    }
    assert_eq!(ooxml_align_to_odf("both"), Some("justify"));
    assert_eq!(ooxml_align_to_odf("center"), Some("center"));
    assert_eq!(odf_align_to_ooxml("bogus"), None);
}

#[test]
fn converts_underlines_and_list_formats() {
    for wml in [
        "single",
        "words",
        "double",
        "thick",
        "dotted",
        "dottedHeavy",
        "dash",
        "dashedHeavy",
        "dashLong",
        "dashLongHeavy",
        "dotDash",
        "dashDotHeavy",
        "dotDotDash",
        "dashDotDotHeavy",
        "wave",
        "wavyHeavy",
        "wavyDouble",
        "none",
    ] {
        let spec = ooxml_underline_to_odf(wml);
        let mode = spec.skip_whitespace.then_some("skip-white-space");
        assert_eq!(
            odf_underline_to_ooxml(Some(spec.style), spec.line_type, spec.width, mode),
            wml
        );
    }

    for (odf, wml) in [
        ("1", "decimal"),
        ("a", "lowerLetter"),
        ("A", "upperLetter"),
        ("i", "lowerRoman"),
        ("I", "upperRoman"),
        ("bullet", "bullet"),
    ] {
        assert_eq!(odf_num_format_to_ooxml(odf), Some(wml));
        assert_eq!(ooxml_num_format_to_odf(wml), Some(odf));
    }
    assert_eq!(odf_num_format_to_ooxml("unknown"), None);
}

#[test]
fn converts_rotation_crop_and_opacity() {
    let rad_90 = ooxml_rot_to_odf_radians(5_400_000);
    assert!((rad_90 + std::f64::consts::FRAC_PI_2).abs() < 1e-12);
    let transform = ooxml_rot_to_odf_draw_transform(5_400_000).expect("non-zero transform");
    assert!(transform.starts_with("rotate(-1.570796"));
    assert_eq!(parse_odf_draw_transform_rot(&transform), Some(5_400_000));
    assert_eq!(ooxml_rot_to_odf_draw_transform(0), None);
    assert_eq!(ooxml_rot_to_odf_draw_transform(21_600_000), None);
    assert_eq!(odf_radians_to_ooxml_rot(f64::NAN), None);
    assert_eq!(parse_odf_draw_transform_rot("rotate(inf)"), None);

    let clip = "rect(10pt, 20pt, 10pt, 20pt)";
    assert_eq!(
        parse_fo_clip(clip),
        Some(OdfCropRect {
            top_pt: 10.0,
            right_pt: 20.0,
            bottom_pt: 10.0,
            left_pt: 20.0,
        })
    );
    let src = fo_clip_to_src_rect(clip, 200.0, 100.0).expect("valid crop");
    assert_eq!(
        src,
        OoxmlCropRect {
            top: 10_000,
            right: 10_000,
            bottom: 10_000,
            left: 10_000,
        }
    );
    assert_eq!(
        src_rect_to_fo_clip(src, 200.0, 100.0).as_deref(),
        Some("rect(10pt, 20pt, 10pt, 20pt)")
    );
    assert_eq!(parse_fo_clip("auto"), None);
    assert_eq!(parse_fo_clip("rect(-1pt, 0pt, 0pt, 0pt)"), None);
    assert_eq!(
        fo_clip_to_src_rect("rect(60pt, 0pt, 50pt, 0pt)", 100.0, 100.0),
        None
    );
    assert_eq!(fo_clip_to_src_rect(clip, 0.0, 100.0), None);

    assert_eq!(
        ooxml_alpha_mod_to_odf_opacity(50_000).as_deref(),
        Some("50%")
    );
    assert_eq!(odf_opacity_to_ooxml_alpha_mod("50%"), Some(50_000));
    assert_eq!(odf_opacity_to_ooxml_alpha_mod("12.5%"), Some(12_500));
    assert_eq!(odf_opacity_to_ooxml_alpha_mod("-5%"), None);
    assert_eq!(odf_opacity_to_ooxml_alpha_mod("101%"), None);
    assert_eq!(ooxml_alpha_mod_to_odf_opacity(100_001), None);
}

#[test]
fn grapheme_helpers_handle_ascii_combining_marks_and_empty_inputs() {
    use super::{count_graphemes, grapheme_byte_bounds, nth_grapheme_byte_offset};

    assert_eq!(grapheme_byte_bounds(""), vec![0]);
    assert_eq!(count_graphemes(""), 0);
    assert_eq!(nth_grapheme_byte_offset("", 1), 0);

    let decomposed = "e\u{0301}clair";
    assert_eq!(count_graphemes(decomposed), 6);
    let split_idx = nth_grapheme_byte_offset(decomposed, 1);
    assert_eq!(&decomposed[..split_idx], "e\u{0301}");
    assert_eq!(&decomposed[split_idx..], "clair");
    assert_eq!(nth_grapheme_byte_offset(decomposed, 99), decomposed.len());
}

#[test]
fn emu_to_odf_pt_retains_sub_centipoint_precision_for_roundtrip() {
    assert_eq!(emu_to_odf_pt(0), "0pt");
    assert_eq!(emu_to_odf_pt(12_700), "1pt");
    let odd_emu = 191_000_i64;
    let pt_str = emu_to_odf_pt(odd_emu);
    assert!(pt_str.ends_with("pt"));
    let reparsed = parse_odf_length_emu(&pt_str).expect("reparse high-precision pt");
    assert!(
        (reparsed - odd_emu).abs() <= 1,
        "expected roundtrip within 1 EMU, got {reparsed} for {pt_str}"
    );
}
