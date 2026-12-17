use super::{
    Arc, DrawingBox, EmphasisMark, FontKey, FontVariationCoord, GlyphSynthesis, LegacyTextEffects,
    MathLayoutBox, NodeId, PartId, RevisionDecoration, RgbColor, RubyLayoutBox, TabStopLeader,
    TextEffectsSpec, UnderlineStyle, VerticalAlign, VerticalRunOrientation,
};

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
