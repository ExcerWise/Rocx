//! Immutable `Arc`-backed document layout geometry and deterministic content hashing.

use std::collections::BTreeMap;
use std::sync::{Arc, OnceLock};

use rocx_contracts::{
    AuthorColorIndex, DocumentViewMode, EmphasisMark, FontVariationCoord, ImageEffectsSpec,
    MarkupFilter, MarkupViewMode, NodeId, ParagraphComposerMode, PartId, RevisionDecoration,
    RubyAlign, ShapeStrokeDash,
};
use rocx_fonts::{
    FontKey, GlyphSynthesis, TextDirection, VerticalLayoutMode, VerticalRunOrientation,
};
use rocx_proof::ProofSpan;
use serde::{Deserialize, Serialize};

use crate::cascade::{TabStopLeader, UnderlineStyle, VerticalAlign};
use crate::compat::CompatibilityModeClass;
use crate::drawing::CropRectFraction;
use crate::shape_geom::ShapeSubpath;
use crate::smartart::DiagramShapeBox;
use crate::text_effects::{
    EffectHashSink, LegacyTextEffects, ShapeEffectsSpec, TextEffectsSpec, TextOutlineCap,
    TextOutlineCompound, TextOutlineDash, TextOutlineJoin, TextWarpSpec,
};
use crate::theme::RgbColor;

/// Pattern preset parsed from `<w:shd w:val="..."/>` for non-solid hatches and stripes.
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ShadingPattern {
    HorzStripe = 1,
    VertStripe = 2,
    DiagStripe = 3,
    ReverseDiagStripe = 4,
    HorzCross = 5,
    DiagCross = 6,
    ThinHorzStripe = 7,
    ThinVertStripe = 8,
    ThinDiagStripe = 9,
    ThinReverseDiagStripe = 10,
    ThinHorzCross = 11,
    ThinDiagCross = 12,
}

/// Compact pattern overlay specification attached to a [`ShadingBox`].
///
/// Non-zero [`ShadingPattern`] discriminants let `Option<ShadingPatternSpec>` fit in 4 bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ShadingPatternSpec {
    /// Hatch / stripe pattern geometry.
    pub pattern: ShadingPattern,
    /// Foreground pattern stroke color (`w:shd/@w:color`).
    pub fg_color: RgbColor,
}

/// Normalized color stop for OOXML / VML gradients.
#[derive(Debug, Clone, PartialEq)]
pub struct GradientStop {
    /// Stop position in `0.0..=1.0`.
    pub pos: f64,
    /// Resolved sRGB color.
    pub color: RgbColor,
    /// Alpha opacity in `0.0..=1.0`.
    pub alpha: f32,
}

/// Non-solid or textured fill attached to a DrawingML shape (`a:gradFill`, `a:pattFill`, `a:blipFill`).
#[derive(Debug, Clone, PartialEq)]
pub enum ShapeFill {
    /// Linear gradient (`a:lin`).
    LinearGradient {
        /// Gradient direction in degrees (`a:lin/@ang / 60000`).
        angle_deg: f64,
        /// Ordered gradient stops.
        stops: Arc<[GradientStop]>,
    },
    /// Path / radial gradient (`a:path`).
    RadialGradient {
        /// Normalized horizontal center in `0.0..=1.0`.
        center_x: f64,
        /// Normalized vertical center in `0.0..=1.0`.
        center_y: f64,
        /// Ordered gradient stops.
        stops: Arc<[GradientStop]>,
    },
    /// Preset OOXML DrawingML pattern fill (`a:pattFill`).
    Pattern {
        /// Preset name (`ltHorz`, `horz`, `dkVert`, `pct25`, ...).
        preset: Arc<str>,
        /// Foreground pattern color (`a:fgClr`).
        fg_color: RgbColor,
        /// Foreground alpha in `0.0..=1.0`.
        fg_alpha: f32,
        /// Background pattern color (`a:bgClr`).
        bg_color: RgbColor,
        /// Background alpha in `0.0..=1.0`.
        bg_alpha: f32,
    },
    /// Bitmap shape fill (`a:blipFill`) with optional `<a:stretch><a:fillRect>` or `<a:tile>`.
    Blip {
        /// Owning OPC part.
        part_id: PartId,
        /// Image relationship ID (`a:blip/@r:embed`).
        rel_id: Arc<str>,
        /// Signed `<a:stretch><a:fillRect>` fractions `(left, top, right, bottom)`.
        stretch_fill_rect: Option<[f64; 4]>,
        /// Source `<a:srcRect>` crop fractions.
        crop: CropRectFraction,
        /// Opacity in `0.0..=1.0`.
        opacity: f32,
        /// True when `<a:tile>` is specified rather than `<a:stretch>`.
        tile: bool,
    },
    /// VML 1-bit pattern image fill (`<v:fill type="pattern" r:id="..." color="..." color2="..."/>`).
    VmlPatternImage {
        /// Owning OPC part.
        part_id: PartId,
        /// Image relationship ID (`r:id`, `r:embed`, or `o:relid`).
        rel_id: Arc<str>,
        /// Foreground tint color.
        fg_color: RgbColor,
        /// Foreground alpha in `0.0..=1.0`.
        fg_alpha: f32,
        /// Background tint color.
        bg_color: RgbColor,
        /// Background alpha in `0.0..=1.0`.
        bg_alpha: f32,
    },
}

/// Optional VML/image background fill attached to `<w:background>` / `<v:background>`.
#[derive(Debug, Clone, PartialEq)]
pub enum VmlBackgroundFill {
    /// Two-color 1-bit pattern image (`<v:fill type="pattern" r:id="..." color2="..."/>`).
    PatternImage {
        /// Owning OPC part (`word/document.xml`).
        part_id: PartId,
        /// Image relationship ID.
        rel_id: Arc<str>,
        /// Foreground pattern tint color (`fillcolor`).
        fg_color: RgbColor,
        /// Background pattern tint color (`color2`).
        bg_color: RgbColor,
    },
    /// Stretched page backdrop bitmap (`<v:fill type="frame" r:id="..."/>`).
    FrameImage {
        /// Owning OPC part.
        part_id: PartId,
        /// Image relationship ID.
        rel_id: Arc<str>,
    },
    /// Tiled page backdrop bitmap (`<v:fill type="tile" r:id="..."/>`).
    TileImage {
        /// Owning OPC part.
        part_id: PartId,
        /// Image relationship ID.
        rel_id: Arc<str>,
    },
    /// Linear VML background gradient (`<v:fill type="gradient"/>`).
    LinearGradient {
        /// VML gradient angle in degrees.
        angle_deg: f64,
        /// Gradient focus shift in `-1.0..=1.0` (parsed from `focus`).
        focus: f64,
        /// Gradient stops.
        stops: Arc<[GradientStop]>,
    },
    /// Radial VML background gradient (`<v:fill type="gradientRadial"/>`).
    RadialGradient {
        /// Normalized center X (`0.0..=1.0`).
        center_x: f64,
        /// Normalized center Y (`0.0..=1.0`).
        center_y: f64,
        /// Gradient stops.
        stops: Arc<[GradientStop]>,
    },
}

/// Document-level `<w:background>` / `<v:background>` backdrop specification.
#[derive(Debug, Clone, PartialEq)]
pub struct PageBackground {
    /// Solid base page color (`w:background/@w:color` or `v:background/@fillcolor`).
    pub base_color: RgbColor,
    /// Optional gradient, pattern, or picture fill layered over the sheet.
    pub fill: Option<VmlBackgroundFill>,
}

/// Complete laid-out document produced by full or incremental layout passes.
#[derive(Debug, Clone, PartialEq)]
pub struct DocumentLayout {
    /// Ordered laid-out pages (`Arc<PageLayout>` for pointer-identity reuse in Task 9).
    pub pages: Arc<[Arc<PageLayout>]>,
    /// Resolved bookmark locations (page index, formatted page number, and heading text).
    pub bookmarks: BTreeMap<String, BookmarkPageLocation>,
    /// Total section count in the document.
    pub section_count: usize,
    /// Style/theme/compatibility digest from `StyleCascade::cache_token()`.
    pub style_cache_token: [u8; 32],
    /// Compatibility mode generation for this layout pass.
    pub compat_mode_class: CompatibilityModeClass,
    /// Collected TOC entries (from headings, outline levels, and `TC` fields).
    pub toc_entries: Arc<[CollectedTocEntry]>,
    /// Collected caption entries (from paragraphs containing `SEQ <label>` fields).
    pub caption_entries: Arc<[CollectedCaptionEntry]>,
    /// Collected index entries (from `XE` fields).
    pub index_entries: Arc<[CollectedIndexEntry]>,
    /// Distinct cited source tags in document reading order (used by IEEE bibliographies).
    pub cited_tags: Arc<[String]>,
    /// Markup view mode active when this document layout was computed.
    pub markup_mode: MarkupViewMode,
    /// Reviewer and markup category visibility filter active for this document layout.
    pub markup_filter: MarkupFilter,
    /// Document canvas view mode active when this document layout was computed.
    pub view_mode: DocumentViewMode,
    /// Quantized viewport width in points (`240..=4096`) when laid out in [`DocumentViewMode::WebLayout`].
    pub viewport_width_pt: Option<u32>,
    /// Effective paragraph line-breaking composer active when this document layout was computed.
    pub paragraph_composer: ParagraphComposerMode,
    /// Optional document background (`<w:background>` / `<v:background>`).
    pub page_background: Option<PageBackground>,
    /// True when a `SKIPIF` mail-merge field evaluated to true for the active preview record.
    pub mail_merge_skipped: bool,
    /// Lazy memoized paragraph-to-page and table-presence query index derived solely from `pages`.
    #[doc(hidden)]
    pub query_index: LayoutQueryIndex,
}

#[derive(Debug, Default)]
struct LayoutQueryIndexData {
    para_pages: BTreeMap<NodeId, Vec<usize>>,
    has_tables: bool,
}

/// Lazy thread-safe query index built on first lookup from [`DocumentLayout::pages`].
#[derive(Clone, Default)]
pub struct LayoutQueryIndex {
    built: Arc<OnceLock<LayoutQueryIndexData>>,
}

impl std::fmt::Debug for LayoutQueryIndex {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LayoutQueryIndex")
            .field("initialized", &self.built.get().is_some())
            .finish()
    }
}

impl PartialEq for LayoutQueryIndex {
    fn eq(&self, _other: &Self) -> bool {
        true
    }
}

fn index_layout_blocks(
    blocks: &[BlockBox],
    page_index: usize,
    data: &mut LayoutQueryIndexData,
    depth: usize,
) {
    if depth >= 8 {
        return;
    }
    for blk in blocks {
        match blk {
            BlockBox::Paragraph(p) => {
                let pages = data.para_pages.entry(p.paragraph_id).or_default();
                if pages.last() != Some(&page_index) {
                    pages.push(page_index);
                }
                for line in p.lines.iter() {
                    for sp in line.spacers.iter() {
                        if let InlineSpacerKind::InlineDrawing(Some(d)) = &sp.kind {
                            index_drawing_box(d, page_index, data, depth + 1);
                        }
                    }
                }
            }
            BlockBox::Table(t) => {
                data.has_tables = true;
                for row in t.rows.iter() {
                    for cell in row.cells.iter() {
                        index_layout_blocks(&cell.blocks, page_index, data, depth + 1);
                    }
                }
            }
            BlockBox::SubDocument(_) => {}
        }
    }
}

fn build_layout_query_index(pages: &[Arc<PageLayout>]) -> LayoutQueryIndexData {
    let mut data = LayoutQueryIndexData::default();
    for (page_index, page) in pages.iter().enumerate() {
        for col in page.columns.iter() {
            index_layout_blocks(&col.blocks, page_index, &mut data, 0);
        }
        index_layout_blocks(&page.footnotes, page_index, &mut data, 0);
        index_layout_blocks(&page.endnotes, page_index, &mut data, 0);
        for hf in page.headers.iter().chain(page.footers.iter()) {
            index_layout_blocks(&hf.blocks, page_index, &mut data, 0);
        }
        for anc in page.floating_anchors.iter() {
            if let Some(d) = anc.drawing.as_deref() {
                index_drawing_box(d, page_index, &mut data, 0);
            }
        }
    }
    data
}

fn index_drawing_box(
    d: &DrawingBox,
    page_index: usize,
    data: &mut LayoutQueryIndexData,
    depth: usize,
) {
    index_layout_blocks(&d.textbox_blocks, page_index, data, depth);
    for shape in d.diagram_shapes.iter() {
        if let Some(extras) = shape.style_extras.as_deref()
            && !extras.composite_textbox_blocks.is_empty()
        {
            index_layout_blocks(&extras.composite_textbox_blocks, page_index, data, depth);
        }
    }
}

impl DocumentLayout {
    /// Returns total page count.
    #[must_use]
    pub fn total_pages(&self) -> usize {
        self.pages.len()
    }

    fn query_index_data(&self) -> &LayoutQueryIndexData {
        self.query_index
            .built
            .get_or_init(|| build_layout_query_index(&self.pages))
    }

    /// Returns the sorted unique page indices containing `para_id`.
    #[must_use]
    pub fn page_indices_for_paragraph(&self, para_id: NodeId) -> &[usize] {
        self.query_index_data()
            .para_pages
            .get(&para_id)
            .map_or(&[], Vec::as_slice)
    }

    /// Returns `true` if any page in this layout contains at least one table.
    #[must_use]
    pub fn has_tables(&self) -> bool {
        self.query_index_data().has_tables
    }

    /// Computes a deterministic 64-bit hash over the entire document layout.
    #[must_use]
    pub fn layout_hash(&self) -> u64 {
        let mut h = LayoutHasher::new();
        h.write_u64(self.pages.len() as u64);
        for page in self.pages.iter() {
            h.write_u64(page.content_hash());
        }
        h.write_u64(self.section_count as u64);
        h.write_bytes(&self.style_cache_token);
        h.write_u8(self.compat_mode_class as u8);
        h.write_u8(self.markup_mode as u8);
        h.write_u64(self.markup_filter.fingerprint());
        h.write_u8(self.view_mode as u8);
        match self.viewport_width_pt {
            Some(width_pt) => {
                h.write_u8(1);
                h.write_u32(width_pt);
            }
            None => h.write_u8(0),
        }
        if self.paragraph_composer != ParagraphComposerMode::Greedy {
            h.write_u8(self.paragraph_composer as u8);
        }
        h.write_u64(self.bookmarks.len() as u64);
        for (name, loc) in &self.bookmarks {
            h.write_str(name);
            h.write_str(loc.part_id.as_str());
            h.write_u64(loc.paragraph_id.0);
            h.write_u64(loc.page_index as u64);
            h.write_str(&loc.display_page_number);
            h.write_u64(loc.end_page_index as u64);
            h.write_str(&loc.end_display_page_number);
            h.write_str(&loc.text);
        }
        h.write_u64(self.toc_entries.len() as u64);
        for toc in self.toc_entries.iter() {
            h.write_u8(toc.level);
            h.write_str(toc.number_prefix.as_deref().unwrap_or(""));
            h.write_str(&toc.title);
            h.write_str(toc.bookmark.as_deref().unwrap_or(""));
            h.write_u64(toc.page_index as u64);
            h.write_str(&toc.page_number);
            h.write_u64(toc.target_paragraph_id.0);
            h.write_str(toc.tc_identifier.as_deref().unwrap_or(""));
        }
        h.write_u64(self.caption_entries.len() as u64);
        for cap in self.caption_entries.iter() {
            h.write_str(&cap.label);
            h.write_u32(cap.seq_value);
            h.write_str(&cap.text);
            h.write_str(cap.bookmark.as_deref().unwrap_or(""));
            h.write_u64(cap.page_index as u64);
            h.write_str(&cap.page_number);
            h.write_u64(cap.paragraph_id.0);
        }
        h.write_u64(self.index_entries.len() as u64);
        for idx in self.index_entries.iter() {
            h.write_str(&idx.text);
            h.write_str(&idx.main_entry);
            h.write_str(idx.sub_entry.as_deref().unwrap_or(""));
            h.write_str(idx.sub_sub_entry.as_deref().unwrap_or(""));
            h.write_str(idx.cross_ref_text.as_deref().unwrap_or(""));
            h.write_str(idx.range_bookmark.as_deref().unwrap_or(""));
            h.write_u8(u8::from(idx.bold_page));
            h.write_u8(u8::from(idx.italic_page));
            h.write_str(idx.entry_type.as_deref().unwrap_or(""));
            h.write_u64(idx.page_index as u64);
            h.write_str(&idx.page_number);
            h.write_u64(idx.paragraph_id.0);
        }
        h.write_u64(self.cited_tags.len() as u64);
        for tag in self.cited_tags.iter() {
            h.write_u64(tag.len() as u64);
            h.write_str(tag);
        }
        if let Some(bg) = &self.page_background {
            h.write_u8(0xE7);
            hash_page_background(&mut h, bg);
        }
        h.finish()
    }
}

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

/// Laid-out column box inside a page.
#[derive(Debug, Clone, PartialEq)]
pub struct SectionColumnBox {
    /// Zero-based column index.
    pub column_index: usize,
    /// Column bounds in page points.
    pub rect: kurbo::Rect,
    /// Blocks laid out inside this column.
    pub blocks: Arc<[BlockBox]>,
}

/// Laid-out master-document subdocument placeholder card (`<w:subDoc>`).
#[derive(Debug, Clone, PartialEq)]
pub struct SubDocumentBox {
    /// Owning OPC part (`word/document.xml`).
    pub part_id: PartId,
    /// Canonical `NodeId` of `<w:subDoc>`.
    pub node_id: NodeId,
    /// Authored relationship ID (`r:id`).
    pub rel_id: String,
    /// Verbatim `External` target path from `REL_TYPE_SUBDOCUMENT` (never auto-fetched).
    pub target_path: String,
    /// Outer bounding rectangle of the placeholder card in page points.
    pub rect: kurbo::Rect,
    /// Whether this subdocument is marked locked by the active session/overlay.
    pub locked: bool,
}

/// Top-level or cell block box.
#[derive(Debug, Clone, PartialEq)]
pub enum BlockBox {
    /// Laid-out paragraph fragment.
    Paragraph(Arc<ParagraphBox>),
    /// Laid-out table fragment (populated by Task 6).
    Table(Arc<TableBox>),
    /// Laid-out master-document subdocument placeholder card.
    SubDocument(Arc<SubDocumentBox>),
}

impl BlockBox {
    /// Returns outer bounding rectangle of this block in page coordinates.
    #[must_use]
    pub fn rect(&self) -> kurbo::Rect {
        match self {
            Self::Paragraph(p) => p.rect,
            Self::Table(t) => t.rect,
            Self::SubDocument(s) => s.rect,
        }
    }

    /// Returns canonical `NodeId` of this block.
    #[must_use]
    pub fn node_id(&self) -> NodeId {
        match self {
            Self::Paragraph(p) => p.paragraph_id,
            Self::Table(t) => t.node_id,
            Self::SubDocument(s) => s.node_id,
        }
    }

    /// Returns owning OPC `PartId`.
    #[must_use]
    pub fn part_id(&self) -> &PartId {
        match self {
            Self::Paragraph(p) => &p.part_id,
            Self::Table(t) => &t.part_id,
            Self::SubDocument(s) => &s.part_id,
        }
    }
}

/// Laid-out paragraph (or single-page fragment of a split paragraph).
#[derive(Debug, Clone, PartialEq)]
pub struct ParagraphBox {
    /// Owning OPC part (`word/document.xml`, header, footer, footnote, endnote).
    pub part_id: PartId,
    /// Canonical `NodeId` of `<w:p>`.
    pub paragraph_id: NodeId,
    /// Effective resolved `styleId` (for `contextualSpacing` and diagnostics).
    pub style_id: Option<Arc<str>>,
    /// Outer visual rectangle including border padding.
    pub rect: kurbo::Rect,
    /// Inner text-flow rectangle (excluding spacing before/after).
    pub content_rect: kurbo::Rect,
    /// Total final-markup UTF-16 length of this paragraph (`project_final_paragraph_text`).
    pub utf16_len: u32,
    /// Paragraph base direction (`w:bidi`).
    pub is_rtl: bool,
    /// Line height used for caret positioning on an empty paragraph.
    pub empty_line_height_pt: f64,
    /// Baseline Y coordinate used for caret positioning on an empty paragraph.
    pub empty_baseline_y_pt: f64,
    /// Caret X coordinate used for caret positioning on an empty paragraph.
    pub empty_caret_x_pt: f64,
    /// Visual lines inside this paragraph fragment.
    pub lines: Arc<[LineBox]>,
    /// Paragraph borders (`w:pBdr`) active for this fragment.
    pub borders: Arc<[BorderBox]>,
    /// Paragraph background shading (`w:shd`).
    pub shadings: Arc<[ShadingBox]>,
    /// Proofing diagnostics attached to this paragraph.
    pub proof_spans: Arc<[ProofSpan]>,
    /// Proofing squiggles mapped to visual line X intervals.
    pub proof_squiggles: Arc<[PositionedProofSpan]>,
    /// Effective `space_before` in points after contextual/page-top collapse.
    pub space_before_collapsed_pt: f64,
    /// Effective `space_after` in points after contextual collapse.
    pub space_after_collapsed_pt: f64,
    /// True when `w:contextualSpacing` collapsed an adjacent gap on this paragraph.
    pub contextual_spacing_applied: bool,
    /// Resolved `w:keepNext` flag.
    pub keep_next: bool,
    /// Resolved `w:keepLines` flag.
    pub keep_lines: bool,
    /// Resolved `w:pageBreakBefore` flag.
    pub page_break_before: bool,
    /// Vertical flow mode for this paragraph (`Horizontal` when normal `lrTb` / `horz`).
    pub vertical_mode: VerticalLayoutMode,
    /// SDT control metadata attached to or inside this paragraph.
    pub sdt_controls: Arc<[SdtControlBox]>,
}

/// Laid-out picture bullet image attached to a list paragraph's first [`LineBox`].
#[derive(Debug, Clone, PartialEq)]
pub struct ListMarkerImage {
    /// Owning numbering part (`word/numbering.xml`).
    pub numbering_part_id: PartId,
    /// Relationship ID inside `word/_rels/numbering.xml.rels` (`v:imagedata/@r:id` or `a:blip/@r:embed`).
    pub rel_id: Arc<str>,
    /// Target visual bounding rectangle in page points.
    pub rect: kurbo::Rect,
}

/// Visual line inside a [`ParagraphBox`].
#[derive(Debug, Clone, PartialEq)]
pub struct LineBox {
    /// Zero-based line index within the whole paragraph.
    pub line_index: usize,
    /// Bounding box in page points (`x0..x1`, `y0..y1`).
    pub rect: kurbo::Rect,
    /// Baseline vertical coordinate in page points.
    pub baseline_y_pt: f64,
    /// Maximum ascender height above baseline in points.
    pub ascent_pt: f64,
    /// Maximum descender depth below baseline in points (positive).
    pub descent_pt: f64,
    /// Paragraph base BiDi direction for this line.
    pub is_rtl: bool,
    /// True when this is the terminal line of the paragraph.
    pub is_last_line_of_paragraph: bool,
    /// True when terminated by a manual break (`w:br` / `w:cr`).
    pub ended_by_manual_break: bool,
    /// True when terminated by a page break (`w:br w:type="page"`).
    pub ended_by_page_break: bool,
    /// True when terminated by an automatic hyphen break (`false` by default).
    pub ended_with_hyphen: bool,
    /// Inclusive logical start UTF-16 offset within the paragraph.
    pub utf16_start: u32,
    /// Exclusive logical end UTF-16 offset within the paragraph.
    pub utf16_end: u32,
    /// Visually ordered runs (`left -> right` by `x_pt`).
    pub runs: Arc<[PositionedRun]>,
    /// Inline spacers (tabs, drawings, note references, equations, breaks, hidden ranges).
    pub spacers: Arc<[InlineSpacerBox]>,
    /// Optional picture bullet image (`w:numPicBullet` / `w:lvlPicBulletId`) on line 0.
    pub list_bullet_image: Option<Arc<ListMarkerImage>>,
    /// Tab leader fills on this line.
    pub tab_leaders: Arc<[TabLeaderBox]>,
    /// Inline run shading and highlight rectangles.
    pub shadings: Arc<[ShadingBox]>,
    /// Inline run borders (`w:rPr/w:bdr`).
    pub inline_borders: Arc<[BorderBox]>,
    /// Non-printing formatting mark overlays on this line (`·`, `°`, `→`, `↵`, `¶`, breaks, BiDi).
    pub formatting_marks: Arc<[FormattingMarkBox]>,
    /// Visual proofing squiggle intervals on this line.
    pub proof_squiggles: Arc<[PositionedProofSpan]>,
    /// Resolved non-empty BCP-47 language spans (by UTF-16 range) on this line.
    pub language_spans: Arc<[PositionedLanguageSpan]>,
    /// Whether this line has visible or collapsed tracked changes requiring a margin change bar.
    pub has_change_bar: bool,
    /// Author color for the margin change bar when `has_change_bar` is true.
    pub change_bar_author_color: Option<AuthorColorIndex>,
    /// Vertical line-flow / glyph-orientation mode active on this line.
    pub vertical_mode: VerticalLayoutMode,
}

/// Semantic kind of non-printing formatting mark attached to a [`LineBox`].
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FormattingMarkKind {
    /// Ordinary ASCII space (`U+0020`, rendered as `·`).
    Space = 0,
    /// Non-breaking space (`U+00A0`, rendered as `°`).
    NonBreakingSpace = 1,
    /// Horizontal tab (`w:tab` / `\t`, rendered as `→`).
    Tab = 2,
    /// Manual line break (`w:br` / `w:cr`, rendered as `↵`).
    LineBreak = 3,
    /// Trailing paragraph mark (`¶`).
    ParagraphMark = 4,
    /// Explicit page break (`w:br w:type="page"`).
    PageBreak = 5,
    /// Section break (`w:pPr/w:sectPr`).
    SectionBreak = 6,
    /// Explicit BiDi control character or `w:dir`/`w:bdo` directional marker.
    BidiControl = 7,
}

/// Positioned non-printing formatting mark metadata on a [`LineBox`].
///
/// Emitted purely as overlay metadata without altering glyph advances or line geometry.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FormattingMarkBox {
    /// Semantic kind of formatting mark.
    pub kind: FormattingMarkKind,
    /// Horizontal origin in page points.
    pub x_pt: f64,
    /// Baseline vertical coordinate in page points.
    pub baseline_y_pt: f64,
    /// Effective font size in points at this mark position.
    pub font_size_pt: f64,
    /// Horizontal advance width in points (`0.0` for zero-width marks/breaks).
    pub advance_pt: f64,
}

/// Origin classification for a [`PositionedRun`].
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PositionedRunKind {
    /// Normal editable document text run.
    Text = 0,
    /// Non-editable list bullet/number marker (`numbering.xml`).
    ListMarker = 1,
    /// Dynamically evaluated field result (`PAGE`, `NUMPAGES`, `TOC`, `REF`, ...).
    FieldResult = 2,
    /// SDT or legacy form-field synthetic control glyph (e.g. checkbox).
    SdtControl = 3,
    /// Zero-width hidden run (`w:vanish` or `TC`/`XE`) preserving UTF-16 source mapping.
    Hidden = 4,
    /// Synthetic visual `"-"` glyph emitted by automatic hyphenation (`utf16_len == 0`).
    SyntheticHyphen = 5,
}

/// Out-of-line optional payload keeping [`PositionedRun`] within 160 bytes.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct PositionedRunExtras {
    /// Active variable-font axis coordinates for outline rendering (`None` for static runs).
    pub variation_coords: Option<Arc<Vec<FontVariationCoord>>>,
    /// Literal UTF-8 text backing synthetic, field, list marker, chart, diagram, and balloon runs.
    pub synthetic_text: Option<Arc<String>>,
    /// Cascaded Word 2010 `w14:*` rich text effects (`glow`, `shadow`, `reflection`, etc.).
    pub text_effects: Option<Arc<TextEffectsSpec>>,
}

impl PositionedRunExtras {
    /// Packs optional run extras, returning `None` when every field is `None`.
    #[must_use]
    pub fn pack(
        variation_coords: Option<Arc<Vec<FontVariationCoord>>>,
        synthetic_text: Option<Arc<String>>,
        text_effects: Option<Arc<TextEffectsSpec>>,
    ) -> Option<Arc<Self>> {
        if variation_coords.is_none() && synthetic_text.is_none() && text_effects.is_none() {
            return None;
        }
        Some(Arc::new(Self {
            variation_coords,
            synthetic_text,
            text_effects,
        }))
    }
}

/// Single homogeneous positioned glyph run inside a [`LineBox`].
///
/// Every slice preserves exact per-sub-run `font_key` and `synthesis` from
/// `ShapedRun::font_spans` plus source `(part_id, paragraph_id, utf16_start, utf16_len, is_rtl, x_pt, width_pt)`
/// for Task 9 caret geometry and hit-testing.
#[derive(Debug, Clone, PartialEq)]
pub struct PositionedRun {
    /// Owning OPC part.
    pub part_id: PartId,
    /// Owning `<w:p>` `NodeId`.
    pub paragraph_id: NodeId,
    /// Starting UTF-16 code-unit offset inside the paragraph's final projection.
    pub utf16_start: u32,
    /// Length in UTF-16 code units inside the paragraph's final projection.
    pub utf16_len: u32,
    /// Visual direction of this run after UAX #9 BiDi resolution (`true` = RTL).
    pub is_rtl: bool,
    /// Visual left edge in page points.
    pub x_pt: f64,
    /// Baseline Y coordinate in page points.
    pub baseline_y_pt: f64,
    /// Total visual width in points (`0.0` for hidden runs).
    pub width_pt: f64,
    /// Ascent above baseline in points.
    pub ascent_pt: f64,
    /// Descent below baseline in points.
    pub descent_pt: f64,
    /// Exact font face key from `ShapedFontSpan::font_key`.
    pub font_key: FontKey,
    /// Effective font size in points.
    pub font_size_pt: f32,
    /// Synthetic bold/italic metadata from `ShapedFontSpan::synthesis`.
    pub synthesis: GlyphSynthesis,
    /// Resolved foreground RGB color (defaults to black `#000000`).
    pub color: RgbColor,
    /// Underline style.
    pub underline: UnderlineStyle,
    /// Optional explicit underline color (`None` = use foreground color).
    pub underline_color: Option<RgbColor>,
    /// Single strikethrough flag.
    pub strike: bool,
    /// Double strikethrough flag.
    pub double_strike: bool,
    /// Baseline shift in points (`w:position`).
    pub baseline_shift_pt: f32,
    /// Script vertical alignment (`Baseline`, `Superscript`, `Subscript`).
    pub vertical_align: VerticalAlign,
    /// Origin kind (`Text`, `ListMarker`, `FieldResult`, `SdtControl`, `Hidden`).
    pub kind: PositionedRunKind,
    /// Revision markup styling attached when rendering in `AllMarkup` mode.
    pub revision_decoration: Option<RevisionDecoration>,
    /// Sanitized hyperlink URL or internal `#bookmark` target if wrapped in a link.
    pub hyperlink_target: Option<Arc<String>>,
    /// Visual left-to-right positioned glyph slots.
    pub glyphs: Arc<[GlyphPositionSlot]>,
    /// Out-of-line variable-font coordinates, synthetic text, and `w14:*` text effects.
    pub extras: Option<Arc<PositionedRunExtras>>,
    /// Vertical glyph orientation for runs inside vertical lines or rotated table cells.
    pub vertical_orientation: VerticalRunOrientation,
    /// East Asian emphasis mark (`w:rPr/w:em`).
    pub emphasis_mark: EmphasisMark,
    /// Legacy WordprocessingML run effect flags (`w:shadow`, `w:emboss`, `w:imprint`, `w:outline`).
    pub legacy_effects: LegacyTextEffects,
}

impl PositionedRun {
    /// Active variable-font axis coordinates for outline rendering.
    #[must_use]
    pub fn variation_coords(&self) -> &[FontVariationCoord] {
        self.extras
            .as_deref()
            .and_then(|e| e.variation_coords.as_deref())
            .map_or(&[], Vec::as_slice)
    }

    /// Literal UTF-8 text backing synthetic, field, list marker, chart, diagram, and balloon runs.
    #[must_use]
    pub fn synthetic_text(&self) -> Option<&str> {
        self.extras
            .as_deref()
            .and_then(|e| e.synthetic_text.as_deref())
            .map(String::as_str)
    }

    /// Cascaded Word 2010 `w14:*` rich text effects (`None` when no `w14` effects apply).
    #[must_use]
    pub fn text_effects(&self) -> Option<&TextEffectsSpec> {
        self.extras
            .as_deref()
            .and_then(|e| e.text_effects.as_deref())
    }
}

/// Compact positioned glyph slot (`<= 32` bytes on 64-bit).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GlyphPositionSlot {
    /// OpenType glyph index in the owning run's `font_key`.
    pub glyph_id: u32,
    /// Logical UTF-16 code-unit offset inside the owning paragraph.
    pub cluster_utf16: u32,
    /// Horizontal glyph origin in page points.
    pub x_pt: f32,
    /// Baseline vertical glyph origin in page points.
    pub y_pt: f32,
    /// Horizontal glyph advance in points (for caret/hit-test interpolation).
    pub advance_pt: f32,
    /// UTF-16 code units covered by this glyph cluster (`1`, `2`, or ligature count).
    pub utf16_len: u16,
}

/// Kind of inert OLE attachment or media card in the layout tree.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AttachmentCardKind {
    /// Inert binary OLE attachment (`<w:object>` -> `word/embeddings/*.bin`).
    OleObject,
    /// Embedded local audio card (`<a:audioFile>`).
    Audio,
    /// Embedded local video card (`<a:videoFile>`).
    Video,
    /// Sanitized online media link card (`https://`/`http://`, never auto-fetched).
    OnlineMedia,
}

/// Laid-out inert OLE attachment or media poster overlay metadata and shaped runs.
#[derive(Debug, Clone, PartialEq)]
pub struct InlineAttachmentCard {
    /// Target `<w:object>` or `<w:drawing>` `NodeId`.
    pub node_id: NodeId,
    /// Owning OPC part.
    pub part_id: PartId,
    /// Card classification (`OleObject`, `Audio`, `Video`, `OnlineMedia`).
    pub kind: AttachmentCardKind,
    /// Display filename or media title.
    pub label: Arc<str>,
    /// Short uppercase kind badge (`"PDF"`, `"MP4"`, `"WEB"`, `"OLE"`, etc.).
    pub kind_badge: Arc<str>,
    /// Human-readable size or host subtitle (`"12 KB"`, `"example.com"`).
    pub size_label: Arc<str>,
    /// Optional relationship ID pointing to embedded payload or link target.
    pub rel_id: Option<Arc<str>>,
    /// Bounding rectangle in page points.
    pub rect: kurbo::Rect,
    /// Pre-shaped badge/label/subtitle glyph runs in page coordinates.
    pub runs: Arc<[PositionedRun]>,
}

/// Kind of non-glyph inline spacer inside a [`LineBox`].
#[derive(Debug, Clone, PartialEq)]
pub enum InlineSpacerKind {
    /// Tab character (`w:tab` / `\t`).
    Tab,
    /// Inline DrawingML picture/shape (`w:drawing/wp:inline`).
    InlineDrawing(Option<Arc<DrawingBox>>),
    /// Inert OLE binary attachment card (`<w:object>`).
    AttachmentCard(Arc<InlineAttachmentCard>),
    /// Footnote or endnote reference mark.
    NoteReference {
        /// Referenced note ID.
        note_id: i32,
        /// `true` for footnote, `false` for endnote.
        is_footnote: bool,
    },
    /// Inline OMML math equation (`m:oMath`).
    Equation(Option<Arc<MathLayoutBox>>),
    /// East Asian phonetic guide (`w:ruby`).
    Ruby(Option<Arc<RubyLayoutBox>>),
    /// Hidden atom (`w:vanish` or `w:softHyphen`).
    Hidden,
    /// Manual line break (`w:br` / `w:cr`).
    LineBreak,
    /// Page break (`w:br w:type="page"`).
    PageBreak,
    /// Column break (`w:br w:type="column"`).
    ColumnBreak,
}

/// Inline atom spacer preserving exact `(part_id, paragraph_id, utf16_start, utf16_len, is_rtl, x_pt, width_pt)`.
#[derive(Debug, Clone, PartialEq)]
pub struct InlineSpacerBox {
    /// Owning OPC part.
    pub part_id: PartId,
    /// Owning `<w:p>` `NodeId`.
    pub paragraph_id: NodeId,
    /// Atom element `NodeId`.
    pub node_id: NodeId,
    /// Logical UTF-16 start offset inside paragraph.
    pub utf16_start: u32,
    /// Logical UTF-16 length (`1` for tab/break/drawing/noteRef, `>= 0` for hidden).
    pub utf16_len: u32,
    /// Resolved visual BiDi direction at this atom.
    pub is_rtl: bool,
    /// Visual left edge in page points.
    pub x_pt: f64,
    /// Visual top edge in page points.
    pub y_pt: f64,
    /// Visual width in points.
    pub width_pt: f64,
    /// Visual height in points.
    pub height_pt: f64,
    /// Spacer kind and optional payload.
    pub kind: InlineSpacerKind,
}

/// Tab leader fill record aligned to a shared horizontal grid.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TabLeaderBox {
    /// Bounding rectangle of the tab gap in page points.
    pub rect: kurbo::Rect,
    /// Baseline Y coordinate in page points.
    pub baseline_y_pt: f64,
    /// Leader style (`Dot`, `Hyphen`, `Underscore`, `Heavy`, `MiddleDot`).
    pub leader: TabStopLeader,
    /// Leader Unicode scalar (`'.'`, `'-'`, `'_'`, `'·'`).
    pub leader_char: char,
    /// Horizontal offset from `rect.x0` to first leader glyph on shared grid.
    pub offset_pt: f64,
    /// Advance width of one leader glyph in points.
    pub advance_pt: f64,
    /// Number of leader glyphs to emit.
    pub glyph_count: usize,
    /// Font face key used for leader glyph.
    pub font_key: FontKey,
    /// Font size in points.
    pub font_size_pt: f32,
    /// Synthetic bold/italic metadata for leader glyph.
    pub synthesis: GlyphSynthesis,
    /// Glyph ID of `leader_char` in `font_key`.
    pub glyph_id: u32,
    /// Leader foreground color.
    pub color: RgbColor,
}

/// Semantic role of a [`BorderBox`].
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BorderEdgeKind {
    Top = 0,
    Left = 1,
    Bottom = 2,
    Right = 3,
    Between = 4,
    Bar = 5,
    ColumnSeparator = 6,
    NoteSeparator = 7,
    PageBorder = 8,
    InlineRun = 9,
    TableCell = 10,
    TableCellTl2Br = 11,
    TableCellTr2Bl = 12,
}

/// Laid-out border segment in page coordinates.
#[derive(Debug, Clone, PartialEq)]
pub struct BorderBox {
    /// Border edge role.
    pub edge: BorderEdgeKind,
    /// Visual stroke rectangle in page points.
    pub rect: kurbo::Rect,
    /// OOXML `ST_Border` style string (`"single"`, `"double"`, `"dotted"`, `"dashed"`, ...).
    pub style_val: Arc<str>,
    /// Authored stroke thickness in points.
    pub width_pt: f64,
    /// Resolved RGB stroke color.
    pub color: RgbColor,
    /// Drop shadow flag (`w:shadow`).
    pub shadow: bool,
}

/// Origin classification for a [`ShadingBox`].
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ShadingKind {
    Paragraph = 0,
    Run = 1,
    Highlight = 2,
    TableCell = 3,
}

/// Background fill rectangle in page points.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ShadingBox {
    /// Fill rectangle in page points.
    pub rect: kurbo::Rect,
    /// Resolved RGB fill color.
    pub color: RgbColor,
    /// Shading source role.
    pub kind: ShadingKind,
    /// Optional non-solid stripe/hatch pattern overlay.
    pub pattern: Option<ShadingPatternSpec>,
}

/// Proofing diagnostic mapped onto a single visual line X interval.
#[derive(Debug, Clone, PartialEq)]
pub struct PositionedProofSpan {
    /// Original proofing span with UTF-16 offsets, category, severity, and suggestions.
    pub span: ProofSpan,
    /// Zero-based line index within the owning paragraph.
    pub line_index: usize,
    /// Left X coordinate in page points.
    pub x_pt: f64,
    /// Visual width in points.
    pub width_pt: f64,
    /// Baseline Y coordinate in page points.
    pub baseline_y_pt: f64,
}

/// UTF-16 range and resolved BCP-47 language tag (`w:lang/@w:val`) for a segment on a [`LineBox`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PositionedLanguageSpan {
    /// Starting UTF-16 code-unit offset inside the paragraph's final projection.
    pub utf16_start: u32,
    /// Length in UTF-16 code units inside the paragraph's final projection.
    pub utf16_len: u32,
    /// Effective resolved BCP-47 language tag (`w:lang/@w:val`).
    pub lang: Arc<str>,
}

/// Resolved SDT metadata exposed alongside a paragraph for UI/accessibility/testing.
#[derive(Debug, Clone, PartialEq)]
pub struct SdtControlBox {
    /// Canonical `NodeId` of `<w:sdt>` or `<w:fldChar>` (for legacy form fields).
    pub node_id: NodeId,
    /// Control type (`"checkbox"`, `"date"`, `"dropDownList"`, `"comboBox"`, `"plainText"`, `"richText"`, `"picture"`, `"legacyCheckBox"`, ...).
    pub control_kind: Arc<str>,
    /// Optional `<w:alias/@w:val>`.
    pub alias: Option<Arc<str>>,
    /// Optional `<w:tag/@w:val>`.
    pub tag: Option<Arc<str>>,
    /// Resolved display value (e.g. checkbox glyph or dropdown display text).
    pub display_value: Arc<str>,
    /// Checked state when control is a checkbox (`w14:checkbox` or `w:checkBox`).
    pub checked: Option<bool>,
    /// UTF-16 character range `[start, end)` within the owning paragraph when inline (`None` for block SDTs).
    pub utf16_range: Option<(u32, u32)>,
    /// Resolved page-coordinate bounding rectangle in points.
    pub rect: kurbo::Rect,
    /// Lock policy (`<w:lock>`).
    pub lock: rocx_store::ContentControlLock,
    /// True when `<w:showingPlcHdr/>` placeholder prompt is currently shown.
    pub is_placeholder: bool,
    /// List choices `(display_text, value)` for `dropDownList` / `comboBox` controls.
    pub items: Arc<[(String, String)]>,
    /// Display format for `Date` controls (`<w:dateFormat>`).
    pub date_format: Option<String>,
    /// Optional explicit tab index (`<w:tabIndex>`).
    pub tab_index: Option<u32>,
    /// Live form validation error message, if validation currently fails.
    pub validation_error: Option<String>,
}

/// Anchored float placement record (populated in full by Task 8).
#[derive(Debug, Clone, PartialEq)]
pub struct AnchorPlacement {
    /// Anchor element `NodeId`.
    pub node_id: NodeId,
    /// Bounding box in page points.
    pub rect: kurbo::Rect,
    /// Behind document text (`behindDoc="1"`).
    pub behind_doc: bool,
    /// Overlap allowed (`allowOverlap="1"`).
    pub allow_overlap: bool,
    /// Tight/through wrap polygon vertices in page points.
    pub wrap_polygon_pt: Arc<[kurbo::Point]>,
    /// Optional drawing box payload.
    pub drawing: Option<Arc<DrawingBox>>,
}

/// Settled bookmark location across pages (used by `REF`, `PAGEREF`, `TOC`, and `INDEX \r`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BookmarkPageLocation {
    /// Bookmark name (`w:bookmarkStart/@w:name`).
    pub name: String,
    /// Owning OPC part.
    pub part_id: PartId,
    /// Paragraph containing the bookmark start.
    pub paragraph_id: NodeId,
    /// Zero-based page index where the bookmark starts.
    pub page_index: usize,
    /// Settled formatted page number string (e.g., `"1"` or `"iv"`).
    pub display_page_number: String,
    /// Zero-based page index where the bookmark ends (`page_index` when closed on same page).
    pub end_page_index: usize,
    /// Settled formatted page number string where the bookmark ends.
    pub end_display_page_number: String,
    /// Heading outline level (`1..=9`) if inside a heading paragraph.
    pub outline_level: Option<u8>,
    /// Projected visible text spanned by the bookmark (or heading paragraph).
    pub text: String,
}

/// Collected TOC entry resolved during multi-pass settlement.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CollectedTocEntry {
    /// One-based outline/TOC level (`1..=9`).
    pub level: u8,
    /// Optional heading list numbering prefix (e.g. `"1"`, `"1.1"`), omitted for unnumbered or bulleted headings.
    pub number_prefix: Option<String>,
    /// Visible entry title.
    pub title: String,
    /// Target bookmark anchor if available.
    pub bookmark: Option<String>,
    /// Zero-based target page index.
    pub page_index: usize,
    /// Settled display page number string.
    pub page_number: String,
    /// Owning paragraph `NodeId` of the target heading/`TC` entry.
    pub target_paragraph_id: NodeId,
    /// Optional `TC` entry identifier (`\f`).
    pub tc_identifier: Option<String>,
}

/// Collected caption entry from a paragraph containing a `SEQ <label>` field.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CollectedCaptionEntry {
    /// Caption label (for example `"Figure"`, `"Table"`, `"Equation"`).
    pub label: String,
    /// Settled numeric sequence counter value from `SEQ <label>`.
    pub seq_value: u32,
    /// Full visible caption text.
    pub text: String,
    /// Optional bookmark anchor on the caption paragraph for cross-referencing / TOF links.
    pub bookmark: Option<String>,
    /// Zero-based target page index.
    pub page_index: usize,
    /// Settled display page number string.
    pub page_number: String,
    /// Owning paragraph `NodeId`.
    pub paragraph_id: NodeId,
}

/// Collected index entry from an `{ XE "..." }` field.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CollectedIndexEntry {
    /// Raw or joined index entry text.
    pub text: String,
    /// Primary index term (level 1).
    pub main_entry: String,
    /// Optional subentry term (level 2).
    pub sub_entry: Option<String>,
    /// Optional sub-subentry term (level 3).
    pub sub_sub_entry: Option<String>,
    /// Optional cross-reference text (`\t "See ..."`).
    pub cross_ref_text: Option<String>,
    /// Optional bookmark name for page range (`\r "bm"`).
    pub range_bookmark: Option<String>,
    /// Bold page number flag (`\b`).
    pub bold_page: bool,
    /// Italic page number flag (`\i`).
    pub italic_page: bool,
    /// Optional index entry type filter (`\f`).
    pub entry_type: Option<String>,
    /// Zero-based page index where the `XE` field appears.
    pub page_index: usize,
    /// Settled display page number string.
    pub page_number: String,
    /// Owning paragraph `NodeId`.
    pub paragraph_id: NodeId,
}

/// Laid-out table fragment (forward-extensible for Task 6).
#[derive(Debug, Clone, PartialEq)]
pub struct TableBox {
    /// Canonical `NodeId` of `<w:tbl>`.
    pub node_id: NodeId,
    /// Owning OPC part.
    pub part_id: PartId,
    /// Table bounding box in page points.
    pub rect: kurbo::Rect,
    /// Laid-out table rows on this page.
    pub rows: Arc<[TableRowBox]>,
    /// Table cell/grid borders.
    pub borders: Arc<[BorderBox]>,
    /// Table cell/row shadings.
    pub shadings: Arc<[ShadingBox]>,
    /// Optional table title/caption (`w:tblPr/w:tblCaption/@w:val`).
    pub caption: Option<Arc<str>>,
    /// Optional table alt-text description (`w:tblPr/w:tblDescription/@w:val`).
    pub description: Option<Arc<str>>,
}

/// Laid-out table row fragment (Task 6).
#[derive(Debug, Clone, PartialEq)]
pub struct TableRowBox {
    /// Canonical `NodeId` of `<w:tr>`.
    pub node_id: NodeId,
    /// Row bounding box in page points.
    pub rect: kurbo::Rect,
    /// True when emitted as a repeated `w:tblHeader` row.
    pub is_repeated_header: bool,
    /// Cells inside this row.
    pub cells: Arc<[TableCellBox]>,
}

/// Laid-out table cell (Task 6).
#[derive(Debug, Clone, PartialEq)]
pub struct TableCellBox {
    /// Canonical `NodeId` of `<w:tc>`.
    pub node_id: NodeId,
    /// Logical column index.
    pub col_index: usize,
    /// Horizontal grid span (`>= 1`).
    pub grid_span: usize,
    /// Vertical merge span (`>= 1`).
    pub row_span: usize,
    /// Cell bounding rectangle in page points.
    pub rect: kurbo::Rect,
    /// Content blocks laid out inside this cell.
    pub blocks: Arc<[BlockBox]>,
    /// Cell text direction (`w:tcPr/w:textDirection`).
    pub text_direction: TextDirection,
    /// Optional structural cell revision overlay (`w:cellIns`, `w:cellDel`, `w:cellMerge`).
    pub revision_decoration: Option<RevisionDecoration>,
}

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

/// Static vector stroke parsed from embedded OOXML InkML (`<inkml:trace>`).
#[derive(Debug, Clone, PartialEq)]
pub struct InkStroke {
    /// Ordered stroke sample coordinates in local drawing-box points.
    pub points_pt: Vec<(f64, f64)>,
    /// Stroke width in typographic points (`> 0.0`).
    pub width_pt: f64,
    /// Stroke sRGB color.
    pub color: RgbColor,
    /// Stroke opacity in `0.0..=1.0`.
    pub alpha: f32,
}

/// DrawingML shape or image layout box (Task 8).
#[derive(Debug, Clone, PartialEq)]
pub struct DrawingBox {
    /// Drawing element `NodeId`.
    pub node_id: NodeId,
    /// Owning OPC part.
    pub part_id: PartId,
    /// Optional embedded relationship ID (`a:blip/@r:embed`).
    pub embed_rel_id: Option<Arc<str>>,
    /// Bounding box in page points.
    pub rect: kurbo::Rect,
    /// Rotation angle in degrees.
    pub rotation_deg: f64,
    /// Horizontal flip flag.
    pub flip_h: bool,
    /// Vertical flip flag.
    pub flip_v: bool,
    /// Opacity multiplier in `0.0..=1.0` (`1.0` = opaque).
    pub opacity: f32,
    /// Normalized `<a:srcRect>` crop fractions (`0.0..=1.0`).
    pub crop: CropRectFraction,
    /// Optional vector shape geometry path in page points.
    pub vector_path: Option<kurbo::BezPath>,
    /// Optional solid fill color.
    pub fill_color: Option<RgbColor>,
    /// Optional stroke color.
    pub stroke_color: Option<RgbColor>,
    /// Optional stroke width in points.
    pub stroke_width_pt: f64,
    /// Nested textbox content blocks (`wps:txbx/w:txbxContent`).
    pub textbox_blocks: Arc<[BlockBox]>,
    /// Non-destructive pixel/color effects (`<a:blip>`), `None` when identity.
    pub image_effects: Option<Box<ImageEffectsSpec>>,
    /// Stroke dash pattern (`<a:prstDash>`), `Solid` by default.
    pub stroke_dash: ShapeStrokeDash,
    /// Shared DrawingML linked-textbox chain identifier (`wps:txbx/@id` or `wps:linkedTxbx/@id`).
    pub linked_txbx_id: Option<u32>,
    /// Zero-based sequence index in a linked-textbox chain (`Some(0)` on head, `Some(seq)` on followers).
    pub linked_txbx_seq: Option<u32>,
    /// `true` when text content exceeds the capacity of this text box (or the final linked chain box).
    pub has_overflow: bool,
    /// Synthesized vector shapes & text runs for SmartArt (`dgm:`) diagrams.
    pub diagram_shapes: Arc<[DiagramShapeBox]>,
    /// Optional media poster card overlay metadata (`<a:videoFile>`, `<a:audioFile>`, `<rocx:media>`).
    pub attachment_card: Option<Arc<InlineAttachmentCard>>,
    /// Optional gradient, pattern, or bitmap shape fill (`a:gradFill`, `a:pattFill`, `a:blipFill`).
    pub shape_fill: Option<Box<ShapeFill>>,
    /// Optional DrawingML WordArt text warp (`a:bodyPr/a:prstTxWarp`).
    pub text_warp: Option<Arc<TextWarpSpec>>,
    /// Optional extended DrawingML styling, subpaths, arrowheads, strokes, and effects.
    pub style_extras: Option<Arc<DrawingStyleExtras>>,
}

/// Extended DrawingML styling, multi-subpath geometry, arrowheads, rich strokes, and
/// shape/3D effects shared by [`DrawingBox`] and [`DiagramShapeBox`].
#[derive(Debug, Clone, PartialEq)]
pub struct DrawingStyleExtras {
    pub fill_alpha: f32,
    pub stroke_alpha: f32,
    pub stroke_fill: Option<ShapeFill>,
    pub stroke_cap: TextOutlineCap,
    pub stroke_join: TextOutlineJoin,
    pub stroke_compound: TextOutlineCompound,
    pub stroke_prst_dash: Option<TextOutlineDash>,
    pub stroke_custom_dash: Option<(Vec<f32>, f32)>,
    pub subpaths: Vec<ShapeSubpath>,
    pub arrowheads: Vec<DiagramShapeBox>,
    pub effects: Option<ShapeEffectsSpec>,
    pub composite_textbox_blocks: Arc<[BlockBox]>,
    pub composite_textbox_rect: Option<kurbo::Rect>,
    pub composite_textbox_transform: Option<[f64; 6]>,
    /// Optional InkML vector ink strokes (`<inkml:ink>` / `w14:contentPart`).
    pub ink_strokes: Arc<[InkStroke]>,
}

impl Default for DrawingStyleExtras {
    fn default() -> Self {
        Self {
            fill_alpha: 1.0,
            stroke_alpha: 1.0,
            stroke_fill: None,
            stroke_cap: TextOutlineCap::Butt,
            stroke_join: TextOutlineJoin::default(),
            stroke_compound: TextOutlineCompound::Single,
            stroke_prst_dash: None,
            stroke_custom_dash: None,
            subpaths: Vec::new(),
            arrowheads: Vec::new(),
            effects: None,
            composite_textbox_blocks: Arc::from([]),
            composite_textbox_rect: None,
            composite_textbox_transform: None,
            ink_strokes: Arc::from([]),
        }
    }
}

/// Translates geometric coordinates inside [`DrawingStyleExtras`] by `(dx, dy)` in page points.
pub fn shift_drawing_style_extras(extras: &mut DrawingStyleExtras, dx: f64, dy: f64) {
    if dx == 0.0 && dy == 0.0 {
        return;
    }
    let tr = kurbo::Affine::translate((dx, dy));
    for sub in &mut extras.subpaths {
        sub.path.apply_affine(tr);
    }
    if !extras.arrowheads.is_empty() {
        crate::smartart::shift_diagram_shapes(&mut extras.arrowheads, dx, dy);
    }
    if let Some(coeffs) = extras.composite_textbox_transform.as_mut() {
        *coeffs = (tr * kurbo::Affine::new(*coeffs)).as_coeffs();
    } else if !extras.composite_textbox_blocks.is_empty() {
        let mut blks: Vec<BlockBox> = extras.composite_textbox_blocks.iter().cloned().collect();
        crate::section::shift_blocks_xy(&mut blks, dx, dy);
        extras.composite_textbox_blocks = Arc::from(blks);
    }
}

/// OMML equation layout box (Task 8).
#[derive(Debug, Clone, PartialEq)]
pub struct MathLayoutBox {
    /// Bounding rectangle in page points.
    pub rect: kurbo::Rect,
    /// Baseline Y coordinate in page points.
    pub baseline_y_pt: f64,
    /// Ascent above baseline in points.
    pub ascent_pt: f64,
    /// Descent below baseline in points.
    pub descent_pt: f64,
    /// Positioned math glyph runs.
    pub runs: Arc<[PositionedRun]>,
    /// Fraction bars / overbars / radical rules.
    pub rules: Arc<[kurbo::Rect]>,
    /// Vector delimiter / radical paths.
    pub paths: Arc<[kurbo::BezPath]>,
    /// Default rule/path color inherited from the surrounding paragraph style.
    pub default_color: RgbColor,
    /// Background highlight/shading rectangles emitted by `m:r/w:rPr`.
    pub shadings: Arc<[ShadingBox]>,
}

/// Laid-out East Asian phonetic guide (`w:ruby`) assembly.
#[derive(Debug, Clone, PartialEq)]
pub struct RubyLayoutBox {
    /// Bounding rectangle in page points enclosing both `rubyBase` and `rt`.
    pub rect: kurbo::Rect,
    /// Inline advance width along the line flow axis (`max(base_w, rt_w)`).
    pub inline_width_pt: f64,
    /// Ascent above the base baseline in points (includes `rt` overhang when horizontal).
    pub ascent_pt: f64,
    /// Descent below the base baseline in points.
    pub descent_pt: f64,
    /// Alignment mode (`w:rubyPr/w:rubyAlign`).
    pub align: RubyAlign,
    /// Raise offset from base baseline to `rt` baseline (`w:hpsRaise`) in points.
    pub raise_pt: f64,
    /// Positioned base runs (`w:rubyBase`).
    pub base_runs: Arc<[PositionedRun]>,
    /// Positioned phonetic guide runs (`w:rt`).
    pub rt_runs: Arc<[PositionedRun]>,
    /// Line vertical flow mode active for this ruby box.
    pub vertical_mode: VerticalLayoutMode,
    /// Plain UTF-8 base text for semantic export.
    pub base_text: Arc<str>,
    /// Plain UTF-8 annotation text for semantic export.
    pub rt_text: Arc<str>,
}

/// Shifts all coordinates inside [`RubyLayoutBox`] by `(dx, dy)` in page points.
pub(crate) fn shift_ruby_layout_box(ruby: &mut RubyLayoutBox, dx: f64, dy: f64) {
    if dx == 0.0 && dy == 0.0 {
        return;
    }
    ruby.rect = kurbo::Rect::new(
        ruby.rect.x0 + dx,
        ruby.rect.y0 + dy,
        ruby.rect.x1 + dx,
        ruby.rect.y1 + dy,
    );
    for r in Arc::make_mut(&mut ruby.base_runs)
        .iter_mut()
        .chain(Arc::make_mut(&mut ruby.rt_runs).iter_mut())
    {
        r.x_pt += dx;
        r.baseline_y_pt += dy;
        for g in Arc::make_mut(&mut r.glyphs) {
            g.x_pt += dx as f32;
            g.y_pt += dy as f32;
        }
    }
}

struct LayoutHasher(u64);

impl LayoutHasher {
    const FNV_OFFSET_BASIS: u64 = 0xcbf2_9ce4_8422_2325;
    const FNV_PRIME: u64 = 0x0100_0000_01b3;
    const CANONICAL_F32_NAN_BITS: u32 = 0x7fc0_0000;
    const CANONICAL_F64_NAN_BITS: u64 = 0x7ff8_0000_0000_0000;

    const fn new() -> Self {
        Self(Self::FNV_OFFSET_BASIS)
    }

    fn write_bytes(&mut self, bytes: &[u8]) {
        for &byte in bytes {
            self.0 ^= u64::from(byte);
            self.0 = self.0.wrapping_mul(Self::FNV_PRIME);
        }
    }

    fn write_u8(&mut self, value: u8) {
        self.write_bytes(&[value]);
    }

    fn write_u16(&mut self, value: u16) {
        self.write_bytes(&value.to_le_bytes());
    }

    fn write_u32(&mut self, value: u32) {
        self.write_bytes(&value.to_le_bytes());
    }

    fn write_u64(&mut self, value: u64) {
        self.write_bytes(&value.to_le_bytes());
    }

    fn write_str(&mut self, value: &str) {
        self.write_u64(value.len() as u64);
        self.write_bytes(value.as_bytes());
    }

    fn write_f32(&mut self, value: f32) {
        let bits = if value == 0.0 {
            0.0_f32.to_bits()
        } else if value.is_nan() {
            Self::CANONICAL_F32_NAN_BITS
        } else {
            value.to_bits()
        };
        self.write_u32(bits);
    }

    fn write_f64(&mut self, value: f64) {
        let bits = if value == 0.0 {
            0.0_f64.to_bits()
        } else if value.is_nan() {
            Self::CANONICAL_F64_NAN_BITS
        } else {
            value.to_bits()
        };
        self.write_u64(bits);
    }

    fn write_rect(&mut self, rect: kurbo::Rect) {
        self.write_f64(rect.x0);
        self.write_f64(rect.y0);
        self.write_f64(rect.x1);
        self.write_f64(rect.y1);
    }

    fn write_rgb(&mut self, color: RgbColor) {
        self.write_bytes(&[color.r, color.g, color.b]);
    }

    const fn finish(self) -> u64 {
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }
}

fn hash_column(h: &mut LayoutHasher, col: &SectionColumnBox) {
    h.write_u64(col.column_index as u64);
    h.write_rect(col.rect);
    hash_blocks(h, &col.blocks);
}

fn hash_blocks(h: &mut LayoutHasher, blocks: &[BlockBox]) {
    h.write_u64(blocks.len() as u64);
    for block in blocks {
        match block {
            BlockBox::Paragraph(p) => {
                h.write_u8(0);
                hash_paragraph(h, p);
            }
            BlockBox::Table(t) => {
                h.write_u8(1);
                hash_table(h, t);
            }
            BlockBox::SubDocument(s) => {
                h.write_u8(2);
                h.write_str(s.part_id.as_str());
                h.write_u64(s.node_id.0);
                h.write_str(&s.rel_id);
                h.write_str(&s.target_path);
                h.write_rect(s.rect);
                h.write_u8(u8::from(s.locked));
            }
        }
    }
}

fn hash_paragraph(h: &mut LayoutHasher, p: &ParagraphBox) {
    h.write_str(p.part_id.as_str());
    h.write_u64(p.paragraph_id.0);
    h.write_str(p.style_id.as_deref().unwrap_or(""));
    h.write_rect(p.rect);
    h.write_rect(p.content_rect);
    h.write_u32(p.utf16_len);
    h.write_u8(u8::from(p.is_rtl));
    h.write_f64(p.empty_line_height_pt);
    h.write_f64(p.empty_baseline_y_pt);
    h.write_f64(p.empty_caret_x_pt);
    h.write_f64(p.space_before_collapsed_pt);
    h.write_f64(p.space_after_collapsed_pt);
    h.write_u8(u8::from(p.contextual_spacing_applied));
    h.write_u8(u8::from(p.keep_next));
    h.write_u8(u8::from(p.keep_lines));
    h.write_u8(u8::from(p.page_break_before));
    if p.vertical_mode != VerticalLayoutMode::Horizontal {
        h.write_u8(p.vertical_mode as u8);
    }
    h.write_u64(p.lines.len() as u64);
    for line in p.lines.iter() {
        hash_line(h, line);
    }
    hash_borders(h, &p.borders);
    hash_shadings(h, &p.shadings);
    h.write_u64(p.proof_spans.len() as u64);
    for sp in p.proof_spans.iter() {
        hash_proof_span(h, sp);
    }
    h.write_u64(p.proof_squiggles.len() as u64);
    for sq in p.proof_squiggles.iter() {
        hash_positioned_proof_span(h, sq);
    }
    hash_sdt_controls(h, &p.sdt_controls);
}

fn hash_line(h: &mut LayoutHasher, line: &LineBox) {
    h.write_u64(line.line_index as u64);
    h.write_rect(line.rect);
    h.write_f64(line.baseline_y_pt);
    h.write_f64(line.ascent_pt);
    h.write_f64(line.descent_pt);
    h.write_u8(u8::from(line.is_rtl));
    h.write_u8(u8::from(line.is_last_line_of_paragraph));
    h.write_u8(u8::from(line.ended_by_manual_break));
    h.write_u8(u8::from(line.ended_by_page_break));
    h.write_u32(line.utf16_start);
    h.write_u32(line.utf16_end);
    h.write_u64(line.runs.len() as u64);
    for run in line.runs.iter() {
        hash_run(h, run);
    }
    h.write_u64(line.spacers.len() as u64);
    for sp in line.spacers.iter() {
        h.write_str(sp.part_id.as_str());
        h.write_u64(sp.paragraph_id.0);
        h.write_u64(sp.node_id.0);
        h.write_u32(sp.utf16_start);
        h.write_u32(sp.utf16_len);
        h.write_u8(u8::from(sp.is_rtl));
        h.write_f64(sp.x_pt);
        h.write_f64(sp.y_pt);
        h.write_f64(sp.width_pt);
        h.write_f64(sp.height_pt);
        hash_spacer_kind(h, &sp.kind);
    }
    h.write_u64(line.tab_leaders.len() as u64);
    for tl in line.tab_leaders.iter() {
        h.write_rect(tl.rect);
        h.write_f64(tl.baseline_y_pt);
        h.write_u8(tl.leader as u8);
        h.write_u32(tl.leader_char as u32);
        h.write_f64(tl.offset_pt);
        h.write_f64(tl.advance_pt);
        h.write_u64(tl.glyph_count as u64);
        h.write_u64(tl.font_key.0);
        h.write_f32(tl.font_size_pt);
        h.write_u8(u8::from(tl.synthesis.faux_bold));
        h.write_u8(u8::from(tl.synthesis.faux_italic));
        h.write_u32(tl.glyph_id);
        h.write_rgb(tl.color);
    }
    hash_shadings(h, &line.shadings);
    hash_borders(h, &line.inline_borders);
    h.write_u64(line.formatting_marks.len() as u64);
    for mark in line.formatting_marks.iter() {
        h.write_u8(mark.kind as u8);
        h.write_f64(mark.x_pt);
        h.write_f64(mark.baseline_y_pt);
        h.write_f64(mark.font_size_pt);
        h.write_f64(mark.advance_pt);
    }
    h.write_u64(line.proof_squiggles.len() as u64);
    for sq in line.proof_squiggles.iter() {
        hash_positioned_proof_span(h, sq);
    }
    h.write_u8(u8::from(line.has_change_bar));
    match line.change_bar_author_color {
        Some(c) => {
            h.write_u8(1);
            h.write_u8(c.0);
        }
        None => h.write_u8(0),
    }
    if line.ended_with_hyphen {
        h.write_u8(1);
    }
    match line.list_bullet_image.as_deref() {
        None => h.write_u8(0),
        Some(img) => {
            h.write_u8(1);
            h.write_str(img.numbering_part_id.as_str());
            h.write_str(&img.rel_id);
            h.write_rect(img.rect);
        }
    }
    if line.vertical_mode != VerticalLayoutMode::Horizontal {
        h.write_u8(line.vertical_mode as u8);
    }
}

fn hash_comment_highlights(h: &mut LayoutHasher, highlights: &[PositionedCommentHighlight]) {
    h.write_u64(highlights.len() as u64);
    for ch in highlights {
        h.write_str(&ch.comment_id);
        h.write_f64(ch.x_pt);
        h.write_f64(ch.y_pt);
        h.write_f64(ch.width_pt);
        h.write_f64(ch.height_pt);
        h.write_u8(ch.author_color.0);
    }
}

fn hash_comment_anchors(h: &mut LayoutHasher, anchors: &[PageCommentAnchor]) {
    h.write_u64(anchors.len() as u64);
    for ca in anchors {
        h.write_str(&ca.comment_id);
        h.write_str(ca.part_id.as_str());
        h.write_u64(ca.paragraph_id.0);
        h.write_f64(ca.anchor_y_pt);
    }
}

struct LayoutEffectSink<'a>(&'a mut LayoutHasher);

impl EffectHashSink for LayoutEffectSink<'_> {
    fn put_u8(&mut self, v: u8) {
        self.0.write_u8(v);
    }
    fn put_u32(&mut self, v: u32) {
        self.0.write_bytes(&v.to_le_bytes());
    }
    fn put_u64(&mut self, v: u64) {
        self.0.write_u64(v);
    }
}

fn hash_run(h: &mut LayoutHasher, run: &PositionedRun) {
    h.write_u64(run.paragraph_id.0);
    h.write_u32(run.utf16_start);
    h.write_u32(run.utf16_len);
    h.write_u8(u8::from(run.is_rtl));
    h.write_f64(run.x_pt);
    h.write_f64(run.baseline_y_pt);
    h.write_f64(run.width_pt);
    h.write_u64(run.font_key.0);
    h.write_f32(run.font_size_pt);
    h.write_u8(u8::from(run.synthesis.faux_bold));
    h.write_u8(u8::from(run.synthesis.faux_italic));
    h.write_rgb(run.color);
    h.write_u8(run.underline as u8);
    hash_opt_rgb(h, run.underline_color);
    h.write_u8(u8::from(run.strike));
    h.write_u8(u8::from(run.double_strike));
    h.write_f32(run.baseline_shift_pt);
    h.write_u8(run.vertical_align as u8);
    h.write_u8(run.kind as u8);
    match run.revision_decoration {
        Some(dec) => {
            h.write_u8(1);
            h.write_u8(dec.kind as u8);
            h.write_u8(dec.author_color.0);
        }
        None => h.write_u8(0),
    }
    hash_opt_str(h, run.hyperlink_target.as_deref().map(String::as_str));
    let var_coords = run.variation_coords();
    if var_coords.is_empty() {
        h.write_u8(0);
    } else {
        h.write_u8(1);
        h.write_u64(var_coords.len() as u64);
        for coord in var_coords {
            h.write_bytes(&coord.tag);
            h.write_f32(coord.value);
        }
    }
    h.write_u64(run.glyphs.len() as u64);
    for g in run.glyphs.iter() {
        h.write_u32(g.glyph_id);
        h.write_u32(g.cluster_utf16);
        h.write_f32(g.x_pt);
        h.write_f32(g.y_pt);
        h.write_f32(g.advance_pt);
        h.write_u16(g.utf16_len);
    }
    if run.vertical_orientation != VerticalRunOrientation::Horizontal {
        h.write_u8(run.vertical_orientation as u8);
    }
    if run.emphasis_mark != EmphasisMark::None {
        h.write_u8(run.emphasis_mark as u8);
    }
    if !run.legacy_effects.is_empty() {
        h.write_u8(0xEB);
        h.write_u8(run.legacy_effects.0);
    }
    if let Some(fx) = run.text_effects() {
        h.write_u8(0xEC);
        fx.update_hash(&mut LayoutEffectSink(h));
    }
}

fn hash_table(h: &mut LayoutHasher, t: &TableBox) {
    h.write_str(t.part_id.as_str());
    h.write_u64(t.node_id.0);
    h.write_rect(t.rect);
    h.write_u64(t.rows.len() as u64);
    for row in t.rows.iter() {
        h.write_u64(row.node_id.0);
        h.write_rect(row.rect);
        h.write_u8(u8::from(row.is_repeated_header));
        h.write_u64(row.cells.len() as u64);
        for cell in row.cells.iter() {
            h.write_u64(cell.node_id.0);
            h.write_u64(cell.col_index as u64);
            h.write_u64(cell.grid_span as u64);
            h.write_u64(cell.row_span as u64);
            h.write_rect(cell.rect);
            hash_blocks(h, &cell.blocks);
            if cell.text_direction != TextDirection::LrTb {
                h.write_u8(cell.text_direction as u8);
            }
            if let Some(rev) = cell.revision_decoration {
                h.write_u8(0xED);
                h.write_u8(rev.kind as u8);
                h.write_u8(rev.author_color.0);
            }
        }
    }
    hash_borders(h, &t.borders);
    hash_shadings(h, &t.shadings);
    hash_opt_str(h, t.caption.as_deref());
    hash_opt_str(h, t.description.as_deref());
}

fn hash_borders(h: &mut LayoutHasher, borders: &[BorderBox]) {
    h.write_u64(borders.len() as u64);
    for b in borders {
        h.write_u8(b.edge as u8);
        h.write_rect(b.rect);
        h.write_str(&b.style_val);
        h.write_f64(b.width_pt);
        h.write_rgb(b.color);
        h.write_u8(u8::from(b.shadow));
    }
}

fn hash_shadings(h: &mut LayoutHasher, shadings: &[ShadingBox]) {
    h.write_u64(shadings.len() as u64);
    for s in shadings {
        h.write_u8(s.kind as u8);
        h.write_rect(s.rect);
        h.write_rgb(s.color);
        if let Some(pat) = s.pattern {
            h.write_u8(0xE8);
            h.write_u8(pat.pattern as u8);
            h.write_rgb(pat.fg_color);
        }
    }
}

fn hash_gradient_stops(h: &mut LayoutHasher, stops: &[GradientStop]) {
    h.write_u64(stops.len() as u64);
    for st in stops {
        h.write_f64(st.pos);
        h.write_rgb(st.color);
        h.write_f32(st.alpha);
    }
}

fn hash_shape_fill(h: &mut LayoutHasher, fill: &ShapeFill) {
    match fill {
        ShapeFill::LinearGradient { angle_deg, stops } => {
            h.write_u8(1);
            h.write_f64(*angle_deg);
            hash_gradient_stops(h, stops);
        }
        ShapeFill::RadialGradient {
            center_x,
            center_y,
            stops,
        } => {
            h.write_u8(2);
            h.write_f64(*center_x);
            h.write_f64(*center_y);
            hash_gradient_stops(h, stops);
        }
        ShapeFill::Pattern {
            preset,
            fg_color,
            fg_alpha,
            bg_color,
            bg_alpha,
        } => {
            h.write_u8(3);
            h.write_str(preset);
            h.write_rgb(*fg_color);
            h.write_f32(*fg_alpha);
            h.write_rgb(*bg_color);
            h.write_f32(*bg_alpha);
        }
        ShapeFill::Blip {
            part_id,
            rel_id,
            stretch_fill_rect,
            crop,
            opacity,
            tile,
        } => {
            h.write_u8(4);
            h.write_str(part_id.as_str());
            h.write_str(rel_id);
            match stretch_fill_rect {
                None => h.write_u8(0),
                Some(fr) => {
                    h.write_u8(1);
                    for v in fr {
                        h.write_f64(*v);
                    }
                }
            }
            h.write_f64(crop.left);
            h.write_f64(crop.top);
            h.write_f64(crop.right);
            h.write_f64(crop.bottom);
            h.write_f32(*opacity);
            h.write_u8(u8::from(*tile));
        }
        ShapeFill::VmlPatternImage {
            part_id,
            rel_id,
            fg_color,
            fg_alpha,
            bg_color,
            bg_alpha,
        } => {
            h.write_u8(5);
            h.write_str(part_id.as_str());
            h.write_str(rel_id);
            h.write_rgb(*fg_color);
            h.write_f32(*fg_alpha);
            h.write_rgb(*bg_color);
            h.write_f32(*bg_alpha);
        }
    }
}

fn hash_page_background(h: &mut LayoutHasher, bg: &PageBackground) {
    h.write_rgb(bg.base_color);
    match &bg.fill {
        None => h.write_u8(0),
        Some(VmlBackgroundFill::PatternImage {
            part_id,
            rel_id,
            fg_color,
            bg_color,
        }) => {
            h.write_u8(1);
            h.write_str(part_id.as_str());
            h.write_str(rel_id);
            h.write_rgb(*fg_color);
            h.write_rgb(*bg_color);
        }
        Some(VmlBackgroundFill::FrameImage { part_id, rel_id }) => {
            h.write_u8(2);
            h.write_str(part_id.as_str());
            h.write_str(rel_id);
        }
        Some(VmlBackgroundFill::TileImage { part_id, rel_id }) => {
            h.write_u8(3);
            h.write_str(part_id.as_str());
            h.write_str(rel_id);
        }
        Some(VmlBackgroundFill::LinearGradient {
            angle_deg,
            focus,
            stops,
        }) => {
            h.write_u8(4);
            h.write_f64(*angle_deg);
            h.write_f64(*focus);
            hash_gradient_stops(h, stops);
        }
        Some(VmlBackgroundFill::RadialGradient {
            center_x,
            center_y,
            stops,
        }) => {
            h.write_u8(5);
            h.write_f64(*center_x);
            h.write_f64(*center_y);
            hash_gradient_stops(h, stops);
        }
    }
}

fn hash_header_footers(h: &mut LayoutHasher, items: &[HeaderFooterBox]) {
    h.write_u64(items.len() as u64);
    for hf in items {
        h.write_u8(hf.role as u8);
        h.write_str(hf.part_id.as_str());
        h.write_rect(hf.rect);
        hash_blocks(h, &hf.blocks);
    }
}

fn hash_watermarks(h: &mut LayoutHasher, items: &[WatermarkBox]) {
    h.write_u64(items.len() as u64);
    for wm in items {
        h.write_str(&wm.text);
        h.write_str(&wm.font_family);
        h.write_f32(wm.font_size_pt);
        h.write_rgb(wm.color);
        h.write_f32(wm.opacity);
        h.write_f64(wm.rotation_deg);
        h.write_rect(wm.rect);
    }
}

fn hash_anchors(h: &mut LayoutHasher, anchors: &[AnchorPlacement]) {
    h.write_u64(anchors.len() as u64);
    for a in anchors {
        h.write_u64(a.node_id.0);
        h.write_rect(a.rect);
        h.write_u8(u8::from(a.behind_doc));
        h.write_u8(u8::from(a.allow_overlap));
        h.write_u64(a.wrap_polygon_pt.len() as u64);
        for pt in a.wrap_polygon_pt.iter() {
            h.write_f64(pt.x);
            h.write_f64(pt.y);
        }
        match a.drawing.as_deref() {
            None => h.write_u8(0),
            Some(drawing) => {
                h.write_u8(1);
                hash_drawing_box(h, drawing);
            }
        }
    }
}

fn hash_opt_rgb(h: &mut LayoutHasher, color: Option<RgbColor>) {
    match color {
        None => h.write_u8(0),
        Some(c) => {
            h.write_u8(1);
            h.write_rgb(c);
        }
    }
}

fn hash_opt_str(h: &mut LayoutHasher, s: Option<&str>) {
    match s {
        None => h.write_u8(0),
        Some(text) => {
            h.write_u8(1);
            h.write_str(text);
        }
    }
}

fn hash_proof_span(h: &mut LayoutHasher, sp: &ProofSpan) {
    h.write_u64(sp.paragraph_id.0);
    h.write_u32(sp.utf16_start);
    h.write_u32(sp.utf16_end);
    h.write_u8(sp.category as u8);
    h.write_u8(sp.severity as u8);
    h.write_str(&sp.code);
    h.write_str(&sp.message);
    h.write_u64(sp.suggestions.len() as u64);
    for sug in &sp.suggestions {
        h.write_str(sug);
    }
}

fn hash_positioned_proof_span(h: &mut LayoutHasher, sq: &PositionedProofSpan) {
    h.write_u64(sq.line_index as u64);
    h.write_f64(sq.x_pt);
    h.write_f64(sq.width_pt);
    h.write_f64(sq.baseline_y_pt);
    hash_proof_span(h, &sq.span);
}

fn hash_sdt_controls(h: &mut LayoutHasher, controls: &[SdtControlBox]) {
    h.write_u64(controls.len() as u64);
    for ctl in controls {
        h.write_u64(ctl.node_id.0);
        h.write_str(&ctl.control_kind);
        hash_opt_str(h, ctl.alias.as_deref());
        hash_opt_str(h, ctl.tag.as_deref());
        h.write_str(&ctl.display_value);
        match ctl.checked {
            None => h.write_u8(0),
            Some(false) => h.write_u8(1),
            Some(true) => h.write_u8(2),
        }
        match ctl.utf16_range {
            None => h.write_u8(0),
            Some((start, end)) => {
                h.write_u8(1);
                h.write_u32(start);
                h.write_u32(end);
            }
        }
        h.write_f64(ctl.rect.x0);
        h.write_f64(ctl.rect.y0);
        h.write_f64(ctl.rect.x1);
        h.write_f64(ctl.rect.y1);
        h.write_u8(match ctl.lock {
            rocx_store::ContentControlLock::Unlocked => 0,
            rocx_store::ContentControlLock::ContentLocked => 1,
            rocx_store::ContentControlLock::SdtLocked => 2,
            rocx_store::ContentControlLock::SdtContentLocked => 3,
        });
        h.write_u8(u8::from(ctl.is_placeholder));
        h.write_u64(ctl.items.len() as u64);
        for (disp, val) in ctl.items.iter() {
            h.write_str(disp);
            h.write_str(val);
        }
        hash_opt_str(h, ctl.date_format.as_deref());
        match ctl.tab_index {
            None => h.write_u8(0),
            Some(t) => {
                h.write_u8(1);
                h.write_u32(t);
            }
        }
        hash_opt_str(h, ctl.validation_error.as_deref());
    }
}

fn hash_bez_path(h: &mut LayoutHasher, path: &kurbo::BezPath) {
    let els = path.elements();
    h.write_u64(els.len() as u64);
    for el in els {
        match *el {
            kurbo::PathEl::MoveTo(p) => {
                h.write_u8(0);
                h.write_f64(p.x);
                h.write_f64(p.y);
            }
            kurbo::PathEl::LineTo(p) => {
                h.write_u8(1);
                h.write_f64(p.x);
                h.write_f64(p.y);
            }
            kurbo::PathEl::QuadTo(p1, p2) => {
                h.write_u8(2);
                h.write_f64(p1.x);
                h.write_f64(p1.y);
                h.write_f64(p2.x);
                h.write_f64(p2.y);
            }
            kurbo::PathEl::CurveTo(p1, p2, p3) => {
                h.write_u8(3);
                h.write_f64(p1.x);
                h.write_f64(p1.y);
                h.write_f64(p2.x);
                h.write_f64(p2.y);
                h.write_f64(p3.x);
                h.write_f64(p3.y);
            }
            kurbo::PathEl::ClosePath => h.write_u8(4),
        }
    }
}

fn hash_opt_rgba(h: &mut LayoutHasher, c: Option<[u8; 4]>) {
    match c {
        None => h.write_u8(0),
        Some(rgba) => {
            h.write_u8(1);
            h.write_bytes(&rgba);
        }
    }
}

fn hash_image_effects(h: &mut LayoutHasher, effects: &rocx_contracts::ImageEffectsSpec) {
    h.write_u8(effects.color_mode as u8);
    h.write_bytes(&effects.brightness.to_le_bytes());
    h.write_bytes(&effects.contrast.to_le_bytes());
    h.write_bytes(&effects.saturation.to_le_bytes());
    h.write_f32(effects.gamma);
    h.write_bytes(&effects.red_offset.to_le_bytes());
    h.write_bytes(&effects.green_offset.to_le_bytes());
    h.write_bytes(&effects.blue_offset.to_le_bytes());
    h.write_u8(effects.bilevel_threshold);
    match effects.duotone {
        None => h.write_u8(0),
        Some([c0, c1]) => {
            h.write_u8(1);
            h.write_bytes(&c0);
            h.write_bytes(&c1);
        }
    }
    hash_opt_rgba(h, effects.color_change_from);
    hash_opt_rgba(h, effects.color_change_to);
    hash_opt_rgba(h, effects.color_replace);
    h.write_bytes(&effects.hue_shift_deg.to_le_bytes());
    h.write_bytes(&effects.lum_shift.to_le_bytes());
    h.write_bytes(&effects.tint_hue_deg.to_le_bytes());
    h.write_bytes(&effects.tint_amount.to_le_bytes());
    h.write_f32(effects.blur_radius_px);
    h.write_u8(effects.artistic_effect as u8);
    h.write_bytes(&effects.artistic_param.to_le_bytes());
    h.write_bytes(&effects.artistic_param2.to_le_bytes());
}

fn hash_diagram_shape_image(h: &mut LayoutHasher, img: &crate::smartart::DiagramShapeImage) {
    h.write_str(&img.embed_rel_id);
    match &img.source_part_id {
        None => h.write_u8(0),
        Some(pid) => {
            h.write_u8(1);
            h.write_str(pid.as_str());
        }
    }
    h.write_f64(img.crop.left);
    h.write_f64(img.crop.top);
    h.write_f64(img.crop.right);
    h.write_f64(img.crop.bottom);
    h.write_f32(img.opacity);
    h.write_f64(img.rotation_deg);
    h.write_u8(u8::from(img.flip_h));
    h.write_u8(u8::from(img.flip_v));
    match &img.image_effects {
        None => h.write_u8(0),
        Some(effects) => {
            h.write_u8(1);
            hash_image_effects(h, effects);
        }
    }
    match img.unrotated_image_rect {
        None => h.write_u8(0),
        Some(r) => {
            h.write_u8(1);
            h.write_rect(r);
        }
    }
}

fn hash_drawing_box(h: &mut LayoutHasher, d: &DrawingBox) {
    h.write_u64(d.node_id.0);
    h.write_str(d.part_id.as_str());
    match d.embed_rel_id.as_deref() {
        None => h.write_u8(0),
        Some(rel_id) => {
            h.write_u8(1);
            h.write_str(rel_id);
        }
    }
    h.write_rect(d.rect);
    h.write_f64(d.rotation_deg);
    h.write_u8(u8::from(d.flip_h));
    h.write_u8(u8::from(d.flip_v));
    h.write_f32(d.opacity);
    h.write_f64(d.crop.left);
    h.write_f64(d.crop.top);
    h.write_f64(d.crop.right);
    h.write_f64(d.crop.bottom);
    match &d.vector_path {
        None => h.write_u8(0),
        Some(vp) => {
            h.write_u8(1);
            hash_bez_path(h, vp);
        }
    }
    hash_opt_rgb(h, d.fill_color);
    hash_opt_rgb(h, d.stroke_color);
    h.write_f64(d.stroke_width_pt);
    hash_blocks(h, &d.textbox_blocks);
    // Hash `image_effects` ONLY when `Some(_)` so existing golden hashes stay bit-identical.
    if let Some(effects) = &d.image_effects {
        h.write_u8(0xE1);
        hash_image_effects(h, effects);
    }
    // Hash `stroke_dash`, `linked_txbx_*`, and `has_overflow` ONLY when non-default so existing
    // golden hashes remain bit-identical.
    if d.stroke_dash != ShapeStrokeDash::Solid {
        h.write_u8(0xE2);
        h.write_u8(d.stroke_dash as u8);
    }
    if d.linked_txbx_id.is_some() || d.linked_txbx_seq.is_some() || d.has_overflow {
        h.write_u8(0xE3);
        let hash_opt = |hasher: &mut LayoutHasher, v: Option<u32>| match v {
            None => hasher.write_u8(0),
            Some(n) => {
                hasher.write_u8(1);
                hasher.write_bytes(&n.to_le_bytes());
            }
        };
        hash_opt(h, d.linked_txbx_id);
        hash_opt(h, d.linked_txbx_seq);
        h.write_u8(u8::from(d.has_overflow));
    }
    // Hash `diagram_shapes` ONLY when non-empty so existing golden hashes stay bit-identical.
    if !d.diagram_shapes.is_empty() {
        h.write_u8(0xE4);
        h.write_u64(d.diagram_shapes.len() as u64);
        for shape in d.diagram_shapes.iter() {
            hash_diagram_shape_box(h, shape);
        }
    }
    // Hash `attachment_card` ONLY when `Some` so non-media golden hashes stay bit-identical.
    if let Some(card) = &d.attachment_card {
        h.write_u8(0xE5);
        hash_attachment_card(h, card);
    }
    if let Some(fill) = &d.shape_fill {
        h.write_u8(0xE6);
        hash_shape_fill(h, fill);
    }
    if let Some(warp) = &d.text_warp {
        h.write_u8(0xEE);
        warp.update_hash(&mut LayoutEffectSink(h));
    }
    if let Some(extras) = &d.style_extras {
        h.write_u8(0xEF);
        hash_drawing_style_extras(h, extras);
    }
}

fn hash_diagram_shape_box(h: &mut LayoutHasher, shape: &DiagramShapeBox) {
    h.write_rect(shape.rect);
    match &shape.vector_path {
        None => h.write_u8(0),
        Some(vp) => {
            h.write_u8(1);
            hash_bez_path(h, vp);
        }
    }
    hash_opt_rgb(h, shape.fill_color);
    hash_opt_rgb(h, shape.stroke_color);
    h.write_f64(shape.stroke_width_pt);
    h.write_u64(shape.runs.len() as u64);
    for run in &shape.runs {
        hash_run(h, run);
    }
    if let Some(fill) = &shape.shape_fill {
        h.write_u8(0xE6);
        hash_shape_fill(h, fill);
    }
    if shape.stroke_dash != ShapeStrokeDash::Solid {
        h.write_u8(0xEA);
        h.write_u8(shape.stroke_dash as u8);
    }
    if let Some(img) = &shape.image {
        h.write_u8(0xEB);
        hash_diagram_shape_image(h, img);
    }
    if let Some(warp) = &shape.text_warp {
        h.write_u8(0xED);
        warp.update_hash(&mut LayoutEffectSink(h));
    }
    if let Some(extras) = &shape.style_extras {
        h.write_u8(0xEF);
        hash_drawing_style_extras(h, extras);
    }
}

fn hash_drawing_style_extras(h: &mut LayoutHasher, extras: &DrawingStyleExtras) {
    h.write_f32(extras.fill_alpha);
    h.write_f32(extras.stroke_alpha);
    match &extras.stroke_fill {
        None => h.write_u8(0),
        Some(f) => {
            h.write_u8(1);
            hash_shape_fill(h, f);
        }
    }
    h.write_u8(extras.stroke_cap as u8);
    match extras.stroke_join {
        TextOutlineJoin::Round => h.write_u8(0),
        TextOutlineJoin::Bevel => h.write_u8(1),
        TextOutlineJoin::Miter { limit } => {
            h.write_u8(2);
            h.write_f32(limit);
        }
    }
    h.write_u8(extras.stroke_compound as u8);
    match extras.stroke_prst_dash {
        None => h.write_u8(0),
        Some(d) => {
            h.write_u8(1);
            h.write_u8(d as u8);
        }
    }
    match &extras.stroke_custom_dash {
        None => h.write_u8(0),
        Some((segs, phase)) => {
            h.write_u8(1);
            h.write_f32(*phase);
            h.write_u64(segs.len() as u64);
            for &s in segs {
                h.write_f32(s);
            }
        }
    }
    h.write_u64(extras.subpaths.len() as u64);
    for sub in &extras.subpaths {
        h.write_u8(sub.fill_mode as u8);
        h.write_u8(u8::from(sub.stroke));
        hash_bez_path(h, &sub.path);
    }
    h.write_u64(extras.arrowheads.len() as u64);
    for ah in &extras.arrowheads {
        hash_diagram_shape_box(h, ah);
    }
    match &extras.effects {
        None => h.write_u8(0),
        Some(fx) => {
            h.write_u8(1);
            fx.update_hash(&mut LayoutEffectSink(h));
        }
    }
    if !extras.composite_textbox_blocks.is_empty() {
        h.write_u8(1);
        hash_blocks(h, &extras.composite_textbox_blocks);
    } else {
        h.write_u8(0);
    }
    if let Some(r) = extras.composite_textbox_rect {
        h.write_u8(1);
        h.write_rect(r);
    } else {
        h.write_u8(0);
    }
    if let Some(coeffs) = extras.composite_textbox_transform {
        h.write_u8(1);
        for c in coeffs {
            h.write_f64(c);
        }
    } else {
        h.write_u8(0);
    }
    if !extras.ink_strokes.is_empty() {
        h.write_u8(0xF0);
        h.write_u64(extras.ink_strokes.len() as u64);
        for stroke in extras.ink_strokes.iter() {
            h.write_f64(stroke.width_pt);
            h.write_u8(stroke.color.r);
            h.write_u8(stroke.color.g);
            h.write_u8(stroke.color.b);
            h.write_f32(stroke.alpha);
            h.write_u64(stroke.points_pt.len() as u64);
            for &(x, y) in &stroke.points_pt {
                h.write_f64(x);
                h.write_f64(y);
            }
        }
    }
}

fn hash_attachment_card(h: &mut LayoutHasher, card: &InlineAttachmentCard) {
    h.write_u64(card.node_id.0);
    h.write_str(card.part_id.as_str());
    let kind_tag = match card.kind {
        AttachmentCardKind::OleObject => 0,
        AttachmentCardKind::Audio => 1,
        AttachmentCardKind::Video => 2,
        AttachmentCardKind::OnlineMedia => 3,
    };
    h.write_u8(kind_tag);
    h.write_str(&card.label);
    h.write_str(&card.kind_badge);
    h.write_str(&card.size_label);
    match &card.rel_id {
        None => h.write_u8(0),
        Some(rid) => {
            h.write_u8(1);
            h.write_str(rid);
        }
    }
    h.write_rect(card.rect);
    h.write_u64(card.runs.len() as u64);
    for run in card.runs.iter() {
        hash_run(h, run);
    }
}

fn hash_spacer_kind(h: &mut LayoutHasher, kind: &InlineSpacerKind) {
    match kind {
        InlineSpacerKind::Tab => h.write_u8(0),
        InlineSpacerKind::InlineDrawing(opt) => {
            h.write_u8(1);
            match opt {
                None => h.write_u8(0),
                Some(db) => {
                    h.write_u8(1);
                    hash_drawing_box(h, db);
                }
            }
        }
        InlineSpacerKind::NoteReference {
            note_id,
            is_footnote,
        } => {
            h.write_u8(2);
            h.write_bytes(&note_id.to_le_bytes());
            h.write_u8(u8::from(*is_footnote));
        }
        InlineSpacerKind::Equation(opt) => {
            h.write_u8(3);
            match opt {
                None => h.write_u8(0),
                Some(mb) => {
                    h.write_u8(1);
                    hash_math_box(h, mb);
                }
            }
        }
        InlineSpacerKind::Hidden => h.write_u8(4),
        InlineSpacerKind::LineBreak => h.write_u8(5),
        InlineSpacerKind::PageBreak => h.write_u8(6),
        InlineSpacerKind::ColumnBreak => h.write_u8(7),
        InlineSpacerKind::AttachmentCard(card) => {
            h.write_u8(8);
            hash_attachment_card(h, card);
        }
        InlineSpacerKind::Ruby(opt) => {
            h.write_u8(9);
            match opt {
                None => h.write_u8(0),
                Some(rb) => {
                    h.write_u8(1);
                    hash_ruby_box(h, rb);
                }
            }
        }
    }
}

fn hash_ruby_box(h: &mut LayoutHasher, rb: &RubyLayoutBox) {
    h.write_rect(rb.rect);
    h.write_f64(rb.inline_width_pt);
    h.write_f64(rb.ascent_pt);
    h.write_f64(rb.descent_pt);
    h.write_u8(rb.align as u8);
    h.write_f64(rb.raise_pt);
    h.write_u8(rb.vertical_mode as u8);
    h.write_str(&rb.base_text);
    h.write_str(&rb.rt_text);
    h.write_u64(rb.base_runs.len() as u64);
    for r in rb.base_runs.iter() {
        hash_run(h, r);
    }
    h.write_u64(rb.rt_runs.len() as u64);
    for r in rb.rt_runs.iter() {
        hash_run(h, r);
    }
}

fn hash_math_box(h: &mut LayoutHasher, m: &MathLayoutBox) {
    h.write_rect(m.rect);
    h.write_f64(m.baseline_y_pt);
    h.write_f64(m.ascent_pt);
    h.write_f64(m.descent_pt);
    h.write_u64(m.runs.len() as u64);
    for run in m.runs.iter() {
        hash_run(h, run);
    }
    h.write_u64(m.rules.len() as u64);
    for rule in m.rules.iter() {
        h.write_rect(*rule);
    }
    h.write_u64(m.paths.len() as u64);
    for path in m.paths.iter() {
        hash_bez_path(h, path);
    }
    h.write_rgb(m.default_color);
    hash_shadings(h, &m.shadings);
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::sync::Arc;

    use rocx_contracts::{
        AuthorColorIndex, DocumentViewMode, MarkupFilter, MarkupViewMode, NodeId, PartId,
        RevisionDecoration,
    };
    use rocx_fonts::{
        FontKey, GlyphSynthesis, TextDirection, VerticalLayoutMode, VerticalRunOrientation,
    };
    use rocx_proof::{ProofCategory, ProofSeverity, ProofSpan};

    use super::{
        BlockBox, DocumentLayout, FormattingMarkBox, FormattingMarkKind, LineBox,
        PageCommentAnchor, PageLayout, ParagraphBox, PositionedCommentHighlight,
        PositionedProofSpan, PositionedRun, PositionedRunKind, SdtControlBox, SectionColumnBox,
        SubDocumentBox, TabLeaderBox,
    };
    use crate::cascade::{TabStopLeader, UnderlineStyle, VerticalAlign};
    use crate::theme::RgbColor;

    fn sample_proof_span() -> ProofSpan {
        ProofSpan {
            paragraph_id: NodeId(10),
            utf16_start: 0,
            utf16_end: 4,
            category: ProofCategory::Spelling,
            severity: ProofSeverity::Error,
            code: "spelling.unknown_word".to_owned(),
            message: "Unknown word".to_owned(),
            suggestions: vec!["Hello".to_owned()],
            compliance: None,
        }
    }

    fn sample_page(para: ParagraphBox) -> PageLayout {
        PageLayout {
            page_index: 0,
            display_page_number: 1,
            formatted_page_number: Arc::from("1"),
            section_index: 0,
            section_page_index: 0,
            section_page_count: 1,
            width_pt: 612.0,
            height_pt: 792.0,
            content_rect: kurbo::Rect::new(72.0, 72.0, 540.0, 720.0),
            is_blank_filler: false,
            columns: Arc::from([SectionColumnBox {
                column_index: 0,
                rect: kurbo::Rect::new(72.0, 72.0, 540.0, 720.0),
                blocks: Arc::from([BlockBox::Paragraph(Arc::new(para))]),
            }]),
            column_separators: Arc::from([]),
            headers: Arc::from([]),
            footers: Arc::from([]),
            watermarks: Arc::from([]),
            footnotes: Arc::from([]),
            endnotes: Arc::from([]),
            note_separators: Arc::from([]),
            note_separator_blocks: Arc::from([]),
            page_borders: Arc::from([]),
            page_borders_in_front: true,
            paper_tray_id: None,
            forms_protected: false,
            floating_anchors: Arc::from([]),
            comment_highlights: Vec::new(),
            comment_anchors: Vec::new(),
            comment_balloons: Vec::new(),
            author_colors: BTreeMap::new(),
            line_numbers: Arc::from([]),
            text_direction: TextDirection::LrTb,
        }
    }

    fn base_paragraph() -> ParagraphBox {
        let part_id = PartId::new("word/document.xml").expect("valid part id");
        let run = PositionedRun {
            part_id: part_id.clone(),
            paragraph_id: NodeId(10),
            utf16_start: 0,
            utf16_len: 4,
            is_rtl: false,
            x_pt: 72.0,
            baseline_y_pt: 84.0,
            width_pt: 24.0,
            ascent_pt: 10.0,
            descent_pt: 3.0,
            font_key: FontKey(1),
            font_size_pt: 11.0,
            synthesis: GlyphSynthesis::default(),
            color: RgbColor::new(0, 0, 0),
            underline: UnderlineStyle::Single,
            underline_color: None,
            strike: false,
            double_strike: false,
            baseline_shift_pt: 0.0,
            vertical_align: VerticalAlign::Baseline,
            kind: PositionedRunKind::Text,
            revision_decoration: None,
            hyperlink_target: None,
            glyphs: Arc::from([]),
            extras: None,
            vertical_orientation: VerticalRunOrientation::Horizontal,
            emphasis_mark: rocx_contracts::EmphasisMark::None,
            legacy_effects: crate::text_effects::LegacyTextEffects::default(),
        };
        let tl = TabLeaderBox {
            rect: kurbo::Rect::new(96.0, 72.0, 200.0, 86.0),
            baseline_y_pt: 84.0,
            leader: TabStopLeader::Dot,
            leader_char: '.',
            offset_pt: 2.0,
            advance_pt: 4.0,
            glyph_count: 10,
            font_key: FontKey(1),
            font_size_pt: 11.0,
            synthesis: GlyphSynthesis::default(),
            glyph_id: 17,
            color: RgbColor::new(0, 0, 0),
        };
        let line = LineBox {
            line_index: 0,
            rect: kurbo::Rect::new(72.0, 72.0, 200.0, 88.0),
            baseline_y_pt: 84.0,
            ascent_pt: 10.0,
            descent_pt: 3.0,
            is_rtl: false,
            is_last_line_of_paragraph: true,
            ended_by_manual_break: false,
            ended_by_page_break: false,
            ended_with_hyphen: false,
            utf16_start: 0,
            utf16_end: 4,
            runs: Arc::from([run]),
            spacers: Arc::from([]),
            list_bullet_image: None,
            tab_leaders: Arc::from([tl]),
            shadings: Arc::from([]),
            inline_borders: Arc::from([]),
            formatting_marks: Arc::from([]),
            proof_squiggles: Arc::from([]),
            language_spans: Arc::from([]),
            has_change_bar: false,
            change_bar_author_color: None,
            vertical_mode: VerticalLayoutMode::Horizontal,
        };
        ParagraphBox {
            part_id,
            paragraph_id: NodeId(10),
            style_id: Some(Arc::from("Normal")),
            rect: kurbo::Rect::new(72.0, 72.0, 540.0, 88.0),
            content_rect: kurbo::Rect::new(72.0, 72.0, 540.0, 88.0),
            utf16_len: 4,
            is_rtl: false,
            empty_line_height_pt: 14.0,
            empty_baseline_y_pt: 11.0,
            empty_caret_x_pt: 72.0,
            lines: Arc::from([line]),
            borders: Arc::from([]),
            shadings: Arc::from([]),
            proof_spans: Arc::from([]),
            proof_squiggles: Arc::from([]),
            space_before_collapsed_pt: 0.0,
            space_after_collapsed_pt: 0.0,
            contextual_spacing_applied: false,
            keep_next: false,
            keep_lines: false,
            page_break_before: false,
            vertical_mode: VerticalLayoutMode::Horizontal,
            sdt_controls: Arc::from([]),
        }
    }

    fn mutate_line(para: &mut ParagraphBox, f: impl FnOnce(&mut LineBox)) {
        let mut lines = para.lines.to_vec();
        f(&mut lines[0]);
        para.lines = Arc::from(lines);
    }

    #[test]
    fn content_hash_is_sensitive_to_all_semantic_and_painted_fields() {
        let base_para = base_paragraph();
        let base_hash = sample_page(base_para.clone()).content_hash();

        let assert_diff = |label: &str, mutator: fn(&mut ParagraphBox)| {
            let mut mutated = base_para.clone();
            mutator(&mut mutated);
            assert_ne!(
                sample_page(mutated).content_hash(),
                base_hash,
                "mutating {label} must change PageLayout::content_hash"
            );
        };

        assert_diff("p.proof_spans", |p| {
            p.proof_spans = Arc::from([sample_proof_span()]);
        });
        assert_diff("p.sdt_controls", |p| {
            p.sdt_controls = Arc::from([SdtControlBox {
                node_id: NodeId(99),
                control_kind: Arc::from("checkbox"),
                alias: Some(Arc::from("Approve")),
                tag: Some(Arc::from("tag1")),
                display_value: Arc::from("☒"),
                checked: Some(true),
                utf16_range: Some((0, 1)),
                rect: kurbo::Rect::new(10.0, 20.0, 22.0, 32.0),
                lock: rocx_store::ContentControlLock::Unlocked,
                is_placeholder: false,
                items: Arc::from([]),
                date_format: None,
                tab_index: Some(1),
                validation_error: None,
            }]);
        });
        assert_diff("p.keep_next", |p| p.keep_next = true);
        assert_diff("p.keep_lines", |p| p.keep_lines = true);
        assert_diff("p.page_break_before", |p| p.page_break_before = true);
        assert_diff("p.space_before_collapsed_pt", |p| {
            p.space_before_collapsed_pt = 6.0;
        });
        assert_diff("p.space_after_collapsed_pt", |p| {
            p.space_after_collapsed_pt = 8.0;
        });
        assert_diff("p.contextual_spacing_applied", |p| {
            p.contextual_spacing_applied = true;
        });
        assert_diff("tl.font_size_pt", |p| {
            mutate_line(p, |l| {
                let mut leaders = l.tab_leaders.to_vec();
                leaders[0].font_size_pt = 14.0;
                l.tab_leaders = Arc::from(leaders);
            });
        });
        assert_diff("tl.synthesis", |p| {
            mutate_line(p, |l| {
                let mut leaders = l.tab_leaders.to_vec();
                leaders[0].synthesis.faux_bold = true;
                l.tab_leaders = Arc::from(leaders);
            });
        });
        assert_diff("line.proof_squiggles", |p| {
            mutate_line(p, |l| {
                l.proof_squiggles = Arc::from([PositionedProofSpan {
                    span: sample_proof_span(),
                    line_index: 0,
                    x_pt: 72.0,
                    width_pt: 24.0,
                    baseline_y_pt: 84.0,
                }]);
            });
        });
        assert_diff("run.underline_color", |p| {
            mutate_line(p, |l| {
                let mut runs = l.runs.to_vec();
                runs[0].underline_color = Some(RgbColor::new(255, 0, 0));
                l.runs = Arc::from(runs);
            });
        });
        assert_diff("run.hyperlink_target", |p| {
            mutate_line(p, |l| {
                let mut runs = l.runs.to_vec();
                runs[0].hyperlink_target = Some(Arc::new("https://example.com".to_owned()));
                l.runs = Arc::from(runs);
            });
        });
        assert_diff("run.variation_coords", |p| {
            mutate_line(p, |l| {
                let mut runs = l.runs.to_vec();
                runs[0].extras = super::PositionedRunExtras::pack(
                    Some(Arc::new(vec![
                        rocx_contracts::FontVariationCoord::new(*b"wght", 700.0)
                            .expect("valid coord"),
                    ])),
                    None,
                    None,
                );
                l.runs = Arc::from(runs);
            });
        });
        assert_diff("run.revision_decoration", |p| {
            mutate_line(p, |l| {
                let mut runs = l.runs.to_vec();
                runs[0].revision_decoration = Some(RevisionDecoration {
                    kind: rocx_contracts::RevisionKind::Insertion,
                    author_color: AuthorColorIndex(2),
                });
                l.runs = Arc::from(runs);
            });
        });
        assert_diff("line.has_change_bar", |p| {
            mutate_line(p, |l| l.has_change_bar = true);
        });
        assert_diff("line.ended_with_hyphen", |p| {
            mutate_line(p, |l| l.ended_with_hyphen = true);
        });
        assert_diff("line.vertical_mode", |p| {
            mutate_line(p, |l| l.vertical_mode = VerticalLayoutMode::VerticalUax50Rl);
        });
        assert_diff("run.vertical_orientation", |p| {
            mutate_line(p, |l| {
                let mut runs = l.runs.to_vec();
                runs[0].vertical_orientation = VerticalRunOrientation::RotatedCcw90;
                l.runs = Arc::from(runs);
            });
        });
        assert_diff("line.change_bar_author_color", |p| {
            mutate_line(p, |l| l.change_bar_author_color = Some(AuthorColorIndex(1)));
        });
        assert_diff("line.formatting_marks", |p| {
            mutate_line(p, |l| {
                l.formatting_marks = Arc::from([FormattingMarkBox {
                    kind: FormattingMarkKind::ParagraphMark,
                    x_pt: 96.0,
                    baseline_y_pt: 84.0,
                    font_size_pt: 11.0,
                    advance_pt: 0.0,
                }]);
            });
        });
        assert_diff("line.list_bullet_image", |p| {
            mutate_line(p, |l| {
                l.list_bullet_image = Some(Arc::new(super::ListMarkerImage {
                    numbering_part_id: PartId::new("word/numbering.xml").expect("valid part"),
                    rel_id: Arc::from("rIdPic1"),
                    rect: kurbo::Rect::new(54.0, 73.0, 65.0, 84.0),
                }));
            });
        });

        let mut page_with_hl = sample_page(base_para.clone());
        page_with_hl
            .comment_highlights
            .push(PositionedCommentHighlight {
                comment_id: "c1".to_owned(),
                x_pt: 72.0,
                y_pt: 72.0,
                width_pt: 24.0,
                height_pt: 14.0,
                author_color: AuthorColorIndex(0),
            });
        assert_ne!(page_with_hl.content_hash(), base_hash);

        let mut page_with_anchor = sample_page(base_para.clone());
        page_with_anchor.comment_anchors.push(PageCommentAnchor {
            comment_id: "c1".to_owned(),
            part_id: base_para.part_id.clone(),
            paragraph_id: base_para.paragraph_id,
            anchor_y_pt: 84.0,
        });
        assert_ne!(page_with_anchor.content_hash(), base_hash);

        let mut page_with_author = sample_page(base_para.clone());
        page_with_author
            .author_colors
            .insert("Alice".to_owned(), AuthorColorIndex(0));
        assert_ne!(page_with_author.content_hash(), base_hash);

        // Signed zero canonicalization on collapsed spacing floats.
        let mut neg_zero = base_para.clone();
        neg_zero.space_before_collapsed_pt = -0.0;
        neg_zero.space_after_collapsed_pt = -0.0;
        assert_eq!(sample_page(neg_zero).content_hash(), base_hash);

        let base_doc = DocumentLayout {
            pages: Arc::from([Arc::new(sample_page(base_para))]),
            bookmarks: BTreeMap::new(),
            section_count: 1,
            style_cache_token: [0; 32],
            compat_mode_class: crate::compat::CompatibilityModeClass::Modern,
            toc_entries: Arc::from([]),
            caption_entries: Arc::from([]),
            index_entries: Arc::from([]),
            cited_tags: Arc::from([]),
            markup_mode: MarkupViewMode::NoMarkup,
            markup_filter: MarkupFilter::default(),
            view_mode: DocumentViewMode::PrintLayout,
            viewport_width_pt: None,
            paragraph_composer: super::ParagraphComposerMode::Greedy,
            page_background: None,
            mail_merge_skipped: false,
            query_index: super::LayoutQueryIndex::default(),
        };
        let mut diff_mode_doc = base_doc.clone();
        diff_mode_doc.markup_mode = MarkupViewMode::AllMarkup;
        assert_ne!(base_doc.layout_hash(), diff_mode_doc.layout_hash());

        let mut diff_filter_doc = base_doc.clone();
        diff_filter_doc.markup_filter.show_comments = false;
        assert_ne!(base_doc.layout_hash(), diff_filter_doc.layout_hash());

        let mut diff_view_doc = base_doc.clone();
        diff_view_doc.view_mode = DocumentViewMode::WebLayout;
        assert_ne!(base_doc.layout_hash(), diff_view_doc.layout_hash());

        let mut diff_vp_doc = diff_view_doc.clone();
        diff_vp_doc.viewport_width_pt = Some(900);
        assert_ne!(diff_view_doc.layout_hash(), diff_vp_doc.layout_hash());
    }

    #[test]
    fn subdocument_content_hash_is_sensitive_to_all_fields() {
        let part_id = PartId::new("word/document.xml").expect("part id");
        let base_sub = SubDocumentBox {
            part_id: part_id.clone(),
            node_id: NodeId(77),
            rel_id: "rId10".to_owned(),
            target_path: "chapters/ch1.docx".to_owned(),
            rect: kurbo::Rect::new(72.0, 96.0, 540.0, 130.0),
            locked: false,
        };
        let make_page = |sd: SubDocumentBox| {
            let mut p = sample_page(base_paragraph());
            let mut col = p.columns[0].clone();
            let mut blocks = col.blocks.to_vec();
            blocks.push(BlockBox::SubDocument(Arc::new(sd)));
            col.blocks = Arc::from(blocks);
            p.columns = Arc::from([col]);
            p
        };
        let base_hash = make_page(base_sub.clone()).content_hash();

        let mut d_rel = base_sub.clone();
        d_rel.rel_id = "rId11".to_owned();
        assert_ne!(make_page(d_rel).content_hash(), base_hash);

        let mut d_target = base_sub.clone();
        d_target.target_path = "chapters/ch2.docx".to_owned();
        assert_ne!(make_page(d_target).content_hash(), base_hash);

        let mut d_rect = base_sub.clone();
        d_rect.rect = kurbo::Rect::new(72.0, 100.0, 540.0, 134.0);
        assert_ne!(make_page(d_rect).content_hash(), base_hash);

        let mut d_locked = base_sub.clone();
        d_locked.locked = true;
        assert_ne!(make_page(d_locked).content_hash(), base_hash);

        let mut d_node = base_sub;
        d_node.node_id = NodeId(78);
        assert_ne!(make_page(d_node).content_hash(), base_hash);
    }

    #[test]
    fn drawing_box_image_effects_hash_is_backward_compatible_and_sensitive() {
        use rocx_contracts::{ImageColorMode, ImageEffectsSpec};

        use super::{AnchorPlacement, CropRectFraction, DrawingBox};

        let part_id = PartId::new("word/document.xml").expect("part id");
        let base_drawing = DrawingBox {
            node_id: NodeId(55),
            part_id,
            embed_rel_id: Some(Arc::from("rId5")),
            rect: kurbo::Rect::new(72.0, 96.0, 216.0, 240.0),
            rotation_deg: 0.0,
            flip_h: false,
            flip_v: false,
            opacity: 1.0,
            crop: CropRectFraction::default(),
            vector_path: None,
            fill_color: None,
            stroke_color: None,
            stroke_width_pt: 0.0,
            textbox_blocks: Arc::from([]),
            image_effects: None,
            stroke_dash: rocx_contracts::ShapeStrokeDash::Solid,
            linked_txbx_id: None,
            linked_txbx_seq: None,
            has_overflow: false,
            diagram_shapes: Arc::from([]),
            attachment_card: None,
            shape_fill: None,
            text_warp: None,
            style_extras: None,
        };
        let make_page = |db: DrawingBox| {
            let mut page = sample_page(base_paragraph());
            page.floating_anchors = Arc::from([AnchorPlacement {
                node_id: db.node_id,
                rect: db.rect,
                behind_doc: false,
                allow_overlap: false,
                wrap_polygon_pt: Arc::from([]),
                drawing: Some(Arc::new(db)),
            }]);
            page
        };

        let hash_none = make_page(base_drawing.clone()).content_hash();

        // Confirm zero extra bytes hashed when image_effects is None via manual LayoutHasher check.
        let mut raw_h1 = super::LayoutHasher::new();
        super::hash_drawing_box(&mut raw_h1, &base_drawing);
        let mut identity_fx = base_drawing.clone();
        identity_fx.image_effects = Some(Box::new(ImageEffectsSpec::default()));
        let mut raw_h2 = super::LayoutHasher::new();
        super::hash_drawing_box(&mut raw_h2, &identity_fx);
        assert_ne!(raw_h1.finish(), raw_h2.finish());

        // Every ImageEffectsSpec field mutates PageLayout::content_hash() deterministically.
        let fx_base = ImageEffectsSpec {
            color_mode: ImageColorMode::BlackWhite,
            brightness: 10,
            contrast: -5,
            saturation: 20,
            gamma: 1.4,
            red_offset: 3,
            green_offset: -2,
            blue_offset: 4,
            bilevel_threshold: 128,
            ..ImageEffectsSpec::default()
        };
        let mut d_fx = base_drawing.clone();
        d_fx.image_effects = Some(Box::new(fx_base));
        let h_fx = make_page(d_fx.clone()).content_hash();
        assert_ne!(h_fx, hash_none);

        for mutated in [
            ImageEffectsSpec {
                color_mode: ImageColorMode::Washout,
                ..fx_base
            },
            ImageEffectsSpec {
                brightness: 11,
                ..fx_base
            },
            ImageEffectsSpec {
                contrast: -6,
                ..fx_base
            },
            ImageEffectsSpec {
                saturation: 21,
                ..fx_base
            },
            ImageEffectsSpec {
                gamma: 1.5,
                ..fx_base
            },
            ImageEffectsSpec {
                red_offset: 4,
                ..fx_base
            },
            ImageEffectsSpec {
                green_offset: -3,
                ..fx_base
            },
            ImageEffectsSpec {
                blue_offset: 5,
                ..fx_base
            },
            ImageEffectsSpec {
                bilevel_threshold: 200,
                ..fx_base
            },
            ImageEffectsSpec {
                duotone: Some([[0, 0, 0, 255], [255, 200, 100, 255]]),
                ..fx_base
            },
            ImageEffectsSpec {
                color_change_from: Some([255, 0, 0, 255]),
                color_change_to: Some([0, 0, 0, 0]),
                ..fx_base
            },
            ImageEffectsSpec {
                color_replace: Some([10, 20, 30, 255]),
                ..fx_base
            },
            ImageEffectsSpec {
                hue_shift_deg: 45,
                ..fx_base
            },
            ImageEffectsSpec {
                lum_shift: -15,
                ..fx_base
            },
            ImageEffectsSpec {
                tint_hue_deg: 120,
                tint_amount: 35,
                ..fx_base
            },
            ImageEffectsSpec {
                blur_radius_px: 4.0,
                ..fx_base
            },
            ImageEffectsSpec {
                artistic_effect: rocx_contracts::ArtisticImageEffect::GlowEdges,
                artistic_param: 3,
                ..fx_base
            },
        ] {
            let mut d = base_drawing.clone();
            d.image_effects = Some(Box::new(mutated));
            assert_ne!(make_page(d).content_hash(), h_fx);
        }

        // Verify shape stroke_dash / linked_txbx_* / has_overflow mutations alter hash
        // while keeping default values strictly identical.
        for mutate in [
            |d: &mut DrawingBox| d.stroke_dash = rocx_contracts::ShapeStrokeDash::Dash,
            |d: &mut DrawingBox| d.stroke_dash = rocx_contracts::ShapeStrokeDash::Dot,
            |d: &mut DrawingBox| d.stroke_dash = rocx_contracts::ShapeStrokeDash::DashDot,
            |d: &mut DrawingBox| d.linked_txbx_id = Some(42),
            |d: &mut DrawingBox| {
                d.linked_txbx_id = Some(42);
                d.linked_txbx_seq = Some(1);
            },
            |d: &mut DrawingBox| d.has_overflow = true,
        ] {
            let mut d = base_drawing.clone();
            mutate(&mut d);
            assert_ne!(make_page(d).content_hash(), hash_none);
        }

        // Verify DiagramShapeBox::image fields (including unrotated_image_rect) mutate
        // PageLayout::content_hash() and DocumentLayout::layout_hash() without altering non-image shapes.
        let non_img_shape = crate::smartart::DiagramShapeBox {
            rect: kurbo::Rect::new(0.0, 0.0, 40.0, 20.0),
            vector_path: None,
            fill_color: Some(RgbColor::new(10, 20, 30)),
            stroke_color: None,
            stroke_width_pt: 0.0,
            stroke_dash: rocx_contracts::ShapeStrokeDash::Solid,
            runs: Vec::new(),
            image: None,
            shape_fill: None,
            text_warp: None,
            style_extras: None,
        };
        let mut d_plain_shape = base_drawing.clone();
        d_plain_shape.diagram_shapes = Arc::from([non_img_shape.clone()]);
        let mut raw_plain_a = super::LayoutHasher::new();
        super::hash_diagram_shape_box(&mut raw_plain_a, &non_img_shape);
        let h_plain_shape = make_page(d_plain_shape).content_hash();

        let base_img = crate::smartart::DiagramShapeImage {
            embed_rel_id: Arc::from("rId1"),
            source_part_id: None,
            crop: crate::drawing::CropRectFraction::default(),
            opacity: 1.0,
            rotation_deg: 0.0,
            flip_h: false,
            flip_v: false,
            image_effects: None,
            unrotated_image_rect: Some(kurbo::Rect::new(0.0, 0.0, 40.0, 20.0)),
        };
        let img_shape = crate::smartart::DiagramShapeBox {
            image: Some(Box::new(base_img.clone())),
            ..non_img_shape
        };
        let mut d_img_shape = base_drawing.clone();
        d_img_shape.diagram_shapes = Arc::from([img_shape.clone()]);
        let h_img_base = make_page(d_img_shape.clone()).content_hash();
        assert_ne!(h_img_base, h_plain_shape);
        let mut raw_plain_b = super::LayoutHasher::new();
        super::hash_diagram_shape_box(&mut raw_plain_b, &d_img_shape.diagram_shapes[0]);
        assert_ne!(raw_plain_a.finish(), raw_plain_b.finish());

        let mutated_imgs = [
            crate::smartart::DiagramShapeImage {
                embed_rel_id: Arc::from("rId2"),
                ..base_img.clone()
            },
            crate::smartart::DiagramShapeImage {
                source_part_id: Some(PartId::new("word/diagrams/drawing1.xml").unwrap()),
                ..base_img.clone()
            },
            crate::smartart::DiagramShapeImage {
                crop: crate::drawing::CropRectFraction {
                    left: 0.25,
                    ..base_img.crop
                },
                ..base_img.clone()
            },
            crate::smartart::DiagramShapeImage {
                opacity: 0.5,
                ..base_img.clone()
            },
            crate::smartart::DiagramShapeImage {
                rotation_deg: 45.0,
                ..base_img.clone()
            },
            crate::smartart::DiagramShapeImage {
                flip_h: true,
                ..base_img.clone()
            },
            crate::smartart::DiagramShapeImage {
                flip_v: true,
                ..base_img.clone()
            },
            crate::smartart::DiagramShapeImage {
                image_effects: Some(fx_base),
                ..base_img.clone()
            },
            crate::smartart::DiagramShapeImage {
                unrotated_image_rect: Some(kurbo::Rect::new(2.0, 4.0, 42.0, 24.0)),
                ..base_img.clone()
            },
            crate::smartart::DiagramShapeImage {
                unrotated_image_rect: None,
                ..base_img
            },
        ];
        for mut_img in mutated_imgs {
            let mut s = img_shape.clone();
            s.image = Some(Box::new(mut_img));
            let mut d = base_drawing.clone();
            d.diagram_shapes = Arc::from([s]);
            let page = make_page(d);
            assert_ne!(page.content_hash(), h_img_base);
            let doc_a = super::DocumentLayout {
                pages: Arc::from([Arc::new(make_page(d_img_shape.clone()))]),
                bookmarks: std::collections::BTreeMap::new(),
                section_count: 1,
                style_cache_token: [0; 32],
                compat_mode_class: crate::compat::CompatibilityModeClass::Modern,
                toc_entries: Arc::from([]),
                caption_entries: Arc::from([]),
                index_entries: Arc::from([]),
                cited_tags: Arc::from([]),
                markup_mode: rocx_contracts::MarkupViewMode::Original,
                markup_filter: rocx_contracts::MarkupFilter::default(),
                view_mode: rocx_contracts::DocumentViewMode::PrintLayout,
                viewport_width_pt: None,
                paragraph_composer: super::ParagraphComposerMode::Greedy,
                page_background: None,
                mail_merge_skipped: false,
                query_index: super::LayoutQueryIndex::default(),
            };
            let doc_b = super::DocumentLayout {
                pages: Arc::from([Arc::new(page)]),
                ..doc_a.clone()
            };
            assert_ne!(doc_a.layout_hash(), doc_b.layout_hash());
        }
    }
}
