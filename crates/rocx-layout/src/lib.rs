#![forbid(unsafe_code)]

//! Layer 2 Word-faithful layout foundations: compatibility rules, theme catalog,
//! style cascade, and numbering resolution.

use rocx_contracts::EngineError;
use thiserror::Error;

pub mod cascade;
pub(crate) mod chart;
pub(crate) mod chart_3d;
pub(crate) mod chart_ex;
pub mod compat;
pub mod composer;
pub mod drawing;
pub(crate) mod ea_ornaments;
pub mod field_eq;
pub mod field_switches;
pub mod field_toa;
pub mod fields;
pub mod header_footer;
pub mod incremental;
mod inkml;
pub mod limits;
pub mod line_break;
pub mod model;
pub mod notes;
pub mod numbering;
pub mod omml;
pub mod query;
pub mod section;
pub(crate) mod shape_geom;
pub mod smartart;
pub mod table;
pub mod text_effects;
pub mod theme;
pub(crate) mod theme_fmt;
pub(crate) mod vml;
pub mod walker;

pub use cascade::{
    DropCapLayoutSpec, HighlightColor, LineSpacing, LineSpacingRule, ParagraphAlignment,
    ParagraphTextAlignment, ResolvedBorderEdge, ResolvedParagraphBorders, ResolvedParagraphStyle,
    ResolvedRunStyle, ResolvedTabStop, RunStyleExtras, StyleCascade, TabStopAlignment,
    TabStopLeader, TableCellStyleContext, TableLookFlags, UnderlineStyle, VerticalAlign,
    build_language_short_badges, normalize_bcp47_tag, resolve_document_main_language,
};
pub use compat::{CompatibilityModeClass, CompatibilityProfile, CompatibilityRule, SettingState};
pub use drawing::{
    CropRectFraction, MediaProbeMap, ProbedMediaInfo, ProbedSvg, fit_image_size_to_bounds_pt,
    is_jxl_signature, probe_image_natural_size_pt, probe_raster_dimensions, probe_raster_dpi,
    probe_svg_dimensions,
};
pub use fields::{
    CollectedTaEntry, CollectedTaField, CompiledIndexEntry, CompiledIndexGroup,
    CompiledIndexPageRef, CompiledToaEntry, CompiledToaGroup, EqNode, FieldCaseTransform,
    FieldDateTime, FieldKind, FieldPreserveFormat, FieldSettlementState, GeneralFieldSwitches,
    IndexSpec, MailMergePreviewData, PackageMetadata, ToaSpec, TocSpec,
    build_alphabetical_index_entries,
    build_toa_entries, format_index_paragraphs, parse_index_spec, parse_toa_spec, parse_toc_spec,
};
pub use incremental::{
    IncrementalLayoutCache, IncrementalLayoutStats, layout_document_incremental,
};
pub use limits::{
    MAX_BOOKMARK_TEXT_BYTES, MAX_BORDER_SPACE_PT, MAX_BORDER_WIDTH_PT, MAX_DRAWING_EXTENT_PT,
    MAX_FIELD_EXPANSION_DEPTH, MAX_IMAGE_ALLOC_BYTES, MAX_IMAGE_BYTES, MAX_IMAGE_DIMENSION_PX,
    MAX_INK_POINTS, MAX_INK_STROKES, MAX_INK_XML_BYTES, MAX_INK_XML_NODES,
    MAX_LAYOUT_PAGES, MAX_LEVEL_INDENT_PT, MAX_LINKED_TEXTBOX_CHAIN, MAX_LIST_VALUE,
    MAX_LVL_OVERRIDES, MAX_LVL_TEXT_LENGTH, MAX_MARKER_TEXT_LENGTH, MAX_MATH_DEPTH, MAX_MATH_NODES,
    MAX_NUM_STYLE_LINK_HOPS, MAX_NUMBERING_DEFINITIONS, MAX_PARAGRAPH_LINES,
    MAX_PARAGRAPH_REF_OUTPUT_BYTES, MAX_PARAGRAPH_SPACING_PT, MAX_RASTER_PIXELS,
    MAX_SECTION_COLUMNS,
    MAX_SHAPE_POINTS, MAX_SHAPE_TEXTBOX_DEPTH, MAX_STYLE_DEFINITIONS, MAX_STYLE_ID_LEN,
    MAX_SVG_BYTES, MAX_SVG_XML_NODES, MAX_TABLE_DEPTH, MAX_TABS_PER_LINE, MAX_THEME_SEARCH_NODES,
};
pub use line_break::{
    LayoutOptions, MAX_VIEWPORT_WIDTH_PT, MIN_VIEWPORT_WIDTH_PT, ParagraphProofRun,
    collect_settled_field_values, extract_paragraph_proof_runs, layout_document_full,
    quantize_viewport_width_pt, strip_caption_label_and_number,
};
pub use model::{
    AnchorPlacement, AttachmentCardKind, BlockBox, BookmarkPageLocation, BorderBox, BorderEdgeKind,
    CollectedCaptionEntry, CollectedIndexEntry, CollectedTocEntry, CommentBalloonBox,
    DocumentLayout, DrawingBox, DrawingStyleExtras,
    FormattingMarkBox, FormattingMarkKind, GlyphPositionSlot, GradientStop, HeaderFooterBox,
    HeaderFooterRole, InkStroke, InlineAttachmentCard, InlineSpacerBox, InlineSpacerKind, LineBox,
    ListMarkerImage, MathLayoutBox, PageBackground, PageCommentAnchor, PageLayout, ParagraphBox,
    PositionedCommentHighlight, PositionedLanguageSpan, PositionedLineNumber, PositionedProofSpan,
    PositionedRun, PositionedRunExtras, PositionedRunKind, RubyLayoutBox, SdtControlBox,
    SectionColumnBox, ShadingBox,
    ShadingKind, ShadingPattern, ShadingPatternSpec, ShapeFill, SubDocumentBox, TabLeaderBox,
    TableBox, TableCellBox, TableRowBox, VmlBackgroundFill, WatermarkBox,
};
pub use text_effects::{
    BevelPreset3d, CameraPreset3d, EffectRectAlign, LegacyTextEffects, LightRig3d,
    MaterialPreset3d, ShapeEffectsSpec, TextBevelSpec, TextEffectsSpec, TextFillEffect,
    TextGlowEffect, TextOutlineCap, TextOutlineCompound, TextOutlineDash, TextOutlineEffect,
    TextOutlineFill, TextOutlineJoin, TextProps3dEffect, TextReflectionEffect, TextScene3dEffect,
    TextShadowEffect, TextWarpPreset, TextWarpSpec,
};
pub use shape_geom::{ShapePathFillMode, ShapeSubpath};
pub use rocx_contracts::{
    CombineBrackets, EastAsianLayoutSpec, EmphasisMark, FitTextSpec, RubyAlign,
};
pub use numbering::{
    LegacyNumberingSpec, ListMarkerAlign, MultiLevelType, NumberFormat, NumberingCounterSnapshot,
    NumberingLevel, NumberingLevelIndent, NumberingResolver, NumberingSuffix, ResolvedListItem,
    ResolvedPicBullet,
};
pub use query::{
    CaretPosition, CaretRect, HitTargetKind, HitTestResult, HitTestScope, SelectionRect, caret_at,
    hit_test, selection_rects,
};
pub use section::{SectionContentBoundsPt, resolve_section_content_size_pt};
pub use smartart::{DiagramShapeBox, DiagramShapeImage};
pub use theme::{RgbColor, ThemeCatalog, ThemeColorSlot, ThemeFonts, apply_theme_tint_shade};
pub use walker::{
    MarkupCatalog, MarkupWalkOptions, ParaChangeMarker, ParaCommentSpan, SdtKind, StoryBlock,
    StoryParagraph, StoryTable, WalkedParagraph, walk_paragraph_inlines,
    walk_paragraph_inlines_for_mode, walk_paragraph_inlines_for_story, walk_story_blocks,
    walk_story_blocks_for_mode, walk_story_blocks_with_package_for_mode,
    walk_story_blocks_with_scope_for_mode, walk_table_cell_blocks_for_mode,
    walk_table_cell_blocks_with_scope_for_mode,
};

/// Errors produced by layout resolution and pagination passes.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum LayoutError {
    /// Error lifted from Layer 0 contract validation or security boundaries.
    #[error(transparent)]
    Contract(#[from] EngineError),
    /// Layout resource limit exceeded (`MAX_LAYOUT_PAGES`, `MAX_TABLE_DEPTH`, etc.).
    #[error("layout resource limit exceeded: {0}")]
    ResourceLimitExceeded(String),
    /// Malformed or cyclic style / numbering definition.
    #[error("invalid layout definition: {0}")]
    InvalidDefinition(String),
}

impl From<LayoutError> for EngineError {
    fn from(err: LayoutError) -> Self {
        match err {
            LayoutError::Contract(inner) => inner,
            LayoutError::ResourceLimitExceeded(msg) => Self::ResourceLimitExceeded(msg),
            LayoutError::InvalidDefinition(msg) => Self::InvalidIdentifier(msg),
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use rocx_contracts::ResourceLimits;
    use rocx_store::{
        CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_NUMBERING, CONTENT_TYPE_RELS,
        CONTENT_TYPE_SETTINGS, CONTENT_TYPE_STYLES, CONTENT_TYPE_THEME, OPC_CONTENT_TYPES_NS,
        OPC_RELS_NS, OoxmlPackage, REL_TYPE_NUMBERING, REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_SETTINGS,
        REL_TYPE_STYLES, REL_TYPE_THEME, WML_NS, write_zip_deterministic,
    };

    use crate::{
        CompatibilityModeClass, CompatibilityProfile, CompatibilityRule, NumberingResolver,
        NumberingSuffix, RgbColor, SettingState, StyleCascade, TableCellStyleContext,
        TableLookFlags, ThemeCatalog, apply_theme_tint_shade,
    };

    pub(crate) struct ExtraTestPart<'a> {
        pub(crate) part_path: &'a str,
        pub(crate) content_type: &'a str,
        pub(crate) rel_id: &'a str,
        pub(crate) rel_type: &'a str,
        pub(crate) target: &'a str,
        pub(crate) xml: &'a str,
    }

    pub(crate) fn build_test_pkg(
        doc_xml: &str,
        styles_xml: &str,
        settings_xml: &str,
        theme_xml: Option<&str>,
        numbering_xml: Option<&str>,
    ) -> OoxmlPackage {
        build_test_pkg_extra(
            doc_xml,
            styles_xml,
            settings_xml,
            theme_xml,
            numbering_xml,
            &[],
        )
    }

    pub(crate) fn build_test_pkg_extra(
        doc_xml: &str,
        styles_xml: &str,
        settings_xml: &str,
        theme_xml: Option<&str>,
        numbering_xml: Option<&str>,
        extras: &[ExtraTestPart<'_>],
    ) -> OoxmlPackage {
        let mut ct = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/>"#
        );
        let mut doc_rels = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/>"#
        );
        let mut extra_entries: Vec<(String, Vec<u8>)> = Vec::new();
        if let Some(theme) = theme_xml {
            ct.push_str(&format!(
                r#"<Override PartName="/word/theme/theme1.xml" ContentType="{CONTENT_TYPE_THEME}"/>"#
            ));
            doc_rels.push_str(&format!(
                r#"<Relationship Id="rId3" Type="{REL_TYPE_THEME}" Target="theme/theme1.xml"/>"#
            ));
            extra_entries.push((
                "word/theme/theme1.xml".to_owned(),
                theme.as_bytes().to_vec(),
            ));
        }
        if let Some(numbering) = numbering_xml {
            ct.push_str(&format!(
                r#"<Override PartName="/word/numbering.xml" ContentType="{CONTENT_TYPE_NUMBERING}"/>"#
            ));
            doc_rels.push_str(&format!(
                r#"<Relationship Id="rId4" Type="{REL_TYPE_NUMBERING}" Target="numbering.xml"/>"#
            ));
            extra_entries.push((
                "word/numbering.xml".to_owned(),
                numbering.as_bytes().to_vec(),
            ));
        }
        for part in extras {
            ct.push_str(&format!(
                r#"<Override PartName="/{}" ContentType="{}"/>"#,
                part.part_path, part.content_type
            ));
            doc_rels.push_str(&format!(
                r#"<Relationship Id="{}" Type="{}" Target="{}"/>"#,
                part.rel_id, part.rel_type, part.target
            ));
            extra_entries.push((part.part_path.to_owned(), part.xml.as_bytes().to_vec()));
        }
        ct.push_str("</Types>");
        doc_rels.push_str("</Relationships>");

        let root_rels = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
        );

        let mut entries: Vec<(String, Vec<u8>)> = vec![
            ("[Content_Types].xml".to_owned(), ct.into_bytes()),
            ("_rels/.rels".to_owned(), root_rels.into_bytes()),
            (
                "word/_rels/document.xml.rels".to_owned(),
                doc_rels.into_bytes(),
            ),
            ("word/document.xml".to_owned(), doc_xml.as_bytes().to_vec()),
            ("word/styles.xml".to_owned(), styles_xml.as_bytes().to_vec()),
            (
                "word/settings.xml".to_owned(),
                settings_xml.as_bytes().to_vec(),
            ),
        ];
        entries.extend(extra_entries);
        let borrowed: Vec<(String, &[u8])> = entries
            .iter()
            .map(|(k, v)| (k.clone(), v.as_slice()))
            .collect();
        let zip = write_zip_deterministic(&borrowed).expect("zip");
        OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT)
            .expect("open test docx")
            .0
    }

    #[test]
    fn compat_rules_classify_legacy_modern_and_ambiguous_settings() {
        let word_uri = "http://schemas.microsoft.com/office/word";
        let min_doc =
            format!(r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p/></w:body></w:document>"#);
        let min_styles = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);

        let settings_15 = format!(
            r#"<w:settings xmlns:w="{WML_NS}"><w:compat><w:splitPgBreakAndParaMark/><w:compatSetting w:name="compatibilityMode" w:uri="{word_uri}" w:val="15"/></w:compat></w:settings>"#
        );
        let pkg_15 = build_test_pkg(&min_doc, &min_styles, &settings_15, None, None);
        let prof_15 = CompatibilityProfile::from_package(&pkg_15);
        assert_eq!(prof_15.mode_class(), CompatibilityModeClass::Modern);
        assert!(prof_15.applies(CompatibilityRule::OptionalLigatures));
        assert!(!prof_15.applies(CompatibilityRule::PageBreakMarkOnNextPage));

        let settings_12 = format!(
            r#"<w:settings xmlns:w="{WML_NS}"><w:compat><w:splitPgBreakAndParaMark/><w:compatSetting w:name="compatibilityMode" w:uri="{word_uri}" w:val="12"/></w:compat></w:settings>"#
        );
        let pkg_12 = build_test_pkg(&min_doc, &min_styles, &settings_12, None, None);
        let prof_12 = CompatibilityProfile::from_package(&pkg_12);
        assert_eq!(prof_12.mode_class(), CompatibilityModeClass::Legacy);
        assert!(!prof_12.applies(CompatibilityRule::OptionalLigatures));
        assert!(prof_12.applies(CompatibilityRule::PageBreakMarkOnNextPage));

        let settings_12_ot = format!(
            r#"<w:settings xmlns:w="{WML_NS}"><w:compat><w:compatSetting w:name="compatibilityMode" w:uri="{word_uri}" w:val="12"/><w:compatSetting w:name="enableOpenTypeFeatures" w:uri="{word_uri}" w:val="1"/></w:compat></w:settings>"#
        );
        let pkg_12_ot = build_test_pkg(&min_doc, &min_styles, &settings_12_ot, None, None);
        let prof_12_ot = CompatibilityProfile::from_package(&pkg_12_ot);
        assert!(prof_12_ot.applies(CompatibilityRule::OptionalLigatures));

        let settings_ambiguous = format!(
            r#"<w:settings xmlns:w="{WML_NS}"><w:compat><w:compatSetting w:name="compatibilityMode" w:uri="{word_uri}" w:val="15"/><w:compatSetting w:name="enableOpenTypeFeatures" w:uri="{word_uri}" w:val="1"/><w:compatSetting w:name="enableOpenTypeFeatures" w:uri="{word_uri}" w:val="0"/></w:compat></w:settings>"#
        );
        let pkg_ambig = build_test_pkg(&min_doc, &min_styles, &settings_ambiguous, None, None);
        let prof_ambig = CompatibilityProfile::from_package(&pkg_ambig);
        assert_eq!(
            prof_ambig.open_type_features_state(),
            SettingState::Ambiguous
        );
        assert!(!prof_ambig.applies(CompatibilityRule::OptionalLigatures));
    }

    #[test]
    fn style_cascade_resolves_doc_defaults_based_on_and_table_hierarchy() {
        let word_uri = "http://schemas.microsoft.com/office/word";
        let doc = format!(r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p/></w:body></w:document>"#);
        let styles = format!(
            r#"<w:styles xmlns:w="{WML_NS}">
                <w:docDefaults>
                    <w:rPrDefault><w:rPr><w:rFonts w:ascii="Calibri"/><w:sz w:val="20"/></w:rPr></w:rPrDefault>
                    <w:pPrDefault><w:pPr><w:spacing w:after="160" w:line="259" w:lineRule="auto"/></w:pPr></w:pPrDefault>
                </w:docDefaults>
                <w:style w:type="paragraph" w:default="1" w:styleId="Normal">
                    <w:name w:val="Normal"/>
                    <w:pPr><w:jc w:val="left"/></w:pPr>
                    <w:rPr><w:sz w:val="24"/></w:rPr>
                </w:style>
                <w:style w:type="paragraph" w:styleId="Heading1">
                    <w:name w:val="heading 1"/>
                    <w:basedOn w:val="Normal"/>
                    <w:pPr><w:spacing w:before="240"/></w:pPr>
                    <w:rPr><w:b/><w:sz w:val="32"/></w:rPr>
                </w:style>
                <w:style w:type="character" w:styleId="AccentChar">
                    <w:name w:val="Accent Char"/>
                    <w:rPr><w:i/><w:color w:val="1F4E79"/></w:rPr>
                </w:style>
                <w:style w:type="table" w:styleId="CustomTable">
                    <w:name w:val="Custom Table"/>
                    <w:pPr><w:jc w:val="center"/></w:pPr>
                    <w:rPr><w:sz w:val="18"/></w:rPr>
                </w:style>
            </w:styles>"#
        );

        let settings_legacy = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
        let pkg_legacy = build_test_pkg(&doc, &styles, &settings_legacy, None, None);
        let theme_legacy = ThemeCatalog::from_package(&pkg_legacy);
        let compat_legacy = CompatibilityProfile::from_package(&pkg_legacy);
        let cascade_legacy = StyleCascade::from_package(&pkg_legacy, &theme_legacy, &compat_legacy);

        let heading_p = cascade_legacy.resolve_paragraph(Some("Heading1"), None, None);
        assert!((heading_p.space_before_pt - 12.0).abs() < 1e-6);
        assert!((heading_p.space_after_pt - 8.0).abs() < 1e-6);
        assert!((heading_p.default_run_style.font_size_pt - 16.0).abs() < 1e-3);
        assert!(heading_p.default_run_style.is_bold());

        let run_styled =
            cascade_legacy.resolve_run(&heading_p.default_run_style, Some("AccentChar"), None);
        assert!(run_styled.is_bold());
        assert!(run_styled.is_italic());
        assert_eq!(run_styled.color, Some(RgbColor::new(0x1F, 0x4E, 0x79)));

        // Without overrideTableStyleFontSizeAndJustification, table style size (9pt) and center alignment
        // override Normal (12pt, left).
        let cell_ctx = TableCellStyleContext {
            table_style_id: Some("CustomTable"),
            tbl_look: TableLookFlags::default(),
            row_index: 0,
            row_count: 1,
            col_index: 0,
            col_count: 1,
        };
        let cell_p_legacy = cascade_legacy.resolve_paragraph(None, None, Some(&cell_ctx));
        assert!((cell_p_legacy.default_run_style.font_size_pt - 9.0).abs() < 1e-3);

        // With overrideTableStyleFontSizeAndJustification=1, Normal keeps 12pt and left alignment.
        let settings_strict = format!(
            r#"<w:settings xmlns:w="{WML_NS}"><w:compat><w:compatSetting w:name="overrideTableStyleFontSizeAndJustification" w:uri="{word_uri}" w:val="1"/></w:compat></w:settings>"#
        );
        let pkg_strict = build_test_pkg(&doc, &styles, &settings_strict, None, None);
        let compat_strict = CompatibilityProfile::from_package(&pkg_strict);
        let cascade_strict = StyleCascade::from_package(&pkg_strict, &theme_legacy, &compat_strict);
        let cell_p_strict = cascade_strict.resolve_paragraph(None, None, Some(&cell_ctx));
        assert!((cell_p_strict.default_run_style.font_size_pt - 12.0).abs() < 1e-3);
    }

    #[test]
    fn theme_color_transforms_apply_tint_and_shade() {
        let a_ns = rocx_store::DRAWINGML_NS;
        let doc = format!(r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p/></w:body></w:document>"#);
        let styles = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
        let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
        let theme_xml = format!(
            r#"<a:theme xmlns:a="{a_ns}" name="Office Theme">
                <a:themeElements>
                    <a:clrScheme name="Office">
                        <a:dk1><a:sysClr val="windowText" lastClr="000000"/></a:dk1>
                        <a:lt1><a:sysClr val="window" lastClr="FFFFFF"/></a:lt1>
                        <a:dk2><a:srgbClr val="44546A"/></a:dk2>
                        <a:lt2><a:srgbClr val="E7E6E6"/></a:lt2>
                        <a:accent1><a:srgbClr val="4472C4"/></a:accent1>
                        <a:accent2><a:srgbClr val="ED7D31"/></a:accent2>
                        <a:accent3><a:srgbClr val="A5A5A5"/></a:accent3>
                        <a:accent4><a:srgbClr val="FFC000"/></a:accent4>
                        <a:accent5><a:srgbClr val="5B9BD5"/></a:accent5>
                        <a:accent6><a:srgbClr val="70AD47"/></a:accent6>
                        <a:hlink><a:srgbClr val="0563C1"/></a:hlink>
                        <a:folHlink><a:srgbClr val="954F72"/></a:folHlink>
                    </a:clrScheme>
                    <a:fontScheme name="Office">
                        <a:majorFont>
                            <a:latin typeface="Calibri Light"/>
                            <a:ea typeface=""/>
                            <a:cs typeface=""/>
                        </a:majorFont>
                        <a:minorFont>
                            <a:latin typeface="Calibri"/>
                            <a:ea typeface=""/>
                            <a:cs typeface=""/>
                        </a:minorFont>
                    </a:fontScheme>
                </a:themeElements>
            </a:theme>"#
        );
        let pkg = build_test_pkg(&doc, &styles, &settings, Some(&theme_xml), None);
        let theme = ThemeCatalog::from_package(&pkg);
        let accent1 = theme.resolve_color("accent1").expect("accent1 present");
        assert_eq!(accent1, RgbColor::new(0x44, 0x72, 0xC4));
        let tinted = apply_theme_tint_shade(accent1, Some("33"), None);
        assert_eq!(tinted, RgbColor::new(0xDA, 0xE3, 0xF3));
        let shaded = apply_theme_tint_shade(accent1, None, Some("BF"));
        assert_eq!(shaded, RgbColor::new(0x2F, 0x54, 0x96));
        assert!(shaded.r < accent1.r && shaded.g < accent1.g && shaded.b < accent1.b);
        // When both tint and shade are provided, ECMA-376 §17.3.2.6 ignores shade.
        assert_eq!(
            apply_theme_tint_shade(accent1, Some("33"), Some("BF")),
            tinted
        );
        assert_eq!(theme.resolve_font("+mj-lt"), Some("Calibri Light"));
        assert_eq!(theme.resolve_font("+mn-lt"), Some("Calibri"));
    }

    #[test]
    fn numbering_resolver_computes_multilevel_counters_and_restarts() {
        let doc = format!(r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p/></w:body></w:document>"#);
        let styles = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
        let settings = format!(
            r#"<w:settings xmlns:w="{WML_NS}"><w:compat><w:doNotUseIndentAsNumberingTabStop/></w:compat></w:settings>"#
        );
        let numbering = format!(
            r#"<w:numbering xmlns:w="{WML_NS}">
                <w:abstractNum w:abstractNumId="1">
                    <w:lvl w:ilvl="0">
                        <w:start w:val="1"/>
                        <w:numFmt w:val="decimal"/>
                        <w:lvlText w:val="%1."/>
                        <w:suff w:val="tab"/>
                        <w:pPr><w:ind w:left="720" w:hanging="360"/></w:pPr>
                    </w:lvl>
                    <w:lvl w:ilvl="1">
                        <w:start w:val="1"/>
                        <w:numFmt w:val="decimal"/>
                        <w:lvlText w:val="%1.%2"/>
                        <w:suff w:val="space"/>
                        <w:pPr><w:ind w:left="1440" w:hanging="360"/></w:pPr>
                    </w:lvl>
                    <w:lvl w:ilvl="2">
                        <w:start w:val="1"/>
                        <w:numFmt w:val="lowerRoman"/>
                        <w:lvlText w:val="(%3)"/>
                        <w:lvlRestart w:val="0"/>
                        <w:suff w:val="nothing"/>
                    </w:lvl>
                </w:abstractNum>
                <w:abstractNum w:abstractNumId="2">
                    <w:lvl w:ilvl="0">
                        <w:numFmt w:val="bullet"/>
                        <w:lvlText w:val="•"/>
                    </w:lvl>
                </w:abstractNum>
                <w:num w:numId="10"><w:abstractNumId w:val="1"/></w:num>
                <w:num w:numId="11">
                    <w:abstractNumId w:val="1"/>
                    <w:lvlOverride w:ilvl="0"><w:startOverride w:val="5"/></w:lvlOverride>
                </w:num>
                <w:num w:numId="20"><w:abstractNumId w:val="2"/></w:num>
            </w:numbering>"#
        );
        let pkg = build_test_pkg(&doc, &styles, &settings, None, Some(&numbering));
        let compat = CompatibilityProfile::from_package(&pkg);
        let theme = ThemeCatalog::from_package(&pkg);
        let cascade = StyleCascade::from_package(&pkg, &theme, &compat);
        let mut resolver = NumberingResolver::from_package(&pkg, &compat, &cascade);

        let a = resolver.advance("10", 0).expect("1.");
        assert_eq!(a.marker_text, "1.");
        assert_eq!(a.suffix, NumberingSuffix::Tab);
        assert!(!a.uses_indent_tab_stop);

        let b = resolver.advance("10", 1).expect("1.1");
        assert_eq!(b.marker_text, "1.1");
        assert_eq!(b.suffix, NumberingSuffix::Space);

        let c = resolver.advance("10", 2).expect("(i)");
        assert_eq!(c.marker_text, "(i)");
        assert_eq!(c.suffix, NumberingSuffix::Nothing);

        let d = resolver.advance("10", 0).expect("2.");
        assert_eq!(d.marker_text, "2.");

        // lvlRestart=0 keeps level 2 continuing at (ii), whereas level 1 restarted to 2.1.
        let e = resolver.advance("10", 1).expect("2.1");
        assert_eq!(e.marker_text, "2.1");
        let f = resolver.advance("10", 2).expect("(ii)");
        assert_eq!(f.marker_text, "(ii)");

        // lvlOverride startOverride=5 restarts level 0 to 5.
        let g = resolver.advance("11", 0).expect("5.");
        assert_eq!(g.marker_text, "5.");

        let bullet = resolver.advance("20", 0).expect("bullet");
        assert_eq!(bullet.marker_text, "•");
    }

    pub(crate) fn bundled_measurer() -> rocx_fonts::ShapedTextMeasurer {
        let reg = std::sync::Arc::new(rocx_fonts::FontRegistry::new(
            rocx_fonts::DiscoveryMode::BundledOnly,
        ));
        rocx_fonts::ShapedTextMeasurer::new(reg)
    }

    pub(crate) fn collect_paragraphs(
        doc: &crate::DocumentLayout,
        page_idx: usize,
    ) -> Vec<&crate::ParagraphBox> {
        let mut out = Vec::new();
        for col in doc.pages[page_idx].columns.iter() {
            for blk in col.blocks.iter() {
                if let crate::BlockBox::Paragraph(p) = blk {
                    out.push(p.as_ref());
                }
            }
        }
        out
    }

    #[test]
    fn contextual_spacing_collapses_matching_adjacent_styles() {
        let doc = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p><w:pPr><w:pStyle w:val="Normal"/></w:pPr><w:r><w:t>Intro</w:t></w:r></w:p>
                <w:p><w:pPr><w:pStyle w:val="ListItem"/></w:pPr><w:r><w:t>Item 1</w:t></w:r></w:p>
                <w:p><w:pPr><w:pStyle w:val="ListItem"/></w:pPr><w:r><w:t>Item 2</w:t></w:r></w:p>
                <w:p><w:pPr><w:pStyle w:val="OtherItem"/></w:pPr><w:r><w:t>Other</w:t></w:r></w:p>
                <w:p><w:pPr><w:pStyle w:val="Normal"/></w:pPr><w:r><w:t>Outro</w:t></w:r></w:p>
            </w:body></w:document>"#
        );
        let styles = format!(
            r#"<w:styles xmlns:w="{WML_NS}">
                <w:style w:type="paragraph" w:default="1" w:styleId="Normal">
                    <w:name w:val="Normal"/>
                    <w:pPr><w:spacing w:before="120" w:after="200"/></w:pPr>
                    <w:rPr><w:rFonts w:ascii="Calibri" w:hAnsi="Calibri"/><w:sz w:val="24"/></w:rPr>
                </w:style>
                <w:style w:type="paragraph" w:styleId="ListItem">
                    <w:name w:val="ListItem"/>
                    <w:basedOn w:val="Normal"/>
                    <w:pPr><w:contextualSpacing/><w:spacing w:before="240" w:after="240"/></w:pPr>
                </w:style>
                <w:style w:type="paragraph" w:styleId="OtherItem">
                    <w:name w:val="OtherItem"/>
                    <w:basedOn w:val="Normal"/>
                    <w:pPr><w:contextualSpacing/><w:spacing w:before="240" w:after="240"/></w:pPr>
                </w:style>
            </w:styles>"#
        );
        let settings_auto = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
        let pkg_auto = build_test_pkg(&doc, &styles, &settings_auto, None, None);
        let measurer = bundled_measurer();
        let layout_auto = crate::layout_document_full(
            &pkg_auto,
            &measurer,
            None,
            &crate::LayoutOptions::default(),
        )
        .expect("layout auto spacing");
        let ps = collect_paragraphs(&layout_auto, 0);
        assert_eq!(ps.len(), 5);
        // p0 (Normal after=10) -> p1 (ListItem before=12): non-matching styles -> max(10, 12) = 12pt.
        assert!((ps[1].content_rect.y0 - ps[0].content_rect.y1 - 12.0).abs() < 1e-4);
        // p1 (ListItem) -> p2 (ListItem): matching styles + contextualSpacing -> 0pt gap.
        assert_eq!(ps[1].space_after_collapsed_pt, 0.0);
        assert_eq!(ps[2].space_before_collapsed_pt, 0.0);
        assert!(ps[1].contextual_spacing_applied);
        assert!(ps[2].contextual_spacing_applied);
        assert!((ps[2].content_rect.y0 - ps[1].content_rect.y1).abs() < 1e-4);
        // p2 (ListItem) -> p3 (OtherItem): distinct styles -> max(12, 12) = 12pt gap.
        assert!((ps[3].content_rect.y0 - ps[2].content_rect.y1 - 12.0).abs() < 1e-4);

        // With FixedParagraphSpacing (doNotUseHTMLParagraphAutoSpacing), non-collapsed gaps add
        // (10 + 12 = 22pt between p0 and p1), while contextualSpacing still collapses matching styles.
        let settings_fixed = format!(
            r#"<w:settings xmlns:w="{WML_NS}"><w:compat><w:doNotUseHTMLParagraphAutoSpacing/></w:compat></w:settings>"#
        );
        let pkg_fixed = build_test_pkg(&doc, &styles, &settings_fixed, None, None);
        let layout_fixed = crate::layout_document_full(
            &pkg_fixed,
            &measurer,
            None,
            &crate::LayoutOptions::default(),
        )
        .expect("layout fixed spacing");
        let ps_fixed = collect_paragraphs(&layout_fixed, 0);
        assert!((ps_fixed[1].content_rect.y0 - ps_fixed[0].content_rect.y1 - 22.0).abs() < 1e-4);
        assert!((ps_fixed[2].content_rect.y0 - ps_fixed[1].content_rect.y1).abs() < 1e-4);
    }

    #[test]
    fn hidden_vanish_runs_produce_zero_width_and_preserve_utf16_mapping() {
        let doc = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p>
                    <w:r><w:t>abc</w:t></w:r>
                    <w:r><w:rPr><w:vanish/></w:rPr><w:t>xyz</w:t></w:r>
                    <w:r><w:t>def</w:t></w:r>
                </w:p>
                <w:p><w:r><w:t>abcdef</w:t></w:r></w:p>
            </w:body></w:document>"#
        );
        let styles = format!(
            r#"<w:styles xmlns:w="{WML_NS}">
                <w:style w:type="paragraph" w:default="1" w:styleId="Normal">
                    <w:rPr><w:rFonts w:ascii="Calibri" w:hAnsi="Calibri"/><w:sz w:val="24"/></w:rPr>
                </w:style>
            </w:styles>"#
        );
        let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
        let pkg = build_test_pkg(&doc, &styles, &settings, None, None);
        let measurer = bundled_measurer();
        let layout =
            crate::layout_document_full(&pkg, &measurer, None, &crate::LayoutOptions::default())
                .expect("layout vanish");
        let ps = collect_paragraphs(&layout, 0);
        assert_eq!(ps.len(), 2);
        let p_vanish = ps[0];
        let p_plain = ps[1];

        assert_eq!(p_vanish.utf16_len, 9);
        assert!((p_vanish.lines[0].rect.width() - p_plain.lines[0].rect.width()).abs() < 1e-4);

        let runs = &p_vanish.lines[0].runs;
        let r_abc = runs
            .iter()
            .find(|r| r.utf16_start == 0 && r.utf16_len == 3)
            .expect("abc run");
        let r_hidden = runs
            .iter()
            .find(|r| r.utf16_start == 3 && r.utf16_len == 3)
            .expect("hidden xyz run");
        let r_def = runs
            .iter()
            .find(|r| r.utf16_start == 6 && r.utf16_len == 3)
            .expect("def run");
        assert_eq!(r_hidden.kind, crate::PositionedRunKind::Hidden);
        assert_eq!(r_hidden.width_pt, 0.0);
        assert!(r_hidden.glyphs.is_empty());
        assert!((r_hidden.x_pt - (r_abc.x_pt + r_abc.width_pt)).abs() < 1e-6);
        assert!((r_def.x_pt - (r_abc.x_pt + r_abc.width_pt)).abs() < 1e-6);
    }

    #[test]
    fn tab_stops_and_dot_leaders_align_right_center_and_decimal() {
        let doc = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p>
                    <w:pPr><w:tabs><w:tab w:val="right" w:leader="dot" w:pos="7200"/></w:tabs></w:pPr>
                    <w:r><w:t>Chapter 1</w:t><w:tab/><w:t>12</w:t></w:r>
                </w:p>
                <w:p>
                    <w:pPr><w:tabs><w:tab w:val="center" w:pos="3600"/></w:tabs></w:pPr>
                    <w:r><w:t>A</w:t><w:tab/><w:t>CENTER</w:t></w:r>
                </w:p>
                <w:p>
                    <w:pPr><w:tabs><w:tab w:val="decimal" w:pos="5760"/></w:tabs></w:pPr>
                    <w:r><w:t>X</w:t><w:tab/><w:t>123.45</w:t></w:r>
                </w:p>
                <w:p>
                    <w:pPr><w:tabs><w:tab w:val="decimal" w:pos="5760"/></w:tabs></w:pPr>
                    <w:r><w:t>Y</w:t><w:tab/><w:t>9.8</w:t></w:r>
                </w:p>
                <w:p>
                    <w:pPr><w:tabs><w:tab w:val="num" w:pos="1440"/><w:tab w:val="bar" w:pos="2880"/></w:tabs></w:pPr>
                    <w:r><w:t>K</w:t><w:tab/><w:t>Val</w:t></w:r>
                </w:p>
            </w:body></w:document>"#
        );
        let styles = format!(
            r#"<w:styles xmlns:w="{WML_NS}">
                <w:style w:type="paragraph" w:default="1" w:styleId="Normal">
                    <w:rPr><w:rFonts w:ascii="Calibri" w:hAnsi="Calibri"/><w:sz w:val="22"/></w:rPr>
                </w:style>
            </w:styles>"#
        );
        let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
        let pkg = build_test_pkg(&doc, &styles, &settings, None, None);
        let measurer = bundled_measurer();
        let layout =
            crate::layout_document_full(&pkg, &measurer, None, &crate::LayoutOptions::default())
                .expect("layout tabs");
        let col_left = layout.pages[0].columns[0].rect.x0;
        let ps = collect_paragraphs(&layout, 0);
        assert_eq!(ps.len(), 5);

        // Right-aligned dot leader up to 360pt.
        let l0 = &ps[0].lines[0];
        let right_run = l0.runs.last().expect("right aligned 12");
        assert!(((right_run.x_pt + right_run.width_pt) - (col_left + 360.0)).abs() < 1e-3);
        assert_eq!(l0.tab_leaders.len(), 1);
        assert_eq!(l0.tab_leaders[0].leader, crate::TabStopLeader::Dot);
        assert_eq!(l0.tab_leaders[0].leader_char, '.');
        assert!(l0.tab_leaders[0].glyph_count > 0);

        // Center-aligned tab at 180pt.
        let l1 = &ps[1].lines[0];
        let center_run = l1.runs.last().expect("center run");
        let mid = center_run.x_pt + center_run.width_pt * 0.5;
        assert!((mid - (col_left + 180.0)).abs() < 1e-3);

        // Decimal tabs align the `.` glyph at 288pt across both lines.
        let dec_run_a = ps[2].lines[0].runs.last().expect("123.45");
        let dec_run_b = ps[3].lines[0].runs.last().expect("9.8");
        let dot_a_x = f64::from(dec_run_a.glyphs[3].x_pt);
        let dot_b_x = f64::from(dec_run_b.glyphs[1].x_pt);
        assert!((dot_a_x - (col_left + 288.0)).abs() < 1e-3);
        assert!((dot_b_x - (col_left + 288.0)).abs() < 1e-3);

        // Num tab aligns left at 72pt; Bar tab emits vertical rule at 144pt.
        let num_run = ps[4].lines[0].runs.last().expect("Val");
        assert!((num_run.x_pt - (col_left + 72.0)).abs() < 1e-3);
        assert!(
            ps[4].lines[0]
                .inline_borders
                .iter()
                .chain(ps[4].borders.iter())
                .any(|b| b.edge == crate::BorderEdgeKind::Bar
                    && (b.rect.x0 - (col_left + 144.0)).abs() < 1e-3)
        );
    }

    fn assert_single_line_toc_item(toc_para: &crate::ParagraphBox, expected_right_edge: f64) {
        assert_eq!(toc_para.lines.len(), 1, "TOC item wrapped onto extra line");
        let line = &toc_para.lines[0];
        assert_eq!(line.tab_leaders.len(), 1);
        assert_eq!(line.tab_leaders[0].leader, crate::TabStopLeader::Dot);
        assert_eq!(line.runs.len(), 2);
        assert_eq!(line.runs[0].kind, crate::PositionedRunKind::FieldResult);
        assert_eq!(line.runs[0].glyphs.len(), 9);
        let pg_run = &line.runs[1];
        assert_eq!(pg_run.kind, crate::PositionedRunKind::FieldResult);
        assert_eq!(pg_run.glyphs.len(), 1);
        assert!((pg_run.x_pt + pg_run.width_pt - expected_right_edge).abs() < 1.0);
    }

    #[test]
    fn two_pass_settlement_resolves_page_numpages_and_toc_leaders() {
        let doc = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p>
                    <w:r><w:fldChar w:fldCharType="begin"/></w:r>
                    <w:r><w:instrText xml:space="preserve"> TOC \o "1-3" \h \z \u </w:instrText></w:r>
                    <w:r><w:fldChar w:fldCharType="separate"/></w:r>
                    <w:r><w:fldChar w:fldCharType="end"/></w:r>
                </w:p>
                <w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:t>Heading 1</w:t></w:r></w:p>
                <w:p>
                    <w:r><w:t>Page </w:t></w:r>
                    <w:fldSimple w:instr="PAGE"><w:r><w:t>0</w:t></w:r></w:fldSimple>
                    <w:r><w:t> of </w:t></w:r>
                    <w:fldSimple w:instr="NUMPAGES"><w:r><w:t>0</w:t></w:r></w:fldSimple>
                    <w:fldSimple w:instr='TC "Skipped TC" \l 1'/>
                    <w:fldSimple w:instr='XE "Hidden Index"'/>
                </w:p>
                <w:p><w:r><w:br w:type="page"/></w:r></w:p>
                <w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:t>Heading 2</w:t></w:r></w:p>
                <w:p>
                    <w:r><w:t>Page </w:t></w:r>
                    <w:fldSimple w:instr="PAGE"><w:r><w:t>0</w:t></w:r></w:fldSimple>
                    <w:r><w:t> of </w:t></w:r>
                    <w:fldSimple w:instr="NUMPAGES"><w:r><w:t>0</w:t></w:r></w:fldSimple>
                </w:p>
            </w:body></w:document>"#
        );
        let styles = format!(
            r#"<w:styles xmlns:w="{WML_NS}">
                <w:style w:type="paragraph" w:default="1" w:styleId="Normal">
                    <w:rPr><w:rFonts w:ascii="Calibri" w:hAnsi="Calibri"/><w:sz w:val="22"/></w:rPr>
                </w:style>
                <w:style w:type="paragraph" w:styleId="Heading1">
                    <w:name w:val="heading 1"/>
                    <w:basedOn w:val="Normal"/>
                    <w:pPr><w:outlineLvl w:val="0"/></w:pPr>
                    <w:rPr><w:b/><w:sz w:val="32"/></w:rPr>
                </w:style>
                <w:style w:type="paragraph" w:styleId="TOC1">
                    <w:name w:val="toc 1"/>
                    <w:basedOn w:val="Normal"/>
                </w:style>
            </w:styles>"#
        );
        let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
        let pkg = build_test_pkg(&doc, &styles, &settings, None, None);
        let measurer = bundled_measurer();
        let layout =
            crate::layout_document_full(&pkg, &measurer, None, &crate::LayoutOptions::default())
                .expect("two pass settlement");

        assert_eq!(layout.pages.len(), 2);
        assert_eq!(layout.toc_entries.len(), 2);
        assert_eq!(layout.toc_entries[0].title, "Heading 1");
        assert_eq!(layout.toc_entries[0].page_number, "1");
        assert_eq!(layout.toc_entries[1].title, "Heading 2");
        assert_eq!(layout.toc_entries[1].page_number, "2");
        assert_eq!(layout.index_entries.len(), 1);
        assert_eq!(layout.index_entries[0].text, "Hidden Index");

        // Verify Page 1 TOC lines fit on a single line each with title, dot leader, and right-flush page number.
        let p0_paras = collect_paragraphs(&layout, 0);
        assert!(p0_paras.len() >= 4);
        let expected_right_edge = layout.pages[0].columns[0].rect.x1;
        assert_single_line_toc_item(p0_paras[0], expected_right_edge);
        assert_single_line_toc_item(p0_paras[1], expected_right_edge);

        // Verify PAGE / NUMPAGES settled on Page 1 ("1", "2") and Page 2 ("2", "2").
        let body_p1 = p0_paras[3];
        let field_runs_p1: Vec<_> = body_p1.lines[0]
            .runs
            .iter()
            .filter(|r| r.kind == crate::PositionedRunKind::FieldResult)
            .collect();
        assert_eq!(field_runs_p1.len(), 2);
        assert_eq!(field_runs_p1[0].glyphs.len(), 1);
        assert_eq!(field_runs_p1[1].glyphs.len(), 1);
        assert_ne!(
            field_runs_p1[0].glyphs[0].glyph_id,
            field_runs_p1[1].glyphs[0].glyph_id
        );

        let p1_paras = collect_paragraphs(&layout, 1);
        let body_p2 = p1_paras.last().expect("page 2 body");
        let field_runs_p2: Vec<_> = body_p2.lines[0]
            .runs
            .iter()
            .filter(|r| r.kind == crate::PositionedRunKind::FieldResult)
            .collect();
        assert_eq!(field_runs_p2.len(), 2);
        assert_eq!(
            field_runs_p2[0].glyphs[0].glyph_id,
            field_runs_p2[1].glyphs[0].glyph_id
        );
    }

    #[test]
    fn bidi_mixed_paragraph_reorders_visual_runs_while_keeping_logical_offsets() {
        let doc = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p>
                    <w:pPr><w:bidi/><w:jc w:val="left"/></w:pPr>
                    <w:r><w:t>שלום Hello עולם</w:t></w:r>
                </w:p>
            </w:body></w:document>"#
        );
        let styles = format!(
            r#"<w:styles xmlns:w="{WML_NS}">
                <w:style w:type="paragraph" w:default="1" w:styleId="Normal">
                    <w:rPr><w:rFonts w:ascii="Arial" w:hAnsi="Arial" w:cs="Arial"/><w:sz w:val="24"/></w:rPr>
                </w:style>
            </w:styles>"#
        );
        let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
        let pkg = build_test_pkg(&doc, &styles, &settings, None, None);
        let measurer = bundled_measurer();
        let layout =
            crate::layout_document_full(&pkg, &measurer, None, &crate::LayoutOptions::default())
                .expect("bidi layout");
        let col_right = layout.pages[0].columns[0].rect.x1;
        let ps = collect_paragraphs(&layout, 0);
        assert_eq!(ps.len(), 1);
        let p = ps[0];
        assert!(p.is_rtl);
        assert_eq!(p.utf16_len, 15);
        let line = &p.lines[0];
        assert!(line.runs.len() >= 3);

        // Visual order left-to-right on screen: "עולם" (logical 11..15) -> "Hello" (logical 5..10) -> "שלום" (logical 0..4).
        let first_visual = &line.runs[0];
        let ltr_visual = line.runs.iter().find(|r| !r.is_rtl).expect("LTR Hello run");
        let last_visual = line.runs.last().expect("rightmost run");

        assert!(first_visual.is_rtl);
        assert_eq!(first_visual.utf16_start, 11);
        assert_eq!(first_visual.utf16_len, 4);

        assert_eq!(ltr_visual.utf16_start, 5);
        assert_eq!(ltr_visual.utf16_len, 5);

        assert!(last_visual.is_rtl);
        assert_eq!(last_visual.utf16_start, 0);
        assert_eq!(last_visual.utf16_len, 4);

        assert!(first_visual.x_pt < ltr_visual.x_pt);
        assert!(ltr_visual.x_pt < last_visual.x_pt);
        assert!(((last_visual.x_pt + last_visual.width_pt) - col_right).abs() < 1e-3);

        // Inside RTL visual run, glyph clusters descend logically while x_pt ascends visually.
        assert!(last_visual.glyphs.len() == 4);
        assert!(last_visual.glyphs[0].cluster_utf16 > last_visual.glyphs[3].cluster_utf16);
        assert!(last_visual.glyphs[0].x_pt < last_visual.glyphs[3].x_pt);
    }

    #[test]
    fn bidi_alignment_matches_word_for_all_jc_variants() {
        let doc = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p><w:pPr><w:bidi/></w:pPr><w:r><w:t>NONE</w:t></w:r></w:p>
                <w:p><w:pPr><w:bidi/><w:jc w:val="left"/></w:pPr><w:r><w:t>LEFT</w:t></w:r></w:p>
                <w:p><w:pPr><w:bidi/><w:jc w:val="right"/></w:pPr><w:r><w:t>RIGHT</w:t></w:r></w:p>
                <w:p><w:pPr><w:bidi/><w:jc w:val="start"/></w:pPr><w:r><w:t>START</w:t></w:r></w:p>
                <w:p><w:pPr><w:bidi/><w:jc w:val="end"/></w:pPr><w:r><w:t>END</w:t></w:r></w:p>
                <w:p><w:pPr><w:bidi/><w:jc w:val="both"/></w:pPr><w:r><w:t>BOTH</w:t></w:r></w:p>
            </w:body></w:document>"#
        );
        let styles = format!(
            r#"<w:styles xmlns:w="{WML_NS}">
                <w:style w:type="paragraph" w:default="1" w:styleId="Normal">
                    <w:rPr><w:rFonts w:ascii="Arial" w:hAnsi="Arial" w:cs="Arial"/><w:sz w:val="24"/></w:rPr>
                </w:style>
            </w:styles>"#
        );
        let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
        let pkg = build_test_pkg(&doc, &styles, &settings, None, None);
        let measurer = bundled_measurer();
        let layout =
            crate::layout_document_full(&pkg, &measurer, None, &crate::LayoutOptions::default())
                .expect("bidi alignment layout");
        let col_left = layout.pages[0].columns[0].rect.x0;
        let col_right = layout.pages[0].columns[0].rect.x1;
        let ps = collect_paragraphs(&layout, 0);
        assert_eq!(ps.len(), 6);

        let expect_right = |idx: usize, label: &str| {
            let line = &ps[idx].lines[0];
            let max_x = line
                .runs
                .iter()
                .map(|r| r.x_pt + r.width_pt)
                .reduce(f64::max)
                .expect("run");
            assert!(
                (max_x - col_right).abs() < 1.0,
                "{label} expected right edge ~{col_right}, got {max_x}"
            );
        };
        let expect_left = |idx: usize, label: &str| {
            let line = &ps[idx].lines[0];
            let min_x = line
                .runs
                .iter()
                .map(|r| r.x_pt)
                .reduce(f64::min)
                .expect("run");
            assert!(
                (min_x - col_left).abs() < 1.0,
                "{label} expected left edge ~{col_left}, got {min_x}"
            );
        };

        expect_right(0, "bidi + no jc");
        expect_right(1, "bidi + jc=left");
        expect_left(2, "bidi + jc=right");
        expect_right(3, "bidi + jc=start");
        expect_left(4, "bidi + jc=end");
        expect_right(5, "bidi + jc=both (single line)");
    }

    #[test]
    fn resolved_run_style_cascades_w14_opentype_and_stays_under_96_bytes() {
        use rocx_contracts::{
            FontVariationCoord, OpenTypeFeatureSettings, OpenTypeLigatures, OpenTypeNumForm,
            OpenTypeNumSpacing,
        };
        use rocx_store::{ROCX_EXT_NS, W14_NS};

        use crate::{PositionedRun, ResolvedRunStyle};

        assert!(std::mem::size_of::<ResolvedRunStyle>() <= 96);
        assert!(std::mem::size_of::<PositionedRun>() <= 160);

        let base_doc = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p><w:pPr><w:pStyle w:val="TypoPara"/></w:pPr><w:r><w:t>office 123</w:t></w:r></w:p></w:body></w:document>"#
        );
        let base_styles = format!(
            r#"<w:styles xmlns:w="{WML_NS}">
                <w:style w:type="paragraph" w:default="1" w:styleId="Normal">
                    <w:rPr><w:rFonts w:ascii="Carlito" w:hAnsi="Carlito"/><w:sz w:val="24"/></w:rPr>
                </w:style>
                <w:style w:type="paragraph" w:styleId="TypoPara"><w:basedOn w:val="Normal"/></w:style>
            </w:styles>"#
        );
        let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
        let base_pkg = build_test_pkg(&base_doc, &base_styles, &settings, None, None);

        let typo_styles = format!(
            r#"<w:styles xmlns:w="{WML_NS}" xmlns:w14="{W14_NS}" xmlns:rocx="{ROCX_EXT_NS}">
                <w:style w:type="paragraph" w:default="1" w:styleId="Normal">
                    <w:rPr><w:rFonts w:ascii="Carlito" w:hAnsi="Carlito"/><w:sz w:val="24"/></w:rPr>
                </w:style>
                <w:style w:type="paragraph" w:styleId="TypoPara">
                    <w:basedOn w:val="Normal"/>
                    <w:rPr>
                        <w14:ligatures w14:val="standardContextual"/>
                        <w14:numForm w14:val="oldStyle"/>
                        <w14:numSpacing w14:val="tabular"/>
                        <w14:cntxtAlts w14:val="1"/>
                        <w14:stylisticSets><w14:styleSet w14:id="1" w14:val="on"/><w14:styleSet w14:id="3" w14:val="on"/></w14:stylisticSets>
                        <rocx:fontVars><rocx:axis tag="wght" val="625"/></rocx:fontVars>
                    </w:rPr>
                </w:style>
            </w:styles>"#
        );
        let typo_pkg = build_test_pkg(&base_doc, &typo_styles, &settings, None, None);

        let theme = ThemeCatalog::from_package(&typo_pkg);
        let compat = CompatibilityProfile::from_package(&typo_pkg);
        let cascade = StyleCascade::from_package(&typo_pkg, &theme, &compat);
        let para_elem = typo_pkg.main_part().root.children[0]
            .as_element()
            .unwrap()
            .children[0]
            .as_element()
            .unwrap();
        let para_style = cascade.resolve_paragraph(Some("TypoPara"), None, None);
        assert_eq!(
            para_style.default_run_style.opentype(),
            OpenTypeFeatureSettings {
                ligatures: Some(OpenTypeLigatures::StandardContextual),
                num_form: OpenTypeNumForm::OldStyle,
                num_spacing: OpenTypeNumSpacing::Tabular,
                contextual_alternates: Some(true),
                stylistic_sets: (1 << 0) | (1 << 2),
            }
        );
        let expected_var = FontVariationCoord::new(*b"wght", 625.0).unwrap();
        assert_eq!(
            para_style
                .default_run_style
                .variations()
                .map(|v| v.as_ref()),
            Some(&[expected_var][..])
        );

        let run_elem = para_elem.children[1].as_element().unwrap();
        let run_style = cascade.resolve_run(&para_style.default_run_style, None, None);
        assert_eq!(
            run_style.opentype(),
            para_style.default_run_style.opentype()
        );
        let _ = run_elem;

        let measurer = bundled_measurer();
        let layout_base = crate::layout_document_full(
            &base_pkg,
            &measurer,
            None,
            &crate::LayoutOptions::default(),
        )
        .expect("base layout");
        let layout_typo = crate::layout_document_full(
            &typo_pkg,
            &measurer,
            None,
            &crate::LayoutOptions::default(),
        )
        .expect("typo layout");
        assert_ne!(layout_base.layout_hash(), layout_typo.layout_hash());

        let typo_paras = collect_paragraphs(&layout_typo, 0);
        let first_run = &typo_paras[0].lines[0].runs[0];
        assert_eq!(first_run.variation_coords(), &[expected_var][..]);
    }

    fn assert_caption_tof_parsing() {
        use crate::fields::FieldKind;

        let FieldKind::Toc(tof_c) =
            crate::fields::parse_field_instruction(r#"TOC \h \z \c "Figure""#)
        else {
            panic!("expected TOC");
        };
        assert_eq!(tof_c.caption_label.as_deref(), Some("Figure"));
        assert!(tof_c.include_caption_label_and_number);
        assert!(tof_c.hyperlinked);

        let FieldKind::Toc(tof_a) =
            crate::fields::parse_field_instruction(r#"TOC \h \z \a "Figure""#)
        else {
            panic!("expected TOC");
        };
        assert_eq!(tof_a.caption_label.as_deref(), Some("Figure"));
        assert!(!tof_a.include_caption_label_and_number);

        assert_eq!(
            crate::fields::parse_field_instruction(r"REF _RefFig1 \h \p"),
            FieldKind::Ref {
                bookmark: "_RefFig1".to_owned(),
                hyperlink: true,
                relative_position: true,
            }
        );
        assert_eq!(
            crate::fields::parse_field_instruction(r"PAGEREF _RefFig2 \h \p"),
            FieldKind::PageRef {
                bookmark: "_RefFig2".to_owned(),
                format: None,
                hyperlink: true,
                relative_position: true,
            }
        );
    }

    fn assert_caption_entries_and_tof(layout: &crate::DocumentLayout) {
        assert_eq!(layout.pages.len(), 2);
        assert_eq!(layout.caption_entries.len(), 2);
        let c0: &crate::CollectedCaptionEntry = &layout.caption_entries[0];
        let c1: &crate::CollectedCaptionEntry = &layout.caption_entries[1];
        assert_eq!(c0.label, "Figure");
        assert_eq!(c0.seq_value, 1);
        assert_eq!(c0.page_index, 0);
        assert_eq!(c0.page_number, "1");
        assert_eq!(c0.bookmark.as_deref(), Some("_RefFig1"));
        assert_eq!(c1.seq_value, 2);
        assert_eq!(c1.page_index, 1);
        assert_eq!(c1.page_number, "2");

        let p0_paras = collect_paragraphs(layout, 0);
        assert!(p0_paras.len() >= 4);
        assert_eq!(
            p0_paras[0].lines[0].runs[0]
                .hyperlink_target
                .as_deref()
                .map(String::as_str),
            Some("#_RefFig1")
        );
        assert_eq!(
            p0_paras[1].lines[0].runs[0]
                .hyperlink_target
                .as_deref()
                .map(String::as_str),
            Some("#_RefFig2")
        );
        assert_eq!(p0_paras[0].style_id.as_deref(), Some("TableOfFigures"));
        assert_eq!(
            p0_paras[0].lines[0].tab_leaders[0].leader,
            crate::TabStopLeader::Dot
        );
        assert_eq!(
            p0_paras[0].lines[0].runs[0].glyphs.len(),
            "Figure 1: Overview".len()
        );
        assert_eq!(
            p0_paras[1].lines[0].runs[0].glyphs.len(),
            "Figure 2: Pipeline".len()
        );
    }

    fn assert_caption_ref_positions(layout: &crate::DocumentLayout) {
        let p0_paras = collect_paragraphs(layout, 0);
        let p0_ref_links: Vec<&str> = p0_paras[2].lines[0]
            .runs
            .iter()
            .filter_map(|r| r.hyperlink_target.as_deref().map(String::as_str))
            .collect();
        assert_eq!(p0_ref_links, vec!["#_RefFig2", "#_RefFig2"]);

        let p1_paras = collect_paragraphs(layout, 1);
        let last_p = p1_paras.last().expect("page 1 last para");
        let p1_ref_links: Vec<&str> = last_p.lines[0]
            .runs
            .iter()
            .filter_map(|r| r.hyperlink_target.as_deref().map(String::as_str))
            .collect();
        assert_eq!(p1_ref_links, vec!["#_RefFig1"]);

        let p0_field_runs: Vec<_> = p0_paras[2].lines[0]
            .runs
            .iter()
            .filter(|r| r.kind == crate::PositionedRunKind::FieldResult)
            .collect();
        assert_eq!(p0_field_runs.len(), 3);
        assert_eq!(p0_field_runs[0].glyphs.len(), "Figure 2: Pipeline".len());
        assert_eq!(p0_field_runs[1].glyphs.len(), "2".len());
        assert_eq!(p0_field_runs[2].glyphs.len(), "below".len());

        let p1_field_runs: Vec<_> = last_p.lines[0]
            .runs
            .iter()
            .filter(|r| r.kind == crate::PositionedRunKind::FieldResult)
            .collect();
        assert_eq!(p1_field_runs.len(), 1);
        assert_eq!(p1_field_runs[0].glyphs.len(), "above".len());
        assert_ne!(
            p0_field_runs[2].glyphs[0].glyph_id,
            p1_field_runs[0].glyphs[0].glyph_id
        );
    }

    #[test]
    fn captions_table_of_figures_and_cross_references_settle_across_pages() {
        assert_caption_tof_parsing();

        let doc = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p>
                    <w:r><w:fldChar w:fldCharType="begin"/></w:r>
                    <w:r><w:instrText xml:space="preserve"> TOC \h \z \c "Figure" </w:instrText></w:r>
                    <w:r><w:fldChar w:fldCharType="separate"/></w:r>
                    <w:r><w:fldChar w:fldCharType="end"/></w:r>
                </w:p>
                <w:p>
                    <w:r><w:t>Forward ref: </w:t></w:r>
                    <w:fldSimple w:instr="REF _RefFig2 \h"><w:r><w:t>?</w:t></w:r></w:fldSimple>
                    <w:r><w:t> | </w:t></w:r>
                    <w:fldSimple w:instr="PAGEREF _RefFig2 \h"><w:r><w:t>0</w:t></w:r></w:fldSimple>
                    <w:r><w:t> | </w:t></w:r>
                    <w:fldSimple w:instr="REF _RefFig2 \p"><w:r><w:t>?</w:t></w:r></w:fldSimple>
                </w:p>
                <w:p><w:pPr><w:pStyle w:val="Caption"/></w:pPr>
                    <w:bookmarkStart w:id="1" w:name="_RefFig1"/>
                    <w:r><w:t xml:space="preserve">Figure </w:t></w:r>
                    <w:fldSimple w:instr="SEQ Figure \* ARABIC"><w:r><w:t>0</w:t></w:r></w:fldSimple>
                    <w:r><w:t>: Overview</w:t></w:r>
                    <w:bookmarkEnd w:id="1"/>
                </w:p>
                <w:p><w:r><w:br w:type="page"/></w:r></w:p>
                <w:p><w:pPr><w:pStyle w:val="Caption"/></w:pPr>
                    <w:bookmarkStart w:id="2" w:name="_RefFig2"/>
                    <w:r><w:t xml:space="preserve">Figure </w:t></w:r>
                    <w:fldSimple w:instr="SEQ Figure \* ARABIC"><w:r><w:t>0</w:t></w:r></w:fldSimple>
                    <w:r><w:t>: Pipeline</w:t></w:r>
                    <w:bookmarkEnd w:id="2"/>
                </w:p>
                <w:p>
                    <w:r><w:t>Backward pos: </w:t></w:r>
                    <w:fldSimple w:instr="REF _RefFig1 \p \h"><w:r><w:t>?</w:t></w:r></w:fldSimple>
                </w:p>
            </w:body></w:document>"#
        );
        let styles = format!(
            r#"<w:styles xmlns:w="{WML_NS}">
                <w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:sz w:val="22"/></w:rPr></w:style>
                <w:style w:type="paragraph" w:styleId="Caption"><w:name w:val="caption"/><w:basedOn w:val="Normal"/></w:style>
                <w:style w:type="paragraph" w:styleId="TableOfFigures"><w:name w:val="table of figures"/><w:basedOn w:val="Normal"/></w:style>
            </w:styles>"#
        );
        let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
        let pkg = build_test_pkg(&doc, &styles, &settings, None, None);
        let measurer = bundled_measurer();
        let layout =
            crate::layout_document_full(&pkg, &measurer, None, &crate::LayoutOptions::default())
                .expect("caption/tof/ref layout");

        assert_caption_entries_and_tof(&layout);
        assert_caption_ref_positions(&layout);
    }

    #[test]
    fn caption_tof_omit_label_styleref_pageref_p_and_ref_cycle_safety() {
        let doc = format!(
            r#"<w:document xmlns:w="{WML_NS}">
                <w:body>
                    <w:p>
                        <w:r><w:fldChar w:fldCharType="begin"/></w:r>
                        <w:r><w:instrText xml:space="preserve"> TOC \h \z \a "Figure" </w:instrText></w:r>
                        <w:r><w:fldChar w:fldCharType="separate"/></w:r>
                        <w:r><w:fldChar w:fldCharType="end"/></w:r>
                    </w:p>
                    <w:p>
                        <w:pPr><w:pStyle w:val="Heading1"/><w:numPr><w:ilvl w:val="0"/><w:numId w:val="1"/></w:numPr></w:pPr>
                        <w:r><w:t>Methods</w:t></w:r>
                    </w:p>
                    <w:p>
                        <w:pPr><w:pStyle w:val="Caption"/></w:pPr>
                        <w:bookmarkStart w:id="10" w:name="_RefCap1"/>
                        <w:r><w:t xml:space="preserve">Figure </w:t></w:r>
                        <w:fldSimple w:instr="STYLEREF 1 \s"><w:r><w:t>0</w:t></w:r></w:fldSimple>
                        <w:r><w:t>-</w:t></w:r>
                        <w:fldSimple w:instr="SEQ Figure \* ARABIC"><w:r><w:t>0</w:t></w:r></w:fldSimple>
                        <w:r><w:t>: Model</w:t></w:r>
                        <w:bookmarkEnd w:id="10"/>
                    </w:p>
                    <w:p><w:r><w:br w:type="page"/></w:r></w:p>
                    <w:p>
                        <w:r><w:t>PageRef back: </w:t></w:r>
                        <w:fldSimple w:instr="PAGEREF _RefCap1 \p"><w:r><w:t>0</w:t></w:r></w:fldSimple>
                    </w:p>
                    <w:p>
                        <w:bookmarkStart w:id="11" w:name="_RefCycA"/>
                        <w:r><w:t>LONG_PREFIX_A=</w:t></w:r>
                        <w:fldSimple w:instr="REF _RefCycB"><w:r><w:t>SAFE_A</w:t></w:r></w:fldSimple>
                        <w:bookmarkEnd w:id="11"/>
                    </w:p>
                    <w:p>
                        <w:bookmarkStart w:id="12" w:name="_RefCycB"/>
                        <w:r><w:t>LONG_PREFIX_B=</w:t></w:r>
                        <w:fldSimple w:instr="REF _RefCycA"><w:r><w:t>SAFE_B</w:t></w:r></w:fldSimple>
                        <w:bookmarkEnd w:id="12"/>
                    </w:p>
                    <w:p>
                        <w:bookmarkStart w:id="13" w:name="_RefSelf"/>
                        <w:r><w:t>LONG_PREFIX_S=</w:t></w:r>
                        <w:fldSimple w:instr="REF _RefSelf"><w:r><w:t>SAFE_S</w:t></w:r></w:fldSimple>
                        <w:bookmarkEnd w:id="13"/>
                    </w:p>
                </w:body>
            </w:document>"#
        );
        let styles = format!(
            r#"<w:styles xmlns:w="{WML_NS}">
                <w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:sz w:val="22"/></w:rPr></w:style>
                <w:style w:type="paragraph" w:styleId="Heading1"><w:name w:val="heading 1"/><w:basedOn w:val="Normal"/></w:style>
                <w:style w:type="paragraph" w:styleId="Caption"><w:name w:val="caption"/><w:basedOn w:val="Normal"/></w:style>
                <w:style w:type="paragraph" w:styleId="TableOfFigures"><w:name w:val="table of figures"/><w:basedOn w:val="Normal"/></w:style>
            </w:styles>"#
        );
        let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
        let numbering = format!(
            r#"<w:numbering xmlns:w="{WML_NS}">
                <w:abstractNum w:abstractNumId="1">
                    <w:lvl w:ilvl="0">
                        <w:start w:val="2"/>
                        <w:numFmt w:val="decimal"/>
                        <w:lvlText w:val="%1."/>
                    </w:lvl>
                </w:abstractNum>
                <w:num w:numId="1"><w:abstractNumId w:val="1"/></w:num>
            </w:numbering>"#
        );
        let pkg = build_test_pkg(&doc, &styles, &settings, None, Some(&numbering));
        let measurer = bundled_measurer();
        let layout =
            crate::layout_document_full(&pkg, &measurer, None, &crate::LayoutOptions::default())
                .expect("layout succeeds without infinite cycle");

        assert_eq!(layout.caption_entries.len(), 1);
        assert_eq!(layout.caption_entries[0].text, "Figure 2-1: Model");

        let p0_paras = collect_paragraphs(&layout, 0);
        // TOF \a "Figure" strips the leading "Figure 2-1: " and leaves only "Model".
        assert_eq!(p0_paras[0].style_id.as_deref(), Some("TableOfFigures"));
        assert_eq!(p0_paras[0].lines[0].runs[0].glyphs.len(), "Model".len());
        assert_eq!(p0_paras[0].lines[0].runs[1].glyphs.len(), "1".len());

        // Caption paragraph has STYLEREF 1 \s ("2") and SEQ Figure ("1").
        let cap_fields: Vec<_> = p0_paras[2].lines[0]
            .runs
            .iter()
            .filter(|r| r.kind == crate::PositionedRunKind::FieldResult)
            .collect();
        assert_eq!(cap_fields.len(), 2);
        assert_eq!(cap_fields[0].glyphs.len(), 1);
        assert_eq!(cap_fields[1].glyphs.len(), 1);
        assert_ne!(
            cap_fields[0].glyphs[0].glyph_id,
            cap_fields[1].glyphs[0].glyph_id
        );

        let p1_paras = collect_paragraphs(&layout, 1);
        let pageref_runs: Vec<_> = p1_paras[0].lines[0]
            .runs
            .iter()
            .filter(|r| r.kind == crate::PositionedRunKind::FieldResult)
            .collect();
        assert_eq!(pageref_runs.len(), 1);
        assert_eq!(pageref_runs[0].glyphs.len(), "above".len());

        // Cyclic REF bookmarks stay blocked at placeholder text without expanding partner/self bookmarks.
        assert_eq!(
            layout.bookmarks.get("_RefCycA").map(|b| b.text.as_str()),
            Some("LONG_PREFIX_A=SAFE_A")
        );
        assert_eq!(
            layout.bookmarks.get("_RefCycB").map(|b| b.text.as_str()),
            Some("LONG_PREFIX_B=SAFE_B")
        );
        assert_eq!(
            layout.bookmarks.get("_RefSelf").map(|b| b.text.as_str()),
            Some("LONG_PREFIX_S=SAFE_S")
        );
        for cyc_para in &p1_paras[1..=3] {
            let cyc_fields: Vec<_> = cyc_para.lines[0]
                .runs
                .iter()
                .filter(|r| r.kind == crate::PositionedRunKind::FieldResult)
                .collect();
            assert_eq!(cyc_fields.len(), 0);
        }
    }

    #[test]
    fn right_tab_stop_past_margin_clamps_to_column_right_and_stays_single_line() {
        let doc = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p>
                    <w:pPr><w:tabs><w:tab w:val="right" w:leader="dot" w:pos="10456"/></w:tabs></w:pPr>
                    <w:r><w:t>Purpose</w:t><w:tab/><w:t>4</w:t></w:r>
                </w:p>
                <w:sectPr>
                    <w:pgSz w:w="11906" w:h="16838"/>
                    <w:pgMar w:top="1701" w:right="1134" w:bottom="1701" w:left="1134" w:header="708" w:footer="427" w:gutter="0"/>
                </w:sectPr>
            </w:body></w:document>"#
        );
        let styles = format!(
            r#"<w:styles xmlns:w="{WML_NS}">
                <w:style w:type="paragraph" w:default="1" w:styleId="Normal">
                    <w:rPr><w:rFonts w:ascii="Arial" w:hAnsi="Arial"/><w:sz w:val="22"/></w:rPr>
                </w:style>
            </w:styles>"#
        );
        let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
        let pkg = build_test_pkg(&doc, &styles, &settings, None, None);
        let measurer = bundled_measurer();
        let layout =
            crate::layout_document_full(&pkg, &measurer, None, &crate::LayoutOptions::default())
                .expect("clamped right tab layout");
        let col = &layout.pages[0].columns[0];
        let ps = collect_paragraphs(&layout, 0);
        assert_eq!(ps.len(), 1);
        assert_eq!(ps[0].lines.len(), 1, "right tab past margin must not wrap");
        let line = &ps[0].lines[0];
        let pg_run = line.runs.last().expect("page number run");
        assert!(
            (pg_run.x_pt + pg_run.width_pt - col.rect.x1).abs() < 1.0,
            "trailing run right edge {} should clamp to col right {}",
            pg_run.x_pt + pg_run.width_pt,
            col.rect.x1
        );
        assert_eq!(line.tab_leaders.len(), 1);
        assert!(line.tab_leaders[0].rect.x1 <= col.rect.x1 + 1e-3);
    }

    #[test]
    fn style_all_caps_shapes_uppercase_glyphs_while_preserving_utf16_len() {
        let doc = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p><w:pPr><w:pStyle w:val="CapsPara"/></w:pPr><w:r><w:t>Introduction</w:t></w:r></w:p>
                <w:p><w:r><w:t>INTRODUCTION</w:t></w:r></w:p>
            </w:body></w:document>"#
        );
        let styles = format!(
            r#"<w:styles xmlns:w="{WML_NS}">
                <w:style w:type="paragraph" w:default="1" w:styleId="Normal">
                    <w:rPr><w:rFonts w:ascii="Arial" w:hAnsi="Arial"/><w:sz w:val="24"/></w:rPr>
                </w:style>
                <w:style w:type="paragraph" w:styleId="CapsPara">
                    <w:basedOn w:val="Normal"/>
                    <w:rPr><w:caps/></w:rPr>
                </w:style>
            </w:styles>"#
        );
        let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
        let pkg = build_test_pkg(&doc, &styles, &settings, None, None);
        let measurer = bundled_measurer();
        let layout =
            crate::layout_document_full(&pkg, &measurer, None, &crate::LayoutOptions::default())
                .expect("caps layout");
        let ps = collect_paragraphs(&layout, 0);
        assert_eq!(ps.len(), 2);
        assert_eq!(ps[0].utf16_len, 12);
        let caps_run = &ps[0].lines[0].runs[0];
        let upper_run = &ps[1].lines[0].runs[0];
        assert_eq!(caps_run.glyphs.len(), upper_run.glyphs.len());
        assert!((caps_run.width_pt - upper_run.width_pt).abs() < 1e-6);
        for (a, b) in caps_run.glyphs.iter().zip(upper_run.glyphs.iter()) {
            assert_eq!(a.glyph_id, b.glyph_id);
        }
    }

    #[test]
    fn numbered_toc_preserves_numbers_cached_tabs_caps_and_clamped_right_leader() {
        let doc = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:sdt>
                    <w:sdtPr><w:docPartObj><w:docPartGallery w:val="Table of Contents"/></w:docPartObj></w:sdtPr>
                    <w:sdtContent>
                        <w:p>
                            <w:pPr>
                                <w:pStyle w:val="TOC1"/>
                                <w:tabs>
                                    <w:tab w:val="left" w:pos="480"/>
                                    <w:tab w:val="right" w:leader="dot" w:pos="9628"/>
                                </w:tabs>
                            </w:pPr>
                            <w:r><w:fldChar w:fldCharType="begin"/></w:r>
                            <w:r><w:instrText xml:space="preserve"> TOC \o "1-2" \h \z \u </w:instrText></w:r>
                            <w:r><w:fldChar w:fldCharType="separate"/></w:r>
                            <w:r><w:t>stale</w:t></w:r>
                        </w:p>
                        <w:p>
                            <w:pPr><w:pStyle w:val="TOC2"/></w:pPr>
                            <w:r><w:t>stale sub</w:t></w:r>
                            <w:r><w:fldChar w:fldCharType="end"/></w:r>
                        </w:p>
                    </w:sdtContent>
                </w:sdt>
                <w:p><w:r><w:br w:type="page"/></w:r></w:p>
                <w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:t>Introduction</w:t></w:r></w:p>
                <w:p><w:pPr><w:pStyle w:val="Heading2"/></w:pPr><w:r><w:t>Purpose</w:t></w:r></w:p>
                <w:p><w:pPr><w:pStyle w:val="Heading2"/></w:pPr><w:r><w:t>Document Scope</w:t></w:r></w:p>
                <w:p><w:r><w:rPr><w:b/></w:rPr><w:t>INTRODUCTION</w:t></w:r></w:p>
                <w:sectPr>
                    <w:pgSz w:w="11906" w:h="16838"/>
                    <w:pgMar w:top="1701" w:right="1134" w:bottom="1701" w:left="1134" w:header="708" w:footer="427" w:gutter="0"/>
                </w:sectPr>
            </w:body></w:document>"#
        );
        let styles = format!(
            r#"<w:styles xmlns:w="{WML_NS}">
                <w:style w:type="paragraph" w:default="1" w:styleId="Normal">
                    <w:rPr><w:rFonts w:ascii="Arial" w:hAnsi="Arial"/><w:sz w:val="22"/></w:rPr>
                </w:style>
                <w:style w:type="paragraph" w:styleId="Heading1">
                    <w:name w:val="heading 1"/>
                    <w:basedOn w:val="Normal"/>
                    <w:pPr><w:numPr><w:ilvl w:val="0"/><w:numId w:val="1"/></w:numPr><w:outlineLvl w:val="0"/></w:pPr>
                    <w:rPr><w:b/><w:caps/><w:sz w:val="32"/></w:rPr>
                </w:style>
                <w:style w:type="paragraph" w:styleId="Heading2">
                    <w:name w:val="heading 2"/>
                    <w:basedOn w:val="Normal"/>
                    <w:pPr><w:numPr><w:ilvl w:val="1"/><w:numId w:val="1"/></w:numPr><w:outlineLvl w:val="1"/></w:pPr>
                    <w:rPr><w:b/><w:sz w:val="28"/></w:rPr>
                </w:style>
                <w:style w:type="paragraph" w:styleId="TOC1">
                    <w:name w:val="toc 1"/>
                    <w:basedOn w:val="Normal"/>
                    <w:rPr><w:b/><w:caps/></w:rPr>
                </w:style>
                <w:style w:type="paragraph" w:styleId="TOC2">
                    <w:name w:val="toc 2"/>
                    <w:basedOn w:val="Normal"/>
                    <w:pPr>
                        <w:tabs>
                            <w:tab w:val="left" w:pos="960"/>
                            <w:tab w:val="right" w:leader="dot" w:pos="10456"/>
                        </w:tabs>
                        <w:ind w:left="240"/>
                    </w:pPr>
                </w:style>
            </w:styles>"#
        );
        let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
        let numbering = format!(
            r#"<w:numbering xmlns:w="{WML_NS}">
                <w:abstractNum w:abstractNumId="0">
                    <w:multiLevelType w:val="multilevel"/>
                    <w:lvl w:ilvl="0"><w:start w:val="1"/><w:numFmt w:val="decimal"/><w:lvlText w:val="%1"/></w:lvl>
                    <w:lvl w:ilvl="1"><w:start w:val="1"/><w:numFmt w:val="decimal"/><w:lvlText w:val="%1.%2"/></w:lvl>
                </w:abstractNum>
                <w:num w:numId="1"><w:abstractNumId w:val="0"/></w:num>
            </w:numbering>"#
        );
        let pkg = build_test_pkg(&doc, &styles, &settings, None, Some(&numbering));
        let measurer = bundled_measurer();
        let layout =
            crate::layout_document_full(&pkg, &measurer, None, &crate::LayoutOptions::default())
                .expect("numbered TOC layout");

        assert_eq!(layout.toc_entries.len(), 3);
        assert_eq!(layout.toc_entries[0].number_prefix.as_deref(), Some("1"));
        assert_eq!(layout.toc_entries[1].number_prefix.as_deref(), Some("1.1"));
        assert_eq!(layout.toc_entries[2].number_prefix.as_deref(), Some("1.2"));

        let col = &layout.pages[0].columns[0];
        let col_left = col.rect.x0;
        let col_right = col.rect.x1;
        let p0_paras = collect_paragraphs(&layout, 0);
        assert!(p0_paras.len() >= 3);

        // TOC1 row: "1" \t "INTRODUCTION" \t "2", single line, uppercase glyphs, title at +24pt (480 twips).
        let toc1 = p0_paras[0];
        assert_eq!(toc1.lines.len(), 1, "TOC1 wrapped");
        let l1 = &toc1.lines[0];
        assert_eq!(l1.runs.len(), 3);
        assert_eq!(l1.runs[0].glyphs.len(), 1);
        assert!((l1.runs[0].x_pt - col_left).abs() < 1e-3);
        assert!((l1.runs[1].x_pt - (col_left + 24.0)).abs() < 1e-3);
        assert_eq!(l1.runs[1].glyphs.len(), "INTRODUCTION".len());
        assert_eq!(l1.tab_leaders.len(), 1);

        // Compare TOC1 title glyphs with an explicit bold-uppercase reference run on page 2.
        let p1_paras = collect_paragraphs(&layout, 1);
        let ref_upper = &p1_paras.last().expect("ref upper").lines[0].runs[0];
        for (a, b) in l1.runs[1].glyphs.iter().zip(ref_upper.glyphs.iter()) {
            assert_eq!(a.glyph_id, b.glyph_id);
        }

        // TOC2 rows: "1.1" at +12pt (ind left=240), "Purpose" at +48pt (left@960), dot leader <= col_right, page flush right.
        for toc2 in &p0_paras[1..=2] {
            assert_eq!(toc2.lines.len(), 1, "TOC2 wrapped onto extra line");
            let l2 = &toc2.lines[0];
            assert_eq!(l2.runs.len(), 3);
            assert!((l2.runs[0].x_pt - (col_left + 12.0)).abs() < 1e-3);
            assert!((l2.runs[1].x_pt - (col_left + 48.0)).abs() < 1e-3);
            let pg_run = &l2.runs[2];
            assert!((pg_run.x_pt + pg_run.width_pt - col_right).abs() < 1.0);
            assert_eq!(l2.tab_leaders.len(), 1);
            assert!(l2.tab_leaders[0].rect.x1 <= col_right + 1e-3);
        }
    }

    #[test]
    fn toc_edge_cases_uncached_numbered_unnumbered_with_left_tab_and_bulleted_heading() {
        let doc = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p>
                    <w:r><w:fldChar w:fldCharType="begin"/></w:r>
                    <w:r><w:instrText xml:space="preserve"> TOC \o "1-2" \h \z \u </w:instrText></w:r>
                    <w:r><w:fldChar w:fldCharType="separate"/></w:r>
                    <w:r><w:fldChar w:fldCharType="end"/></w:r>
                </w:p>
                <w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:t>Numbered Uncached</w:t></w:r></w:p>
                <w:p><w:pPr><w:pStyle w:val="Heading2Plain"/></w:pPr><w:r><w:t>AI</w:t></w:r></w:p>
                <w:p><w:pPr><w:pStyle w:val="Heading2Bullet"/></w:pPr><w:r><w:t>Bulleted</w:t></w:r></w:p>
            </w:body></w:document>"#
        );
        let styles = format!(
            r#"<w:styles xmlns:w="{WML_NS}">
                <w:style w:type="paragraph" w:default="1" w:styleId="Normal">
                    <w:rPr><w:rFonts w:ascii="Calibri" w:hAnsi="Calibri"/><w:sz w:val="22"/></w:rPr>
                </w:style>
                <w:style w:type="paragraph" w:styleId="Heading1">
                    <w:name w:val="heading 1"/>
                    <w:basedOn w:val="Normal"/>
                    <w:pPr><w:numPr><w:ilvl w:val="0"/><w:numId w:val="1"/></w:numPr><w:outlineLvl w:val="0"/></w:pPr>
                </w:style>
                <w:style w:type="paragraph" w:styleId="Heading2Plain">
                    <w:basedOn w:val="Normal"/>
                    <w:pPr><w:outlineLvl w:val="1"/></w:pPr>
                </w:style>
                <w:style w:type="paragraph" w:styleId="Heading2Bullet">
                    <w:basedOn w:val="Normal"/>
                    <w:pPr><w:numPr><w:ilvl w:val="0"/><w:numId w:val="2"/></w:numPr><w:outlineLvl w:val="1"/></w:pPr>
                </w:style>
                <w:style w:type="paragraph" w:styleId="TOC1">
                    <w:name w:val="toc 1"/>
                    <w:basedOn w:val="Normal"/>
                </w:style>
                <w:style w:type="paragraph" w:styleId="TOC2">
                    <w:name w:val="toc 2"/>
                    <w:basedOn w:val="Normal"/>
                    <w:pPr>
                        <w:tabs>
                            <w:tab w:val="left" w:pos="960"/>
                            <w:tab w:val="right" w:leader="dot" w:pos="10456"/>
                        </w:tabs>
                        <w:ind w:left="240"/>
                    </w:pPr>
                </w:style>
            </w:styles>"#
        );
        let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
        let numbering = format!(
            r#"<w:numbering xmlns:w="{WML_NS}">
                <w:abstractNum w:abstractNumId="0">
                    <w:lvl w:ilvl="0"><w:start w:val="1"/><w:numFmt w:val="decimal"/><w:lvlText w:val="%1"/></w:lvl>
                </w:abstractNum>
                <w:abstractNum w:abstractNumId="1">
                    <w:lvl w:ilvl="0"><w:start w:val="1"/><w:numFmt w:val="bullet"/><w:lvlText w:val="•"/></w:lvl>
                </w:abstractNum>
                <w:num w:numId="1"><w:abstractNumId w:val="0"/></w:num>
                <w:num w:numId="2"><w:abstractNumId w:val="1"/></w:num>
            </w:numbering>"#
        );
        let pkg = build_test_pkg(&doc, &styles, &settings, None, Some(&numbering));
        let measurer = bundled_measurer();
        let layout =
            crate::layout_document_full(&pkg, &measurer, None, &crate::LayoutOptions::default())
                .expect("toc edge cases");

        assert_eq!(layout.toc_entries.len(), 3);
        assert_eq!(layout.toc_entries[0].number_prefix.as_deref(), Some("1"));
        assert_eq!(layout.toc_entries[1].number_prefix, None);
        assert_eq!(layout.toc_entries[2].number_prefix, None);

        let col = &layout.pages[0].columns[0];
        let ps = collect_paragraphs(&layout, 0);
        // Uncached TOC1 with numbered heading synthesizes left tab + right dot leader on 1 line.
        assert_eq!(ps[0].lines.len(), 1);
        assert_eq!(ps[0].lines[0].runs.len(), 3);
        assert_eq!(ps[0].lines[0].tab_leaders.len(), 1);

        // Short unnumbered "AI" and bulleted "Bulleted" skip leading left tab and flush page right.
        for row in &ps[1..=2] {
            assert_eq!(row.lines.len(), 1);
            assert_eq!(row.lines[0].runs.len(), 2);
            assert_eq!(row.lines[0].tab_leaders.len(), 1);
            let pg = &row.lines[0].runs[1];
            assert!((pg.x_pt + pg.width_pt - col.rect.x1).abs() < 1.0);
        }
    }

    #[test]
    fn cached_toc_preserves_direct_ppr_rpr_font_size() {
        let doc = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p>
                    <w:pPr>
                        <w:pStyle w:val="TOC1"/>
                        <w:rPr><w:sz w:val="22"/><w:szCs w:val="22"/></w:rPr>
                    </w:pPr>
                    <w:r><w:fldChar w:fldCharType="begin"/></w:r>
                    <w:r><w:instrText xml:space="preserve"> TOC \o "1-1" \h \z \u </w:instrText></w:r>
                    <w:r><w:fldChar w:fldCharType="separate"/></w:r>
                    <w:r><w:t>stale</w:t><w:fldChar w:fldCharType="end"/></w:r>
                </w:p>
                <w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:t>Alpha</w:t></w:r></w:p>
            </w:body></w:document>"#
        );
        let styles = format!(
            r#"<w:styles xmlns:w="{WML_NS}">
                <w:style w:type="paragraph" w:default="1" w:styleId="Normal">
                    <w:rPr><w:rFonts w:ascii="Calibri" w:hAnsi="Calibri"/><w:sz w:val="24"/></w:rPr>
                </w:style>
                <w:style w:type="paragraph" w:styleId="Heading1">
                    <w:name w:val="heading 1"/>
                    <w:basedOn w:val="Normal"/>
                    <w:pPr><w:outlineLvl w:val="0"/></w:pPr>
                    <w:rPr><w:b/><w:sz w:val="28"/></w:rPr>
                </w:style>
                <w:style w:type="paragraph" w:styleId="TOC1">
                    <w:name w:val="toc 1"/>
                    <w:basedOn w:val="Normal"/>
                </w:style>
            </w:styles>"#
        );
        let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
        let pkg = build_test_pkg(&doc, &styles, &settings, None, None);
        let measurer = bundled_measurer();
        let layout =
            crate::layout_document_full(&pkg, &measurer, None, &crate::LayoutOptions::default())
                .expect("cached toc rPr size");
        let ps = collect_paragraphs(&layout, 0);
        assert!(!ps.is_empty());
        assert!(!ps[0].lines.is_empty());
        for run in ps[0].lines[0].runs.iter() {
            assert!(
                (run.font_size_pt - 11.0).abs() < 1e-4,
                "expected cached TOC1 pPr/rPr 11pt, got {}",
                run.font_size_pt
            );
        }
    }

    #[test]
    fn positional_tab_aligns_right_center_and_dot_leader() {
        let doc = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p>
                    <w:r><w:t>Left</w:t></w:r>
                    <w:r><w:ptab w:relativeTo="margin" w:alignment="right" w:leader="dot"/></w:r>
                    <w:r><w:t>RightEdge</w:t></w:r>
                </w:p>
                <w:p>
                    <w:pPr><w:ind w:left="720" w:right="720"/></w:pPr>
                    <w:r><w:ptab w:relativeTo="indent" w:alignment="center" w:leader="none"/></w:r>
                    <w:r><w:t>Centered</w:t></w:r>
                </w:p>
                <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
            </w:body></w:document>"#
        );
        let styles = format!(
            r#"<w:styles xmlns:w="{WML_NS}">
                <w:style w:type="paragraph" w:default="1" w:styleId="Normal">
                    <w:rPr><w:rFonts w:ascii="Calibri" w:hAnsi="Calibri"/><w:sz w:val="22"/></w:rPr>
                </w:style>
            </w:styles>"#
        );
        let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
        let pkg = build_test_pkg(&doc, &styles, &settings, None, None);
        let measurer = bundled_measurer();
        let layout =
            crate::layout_document_full(&pkg, &measurer, None, &crate::LayoutOptions::default())
                .expect("ptab layout");
        let ps = collect_paragraphs(&layout, 0);
        assert_eq!(ps.len(), 2);

        // Paragraph 0: margin width = (12240 - 2880)/20 = 468pt; right margin x = 72 + 468 = 540pt.
        let l0 = &ps[0].lines[0];
        let right_run = l0.runs.last().expect("right run");
        let right_end_x = right_run.x_pt + right_run.width_pt;
        assert!(
            (right_end_x - 540.0).abs() < 2.0,
            "expected right-aligned ptab end near 540pt, got {right_end_x}"
        );
        assert!(
            !l0.tab_leaders.is_empty() && l0.tab_leaders[0].leader == crate::TabStopLeader::Dot,
            "expected dot leader on ptab"
        );

        // Paragraph 1: centered relativeTo indent (col center is 72 + 234 = 306pt).
        let l1 = &ps[1].lines[0];
        let center_run = l1.runs.last().expect("center run");
        let mid_x = center_run.x_pt + center_run.width_pt * 0.5;
        assert!(
            (mid_x - 306.0).abs() < 2.0,
            "expected center-aligned ptab midpoint near 306pt, got {mid_x}"
        );
    }
}
