//! JSON + SVG preset shape template catalog shared across layout, store, and desktop UI.

use std::sync::OnceLock;

use kurbo::{BezPath, Point};
use serde::{Deserialize, Serialize};

use crate::ShapePresetKind;

const SHAPE_PRESETS_JSON: &str = include_str!("../assets/shape_presets.json");

/// Gallery category grouping in the shape picker UI.
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ShapeTemplateCategory {
    Lines = 0,
    Rectangles = 1,
    BasicShapes = 2,
    BlockArrows = 3,
    EquationShapes = 4,
    Flowchart = 5,
    StarsAndBanners = 6,
    Callouts = 7,
    ActionButtons = 8,
}

impl ShapeTemplateCategory {
    /// All 9 gallery categories in Word-matching display order.
    pub const ALL: [Self; 9] = [
        Self::Lines,
        Self::Rectangles,
        Self::BasicShapes,
        Self::BlockArrows,
        Self::EquationShapes,
        Self::Flowchart,
        Self::StarsAndBanners,
        Self::Callouts,
        Self::ActionButtons,
    ];

    /// Localization key for the category heading.
    #[must_use]
    pub const fn label_key(self) -> &'static str {
        match self {
            Self::Lines => "dialogs.insertShape.catLines",
            Self::Rectangles => "dialogs.insertShape.catRectangles",
            Self::BasicShapes => "dialogs.insertShape.catBasicShapes",
            Self::BlockArrows => "dialogs.insertShape.catBlockArrows",
            Self::EquationShapes => "dialogs.insertShape.catEquationShapes",
            Self::Flowchart => "dialogs.insertShape.catFlowchart",
            Self::StarsAndBanners => "dialogs.insertShape.catStarsAndBanners",
            Self::Callouts => "dialogs.insertShape.catCallouts",
            Self::ActionButtons => "dialogs.insertShape.catActionButtons",
        }
    }
}

/// Single SVG-described shape template loaded from `assets/shape_presets.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShapeTemplateEntry {
    /// Unique template identifier (e.g. `"line_arrow"`, `"star5"`, `"text_box"`).
    pub id: String,
    /// OOXML DrawingML `a:prstGeom/@prst` token.
    pub prst: String,
    /// Visual gallery category.
    pub category: ShapeTemplateCategory,
    /// Localization key for the shape label/tooltip.
    pub label_key: String,
    /// Embedded SVG markup describing the shape silhouette inside `viewBox="0 0 100 100"`.
    pub svg: String,
    /// `true` when the shape defaults to no solid fill (lines, brackets, braces, text box).
    #[serde(default)]
    pub default_no_fill: bool,
    /// Optional `<a:headEnd type="..."/>` arrow head at stroke start.
    #[serde(default)]
    pub head_end: Option<String>,
    /// Optional `<a:tailEnd type="..."/>` arrow head at stroke end.
    #[serde(default)]
    pub tail_end: Option<String>,
    /// `true` when inserting this template creates a `<wps:txbx>` text box.
    #[serde(default)]
    pub is_textbox: bool,
}

impl ShapeTemplateEntry {
    /// Resolves the strongly typed DrawingML [`ShapePresetKind`] for this template.
    #[must_use]
    pub fn preset_kind(&self) -> Option<ShapePresetKind> {
        ShapePresetKind::from_prst_str(&self.prst)
    }

    /// Parses this template's SVG description into a scaled [`BezPath`] of `width x height`.
    #[must_use]
    pub fn to_bez_path(&self, width: f64, height: f64) -> Option<BezPath> {
        parse_svg_to_bez_path(&self.svg, width, height)
    }
}

/// Cached catalog of built-in DrawingML shape presets loaded from `assets/shape_presets.json`.
#[derive(Debug)]
pub struct ShapeTemplateCatalog {
    entries: Vec<ShapeTemplateEntry>,
}

impl ShapeTemplateCatalog {
    fn load() -> Self {
        let entries: Vec<ShapeTemplateEntry> =
            serde_json::from_str(SHAPE_PRESETS_JSON).unwrap_or_default();
        Self { entries }
    }

    /// All template entries in gallery order.
    #[must_use]
    pub fn entries(&self) -> &[ShapeTemplateEntry] {
        &self.entries
    }

    /// Returns an iterator over entries belonging to `category`.
    pub fn by_category(
        &self,
        category: ShapeTemplateCategory,
    ) -> impl Iterator<Item = &ShapeTemplateEntry> {
        self.entries.iter().filter(move |e| e.category == category)
    }

    /// Looks up a template entry by its unique `id`.
    #[must_use]
    pub fn find_by_id(&self, id: &str) -> Option<&ShapeTemplateEntry> {
        self.entries.iter().find(|e| e.id == id)
    }

    /// Looks up the first template entry matching OOXML `prst`.
    #[must_use]
    pub fn find_by_prst(&self, prst: &str) -> Option<&ShapeTemplateEntry> {
        self.entries
            .iter()
            .find(|e| e.prst == prst && !e.is_textbox)
    }

    /// Parses and scales the template identified by `id` into `width x height`.
    #[must_use]
    pub fn bez_path_for_id(&self, id: &str, width: f64, height: f64) -> Option<BezPath> {
        self.find_by_id(id)?.to_bez_path(width, height)
    }

    /// Parses and scales the default template matching `prst` into `width x height`.
    #[must_use]
    pub fn bez_path_for_prst(&self, prst: &str, width: f64, height: f64) -> Option<BezPath> {
        self.find_by_prst(prst)?.to_bez_path(width, height)
    }
}

/// Returns the global singleton [`ShapeTemplateCatalog`].
#[must_use]
pub fn shape_template_catalog() -> &'static ShapeTemplateCatalog {
    static CATALOG: OnceLock<ShapeTemplateCatalog> = OnceLock::new();
    CATALOG.get_or_init(ShapeTemplateCatalog::load)
}

#[derive(Debug, Clone, Copy)]
enum PathToken {
    Cmd(char),
    Num(f64),
}

fn tokenize_svg_path(d: &str) -> Vec<PathToken> {
    let mut tokens = Vec::new();
    let bytes = d.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let ch = bytes[i] as char;
        if ch.is_ascii_whitespace() || ch == ',' {
            i += 1;
            continue;
        }
        if matches!(
            ch,
            'M' | 'm' | 'L' | 'l' | 'H' | 'h' | 'V' | 'v' | 'C' | 'c' | 'Q' | 'q' | 'Z' | 'z'
        ) {
            tokens.push(PathToken::Cmd(ch));
            i += 1;
            continue;
        }
        let start = i;
        if ch == '-' || ch == '+' {
            i += 1;
        }
        let mut seen_dot = false;
        while i < bytes.len() {
            let b = bytes[i] as char;
            if b.is_ascii_digit() {
                i += 1;
            } else if b == '.' && !seen_dot {
                seen_dot = true;
                i += 1;
            } else {
                break;
            }
        }
        if i == start {
            break;
        }
        if let Ok(num) = d[start..i].parse::<f64>()
            && num.is_finite()
        {
            tokens.push(PathToken::Num(num));
        }
    }
    tokens
}

struct SvgCursor {
    cur: Point,
    subpath_start: Point,
    sx: f64,
    sy: f64,
    path: BezPath,
}

impl SvgCursor {
    fn pt(&self, x: f64, y: f64) -> Point {
        Point::new(x * self.sx, y * self.sy)
    }

    fn apply_pair(&mut self, cmd: char, x: f64, y: f64) {
        let target = if cmd.is_ascii_lowercase() {
            Point::new(self.cur.x + x * self.sx, self.cur.y + y * self.sy)
        } else {
            self.pt(x, y)
        };
        if matches!(cmd, 'M' | 'm') {
            self.path.move_to(target);
            self.subpath_start = target;
        } else {
            self.path.line_to(target);
        }
        self.cur = target;
    }
}

fn read_nums(tokens: &[PathToken], idx: &mut usize, count: usize) -> Option<[f64; 6]> {
    let mut out = [0.0_f64; 6];
    for slot in out.iter_mut().take(count) {
        match tokens.get(*idx) {
            Some(PathToken::Num(v)) => {
                *slot = *v;
                *idx += 1;
            }
            _ => return None,
        }
    }
    Some(out)
}

fn apply_svg_segment(
    cursor: &mut SvgCursor,
    cmd: char,
    tokens: &[PathToken],
    idx: &mut usize,
) -> bool {
    match cmd {
        'M' | 'm' | 'L' | 'l' => {
            let Some(nums) = read_nums(tokens, idx, 2) else {
                return false;
            };
            cursor.apply_pair(cmd, nums[0], nums[1]);
        }
        'H' | 'h' => {
            let Some(nums) = read_nums(tokens, idx, 1) else {
                return false;
            };
            let nx = if cmd == 'h' {
                cursor.cur.x + nums[0] * cursor.sx
            } else {
                nums[0] * cursor.sx
            };
            cursor.cur = Point::new(nx, cursor.cur.y);
            cursor.path.line_to(cursor.cur);
        }
        'V' | 'v' => {
            let Some(nums) = read_nums(tokens, idx, 1) else {
                return false;
            };
            let ny = if cmd == 'v' {
                cursor.cur.y + nums[0] * cursor.sy
            } else {
                nums[0] * cursor.sy
            };
            cursor.cur = Point::new(cursor.cur.x, ny);
            cursor.path.line_to(cursor.cur);
        }
        'Q' | 'q' => {
            let Some(nums) = read_nums(tokens, idx, 4) else {
                return false;
            };
            let (p1, p2) = if cmd == 'q' {
                (
                    Point::new(
                        cursor.cur.x + nums[0] * cursor.sx,
                        cursor.cur.y + nums[1] * cursor.sy,
                    ),
                    Point::new(
                        cursor.cur.x + nums[2] * cursor.sx,
                        cursor.cur.y + nums[3] * cursor.sy,
                    ),
                )
            } else {
                (cursor.pt(nums[0], nums[1]), cursor.pt(nums[2], nums[3]))
            };
            cursor.path.quad_to(p1, p2);
            cursor.cur = p2;
        }
        'C' | 'c' => {
            let Some(nums) = read_nums(tokens, idx, 6) else {
                return false;
            };
            let (p1, p2, p3) = if cmd == 'c' {
                (
                    Point::new(
                        cursor.cur.x + nums[0] * cursor.sx,
                        cursor.cur.y + nums[1] * cursor.sy,
                    ),
                    Point::new(
                        cursor.cur.x + nums[2] * cursor.sx,
                        cursor.cur.y + nums[3] * cursor.sy,
                    ),
                    Point::new(
                        cursor.cur.x + nums[4] * cursor.sx,
                        cursor.cur.y + nums[5] * cursor.sy,
                    ),
                )
            } else {
                (
                    cursor.pt(nums[0], nums[1]),
                    cursor.pt(nums[2], nums[3]),
                    cursor.pt(nums[4], nums[5]),
                )
            };
            cursor.path.curve_to(p1, p2, p3);
            cursor.cur = p3;
        }
        'Z' | 'z' => {
            cursor.path.close_path();
            cursor.cur = cursor.subpath_start;
            return false;
        }
        _ => return false,
    }
    true
}

fn parse_viewbox_size(svg: &str) -> (f64, f64) {
    let Some(pos) = svg.find("viewBox=\"") else {
        return (100.0, 100.0);
    };
    let rest = &svg[pos + 9..];
    let Some(end) = rest.find('"') else {
        return (100.0, 100.0);
    };
    let nums: Vec<f64> = rest[..end]
        .split_whitespace()
        .filter_map(|s| s.parse::<f64>().ok())
        .collect();
    if nums.len() == 4 && nums[2] > 0.0 && nums[3] > 0.0 {
        (nums[2], nums[3])
    } else {
        (100.0, 100.0)
    }
}

/// Parses an SVG string (`viewBox` + one or more `<path d="..."/>`) into a scaled [`BezPath`].
#[must_use]
pub fn parse_svg_to_bez_path(svg: &str, width: f64, height: f64) -> Option<BezPath> {
    if !width.is_finite() || !height.is_finite() || width <= 0.0 || height <= 0.0 {
        return None;
    }
    let (vw, vh) = parse_viewbox_size(svg);
    let mut cursor = SvgCursor {
        cur: Point::ZERO,
        subpath_start: Point::ZERO,
        sx: width / vw,
        sy: height / vh,
        path: BezPath::new(),
    };
    let mut search_from = 0usize;
    while let Some(rel) = svg[search_from..].find("d=\"") {
        let d_start = search_from + rel + 3;
        let Some(d_len) = svg[d_start..].find('"') else {
            break;
        };
        let d_str = &svg[d_start..d_start + d_len];
        search_from = d_start + d_len + 1;
        let tokens = tokenize_svg_path(d_str);
        let mut idx = 0usize;
        let mut active_cmd = 'M';
        while idx < tokens.len() {
            match tokens[idx] {
                PathToken::Cmd(c) => {
                    active_cmd = c;
                    idx += 1;
                    if matches!(c, 'Z' | 'z') {
                        apply_svg_segment(&mut cursor, c, &tokens, &mut idx);
                    }
                }
                PathToken::Num(_) => {
                    let prev_idx = idx;
                    let cont = apply_svg_segment(&mut cursor, active_cmd, &tokens, &mut idx);
                    if active_cmd == 'M' {
                        active_cmd = 'L';
                    } else if active_cmd == 'm' {
                        active_cmd = 'l';
                    }
                    if !cont || idx == prev_idx {
                        break;
                    }
                }
            }
        }
    }
    if cursor.path.elements().is_empty() {
        None
    } else {
        Some(cursor.path)
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use crate::ShapePresetKind;

    use super::{ShapeTemplateCategory, parse_svg_to_bez_path, shape_template_catalog};

    #[test]
    fn shape_template_catalog_covers_all_categories_and_presets_with_valid_svgs() {
        let catalog = shape_template_catalog();
        assert!(!catalog.entries().is_empty());

        let mut seen_ids = BTreeSet::new();
        let mut covered_prsts = BTreeSet::new();
        for cat in ShapeTemplateCategory::ALL {
            let count = catalog.by_category(cat).count();
            assert!(count > 0, "category {cat:?} must contain templates");
        }
        for entry in catalog.entries() {
            assert!(
                seen_ids.insert(entry.id.as_str()),
                "duplicate template id `{}`",
                entry.id
            );
            assert!(
                !entry.label_key.is_empty(),
                "template `{}` missing label_key",
                entry.id
            );
            let kind = entry.preset_kind().unwrap_or_else(|| {
                panic!("template `{}` has unknown prst `{}`", entry.id, entry.prst)
            });
            covered_prsts.insert(kind);
            let path = entry
                .to_bez_path(40.0, 24.0)
                .unwrap_or_else(|| panic!("template `{}` SVG failed to parse", entry.id));
            assert!(!path.elements().is_empty());
        }
        for kind in ShapePresetKind::ALL {
            assert!(
                covered_prsts.contains(&kind),
                "ShapePresetKind::{kind:?} has no JSON template entry"
            );
        }
    }

    #[test]
    fn svg_path_parser_handles_relative_bezier_and_invalid_inputs() {
        let rel = "<svg viewBox=\"0 0 10 10\"><path d=\"m 1 2 l 3 0 h 2 v -1 q 1 1 2 2 c 0 1 -1 2 -2 2 z\"/></svg>";
        let bez = parse_svg_to_bez_path(rel, 100.0, 50.0).expect("parse relative svg");
        assert!(bez.elements().len() >= 6);

        assert!(parse_svg_to_bez_path("<svg/>", 40.0, 40.0).is_none());
        assert!(parse_svg_to_bez_path(rel, 0.0, 40.0).is_none());
        assert!(parse_svg_to_bez_path(rel, f64::NAN, 40.0).is_none());
    }
}
