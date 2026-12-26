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
    ScannedZoteroBibliography, ScannedZoteroCitation, TocEntry, extract_citation_tag,
    field_switch_takes_value, find_zotero_citation_at_cursor, first_field_positional_arg,
    format_zotero_bibl_instruction, format_zotero_citation_instruction,
    is_allowed_zotero_addin_instruction, is_bibliography_sdt_updatable, is_field_updatable,
    is_index_sdt_updatable, is_table_formula_updatable, is_toc_sdt_updatable,
    parse_zotero_bibl_instruction, parse_zotero_citation_instruction, read_doc_variables,
    scan_zotero_bibliographies, scan_zotero_citations, set_doc_variable,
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
    recompute_app_properties, recompute_app_properties_with_word_count, write_web_settings,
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
    apply_scrub_privacy_metadata, audit_privacy_metadata, core_part_has_privacy_metadata,
    scrub_image_metadata_bytes,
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

mod property_types;
pub use self::property_types::{
    BorderEdgeName, BorderEdgeWrite, ImpactClass, ListKind, OoxmlProperty, PageOrientation,
    SectionBreakType, TabAlignment, TabLeader, TabStopWrite,
};

mod tree_operation;
pub use self::tree_operation::TreeDocOp;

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

mod tree_op_signature;

pub(crate) use self::tree_op_signature::{
    ancestor_sdt_lock, apply_tree_op_with_signature_provider, clone_ppr_without_sect_pr,
    clone_subtree_fresh_ids, collect_subtree_ids, commit_part_to_package,
    ensure_ns_bindings_if_absent, find_ppr, find_rpr, has_revision_ancestor, is_ppr, is_rpr,
    ppr_has_revision_markup, remove_nodes_by_id, replace_element_in_part, sdt_own_lock_state,
    subtree_has_locked_sdt, subtree_has_revision_markup, validate_ncname, validate_non_empty_xml,
};
pub use self::tree_op_signature::{find_element_in_part, find_element_indexed};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct SdtLockState {
    pub wrapper_locked: bool,
    pub content_locked: bool,
    pub data_bound: bool,
}
