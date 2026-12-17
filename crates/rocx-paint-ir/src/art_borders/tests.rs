use kurbo::{Rect, Shape as _};
use rocx_layout::{BorderBox, BorderEdgeKind, RgbColor};

use super::{MAX_ART_BORDER_TILES, is_supported_art_border, paint_art_border_edge};
use crate::{DisplayCommand, PageDisplayList, Rgba8};

#[test]
fn supported_art_borders_emit_bounded_vector_tiles_and_unknown_falls_back() {
    for name in [
        "apples",
        "stars",
        "starsTop",
        "stars3d",
        "hearts",
        "flowers",
        "mapleLeaves",
        "Christmas",
        "cakeSlice",
        "candyCorn",
        "sun",
        "lightning",
        "earth",
        "tribes",
        "zigZag",
        "sawtooth",
        "checkedBarBlack",
        "swirl",
        "doubleDiamonds",
        "pyramids",
        "gradient",
        "trees",
        "confetti",
        "diamondsgray",
        "snowflakes",
        "mapleleaf",
        "tribal1",
        "weavingbraid",
    ] {
        let name_lc = name.to_ascii_lowercase();
        assert!(
            is_supported_art_border(&name_lc),
            "expected supported art border: {name}"
        );
        let mut list = PageDisplayList::new(0, 612.0, 792.0).unwrap();
        let bbox = BorderBox {
            edge: BorderEdgeKind::PageBorder,
            rect: Rect::new(24.0, 12.0, 588.0, 36.0),
            style_val: name.into(),
            width_pt: 24.0,
            color: RgbColor::new(0x11, 0x22, 0x33),
            shadow: false,
        };
        assert!(paint_art_border_edge(&bbox, Rgba8::BLACK, &mut list));
        assert!(!list.commands.is_empty());
        assert!(list.commands.len() <= MAX_ART_BORDER_TILES * 10);
    }

    // Verify left/right vertical border orients directional zigzag/wave vertically.
    let mut h_list = PageDisplayList::new(0, 612.0, 792.0).unwrap();
    let h_box = BorderBox {
        edge: BorderEdgeKind::PageBorder,
        rect: Rect::new(24.0, 12.0, 588.0, 36.0),
        style_val: "zigZag".into(),
        width_pt: 24.0,
        color: RgbColor::new(0, 0, 0),
        shadow: false,
    };
    assert!(paint_art_border_edge(&h_box, Rgba8::BLACK, &mut h_list));
    let mut v_list = PageDisplayList::new(0, 612.0, 792.0).unwrap();
    let v_box = BorderBox {
        edge: BorderEdgeKind::PageBorder,
        rect: Rect::new(12.0, 24.0, 36.0, 768.0),
        style_val: "zigZag".into(),
        width_pt: 24.0,
        color: RgbColor::new(0, 0, 0),
        shadow: false,
    };
    assert!(paint_art_border_edge(&v_box, Rgba8::BLACK, &mut v_list));
    let v_first_bb = match &v_list.commands[0] {
        DisplayCommand::StrokePath { path, .. } => path.bounding_box(),
        other => panic!("expected StrokePath, got {other:?}"),
    };
    assert!(
        v_first_bb.height() > v_first_bb.width(),
        "vertical zigZag edge tile should rotate 90 deg so height > width: {v_first_bb:?}"
    );

    assert!(!is_supported_art_border("customArtClipBorder"));
    let mut fallback_list = PageDisplayList::new(0, 612.0, 792.0).unwrap();
    let huge_edge = BorderBox {
        edge: BorderEdgeKind::PageBorder,
        rect: Rect::new(0.0, 0.0, 10_000.0, 8.0),
        style_val: "stars".into(),
        width_pt: 4.0,
        color: RgbColor::new(0, 0, 0),
        shadow: false,
    };
    assert!(paint_art_border_edge(
        &huge_edge,
        Rgba8::BLACK,
        &mut fallback_list
    ));
    assert_eq!(fallback_list.commands.len(), MAX_ART_BORDER_TILES);
}
