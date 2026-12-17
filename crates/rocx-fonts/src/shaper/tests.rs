use std::sync::Arc;

use kurbo::Shape;
use rocx_contracts::{
    FontVariationCoord, OpenTypeFeatureSettings, OpenTypeLigatures, OpenTypeNumForm,
    OpenTypeNumSpacing,
};
use unicode_script::Script;

use super::{
    FontFallbackSpec, FontRegistry, GlyphSynthesis, SYSTEM_EA_FALLBACKS, SYSTEM_HANGUL_FALLBACKS,
    SYSTEM_SYMBOL_FALLBACKS, ShapingOptions, build_opentype_features, font_substitutes_vert,
    shape_run, system_fallbacks_for,
};
use crate::{
    DiscoveryMode, FontCapabilities, FontResolveQuery, FontWeight, NamedFontInstance,
    OpenTypeFeatureInfo, ShapedTextMeasurer, TextMeasurer, VariableAxisInfo,
};

fn sfnt_push_u16(buf: &mut Vec<u8>, v: u16) {
    buf.extend_from_slice(&v.to_be_bytes());
}

fn sfnt_push_i16(buf: &mut Vec<u8>, v: i16) {
    buf.extend_from_slice(&v.to_be_bytes());
}

fn sfnt_push_u32(buf: &mut Vec<u8>, v: u32) {
    buf.extend_from_slice(&v.to_be_bytes());
}

fn sfnt_build_os2() -> Vec<u8> {
    sfnt_build_os2_with_metrics(0x0040, 800, 200)
}

fn sfnt_build_os2_with_metrics(fs_selection: u16, win_asc: u16, win_desc: u16) -> Vec<u8> {
    let mut t = Vec::with_capacity(96);
    sfnt_push_u16(&mut t, 4); // version
    sfnt_push_i16(&mut t, 600); // xAvgCharWidth
    sfnt_push_u16(&mut t, 400); // usWeightClass
    sfnt_push_u16(&mut t, 5); // usWidthClass
    t.resize(58, 0);
    t.extend_from_slice(b"ROCX"); // achVendID (offset 58..62)
    sfnt_push_u16(&mut t, fs_selection); // offset 62..64
    sfnt_push_u16(&mut t, 0x0041); // usFirstCharIndex
    sfnt_push_u16(&mut t, 0x0041); // usLastCharIndex
    sfnt_push_i16(&mut t, 800); // sTypoAscender
    sfnt_push_i16(&mut t, -200); // sTypoDescender
    sfnt_push_i16(&mut t, 0); // sTypoLineGap
    sfnt_push_u16(&mut t, win_asc);
    sfnt_push_u16(&mut t, win_desc);
    sfnt_push_u32(&mut t, 0); // ulCodePageRange1
    sfnt_push_u32(&mut t, 0); // ulCodePageRange2
    sfnt_push_i16(&mut t, 500); // sxHeight
    sfnt_push_i16(&mut t, 700); // sCapHeight
    sfnt_push_u16(&mut t, 0); // usDefaultChar
    sfnt_push_u16(&mut t, 32); // usBreakChar
    sfnt_push_u16(&mut t, 0); // usMaxContext
    t
}

fn sfnt_build_cmap() -> Vec<u8> {
    let mut t = Vec::new();
    sfnt_push_u16(&mut t, 0); // version
    sfnt_push_u16(&mut t, 1); // numTables
    sfnt_push_u16(&mut t, 3); // platformID = Windows
    sfnt_push_u16(&mut t, 1); // encodingID = Unicode BMP
    sfnt_push_u32(&mut t, 12); // offset
    sfnt_push_u16(&mut t, 4); // format 4
    sfnt_push_u16(&mut t, 32); // length
    sfnt_push_u16(&mut t, 0); // language
    sfnt_push_u16(&mut t, 4); // segCountX2
    sfnt_push_u16(&mut t, 4); // searchRange
    sfnt_push_u16(&mut t, 1); // entrySelector
    sfnt_push_u16(&mut t, 0); // rangeShift
    sfnt_push_u16(&mut t, 0x0041); // endCode[0]
    sfnt_push_u16(&mut t, 0xFFFF); // endCode[1]
    sfnt_push_u16(&mut t, 0); // reservedPad
    sfnt_push_u16(&mut t, 0x0041); // startCode[0]
    sfnt_push_u16(&mut t, 0xFFFF); // startCode[1]
    sfnt_push_i16(&mut t, -64); // idDelta[0]: 0x41 -> gid 1
    sfnt_push_u16(&mut t, 1); // idDelta[1]: 0xFFFF -> gid 0
    sfnt_push_u16(&mut t, 0); // idRangeOffset[0]
    sfnt_push_u16(&mut t, 0); // idRangeOffset[1]
    t
}

fn sfnt_build_fvar() -> Vec<u8> {
    let mut t = Vec::new();
    sfnt_push_u16(&mut t, 1); // majorVersion
    sfnt_push_u16(&mut t, 0); // minorVersion
    sfnt_push_u16(&mut t, 16); // axesArrayOffset
    sfnt_push_u16(&mut t, 2); // reserved
    sfnt_push_u16(&mut t, 1); // axisCount
    sfnt_push_u16(&mut t, 20); // axisSize
    sfnt_push_u16(&mut t, 2); // instanceCount
    sfnt_push_u16(&mut t, 8); // instanceSize
    // Axis 0: wght [100, 400, 900]
    t.extend_from_slice(b"wght");
    sfnt_push_u32(&mut t, 100 << 16);
    sfnt_push_u32(&mut t, 400 << 16);
    sfnt_push_u32(&mut t, 900 << 16);
    sfnt_push_u16(&mut t, 0); // flags
    sfnt_push_u16(&mut t, 256); // axisNameID
    // Instance 0: Regular (400)
    sfnt_push_u16(&mut t, 257);
    sfnt_push_u16(&mut t, 0);
    sfnt_push_u32(&mut t, 400 << 16);
    // Instance 1: Bold (700)
    sfnt_push_u16(&mut t, 258);
    sfnt_push_u16(&mut t, 0);
    sfnt_push_u32(&mut t, 700 << 16);
    t
}

fn sfnt_build_glyf_and_loca() -> (Vec<u8>, Vec<u8>) {
    let mut glyf = Vec::new();
    // Glyph 1: 1-contour rectangle (100,0)->(100,700)->(500,700)->(500,0)
    sfnt_push_i16(&mut glyf, 1); // numberOfContours
    sfnt_push_i16(&mut glyf, 100); // xMin
    sfnt_push_i16(&mut glyf, 0); // yMin
    sfnt_push_i16(&mut glyf, 500); // xMax
    sfnt_push_i16(&mut glyf, 700); // yMax
    sfnt_push_u16(&mut glyf, 3); // endPtsOfContours[0]
    sfnt_push_u16(&mut glyf, 0); // instructionLength
    glyf.extend_from_slice(&[0x01, 0x01, 0x01, 0x01]); // on-curve, 16-bit x/y deltas
    for dx in [100i16, 0, 400, 0] {
        sfnt_push_i16(&mut glyf, dx);
    }
    for dy in [0i16, 700, 0, -700] {
        sfnt_push_i16(&mut glyf, dy);
    }
    let mut loca = Vec::new();
    sfnt_push_u16(&mut loca, 0);
    sfnt_push_u16(&mut loca, 0);
    sfnt_push_u16(&mut loca, (glyf.len() / 2) as u16);
    (glyf, loca)
}

fn sfnt_build_gvar() -> Vec<u8> {
    // Serialized delta data: all points (leading 0x00) + 8 points (4 outline + 4 phantom)
    let mut ser = Vec::new();
    ser.push(0x00); // PackedPointNumbers: 0 => all points
    ser.push(0x47); // DELTAS_ARE_WORDS | count=8
    for dx in [0i16, 0, 200, 200, 0, 200, 0, 0] {
        sfnt_push_i16(&mut ser, dx);
    }
    ser.push(0x87); // DELTAS_ARE_ZERO | count=8 (all Y deltas = 0)

    let mut glyph1_data = Vec::new();
    sfnt_push_u16(&mut glyph1_data, 1); // tupleVariationCount = 1
    sfnt_push_u16(&mut glyph1_data, 10); // dataOffset (4 + 6)
    sfnt_push_u16(&mut glyph1_data, ser.len() as u16); // variationDataSize
    sfnt_push_u16(&mut glyph1_data, 0xA000); // EMBEDDED_PEAK_TUPLE | PRIVATE_POINT_NUMBERS
    sfnt_push_u16(&mut glyph1_data, 0x4000); // F2Dot14(1.0) peak at wght=900
    glyph1_data.extend_from_slice(&ser);
    if glyph1_data.len() % 2 != 0 {
        glyph1_data.push(0);
    }

    let mut gvar = Vec::new();
    sfnt_push_u16(&mut gvar, 1); // majorVersion
    sfnt_push_u16(&mut gvar, 0); // minorVersion
    sfnt_push_u16(&mut gvar, 1); // axisCount
    sfnt_push_u16(&mut gvar, 0); // sharedTupleCount
    sfnt_push_u32(&mut gvar, 0); // sharedTuplesOffset
    sfnt_push_u16(&mut gvar, 2); // glyphCount
    sfnt_push_u16(&mut gvar, 0); // flags: 16-bit offsets / 2
    sfnt_push_u32(&mut gvar, 26); // glyphVariationDataArrayOffset
    sfnt_push_u16(&mut gvar, 0); // offset[0]
    sfnt_push_u16(&mut gvar, 0); // offset[1]
    sfnt_push_u16(&mut gvar, (glyph1_data.len() / 2) as u16); // offset[2]
    gvar.extend_from_slice(&glyph1_data);
    gvar
}

fn sfnt_build_name() -> Vec<u8> {
    let entries: &[(u16, &str)] = &[
        (1, "SyntheticVar"),
        (2, "Regular"),
        (256, "Weight"),
        (257, "Regular"),
        (258, "Bold"),
    ];
    let mut storage = Vec::new();
    let mut records = Vec::new();
    for &(name_id, text) in entries {
        let offset = storage.len() as u16;
        for unit in text.encode_utf16() {
            sfnt_push_u16(&mut storage, unit);
        }
        let len = storage.len() as u16 - offset;
        records.push((name_id, len, offset));
    }
    let mut t = Vec::new();
    sfnt_push_u16(&mut t, 0); // format
    sfnt_push_u16(&mut t, records.len() as u16);
    sfnt_push_u16(&mut t, (6 + records.len() * 12) as u16);
    for (name_id, len, offset) in records {
        sfnt_push_u16(&mut t, 3); // Windows
        sfnt_push_u16(&mut t, 1); // Unicode BMP
        sfnt_push_u16(&mut t, 0x0409); // en-US
        sfnt_push_u16(&mut t, name_id);
        sfnt_push_u16(&mut t, len);
        sfnt_push_u16(&mut t, offset);
    }
    t.extend_from_slice(&storage);
    t
}

fn build_synthetic_var_sfnt() -> Vec<u8> {
    build_synthetic_var_sfnt_with_os2(sfnt_build_os2(), (800, -200, 0))
}

fn build_synthetic_var_sfnt_with_os2(
    os2: Vec<u8>,
    (h_asc, h_desc, h_gap): (i16, i16, i16),
) -> Vec<u8> {
    let mut head = Vec::new();
    sfnt_push_u16(&mut head, 1);
    sfnt_push_u16(&mut head, 0);
    sfnt_push_u32(&mut head, 0x0001_0000);
    sfnt_push_u32(&mut head, 0);
    sfnt_push_u32(&mut head, 0x5F0F_3CF5);
    sfnt_push_u16(&mut head, 0x000B);
    sfnt_push_u16(&mut head, 1000); // upem
    head.extend_from_slice(&[0u8; 16]);
    sfnt_push_i16(&mut head, 0);
    sfnt_push_i16(&mut head, 0);
    sfnt_push_i16(&mut head, 700);
    sfnt_push_i16(&mut head, 700);
    sfnt_push_u16(&mut head, 0);
    sfnt_push_u16(&mut head, 8);
    sfnt_push_i16(&mut head, 2);
    sfnt_push_i16(&mut head, 0); // short loca
    sfnt_push_i16(&mut head, 0);

    let mut hhea = Vec::new();
    sfnt_push_u16(&mut hhea, 1);
    sfnt_push_u16(&mut hhea, 0);
    sfnt_push_i16(&mut hhea, h_asc);
    sfnt_push_i16(&mut hhea, h_desc);
    sfnt_push_i16(&mut hhea, h_gap);
    sfnt_push_u16(&mut hhea, 800);
    sfnt_push_i16(&mut hhea, 0);
    sfnt_push_i16(&mut hhea, 0);
    sfnt_push_i16(&mut hhea, 700);
    sfnt_push_i16(&mut hhea, 1);
    hhea.extend_from_slice(&[0u8; 14]);
    sfnt_push_u16(&mut hhea, 2);

    let mut hmtx = Vec::new();
    sfnt_push_u16(&mut hmtx, 500);
    sfnt_push_i16(&mut hmtx, 0);
    sfnt_push_u16(&mut hmtx, 600);
    sfnt_push_i16(&mut hmtx, 100);

    let mut maxp = Vec::new();
    sfnt_push_u32(&mut maxp, 0x0001_0000);
    sfnt_push_u16(&mut maxp, 2);
    sfnt_push_u16(&mut maxp, 4);
    sfnt_push_u16(&mut maxp, 1);
    sfnt_push_u16(&mut maxp, 0);
    sfnt_push_u16(&mut maxp, 0);
    sfnt_push_u16(&mut maxp, 2);
    maxp.resize(32, 0);

    let mut post = Vec::new();
    sfnt_push_u32(&mut post, 0x0003_0000);
    post.resize(32, 0);

    let (glyf, loca) = sfnt_build_glyf_and_loca();
    let tables: Vec<(&[u8; 4], Vec<u8>)> = vec![
        (b"OS/2", os2),
        (b"cmap", sfnt_build_cmap()),
        (b"fvar", sfnt_build_fvar()),
        (b"glyf", glyf),
        (b"gvar", sfnt_build_gvar()),
        (b"head", head),
        (b"hhea", hhea),
        (b"hmtx", hmtx),
        (b"loca", loca),
        (b"maxp", maxp),
        (b"name", sfnt_build_name()),
        (b"post", post),
    ];

    let num_tables = tables.len() as u16;
    let mut out = Vec::new();
    sfnt_push_u32(&mut out, 0x0001_0000);
    sfnt_push_u16(&mut out, num_tables);
    sfnt_push_u16(&mut out, 128);
    sfnt_push_u16(&mut out, 3);
    sfnt_push_u16(&mut out, 64);

    let dir_end = 12 + tables.len() * 16;
    let mut offset = dir_end;
    let mut payload = Vec::new();
    for (tag, mut data) in tables {
        let len = data.len() as u32;
        while data.len() % 4 != 0 {
            data.push(0);
        }
        out.extend_from_slice(tag);
        sfnt_push_u32(&mut out, 0);
        sfnt_push_u32(&mut out, offset as u32);
        sfnt_push_u32(&mut out, len);
        offset += data.len();
        payload.extend_from_slice(&data);
    }
    out.extend_from_slice(&payload);
    out
}

fn assert_carlito_and_opentype_features(registry: &FontRegistry) {
    let carlito_caps: FontCapabilities = registry.inspect_font_capabilities("Carlito");
    assert_eq!(carlito_caps.family, "Carlito");
    assert!(
        carlito_caps
            .open_type_features
            .iter()
            .any(|f: &OpenTypeFeatureInfo| &f.tag == b"liga" && !f.name.is_empty())
    );
    assert!(carlito_caps.variation_axes.is_empty());

    let default_liga_opts = ShapingOptions {
        optional_ligatures: true,
        ..ShapingOptions::default()
    };
    let default_feats = build_opentype_features(&default_liga_opts, false);
    for tag in [b"liga", b"clig", b"calt"] {
        assert!(
            default_feats
                .iter()
                .any(|f| f.tag == harfrust::Tag::new(tag) && f.value == 1)
        );
    }

    let ot_opts = ShapingOptions {
        opentype: OpenTypeFeatureSettings {
            ligatures: Some(OpenTypeLigatures::All),
            num_form: OpenTypeNumForm::OldStyle,
            num_spacing: OpenTypeNumSpacing::Tabular,
            contextual_alternates: Some(false),
            stylistic_sets: (1 << 0) | (1 << 3), // ss01 + ss04
        },
        ..ShapingOptions::default()
    };
    let ot_feats = build_opentype_features(&ot_opts, false);
    for (tag, val) in [
        (b"liga", 1),
        (b"clig", 1),
        (b"hlig", 1),
        (b"dlig", 1),
        (b"onum", 1),
        (b"tnum", 1),
        (b"ss01", 1),
        (b"ss04", 1),
        (b"calt", 0),
        (b"lnum", 0),
        (b"pnum", 0),
    ] {
        assert!(
            ot_feats
                .iter()
                .any(|f| f.tag == harfrust::Tag::new(tag) && f.value == val),
            "unexpected value for feature {}",
            std::str::from_utf8(tag).unwrap_or("?")
        );
    }
}

fn assert_variable_shaping_and_caching(mut registry: FontRegistry) {
    let var_key = registry
        .register_font_bytes(None, build_synthetic_var_sfnt(), 0)
        .expect("register synthetic variable SFNT");
    let var_caps = registry.inspect_font_capabilities("SyntheticVar");
    assert_eq!(var_caps.variation_axes.len(), 1);
    let axis: &VariableAxisInfo = &var_caps.variation_axes[0];
    assert_eq!(&axis.tag, b"wght");
    assert_eq!(axis.name, "Weight");
    assert_eq!(
        (axis.min_value, axis.default_value, axis.max_value),
        (100.0, 400.0, 900.0)
    );
    assert_eq!(var_caps.named_instances.len(), 2);
    let bold_inst: &NamedFontInstance = &var_caps.named_instances[1];
    assert_eq!(bold_inst.name, "Bold");
    assert_eq!(
        bold_inst.coords,
        vec![FontVariationCoord::new(*b"wght", 700.0).unwrap()]
    );

    let w400 = [FontVariationCoord::new(*b"wght", 400.0).unwrap()];
    let w700 = [FontVariationCoord::new(*b"wght", 700.0).unwrap()];
    let path_400 = registry
        .glyph_outline_with_variations(var_key, 1, 20.0, &w400)
        .expect("outline at wght=400");
    let path_700 = registry
        .glyph_outline_with_variations(var_key, 1, 20.0, &w700)
        .expect("outline at wght=700");
    assert!(path_700.bounding_box().x1 > path_400.bounding_box().x1);

    let styled_700 = registry
        .glyph_outline_styled_with_variations(
            var_key,
            1,
            20.0,
            GlyphSynthesis {
                faux_bold: false,
                faux_italic: true,
            },
            &w700,
        )
        .expect("styled outline at wght=700");
    assert_ne!(styled_700.elements(), path_700.elements());

    let var_spec = FontFallbackSpec {
        ascii: Some("SyntheticVar"),
        h_ansi: Some("SyntheticVar"),
        ..Default::default()
    };
    let mut opts_400 = ShapingOptions {
        font_size_pt: 20.0,
        ..ShapingOptions::default()
    };
    opts_400.with_variations(&w400);
    let mut opts_700 = opts_400;
    opts_700.with_variations(&w700);
    assert_eq!(opts_400.active_variations(), &w400);
    assert_eq!(opts_700.active_variations(), &w700);

    let shaped_400 = shape_run(&registry, "A", &var_spec, false, Script::Latin, &opts_400)
        .expect("shape wght=400");
    let shaped_700 = shape_run(&registry, "A", &var_spec, false, Script::Latin, &opts_700)
        .expect("shape wght=700");
    assert!(shaped_700.width_pt > shaped_400.width_pt);

    let measurer = ShapedTextMeasurer::new(Arc::new(registry));
    let m1 = measurer
        .shape_text("A", &var_spec, false, Script::Latin, &opts_400)
        .expect("cache wght=400");
    let m2 = measurer
        .shape_text("A", &var_spec, false, Script::Latin, &opts_700)
        .expect("cache wght=700");
    let mut opts_ot = opts_400;
    opts_ot.opentype.num_form = OpenTypeNumForm::OldStyle;
    let m3 = measurer
        .shape_text("A", &var_spec, false, Script::Latin, &opts_ot)
        .expect("cache ot");
    assert_eq!(measurer.cache_len(), 3);
    assert!(m2.width_pt > m1.width_pt);
    assert_eq!(m3.width_pt, m1.width_pt);
}

fn sfnt_build_vert_gsub() -> Vec<u8> {
    let mut t = Vec::new();
    // GSUB v1.0 header
    sfnt_push_u32(&mut t, 0x0001_0000);
    sfnt_push_u16(&mut t, 10); // scriptListOffset
    sfnt_push_u16(&mut t, 30); // featureListOffset
    sfnt_push_u16(&mut t, 44); // lookupListOffset
    // ScriptList (offset 10)
    sfnt_push_u16(&mut t, 1); // scriptCount
    t.extend_from_slice(b"DFLT");
    sfnt_push_u16(&mut t, 8); // scriptOffset (10 + 8 = 18)
    // Script (offset 18)
    sfnt_push_u16(&mut t, 4); // defaultLangSysOffset (18 + 4 = 22)
    sfnt_push_u16(&mut t, 0); // langSysCount
    // LangSys (offset 22)
    sfnt_push_u16(&mut t, 0); // lookupOrder
    sfnt_push_u16(&mut t, 0xFFFF); // requiredFeatureIndex
    sfnt_push_u16(&mut t, 1); // featureIndexCount
    sfnt_push_u16(&mut t, 0); // featureIndices[0]
    // FeatureList (offset 30)
    sfnt_push_u16(&mut t, 1); // featureCount
    t.extend_from_slice(b"vert");
    sfnt_push_u16(&mut t, 8); // featureOffset (30 + 8 = 38)
    // Feature (offset 38)
    sfnt_push_u16(&mut t, 0); // featureParamsOffset
    sfnt_push_u16(&mut t, 1); // lookupIndexCount
    sfnt_push_u16(&mut t, 0); // lookupListIndices[0]
    // LookupList (offset 44)
    sfnt_push_u16(&mut t, 1); // lookupCount
    sfnt_push_u16(&mut t, 4); // lookups[0] (44 + 4 = 48)
    // Lookup (offset 48)
    sfnt_push_u16(&mut t, 1); // lookupType = SingleSubst
    sfnt_push_u16(&mut t, 0); // lookupFlag
    sfnt_push_u16(&mut t, 1); // subTableCount
    sfnt_push_u16(&mut t, 8); // subtableOffsets[0] (48 + 8 = 56)
    // SingleSubstFormat1 (offset 56)
    sfnt_push_u16(&mut t, 1); // substFormat = 1
    sfnt_push_u16(&mut t, 6); // coverageOffset (56 + 6 = 62)
    sfnt_push_i16(&mut t, 1); // deltaGlyphID: gid 1 -> gid 2
    // CoverageFormat1 (offset 62)
    sfnt_push_u16(&mut t, 1); // coverageFormat = 1
    sfnt_push_u16(&mut t, 1); // glyphCount = 1
    sfnt_push_u16(&mut t, 1); // glyphArray[0] = gid 1
    t
}

fn build_synthetic_vert_gsub_sfnt() -> Vec<u8> {
    // Minimal 3-glyph font ("SyntheticVert") mapping U+0028 '(' and U+300C '「' to GID 1
    // with a GSUB `vert` lookup substituting GID 1 -> GID 2.
    let mut head = Vec::new();
    sfnt_push_u16(&mut head, 1);
    sfnt_push_u16(&mut head, 0);
    sfnt_push_u32(&mut head, 0x0001_0000);
    sfnt_push_u32(&mut head, 0);
    sfnt_push_u32(&mut head, 0x5F0F_3CF5);
    sfnt_push_u16(&mut head, 0x000B);
    sfnt_push_u16(&mut head, 1000);
    head.extend_from_slice(&[0u8; 16]);
    sfnt_push_i16(&mut head, 0);
    sfnt_push_i16(&mut head, 0);
    sfnt_push_i16(&mut head, 700);
    sfnt_push_i16(&mut head, 700);
    sfnt_push_u16(&mut head, 0);
    sfnt_push_u16(&mut head, 8);
    sfnt_push_i16(&mut head, 2);
    sfnt_push_i16(&mut head, 0); // short loca
    sfnt_push_i16(&mut head, 0);

    let mut hhea = Vec::new();
    sfnt_push_u16(&mut hhea, 1);
    sfnt_push_u16(&mut hhea, 0);
    sfnt_push_i16(&mut hhea, 800);
    sfnt_push_i16(&mut hhea, -200);
    sfnt_push_i16(&mut hhea, 0);
    sfnt_push_u16(&mut hhea, 1000);
    sfnt_push_i16(&mut hhea, 0);
    sfnt_push_i16(&mut hhea, 0);
    sfnt_push_i16(&mut hhea, 700);
    sfnt_push_i16(&mut hhea, 1);
    hhea.extend_from_slice(&[0u8; 14]);
    sfnt_push_u16(&mut hhea, 3); // numberOfHMetrics = 3

    let mut hmtx = Vec::new();
    for adv in [500u16, 1000, 1000] {
        sfnt_push_u16(&mut hmtx, adv);
        sfnt_push_i16(&mut hmtx, 50);
    }

    let mut maxp = Vec::new();
    sfnt_push_u32(&mut maxp, 0x0001_0000);
    sfnt_push_u16(&mut maxp, 3); // numGlyphs = 3
    sfnt_push_u16(&mut maxp, 4);
    sfnt_push_u16(&mut maxp, 1);
    maxp.resize(32, 0);

    let mut cmap = Vec::new();
    sfnt_push_u16(&mut cmap, 0);
    sfnt_push_u16(&mut cmap, 1);
    sfnt_push_u16(&mut cmap, 3);
    sfnt_push_u16(&mut cmap, 1);
    sfnt_push_u32(&mut cmap, 12);
    // Format 4 with 3 segments: 0x0028, 0x300C, 0xFFFF
    sfnt_push_u16(&mut cmap, 4);
    sfnt_push_u16(&mut cmap, 40);
    sfnt_push_u16(&mut cmap, 0);
    sfnt_push_u16(&mut cmap, 6); // segCountX2 = 3*2
    sfnt_push_u16(&mut cmap, 4);
    sfnt_push_u16(&mut cmap, 1);
    sfnt_push_u16(&mut cmap, 2);
    sfnt_push_u16(&mut cmap, 0x0028);
    sfnt_push_u16(&mut cmap, 0x300C);
    sfnt_push_u16(&mut cmap, 0xFFFF);
    sfnt_push_u16(&mut cmap, 0); // reservedPad
    sfnt_push_u16(&mut cmap, 0x0028);
    sfnt_push_u16(&mut cmap, 0x300C);
    sfnt_push_u16(&mut cmap, 0xFFFF);
    sfnt_push_i16(&mut cmap, 1 - 0x0028);
    sfnt_push_i16(&mut cmap, 1 - 0x300C);
    sfnt_push_u16(&mut cmap, 1);
    sfnt_push_u16(&mut cmap, 0);
    sfnt_push_u16(&mut cmap, 0);
    sfnt_push_u16(&mut cmap, 0);

    // Minimal 1-contour box shared by GID 1 and GID 2
    let mut box_glyph = Vec::new();
    sfnt_push_i16(&mut box_glyph, 1);
    sfnt_push_i16(&mut box_glyph, 50);
    sfnt_push_i16(&mut box_glyph, 0);
    sfnt_push_i16(&mut box_glyph, 700);
    sfnt_push_i16(&mut box_glyph, 700);
    sfnt_push_u16(&mut box_glyph, 3);
    sfnt_push_u16(&mut box_glyph, 0);
    box_glyph.extend_from_slice(&[0x01, 0x01, 0x01, 0x01]);
    sfnt_push_i16(&mut box_glyph, 50);
    sfnt_push_i16(&mut box_glyph, 650);
    sfnt_push_i16(&mut box_glyph, 0);
    sfnt_push_i16(&mut box_glyph, -650);
    sfnt_push_i16(&mut box_glyph, 0);
    sfnt_push_i16(&mut box_glyph, 700);
    sfnt_push_i16(&mut box_glyph, -650);
    sfnt_push_i16(&mut box_glyph, 0);
    while box_glyph.len() % 4 != 0 {
        box_glyph.push(0);
    }
    let g_words = (box_glyph.len() / 2) as u16;
    let mut glyf = Vec::new();
    glyf.extend_from_slice(&box_glyph);
    glyf.extend_from_slice(&box_glyph);
    let mut loca = Vec::new();
    sfnt_push_u16(&mut loca, 0);
    sfnt_push_u16(&mut loca, 0);
    sfnt_push_u16(&mut loca, g_words);
    sfnt_push_u16(&mut loca, g_words * 2);

    let mut name = Vec::new();
    let mut storage = Vec::new();
    let entries: &[(u16, &str)] = &[(1, "SyntheticVert"), (2, "Regular")];
    let mut records = Vec::new();
    for &(id, s) in entries {
        let off = storage.len() as u16;
        for u in s.encode_utf16() {
            sfnt_push_u16(&mut storage, u);
        }
        let len = storage.len() as u16 - off;
        records.push((id, len, off));
    }
    sfnt_push_u16(&mut name, 0);
    sfnt_push_u16(&mut name, records.len() as u16);
    sfnt_push_u16(&mut name, (6 + records.len() * 12) as u16);
    for (id, len, off) in records {
        sfnt_push_u16(&mut name, 3);
        sfnt_push_u16(&mut name, 1);
        sfnt_push_u16(&mut name, 0x0409);
        sfnt_push_u16(&mut name, id);
        sfnt_push_u16(&mut name, len);
        sfnt_push_u16(&mut name, off);
    }
    name.extend_from_slice(&storage);

    let mut post = Vec::new();
    sfnt_push_u32(&mut post, 0x0003_0000);
    post.resize(32, 0);

    let tables: Vec<(&[u8; 4], Vec<u8>)> = vec![
        (b"GSUB", sfnt_build_vert_gsub()),
        (b"OS/2", sfnt_build_os2()),
        (b"cmap", cmap),
        (b"glyf", glyf),
        (b"head", head),
        (b"hhea", hhea),
        (b"hmtx", hmtx),
        (b"loca", loca),
        (b"maxp", maxp),
        (b"name", name),
        (b"post", post),
    ];
    let mut out = Vec::new();
    sfnt_push_u32(&mut out, 0x0001_0000);
    sfnt_push_u16(&mut out, tables.len() as u16);
    sfnt_push_u16(&mut out, 128);
    sfnt_push_u16(&mut out, 3);
    sfnt_push_u16(&mut out, 48);
    let mut offset = 12 + tables.len() * 16;
    let mut payload = Vec::new();
    for (tag, mut data) in tables {
        let len = data.len() as u32;
        while data.len() % 4 != 0 {
            data.push(0);
        }
        out.extend_from_slice(tag);
        sfnt_push_u32(&mut out, 0);
        sfnt_push_u32(&mut out, offset as u32);
        sfnt_push_u32(&mut out, len);
        offset += data.len();
        payload.extend_from_slice(&data);
    }
    out.extend_from_slice(&payload);
    out
}

mod opentype_features_variable;
