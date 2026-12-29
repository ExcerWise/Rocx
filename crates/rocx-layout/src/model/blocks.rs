use super::{
    Arc, AuthorColorIndex, BorderBox, FormattingMarkBox, InlineSpacerBox, NodeId, PartId,
    PositionedLanguageSpan, PositionedProofSpan, PositionedRun, ProofSpan, SdtControlBox,
    ShadingBox, TabLeaderBox, TableBox, VerticalLayoutMode,
};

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
    /// True when the paragraph's effective style enables automatic redaction (`<rocx:redact/>`).
    pub redacted: bool,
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
