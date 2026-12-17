/// Floating text-wrap mode parsed from `<style:graphic-properties>`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum OdtGraphicWrap {
    /// `<wp:wrapSquare wrapText="..."/>` (default for floating frames).
    #[default]
    SquareBothSides,
    /// `<wp:wrapSquare wrapText="left"/>`.
    SquareLeft,
    /// `<wp:wrapSquare wrapText="right"/>`.
    SquareRight,
    /// `<wp:wrapSquare wrapText="largest"/>`.
    SquareLargest,
    /// `<wp:wrapTopAndBottom/>` (`style:wrap="none"`).
    TopAndBottom,
    /// `<wp:wrapNone/>` (`style:wrap="run-through"`).
    None,
}

/// Graphic/frame properties parsed from `<style:graphic-properties>`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OdtGraphicProps {
    /// Text-wrap behavior for anchored drawings.
    pub wrap: OdtGraphicWrap,
    /// `true` when `style:run-through="background"`.
    pub behind_doc: bool,
    /// Horizontal keyword alignment (`"left"`, `"center"`, `"right"`, `"inside"`, `"outside"`).
    pub horiz_pos: Option<&'static str>,
    /// OOXML `wp:positionH/@relativeFrom`.
    pub horiz_rel: &'static str,
    /// Vertical keyword alignment (`"top"`, `"center"`, `"bottom"`).
    pub vert_pos: Option<&'static str>,
    /// OOXML `wp:positionV/@relativeFrom`.
    pub vert_rel: &'static str,
    /// Top distance from text in EMU.
    pub dist_top_emu: u32,
    /// Bottom distance from text in EMU.
    pub dist_bottom_emu: u32,
    /// Left distance from text in EMU.
    pub dist_left_emu: u32,
    /// Right distance from text in EMU.
    pub dist_right_emu: u32,
    /// Raw `fo:clip` value if present.
    pub clip: Option<String>,
    /// Alpha modulation percentage in `0..=100_000` (`draw:image-opacity`).
    pub opacity_amt: Option<i32>,
}

impl Default for OdtGraphicProps {
    fn default() -> Self {
        Self {
            wrap: OdtGraphicWrap::SquareBothSides,
            behind_doc: false,
            horiz_pos: None,
            horiz_rel: "column",
            vert_pos: None,
            vert_rel: "paragraph",
            dist_top_emu: 0,
            dist_bottom_emu: 0,
            dist_left_emu: 0,
            dist_right_emu: 0,
            clip: None,
            opacity_amt: None,
        }
    }
}

impl OdtGraphicProps {
    pub(super) fn merge_from(&mut self, overlay: &Self, explicit: &GraphicSetFlags) {
        if explicit.wrap {
            self.wrap = overlay.wrap;
        }
        if explicit.behind_doc {
            self.behind_doc = overlay.behind_doc;
        }
        if overlay.horiz_pos.is_some() {
            self.horiz_pos = overlay.horiz_pos;
        }
        if explicit.horiz_rel {
            self.horiz_rel = overlay.horiz_rel;
        }
        if overlay.vert_pos.is_some() {
            self.vert_pos = overlay.vert_pos;
        }
        if explicit.vert_rel {
            self.vert_rel = overlay.vert_rel;
        }
        if explicit.dist_top {
            self.dist_top_emu = overlay.dist_top_emu;
        }
        if explicit.dist_bottom {
            self.dist_bottom_emu = overlay.dist_bottom_emu;
        }
        if explicit.dist_left {
            self.dist_left_emu = overlay.dist_left_emu;
        }
        if explicit.dist_right {
            self.dist_right_emu = overlay.dist_right_emu;
        }
        if let Some(c) = &overlay.clip {
            self.clip = Some(c.clone());
        }
        if let Some(op) = overlay.opacity_amt {
            self.opacity_amt = Some(op);
        }
    }
}

#[derive(Debug, Clone, Copy, Default)]
pub(super) struct GraphicSetFlags {
    pub(super) wrap: bool,
    pub(super) behind_doc: bool,
    pub(super) horiz_rel: bool,
    pub(super) vert_rel: bool,
    pub(super) dist_top: bool,
    pub(super) dist_bottom: bool,
    pub(super) dist_left: bool,
    pub(super) dist_right: bool,
}
