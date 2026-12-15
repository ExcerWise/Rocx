#![forbid(unsafe_code)]

//! Layer 1 canonical OOXML document store, OPC package reader/writer,
//! template/style/numbering cascade, and atomic transaction engine.

pub mod barcode;
pub mod bibliography;
pub mod customizations;
pub mod errors;
pub mod field_switches;
pub mod glossary;
pub mod latex_omml;
pub mod mail_merge;
pub mod master_doc;
pub mod mce;
pub mod namespaces;
pub mod opc;
pub mod opc_names;
pub mod ops;
pub mod oracle;
pub mod package;
pub mod package_edit;
pub mod revision_view;
pub mod serialize;
pub mod smartart;
pub mod store;
pub mod styles;
pub mod table_formula;
pub mod templates;
pub mod tree;
pub mod xml;
pub mod xml_util;
pub mod xpath;

pub use barcode::{
    BarcodeSpec, BarcodeVectorGeometry, DEFAULT_BARCODE_HEIGHT_EMU, DEFAULT_BARCODE_WIDTH_EMU,
    DEFAULT_LINEAR_BARCODE_HEIGHT_EMU, DEFAULT_LINEAR_BARCODE_WIDTH_EMU, QrMatrix, ec_level_id_str,
    encode_barcode_vector_geometry, encode_qr_matrix, normalize_hex_rgb, parse_ec_level_str,
    parse_symbology_str, read_barcode_spec, render_barcode_svg, symbology_id_str,
    verify_gf256_rs_syndrome,
};
pub use bibliography::{
    BibAuthor, BibSource, BibSourceType, BibliographyStore, MAX_BIB_AUTHORS, MAX_BIB_FIELD_LEN,
    MAX_BIB_SOURCES, format_bibliography_entry, format_inline_citation,
    read_bibliography_from_package, sort_bibliography_sources, write_bibliography_to_package,
};
pub use customizations::{
    StyleShortcutBinding, import_style_shortcuts_from_template, read_style_shortcuts,
    remove_style_shortcut, rename_style_shortcut, upsert_style_shortcut,
};
pub use errors::{
    PackageInvariantCode, StoreError, StoreRejection, TreeInvariantCode, WarningCollector,
};
pub use field_switches::{
    FieldCaseTransform, FieldDateTime, FieldPreserveFormat, StarNumberFormat,
    StoreGeneralSwitches,
};
pub use glossary::{
    DocPartEntry, DocPartSpec, MAX_GLOSSARY_DOC_PARTS, find_glossary_part_id,
    insert_glossary_doc_part, list_glossary_doc_parts, upsert_glossary_doc_part,
};
pub use latex_omml::{
    LatexError, MAX_LATEX_DEPTH, MAX_LATEX_LEN, MAX_LATEX_NODES, latex_to_omml,
    linear_text_to_omml, omml_to_latex,
};
pub use mail_merge::{
    AddressBlockArgs, GreetingLineArgs, MAX_MAIL_MERGE_CELL_BYTES, MAX_MAIL_MERGE_COLS,
    MAX_MAIL_MERGE_FIELD_MAPS, MAX_MAIL_MERGE_PREVIEW_WINDOW, MAX_MAIL_MERGE_ROWS,
    MAX_MAIL_MERGE_SOURCE_BYTES, MAX_MAIL_MERGE_STR_LEN, MailMergeBatchOptions,
    MailMergeDataSourceKind, MailMergeDataType, MailMergeDataset, MailMergeDestination,
    MailMergeError, MailMergeFieldMapData, MailMergeMainDocType, MailMergeOdso,
    MailMergeRecordArtifact, MailMergeSeparateDocxResult, MailMergeSettings,
    MailMergeSingleDocxResult, MergeFieldArgs, assemble_address_block, assemble_greeting_line,
    eval_mail_merge_compare, format_merge_field_with_affixes,
    materialize_mail_merge_separate_docx, materialize_mail_merge_single_docx,
    parse_address_block_args, parse_greeting_line_args, parse_mergefield_args,
    read_mail_merge_settings, resolve_merge_field_in_record, validate_mail_merge_settings,
    write_mail_merge_settings,
};
pub use master_doc::{
    ConvertedMasterBundle, ConvertedSubDocument, ExpandedSubdocProjection,
    MAX_MASTER_AGGREGATE_BYTES, MAX_MASTER_SUBDOCS, MAX_SUBDOC_TARGET_LEN, MasterSplitSpec,
    MasterSubDocEntry, assemble_master_document, build_master_document_from_splits,
    collapse_expanded_master_package, decode_subdoc_target_to_path, encode_subdoc_target_uri,
    extract_blocks_to_subdocument_package, list_master_subdocs, merge_subdoc_packages,
    merge_subdocs_into_master_with_spans, package_has_subdocs, validate_subdoc_target_path,
};
pub use mce::{
    LogicalChildren, LogicalChildrenIter, MAX_MCE_DEPTH, MAX_MCE_NODES, MceContext,
    MceLogicalItem, MceLogicalNode, MceScope, STANDARD_UNDERSTOOD_NAMESPACES,
    is_alternate_content, select_alternate_content_branch, validate_part_mce,
};
pub use namespaces::{
    A14_NS, A16_NS, ADEC_NS, APP_PROPS_NS, ASVG_NS, BIB_NS, C14_NS, C15_NS, C16R2_NS,
    CHART_DRAWING_NS, CHART_NS, CP_NS,
    CT_PPR_SEQUENCE, CT_RPR_SEQUENCE, CT_RUBYPR_SEQUENCE, CT_SETTINGS_SEQUENCE, CT_STYLE_SEQUENCE,
    CT_STYLES_SEQUENCE,
    CT_TBLPR_SEQUENCE, CT_TBLPREX_SEQUENCE, CT_TBLSTYLEPR_SEQUENCE, CT_TCPR_SEQUENCE,
    CT_TRPR_SEQUENCE, CX_NS, CX1_NS, CX2_NS, CX3_NS, DC_NS, DCMITYPE_NS, DCTERMS_NS, DGM_NS,
    DRAWINGML_NS, DS_NS, DSP_NS,
    LOCKED_CANVAS_NS, MC_NS, OLE_OFFICE_NS, OMML_NS, OPC_CONTENT_TYPES_NS, OPC_RELS_NS,
    OoxmlConformance, PIC_NS, PrefixTag, RELS_NS, ROCX_BARCODE_EXT_URI, ROCX_EXT_NS,
    ROCX_IMAGE_ADJUST_EXT_URI, ROCX_MEDIA_EXT_URI, SHARED_TYPES_NS, STRICT_OOXML_NS_PREFIX,
    STRICT_TO_TRANSITIONAL_NS, TRANSITIONAL_TO_STRICT_NS, VML_NS, VML_WORD_NS, W14_NS,
    W14_RPR_TYPOGRAPHY_SEQUENCE, W15_NS, W16_NS, W16CEX_NS, W16CID_NS, W16DU_NS, W16SDTDH_NS,
    W16SE_NS, WML_NS, WNE_NS, WP_NS, WP14_NS, WP15_NS, WPC_NS, WPG_NS, WPS_NS, XML_NS, XMLNS_NS,
    XSI_NS, XmlNamespace, is_strict_namespace_uri, namespace_uri_for_conformance,
    property_container_sequence, property_order_rank, strict_namespace_uri,
    transitional_namespace_uri,
};
pub use rocx_contracts::{
    EmphasisMark, PrivacyAuditReport, PrivacyScrubOptions, PrivacyScrubReport, RubyAlign, RubySpec,
};

pub use opc::relationships::{REL_TYPE_CHART, REL_TYPE_CHART_EX, REL_TYPE_DIAGRAM_DRAWING};
pub use opc::{
    CONTENT_TYPE_ACTIVEX_BIN, CONTENT_TYPE_ACTIVEX_XML, CONTENT_TYPE_COMMENTS,
    CONTENT_TYPE_COMMENTS_EXTENDED, CONTENT_TYPE_COMMENTS_EXTENSIBLE, CONTENT_TYPE_COMMENTS_IDS,
    CONTENT_TYPE_CORE_PROPERTIES, CONTENT_TYPE_CUSTOM_PROPERTIES, CONTENT_TYPE_CUSTOM_XML_PROPS,
    CONTENT_TYPE_DIAGRAM_COLORS, CONTENT_TYPE_DIAGRAM_DATA, CONTENT_TYPE_DIAGRAM_DRAWING,
    CONTENT_TYPE_DIAGRAM_LAYOUT, CONTENT_TYPE_DIAGRAM_QUICK_STYLE,
    CONTENT_TYPE_DIGITAL_SIGNATURE_CERTIFICATE,
    CONTENT_TYPE_DIGITAL_SIGNATURE_ORIGIN, CONTENT_TYPE_DIGITAL_SIGNATURE_XML,
    CONTENT_TYPE_DOCUMENT_MACRO_MAIN, CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_ENDNOTES,
    CONTENT_TYPE_EXTENDED_PROPERTIES, CONTENT_TYPE_FONT_TABLE, CONTENT_TYPE_FOOTER,
    CONTENT_TYPE_FOOTNOTES, CONTENT_TYPE_GLOSSARY_DOCUMENT, CONTENT_TYPE_HEADER,
    CONTENT_TYPE_KEYMAP_CUSTOMIZATIONS, CONTENT_TYPE_NUMBERING, CONTENT_TYPE_ODTTF,
    CONTENT_TYPE_PEOPLE, CONTENT_TYPE_PRINTER_SETTINGS, CONTENT_TYPE_RELS,
    CONTENT_TYPE_SETTINGS, CONTENT_TYPE_STYLES, CONTENT_TYPE_TEMPLATE_MACRO_MAIN,
    CONTENT_TYPE_TEMPLATE_MAIN, CONTENT_TYPE_THEME, CONTENT_TYPE_TTF, CONTENT_TYPE_VBA_DATA,
    CONTENT_TYPE_VBA_PROJECT, CONTENT_TYPE_WEB_SETTINGS, CONTENT_TYPE_XML, ContentTypeIndex,
    DefaultRecord, ExternalTargetRecord, OverrideRecord, PackageKind,
    REL_TYPE_ACTIVEX_CONTROL_BINARY, REL_TYPE_ATTACHED_TEMPLATE, REL_TYPE_AUDIO, REL_TYPE_COMMENTS,
    REL_TYPE_COMMENTS_EXTENDED, REL_TYPE_COMMENTS_EXTENSIBLE, REL_TYPE_COMMENTS_IDS,
    REL_TYPE_CONTROL, REL_TYPE_CORE_PROPERTIES, REL_TYPE_CUSTOM_PROPERTIES, REL_TYPE_CUSTOM_XML,
    REL_TYPE_CUSTOM_XML_PROPS, REL_TYPE_DIAGRAM_COLORS, REL_TYPE_DIAGRAM_DATA,
    REL_TYPE_DIAGRAM_LAYOUT, REL_TYPE_DIAGRAM_QUICK_STYLE, REL_TYPE_DIGITAL_SIGNATURE,
    REL_TYPE_DIGITAL_SIGNATURE_CERTIFICATE, REL_TYPE_DIGITAL_SIGNATURE_ORIGIN, REL_TYPE_ENDNOTES,
    REL_TYPE_EXTENDED_PROPERTIES, REL_TYPE_FONT, REL_TYPE_FONT_TABLE, REL_TYPE_FOOTER,
    REL_TYPE_FOOTNOTES, REL_TYPE_GLOSSARY_DOCUMENT, REL_TYPE_HEADER, REL_TYPE_HYPERLINK,
    REL_TYPE_IMAGE, REL_TYPE_KEYMAP_CUSTOMIZATIONS, REL_TYPE_MEDIA, REL_TYPE_NUMBERING,
    REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_OLE_OBJECT, REL_TYPE_PACKAGE, REL_TYPE_PEOPLE,
    REL_TYPE_PRINTER_SETTINGS, REL_TYPE_SETTINGS, REL_TYPE_STYLES, REL_TYPE_SUBDOCUMENT,
    REL_TYPE_THEME, REL_TYPE_VBA_DATA, REL_TYPE_VBA_PROJECT, REL_TYPE_VBA_PROJECT_SIGNATURE,
    REL_TYPE_VIDEO, REL_TYPE_WEB_SETTINGS, RawZipEntry, RawZipPackage, Relationship,
    RelationshipSet, TRANSITIONAL_TO_STRICT_REL,
    TargetMode, is_modeled_xml_content_type, is_modeled_xml_part, is_ole2_compound_binary,
    is_payload_relationship_type, is_strict_relationship_type, parse_content_types,
    parse_package_relationships, parse_package_relationships_with_conformance, parse_relationships,
    read_zip_bounded, strict_relationship_type, transitional_relationship_type,
    write_zip_deterministic,
};
pub use opc_names::{
    normalize_part_name, part_name_key, rels_owner_of, rels_part_for, resolve_internal_target,
};
pub use ops::{
    AppPropertiesSummary, ChartAxisBoundsUpdate, ChartAxisSummary, ChartAxisTarget, ChartLegendPos,
    ChartPlotKind, ChartSeriesSummary, ChartSeriesUpdate, ChartSummary, ContentControlSummary,
    DECORATIVE_EXT_URI,
    EXECUTABLE_BLOCKLIST_EXTENSIONS, EmbeddedMediaSpec, EmbeddedObjectKind, EmbeddedObjectSummary,
    EmbeddedObjectUpdateSpec, HeaderFooterSlotSummary, INERT_OLE_ALLOWLIST_EXTENSIONS,
    MAX_EMBEDDED_OBJECT_BYTES, MEDIA_ALLOWLIST_EXTENSIONS, MediaPosterImage, SdtFormProps,
    SectionHeaderFooterSummary, apply_scrub_privacy_metadata, apply_sdt_op_with_signature_provider,
    audit_privacy_metadata, authorize_signature_control_kind, authorize_signature_sdt_provider,
    default_prog_id_for_ext, extract_citation_tag, extract_embedded_object_bytes,
    extract_embedded_object_bytes_in_part, field_switch_takes_value, first_field_positional_arg,
    format_byte_size_label, has_executable_magic_bytes, inline_sdt_at_utf16,
    inline_sdt_start_utf16, is_bibliography_sdt_updatable, is_field_updatable,
    is_form_eligible_sdt, is_index_sdt_updatable, is_inline_unit_atom, is_non_content_block_marker,
    is_table_formula_updatable, is_toc_sdt_updatable, list_document_content_controls,
    list_embedded_objects, parse_sdt_form_props, read_app_properties_summary, read_chart_summary,
    read_core_language,
    read_core_properties, read_custom_properties, read_default_tab_stop_twips,
    read_doc_variables, read_drawing_decorative,
    read_drop_cap_spec, read_embedded_object_summary, read_first_section_page_number_start,
    read_hyphenation_settings, read_paragraph_composer, read_rpr_opentype, read_rpr_variations,
    read_section_hf_state, read_section_line_numbering, read_web_settings,
    recompute_app_properties, reject_if_signature_control_kind, safe_svg_label,
    sanitize_online_media_url, scrub_image_metadata_bytes, section_anchor_paragraph,
    set_doc_variable, sync_sdts_from_custom_xml, update_custom_xml_node_and_sync,
    validate_form_field_value, validate_media_filename_and_bytes, validate_ole_filename_and_bytes,
    WebDivSpec, WebSettingsSpec, write_web_settings,
};
pub use oracle::{
    CanonicalTreeDiff, DEFAULT_TREE_DIFF_BUDGET, DigestDifference, ParagraphDigest, SemanticDigest,
    StoryDigest, TreeDiffReach, canonical_ooxml_fingerprint, canonical_ooxml_hash,
    canonical_tree_diff, diff_semantic_digests, semantic_digest,
};
pub use package::{OoxmlPackage, collect_document_font_families};
pub use package_edit::{
    EmbeddedFontAsset, EmbeddedFontSlot, SettingsEditOutcome, add_relationship, ensure_part,
    ensure_raw_part, ensure_settings_part, ensure_styles_part, has_vba_macros, list_activex_parts,
    remove_part, remove_relationship, set_main_document_content_type, settings_part_id,
    strip_vba_macros, styles_part_id, upsert_settings_element, validate_package_invariants,
    write_embedded_fonts_to_package,
};
pub use revision_view::{
    CommentListKind, CommentListMarker, CommentMention, CommentReaction, CommentRichParagraph,
    CommentRichSpan, CommentRunStyle, CommentSummary, CommentTaskState, DocumentProtection,
    DocumentProtectionEdit, MarkupParagraphProjection, MarkupProjectedSpan,
    TableCellMarkupProjection, TrackingSettings, allocate_next_revision_id,
    allocate_unique_para_id, is_section_forms_protected, list_comments,
    paragraph_has_revision_markup, paragraph_touches_revision_span, project_final_paragraph_text,
    project_paragraph_for_markup_mode, project_table_cell_for_markup_mode,
    read_document_protection, read_document_protection_password,
    read_document_protection_password_from_element, read_document_protection_with_verifier,
    read_section_form_protection, read_tracking_settings, read_write_protection_password,
    verify_document_protection_password, verify_write_protection_password,
};
pub use serialize::{
    normalize_iso8601_datetime, serialize_ooxml_element, serialize_ooxml_element_with_conformance,
    serialize_ooxml_part, serialize_ooxml_part_with_conformance,
};
pub use smartart::{
    MAX_SMARTART_DEPTH, MAX_SMARTART_LABEL_CHARS, MAX_SMARTART_NODES, SmartArtNode,
    SmartArtNodeRole, SmartArtSpec, find_diagram_data_part, find_diagram_drawing_part,
    is_diagram_drawing_invalidated, read_smartart_spec,
};
pub use store::{
    ACCEPTED_PARAGRAPH_PROPERTIES, ACCEPTED_RUN_PROPERTIES, ADDITIVE_RUN_PROPERTIES,
    BorderEdgeName, BorderEdgeWrite, CaptionPosition, CompiledIndexParagraph,
    CompressedImageTarget, ContentControlKind, ContentControlListItem, ContentControlLock,
    ContentControlValue, DEFAULT_HISTORY_LIMIT, DEFAULT_MAX_EDITABLE_STORY_PARTS,
    DrawingAnchorSpec, DrawingCrop, DrawingPositionSpec, DrawingWrap, DrawingWrapText,
    EquationInput, HeaderFooterKind, HeaderFooterType, HistoryEntry, HistoryGroup, HorizontalAlign,
    HorizontalPlacement, HorizontalRelativeFrom, ImpactClass, IndexEntrySpec,
    LegacyFormFieldKind, LegacyFormFieldSpec, LifecycleOp, ListKind, MAX_LINKED_TEXTBOX_CHAIN,
    MAX_SECTION_COLUMNS, ModelChange, MultilevelListLevelSpec,
    MultilevelListSpec, NoteKind, NoteNumberFormat, NotePosition, NoteRestartRule,
    NumberingDefinitionSummary, OoxmlProperty, PageBordersDisplay, PageBordersOffset,
    PageBordersSpec, PageBordersZOrder, PageFieldKind, PageOrientation, SectionBreakType,
    SectionColumnEntry, SectionColumnsSpec, SectionPageSetupSpec, SectionVerticalAlign,
    SelectionMark, ShapeInsertSpec, ShapeSummary, ShapeTextInsets, ShapeUpdateSpec,
    ShapeVerticalAnchor, StoryScope, TabAlignment, TabLeader, TabStopWrite, TableAlignment,
    TableBorderEdge, TableBorderWrite, TableCellHorizontalAlignment, TableCellMarginsSpec,
    TableCellVerticalAlignment, TableFloatingPositionSpec, TableLookSpec, TableRowHeightRule,
    TableSortKey, TableSortSpec, TableWidthUnit, ThemeColorSchemeSpec, ThemeFontSchemeSpec,
    TocEntry, TrackedTableCellPropertiesSpec, TrackedTablePropertiesSpec,
    TrackedTableRowPropertiesSpec, TransactionContext, TransactionOptions, TransactionOrigin,
    TreeDocOp, TreeDocumentStore, TreePackageStore, VerticalAlign, VerticalPlacement,
    VerticalRelativeFrom, WatermarkSpec, is_drawing_editable, is_paragraph_forms_protected,
    list_numbering_definitions, read_drawing_effects, read_shape_summary, scrub_privacy_metadata,
};
pub use styles::{
    LatentStyleException, LatentStylesSpec, MAX_STYLE_CHAIN_DEPTH, StyleDefinition,
    StyleImportReport, StyleKind, StyleNumPr, StyleOp, StylePatch, TableStyleConditional,
    TableStylePatch, TableStyleRegion, get_style, import_styles_from_template, list_styles,
    read_latent_styles, remove_latent_style_exception, resolve_style_chain,
    upsert_latent_style_exception, validate_frame_pr_property, write_latent_styles,
};
pub use table_formula::{
    FormulaError, TableFormulaGrid, collect_formula_fields_in_cell, evaluate_table_cell_formula,
    extract_formula_picture, extract_table_formula_grid, format_formula_number,
    is_allowed_formula_instruction, strip_formula_picture,
};
pub use templates::{
    AttachedTemplateStatus, GALLERY_LANGUAGE_TAGS, GalleryTemplateId, GalleryTemplateSpec,
    PAPER_FORMATS, PaperFormatSpec, TemplateApplyOptions, TemplateUpdateOutcome, TemplatesConfig,
    apply_attached_template_on_open, apply_template_package_with_options,
    apply_template_styles_and_page_setup, build_gallery_template_dotx,
    build_gallery_template_dotx_bytes, convert_to_macro_template, convert_to_template,
    default_page_size_twips_for_lang,
    default_paper_format_id_for_lang, default_templates_dir, detect_paper_format_id,
    embedded_default_normal_dotx, embedded_default_normal_dotx_for_lang,
    gallery_template_metadata_by_filename, gallery_templates_for_lang, inspect_attached_template,
    load_or_default_normal_template, load_or_default_normal_template_for_lang,
    new_document_from_template, normalize_gallery_lang_folder, open_template_for_editing,
    paper_format_by_id,
};
pub use tree::{
    ElementMeta, NodeIdAllocator, NodeKind, NodeLocation, OoxmlAttribute, OoxmlAttributeKind,
    OoxmlElement, OoxmlNode, OoxmlPart, OoxmlText, PartIndex, build_ooxml_part, validate_part,
    validate_part_delta,
};
pub use xml::{NamespaceBinding, RawXmlAttr, RawXmlElement, RawXmlNode, read_xml_bounded};
pub use xml_util::{
    escape_xml, escape_xml_attr, is_valid_xml_text, is_xml_ncname, parse_f64_bytes,
    parse_i32_bytes, parse_i64_bytes,
};
pub use xpath::{
    DataBindingSpec, MAX_XPATH_BYTES, MAX_XPATH_STEPS, MAX_XPATH_VISITED_NODES, XPathAxis,
    XPathError, XPathExpr, XPathNodeTest, XPathPredicate, XPathStep, XPathTarget,
    evaluate_xpath_read, evaluate_xpath_targets, evaluate_xpath_write, normalize_store_item_id,
    parse_data_binding, parse_prefix_mappings, parse_xpath, resolve_custom_xml_parts,
};

#[cfg(test)]
mod tests {
    use rocx_contracts::{PartId, ResourceLimits};

    use crate::namespaces::{
        DGM_NS, DSP_NS, OLE_OFFICE_NS, ROCX_BARCODE_EXT_URI, ROCX_IMAGE_ADJUST_EXT_URI, WML_NS,
        XmlNamespace,
    };
    use crate::{
        NodeKind, OoxmlNode, REL_TYPE_AUDIO, REL_TYPE_DIAGRAM_COLORS, REL_TYPE_DIAGRAM_DATA,
        REL_TYPE_DIAGRAM_LAYOUT, REL_TYPE_DIAGRAM_QUICK_STYLE, REL_TYPE_MEDIA, REL_TYPE_OLE_OBJECT,
        REL_TYPE_PACKAGE, REL_TYPE_VIDEO, WarningCollector, build_ooxml_part,
        is_payload_relationship_type, read_xml_bounded, validate_part,
    };

    fn assert_m18_namespaces_and_relationships() {
        assert!(std::mem::size_of::<XmlNamespace>() <= 16);
        assert_eq!(
            DGM_NS,
            "http://schemas.openxmlformats.org/drawingml/2006/diagram"
        );
        assert_eq!(
            DSP_NS,
            "http://schemas.microsoft.com/office/drawing/2008/diagram"
        );
        assert_eq!(OLE_OFFICE_NS, "urn:schemas-microsoft-com:office:office");
        assert_eq!(
            ROCX_IMAGE_ADJUST_EXT_URI,
            "{8F4E6C1A-9E3B-4A7C-9D1E-5B2A7F8C1018}"
        );
        assert_eq!(
            ROCX_BARCODE_EXT_URI,
            "{9C3D1B2E-7A4F-4E91-8D2B-4A6C9E0F1802}"
        );

        assert_eq!(
            REL_TYPE_DIAGRAM_DATA,
            "http://schemas.openxmlformats.org/officeDocument/2006/relationships/diagramData"
        );
        assert_eq!(
            REL_TYPE_DIAGRAM_LAYOUT,
            "http://schemas.openxmlformats.org/officeDocument/2006/relationships/diagramLayout"
        );
        assert_eq!(
            REL_TYPE_DIAGRAM_COLORS,
            "http://schemas.openxmlformats.org/officeDocument/2006/relationships/diagramColors"
        );
        assert_eq!(
            REL_TYPE_DIAGRAM_QUICK_STYLE,
            "http://schemas.openxmlformats.org/officeDocument/2006/relationships/diagramQuickStyle"
        );
        assert_eq!(
            REL_TYPE_OLE_OBJECT,
            "http://schemas.openxmlformats.org/officeDocument/2006/relationships/oleObject"
        );
        assert_eq!(
            REL_TYPE_PACKAGE,
            "http://schemas.openxmlformats.org/officeDocument/2006/relationships/package"
        );
        assert_eq!(
            REL_TYPE_AUDIO,
            "http://schemas.openxmlformats.org/officeDocument/2006/relationships/audio"
        );
        assert_eq!(
            REL_TYPE_VIDEO,
            "http://schemas.openxmlformats.org/officeDocument/2006/relationships/video"
        );
        assert_eq!(
            REL_TYPE_MEDIA,
            "http://schemas.microsoft.com/office/2007/relationships/media"
        );
        assert!(is_payload_relationship_type(REL_TYPE_OLE_OBJECT));
        assert!(is_payload_relationship_type(REL_TYPE_PACKAGE));
        assert!(is_payload_relationship_type(REL_TYPE_AUDIO));
        assert!(is_payload_relationship_type(REL_TYPE_VIDEO));
        assert!(is_payload_relationship_type(REL_TYPE_MEDIA));
    }

    fn assert_m18_node_classification() {
        assert_eq!(NodeKind::ALL_TYPED.len(), 100);
        assert_eq!(NodeKind::Generic as u8, 100);

        let xml = format!(
            r#"<w:document xmlns:w="{WML_NS}" xmlns:v="urn:schemas-microsoft-com:vml" xmlns:o="{OLE_OFFICE_NS}">
              <w:body>
                <w:p>
                  <w:r>
                    <w:object w:dxaOrig="1440" w:dyaOrig="1440">
                      <v:shape id="_x0000_i1025" style="width:72pt;height:72pt"/>
                      <o:OLEObject Type="Embed" ProgID="Package"/>
                    </w:object>
                  </w:r>
                </w:p>
                <w:p><w:object/></w:p>
                <w:sdt>
                  <w:sdtPr><w:picture/></w:sdtPr>
                  <w:sdtContent><w:p/></w:sdtContent>
                </w:sdt>
                <w:p><w:picture/></w:p>
              </w:body>
            </w:document>"#
        );
        let raw = read_xml_bounded(xml.as_bytes(), &ResourceLimits::DEFAULT).expect("parse xml");
        let mut warnings = WarningCollector::new(100);
        let part = build_ooxml_part(
            PartId::new("word/document.xml").unwrap(),
            "application/xml",
            &raw,
            &mut warnings,
        )
        .expect("build part");
        validate_part(&part).expect("part valid");

        let body = part.root.children[0].as_element().expect("body");
        let p_obj = body.children[0].as_element().expect("p_obj");
        assert_eq!(p_obj.kind, NodeKind::Paragraph);
        let r_obj = p_obj.children[0].as_element().expect("r_obj");
        assert_eq!(r_obj.kind, NodeKind::Run);
        let obj = r_obj.children[0].as_element().expect("w:object");
        assert_eq!(obj.kind, NodeKind::EmbeddedObject);

        let p_stray_obj = body.children[1].as_element().expect("p_stray_obj");
        assert_eq!(p_stray_obj.kind, NodeKind::Paragraph);
        assert_eq!(p_stray_obj.children[0].kind(), Some(NodeKind::Generic));

        let sdt = body.children[2].as_element().expect("sdt");
        assert_eq!(sdt.kind, NodeKind::ContentControl);
        let sdt_pr = sdt.children[0].as_element().expect("sdtPr");
        assert_eq!(sdt_pr.kind, NodeKind::ContentControlProperties);
        let sdt_pic = sdt_pr.children[0].as_element().expect("w:picture");
        assert_eq!(sdt_pic.kind, NodeKind::ContentControlPicture);

        let p_stray_pic = body.children[3].as_element().expect("p_stray_pic");
        assert_eq!(p_stray_pic.kind, NodeKind::Paragraph);
        assert_eq!(p_stray_pic.children[0].kind(), Some(NodeKind::Generic));
        let _ = OoxmlNode::Element(part.root);
    }

    fn assert_m18_negative_classification_gates() {
        let xml = format!(
            r#"<w:document xmlns:w="{WML_NS}">
              <w:body>
                <w:p><w:r><w:object w:val="bad"/></w:r></w:p>
                <w:p><w:r><w:object><w:p/></w:object></w:r></w:p>
                <w:sdt>
                  <w:sdtPr><w:picture><w:p/></w:picture></w:sdtPr>
                  <w:sdtContent><w:p/></w:sdtContent>
                </w:sdt>
                <w:sdt>
                  <w:sdtPr><w:text/><w:picture/></w:sdtPr>
                  <w:sdtContent><w:p/></w:sdtContent>
                </w:sdt>
              </w:body>
            </w:document>"#
        );
        let raw = read_xml_bounded(xml.as_bytes(), &ResourceLimits::DEFAULT).expect("parse xml");
        let mut warnings = WarningCollector::new(100);
        let part = build_ooxml_part(
            PartId::new("word/document.xml").unwrap(),
            "application/xml",
            &raw,
            &mut warnings,
        )
        .expect("build part");
        validate_part(&part).expect("part valid");

        let body = part.root.children[0].as_element().expect("body");

        let r_bad_attr = body.children[0].as_element().unwrap().children[0]
            .as_element()
            .unwrap();
        assert_eq!(r_bad_attr.kind, NodeKind::Run);
        assert_eq!(r_bad_attr.children[0].kind(), Some(NodeKind::Generic));

        let r_bad_child = body.children[1].as_element().unwrap().children[0]
            .as_element()
            .unwrap();
        assert_eq!(r_bad_child.kind, NodeKind::Run);
        assert_eq!(r_bad_child.children[0].kind(), Some(NodeKind::Generic));

        let sdt_nonempty_pic_pr = body.children[2].as_element().unwrap().children[0]
            .as_element()
            .unwrap();
        assert_eq!(sdt_nonempty_pic_pr.kind, NodeKind::ContentControlProperties);
        assert_eq!(
            sdt_nonempty_pic_pr.children[0].kind(),
            Some(NodeKind::Generic)
        );

        let sdt_dup_type = body.children[3].as_element().unwrap();
        assert_eq!(sdt_dup_type.kind, NodeKind::ContentControl);
        let sdt_dup_pr = sdt_dup_type.children[0].as_element().unwrap();
        assert_eq!(sdt_dup_pr.kind, NodeKind::Generic);
    }

    #[test]
    fn m18_namespaces_relationships_and_node_classification() {
        assert_m18_namespaces_and_relationships();
        assert_m18_node_classification();
        assert_m18_negative_classification_gates();
    }
}
