use super::OdtBorders;

/// Table properties parsed from `<style:table-properties>`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct OdtTableProps {
    /// Absolute table width in twips (`style:width`).
    pub width_twips: Option<i32>,
    /// Relative table width in OOXML 50ths of a percent (`style:rel-width`).
    pub rel_width_pct_50: Option<u32>,
    /// Horizontal table alignment (`"left"`, `"center"`, `"right"`).
    pub align: Option<&'static str>,
    /// Left indent in twips (`fo:margin-left`).
    pub margin_left_twips: Option<i32>,
    /// Table borders (`fo:border*`).
    pub borders: OdtBorders,
    /// Table shading (`fo:background-color`).
    pub shading_hex: Option<String>,
    /// Page break before table (`fo:break-before="page"`).
    pub break_before_page: Option<bool>,
    /// Page break after table (`fo:break-after="page"`).
    pub break_after_page: Option<bool>,
}

impl OdtTableProps {
    pub(super) fn merge_from(&mut self, overlay: &Self) {
        if let Some(v) = overlay.width_twips {
            self.width_twips = Some(v);
        }
        if let Some(v) = overlay.rel_width_pct_50 {
            self.rel_width_pct_50 = Some(v);
        }
        if let Some(v) = overlay.align {
            self.align = Some(v);
        }
        if let Some(v) = overlay.margin_left_twips {
            self.margin_left_twips = Some(v);
        }
        self.borders.merge_from(&overlay.borders);
        if let Some(v) = &overlay.shading_hex {
            self.shading_hex = Some(v.clone());
        }
        if let Some(v) = overlay.break_before_page {
            self.break_before_page = Some(v);
        }
        if let Some(v) = overlay.break_after_page {
            self.break_after_page = Some(v);
        }
    }
}

/// Table column properties parsed from `<style:table-column-properties>`.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct OdtTableColProps {
    /// Absolute column width in twips (`style:column-width`).
    pub width_twips: Option<i32>,
    /// Relative column width weight (`style:rel-column-width`).
    pub rel_width: Option<f64>,
}

impl OdtTableColProps {
    pub(super) fn merge_from(&mut self, overlay: &Self) {
        if let Some(v) = overlay.width_twips {
            self.width_twips = Some(v);
        }
        if let Some(v) = overlay.rel_width {
            self.rel_width = Some(v);
        }
    }
}

/// Table row properties parsed from `<style:table-row-properties>`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct OdtTableRowProps {
    /// Row height in twips (`style:row-height` or `style:min-row-height`).
    pub height_twips: Option<i32>,
    /// `true` when `style:row-height` specifies an exact height; `false` for minimum height.
    pub height_is_exact: bool,
    /// Prevent row splitting across pages (`fo:keep-together="always"`).
    pub cant_split: Option<bool>,
    /// Row background fill (`fo:background-color`).
    pub shading_hex: Option<String>,
}

impl OdtTableRowProps {
    /// Returns `true` when the row carries a non-transparent background fill.
    #[must_use]
    pub fn has_visible_shading(&self) -> bool {
        self.shading_hex
            .as_deref()
            .is_some_and(|hex| hex != "nil" && hex != "auto")
    }

    pub(super) fn merge_from(&mut self, overlay: &Self) {
        if let Some(v) = overlay.height_twips {
            self.height_twips = Some(v);
            self.height_is_exact = overlay.height_is_exact;
        }
        if let Some(v) = overlay.cant_split {
            self.cant_split = Some(v);
        }
        if let Some(v) = &overlay.shading_hex {
            self.shading_hex = Some(v.clone());
        }
    }
}

/// Table cell properties parsed from `<style:table-cell-properties>`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct OdtTableCellProps {
    /// Cell borders.
    pub borders: OdtBorders,
    /// Top cell padding in twips.
    pub pad_top_twips: Option<i32>,
    /// Right cell padding in twips.
    pub pad_right_twips: Option<i32>,
    /// Bottom cell padding in twips.
    pub pad_bottom_twips: Option<i32>,
    /// Left cell padding in twips.
    pub pad_left_twips: Option<i32>,
    /// Cell background fill (`"RRGGBB"` or `"nil"`).
    pub shading_hex: Option<String>,
    /// Vertical alignment (`"top"`, `"center"`, `"bottom"`).
    pub v_align: Option<&'static str>,
    /// Cell text direction (`"tbRl"` or `"btLr"`).
    pub text_direction: Option<&'static str>,
}

impl OdtTableCellProps {
    /// Returns `true` when this cell style has non-default borders or shading.
    #[must_use]
    pub fn has_visible_borders_or_shading(&self) -> bool {
        self.borders.has_visible_border()
            || self
                .shading_hex
                .as_deref()
                .is_some_and(|hex| hex != "nil" && hex != "auto")
    }

    pub(super) fn merge_from(&mut self, overlay: &Self) {
        self.borders.merge_from(&overlay.borders);
        if let Some(v) = overlay.pad_top_twips {
            self.pad_top_twips = Some(v);
        }
        if let Some(v) = overlay.pad_right_twips {
            self.pad_right_twips = Some(v);
        }
        if let Some(v) = overlay.pad_bottom_twips {
            self.pad_bottom_twips = Some(v);
        }
        if let Some(v) = overlay.pad_left_twips {
            self.pad_left_twips = Some(v);
        }
        if let Some(v) = &overlay.shading_hex {
            self.shading_hex = Some(v.clone());
        }
        if let Some(v) = overlay.v_align {
            self.v_align = Some(v);
        }
        if let Some(td) = overlay.text_direction {
            self.text_direction = Some(td);
        }
    }
}
