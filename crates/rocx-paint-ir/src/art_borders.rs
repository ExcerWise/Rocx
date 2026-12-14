#![forbid(unsafe_code)]

//! Procedural vector rendering for WordprocessingML decorative art page borders
//! (`w:pgBorders/*/@w:val` beyond standard line border styles), bounded to
//! `MAX_ART_BORDER_TILES = 128` tiles per edge.

use kurbo::{BezPath, Ellipse, Point, Rect, Shape as _};
use rocx_layout::BorderBox;

use crate::{DisplayCommand, PageDisplayList, Rgba8};

const MAX_ART_BORDER_TILES: usize = 128;

#[derive(Clone, Copy, PartialEq, Eq)]
enum ArtBorderMotif {
    Apples,
    Stars,
    Hearts,
    Trees,
    Flowers,
    MapleLeaf,
    Confetti,
    Diamonds,
    Checkered,
    Zigzag,
    Wave,
    Snowflakes,
    Sun,
    Moons,
    Tribal,
    Weaving,
    PolkaDots,
    PencilsPaperclips,
}

fn classify_art_border(style_lc: &str) -> Option<ArtBorderMotif> {
    match style_lc {
        "apples" | "cherries" => Some(ArtBorderMotif::Apples),
        "stars" | "stars3d" | "starsblack" | "starsshadowed" | "starstop" | "artdecosun" => {
            Some(ArtBorderMotif::Stars)
        }
        "hearts" | "heartsgray" | "heartballoon" => Some(ArtBorderMotif::Hearts),
        "trees" | "christmastrees" | "palmsblack" | "palms" | "christmaswreath" | "holly" => {
            Some(ArtBorderMotif::Trees)
        }
        "flowersmodern1" | "flowersmodern2" | "flowersteacup" | "flowersblockprint"
        | "poinsettias" | "pansy" | "roses" | "butterflies" => Some(ArtBorderMotif::Flowers),
        "mapleleaf" | "maplemuffins" => Some(ArtBorderMotif::MapleLeaf),
        "confetti" | "confettistreamers" | "confettiwhite" | "confettioutline"
        | "firecrackers" | "partyfavor" | "balloons3colors" | "balloonshotair" | "cake"
        | "icecreamcones" => Some(ArtBorderMotif::Confetti),
        "diamondsgray" | "shadowedsquares" => Some(ArtBorderMotif::Diamonds),
        "checkered" | "checkerboard" | "chainlink" => Some(ArtBorderMotif::Checkered),
        "zigzag" | "zigzagstitch" | "tornpaper" | "tornpaperblack" => Some(ArtBorderMotif::Zigzag),
        "classicalwave" | "twistedlines1" | "twistedlines2" | "musicnotes" => {
            Some(ArtBorderMotif::Wave)
        }
        "snowflakes" | "compass" | "celticknotwork" => Some(ArtBorderMotif::Snowflakes),
        "sun" | "lightbulb" | "clocks" | "globe" => Some(ArtBorderMotif::Sun),
        "moons" | "eggs" => Some(ArtBorderMotif::Moons),
        "tribal1" | "tribal2" | "tribal3" | "tribal4" | "tribal5" | "greek" => {
            Some(ArtBorderMotif::Tribal)
        }
        "weavingangles" | "weavingbraid" | "weavingribbon" | "weavingstrips" => {
            Some(ArtBorderMotif::Weaving)
        }
        "polkadots" | "circleslines" | "ladybug" => Some(ArtBorderMotif::PolkaDots),
        "pencils" | "paperclips" | "pushpin" | "birdshouses" => {
            Some(ArtBorderMotif::PencilsPaperclips)
        }
        _ => None,
    }
}

/// Returns `true` when `style_lc` is a recognized decorative OOXML `ST_Border` art ID.
#[cfg(test)]
#[must_use]
pub(crate) fn is_supported_art_border(style_lc: &str) -> bool {
    classify_art_border(style_lc).is_some()
}

/// Renders a decorative art border edge using bounded procedural vector tiles.
/// Returns `false` if the border ID is an unrecognized rare clip-art token.
pub(crate) fn paint_art_border_edge(
    border: &BorderBox,
    color: Rgba8,
    list: &mut PageDisplayList,
) -> bool {
    let style_lc = border.style_val.to_ascii_lowercase();
    let Some(motif) = classify_art_border(&style_lc) else {
        return false;
    };
    let r = border.rect;
    let is_horiz = r.width() >= r.height();
    let span_len = if is_horiz { r.width() } else { r.height() };
    if span_len <= 1.0 || border.width_pt <= 0.0 || !border.width_pt.is_finite() {
        return true;
    }

    let tile_sz = border.width_pt.clamp(4.0, 31.0);
    let count = ((span_len / tile_sz).floor() as usize).clamp(1, MAX_ART_BORDER_TILES);
    let step = span_len / count as f64;
    let half_t = (tile_sz * 0.42).max(1.5);
    let (mid_x, mid_y) = (0.5 * (r.x0 + r.x1), 0.5 * (r.y0 + r.y1));

    for idx in 0..count {
        let cx = if is_horiz {
            r.x0 + (idx as f64 + 0.5) * step
        } else {
            mid_x
        };
        let cy = if is_horiz {
            mid_y
        } else {
            r.y0 + (idx as f64 + 0.5) * step
        };
        paint_motif_tile(motif, idx, Point::new(cx, cy), half_t, color, list);
    }
    true
}

fn paint_motif_tile(
    motif: ArtBorderMotif,
    idx: usize,
    c: Point,
    half: f64,
    color: Rgba8,
    list: &mut PageDisplayList,
) {
    match motif {
        ArtBorderMotif::Apples => paint_apple_tile(c, half, color, list),
        ArtBorderMotif::Stars => paint_star_tile(c, half, color, list),
        ArtBorderMotif::Hearts => paint_heart_tile(c, half, color, list),
        ArtBorderMotif::Trees => paint_tree_tile(c, half, color, list),
        ArtBorderMotif::Flowers => paint_flower_tile(c, half, color, list),
        ArtBorderMotif::MapleLeaf => paint_maple_tile(c, half, color, list),
        ArtBorderMotif::Confetti => paint_confetti_tile(idx, c, half, color, list),
        ArtBorderMotif::Diamonds => paint_diamond_tile(idx, c, half, color, list),
        ArtBorderMotif::Checkered => paint_checker_tile(idx, c, half, color, list),
        ArtBorderMotif::Zigzag => paint_zigzag_tile(c, half, color, list),
        ArtBorderMotif::Wave => paint_wave_tile(c, half, color, list),
        ArtBorderMotif::Snowflakes => paint_snowflake_tile(c, half, color, list),
        ArtBorderMotif::Sun => paint_sun_tile(c, half, color, list),
        ArtBorderMotif::Moons => paint_moon_tile(c, half, color, list),
        ArtBorderMotif::Tribal => paint_tribal_tile(c, half, color, list),
        ArtBorderMotif::Weaving => paint_weaving_tile(idx, c, half, color, list),
        ArtBorderMotif::PolkaDots => paint_polka_tile(c, half, color, list),
        ArtBorderMotif::PencilsPaperclips => paint_clip_tile(c, half, color, list),
    }
}

fn paint_apple_tile(c: Point, half: f64, color: Rgba8, list: &mut PageDisplayList) {
    let body = Ellipse::new((c.x, c.y + half * 0.12), (half * 0.78, half * 0.72), 0.0).to_path(0.2);
    let body_rgba = if color == Rgba8::BLACK {
        Rgba8::rgb(0xC6, 0x28, 0x28)
    } else {
        color
    };
    list.push(DisplayCommand::FillPath {
        path: body,
        color: body_rgba,
    });
    let mut leaf = BezPath::new();
    leaf.move_to((c.x, c.y - half * 0.45));
    leaf.quad_to((c.x + half * 0.35, c.y - half * 0.95), (c.x + half * 0.55, c.y - half * 0.65));
    leaf.quad_to((c.x + half * 0.25, c.y - half * 0.45), (c.x, c.y - half * 0.45));
    leaf.close_path();
    list.push(DisplayCommand::FillPath {
        path: leaf,
        color: Rgba8::rgb(0x2E, 0x7D, 0x32),
    });
}

fn paint_star_tile(c: Point, half: f64, color: Rgba8, list: &mut PageDisplayList) {
    let mut p = BezPath::new();
    for i in 0..10 {
        let ang = -std::f64::consts::FRAC_PI_2 + i as f64 * (std::f64::consts::PI / 5.0);
        let r = if i % 2 == 0 { half * 0.95 } else { half * 0.42 };
        let pt = (c.x + r * ang.cos(), c.y + r * ang.sin());
        if i == 0 {
            p.move_to(pt);
        } else {
            p.line_to(pt);
        }
    }
    p.close_path();
    list.push(DisplayCommand::FillPath { path: p, color });
}

fn paint_heart_tile(c: Point, half: f64, color: Rgba8, list: &mut PageDisplayList) {
    let mut p = BezPath::new();
    p.move_to((c.x, c.y + half * 0.85));
    p.curve_to(
        (c.x - half * 0.95, c.y + half * 0.2),
        (c.x - half * 0.85, c.y - half * 0.75),
        (c.x, c.y - half * 0.2),
    );
    p.curve_to(
        (c.x + half * 0.85, c.y - half * 0.75),
        (c.x + half * 0.95, c.y + half * 0.2),
        (c.x, c.y + half * 0.85),
    );
    p.close_path();
    list.push(DisplayCommand::FillPath { path: p, color });
}

fn paint_tree_tile(c: Point, half: f64, color: Rgba8, list: &mut PageDisplayList) {
    let canopy_rgba = if color == Rgba8::BLACK {
        Rgba8::rgb(0x1B, 0x5E, 0x20)
    } else {
        color
    };
    let mut tri = BezPath::new();
    tri.move_to((c.x, c.y - half * 0.9));
    tri.line_to((c.x + half * 0.8, c.y + half * 0.45));
    tri.line_to((c.x - half * 0.8, c.y + half * 0.45));
    tri.close_path();
    list.push(DisplayCommand::FillPath {
        path: tri,
        color: canopy_rgba,
    });
    let trunk = Rect::new(
        c.x - half * 0.16,
        c.y + half * 0.45,
        c.x + half * 0.16,
        c.y + half * 0.9,
    );
    list.push(DisplayCommand::FillPath {
        path: trunk.to_path(0.1),
        color: Rgba8::rgb(0x5D, 0x40, 0x37),
    });
}

fn paint_flower_tile(c: Point, half: f64, color: Rgba8, list: &mut PageDisplayList) {
    let pr = half * 0.34;
    let dist = half * 0.48;
    for k in 0..6 {
        let ang = k as f64 * std::f64::consts::FRAC_PI_3;
        let petal = Ellipse::new((c.x + dist * ang.cos(), c.y + dist * ang.sin()), (pr, pr), 0.0)
            .to_path(0.2);
        list.push(DisplayCommand::FillPath { path: petal, color });
    }
    let center = Ellipse::new(c, (half * 0.25, half * 0.25), 0.0).to_path(0.2);
    list.push(DisplayCommand::FillPath {
        path: center,
        color: Rgba8::rgb(0xFB, 0xC0, 0x2D),
    });
}

fn paint_maple_tile(c: Point, half: f64, color: Rgba8, list: &mut PageDisplayList) {
    let mut p = BezPath::new();
    let pts = [
        (0.0, -0.95),
        (0.22, -0.35),
        (0.85, -0.45),
        (0.45, 0.05),
        (0.75, 0.45),
        (0.15, 0.38),
        (0.0, 0.9),
        (-0.15, 0.38),
        (-0.75, 0.45),
        (-0.45, 0.05),
        (-0.85, -0.45),
        (-0.22, -0.35),
    ];
    for (i, &(x, y)) in pts.iter().enumerate() {
        let pt = (c.x + x * half, c.y + y * half);
        if i == 0 {
            p.move_to(pt);
        } else {
            p.line_to(pt);
        }
    }
    p.close_path();
    list.push(DisplayCommand::FillPath { path: p, color });
}

fn paint_confetti_tile(idx: usize, c: Point, half: f64, color: Rgba8, list: &mut PageDisplayList) {
    let palette = [
        color,
        Rgba8::rgb(0xE5, 0x39, 0x35),
        Rgba8::rgb(0x1E, 0x88, 0xE5),
        Rgba8::rgb(0xFB, 0x8C, 0x00),
    ];
    let col = palette[idx % palette.len()];
    let dx = ((idx % 3) as f64 - 1.0) * half * 0.25;
    let r = Rect::new(
        c.x + dx - half * 0.32,
        c.y - half * 0.22,
        c.x + dx + half * 0.32,
        c.y + half * 0.22,
    );
    list.push(DisplayCommand::FillPath {
        path: r.to_path(0.1),
        color: col,
    });
}

fn paint_diamond_tile(idx: usize, c: Point, half: f64, color: Rgba8, list: &mut PageDisplayList) {
    let mut p = BezPath::new();
    p.move_to((c.x, c.y - half * 0.85));
    p.line_to((c.x + half * 0.85, c.y));
    p.line_to((c.x, c.y + half * 0.85));
    p.line_to((c.x - half * 0.85, c.y));
    p.close_path();
    if idx.is_multiple_of(2) {
        list.push(DisplayCommand::FillPath { path: p, color });
    } else {
        list.push(DisplayCommand::StrokePath {
            path: p,
            color,
            width_pt: (half * 0.25).max(0.75),
        });
    }
}

fn paint_checker_tile(idx: usize, c: Point, half: f64, color: Rgba8, list: &mut PageDisplayList) {
    let s = half * 0.85;
    let r = Rect::new(c.x - s, c.y - s, c.x + s, c.y + s);
    let col = if idx.is_multiple_of(2) {
        color
    } else {
        Rgba8::rgba(color.r, color.g, color.b, (color.a as f32 * 0.35) as u8)
    };
    list.push(DisplayCommand::FillPath {
        path: r.to_path(0.1),
        color: col,
    });
}

fn paint_zigzag_tile(c: Point, half: f64, color: Rgba8, list: &mut PageDisplayList) {
    let mut p = BezPath::new();
    p.move_to((c.x - half, c.y + half * 0.5));
    p.line_to((c.x, c.y - half * 0.5));
    p.line_to((c.x + half, c.y + half * 0.5));
    list.push(DisplayCommand::StrokePath {
        path: p,
        color,
        width_pt: (half * 0.3).max(0.75),
    });
}

fn paint_wave_tile(c: Point, half: f64, color: Rgba8, list: &mut PageDisplayList) {
    let mut p = BezPath::new();
    p.move_to((c.x - half, c.y));
    p.quad_to((c.x - half * 0.5, c.y - half * 0.7), (c.x, c.y));
    p.quad_to((c.x + half * 0.5, c.y + half * 0.7), (c.x + half, c.y));
    list.push(DisplayCommand::StrokePath {
        path: p,
        color,
        width_pt: (half * 0.28).max(0.75),
    });
}

fn paint_snowflake_tile(c: Point, half: f64, color: Rgba8, list: &mut PageDisplayList) {
    let mut p = BezPath::new();
    for k in 0..3 {
        let ang = k as f64 * std::f64::consts::FRAC_PI_3;
        let dx = half * 0.85 * ang.cos();
        let dy = half * 0.85 * ang.sin();
        p.move_to((c.x - dx, c.y - dy));
        p.line_to((c.x + dx, c.y + dy));
    }
    list.push(DisplayCommand::StrokePath {
        path: p,
        color,
        width_pt: (half * 0.22).max(0.65),
    });
}

fn paint_sun_tile(c: Point, half: f64, color: Rgba8, list: &mut PageDisplayList) {
    let disc = Ellipse::new(c, (half * 0.45, half * 0.45), 0.0).to_path(0.2);
    list.push(DisplayCommand::FillPath { path: disc, color });
    let mut rays = BezPath::new();
    for k in 0..8 {
        let ang = k as f64 * std::f64::consts::FRAC_PI_4;
        rays.move_to((c.x + half * 0.6 * ang.cos(), c.y + half * 0.6 * ang.sin()));
        rays.line_to((c.x + half * 0.92 * ang.cos(), c.y + half * 0.92 * ang.sin()));
    }
    list.push(DisplayCommand::StrokePath {
        path: rays,
        color,
        width_pt: (half * 0.18).max(0.5),
    });
}

fn paint_moon_tile(c: Point, half: f64, color: Rgba8, list: &mut PageDisplayList) {
    let mut p = BezPath::new();
    p.move_to((c.x + half * 0.3, c.y - half * 0.8));
    p.curve_to(
        (c.x - half * 0.9, c.y - half * 0.5),
        (c.x - half * 0.9, c.y + half * 0.5),
        (c.x + half * 0.3, c.y + half * 0.8),
    );
    p.curve_to(
        (c.x - half * 0.25, c.y + half * 0.35),
        (c.x - half * 0.25, c.y - half * 0.35),
        (c.x + half * 0.3, c.y - half * 0.8),
    );
    p.close_path();
    list.push(DisplayCommand::FillPath { path: p, color });
}

fn paint_tribal_tile(c: Point, half: f64, color: Rgba8, list: &mut PageDisplayList) {
    let mut p = BezPath::new();
    p.move_to((c.x - half * 0.8, c.y - half * 0.7));
    p.line_to((c.x, c.y));
    p.line_to((c.x - half * 0.8, c.y + half * 0.7));
    p.move_to((c.x + half * 0.1, c.y - half * 0.7));
    p.line_to((c.x + half * 0.9, c.y));
    p.line_to((c.x + half * 0.1, c.y + half * 0.7));
    list.push(DisplayCommand::StrokePath {
        path: p,
        color,
        width_pt: (half * 0.25).max(0.75),
    });
}

fn paint_weaving_tile(idx: usize, c: Point, half: f64, color: Rgba8, list: &mut PageDisplayList) {
    let s = half * 0.85;
    let mut p = BezPath::new();
    if idx.is_multiple_of(2) {
        p.move_to((c.x - s, c.y - s));
        p.line_to((c.x + s, c.y + s));
    } else {
        p.move_to((c.x - s, c.y + s));
        p.line_to((c.x + s, c.y - s));
    }
    list.push(DisplayCommand::StrokePath {
        path: p,
        color,
        width_pt: (half * 0.35).max(0.75),
    });
}

fn paint_polka_tile(c: Point, half: f64, color: Rgba8, list: &mut PageDisplayList) {
    let dot = Ellipse::new(c, (half * 0.55, half * 0.55), 0.0).to_path(0.2);
    list.push(DisplayCommand::FillPath { path: dot, color });
}

fn paint_clip_tile(c: Point, half: f64, color: Rgba8, list: &mut PageDisplayList) {
    let r = Rect::new(c.x - half * 0.7, c.y - half * 0.4, c.x + half * 0.7, c.y + half * 0.4);
    list.push(DisplayCommand::StrokePath {
        path: r.to_path(0.1),
        color,
        width_pt: (half * 0.24).max(0.7),
    });
}

#[cfg(test)]
mod tests {
    use kurbo::Rect;
    use rocx_layout::{BorderBox, BorderEdgeKind, RgbColor};

    use super::{MAX_ART_BORDER_TILES, is_supported_art_border, paint_art_border_edge};
    use crate::{PageDisplayList, Rgba8};

    #[test]
    fn supported_art_borders_emit_bounded_vector_tiles_and_unknown_falls_back() {
        for name in [
            "apples",
            "stars",
            "hearts",
            "trees",
            "confetti",
            "diamondsgray",
            "snowflakes",
            "mapleleaf",
            "tribal1",
            "weavingbraid",
        ] {
            assert!(is_supported_art_border(name), "expected supported art border: {name}");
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
        assert!(paint_art_border_edge(&huge_edge, Rgba8::BLACK, &mut fallback_list));
        assert_eq!(fallback_list.commands.len(), MAX_ART_BORDER_TILES);
    }
}
