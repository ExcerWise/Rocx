use super::{
    BodyTextVertical, TextDirection, VerticalLayoutMode, VerticalOrientation,
    VerticalRunOrientation, resolve_char_run_orientation, uax50_vertical_orientation,
};

#[test]
fn wml_and_dml_parsers_round_trip_all_variants() {
    let wml_cases = [
        ("lrTb", TextDirection::LrTb),
        ("tbRl", TextDirection::TbRl),
        ("btLr", TextDirection::BtLr),
        ("lrTbV", TextDirection::LrTbV),
        ("tbRlV", TextDirection::TbRlV),
        ("tbLrV", TextDirection::TbLrV),
    ];
    for (raw, expected) in wml_cases {
        let parsed = TextDirection::parse_wml(raw).expect("valid w:textDirection");
        assert_eq!(parsed, expected);
        assert_eq!(parsed.as_wml(), raw);
    }
    assert_eq!(TextDirection::parse_wml("lr"), Some(TextDirection::LrTb));
    assert_eq!(TextDirection::parse_wml("tb"), Some(TextDirection::TbRl));
    assert_eq!(TextDirection::parse_wml("tbV"), Some(TextDirection::TbRlV));
    assert_eq!(TextDirection::parse_wml("invalid"), None);

    let dml_cases = [
        ("horz", BodyTextVertical::Horz),
        ("vert", BodyTextVertical::Vert),
        ("vert270", BodyTextVertical::Vert270),
        ("eaVert", BodyTextVertical::EaVert),
        ("mongolianVert", BodyTextVertical::MongolianVert),
        ("wordArtVert", BodyTextVertical::WordArtVert),
        ("wordArtVertRtl", BodyTextVertical::WordArtVertRtl),
    ];
    for (raw, expected) in dml_cases {
        let parsed = BodyTextVertical::parse_dml(raw).expect("valid a:bodyPr/@vert");
        assert_eq!(parsed, expected);
        assert_eq!(parsed.as_dml(), raw);
    }
    assert_eq!(BodyTextVertical::parse_dml("unknown"), None);
}

#[test]
fn compact_enum_sizes_fit_layout_budgets() {
    assert_eq!(std::mem::size_of::<TextDirection>(), 1);
    assert_eq!(std::mem::size_of::<Option<TextDirection>>(), 1);
    assert_eq!(std::mem::size_of::<BodyTextVertical>(), 1);
    assert_eq!(std::mem::size_of::<Option<BodyTextVertical>>(), 1);
    assert_eq!(std::mem::size_of::<VerticalLayoutMode>(), 1);
    assert_eq!(std::mem::size_of::<VerticalRunOrientation>(), 1);
}

#[test]
fn uax50_orientation_classifies_scripts_and_cjk_punctuation() {
    assert_eq!(
        uax50_vertical_orientation('A'),
        VerticalOrientation::Rotated
    );
    assert_eq!(
        uax50_vertical_orientation('1'),
        VerticalOrientation::Rotated
    );
    assert_eq!(
        uax50_vertical_orientation('-'),
        VerticalOrientation::Rotated
    );
    assert_eq!(
        uax50_vertical_orientation('\u{1820}'),
        VerticalOrientation::Rotated
    ); // Mongolian

    assert_eq!(
        uax50_vertical_orientation('あ'),
        VerticalOrientation::Upright
    );
    assert_eq!(
        uax50_vertical_orientation('カ'),
        VerticalOrientation::Upright
    );
    assert_eq!(
        uax50_vertical_orientation('漢'),
        VerticalOrientation::Upright
    );
    assert_eq!(
        uax50_vertical_orientation('가'),
        VerticalOrientation::Upright
    );
    assert_eq!(
        uax50_vertical_orientation('Ａ'),
        VerticalOrientation::Upright
    );
    assert_eq!(
        uax50_vertical_orientation('😀'),
        VerticalOrientation::Upright
    );

    assert_eq!(
        uax50_vertical_orientation('、'),
        VerticalOrientation::TransformedUpright
    );
    assert_eq!(
        uax50_vertical_orientation('。'),
        VerticalOrientation::TransformedUpright
    );
    assert_eq!(
        uax50_vertical_orientation('っ'),
        VerticalOrientation::TransformedUpright
    );

    assert_eq!(
        uax50_vertical_orientation('「'),
        VerticalOrientation::TransformedRotated
    );
    assert_eq!(
        uax50_vertical_orientation('ー'),
        VerticalOrientation::TransformedRotated
    );
    assert_eq!(
        uax50_vertical_orientation('（'),
        VerticalOrientation::TransformedRotated
    );
}

#[test]
fn mode_resolution_distinguishes_uax50_and_all_rotated_modes() {
    let tb_rl = TextDirection::TbRl.to_layout_mode();
    assert!(tb_rl.is_vertical_flow());
    assert!(tb_rl.stacks_right_to_left());
    assert!(tb_rl.uses_uax50());
    assert_eq!(
        resolve_char_run_orientation('漢', tb_rl, false),
        VerticalRunOrientation::UprightVertical
    );
    assert_eq!(
        resolve_char_run_orientation('A', tb_rl, false),
        VerticalRunOrientation::RotatedCw90
    );
    assert_eq!(
        resolve_char_run_orientation('「', tb_rl, true),
        VerticalRunOrientation::UprightVertical
    );
    assert_eq!(
        resolve_char_run_orientation('「', tb_rl, false),
        VerticalRunOrientation::RotatedCw90
    );

    let bt_lr = TextDirection::BtLr.to_layout_mode();
    assert!(bt_lr.flows_bottom_to_top());
    assert!(bt_lr.stacks_left_to_right());
    assert_eq!(
        resolve_char_run_orientation('漢', bt_lr, true),
        VerticalRunOrientation::RotatedCcw90
    );

    let word_art = BodyTextVertical::WordArtVert.to_layout_mode();
    assert!(word_art.all_glyphs_upright());
    assert_eq!(
        resolve_char_run_orientation('A', word_art, false),
        VerticalRunOrientation::UprightVertical
    );
}
