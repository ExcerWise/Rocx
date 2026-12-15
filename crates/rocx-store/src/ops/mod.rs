//! Tree operation vocabulary and pure execution primitives.

pub mod chart;
pub mod comments;
pub mod drawing;
pub mod fields;
pub mod form_validation;
pub mod formatting;
pub mod lifecycle;
pub mod links;
pub mod media_ole;
pub mod privacy;
pub mod review;
pub mod sdt;
pub mod section;
pub mod table;
pub mod text;

pub use crate::barcode::read_barcode_spec;
pub use chart::{
    ChartAxisBoundsUpdate, ChartAxisSummary, ChartAxisTarget, ChartLegendPos, ChartPlotKind,
    ChartSeriesSummary, ChartSeriesUpdate, ChartSummary, read_chart_summary,
};
pub use drawing::{
    CompressedImageTarget, DECORATIVE_EXT_URI, DrawingAnchorSpec, DrawingCrop, DrawingPositionSpec,
    DrawingWrap, DrawingWrapText, HorizontalAlign, HorizontalPlacement, HorizontalRelativeFrom,
    MAX_LINKED_TEXTBOX_CHAIN, ShapeInsertSpec, ShapeSummary, ShapeTextInsets, ShapeUpdateSpec,
    ShapeVerticalAnchor, VerticalAlign, VerticalPlacement, VerticalRelativeFrom,
    read_drawing_decorative, read_drawing_effects, read_shape_summary,
};
pub(crate) use drawing::{linked_txbx_affected_drawing_ids, require_editable_drawing};
pub use fields::{
    CaptionPosition, CompiledIndexParagraph, EquationInput, IndexEntrySpec, LegacyFormFieldKind,
    LegacyFormFieldSpec, MAX_LEGACY_DROPDOWN_ENTRIES, MAX_LEGACY_TEXT_MAX_LENGTH, PageFieldKind,
    TocEntry, extract_citation_tag, field_switch_takes_value, first_field_positional_arg,
    is_bibliography_sdt_updatable, is_field_updatable, is_index_sdt_updatable,
    is_table_formula_updatable, is_toc_sdt_updatable, read_doc_variables, set_doc_variable,
};
pub use formatting::{
    is_non_content_block_marker, read_drop_cap_spec, read_rpr_opentype, read_rpr_variations,
};
pub(crate) use lifecycle::push_unique_part;
pub use lifecycle::{
    AppPropertiesSummary, HeaderFooterKind, HeaderFooterType, LifecycleOp, MultilevelListLevelSpec,
    MultilevelListSpec, NoteNumberFormat, NotePosition, NoteRestartRule,
    NumberingDefinitionSummary, ThemeColorSchemeSpec, ThemeFontSchemeSpec, WatermarkSpec,
    WebDivSpec, WebSettingsSpec, list_numbering_definitions, read_app_properties_summary,
    read_core_language, read_core_properties, read_custom_properties, read_default_tab_stop_twips,
    read_hyphenation_settings, read_paragraph_composer, read_web_settings,
    recompute_app_properties, write_web_settings,
};
pub use media_ole::{
    EXECUTABLE_BLOCKLIST_EXTENSIONS, EmbeddedMediaSpec, EmbeddedObjectKind, EmbeddedObjectSummary,
    EmbeddedObjectUpdateSpec, INERT_OLE_ALLOWLIST_EXTENSIONS, MAX_EMBEDDED_OBJECT_BYTES,
    MEDIA_ALLOWLIST_EXTENSIONS, MediaPosterImage, default_prog_id_for_ext,
    extract_embedded_object_bytes, extract_embedded_object_bytes_in_part, format_byte_size_label,
    has_executable_magic_bytes, list_embedded_objects, read_embedded_object_summary,
    safe_svg_label, sanitize_online_media_url, validate_media_filename_and_bytes,
    validate_ole_filename_and_bytes,
};
pub use privacy::{
    apply_scrub_privacy_metadata, audit_privacy_metadata, scrub_image_metadata_bytes,
};
pub use sdt::{
    ContentControlKind, ContentControlListItem, ContentControlLock, ContentControlSummary,
    ContentControlValue, SdtFormProps, apply_sdt_op_with_signature_provider,
    authorize_signature_control_kind, authorize_signature_sdt_provider, inline_sdt_at_utf16,
    inline_sdt_start_utf16, is_form_eligible_sdt, list_document_content_controls,
    parse_sdt_form_props, reject_if_signature_control_kind, sync_sdts_from_custom_xml,
    update_custom_xml_node_and_sync, validate_form_field_value,
};
pub use section::{
    HeaderFooterSlotSummary, MAX_SECTION_COLUMNS, PageBordersDisplay, PageBordersOffset,
    PageBordersSpec, PageBordersZOrder, SectionColumnEntry, SectionColumnsSpec,
    SectionHeaderFooterSummary, SectionPageSetupSpec, SectionVerticalAlign,
    read_first_section_page_number_start, read_section_hf_state, read_section_line_numbering,
    section_anchor_paragraph,
};
pub use table::{
    TableAlignment, TableBorderEdge, TableBorderWrite, TableCellHorizontalAlignment,
    TableCellMarginsSpec, TableCellVerticalAlignment, TableFloatingPositionSpec, TableLookSpec,
    TableRowHeightRule, TableSortKey, TableSortSpec, TableWidthUnit,
    TrackedTableCellPropertiesSpec, TrackedTablePropertiesSpec, TrackedTableRowPropertiesSpec,
};
pub use text::is_inline_unit_atom;

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::sync::Arc;

use rocx_contracts::{
    DropCapSpec, EmphasisMark, FontVariationCoord, FormValidationRule, ImageEffectsSpec,
    LineNumberingSpec, NodeId, OpenTypeFeatureSettings, PartId, RubySpec, TextTableSeparator,
};
use serde::{Deserialize, Serialize};

use crate::barcode::BarcodeSpec;
use crate::errors::StoreRejection;
use crate::namespaces::{PrefixTag, XmlNamespace};
use crate::package::OoxmlPackage;
use crate::smartart::SmartArtSpec;
use crate::tree::{
    ElementMeta, NodeIdAllocator, NodeKind, OoxmlAttribute, OoxmlElement, OoxmlNode, OoxmlPart,
    OoxmlText, PartIndex,
};
use crate::xml::NamespaceBinding;
use crate::xml_util::{is_valid_xml_text, is_xml_ncname};

/// Maximum TWIPS magnitude allowed for section/tab signed measurements (`22 inches`).
pub const MAX_TWIPS_SIGNED: i32 = 31_680;
/// Maximum positive page size dimension in twips (`44 inches`, ECMA-376 layout cap).
pub const MAX_PAGE_SIZE_TWIPS: i32 = 63_360;
const MAX_GUARD_DEPTH: usize = 256;

/// Accepted WordprocessingML run property child elements (Design D8 boundary).
pub const ACCEPTED_RUN_PROPERTIES: [&str; 20] = [
    "rFonts",
    "sz",
    "szCs",
    "color",
    "b",
    "bCs",
    "i",
    "iCs",
    "u",
    "strike",
    "dstrike",
    "highlight",
    "vertAlign",
    "position",
    "caps",
    "smallCaps",
    "spacing",
    "w",
    "kern",
    "em",
];

/// Run property elements that are preserved if omitted rather than dropped by `SetRunProperties`.
pub const ADDITIVE_RUN_PROPERTIES: [&str; 2] = ["rtl", "rStyle"];

/// Accepted WordprocessingML paragraph property child elements (Design D8 boundary).
pub const ACCEPTED_PARAGRAPH_PROPERTIES: [&str; 14] = [
    "pStyle",
    "jc",
    "spacing",
    "ind",
    "tabs",
    "numPr",
    "keepNext",
    "keepLines",
    "widowControl",
    "pageBreakBefore",
    "contextualSpacing",
    "shd",
    "bidi",
    "outlineLvl",
];

/// Canonical WordprocessingML direct child property entry (`<w:{local_name} w:...="..."/>`).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct OoxmlProperty {
    /// Local element name inside `w:rPr` or `w:pPr` (without `w:` prefix).
    pub local_name: String,
    /// `w:` attributes carried on the child element.
    pub attributes: BTreeMap<String, String>,
}

impl OoxmlProperty {
    /// Constructs a flag property element with no attributes (for example `<w:b/>`).
    #[must_use]
    pub fn flag(local_name: impl Into<String>) -> Self {
        Self {
            local_name: local_name.into(),
            attributes: BTreeMap::new(),
        }
    }

    /// Constructs a property element with a single `w:val` attribute.
    #[must_use]
    pub fn val(local_name: impl Into<String>, value: impl Into<String>) -> Self {
        let mut attributes = BTreeMap::new();
        attributes.insert("val".to_owned(), value.into());
        Self {
            local_name: local_name.into(),
            attributes,
        }
    }

    /// Constructs a property element with explicit `w:` attributes.
    #[must_use]
    pub fn with_attrs<I, K, V>(local_name: impl Into<String>, attrs: I) -> Self
    where
        I: IntoIterator<Item = (K, V)>,
        K: Into<String>,
        V: Into<String>,
    {
        let attributes = attrs
            .into_iter()
            .map(|(k, v)| (k.into(), v.into()))
            .collect();
        Self {
            local_name: local_name.into(),
            attributes,
        }
    }
}

/// Tab stop alignment (`ST_TabJc`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum TabAlignment {
    /// Left-aligned tab stop.
    #[default]
    Left,
    /// Center-aligned tab stop.
    Center,
    /// Right-aligned tab stop.
    Right,
    /// Decimal-aligned tab stop.
    Decimal,
    /// Bar tab stop.
    Bar,
    /// List/numbering tab stop.
    Num,
    /// Clear inherited tab stop.
    Clear,
}

impl TabAlignment {
    /// Returns the OOXML `w:val` token for this tab alignment.
    #[must_use]
    pub const fn as_wml_str(self) -> &'static str {
        match self {
            Self::Left => "left",
            Self::Center => "center",
            Self::Right => "right",
            Self::Decimal => "decimal",
            Self::Bar => "bar",
            Self::Num => "num",
            Self::Clear => "clear",
        }
    }

    /// Parses an OOXML `w:val` token into a [`TabAlignment`].
    #[must_use]
    pub fn from_wml_str(raw: &str) -> Option<Self> {
        match raw {
            "left" | "start" => Some(Self::Left),
            "center" => Some(Self::Center),
            "right" | "end" => Some(Self::Right),
            "decimal" => Some(Self::Decimal),
            "bar" => Some(Self::Bar),
            "num" => Some(Self::Num),
            "clear" => Some(Self::Clear),
            _ => None,
        }
    }
}

/// Tab stop leader fill character (`ST_TabTlc`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum TabLeader {
    /// No leader fill.
    #[default]
    None,
    /// Dotted leader.
    Dot,
    /// Hyphen leader.
    Hyphen,
    /// Underscore leader.
    Underscore,
    /// Heavy underscore leader.
    Heavy,
    /// Middle-dot leader.
    MiddleDot,
}

impl TabLeader {
    /// Returns the OOXML `w:leader` token for this leader style.
    #[must_use]
    pub const fn as_wml_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Dot => "dot",
            Self::Hyphen => "hyphen",
            Self::Underscore => "underscore",
            Self::Heavy => "heavy",
            Self::MiddleDot => "middleDot",
        }
    }

    /// Parses an OOXML `w:leader` token into a [`TabLeader`].
    #[must_use]
    pub fn from_wml_str(raw: &str) -> Option<Self> {
        match raw {
            "none" => Some(Self::None),
            "dot" => Some(Self::Dot),
            "hyphen" => Some(Self::Hyphen),
            "underscore" => Some(Self::Underscore),
            "heavy" => Some(Self::Heavy),
            "middleDot" => Some(Self::MiddleDot),
            _ => None,
        }
    }
}

/// One paragraph custom tab stop definition (`w:tab`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct TabStopWrite {
    /// Tab position relative to paragraph margin in twips.
    pub position_twips: i32,
    /// Alignment mode.
    pub alignment: TabAlignment,
    /// Leader fill style.
    pub leader: TabLeader,
}

/// One edge of `CT_PBdr` (`w:pBdr`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum BorderEdgeName {
    /// Top border edge.
    Top,
    /// Left border edge.
    Left,
    /// Bottom border edge.
    Bottom,
    /// Right border edge.
    Right,
    /// Border between consecutive identically formatted paragraphs.
    Between,
    /// Margin bar border edge.
    Bar,
}

impl BorderEdgeName {
    /// Canonical `CT_PBdr` child order.
    pub const ALL: [Self; 6] = [
        Self::Top,
        Self::Left,
        Self::Bottom,
        Self::Right,
        Self::Between,
        Self::Bar,
    ];

    /// Returns the WML element local name for this edge.
    #[must_use]
    pub const fn as_wml_local(self) -> &'static str {
        match self {
            Self::Top => "top",
            Self::Left => "left",
            Self::Bottom => "bottom",
            Self::Right => "right",
            Self::Between => "between",
            Self::Bar => "bar",
        }
    }
}

/// One edge write for paragraph or table borders (`CT_Border`).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct BorderEdgeWrite {
    /// Border edge side.
    pub edge: BorderEdgeName,
    /// `w:val` border pattern (for example `single`, `double`, `none`).
    pub val: String,
    /// Optional width in eighths of a point (`w:sz`).
    pub size_eighths_pt: Option<u32>,
    /// Optional spacing offset in points (`w:space`).
    pub space_pt: Option<u32>,
    /// Optional `w:color` hex RGB or `auto`.
    pub color: Option<String>,
    /// Optional `w:themeColor`.
    pub theme_color: Option<String>,
    /// Optional `w:themeTint`.
    pub theme_tint: Option<String>,
    /// Optional `w:themeShade`.
    pub theme_shade: Option<String>,
    /// Optional `w:shadow` flag.
    pub shadow: Option<bool>,
    /// Optional `w:frame` flag.
    pub frame: Option<bool>,
}

impl BorderEdgeWrite {
    /// Constructs a border edge write with required edge and `w:val` style.
    #[must_use]
    pub fn new(edge: BorderEdgeName, val: impl Into<String>) -> Self {
        Self {
            edge,
            val: val.into(),
            size_eighths_pt: None,
            space_pt: None,
            color: None,
            theme_color: None,
            theme_tint: None,
            theme_shade: None,
            shadow: None,
            frame: None,
        }
    }
}

/// Numbering list definition kind created when `word/numbering.xml` needs a new list.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum ListKind {
    /// Bulleted list cycling standard Word bullet glyphs.
    #[default]
    Bullet,
    /// Numbered list cycling `decimal`, `lowerLetter`, `lowerRoman`.
    Ordered,
}

/// Page orientation (`ST_PageOrientation`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum PageOrientation {
    /// Vertical page orientation.
    Portrait,
    /// Horizontal page orientation.
    Landscape,
}

impl PageOrientation {
    /// Returns the OOXML `w:orient` attribute value.
    #[must_use]
    pub const fn as_wml_str(self) -> &'static str {
        match self {
            Self::Portrait => "portrait",
            Self::Landscape => "landscape",
        }
    }
}

/// Section break start behavior (`ST_SectionMark`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum SectionBreakType {
    /// Next page break (`w:type` omitted).
    NextPage,
    /// Continuous section break (`w:type w:val="continuous"`).
    Continuous,
    /// Next odd-numbered page (`w:type w:val="oddPage"`).
    OddPage,
    /// Next even-numbered page (`w:type w:val="evenPage"`).
    EvenPage,
}

impl SectionBreakType {
    /// Returns the `w:val` value for explicit break marks, or `None` for `NextPage`.
    #[must_use]
    pub const fn as_wml_str(self) -> Option<&'static str> {
        match self {
            Self::NextPage => None,
            Self::Continuous => Some("continuous"),
            Self::OddPage => Some("oddPage"),
            Self::EvenPage => Some("evenPage"),
        }
    }
}

/// Granular semantic impact published by a committed transaction.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum ImpactClass {
    /// Local text change within one paragraph.
    TextLocal = 0,
    /// Formatting/property change within one paragraph.
    ParagraphLocal = 1,
    /// Block-level split/join/delete/story change affecting layout flow.
    FlowStructural = 2,
    /// Global change (section geometry, shared parts, header/footer/notes).
    Global = 3,
}

/// Declarative semantic operation admitted by `TreeDocumentStore`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum TreeDocOp {
    /// Inserts UTF-8 text at UTF-16 `offset` in `paragraph_id`.
    InsertText {
        /// Target paragraph [`NodeId`].
        paragraph_id: NodeId,
        /// UTF-16 insertion offset inside Final projected text.
        offset: usize,
        /// Valid XML 1.0 text to insert.
        text: String,
    },
    /// Deletes the UTF-16 range `[start, end)` in `paragraph_id`.
    DeleteText {
        /// Target paragraph [`NodeId`].
        paragraph_id: NodeId,
        /// Inclusive UTF-16 start offset.
        start: usize,
        /// Exclusive UTF-16 end offset.
        end: usize,
    },
    /// Inserts a `<w:tab/>` atom at UTF-16 `offset` in `paragraph_id`.
    InsertTab {
        /// Target paragraph [`NodeId`].
        paragraph_id: NodeId,
        /// UTF-16 insertion offset.
        offset: usize,
    },
    /// Inserts a `<w:br/>` line break atom at UTF-16 `offset` in `paragraph_id`.
    InsertHardBreak {
        /// Target paragraph [`NodeId`].
        paragraph_id: NodeId,
        /// UTF-16 insertion offset.
        offset: usize,
    },
    /// Inserts a `<w:br w:type="page"/>` page break atom at UTF-16 `offset` in `paragraph_id`.
    InsertPageBreak {
        /// Target paragraph [`NodeId`].
        paragraph_id: NodeId,
        /// UTF-16 insertion offset.
        offset: usize,
    },
    /// Splits `paragraph_id` at UTF-16 `offset`, cloning `w:pPr` (without `w:sectPr`) onto the new tail.
    SplitParagraph {
        /// Paragraph [`NodeId`] to split.
        paragraph_id: NodeId,
        /// UTF-16 split offset.
        offset: usize,
        /// Optional `w:pStyle` applied to the new trailing paragraph instead of cloning the head's style.
        tail_style_id: Option<String>,
    },
    /// Joins adjacent sibling paragraphs `first_id` and `second_id`.
    JoinParagraphs {
        /// Leading paragraph [`NodeId`].
        first_id: NodeId,
        /// Immediately following sibling paragraph [`NodeId`].
        second_id: NodeId,
    },
    /// Deletes a paragraph, table, or table row block if structural invariants permit.
    DeleteBlock {
        /// Block [`NodeId`] to remove.
        block_id: NodeId,
    },
    /// Atomically moves `<w:body>` child range `[start_index, end_index)` before `target_index`,
    /// preserving all child blocks/tables/bookmarks/comments and never moving or crossing `<w:sectPr>`.
    MoveBodyBlockRange {
        /// Inclusive start child index in `<w:body>`.
        start_index: usize,
        /// Exclusive end child index in `<w:body>` (`start_index < end_index`).
        end_index: usize,
        /// Target insertion child index in `<w:body>` prior to move.
        target_index: usize,
    },
    /// Replaces all block content inside `story_root_id` with plain paragraphs while keeping body `w:sectPr`.
    ReplaceStoryBlocks {
        /// Target story root (`w:body`, `w:hdr`, `w:ftr`, `w:footnote`, etc.).
        story_root_id: NodeId,
        /// Plain-text paragraphs to materialize.
        paragraphs: Vec<String>,
    },
    /// Replaces D8 accepted run formatting properties over `[start, end)` in `paragraph_id`.
    SetRunProperties {
        /// Target paragraph [`NodeId`].
        paragraph_id: NodeId,
        /// Inclusive UTF-16 start offset.
        start: usize,
        /// Exclusive UTF-16 end offset.
        end: usize,
        /// Desired D8 run property set (`w:rtl`/`w:rStyle` stay preserved if omitted; `w:lang` stays preserved).
        properties: Vec<OoxmlProperty>,
    },
    /// Updates or clears `<w:lang>` (`w:val`, `w:eastAsia`, `w:bidi`) and `<w:noProof/>` over `[start, end)` in `paragraph_id`.
    SetRunLanguage {
        /// Target paragraph [`NodeId`].
        paragraph_id: NodeId,
        /// Inclusive UTF-16 start offset.
        start: usize,
        /// Exclusive UTF-16 end offset (`start < end`).
        end: usize,
        /// `None` preserves existing `w:lang/@w:val`; `Some(None)` clears; `Some(Some(tag))` sets `w:val`.
        lang: Option<Option<String>>,
        /// `None` preserves existing `w:lang/@w:eastAsia`; `Some(None)` clears; `Some(Some(tag))` sets `w:eastAsia`.
        east_asia: Option<Option<String>>,
        /// `None` preserves existing `w:lang/@w:bidi`; `Some(None)` clears; `Some(Some(tag))` sets `w:bidi`.
        bidi: Option<Option<String>>,
        /// `None` preserves existing `<w:noProof>`; `Some(true)` sets `<w:noProof/>`; `Some(false)` removes `<w:noProof>`.
        no_proof: Option<bool>,
    },
    /// Updates or clears `<w:lang>` (`w:val`, `w:eastAsia`, `w:bidi`) and `<w:noProof/>`
    /// across every non-empty paragraph in the target story in a single tree pass.
    SetDocumentLanguage {
        /// `None` preserves existing `w:lang/@w:val`; `Some(None)` clears; `Some(Some(tag))` sets `w:val`.
        lang: Option<Option<String>>,
        /// `None` preserves existing `w:lang/@w:eastAsia`; `Some(None)` clears; `Some(Some(tag))` sets `w:eastAsia`.
        east_asia: Option<Option<String>>,
        /// `None` preserves existing `w:lang/@w:bidi`; `Some(None)` clears; `Some(Some(tag))` sets `w:bidi`.
        bidi: Option<Option<String>>,
        /// `None` preserves existing `<w:noProof>`; `Some(true)` sets `<w:noProof/>`; `Some(false)` removes `<w:noProof>`.
        no_proof: Option<bool>,
    },
    /// Updates OpenType typography settings, variable font axes, character width scaling,
    /// and/or kerning threshold over UTF-16 range `[start, end)` in `paragraph_id`.
    SetRunTypography {
        /// Target paragraph [`NodeId`].
        paragraph_id: NodeId,
        /// Inclusive UTF-16 start offset.
        start: usize,
        /// Exclusive UTF-16 end offset (`start < end`).
        end: usize,
        /// Replacement OpenType settings (`None` preserves existing `w14:` typography children).
        opentype: Option<OpenTypeFeatureSettings>,
        /// Replacement variable font axis coordinates (`None` preserves `<rocx:fontVars>`; empty clears).
        variations: Option<Vec<FontVariationCoord>>,
        /// Optional character width scale percentage (`None` preserves `<w:w>`; `Some(None)` clears; `Some(Some(pct))` sets `1..=600`).
        char_scale_pct: Option<Option<u16>>,
        /// Optional kerning minimum threshold in half-points (`None` preserves `<w:kern>`; `Some(None)` clears; `Some(Some(hp))` sets `0..=3276`).
        kerning_min_half_pt: Option<Option<u32>>,
    },
    /// Sets or clears `<w:em>` emphasis mark over UTF-16 range `[start, end)` in `paragraph_id`.
    SetEmphasisMark {
        /// Target paragraph [`NodeId`].
        paragraph_id: NodeId,
        /// Inclusive UTF-16 start offset.
        start: usize,
        /// Exclusive UTF-16 end offset (`start < end`).
        end: usize,
        /// Emphasis mark variant (`EmphasisMark::None` removes `<w:em>`).
        mark: EmphasisMark,
    },
    /// Inserts or wraps `[start, end)` in `paragraph_id` with a `<w:ruby>` phonetic guide.
    InsertRuby {
        /// Target paragraph [`NodeId`].
        paragraph_id: NodeId,
        /// Inclusive UTF-16 start offset.
        start: usize,
        /// Exclusive UTF-16 end offset (`start <= end`).
        end: usize,
        /// Phonetic guide specification.
        spec: RubySpec,
    },
    /// Updates an existing `<w:ruby>` phonetic guide identified by `ruby_node_id` in `paragraph_id`.
    UpdateRuby {
        /// Target paragraph [`NodeId`].
        paragraph_id: NodeId,
        /// Target `<w:ruby>` [`NodeId`].
        ruby_node_id: NodeId,
        /// Replacement phonetic guide specification.
        spec: RubySpec,
    },
    /// Unwraps an existing `<w:ruby>` phonetic guide back to its `<w:rubyBase>` content.
    RemoveRuby {
        /// Target paragraph [`NodeId`].
        paragraph_id: NodeId,
        /// Target `<w:ruby>` [`NodeId`].
        ruby_node_id: NodeId,
    },
    /// Replaces D8 accepted paragraph formatting properties on `paragraph_id`.
    SetParagraphProperties {
        /// Target paragraph [`NodeId`].
        paragraph_id: NodeId,
        /// Desired D8 paragraph property set.
        properties: Vec<OoxmlProperty>,
        /// Optional update to `<w:suppressLineNumbers/>` (`None` preserves existing).
        suppress_line_numbers: Option<bool>,
        /// Optional update to `<w:suppressAutoHyphens/>` (`None` preserves existing).
        suppress_auto_hyphens: Option<bool>,
    },
    /// Replaces D8 accepted run properties on the paragraph mark (`w:pPr/w:rPr`) of `paragraph_id`.
    SetParagraphMarkProperties {
        /// Target paragraph [`NodeId`].
        paragraph_id: NodeId,
        /// Desired D8 run property set for `w:pPr/w:rPr`.
        properties: Vec<OoxmlProperty>,
    },
    /// Clears M16 OpenType (`w14:*`), variable font (`rocx:fontVars`), `w:w`, and `w:kern` from `w:pPr/w:rPr`.
    ClearParagraphMarkTypography {
        /// Target paragraph [`NodeId`].
        paragraph_id: NodeId,
    },
    /// Replaces custom tab stops (`w:pPr/w:tabs`) on `paragraph_id`.
    SetParagraphTabStops {
        /// Target paragraph [`NodeId`].
        paragraph_id: NodeId,
        /// Replacement tab stops.
        stops: Vec<TabStopWrite>,
        /// Optional inherited stop positions to suppress with `w:val="clear"`.
        in_force_positions_twips: Vec<i32>,
    },
    /// Replaces paragraph borders (`w:pPr/w:pBdr`) on `paragraph_id`.
    SetParagraphBorders {
        /// Target paragraph [`NodeId`].
        paragraph_id: NodeId,
        /// Replacement border edges (empty removes `w:pBdr`).
        edges: Vec<BorderEdgeWrite>,
    },
    /// Applies, updates, or removes a Word OOXML drop cap (`w:pPr/w:framePr`) on `paragraph_id`.
    SetDropCap {
        /// Target body paragraph or drop-cap frame paragraph [`NodeId`].
        paragraph_id: NodeId,
        /// Drop cap configuration (`DropCapMode::None` merges the frame back atomically).
        spec: DropCapSpec,
    },
    /// Sets list level (`0..=8`) on an already numbered paragraph (`w:numPr/w:ilvl`).
    SetListLevel {
        /// Target paragraph [`NodeId`].
        paragraph_id: NodeId,
        /// Target nesting level (`0..=8`).
        level: u8,
    },
    /// Attaches `paragraph_id` to list `num_id` (creating `word/numbering.xml` on demand) or clears list membership.
    SetListNumbering {
        /// Target paragraph [`NodeId`].
        paragraph_id: NodeId,
        /// Target `w:numId` (`None` removes `w:numPr`).
        num_id: Option<String>,
        /// Target list level (`0..=8`, defaults to `0`).
        level: Option<u8>,
        /// List definition style if `word/numbering.xml` needs a new definition minted.
        list_kind: Option<ListKind>,
    },
    /// Updates page size, orientation, or margins on targeted section properties.
    SetSectionProperties {
        /// Optional page width in twips (`1..=63_360`).
        page_width_twips: Option<i32>,
        /// Optional page height in twips (`1..=63_360`).
        page_height_twips: Option<i32>,
        /// Optional page orientation.
        orientation: Option<PageOrientation>,
        /// Optional top margin in twips (`0..=31_680`).
        margin_top_twips: Option<i32>,
        /// Optional right margin in twips (`0..=31_680`).
        margin_right_twips: Option<i32>,
        /// Optional bottom margin in twips (`0..=31_680`).
        margin_bottom_twips: Option<i32>,
        /// Optional left margin in twips (`0..=31_680`).
        margin_left_twips: Option<i32>,
        /// Optional anchor paragraph limiting update to its governing section.
        anchor_paragraph_id: Option<NodeId>,
    },
    /// Updates extended section layout properties (gutter, RTL gutter, vertical align,
    /// multi-column layout, and page borders) on targeted section properties.
    SetSectionExtendedProperties {
        /// Optional binding gutter width in twips (`0..=31_680`).
        gutter_twips: Option<i32>,
        /// Optional right-to-left gutter toggle (`w:rtlGutter`).
        rtl_gutter: Option<bool>,
        /// Optional vertical alignment (`w:vAlign`).
        vertical_align: Option<SectionVerticalAlign>,
        /// Optional replacement multi-column layout (`w:cols`).
        columns: Option<SectionColumnsSpec>,
        /// Optional replacement page borders (`w:pgBorders`).
        page_borders: Option<Box<PageBordersSpec>>,
        /// Optional anchor paragraph limiting update to its governing section.
        anchor_paragraph_id: Option<NodeId>,
    },
    /// Atomically updates combined page size, orientation, margins, and extended section properties.
    SetSectionPageSetup(Box<SectionPageSetupSpec>),
    /// Sets or removes section line numbering (`w:sectPr/w:lnNumType`).
    SetSectionLineNumbering {
        /// Optional anchor paragraph limiting update to its governing section.
        anchor_paragraph_id: Option<NodeId>,
        /// Replacement line numbering specification (`None` removes `<w:lnNumType>`).
        spec: Option<LineNumberingSpec>,
    },
    /// Mints a section break mark (`w:pPr/w:sectPr`) at `paragraph_id`.
    SetSectionMark {
        /// Target paragraph [`NodeId`] to carry the section mark.
        paragraph_id: NodeId,
        /// Optional break type applied to the following section.
        break_type: Option<SectionBreakType>,
    },
    /// Sets or clears first-section starting page number (`w:sectPr/w:pgNumType/@w:start`).
    SetSectionPageNumberStart {
        /// Starting page number (`1..=10_000`), or `None` to remove `w:start`.
        start: Option<u32>,
    },
    /// Inserts a `rows x cols` table before or after `anchor_block_id`.
    InsertTable {
        /// Reference block (`w:p` or `w:tbl`) determining insertion container and position.
        anchor_block_id: NodeId,
        /// Insert after `anchor_block_id` when `true`, before when `false`.
        insert_after: bool,
        /// Row count (`>= 1`).
        rows: usize,
        /// Column count (`1..=63`).
        cols: usize,
        /// Optional explicit column widths in twips (defaults to equal split of section width).
        column_widths_twips: Option<Vec<i32>>,
        /// Optional table style ID (`w:tblStyle`).
        style_id: Option<String>,
    },
    /// Inserts a row into `table_id` at zero-based `row_index` (`0..=row_count`).
    InsertTableRow {
        /// Target table [`NodeId`].
        table_id: NodeId,
        /// Zero-based insertion row index (`0..=row_count`).
        row_index: usize,
    },
    /// Deletes a table row (`row_id`), repairing vertical merges and refusing the final row (`BlockRequired`).
    DeleteTableRow {
        /// Target table row [`NodeId`].
        row_id: NodeId,
    },
    /// Inserts a grid column into `table_id` at zero-based `col_index` (`0..=col_count`).
    InsertTableColumn {
        /// Target table [`NodeId`].
        table_id: NodeId,
        /// Zero-based insertion column index (`0..=col_count`).
        col_index: usize,
        /// Optional new column width in twips.
        width_twips: Option<i32>,
    },
    /// Deletes grid column `col_index` from `table_id`, refusing the final column (`BlockRequired`).
    DeleteTableColumn {
        /// Target table [`NodeId`].
        table_id: NodeId,
        /// Zero-based column index (`0..col_count`).
        col_index: usize,
    },
    /// Merges a rectangular selection of cells inside `table_id`.
    MergeTableCells {
        /// Target table [`NodeId`].
        table_id: NodeId,
        /// Selected cell [`NodeId`]s forming a contiguous grid rectangle (`CellsNotRectangle` otherwise).
        cell_ids: Vec<NodeId>,
    },
    /// Splits `cell_id` into `rows x cols` sub-cells, refining grid columns/rows cleanly.
    SplitTableCell {
        /// Target table cell [`NodeId`].
        cell_id: NodeId,
        /// Target sub-row count (`>= 1`).
        rows: usize,
        /// Target sub-column count (`>= 1`).
        cols: usize,
    },
    /// Updates `w:tblGrid/w:gridCol` and cell `w:tcW` widths across `table_id`.
    SetTableColumnWidths {
        /// Target table [`NodeId`].
        table_id: NodeId,
        /// Exact replacement column widths in twips (`len == col_count`).
        widths_twips: Vec<i32>,
    },
    /// Sets or clears `<w:trHeight>` on table row `row_id`.
    SetTableRowHeight {
        /// Target table row [`NodeId`].
        row_id: NodeId,
        /// Optional row height in twips (`None` removes `<w:trHeight>`).
        height_twips: Option<i32>,
        /// Optional height rule (`atLeast`, `exact`, `auto`).
        rule: Option<TableRowHeightRule>,
    },
    /// Updates `<w:tblPr>` (style, alignment, width, borders) and leading `w:tblHeader` rows on `table_id`.
    SetTableProperties {
        /// Target table [`NodeId`].
        table_id: NodeId,
        /// Optional update to `w:tblStyle` (`Some(None)` clears, `Some(Some(s))` sets, `None` keeps).
        style_id: Option<Option<String>>,
        /// Optional update to `w:jc` (`Some(None)` clears, `Some(Some(a))` sets, `None` keeps).
        alignment: Option<Option<TableAlignment>>,
        /// Optional update to `w:tblW` in twips (`Some(None)` resets to `auto`, `Some(Some(w))` sets `dxa`).
        width_twips: Option<Option<i32>>,
        /// Optional replacement `w:tblBorders` edges (`Some(vec![])` clears borders).
        borders: Option<Vec<TableBorderWrite>>,
        /// Optional number of leading rows marked `<w:tblHeader/>`.
        header_row_count: Option<usize>,
    },
    /// Replaces `<w:tcBorders>` on one or more table cells.
    SetTableCellBorders {
        /// Target table cell [`NodeId`]s.
        cell_ids: Vec<NodeId>,
        /// Replacement border edges (empty removes `<w:tcBorders>`).
        borders: Vec<TableBorderWrite>,
    },
    /// Sets or clears `<w:shd>` background fill on one or more table cells.
    SetTableCellFill {
        /// Target table cell [`NodeId`]s.
        cell_ids: Vec<NodeId>,
        /// Optional 6-hex RGB color (or `"auto"`); `None` removes `<w:shd>`.
        fill_hex: Option<String>,
    },
    /// Sets or clears `<w:vAlign>` on one or more table cells.
    SetTableCellVerticalAlignment {
        /// Target table cell [`NodeId`]s.
        cell_ids: Vec<NodeId>,
        /// Vertical alignment (`None` removes `<w:vAlign>`).
        alignment: Option<TableCellVerticalAlignment>,
    },
    /// Updates advanced `<w:tblPr>` look flags, auto-fit layout, width unit, indent, margins, spacing,
    /// floating position (`w:tblpPr`), and alt-text caption/description on `table_id`.
    SetTableLookAndOptions {
        /// Target table [`NodeId`].
        table_id: NodeId,
        /// Optional replacement `<w:tblLook>` bitmask and boolean attributes.
        look: Option<TableLookSpec>,
        /// Optional `<w:tblLayout>` mode (`Some(true)` -> `autofit`, `Some(false)` -> `fixed`).
        auto_fit: Option<bool>,
        /// Optional preferred width (`val`, `unit`) written to `<w:tblW>`.
        width: Option<(i32, TableWidthUnit)>,
        /// Optional left table indent in twips (`<w:tblInd w:type="dxa"/>`).
        indent_twips: Option<i32>,
        /// Optional default table cell margins (`<w:tblCellMar>`).
        default_cell_margins: Option<TableCellMarginsSpec>,
        /// Optional default cell spacing in twips (`Some(None)` removes `<w:tblCellSpacing>`).
        cell_spacing_twips: Option<Option<u32>>,
        /// Optional floating table position (`Some(None)` clears `<w:tblpPr>` and `<w:tblOverlap>`).
        floating_position: Option<Option<TableFloatingPositionSpec>>,
        /// Optional `<w:tblCaption>` alt-text title (`Some(None)` removes element).
        caption: Option<Option<String>>,
        /// Optional `<w:tblDescription>` alt-text description (`Some(None)` removes element).
        description: Option<Option<String>>,
    },
    /// Sets or clears `<w:bidiVisual/>` (visual RTL column ordering) on `table_id`.
    SetTableBidiVisual {
        /// Target table [`NodeId`].
        table_id: NodeId,
        /// When `true`, inserts `<w:bidiVisual/>`; when `false`, removes it.
        bidi_visual: bool,
    },
    /// Updates row height, page-break/header flags, row alignment, and cell alignments across `row_ids`.
    SetTableRowProperties {
        /// Target `<w:tr>` [`NodeId`]s.
        row_ids: Vec<NodeId>,
        /// Optional row height (`Some(None)` clears `<w:trHeight>`).
        height_twips: Option<Option<i32>>,
        /// Optional row height rule (`atLeast`, `exact`, `auto`).
        height_rule: Option<TableRowHeightRule>,
        /// Optional `<w:cantSplit/>` flag (`true` prevents row splitting across pages).
        cant_split: Option<bool>,
        /// Optional `<w:tblHeader/>` flag (`true` repeats header row on each page).
        is_header: Option<bool>,
        /// Optional row alignment (`<w:trPr><w:jc>`; `Some(None)` removes).
        row_alignment: Option<Option<TableAlignment>>,
        /// Optional horizontal alignment applied to paragraphs inside each cell of those rows.
        cell_h_align: Option<TableCellHorizontalAlignment>,
        /// Optional vertical alignment applied to each cell of those rows.
        cell_v_align: Option<Option<TableCellVerticalAlignment>>,
    },
    /// Updates column width (`w:tblGrid` + matching `w:tcW`) and cell alignments across `col_index`.
    SetTableColumnProperties {
        /// Target `<w:tbl>` [`NodeId`].
        table_id: NodeId,
        /// Zero-based logical grid column index.
        col_index: usize,
        /// Optional preferred column width (`val`, `unit`).
        width: Option<(i32, TableWidthUnit)>,
        /// Optional horizontal alignment applied to paragraphs inside cells covering `col_index`.
        cell_h_align: Option<TableCellHorizontalAlignment>,
        /// Optional vertical alignment applied to cells covering `col_index`.
        cell_v_align: Option<Option<TableCellVerticalAlignment>>,
    },
    /// Updates cell preferred width, cell margins, text wrap (`w:noWrap`), and H/V alignment on `cell_ids`.
    SetTableCellProperties {
        /// Target `<w:tc>` [`NodeId`]s.
        cell_ids: Vec<NodeId>,
        /// Optional cell preferred width (`val`, `unit`) written to `<w:tcW>`.
        width: Option<(i32, TableWidthUnit)>,
        /// Optional cell margins (`Some(None)` clears `<w:tcMar>` to inherit table defaults).
        margins: Option<Option<TableCellMarginsSpec>>,
        /// Optional text wrapping (`Some(false)` sets `<w:noWrap/>`; `Some(true)` removes `<w:noWrap/>`).
        wrap_text: Option<bool>,
        /// Optional vertical alignment (`Some(None)` clears `<w:vAlign>`).
        v_align: Option<Option<TableCellVerticalAlignment>>,
        /// Optional horizontal alignment applied to paragraphs inside each target cell.
        h_align: Option<TableCellHorizontalAlignment>,
    },
    /// Sorts data rows of `table_id` according to `spec`, pinning leading header rows.
    SortTableRows {
        /// Target `<w:tbl>` [`NodeId`].
        table_id: NodeId,
        /// Multi-key sort specification (`1..=3` keys).
        spec: TableSortSpec,
    },
    /// Converts contiguous sibling `paragraph_ids` into a `<w:tbl>` atomically.
    ConvertTextToTable {
        /// Contiguous sibling paragraph [`NodeId`]s in document order.
        paragraph_ids: Vec<NodeId>,
        /// Delimiter separating columns (or `Paragraph` grouping).
        separator: TextTableSeparator,
        /// Optional explicit column count (`1..=63`).
        column_count: Option<usize>,
    },
    /// Converts `table_id` into `<w:p>` paragraphs separated by `separator` atomically.
    ConvertTableToText {
        /// Target `<w:tbl>` [`NodeId`].
        table_id: NodeId,
        /// Delimiter joining cells within a row (or `Paragraph` for one paragraph per cell).
        separator: TextTableSeparator,
    },
    /// Wraps UTF-16 range `[start, end)` in `paragraph_id` in a non-nested `<w:hyperlink>`.
    InsertHyperlink {
        /// Target paragraph [`NodeId`].
        paragraph_id: NodeId,
        /// Inclusive UTF-16 start offset.
        start: usize,
        /// Exclusive UTF-16 end offset (`start < end`).
        end: usize,
        /// Optional external hyperlink URL (allowlist-sanitized).
        url: Option<String>,
        /// Optional internal bookmark anchor name (`w:anchor`).
        anchor: Option<String>,
        /// Optional hover tooltip (`w:tooltip`).
        tooltip: Option<String>,
    },
    /// Updates target URL, anchor, and/or tooltip on `hyperlink_id` while preserving `tgtFrame`/`docLocation`/`history`.
    SetHyperlinkTarget {
        /// Target `<w:hyperlink>` [`NodeId`].
        hyperlink_id: NodeId,
        /// Optional external hyperlink URL (allowlist-sanitized).
        url: Option<String>,
        /// Optional internal bookmark anchor name (`w:anchor`).
        anchor: Option<String>,
        /// Optional tooltip update (`None` keeps existing, `Some(None)` clears, `Some(Some(t))` sets).
        tooltip: Option<Option<String>>,
    },
    /// Unwraps `<w:hyperlink>` into its parent while preserving child runs and cleaning orphaned `.rels`.
    RemoveHyperlink {
        /// Target `<w:hyperlink>` [`NodeId`].
        hyperlink_id: NodeId,
    },
    /// Inserts a paired `<w:bookmarkStart>`/`<w:bookmarkEnd>` around UTF-16 `[start, end]` in `paragraph_id`.
    InsertBookmark {
        /// Target paragraph [`NodeId`].
        paragraph_id: NodeId,
        /// Inclusive UTF-16 start offset.
        start: usize,
        /// Exclusive UTF-16 end offset (`start <= end`).
        end: usize,
        /// Unique bookmark name (`w:name`).
        name: String,
    },
    /// Deletes the bookmark matching `name` (`w:bookmarkStart` and corresponding `w:bookmarkEnd`).
    DeleteBookmark {
        /// Bookmark name (`w:bookmarkStart/@w:name`).
        name: String,
    },
    /// Inserts a page-numbering complex field (`PAGE`, `NUMPAGES`, `SECTIONPAGES`) at UTF-16 `offset`.
    InsertPageField {
        /// Target paragraph [`NodeId`].
        paragraph_id: NodeId,
        /// UTF-16 insertion offset inside `paragraph_id`.
        offset: usize,
        /// Page field kind.
        kind: PageFieldKind,
        /// Optional placeholder result text (defaults to `"1"`).
        placeholder: Option<String>,
    },
    /// Inserts a validated complex field (`begin` / `instrText` / `separate` / result / `end`).
    InsertComplexField {
        /// Target paragraph [`NodeId`].
        paragraph_id: NodeId,
        /// UTF-16 insertion offset inside `paragraph_id`.
        offset: usize,
        /// Safe OOXML field instruction string (checked with `is_allowed_field_instruction`).
        instruction: String,
        /// Optional initial displayed result text.
        result: Option<String>,
    },
    /// Updates the displayed result span of complex field `field_start_id` (or `w:fldSimple`).
    SetFieldResult {
        /// `NodeId` of opening `<w:fldChar w:fldCharType="begin"/>` (or its run / `<w:fldSimple>`).
        field_start_id: NodeId,
        /// New displayed result text.
        result: String,
    },
    /// Refreshes safe field results across `target_part` using internal evaluators and `overrides`.
    RefreshFieldResults {
        /// Instruction-keyed overrides (for example `"PAGE" => "4"`, `"NUMPAGES" => "10"`).
        overrides: BTreeMap<String, String>,
    },
    /// Sets or updates a bounded formula field (`=SUM(ABOVE)`, etc.) in table cell `cell_id`.
    SetTableCellFormula {
        /// Target `<w:tc>` [`NodeId`].
        cell_id: NodeId,
        /// Formula instruction beginning with `=` (for example `"=SUM(ABOVE)"`).
        formula: String,
        /// Optional Word numeric picture (for example `"#,##0.00"` or `"$#,##0.00"`).
        number_format: Option<String>,
    },
    /// Re-evaluates all table cell formula fields inside `<w:tbl>` (`table_id`) atomically.
    RefreshTableFormulas {
        /// Target `<w:tbl>` [`NodeId`].
        table_id: NodeId,
    },
    /// Inserts a Table of Contents (`w:sdt` with `docPartGallery="Table of Contents"`).
    InsertToc {
        /// Block [`NodeId`] (`w:p`, `w:tbl`, or block `w:sdt`) used as insertion anchor.
        anchor_block_id: NodeId,
        /// Insert after `anchor_block_id` when `true`, before when `false`.
        insert_after: bool,
        /// Maximum heading outline level included in the TOC instruction (`1..=9`).
        heading_max_level: u8,
        /// TOC rows placed inside `<w:sdtContent>`.
        entries: Vec<TocEntry>,
    },
    /// Inserts a `Caption`-styled paragraph above or below `anchor_paragraph_id`.
    InsertCaption {
        /// Block [`NodeId`] (`w:p`, `w:tbl`, or block `w:sdt`) used as insertion anchor.
        anchor_paragraph_id: NodeId,
        /// Caption sequence label (e.g. `"Figure"`, `"Table"`, `"Equation"`).
        label: String,
        /// Caption description text appended after the sequence number and separator.
        text: String,
        /// Separator string placed between the sequence number and caption text.
        separator: String,
        /// Placement relative to `anchor_paragraph_id` (`Above` or `Below`).
        position: CaptionPosition,
        /// Optional heading outline level (`1..=9`) for a leading `STYLEREF <level> \s` chapter prefix.
        include_chapter_level: Option<u8>,
        /// Optional bookmark name (`w:bookmarkStart/@w:name`) for cross-referencing.
        bookmark_name: Option<String>,
    },
    /// Inserts a Table of Figures (`w:sdt` containing `TOC \h \z \c "<label>"` or `\a "<label>"`).
    InsertTableOfFigures {
        /// Optional block [`NodeId`] after which the Table of Figures SDT is inserted (`None` = body end before `w:sectPr`).
        insert_after_paragraph_id: Option<NodeId>,
        /// Caption label targeted by `\c` or `\a` switch.
        label: String,
        /// Include label and sequence number (`\c`) when `true`, or omit them (`\a`) when `false`.
        include_label_and_number: bool,
        /// Initial entries formatted with `TableOfFigures` paragraph style.
        entries: Vec<TocEntry>,
    },
    /// Replaces the displayed entries inside an existing TOC content control (`toc_id`).
    ReplaceTocResult {
        /// Target TOC `<w:sdt>` [`NodeId`].
        toc_id: NodeId,
        /// Replacement TOC rows.
        entries: Vec<TocEntry>,
    },
    /// Removes an existing TOC content control (`toc_id`).
    RemoveToc {
        /// Target TOC `<w:sdt>` [`NodeId`].
        toc_id: NodeId,
    },
    /// Rewrites displayed page numbers on matching TOC rows keyed by bookmark anchor or title.
    RewriteTocPageNumbers {
        /// Target TOC `<w:sdt>` [`NodeId`].
        toc_id: NodeId,
        /// Map from bookmark anchor (preferred) or entry title to new page number text.
        page_numbers: BTreeMap<String, String>,
    },
    /// Inserts a hidden `TC` (Table of Contents Entry) field at UTF-16 `offset`.
    InsertTcEntry {
        /// Target paragraph [`NodeId`].
        paragraph_id: NodeId,
        /// UTF-16 insertion offset inside `paragraph_id`.
        offset: usize,
        /// Entry display text.
        text: String,
        /// TOC outline level (`1..=9`).
        level: u8,
        /// Optional `TC` table identifier (`\f`).
        identifier: Option<String>,
    },
    /// Inserts a hidden `XE` (Index Entry) field at UTF-16 `offset`.
    InsertXeEntry {
        /// Target paragraph [`NodeId`].
        paragraph_id: NodeId,
        /// UTF-16 insertion offset inside `paragraph_id`.
        offset: usize,
        /// Structured index entry payload and switches (`\t`, `\r`, `\b`, `\i`).
        spec: IndexEntrySpec,
    },
    /// Inserts an Alphabetical Index (`w:sdt` containing `INDEX` field + `IndexHeading`/`Index1..3` paragraphs).
    InsertIndex {
        /// Optional block [`NodeId`] after which the index SDT is inserted (`None` = body end before `w:sectPr`).
        insert_after_paragraph_id: Option<NodeId>,
        /// Number of columns emitted in `\c "<cols>"` (`1..=4`).
        columns: u8,
        /// Emit `\h "A"` letter heading template when `true`.
        heading_letter: bool,
        /// Emit `\r` run-in subentries switch when `true`.
        run_in: bool,
        /// Optional entry type filter emitted in `\f "<entry_type>"`.
        entry_type: Option<String>,
        /// Optional non-default separator emitted in `\e "<separator>"`.
        separator: Option<String>,
        /// Compiled index paragraphs placed inside `<w:sdtContent>`.
        paragraphs: Vec<CompiledIndexParagraph>,
    },
    /// Replaces the displayed paragraphs inside an existing Alphabetical Index SDT (`index_id`).
    ReplaceIndexResult {
        /// Target Index `<w:sdt>` [`NodeId`].
        index_id: NodeId,
        /// Replacement compiled index paragraphs.
        paragraphs: Vec<CompiledIndexParagraph>,
    },
    /// Removes an existing Alphabetical Index SDT (`index_id`).
    RemoveIndex {
        /// Target Index `<w:sdt>` [`NodeId`].
        index_id: NodeId,
    },
    /// Inserts a Word-standard `CITATION <tag> \l 1033 ...` field at UTF-16 `offset`.
    InsertCitation {
        /// Target paragraph [`NodeId`].
        paragraph_id: NodeId,
        /// UTF-16 insertion offset inside `paragraph_id`.
        offset: usize,
        /// Source tag key present in `BibliographyStore`.
        tag: String,
        /// Optional cited page numbers (`\p`).
        pages: Option<String>,
        /// Suppress author (`\n`) when `true`.
        suppress_author: bool,
        /// Suppress year (`\y`) when `true`.
        suppress_year: bool,
        /// Suppress title (`\t`) when `true`.
        suppress_title: bool,
    },
    /// Inserts a Word-standard `BIBLIOGRAPHY` field wrapped in `<w:sdt>` with `Bibliography` paragraph style.
    InsertBibliography {
        /// Optional block [`NodeId`] after which the bibliography SDT is inserted (`None` = body end before `w:sectPr`).
        insert_after_paragraph_id: Option<NodeId>,
        /// Optional section heading title emitted before the `BIBLIOGRAPHY` field.
        title: String,
        /// Formatted bibliography entry paragraphs styled with `Bibliography`.
        entries: Vec<String>,
    },
    /// Replaces the displayed entries inside an existing Bibliography content control (`bibliography_id`).
    ReplaceBibliographyResult {
        /// Target Bibliography `<w:sdt>` [`NodeId`].
        bibliography_id: NodeId,
        /// Replacement formatted bibliography entry strings.
        entries: Vec<String>,
    },
    /// Inserts an OMML equation (`<m:oMath>` or `<m:oMathPara>`) at UTF-16 `offset`.
    InsertEquation {
        /// Target paragraph [`NodeId`].
        paragraph_id: NodeId,
        /// UTF-16 insertion offset inside `paragraph_id`.
        offset: usize,
        /// Equation payload (`OmmlXml`, `LinearText`, or `Latex`).
        equation: EquationInput,
    },
    /// Replaces an existing `<m:oMath>` or `<m:oMathPara>` equation in-place atomically.
    UpdateEquation {
        /// Target `<m:oMath>` or `<m:oMathPara>` [`NodeId`].
        equation_id: NodeId,
        /// Replacement equation payload (`OmmlXml`, `LinearText`, or `Latex`).
        equation: EquationInput,
    },
    /// Removes an OMML `<m:oMath>` or `<m:oMathPara>` node (`equation_id`).
    RemoveEquation {
        /// Target `<m:oMath>` or `<m:oMathPara>` [`NodeId`].
        equation_id: NodeId,
    },
    /// Toggles a legacy Word form checkbox inside `<w:fldChar>/<w:ffData>/<w:checkBox>`.
    SetLegacyCheckbox {
        /// `NodeId` of `<w:fldChar w:fldCharType="begin"/>` (or its `w:ffData`/`w:checkBox`).
        fld_char_id: NodeId,
        /// Target checked state (`<w:checked w:val="0"|"1"/>`).
        checked: bool,
    },
    /// Selects `selected_index` on a legacy dropdown inside `<w:fldChar>/<w:ffData>/<w:ddList>`.
    SetLegacyDropdown {
        /// `NodeId` of `<w:fldChar w:fldCharType="begin"/>` (or its `w:ffData`/`w:ddList`).
        fld_char_id: NodeId,
        /// Zero-based index into `<w:listEntry>` items.
        selected_index: usize,
    },
    /// Updates `<w:default>` and visible result on a legacy text form field (`<w:textInput>`).
    SetTextFormFieldDefault {
        /// `NodeId` of `<w:fldChar w:fldCharType="begin"/>` (or its `w:ffData`/`w:textInput`).
        fld_char_id: NodeId,
        /// New default value text (checked against `<w:maxLength>` when present).
        default_text: String,
    },
    /// Inserts a legacy Word form field (`FORMTEXT`, `FORMCHECKBOX`, `FORMDROPDOWN`) at `offset` in `paragraph_id`.
    InsertLegacyFormField {
        /// Target paragraph [`NodeId`].
        paragraph_id: NodeId,
        /// UTF-16 insertion offset inside `paragraph_id`.
        offset: usize,
        /// Validated legacy form field specification (`entryMacro`/`exitMacro` strictly inert/omitted).
        spec: LegacyFormFieldSpec,
    },
    /// Inserts a new `<w15:repeatingSectionItem/>` SDT into `<w15:repeatingSection>` (syncing `customXml` if bound).
    InsertRepeatingSectionItem {
        /// Target `<w:sdt>` with `<w15:repeatingSection>` [`NodeId`].
        repeating_section_id: NodeId,
        /// Optional zero-based insertion index (`None` appends at end).
        index: Option<usize>,
    },
    /// Duplicates an existing `<w15:repeatingSectionItem/>` SDT before or after itself (syncing `customXml` if bound).
    DuplicateRepeatingSectionItem {
        /// Target `<w:sdt>` with `<w15:repeatingSectionItem/>` [`NodeId`].
        item_sdt_id: NodeId,
        /// Insert after `item_sdt_id` when `true`, before when `false`.
        insert_after: bool,
    },
    /// Removes an existing `<w15:repeatingSectionItem/>` SDT (syncing `customXml` if bound).
    RemoveRepeatingSectionItem {
        /// Target `<w:sdt>` with `<w15:repeatingSectionItem/>` [`NodeId`].
        item_sdt_id: NodeId,
    },
    /// Reorders an existing `<w15:repeatingSectionItem/>` SDT to `target_index` (syncing `customXml` if bound).
    ReorderRepeatingSectionItem {
        /// Target `<w:sdt>` with `<w15:repeatingSectionItem/>` [`NodeId`].
        item_sdt_id: NodeId,
        /// Zero-based destination index among sibling `<w15:repeatingSectionItem/>` entries.
        target_index: usize,
    },
    /// Inserts, updates, or removes a `<w:docVar>` document variable in `word/settings.xml`.
    SetDocVariable {
        /// Variable name (`w:docVar/@w:name`).
        name: String,
        /// Variable value (`Some(val)` sets/updates; `None` deletes).
        value: Option<String>,
    },
    /// Inserts an inline or block content control (`w:sdt`).
    InsertContentControl {
        /// Target paragraph (inline mode when `range.is_some()`) or block anchor (`range.is_none()`).
        anchor_id: NodeId,
        /// `Some((start, end))` for inline wrapping/point insertion in a paragraph; `None` for block placement.
        range: Option<(usize, usize)>,
        /// Control type (`PlainText`, `RichText`, `Checkbox`, `Dropdown`, `Date`, `Picture`).
        kind: ContentControlKind,
        /// Optional friendly display title (`<w:alias w:val="..."/>`).
        alias: Option<String>,
        /// Optional programmatic tag (`<w:tag w:val="..."/>`).
        tag: Option<String>,
        /// Optional initial lock policy (`<w:lock w:val="..."/>`).
        lock: Option<ContentControlLock>,
        /// For block mode (`range.is_none()`), insert after `anchor_id` when `true` or before when `false`.
        insert_after: bool,
        /// Optional placeholder prompt (`<w:placeholder>` + `<w:showingPlcHdr/>`).
        placeholder: Option<String>,
        /// Optional explicit keyboard tab navigation order (`<w:tabIndex w:val="..."/>`).
        tab_index: Option<u32>,
        /// Marks the form control as required under `<rocx:formValidation>`.
        required: bool,
        /// Optional client-side validation rule stored under `<rocx:formValidation>`.
        validation: Option<FormValidationRule>,
    },
    /// Updates the displayed value and control-specific metadata of `sdt_id`.
    SetContentControlValue {
        /// Target `<w:sdt>` [`NodeId`].
        sdt_id: NodeId,
        /// New typed control value.
        value: ContentControlValue,
    },
    /// Updates `alias`, `tag`, `lock`, `placeholder`, `tab_index`, `required`, `validation`, and/or `kind` on `<w:sdtPr>` in schema order.
    SetContentControlProperties {
        /// Target `<w:sdt>` [`NodeId`].
        sdt_id: NodeId,
        /// `None` preserves existing `w:alias`; `Some(None)` clears; `Some(Some(v))` sets `w:alias`.
        alias: Option<Option<String>>,
        /// `None` preserves existing `w:tag`; `Some(None)` clears; `Some(Some(v))` sets `w:tag`.
        tag: Option<Option<String>>,
        /// `Some(lock)` replaces `<w:lock>` (`Unlocked` clears it); `None` preserves existing lock.
        lock: Option<ContentControlLock>,
        /// `None` preserves existing placeholder; `Some(None)` clears; `Some(Some(v))` sets `<w:placeholder>`.
        placeholder: Option<Option<String>>,
        /// `None` preserves existing `<w:tabIndex>`; `Some(None)` clears; `Some(Some(v))` sets `<w:tabIndex>`.
        tab_index: Option<Option<u32>>,
        /// `Some(req)` updates the `required` flag in `<rocx:formValidation>`; `None` preserves existing.
        required: Option<bool>,
        /// `None` preserves existing validation rule; `Some(None)` clears; `Some(Some(r))` sets rule.
        validation: Option<Option<FormValidationRule>>,
        /// `Some(kind)` replaces the SDT kind element (`<w:text/>`, `<w14:checkbox>`, `<w:dropDownList>`, etc.).
        kind: Option<ContentControlKind>,
    },
    /// Deletes or unwraps content control `sdt_id`.
    RemoveContentControl {
        /// Target `<w:sdt>` [`NodeId`].
        sdt_id: NodeId,
        /// When `true`, preserves `<w:sdtContent>` children inside the parent; when `false`, deletes the control subtree.
        keep_content: bool,
    },
    /// Inserts an inline or anchored picture drawing (`<w:drawing>`) and registers media/rels parts.
    InsertDrawing {
        /// Target paragraph [`NodeId`].
        paragraph_id: NodeId,
        /// UTF-16 insertion offset inside `paragraph_id`.
        offset: usize,
        /// Width in EMUs (`1..=27_273_042_316_900`).
        width_emu: i64,
        /// Height in EMUs (`1..=27_273_042_316_900`).
        height_emu: i64,
        /// Allowlisted MIME type (for example `"image/png"`, `"image/jpeg"`, `"image/svg+xml"`).
        content_type: String,
        /// Raw image bytes stored in `word/media/*`.
        bytes: Vec<u8>,
        /// Drawing non-visual name (`docPr/@name` and `pic:cNvPr/@name`).
        name: String,
        /// Optional alternative description (`docPr/@descr`).
        alt_text: Option<String>,
        /// `None` creates `<wp:inline>`; `Some(spec)` creates `<wp:anchor>`.
        anchor: Option<DrawingAnchorSpec>,
    },
    /// Swaps the underlying image media resource of `drawing_id` and garbage-collects unreferenced old media/rels.
    ReplaceDrawingResource {
        /// Target `<w:drawing>` [`NodeId`].
        drawing_id: NodeId,
        /// New allowlisted image MIME type.
        content_type: String,
        /// Replacement image bytes.
        bytes: Vec<u8>,
    },
    /// Removes `<w:drawing>` (`drawing_id`) and garbage-collects orphaned image media, `.rels`, and hyperlink rels.
    DeleteDrawing {
        /// Target `<w:drawing>` [`NodeId`].
        drawing_id: NodeId,
    },
    /// Updates both `<wp:extent>` and `<a:xfrm>/<a:ext>` dimensions on `drawing_id`.
    ResizeDrawing {
        /// Target `<w:drawing>` [`NodeId`].
        drawing_id: NodeId,
        /// Width in EMUs (`1..=27_273_042_316_900`).
        width_emu: i64,
        /// Height in EMUs (`1..=27_273_042_316_900`).
        height_emu: i64,
    },
    /// Sets or clears `<a:srcRect>` picture crop edges (1/1000ths of a percent).
    CropDrawing {
        /// Target `<w:drawing>` [`NodeId`].
        drawing_id: NodeId,
        /// Crop edge percentages (`0..=100_000`, `left + right < 100_000`, `top + bottom < 100_000`).
        crop: DrawingCrop,
    },
    /// Updates `<wp:positionH>` and `<wp:positionV>` on `drawing_id` (promoting inline drawings to anchored).
    PositionDrawing {
        /// Target `<w:drawing>` [`NodeId`].
        drawing_id: NodeId,
        /// Target horizontal/vertical relative frames and alignments or EMU offsets.
        position: DrawingPositionSpec,
    },
    /// Switches drawing layout mode and wrapping (`Inline`, `None`, `Square`, `Tight`, `Through`, `TopAndBottom`).
    SetDrawingWrap {
        /// Target `<w:drawing>` [`NodeId`].
        drawing_id: NodeId,
        /// Desired layout/wrap configuration.
        wrap: DrawingWrap,
    },
    /// Updates drawing metadata (`name`, `descr`, `title`, `<a:hlinkClick>`, and `<adec:decorative>`).
    SetDrawingMetadata {
        /// Target `<w:drawing>` [`NodeId`].
        drawing_id: NodeId,
        /// Optional replacement name.
        name: Option<String>,
        /// `None` keeps existing `descr`; `Some(None)` clears; `Some(Some(v))` sets `descr`.
        alt_text: Option<Option<String>>,
        /// `None` keeps existing `title`; `Some(None)` clears; `Some(Some(v))` sets `title`.
        title: Option<Option<String>>,
        /// `None` keeps existing `<a:hlinkClick>`; `Some(None)` removes it; `Some(Some(url))` sanitizes & binds rel.
        hyperlink: Option<Option<String>>,
        /// `None` keeps existing `<adec:decorative>`; `Some(true)` writes `val="1"`; `Some(false)` removes it.
        decorative: Option<bool>,
    },
    /// Sets rotation (`rot` in 60,000ths of a degree) and/or flips (`flipH`, `flipV`) on `<a:xfrm>`.
    TransformDrawing {
        /// Target `<w:drawing>` [`NodeId`].
        drawing_id: NodeId,
        /// Optional rotation in 1/60,000ths of a degree (`ST_Angle`).
        rotation_60k: Option<i32>,
        /// Optional horizontal flip (`flipH`).
        flip_h: Option<bool>,
        /// Optional vertical flip (`flipV`).
        flip_v: Option<bool>,
    },
    /// Sets or removes `<a:alphaModFix amt="..."/>` on `<a:blip>` (`0..=100_000`; `100_000` omits).
    SetDrawingOpacity {
        /// Target `<w:drawing>` [`NodeId`].
        drawing_id: NodeId,
        /// Opacity percentage scaled by 1,000 (`0` = transparent, `100_000` = 100% opaque).
        opacity_pct_1000: i32,
    },
    /// Updates `behindDoc="1"|"0"` on an anchored drawing (`<wp:anchor>`).
    SetDrawingBehindDoc {
        /// Target `<w:drawing>` [`NodeId`].
        drawing_id: NodeId,
        /// Whether the drawing sits behind document text.
        behind_doc: bool,
    },
    /// Sets or clears DrawingML pixel/color effects inside `<a:blip>` on `drawing_id`.
    SetDrawingEffects {
        /// Target `<w:drawing>` [`NodeId`].
        drawing_id: NodeId,
        /// Non-destructive tone, color-mode, gamma, and RGB offset adjustments.
        effects: ImageEffectsSpec,
    },
    /// Atomically compresses and replaces raster media payloads across one or more drawings.
    CompressDrawingImages {
        /// Per-drawing replacement media bytes and optional crop-baking resets.
        targets: Vec<CompressedImageTarget>,
    },
    /// Inserts a DrawingML vector shape or text box (`<wps:wsp>`) inside `<w:drawing>`.
    InsertShape {
        /// Target paragraph [`NodeId`].
        paragraph_id: NodeId,
        /// UTF-16 insertion offset inside `paragraph_id`.
        offset: usize,
        /// Shape or text box geometry, styling, and content specification.
        spec: ShapeInsertSpec,
        /// `None` creates `<wp:inline>`; `Some(spec)` creates `<wp:anchor>`.
        anchor: Option<DrawingAnchorSpec>,
    },
    /// Updates preset geometry, fill, stroke, dash, vertical anchor, insets, or text on a `<wps:wsp>` drawing.
    UpdateShapeStyle {
        /// Target `<w:drawing>` [`NodeId`].
        drawing_id: NodeId,
        /// Partial shape style/content update payload.
        update: ShapeUpdateSpec,
    },
    /// Links `target_drawing_id` as the next sequential overflow box of `source_drawing_id`'s text box chain.
    LinkTextBoxes {
        /// Existing head or member `<w:drawing>` [`NodeId`] in the source chain.
        source_drawing_id: NodeId,
        /// Standalone target `<w:drawing>` [`NodeId`] to append as follower (`seq = K`).
        target_drawing_id: NodeId,
    },
    /// Unlinks `drawing_id` from any `wps:txbx`/`wps:linkedTxbx` chain, renumbering remaining followers cleanly.
    UnlinkTextBox {
        /// Target `<w:drawing>` [`NodeId`] to unlink.
        drawing_id: NodeId,
    },
    /// Inserts an OOXML DrawingML SmartArt diagram (`dgm:relIds` + `word/diagrams/{data,layout,colors,quickStyle}N.xml`).
    InsertSmartArt {
        /// Target paragraph [`NodeId`].
        paragraph_id: NodeId,
        /// UTF-16 insertion offset inside `paragraph_id`.
        offset: usize,
        /// SmartArt diagram layout, palette, dimensions, and hierarchical nodes.
        spec: SmartArtSpec,
        /// `None` creates `<wp:inline>`; `Some(spec)` creates `<wp:anchor>`.
        anchor: Option<DrawingAnchorSpec>,
    },
    /// Updates an existing SmartArt diagram's layout, palette, dimensions, and nodes in place.
    UpdateSmartArt {
        /// Target `<w:drawing>` [`NodeId`].
        drawing_id: NodeId,
        /// Updated SmartArt diagram specification.
        spec: SmartArtSpec,
    },
    /// Inserts an offline vector barcode / QR Code SVG drawing with `<a:ext uri="{ROCX_BARCODE_EXT_URI}">` metadata.
    InsertBarcode {
        /// Target paragraph [`NodeId`].
        paragraph_id: NodeId,
        /// UTF-16 insertion offset inside `paragraph_id`.
        offset: usize,
        /// Symbology, payload, colors, and EMU dimensions.
        spec: BarcodeSpec,
        /// `None` creates `<wp:inline>`; `Some(spec)` creates `<wp:anchor>`.
        anchor: Option<DrawingAnchorSpec>,
    },
    /// Updates an existing barcode / QR Code drawing's SVG media part and extension metadata in place.
    UpdateBarcode {
        /// Target `<w:drawing>` [`NodeId`].
        drawing_id: NodeId,
        /// Updated barcode specification.
        spec: BarcodeSpec,
    },
    /// Updates cached values, categories, X/bubble series arrays, and/or name on a chart series,
    /// detaching `<c:externalData>` cleanly so edited data is not overwritten by stale links.
    UpdateChartSeries {
        /// Target chart `<w:drawing>` [`NodeId`].
        drawing_id: NodeId,
        /// Series data/name update payload.
        update: ChartSeriesUpdate,
    },
    /// Updates or removes `<c:chart>/<c:title>` on a DrawingML chart drawing.
    SetChartTitle {
        /// Target chart `<w:drawing>` [`NodeId`].
        drawing_id: NodeId,
        /// `Some(title)` sets chart title text; `None` deletes the title (`autoTitleDeleted="1"`).
        title: Option<String>,
    },
    /// Converts the primary plot of a DrawingML chart cleanly to `kind`.
    SetChartType {
        /// Target chart `<w:drawing>` [`NodeId`].
        drawing_id: NodeId,
        /// Target chart plot kind.
        kind: ChartPlotKind,
    },
    /// Shows, hides, or repositions `<c:chart>/<c:legend>`.
    SetChartLegend {
        /// Target chart `<w:drawing>` [`NodeId`].
        drawing_id: NodeId,
        /// Whether the legend is displayed.
        visible: bool,
        /// Optional legend placement (`"b"`, `"t"`, `"l"`, `"r"`, `"tr"`).
        pos: Option<ChartLegendPos>,
    },
    /// Updates scaling bounds, orientation, log base, or title on a chart axis.
    SetChartAxisBounds {
        /// Target chart `<w:drawing>` [`NodeId`].
        drawing_id: NodeId,
        /// Axis scaling and title update payload.
        update: ChartAxisBoundsUpdate,
    },
    /// Inserts a security-hardened inert OLE binary attachment (`<w:object>`) at `offset` in `paragraph_id`.
    InsertOleObject {
        /// Target paragraph [`NodeId`].
        paragraph_id: NodeId,
        /// UTF-16 insertion offset inside `paragraph_id`.
        offset: usize,
        /// Allowlisted leaf filename (e.g., `"report.pdf"`, `"budget.xlsx"`).
        filename: String,
        /// Raw inert payload bytes (`<= 16 MiB`, never auto-executed).
        bytes: Vec<u8>,
        /// Optional OLE `ProgID` (`None` picks extension default).
        prog_id: Option<String>,
        /// Whether `DrawAspect="Icon"` (`true`) or `DrawAspect="Content"` (`false`) is set.
        display_as_icon: bool,
    },
    /// Inserts an embedded audio/video poster card (`<a:videoFile>` / `<a:audioFile>`) or sanitized online media card.
    InsertEmbeddedMedia {
        /// Target paragraph [`NodeId`].
        paragraph_id: NodeId,
        /// UTF-16 insertion offset inside `paragraph_id`.
        offset: usize,
        /// Local media payload + optional poster or sanitized `https://`/`http://` online media specification.
        spec: EmbeddedMediaSpec,
    },
    /// Updates an existing embedded `<w:object>` or media card (`displayAsIcon`, label, poster, or URL) in place.
    UpdateEmbeddedObject {
        /// Target `<w:object>` or media `<w:drawing>` [`NodeId`].
        node_id: NodeId,
        /// In-place metadata or poster update specification.
        spec: EmbeddedObjectUpdateSpec,
    },
    /// Deletes an embedded `<w:object>` or media `<w:drawing>` and garbage-collects unreferenced parts/relationships.
    DeleteEmbeddedObject {
        /// Target `<w:object>` or `<w:drawing>` [`NodeId`].
        node_id: NodeId,
    },
    /// Enables or disables `<w:trackRevisions/>` in `word/settings.xml`.
    SetTrackRevisions {
        /// Whether change tracking is enabled.
        enabled: bool,
    },
    /// Inserts tracked text wrapped in `<w:ins>` at `offset` within `paragraph_id`.
    InsertTrackedText {
        /// Target paragraph [`NodeId`].
        paragraph_id: NodeId,
        /// UTF-16 code-unit insertion offset within projected final paragraph text.
        offset: usize,
        /// Plain text to insert.
        text: String,
        /// Revision `w:id` integer identifier.
        revision_id: i64,
        /// Revision author (`w:author`).
        author: String,
        /// Revision timestamp (`w:date`).
        date: String,
    },
    /// Deletes UTF-16 range `[start, end)` under change tracking (`<w:del>` or shrinking same-author `<w:ins>`).
    DeleteTrackedRange {
        /// Target paragraph [`NodeId`].
        paragraph_id: NodeId,
        /// Start offset in UTF-16 code units.
        start: usize,
        /// End offset in UTF-16 code units.
        end: usize,
        /// Revision `w:id` integer identifier.
        revision_id: i64,
        /// Revision author (`w:author`).
        author: String,
        /// Revision timestamp (`w:date`).
        date: String,
    },
    /// Splits `paragraph_id` at `offset` and marks the first paragraph break as tracked `<w:ins/>`.
    SplitParagraphTracked {
        /// Target paragraph [`NodeId`].
        paragraph_id: NodeId,
        /// Split offset in UTF-16 code units.
        offset: usize,
        /// Revision `w:id` integer identifier.
        revision_id: i64,
        /// Revision author (`w:author`).
        author: String,
        /// Revision timestamp (`w:date`).
        date: String,
    },
    /// Marks the paragraph break on `first_paragraph_id` as tracked `<w:del/>` relative to sibling `second_paragraph_id`.
    JoinParagraphsTracked {
        /// First adjacent sibling paragraph [`NodeId`].
        first_paragraph_id: NodeId,
        /// Second adjacent sibling paragraph [`NodeId`].
        second_paragraph_id: NodeId,
        /// Revision `w:id` integer identifier.
        revision_id: i64,
        /// Revision author (`w:author`).
        author: String,
        /// Revision timestamp (`w:date`).
        date: String,
    },
    /// Applies run formatting over `[start, end)` and records the prior `<w:rPr>` in `<w:rPrChange>`.
    SetRunPropertiesTracked {
        /// Target paragraph [`NodeId`].
        paragraph_id: NodeId,
        /// Start offset in UTF-16 code units.
        start: usize,
        /// End offset in UTF-16 code units.
        end: usize,
        /// Direct `<w:rPr>` child properties to apply.
        properties: Vec<OoxmlProperty>,
        /// Revision `w:id` integer identifier.
        revision_id: i64,
        /// Revision author (`w:author`).
        author: String,
        /// Revision timestamp (`w:date`).
        date: String,
    },
    /// Applies paragraph formatting and records the prior `<w:pPr>` in `<w:pPrChange>`.
    SetParagraphPropertiesTracked {
        /// Target paragraph [`NodeId`].
        paragraph_id: NodeId,
        /// Direct `<w:pPr>` child properties to apply.
        properties: Vec<OoxmlProperty>,
        /// Optional update to `<w:suppressLineNumbers/>` (`None` preserves existing).
        suppress_line_numbers: Option<bool>,
        /// Revision `w:id` integer identifier.
        revision_id: i64,
        /// Revision author (`w:author`).
        author: String,
        /// Revision timestamp (`w:date`).
        date: String,
    },
    /// Moves `[source_start, source_end)` from `source_paragraph_id` to `target_offset` in
    /// `target_paragraph_id`, emitting paired `moveFromRangeStart`/`moveFrom`/`moveFromRangeEnd` and
    /// `moveToRangeStart`/`moveTo`/`moveToRangeEnd` markers sharing `move_name`.
    MoveTrackedRange {
        /// Source paragraph [`NodeId`].
        source_paragraph_id: NodeId,
        /// Inclusive UTF-16 start offset in `source_paragraph_id`.
        source_start: usize,
        /// Exclusive UTF-16 end offset in `source_paragraph_id`.
        source_end: usize,
        /// Destination paragraph [`NodeId`] (may equal `source_paragraph_id`).
        target_paragraph_id: NodeId,
        /// Destination UTF-16 offset in `target_paragraph_id`.
        target_offset: usize,
        /// Shared `w:name` move identifier (e.g., `"move1"`).
        move_name: String,
        /// Base revision `w:id` (allocates sequential IDs starting here).
        revision_id: i64,
        /// Revision author (`w:author`).
        author: String,
        /// Revision timestamp (`w:date`).
        date: String,
    },
    /// Inserts a tracked table row (`<w:trPr><w:ins/>`) into `table_id` at `row_index`.
    InsertTableRowTracked {
        /// Target table [`NodeId`].
        table_id: NodeId,
        /// Zero-based insertion row index (`0..=row_count`).
        row_index: usize,
        /// Revision `w:id` integer identifier.
        revision_id: i64,
        /// Revision author (`w:author`).
        author: String,
        /// Revision timestamp (`w:date`).
        date: String,
    },
    /// Marks `row_id` as tracked-deleted (`<w:trPr><w:del/>` plus inner deleted runs).
    DeleteTableRowTracked {
        /// Target table row [`NodeId`].
        row_id: NodeId,
        /// Base revision `w:id` integer identifier.
        revision_id: i64,
        /// Revision author (`w:author`).
        author: String,
        /// Revision timestamp (`w:date`).
        date: String,
    },
    /// Inserts a tracked table cell (`<w:tcPr><w:cellIns/>`) into `row_id` at `cell_index`.
    InsertTableCellTracked {
        /// Target table row [`NodeId`].
        row_id: NodeId,
        /// Zero-based insertion cell index (`0..=cell_count`).
        cell_index: usize,
        /// Optional width in twips.
        width_twips: Option<i32>,
        /// Revision `w:id` integer identifier.
        revision_id: i64,
        /// Revision author (`w:author`).
        author: String,
        /// Revision timestamp (`w:date`).
        date: String,
    },
    /// Marks `cell_id` as tracked-deleted (`<w:tcPr><w:cellDel/>` plus inner deleted runs).
    DeleteTableCellTracked {
        /// Target table cell [`NodeId`].
        cell_id: NodeId,
        /// Base revision `w:id` integer identifier.
        revision_id: i64,
        /// Revision author (`w:author`).
        author: String,
        /// Revision timestamp (`w:date`).
        date: String,
    },
    /// Merges rectangular `cell_ids` in `table_id` while recording `<w:cellMerge>` / `<w:tcPrChange>` / `<w:cellDel>`.
    MergeTableCellsTracked {
        /// Target table [`NodeId`].
        table_id: NodeId,
        /// Selected cell [`NodeId`]s forming a contiguous grid rectangle.
        cell_ids: Vec<NodeId>,
        /// Base revision `w:id` integer identifier.
        revision_id: i64,
        /// Revision author (`w:author`).
        author: String,
        /// Revision timestamp (`w:date`).
        date: String,
    },
    /// Updates `<w:tblPr>` and leading header rows with `<w:tblPrChange>` (and `<w:trPrChange>`).
    SetTablePropertiesTracked {
        /// Target table [`NodeId`].
        table_id: NodeId,
        /// Table property updates.
        spec: TrackedTablePropertiesSpec,
        /// Base revision `w:id` integer identifier.
        revision_id: i64,
        /// Revision author (`w:author`).
        author: String,
        /// Revision timestamp (`w:date`).
        date: String,
    },
    /// Updates `<w:trPr>` across `row_ids` with `<w:trPrChange>`.
    SetTableRowPropertiesTracked {
        /// Target `<w:tr>` [`NodeId`]s.
        row_ids: Vec<NodeId>,
        /// Table row property updates.
        spec: TrackedTableRowPropertiesSpec,
        /// Base revision `w:id` integer identifier.
        revision_id: i64,
        /// Revision author (`w:author`).
        author: String,
        /// Revision timestamp (`w:date`).
        date: String,
    },
    /// Updates `<w:tcPr>` across `cell_ids` with `<w:tcPrChange>`.
    SetTableCellPropertiesTracked {
        /// Target `<w:tc>` [`NodeId`]s.
        cell_ids: Vec<NodeId>,
        /// Table cell property updates.
        spec: TrackedTableCellPropertiesSpec,
        /// Base revision `w:id` integer identifier.
        revision_id: i64,
        /// Revision author (`w:author`).
        author: String,
        /// Revision timestamp (`w:date`).
        date: String,
    },
    /// Updates `w:tblGrid` and cell `w:tcW` with `<w:tblGridChange>` (and `<w:tcPrChange>`).
    SetTableColumnWidthsTracked {
        /// Target table [`NodeId`].
        table_id: NodeId,
        /// Exact replacement column widths in twips (`len == col_count`).
        widths_twips: Vec<i32>,
        /// Base revision `w:id` integer identifier.
        revision_id: i64,
        /// Revision author (`w:author`).
        author: String,
        /// Revision timestamp (`w:date`).
        date: String,
    },
    /// Accepts all tracked revisions across the package whose `w:id` belongs to `revision_ids`.
    AcceptRevisionIds {
        /// Revision `w:id` attribute strings to accept.
        revision_ids: BTreeSet<String>,
    },
    /// Rejects all tracked revisions across the package whose `w:id` belongs to `revision_ids`.
    RejectRevisionIds {
        /// Revision `w:id` attribute strings to reject.
        revision_ids: BTreeSet<String>,
    },
    /// Creates a new root comment in `word/comments.xml` and anchors it on `[start, end)` of `anchor_paragraph_id`.
    CreateComment {
        /// Comment `w:id` string.
        comment_id: String,
        /// Comment paragraph `w14:paraId` (8-char uppercase hex).
        para_id: String,
        /// Comment author (`w:author`).
        author: String,
        /// Comment initials (`w:initials`).
        initials: String,
        /// Comment timestamp (`w:date`).
        date: String,
        /// Comment body text.
        text: String,
        /// Anchor paragraph [`NodeId`] in the target story part.
        anchor_paragraph_id: NodeId,
        /// Anchor start offset in UTF-16 code units.
        start: usize,
        /// Anchor end offset in UTF-16 code units.
        end: usize,
    },
    /// Appends a reply comment linked via `parent_para_id` in `word/commentsExtended.xml`.
    ReplyToComment {
        /// Reply comment `w:id` string.
        comment_id: String,
        /// Reply comment paragraph `w14:paraId` (8-char uppercase hex).
        para_id: String,
        /// Parent comment `w14:paraId` / `w15:paraIdParent`.
        parent_para_id: String,
        /// Reply author (`w:author`).
        author: String,
        /// Reply initials (`w:initials`).
        initials: String,
        /// Reply timestamp (`w:date`).
        date: String,
        /// Reply body text.
        text: String,
    },
    /// Updates the body text of an existing comment while preserving its `w14:paraId`.
    EditCommentText {
        /// Target comment `w:id` string.
        comment_id: String,
        /// Replacement comment text.
        text: String,
    },
    /// Updates the `w15:done` flag for `para_id` in `word/commentsExtended.xml`.
    SetCommentDone {
        /// Target comment `w14:paraId` / `w15:paraId`.
        para_id: String,
        /// Resolved state (`true` -> `"1"`, `false` -> `"0"`).
        done: bool,
    },
    /// Deletes all comments and story range/reference markers whose `w:id` belongs to `comment_ids`.
    DeleteCommentThread {
        /// Comment `w:id` values to delete.
        comment_ids: BTreeSet<String>,
    },
    /// Creates a new rich multi-paragraph comment in `word/comments.xml` and anchors it on `[start, end)` of `anchor_paragraph_id`.
    CreateRichComment {
        /// Comment `w:id` string.
        comment_id: String,
        /// Comment paragraph `w14:paraId` (8-char uppercase hex).
        para_id: String,
        /// Comment author (`w:author`).
        author: String,
        /// Comment initials (`w:initials`).
        initials: String,
        /// Comment timestamp (`w:date`).
        date: String,
        /// Structured rich paragraphs.
        paragraphs: Vec<crate::revision_view::CommentRichParagraph>,
        /// Structured `@mention` spans/metadata.
        mentions: Vec<crate::revision_view::CommentMention>,
        /// Optional Word comment task metadata (`w16cex`).
        task: Option<crate::revision_view::CommentTaskState>,
        /// Anchor paragraph [`NodeId`] in the target story part.
        anchor_paragraph_id: NodeId,
        /// Anchor start offset in UTF-16 code units.
        start: usize,
        /// Anchor end offset in UTF-16 code units.
        end: usize,
    },
    /// Appends a rich multi-paragraph reply comment linked via `parent_para_id` in `word/commentsExtended.xml`.
    ReplyToRichComment {
        /// Reply comment `w:id` string.
        comment_id: String,
        /// Reply comment paragraph `w14:paraId` (8-char uppercase hex).
        para_id: String,
        /// Parent comment `w14:paraId` / `w15:paraIdParent`.
        parent_para_id: String,
        /// Reply author (`w:author`).
        author: String,
        /// Reply initials (`w:initials`).
        initials: String,
        /// Reply timestamp (`w:date`).
        date: String,
        /// Structured rich paragraphs.
        paragraphs: Vec<crate::revision_view::CommentRichParagraph>,
        /// Structured `@mention` spans/metadata.
        mentions: Vec<crate::revision_view::CommentMention>,
        /// Optional Word comment task metadata (`w16cex`).
        task: Option<crate::revision_view::CommentTaskState>,
    },
    /// Updates the rich formatted body of an existing comment while preserving its `w14:paraId`.
    EditRichComment {
        /// Target comment `w:id` string.
        comment_id: String,
        /// Replacement structured rich paragraphs.
        paragraphs: Vec<crate::revision_view::CommentRichParagraph>,
        /// Replacement `@mention` spans/metadata.
        mentions: Vec<crate::revision_view::CommentMention>,
    },
    /// Sets or clears task metadata (`w16cex`) for `para_id` in `word/commentsExtensible.xml`.
    SetCommentTask {
        /// Target comment `w14:paraId`.
        para_id: String,
        /// Task state (`None` clears task metadata).
        task: Option<crate::revision_view::CommentTaskState>,
    },
    /// Adds or updates a reaction (`w16cex`) on `para_id` in `word/commentsExtensible.xml`.
    AddCommentReaction {
        /// Target comment `w14:paraId`.
        para_id: String,
        /// Reaction entry to add or update.
        reaction: crate::revision_view::CommentReaction,
    },
    /// Removes a reaction matching `(reaction_type, author)` from `para_id` in `word/commentsExtensible.xml`.
    RemoveCommentReaction {
        /// Target comment `w14:paraId`.
        para_id: String,
        /// Reaction emoji/type token.
        reaction_type: String,
        /// Reaction author display name.
        author: String,
    },
}

impl TreeDocOp {
    /// Returns `true` when this operation is one of the Phase 2 tracked-changes or comment ops.
    #[must_use]
    pub(crate) const fn is_phase2_review_or_comment_op(&self) -> bool {
        self.is_tracked_authoring_op()
            || self.is_comment_op()
            || matches!(
                self,
                Self::SetTrackRevisions { .. }
                    | Self::AcceptRevisionIds { .. }
                    | Self::RejectRevisionIds { .. }
            )
    }

    /// Returns `true` when this operation creates or edits tracked changes inline.
    #[must_use]
    pub(crate) const fn is_tracked_authoring_op(&self) -> bool {
        matches!(
            self,
            Self::InsertTrackedText { .. }
                | Self::DeleteTrackedRange { .. }
                | Self::SplitParagraphTracked { .. }
                | Self::JoinParagraphsTracked { .. }
                | Self::SetRunPropertiesTracked { .. }
                | Self::SetParagraphPropertiesTracked { .. }
                | Self::MoveTrackedRange { .. }
                | Self::InsertTableRowTracked { .. }
                | Self::DeleteTableRowTracked { .. }
                | Self::InsertTableCellTracked { .. }
                | Self::DeleteTableCellTracked { .. }
                | Self::MergeTableCellsTracked { .. }
                | Self::SetTablePropertiesTracked { .. }
                | Self::SetTableRowPropertiesTracked { .. }
                | Self::SetTableCellPropertiesTracked { .. }
                | Self::SetTableColumnWidthsTracked { .. }
        )
    }

    /// Returns `true` when this operation creates, modifies, or deletes comments.
    #[must_use]
    pub(crate) const fn is_comment_op(&self) -> bool {
        matches!(
            self,
            Self::CreateComment { .. }
                | Self::ReplyToComment { .. }
                | Self::EditCommentText { .. }
                | Self::SetCommentDone { .. }
                | Self::DeleteCommentThread { .. }
                | Self::CreateRichComment { .. }
                | Self::ReplyToRichComment { .. }
                | Self::EditRichComment { .. }
                | Self::SetCommentTask { .. }
                | Self::AddCommentReaction { .. }
                | Self::RemoveCommentReaction { .. }
        )
    }

    /// Returns `true` when this operation mutates package-wide state across parts and should undo atomically at package level.
    #[must_use]
    pub(crate) const fn is_package_wide_review_or_comment(&self) -> bool {
        self.is_comment_op()
            || matches!(
                self,
                Self::SetTrackRevisions { .. }
                    | Self::AcceptRevisionIds { .. }
                    | Self::RejectRevisionIds { .. }
            )
    }
}

/// Summary produced when applying a single `TreeDocOp` to a staged package.
#[derive(Debug, Clone)]
pub(crate) struct AppliedOpSummary {
    pub impact: ImpactClass,
    pub dirty_nodes: Vec<NodeId>,
    pub created_nodes: Vec<NodeId>,
    pub deleted_nodes: Vec<NodeId>,
    pub touched_parts: Vec<PartId>,
}

/// Prefix convention resolved from an `OoxmlPart`'s namespace declarations.
#[derive(Debug, Clone)]
pub(crate) struct WmlBuilder {
    pub prefix_tag: PrefixTag,
    pub custom_prefix: Option<Arc<str>>,
    pub attr_prefix: Option<Arc<str>>,
    pub needs_wml_binding: bool,
}

impl WmlBuilder {
    /// Inspects `part.root` namespace declarations to choose a matching WML prefix.
    #[must_use]
    pub fn for_part(part: &OoxmlPart) -> Self {
        Self::for_bindings(part.root.namespace_bindings())
    }

    /// Chooses a WML prefix matching existing `xmlns` declarations, or adds `xmlns:w`.
    #[must_use]
    pub fn for_bindings(bindings: &[NamespaceBinding]) -> Self {
        if bindings
            .iter()
            .any(|b| b.prefix == "w" && b.namespace == XmlNamespace::Wml)
        {
            return Self {
                prefix_tag: PrefixTag::W,
                custom_prefix: None,
                attr_prefix: Some(Arc::from("w")),
                needs_wml_binding: false,
            };
        }
        if let Some(bound) = bindings
            .iter()
            .find(|b| !b.prefix.is_empty() && b.namespace == XmlNamespace::Wml)
        {
            let prefix = Arc::from(bound.prefix.as_str());
            return Self {
                prefix_tag: PrefixTag::Custom,
                custom_prefix: Some(Arc::clone(&prefix)),
                attr_prefix: Some(prefix),
                needs_wml_binding: false,
            };
        }
        if bindings
            .iter()
            .any(|b| b.prefix.is_empty() && b.namespace == XmlNamespace::Wml)
        {
            // Default WML namespace without prefix; mint explicit `w:` when attributes exist.
            return Self {
                prefix_tag: PrefixTag::W,
                custom_prefix: None,
                attr_prefix: Some(Arc::from("w")),
                needs_wml_binding: true,
            };
        }
        Self {
            prefix_tag: PrefixTag::W,
            custom_prefix: None,
            attr_prefix: Some(Arc::from("w")),
            needs_wml_binding: false,
        }
    }

    #[must_use]
    pub fn attr(&self, local_name: &str, value: impl Into<Box<str>>) -> OoxmlAttribute {
        OoxmlAttribute::new(
            XmlNamespace::Wml,
            local_name,
            self.attr_prefix.clone(),
            value,
        )
    }

    #[must_use]
    pub fn elem(
        &self,
        id: NodeId,
        kind: NodeKind,
        local_name: &str,
        attributes: Vec<OoxmlAttribute>,
        children: Vec<OoxmlNode>,
    ) -> Arc<OoxmlElement> {
        let bindings: Arc<[NamespaceBinding]> = if self.needs_wml_binding {
            Arc::from(vec![NamespaceBinding {
                prefix: "w".to_owned(),
                namespace: XmlNamespace::Wml,
            }])
        } else {
            Arc::from([])
        };
        Arc::new(OoxmlElement {
            id,
            kind,
            prefix_tag: self.prefix_tag,
            namespace: XmlNamespace::Wml,
            local_name: Arc::from(local_name),
            meta: ElementMeta::from_parts(self.custom_prefix.clone(), bindings),
            attributes: attributes.into_boxed_slice(),
            children: children.into_boxed_slice(),
        })
    }

    /// Replaces `prev.attributes`, binding `xmlns:w` when editing a default-namespace WML part.
    #[must_use]
    pub fn with_updated_attrs(
        &self,
        prev: &OoxmlElement,
        attributes: Vec<OoxmlAttribute>,
        new_id: Option<NodeId>,
    ) -> Arc<OoxmlElement> {
        let mut meta = prev.meta.clone();
        if self.needs_wml_binding
            && attributes.iter().any(|a| a.prefix.as_deref() == Some("w"))
            && !prev
                .namespace_bindings()
                .iter()
                .any(|b| b.prefix == "w" && b.namespace == XmlNamespace::Wml)
        {
            let mut bindings = prev.namespace_bindings().to_vec();
            bindings.push(NamespaceBinding {
                prefix: "w".to_owned(),
                namespace: XmlNamespace::Wml,
            });
            let custom_prefix = meta.as_deref().and_then(|m| m.custom_prefix.clone());
            meta = ElementMeta::from_parts(custom_prefix, Arc::from(bindings));
        }
        Arc::new(OoxmlElement {
            id: new_id.unwrap_or(prev.id),
            kind: prev.kind,
            prefix_tag: prev.prefix_tag,
            namespace: prev.namespace.clone(),
            local_name: Arc::clone(&prev.local_name),
            meta,
            attributes: attributes.into_boxed_slice(),
            children: prev.children.clone(),
        })
    }

    #[must_use]
    pub fn generic_wml(
        &self,
        id: NodeId,
        local_name: &str,
        attributes: Vec<OoxmlAttribute>,
        children: Vec<OoxmlNode>,
    ) -> Arc<OoxmlElement> {
        self.elem(id, NodeKind::Generic, local_name, attributes, children)
    }

    #[must_use]
    pub fn text_elem(&self, alloc: &mut NodeIdAllocator, value: &str) -> Arc<OoxmlElement> {
        let text_leaf = Arc::new(OoxmlText {
            id: alloc.alloc(),
            value: value.into(),
        });
        self.elem(
            alloc.alloc(),
            NodeKind::Text,
            "t",
            Vec::new(),
            vec![OoxmlNode::Text(text_leaf)],
        )
    }
}

/// Executes one `TreeDocOp` against `pkg` and `target_part`.
pub(crate) fn apply_tree_op_with_signature_provider(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    op: &TreeDocOp,
    alloc: &mut NodeIdAllocator,
    signature_provider: Option<&dyn rocx_contracts::OoxmlSignatureProvider>,
) -> Result<AppliedOpSummary, StoreRejection> {
    match op {
        TreeDocOp::InsertText { .. }
        | TreeDocOp::DeleteText { .. }
        | TreeDocOp::InsertTab { .. }
        | TreeDocOp::InsertHardBreak { .. }
        | TreeDocOp::InsertPageBreak { .. }
        | TreeDocOp::SplitParagraph { .. }
        | TreeDocOp::JoinParagraphs { .. }
        | TreeDocOp::DeleteBlock { .. }
        | TreeDocOp::MoveBodyBlockRange { .. }
        | TreeDocOp::ReplaceStoryBlocks { .. } => {
            text::apply_text_op(pkg, index, target_part, op, alloc)
        }
        TreeDocOp::SetRunProperties { .. }
        | TreeDocOp::SetRunLanguage { .. }
        | TreeDocOp::SetDocumentLanguage { .. }
        | TreeDocOp::SetRunTypography { .. }
        | TreeDocOp::SetEmphasisMark { .. }
        | TreeDocOp::InsertRuby { .. }
        | TreeDocOp::UpdateRuby { .. }
        | TreeDocOp::RemoveRuby { .. }
        | TreeDocOp::SetParagraphProperties { .. }
        | TreeDocOp::SetParagraphMarkProperties { .. }
        | TreeDocOp::ClearParagraphMarkTypography { .. }
        | TreeDocOp::SetParagraphTabStops { .. }
        | TreeDocOp::SetParagraphBorders { .. }
        | TreeDocOp::SetDropCap { .. }
        | TreeDocOp::SetListLevel { .. }
        | TreeDocOp::SetListNumbering { .. } => {
            formatting::apply_formatting_op(pkg, index, target_part, op, alloc)
        }
        TreeDocOp::SetSectionProperties { .. }
        | TreeDocOp::SetSectionExtendedProperties { .. }
        | TreeDocOp::SetSectionPageSetup(_)
        | TreeDocOp::SetSectionLineNumbering { .. }
        | TreeDocOp::SetSectionMark { .. }
        | TreeDocOp::SetSectionPageNumberStart { .. } => {
            section::apply_section_op(pkg, index, target_part, op, alloc)
        }
        TreeDocOp::InsertTable { .. }
        | TreeDocOp::InsertTableRow { .. }
        | TreeDocOp::DeleteTableRow { .. }
        | TreeDocOp::InsertTableColumn { .. }
        | TreeDocOp::DeleteTableColumn { .. }
        | TreeDocOp::MergeTableCells { .. }
        | TreeDocOp::SplitTableCell { .. }
        | TreeDocOp::SetTableColumnWidths { .. }
        | TreeDocOp::SetTableRowHeight { .. }
        | TreeDocOp::SetTableProperties { .. }
        | TreeDocOp::SetTableCellBorders { .. }
        | TreeDocOp::SetTableCellFill { .. }
        | TreeDocOp::SetTableCellVerticalAlignment { .. }
        | TreeDocOp::SetTableLookAndOptions { .. }
        | TreeDocOp::SetTableBidiVisual { .. }
        | TreeDocOp::SetTableRowProperties { .. }
        | TreeDocOp::SetTableColumnProperties { .. }
        | TreeDocOp::SetTableCellProperties { .. }
        | TreeDocOp::SortTableRows { .. }
        | TreeDocOp::ConvertTextToTable { .. }
        | TreeDocOp::ConvertTableToText { .. } => {
            table::apply_table_op(pkg, index, target_part, op, alloc)
        }
        TreeDocOp::InsertHyperlink { .. }
        | TreeDocOp::SetHyperlinkTarget { .. }
        | TreeDocOp::RemoveHyperlink { .. }
        | TreeDocOp::InsertBookmark { .. }
        | TreeDocOp::DeleteBookmark { .. } => {
            links::apply_link_op(pkg, index, target_part, op, alloc)
        }
        TreeDocOp::InsertPageField { .. }
        | TreeDocOp::InsertComplexField { .. }
        | TreeDocOp::SetFieldResult { .. }
        | TreeDocOp::RefreshFieldResults { .. }
        | TreeDocOp::SetTableCellFormula { .. }
        | TreeDocOp::RefreshTableFormulas { .. }
        | TreeDocOp::InsertToc { .. }
        | TreeDocOp::InsertCaption { .. }
        | TreeDocOp::InsertTableOfFigures { .. }
        | TreeDocOp::ReplaceTocResult { .. }
        | TreeDocOp::RemoveToc { .. }
        | TreeDocOp::RewriteTocPageNumbers { .. }
        | TreeDocOp::InsertTcEntry { .. }
        | TreeDocOp::InsertXeEntry { .. }
        | TreeDocOp::InsertIndex { .. }
        | TreeDocOp::ReplaceIndexResult { .. }
        | TreeDocOp::RemoveIndex { .. }
        | TreeDocOp::InsertCitation { .. }
        | TreeDocOp::InsertBibliography { .. }
        | TreeDocOp::ReplaceBibliographyResult { .. }
        | TreeDocOp::InsertEquation { .. }
        | TreeDocOp::UpdateEquation { .. }
        | TreeDocOp::RemoveEquation { .. }
        | TreeDocOp::SetLegacyCheckbox { .. }
        | TreeDocOp::SetLegacyDropdown { .. }
        | TreeDocOp::SetTextFormFieldDefault { .. }
        | TreeDocOp::InsertLegacyFormField { .. }
        | TreeDocOp::SetDocVariable { .. } => {
            fields::apply_field_op(pkg, index, target_part, op, alloc)
        }
        TreeDocOp::InsertContentControl { .. }
        | TreeDocOp::SetContentControlValue { .. }
        | TreeDocOp::SetContentControlProperties { .. }
        | TreeDocOp::RemoveContentControl { .. }
        | TreeDocOp::InsertRepeatingSectionItem { .. }
        | TreeDocOp::DuplicateRepeatingSectionItem { .. }
        | TreeDocOp::RemoveRepeatingSectionItem { .. }
        | TreeDocOp::ReorderRepeatingSectionItem { .. } => {
            sdt::apply_sdt_op_inner(pkg, index, target_part, op, alloc, signature_provider)
        }
        TreeDocOp::InsertDrawing { .. }
        | TreeDocOp::ReplaceDrawingResource { .. }
        | TreeDocOp::DeleteDrawing { .. }
        | TreeDocOp::ResizeDrawing { .. }
        | TreeDocOp::CropDrawing { .. }
        | TreeDocOp::PositionDrawing { .. }
        | TreeDocOp::SetDrawingWrap { .. }
        | TreeDocOp::SetDrawingMetadata { .. }
        | TreeDocOp::TransformDrawing { .. }
        | TreeDocOp::SetDrawingOpacity { .. }
        | TreeDocOp::SetDrawingBehindDoc { .. }
        | TreeDocOp::SetDrawingEffects { .. }
        | TreeDocOp::CompressDrawingImages { .. }
        | TreeDocOp::InsertShape { .. }
        | TreeDocOp::UpdateShapeStyle { .. }
        | TreeDocOp::LinkTextBoxes { .. }
        | TreeDocOp::UnlinkTextBox { .. }
        | TreeDocOp::InsertSmartArt { .. }
        | TreeDocOp::UpdateSmartArt { .. }
        | TreeDocOp::InsertBarcode { .. }
        | TreeDocOp::UpdateBarcode { .. } => {
            drawing::apply_drawing_op(pkg, index, target_part, op, alloc)
        }
        TreeDocOp::UpdateChartSeries { .. }
        | TreeDocOp::SetChartTitle { .. }
        | TreeDocOp::SetChartType { .. }
        | TreeDocOp::SetChartLegend { .. }
        | TreeDocOp::SetChartAxisBounds { .. } => {
            chart::apply_chart_op(pkg, index, target_part, op)
        }
        TreeDocOp::InsertOleObject {
            paragraph_id,
            offset,
            filename,
            bytes,
            prog_id,
            display_as_icon,
        } => media_ole::apply_insert_ole_object(
            pkg,
            index,
            target_part,
            media_ole::OleInsertArgs {
                paragraph_id: *paragraph_id,
                offset: *offset,
                filename,
                bytes,
                prog_id: prog_id.as_deref(),
                display_as_icon: *display_as_icon,
            },
            alloc,
        ),
        TreeDocOp::InsertEmbeddedMedia {
            paragraph_id,
            offset,
            spec,
        } => media_ole::apply_insert_embedded_media(
            pkg,
            index,
            target_part,
            *paragraph_id,
            *offset,
            spec,
            alloc,
        ),
        TreeDocOp::UpdateEmbeddedObject { node_id, spec } => {
            media_ole::apply_update_embedded_object(pkg, index, target_part, *node_id, spec, alloc)
        }
        TreeDocOp::DeleteEmbeddedObject { node_id } => {
            media_ole::apply_delete_embedded_object(pkg, index, target_part, *node_id)
        }
        TreeDocOp::SetTrackRevisions { .. }
        | TreeDocOp::InsertTrackedText { .. }
        | TreeDocOp::DeleteTrackedRange { .. }
        | TreeDocOp::SplitParagraphTracked { .. }
        | TreeDocOp::JoinParagraphsTracked { .. }
        | TreeDocOp::SetRunPropertiesTracked { .. }
        | TreeDocOp::SetParagraphPropertiesTracked { .. }
        | TreeDocOp::MoveTrackedRange { .. }
        | TreeDocOp::InsertTableRowTracked { .. }
        | TreeDocOp::DeleteTableRowTracked { .. }
        | TreeDocOp::InsertTableCellTracked { .. }
        | TreeDocOp::DeleteTableCellTracked { .. }
        | TreeDocOp::MergeTableCellsTracked { .. }
        | TreeDocOp::SetTablePropertiesTracked { .. }
        | TreeDocOp::SetTableRowPropertiesTracked { .. }
        | TreeDocOp::SetTableCellPropertiesTracked { .. }
        | TreeDocOp::SetTableColumnWidthsTracked { .. }
        | TreeDocOp::AcceptRevisionIds { .. }
        | TreeDocOp::RejectRevisionIds { .. } => {
            review::apply_review_op(pkg, index, target_part, op, alloc)
        }
        TreeDocOp::CreateComment { .. }
        | TreeDocOp::ReplyToComment { .. }
        | TreeDocOp::EditCommentText { .. }
        | TreeDocOp::SetCommentDone { .. }
        | TreeDocOp::DeleteCommentThread { .. }
        | TreeDocOp::CreateRichComment { .. }
        | TreeDocOp::ReplyToRichComment { .. }
        | TreeDocOp::EditRichComment { .. }
        | TreeDocOp::SetCommentTask { .. }
        | TreeDocOp::AddCommentReaction { .. }
        | TreeDocOp::RemoveCommentReaction { .. } => {
            comments::apply_comment_op(pkg, index, target_part, op, alloc)
        }
    }
}

/// Finds an element node by [`NodeId`] in `part`.
#[must_use]
pub fn find_element_in_part(part: &OoxmlPart, id: NodeId) -> Option<&OoxmlElement> {
    fn walk(elem: &OoxmlElement, id: NodeId) -> Option<&OoxmlElement> {
        if elem.id == id {
            return Some(elem);
        }
        for child in &elem.children {
            if let OoxmlNode::Element(ce) = child
                && let Some(found) = walk(ce, id)
            {
                return Some(found);
            }
        }
        None
    }
    walk(&part.root, id)
}

/// Looks up an element by `id` using `index` path navigation in O(depth).
#[must_use]
pub fn find_element_indexed<'a>(
    part: &'a OoxmlPart,
    index: &PartIndex,
    id: NodeId,
) -> Option<&'a Arc<OoxmlElement>> {
    let path = path_from_root(index, id)?;
    let mut node = &part.root;
    for idx in path {
        node = node.children.get(idx)?.as_element()?;
    }
    Some(node)
}

pub(crate) fn path_from_root(index: &PartIndex, id: NodeId) -> Option<Vec<usize>> {
    let mut reversed = Vec::new();
    let mut cur = id;
    let mut steps = 0usize;
    while let Some(loc) = index.location(cur) {
        steps += 1;
        if steps > 1024 {
            return None;
        }
        let Some(parent) = loc.parent else {
            reversed.reverse();
            return Some(reversed);
        };
        reversed.push(loc.child_index);
        cur = parent;
    }
    None
}

/// Replaces the `Arc<OoxmlElement>` at `target_id` along its ancestor path, returning a new `OoxmlPart`.
pub(crate) fn replace_element_in_part(
    part: &OoxmlPart,
    index: &PartIndex,
    target_id: NodeId,
    replacement: Arc<OoxmlElement>,
) -> Result<OoxmlPart, StoreRejection> {
    let path = path_from_root(index, target_id).ok_or(StoreRejection::NodeNotFound)?;
    let new_root = replace_at_path(&part.root, &path, replacement)?;
    Ok(OoxmlPart {
        part_id: part.part_id.clone(),
        content_type: part.content_type.clone(),
        root: new_root,
    })
}

fn replace_at_path(
    node: &Arc<OoxmlElement>,
    path: &[usize],
    replacement: Arc<OoxmlElement>,
) -> Result<Arc<OoxmlElement>, StoreRejection> {
    let Some((&first, rest)) = path.split_first() else {
        return Ok(replacement);
    };
    let child_elem = node
        .children
        .get(first)
        .and_then(OoxmlNode::as_element)
        .ok_or(StoreRejection::NodeNotFound)?;
    let updated_child = replace_at_path(child_elem, rest, replacement)?;
    let mut next_children = node.children.to_vec();
    next_children[first] = OoxmlNode::Element(updated_child);
    Ok(node.with_children(next_children))
}

/// Updates the `parts` map of `pkg` with an edited `OoxmlPart` and refreshes `index`.
pub(crate) fn commit_part_to_package(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    updated: OoxmlPart,
) {
    *index = PartIndex::build(&updated);
    Arc::make_mut(&mut pkg.parts).insert(updated.part_id.clone(), updated);
}

/// Deep-clones an element subtree while allocating fresh unique `NodeId`s for every node.
#[must_use]
pub(crate) fn clone_subtree_fresh_ids(
    elem: &OoxmlElement,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    let children = elem
        .children
        .iter()
        .map(|c| match c {
            OoxmlNode::Element(ce) => OoxmlNode::Element(clone_subtree_fresh_ids(ce, alloc)),
            OoxmlNode::Text(t) => OoxmlNode::Text(Arc::new(OoxmlText {
                id: alloc.alloc(),
                value: t.value.clone(),
            })),
        })
        .collect::<Vec<_>>();
    Arc::new(OoxmlElement {
        id: alloc.alloc(),
        kind: elem.kind,
        prefix_tag: elem.prefix_tag,
        namespace: elem.namespace.clone(),
        local_name: Arc::clone(&elem.local_name),
        meta: elem.meta.clone(),
        attributes: elem.attributes.clone(),
        children: children.into_boxed_slice(),
    })
}

/// Collects every `NodeId` inside `elem`'s subtree.
pub(crate) fn collect_subtree_ids(elem: &OoxmlElement, out: &mut Vec<NodeId>) {
    out.push(elem.id);
    for child in &elem.children {
        match child {
            OoxmlNode::Element(ce) => collect_subtree_ids(ce, out),
            OoxmlNode::Text(t) => out.push(t.id),
        }
    }
}

/// Returns `true` if `elem` is a `w:pPr` element.
#[must_use]
pub(crate) fn is_ppr(elem: &OoxmlElement) -> bool {
    elem.kind == NodeKind::ParagraphProperties
        || (elem.kind == NodeKind::Generic && elem.is_wml("pPr"))
}

/// Returns `true` if `elem` is a `w:rPr` element.
#[must_use]
pub(crate) fn is_rpr(elem: &OoxmlElement) -> bool {
    elem.kind == NodeKind::RunProperties || (elem.kind == NodeKind::Generic && elem.is_wml("rPr"))
}

/// Returns the index and reference of `w:pPr` child inside `paragraph`, if present.
#[must_use]
pub(crate) fn find_ppr(paragraph: &OoxmlElement) -> Option<(usize, &Arc<OoxmlElement>)> {
    paragraph
        .children
        .iter()
        .enumerate()
        .find_map(|(i, c)| c.as_element().filter(|e| is_ppr(e)).map(|e| (i, e)))
}

/// Returns the index and reference of `w:rPr` child inside `parent`, if present.
#[must_use]
pub(crate) fn find_rpr(parent: &OoxmlElement) -> Option<(usize, &Arc<OoxmlElement>)> {
    parent
        .children
        .iter()
        .enumerate()
        .find_map(|(i, c)| c.as_element().filter(|e| is_rpr(e)).map(|e| (i, e)))
}

/// Returns a cloned `w:pPr` element without any direct `w:sectPr` child, or `None` if empty.
#[must_use]
pub(crate) fn clone_ppr_without_sect_pr(
    ppr: &OoxmlElement,
    alloc: &mut NodeIdAllocator,
) -> Option<Arc<OoxmlElement>> {
    let kept: Vec<OoxmlNode> = ppr
        .children
        .iter()
        .filter_map(|c| {
            let elem = c.as_element()?;
            if elem.is_wml("sectPr") {
                None
            } else {
                Some(OoxmlNode::Element(clone_subtree_fresh_ids(elem, alloc)))
            }
        })
        .collect();
    if kept.is_empty() {
        return None;
    }
    Some(Arc::new(OoxmlElement {
        id: alloc.alloc(),
        kind: NodeKind::ParagraphProperties,
        prefix_tag: ppr.prefix_tag,
        namespace: ppr.namespace.clone(),
        local_name: Arc::clone(&ppr.local_name),
        meta: ppr.meta.clone(),
        attributes: ppr.attributes.clone(),
        children: kept.into_boxed_slice(),
    }))
}

/// Returns `true` when any child or descendant of `elem` is a content or property revision node.
pub(crate) fn subtree_has_revision_markup(elem: &OoxmlElement) -> bool {
    fn walk(elem: &OoxmlElement, depth: usize) -> bool {
        if depth > MAX_GUARD_DEPTH {
            return false;
        }
        if elem.kind.is_content_revision_kind()
            || matches!(
                elem.kind,
                NodeKind::DeletedText
                    | NodeKind::MoveFromRangeStart
                    | NodeKind::MoveFromRangeEnd
                    | NodeKind::MoveToRangeStart
                    | NodeKind::MoveToRangeEnd
            )
        {
            return true;
        }
        if elem.namespace == XmlNamespace::Wml
            && matches!(
                elem.local_name.as_ref(),
                "ins"
                    | "del"
                    | "moveFrom"
                    | "moveTo"
                    | "delText"
                    | "delInstrText"
                    | "pPrChange"
                    | "rPrChange"
                    | "tblPrChange"
                    | "tblPrExChange"
                    | "trPrChange"
                    | "tcPrChange"
                    | "sectPrChange"
                    | "tblGridChange"
                    | "cellIns"
                    | "cellDel"
                    | "cellMerge"
                    | "numberingChange"
                    | "customXmlInsRangeStart"
                    | "customXmlInsRangeEnd"
                    | "customXmlDelRangeStart"
                    | "customXmlDelRangeEnd"
                    | "customXmlMoveFromRangeStart"
                    | "customXmlMoveFromRangeEnd"
                    | "customXmlMoveToRangeStart"
                    | "customXmlMoveToRangeEnd"
            )
        {
            return true;
        }
        elem.children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .any(|ce| walk(ce, depth + 1))
    }
    walk(elem, 0)
}

/// Returns `true` when `paragraph`'s `w:pPr` contains revision markup (`pPrChange` or `rPr/ins|del`).
pub(crate) fn ppr_has_revision_markup(paragraph: &OoxmlElement) -> bool {
    find_ppr(paragraph).is_some_and(|(_, ppr)| subtree_has_revision_markup(ppr))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct SdtLockState {
    pub wrapper_locked: bool,
    pub content_locked: bool,
    pub data_bound: bool,
}

pub(crate) fn sdt_own_lock_state(sdt: &OoxmlElement) -> SdtLockState {
    let mut state = SdtLockState {
        wrapper_locked: false,
        content_locked: false,
        data_bound: false,
    };
    let Some(pr) = sdt
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| {
            e.kind == NodeKind::ContentControlProperties
                || (e.kind == NodeKind::Generic && e.is_wml("sdtPr"))
        })
    else {
        return state;
    };
    for child in &pr.children {
        let Some(ce) = child.as_element() else {
            continue;
        };
        if ce.kind == NodeKind::ContentControlDataBinding || ce.is_wml("dataBinding") {
            state.data_bound = true;
        }
        if ce.is_wml("lock")
            && let Some(val) = ce.wml_attr("val")
        {
            match val {
                "sdtLocked" => state.wrapper_locked = true,
                "contentLocked" => state.content_locked = true,
                "sdtContentLocked" => {
                    state.wrapper_locked = true;
                    state.content_locked = true;
                }
                _ => {}
            }
        }
    }
    state
}

/// Checks ancestor content controls from `target_id` up to root.
pub(crate) fn ancestor_sdt_lock(
    part: &OoxmlPart,
    index: &PartIndex,
    target_id: NodeId,
) -> SdtLockState {
    let mut combined = SdtLockState {
        wrapper_locked: false,
        content_locked: false,
        data_bound: false,
    };
    let mut cur = index.parent_of(target_id);
    let mut steps = 0usize;
    while let Some(pid) = cur {
        steps += 1;
        if steps > 1024 {
            break;
        }
        if let Some(elem) = find_element_indexed(part, index, pid)
            && (elem.kind == NodeKind::ContentControl || elem.is_wml("sdt"))
        {
            let lock = sdt_own_lock_state(elem);
            combined.wrapper_locked |= lock.wrapper_locked;
            combined.content_locked |= lock.content_locked;
            if !sdt::sdt_has_w15_kind(elem, "repeatingSection") {
                combined.data_bound |= lock.data_bound;
            }
        }
        cur = index.parent_of(pid);
    }
    combined
}

/// Checks if deleting/replacing a subtree would touch a locked or bound `w:sdt`.
pub(crate) fn subtree_has_locked_sdt(elem: &OoxmlElement) -> bool {
    fn walk(elem: &OoxmlElement, depth: usize) -> bool {
        if depth > MAX_GUARD_DEPTH {
            return false;
        }
        if elem.kind == NodeKind::ContentControl || elem.is_wml("sdt") {
            let lock = sdt_own_lock_state(elem);
            if lock.wrapper_locked || lock.content_locked || lock.data_bound {
                return true;
            }
        }
        elem.children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .any(|ce| walk(ce, depth + 1))
    }
    walk(elem, 0)
}

/// Ensures `val` is non-empty valid XML text (rejects empty or control chars).
pub(crate) fn validate_non_empty_xml(label: &str, value: &str) -> Result<(), StoreRejection> {
    if value.is_empty() || !is_valid_xml_text(value) {
        return Err(StoreRejection::InvalidArgs(format!(
            "{label} must be non-empty valid XML text"
        )));
    }
    Ok(())
}

/// Ensures `name` is a valid XML NCName (`is_xml_ncname`).
pub(crate) fn validate_ncname(label: &str, name: &str) -> Result<(), StoreRejection> {
    if !is_xml_ncname(name) {
        return Err(StoreRejection::InvalidArgs(format!(
            "{label} `{name}` is not a valid XML NCName"
        )));
    }
    Ok(())
}

/// Returns `true` when any ancestor of `node_id` is a content revision element.
pub(crate) fn has_revision_ancestor(part: &OoxmlPart, index: &PartIndex, node_id: NodeId) -> bool {
    let mut cur = index.parent_of(node_id);
    let mut steps = 0usize;
    while let Some(pid) = cur {
        steps += 1;
        if steps > 1024 {
            break;
        }
        if let Some(elem) = find_element_indexed(part, index, pid)
            && (elem.kind.is_content_revision_kind()
                || (elem.namespace == XmlNamespace::Wml
                    && matches!(
                        elem.local_name.as_ref(),
                        "ins" | "del" | "moveFrom" | "moveTo"
                    )))
        {
            return true;
        }
        cur = index.parent_of(pid);
    }
    false
}

/// Recursively drops any descendant element whose `NodeId` is in `doomed`.
pub(crate) fn remove_nodes_by_id(
    elem: &Arc<OoxmlElement>,
    doomed: &HashSet<NodeId>,
) -> Arc<OoxmlElement> {
    let mut changed = false;
    let mut next_children = Vec::with_capacity(elem.children.len());
    for child in &elem.children {
        match child {
            OoxmlNode::Text(_) => next_children.push(child.clone()),
            OoxmlNode::Element(ce) => {
                if doomed.contains(&ce.id) {
                    changed = true;
                    continue;
                }
                let updated = remove_nodes_by_id(ce, doomed);
                if !Arc::ptr_eq(&updated, ce) {
                    changed = true;
                }
                next_children.push(OoxmlNode::Element(updated));
            }
        }
    }
    if changed {
        elem.with_children(next_children)
    } else {
        Arc::clone(elem)
    }
}

/// Attaches missing `(prefix, ns)` namespace declarations on `elem` when absent from `part.root`.
pub(crate) fn ensure_ns_bindings_if_absent(
    part: &OoxmlPart,
    elem: Arc<OoxmlElement>,
    required: &[(&str, XmlNamespace)],
) -> Arc<OoxmlElement> {
    let root_bindings = part.root.namespace_bindings();
    let mut bindings = elem.namespace_bindings().to_vec();
    let mut changed = false;
    for (prefix, ns) in required {
        let on_root = root_bindings
            .iter()
            .any(|b| b.prefix == *prefix && b.namespace == *ns);
        let on_elem = bindings
            .iter()
            .any(|b| b.prefix == *prefix && b.namespace == *ns);
        if !on_root && !on_elem {
            bindings.push(NamespaceBinding {
                prefix: (*prefix).to_owned(),
                namespace: ns.clone(),
            });
            changed = true;
        }
    }
    if !changed {
        return elem;
    }
    let custom_prefix = elem.meta.as_deref().and_then(|m| m.custom_prefix.clone());
    Arc::new(OoxmlElement {
        id: elem.id,
        kind: elem.kind,
        prefix_tag: elem.prefix_tag,
        namespace: elem.namespace.clone(),
        local_name: Arc::clone(&elem.local_name),
        meta: ElementMeta::from_parts(custom_prefix, Arc::from(bindings)),
        attributes: elem.attributes.clone(),
        children: elem.children.clone(),
    })
}
