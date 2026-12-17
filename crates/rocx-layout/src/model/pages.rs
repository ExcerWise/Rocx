use super::{
    AnchorPlacement, Arc, AuthorColorIndex, BTreeMap, BlockBox, BorderBox, Deserialize,
    HeaderFooterBox, LayoutHasher, NodeId, PartId, PositionedRun, SectionColumnBox, Serialize,
    TextDirection, WatermarkBox, hash_anchors, hash_blocks, hash_borders, hash_column,
    hash_comment_anchors, hash_comment_highlights, hash_header_footers, hash_run, hash_watermarks,
};

/// Laid-out single page in typographic points.
#[derive(Debug, Clone, PartialEq)]
pub struct PageLayout {
    /// Zero-based sequential page index in the document.
    pub page_index: usize,
    /// One-based display page number (accounting for section restarts).
    pub display_page_number: u32,
    /// Formatted page number string using section `w:pgNumType/@w:fmt`.
    pub formatted_page_number: Arc<str>,
    /// Zero-based section index owning this page.
    pub section_index: usize,
    /// Zero-based page index inside the owning section.
    pub section_page_index: usize,
    /// Total pages belonging to the owning section (`SECTIONPAGES`).
    pub section_page_count: usize,
    /// Paper width in points.
    pub width_pt: f64,
    /// Paper height in points.
    pub height_pt: f64,
    /// Effective body content rectangle after margins and header/footer push.
    pub content_rect: kurbo::Rect,
    /// True when inserted solely as a blank parity filler (`evenPage` / `oddPage`).
    pub is_blank_filler: bool,
    /// Laid-out columns on this page.
    pub columns: Arc<[SectionColumnBox]>,
    /// Vertical column divider rules (`w:cols/@w:sep`).
    pub column_separators: Arc<[BorderBox]>,
    /// Laid-out page headers.
    pub headers: Arc<[HeaderFooterBox]>,
    /// Laid-out page footers.
    pub footers: Arc<[HeaderFooterBox]>,
    /// Watermark backdrop items extracted from header shapes.
    pub watermarks: Arc<[WatermarkBox]>,
    /// Footnote blocks placed at the bottom of this page.
    pub footnotes: Arc<[BlockBox]>,
    /// Endnote blocks placed on this page.
    pub endnotes: Arc<[BlockBox]>,
    /// Footnote / endnote separator lines.
    pub note_separators: Arc<[BorderBox]>,
    /// Custom note separator / continuation story blocks painted alongside `note_separators`.
    pub note_separator_blocks: Arc<[BlockBox]>,
    /// Page-level border edges (`w:pgBorders`).
    pub page_borders: Arc<[BorderBox]>,
    /// True when `w:pgBorders/@w:zOrder` is `"front"` (default) rather than `"back"`.
    pub page_borders_in_front: bool,
    /// Resolved paper tray ID for this page (`w:sectPr/w:paperSrc/@w:first` / `@w:other`).
    pub paper_tray_id: Option<u32>,
    /// True when document protection enforces `edit="forms"` and this page's section does not disable `w:formProt`.
    pub forms_protected: bool,
    /// Anchored drawings active on this page.
    pub floating_anchors: Arc<[AnchorPlacement]>,
    /// Positioned comment highlight bands rendered behind commented spans on this page.
    pub comment_highlights: Vec<PositionedCommentHighlight>,
    /// Comment anchor points on this page for margin card alignment.
    pub comment_anchors: Vec<PageCommentAnchor>,
    /// Pre-shaped right-margin comment balloons populated in `AllMarkup` mode.
    pub comment_balloons: Vec<CommentBalloonBox>,
    /// Deterministic document-wide author name to palette slot mapping.
    pub author_colors: BTreeMap<String, AuthorColorIndex>,
    /// Margin line numbers emitted for this page (`w:sectPr/w:lnNumType`).
    pub line_numbers: Arc<[PositionedLineNumber]>,
    /// Section writing and column flow direction (`w:sectPr/w:textDirection`).
    pub text_direction: TextDirection,
}

/// Positioned line number rendered in the column margin (`w:sectPr/w:lnNumType`).
#[derive(Debug, Clone, PartialEq)]
pub struct PositionedLineNumber {
    /// One-based logical line number.
    pub number: u32,
    /// Formatted decimal line number string.
    pub text: Arc<str>,
    /// Left-edge X coordinate in page points.
    pub x_pt: f64,
    /// Baseline Y coordinate in page points.
    pub baseline_y_pt: f64,
    /// Font family name from `LineNumber` character style or document default.
    pub font_family: Arc<str>,
    /// Font size in typographic points (`9.0` fallback).
    pub font_size_pt: f32,
}

/// Positioned comment highlight rectangle inside a [`PageLayout`].
#[derive(Debug, Clone, PartialEq)]
pub struct PositionedCommentHighlight {
    /// Comment id (`w:id` string).
    pub comment_id: String,
    /// Left X coordinate in page points.
    pub x_pt: f64,
    /// Top Y coordinate in page points.
    pub y_pt: f64,
    /// Width in points.
    pub width_pt: f64,
    /// Height in points.
    pub height_pt: f64,
    /// Author palette color index.
    pub author_color: AuthorColorIndex,
}

/// Comment anchor point positioned on a [`PageLayout`] for margin comment cards.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PageCommentAnchor {
    /// Comment id (`w:id` string).
    pub comment_id: String,
    /// Owning OPC part.
    pub part_id: PartId,
    /// Paragraph node id containing the start/reference anchor.
    pub paragraph_id: NodeId,
    /// Vertical anchor position in page points.
    pub anchor_y_pt: f64,
}

/// Pre-shaped comment balloon card positioned relative to its local box origin for margin rendering.
#[derive(Debug, Clone, PartialEq)]
pub struct CommentBalloonBox {
    /// Comment id (`w:id` string).
    pub comment_id: String,
    /// Comment author display name.
    pub author: String,
    /// Deterministic author color slot.
    pub author_color: AuthorColorIndex,
    /// Anchor X coordinate on the unscaled page in points.
    pub anchor_x_pt: f64,
    /// Anchor Y coordinate on the unscaled page in points.
    pub anchor_y_pt: f64,
    /// Total height of shaped header + wrapped body text in points.
    pub content_height_pt: f64,
    /// Locally positioned text runs (header + wrapped body lines).
    pub runs: Arc<[PositionedRun]>,
}

impl PageLayout {
    /// Computes a deterministic 64-bit hash of all geometry and glyphs on this page.
    #[must_use]
    pub fn content_hash(&self) -> u64 {
        let mut h = LayoutHasher::new();
        h.write_u64(self.page_index as u64);
        h.write_u32(self.display_page_number);
        h.write_str(&self.formatted_page_number);
        h.write_u64(self.section_index as u64);
        h.write_u64(self.section_page_index as u64);
        h.write_u64(self.section_page_count as u64);
        h.write_f64(self.width_pt);
        h.write_f64(self.height_pt);
        h.write_rect(self.content_rect);
        h.write_u8(u8::from(self.is_blank_filler));
        h.write_u64(self.columns.len() as u64);
        for col in self.columns.iter() {
            hash_column(&mut h, col);
        }
        hash_borders(&mut h, &self.column_separators);
        hash_header_footers(&mut h, &self.headers);
        hash_header_footers(&mut h, &self.footers);
        hash_watermarks(&mut h, &self.watermarks);
        hash_blocks(&mut h, &self.footnotes);
        hash_blocks(&mut h, &self.endnotes);
        hash_borders(&mut h, &self.note_separators);
        if !self.note_separator_blocks.is_empty() {
            h.write_u8(0xEC);
            hash_blocks(&mut h, &self.note_separator_blocks);
        }
        hash_borders(&mut h, &self.page_borders);
        if !self.page_borders.is_empty() && !self.page_borders_in_front {
            h.write_u8(0xE9);
        }
        if let Some(tray) = self.paper_tray_id {
            h.write_u8(0xED);
            h.write_u32(tray);
        }
        if self.forms_protected {
            h.write_u8(0xEE);
        }
        hash_anchors(&mut h, &self.floating_anchors);
        hash_comment_highlights(&mut h, &self.comment_highlights);
        hash_comment_anchors(&mut h, &self.comment_anchors);
        if !self.comment_balloons.is_empty() {
            h.write_u8(0xEB);
            h.write_u64(self.comment_balloons.len() as u64);
            for cb in &self.comment_balloons {
                h.write_str(&cb.comment_id);
                h.write_str(&cb.author);
                h.write_u8(cb.author_color.0);
                h.write_f64(cb.anchor_x_pt);
                h.write_f64(cb.anchor_y_pt);
                h.write_f64(cb.content_height_pt);
                h.write_u64(cb.runs.len() as u64);
                for run in cb.runs.iter() {
                    hash_run(&mut h, run);
                }
            }
        }
        h.write_u64(self.author_colors.len() as u64);
        for (author, color) in &self.author_colors {
            h.write_str(author);
            h.write_u8(color.0);
        }
        if !self.line_numbers.is_empty() {
            h.write_u64(self.line_numbers.len() as u64);
            for ln in self.line_numbers.iter() {
                h.write_u32(ln.number);
                h.write_str(&ln.text);
                h.write_f64(ln.x_pt);
                h.write_f64(ln.baseline_y_pt);
                h.write_str(&ln.font_family);
                h.write_f32(ln.font_size_pt);
            }
        }
        if self.text_direction != TextDirection::LrTb {
            h.write_u8(self.text_direction as u8);
        }
        h.finish()
    }
}
