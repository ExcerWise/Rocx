use super::{Arc, BlockBox, PartId, RgbColor};

/// Header/footer variant role (Task 7).
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum HeaderFooterRole {
    HeaderDefault = 0,
    HeaderFirst = 1,
    HeaderEven = 2,
    FooterDefault = 3,
    FooterFirst = 4,
    FooterEven = 5,
}

/// Laid-out header or footer region (Task 7).
#[derive(Debug, Clone, PartialEq)]
pub struct HeaderFooterBox {
    /// Header/footer variant role.
    pub role: HeaderFooterRole,
    /// Owning OPC part (`word/headerN.xml` or `word/footerN.xml`).
    pub part_id: PartId,
    /// Bounding rectangle in page points.
    pub rect: kurbo::Rect,
    /// Content blocks inside the header or footer.
    pub blocks: Arc<[BlockBox]>,
}

/// Watermark backdrop geometry extracted from header VML/WordArt shapes (Task 7).
#[derive(Debug, Clone, PartialEq)]
pub struct WatermarkBox {
    /// Watermark text string.
    pub text: Arc<str>,
    /// Font family name.
    pub font_family: Arc<str>,
    /// Font size in points.
    pub font_size_pt: f32,
    /// Fill color.
    pub color: RgbColor,
    /// Opacity (`0.0..=1.0`).
    pub opacity: f32,
    /// Clockwise rotation in degrees.
    pub rotation_deg: f64,
    /// Bounding box in page points.
    pub rect: kurbo::Rect,
}
