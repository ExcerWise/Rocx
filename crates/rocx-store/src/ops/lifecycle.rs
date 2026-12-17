//! Package-wide lifecycle operations (headers/footers, watermarks, protection, footnotes/endnotes).

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::sync::Arc;

use rocx_contracts::{
    CitationStyle, CustomPropertyType, DocumentCoreProperties, DocumentCustomProperty,
    HyphenationAcrossPageRule, HyphenationSettings, NodeId, ParagraphComposerMode, PartId,
    PrivacyScrubOptions, WordSpacingControl, validate_custom_properties_list,
};
use serde::{Deserialize, Serialize};

use crate::bibliography::{
    BibSource, MAX_BIB_SOURCES, read_bibliography_from_package,
    write_bibliography_to_package_with_parts,
};

use crate::errors::{StoreError, StoreRejection};
use crate::mail_merge::{
    MailMergeSettings, validate_mail_merge_settings, write_mail_merge_settings,
};
use crate::namespaces::{
    APP_PROPS_NS, CP_NS, CUSTOM_PROPS_NS, DC_NS, DCMITYPE_NS, DCTERMS_NS, PrefixTag, ROCX_EXT_NS,
    VT_NS, XSI_NS, XmlNamespace,
};
use crate::opc::{
    CONTENT_TYPE_CORE_PROPERTIES, CONTENT_TYPE_CUSTOM_PROPERTIES, CONTENT_TYPE_ENDNOTES,
    CONTENT_TYPE_EXTENDED_PROPERTIES, CONTENT_TYPE_FOOTER, CONTENT_TYPE_FOOTNOTES,
    CONTENT_TYPE_HEADER, CONTENT_TYPE_THEME, CONTENT_TYPE_WEB_SETTINGS, REL_TYPE_CORE_PROPERTIES,
    REL_TYPE_CUSTOM_PROPERTIES, REL_TYPE_ENDNOTES, REL_TYPE_EXTENDED_PROPERTIES, REL_TYPE_FOOTER,
    REL_TYPE_FOOTNOTES, REL_TYPE_HEADER, REL_TYPE_IMAGE, REL_TYPE_NUMBERING, REL_TYPE_THEME,
    REL_TYPE_WEB_SETTINGS, TargetMode, is_conventional_mime,
};
use crate::opc_names::{part_name_key, rels_part_for};
use crate::ops::formatting::{build_num_pr, update_paragraph_with_ppr_children};
use crate::ops::section::{
    CT_SECTPR_SEQUENCE, body_sect_pr, collect_mid_body_section_owners, find_body, sect_child,
    upsert_sect_child,
};
use crate::ops::text::{
    elem_utf16_len, is_skipped_inline, is_transparent_inline_wrapper, require_paragraph_editable,
    sdt_content_index, split_paragraph_runs_at, validate_inline_plain_text,
};
use crate::ops::{
    MAX_TWIPS_SIGNED, WmlBuilder, ancestor_sdt_lock, clone_subtree_fresh_ids, find_element_indexed,
    find_ppr, is_ppr, is_rpr, replace_element_in_part, subtree_has_revision_markup,
    validate_ncname, validate_non_empty_xml,
};
use crate::package::OoxmlPackage;
use crate::package_edit::{
    add_relationship, add_relationship_preserving_id, ensure_numbering_part, ensure_part,
    ensure_raw_part, remove_part, remove_relationship, update_settings_element_with,
    upsert_settings_element,
};
use crate::revision_view::DocumentProtectionEdit;
use crate::store::{NoteKind, StoryScope};
use crate::styles::ops::{
    resolve_style_num_pr, upsert_numbering_style_link, upsert_paragraph_style_num_links,
};
use crate::tree::{
    ElementMeta, NodeIdAllocator, NodeKind, OoxmlAttribute, OoxmlElement, OoxmlNode, OoxmlPart,
    OoxmlText, PartIndex,
};
use crate::xml::NamespaceBinding;
use crate::xml_util::{is_valid_xml_text, parse_i32_bytes};

const OFFICE_VML_NS: &str = "urn:schemas-microsoft-com:office:office";
const MAX_INLINE_DEPTH: usize = 32;

/// Header vs footer stream kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum HeaderFooterKind {
    /// Page header stream (`word/header*.xml`).
    Header,
    /// Page footer stream (`word/footer*.xml`).
    Footer,
}

impl HeaderFooterKind {
    pub(crate) const fn ref_local(self) -> &'static str {
        match self {
            Self::Header => "headerReference",
            Self::Footer => "footerReference",
        }
    }

    const fn root_local(self) -> &'static str {
        match self {
            Self::Header => "hdr",
            Self::Footer => "ftr",
        }
    }

    const fn content_type(self) -> &'static str {
        match self {
            Self::Header => CONTENT_TYPE_HEADER,
            Self::Footer => CONTENT_TYPE_FOOTER,
        }
    }

    const fn rel_type(self) -> &'static str {
        match self {
            Self::Header => REL_TYPE_HEADER,
            Self::Footer => REL_TYPE_FOOTER,
        }
    }

    const fn part_stem(self) -> &'static str {
        match self {
            Self::Header => "header",
            Self::Footer => "footer",
        }
    }
}

/// Header/footer slot type (`ST_HdrFtr`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum HeaderFooterType {
    /// Standard default header/footer (`w:type="default"`).
    #[default]
    Default,
    /// First-page header/footer (`w:type="first"`).
    First,
    /// Even-page header/footer (`w:type="even"`).
    Even,
}

impl HeaderFooterType {
    /// Returns the OOXML `w:type` token for this header/footer slot.
    #[must_use]
    pub const fn as_wml_str(self) -> &'static str {
        match self {
            Self::Default => "default",
            Self::First => "first",
            Self::Even => "even",
        }
    }
}

/// Watermark specification written to section default header(s).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum WatermarkSpec {
    /// Clears watermark content from target section header(s).
    None,
    /// Diagonal or horizontal VML text watermark.
    Text {
        /// Visible watermark text string.
        text: String,
        /// Optional font family name (defaults to `Calibri`).
        font_family: Option<String>,
        /// Optional 6-hex RGB color without `#` (defaults to `C0C0C0`).
        color_hex: Option<String>,
        /// Diagonal rotation when `true`, horizontal when `false`.
        diagonal: bool,
        /// Semi-transparent opacity when `true`.
        semitransparent: bool,
    },
    /// Picture watermark embedded into `word/media/*` and referenced by the header.
    Picture {
        /// Raw raster/image payload bytes.
        image_bytes: Vec<u8>,
        /// Image MIME type (for example `image/png` or `image/jpeg`).
        content_type: String,
        /// Applies Word washout brightness/contrast styling when `true`.
        washout: bool,
        /// Optional scaling percentage (`10..=500`); `None` uses `auto` (`468pt`).
        #[serde(default)]
        scale_pct: Option<u16>,
    },
}

/// Footnote or endnote placement position (`ST_FtnPos` / `ST_EdnPos`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum NotePosition {
    /// Bottom of each page (`pageBottom`, footnotes).
    PageBottom,
    /// Immediately beneath page text (`beneathText`, footnotes).
    BeneathText,
    /// End of section (`sectEnd`, endnotes).
    SectEnd,
    /// End of document (`docEnd`, endnotes).
    DocEnd,
}

impl NotePosition {
    /// Returns the OOXML `w:val` token for `<w:pos>`.
    #[must_use]
    pub const fn as_wml_str(self) -> &'static str {
        match self {
            Self::PageBottom => "pageBottom",
            Self::BeneathText => "beneathText",
            Self::SectEnd => "sectEnd",
            Self::DocEnd => "docEnd",
        }
    }
}

/// Note numbering format (`ST_NumberFormat`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum NoteNumberFormat {
    /// `1, 2, 3, ...`
    Decimal,
    /// `i, ii, iii, ...`
    LowerRoman,
    /// `I, II, III, ...`
    UpperRoman,
    /// `a, b, c, ...`
    LowerLetter,
    /// `A, B, C, ...`
    UpperLetter,
    /// `*, †, ‡, §, ...`
    Chicago,
}

impl NoteNumberFormat {
    /// Returns the OOXML `w:val` token for `<w:numFmt>`.
    #[must_use]
    pub const fn as_wml_str(self) -> &'static str {
        match self {
            Self::Decimal => "decimal",
            Self::LowerRoman => "lowerRoman",
            Self::UpperRoman => "upperRoman",
            Self::LowerLetter => "lowerLetter",
            Self::UpperLetter => "upperLetter",
            Self::Chicago => "chicago",
        }
    }
}

/// Note numbering restart rule (`ST_RestartNumber`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum NoteRestartRule {
    /// Continuous numbering throughout document (`continuous`).
    Continuous,
    /// Restart numbering at each section (`eachSect`).
    EachSect,
    /// Restart numbering on each page (`eachPage`).
    EachPage,
}

impl NoteRestartRule {
    /// Returns the OOXML `w:val` token for `<w:numRestart>`.
    #[must_use]
    pub const fn as_wml_str(self) -> &'static str {
        match self {
            Self::Continuous => "continuous",
            Self::EachSect => "eachSect",
            Self::EachPage => "eachPage",
        }
    }
}

/// 12-slot DrawingML color scheme (`a:clrScheme`) specification for [`LifecycleOp::ApplyTheme`].
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ThemeColorSchemeSpec {
    /// Name attribute written to `<a:clrScheme name="...">`.
    pub name: String,
    /// Dark 1 (`a:dk1`, 6-digit hex RGB without `#`).
    pub dk1: String,
    /// Light 1 (`a:lt1`, 6-digit hex RGB without `#`).
    pub lt1: String,
    /// Dark 2 (`a:dk2`, 6-digit hex RGB without `#`).
    pub dk2: String,
    /// Light 2 (`a:lt2`, 6-digit hex RGB without `#`).
    pub lt2: String,
    /// Accent 1 (`a:accent1`, 6-digit hex RGB without `#`).
    pub accent1: String,
    /// Accent 2 (`a:accent2`, 6-digit hex RGB without `#`).
    pub accent2: String,
    /// Accent 3 (`a:accent3`, 6-digit hex RGB without `#`).
    pub accent3: String,
    /// Accent 4 (`a:accent4`, 6-digit hex RGB without `#`).
    pub accent4: String,
    /// Accent 5 (`a:accent5`, 6-digit hex RGB without `#`).
    pub accent5: String,
    /// Accent 6 (`a:accent6`, 6-digit hex RGB without `#`).
    pub accent6: String,
    /// Hyperlink (`a:hlink`, 6-digit hex RGB without `#`).
    pub hlink: String,
    /// Followed hyperlink (`a:folHlink`, 6-digit hex RGB without `#`).
    pub fol_hlink: String,
}

/// DrawingML font scheme (`a:fontScheme`) specification for [`LifecycleOp::ApplyTheme`].
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ThemeFontSchemeSpec {
    /// Name attribute written to `<a:fontScheme name="...">`.
    pub name: String,
    /// Major (heading) Latin typeface (`a:majorFont/a:latin/@typeface`).
    pub major_latin: String,
    /// Minor (body) Latin typeface (`a:minorFont/a:latin/@typeface`).
    pub minor_latin: String,
    /// Optional major East Asian typeface (`a:majorFont/a:ea/@typeface`).
    pub major_east_asia: Option<String>,
    /// Optional minor East Asian typeface (`a:minorFont/a:ea/@typeface`).
    pub minor_east_asia: Option<String>,
    /// Optional major complex-script typeface (`a:majorFont/a:cs/@typeface`).
    pub major_cs: Option<String>,
    /// Optional minor complex-script typeface (`a:minorFont/a:cs/@typeface`).
    pub minor_cs: Option<String>,
}

/// Read-only summary of OOXML extended application properties (`docProps/app.xml`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct AppPropertiesSummary {
    /// `<Application>`
    pub application: Option<String>,
    /// `<AppVersion>`
    pub app_version: Option<String>,
    /// `<Template>`
    pub template: Option<String>,
    /// `<Company>`
    pub company: Option<String>,
    /// `<Pages>`
    pub pages: Option<u32>,
    /// `<Words>`
    pub words: Option<u32>,
    /// `<Characters>`
    pub characters: Option<u32>,
    /// `<CharactersWithSpaces>`
    pub characters_with_spaces: Option<u32>,
    /// `<Paragraphs>`
    pub paragraphs: Option<u32>,
    /// `<Lines>`
    pub lines: Option<u32>,
}

/// Single level specification inside [`MultilevelListSpec`] (`w:lvl`).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct MultilevelListLevelSpec {
    /// Zero-based level index (`0..=8`).
    pub ilvl: u8,
    /// Starting ordinal (`w:start/@w:val`).
    pub start: u32,
    /// OOXML `ST_NumberFormat` token (`decimal`, `upperRoman`, `lowerLetter`, etc.).
    pub num_fmt: String,
    /// Optional ISO/IEC 29500-1 `w:numFmt/@w:format` string when `num_fmt == "custom"`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub custom_format: Option<String>,
    /// Level marker template (`w:lvlText/@w:val`, bounded to `<= 64` characters).
    pub lvl_text: String,
    /// Marker alignment (`left`, `center`, `right`).
    pub lvl_jc: String,
    /// Marker suffix (`tab`, `space`, `nothing`).
    pub suff: String,
    /// Legal numbering flag (`w:isLgl`).
    pub is_lgl: bool,
    /// Optional 1-based parent level trigger (`w:lvlRestart/@w:val`; `0` = never restart).
    pub lvl_restart: Option<u8>,
    /// Optional linked paragraph style (`w:pStyle/@w:val`, e.g. `Heading1..Heading9`).
    pub linked_style_id: Option<String>,
    /// Left indent in non-negative twips (`w:pPr/w:ind/@w:left`).
    pub indent_left_twips: i32,
    /// Hanging indent in non-negative twips (`w:pPr/w:ind/@w:hanging`).
    pub hanging_twips: i32,
}

/// Multilevel or chapter numbering list specification for [`LifecycleOp::DefineMultilevelList`].
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct MultilevelListSpec {
    /// Optional display name (`w:abstractNum/w:name` and numbering style name).
    pub name: Option<String>,
    /// Optional named numbering style ID (`<w:style w:type="numbering" w:styleId="...">` + `w:styleLink`).
    pub style_id: Option<String>,
    /// Level specifications (`1..=9` entries with unique `ilvl` in `0..=8`).
    pub levels: Vec<MultilevelListLevelSpec>,
}

impl MultilevelListSpec {
    /// Constructs a built-in multilevel or chapter numbering preset (`decimalOutline`,
    /// `headingChapter`, `chapterPrefix`, `legal`, `romanAlpha`).
    #[must_use]
    pub fn preset(preset_id: &str) -> Option<Self> {
        match preset_id {
            "decimalOutline" => Some(Self {
                name: Some("Decimal Outline".to_owned()),
                style_id: None,
                levels: (0..9_u8)
                    .map(|ilvl| MultilevelListLevelSpec {
                        ilvl,
                        start: 1,
                        num_fmt: "decimal".to_owned(),
                        custom_format: None,
                        lvl_text: dotted_placeholder_pattern(ilvl),
                        lvl_jc: "left".to_owned(),
                        suff: "tab".to_owned(),
                        is_lgl: false,
                        lvl_restart: None,
                        linked_style_id: None,
                        indent_left_twips: 360 * (i32::from(ilvl) + 1),
                        hanging_twips: 360,
                    })
                    .collect(),
            }),
            "headingChapter" => Some(Self {
                name: Some("Heading Chapter".to_owned()),
                style_id: None,
                levels: (0..9_u8)
                    .map(|ilvl| MultilevelListLevelSpec {
                        ilvl,
                        start: 1,
                        num_fmt: "decimal".to_owned(),
                        custom_format: None,
                        lvl_text: dotted_placeholder_pattern(ilvl),
                        lvl_jc: "left".to_owned(),
                        suff: "space".to_owned(),
                        is_lgl: false,
                        lvl_restart: None,
                        linked_style_id: Some(format!("Heading{}", ilvl + 1)),
                        indent_left_twips: 0,
                        hanging_twips: 0,
                    })
                    .collect(),
            }),
            "chapterPrefix" => Some(Self {
                name: Some("Chapter Prefix".to_owned()),
                style_id: None,
                levels: (0..9_u8)
                    .map(|ilvl| MultilevelListLevelSpec {
                        ilvl,
                        start: 1,
                        num_fmt: "decimal".to_owned(),
                        custom_format: None,
                        lvl_text: if ilvl == 0 {
                            "Chapter %1".to_owned()
                        } else {
                            dotted_placeholder_pattern(ilvl)
                        },
                        lvl_jc: "left".to_owned(),
                        suff: "space".to_owned(),
                        is_lgl: false,
                        lvl_restart: None,
                        linked_style_id: Some(format!("Heading{}", ilvl + 1)),
                        indent_left_twips: 0,
                        hanging_twips: 0,
                    })
                    .collect(),
            }),
            "legal" => Some(Self {
                name: Some("Legal".to_owned()),
                style_id: None,
                levels: (0..9_u8)
                    .map(|ilvl| {
                        let (num_fmt, lvl_text, is_lgl) = match ilvl {
                            0 => ("upperRoman", "Article %1".to_owned(), false),
                            1 => ("decimalZero", "Section %1.%2".to_owned(), true),
                            _ => ("decimal", dotted_placeholder_pattern(ilvl), true),
                        };
                        MultilevelListLevelSpec {
                            ilvl,
                            start: 1,
                            num_fmt: num_fmt.to_owned(),
                            custom_format: None,
                            lvl_text,
                            lvl_jc: "left".to_owned(),
                            suff: "tab".to_owned(),
                            is_lgl,
                            lvl_restart: None,
                            linked_style_id: None,
                            indent_left_twips: 360 * (i32::from(ilvl) + 1),
                            hanging_twips: 360,
                        }
                    })
                    .collect(),
            }),
            "romanAlpha" => {
                const FORMATS: [&str; 9] = [
                    "upperRoman",
                    "upperLetter",
                    "decimal",
                    "lowerLetter",
                    "lowerRoman",
                    "decimal",
                    "lowerLetter",
                    "lowerRoman",
                    "decimal",
                ];
                Some(Self {
                    name: Some("Roman / Alpha".to_owned()),
                    style_id: None,
                    levels: (0..9_u8)
                        .map(|ilvl| {
                            let idx = usize::from(ilvl);
                            let lvl_text = if (5..=7).contains(&ilvl) {
                                format!("(%{})", ilvl + 1)
                            } else {
                                format!("%{}.", ilvl + 1)
                            };
                            MultilevelListLevelSpec {
                                ilvl,
                                start: 1,
                                num_fmt: FORMATS[idx].to_owned(),
                                custom_format: None,
                                lvl_text,
                                lvl_jc: "left".to_owned(),
                                suff: "tab".to_owned(),
                                is_lgl: false,
                                lvl_restart: None,
                                linked_style_id: None,
                                indent_left_twips: 720 * (i32::from(ilvl) + 1),
                                hanging_twips: 360,
                            }
                        })
                        .collect(),
                })
            }
            _ => None,
        }
    }
}

mod unlink_previous;
use self::unlink_previous::{
    apply_create_hf, apply_delete_hf, apply_link_to_previous, apply_set_section_furniture_options,
    apply_unlink_from_previous, collect_sections, default_sect_pr, dotted_placeholder_pattern,
    find_hf_ref, map_store_err, relative_from_word_dir, update_section_at, wml_flag_element,
};
pub(crate) use self::unlink_previous::{
    is_part_targeted_by_any_rel, part_exists_case_insensitive, push_unique_part,
};

mod watermark;
use self::watermark::{
    apply_set_document_protection, apply_set_watermark, note_element_names, note_part_meta,
};

mod note;
pub(crate) use self::note::{
    allocate_positive_note_id, ensure_notes_part_with_separators, resolve_notes_part_id,
};
use self::note::{apply_delete_note, apply_insert_note, apply_set_note_properties};

mod upsert_theme_root;
#[cfg(test)]
use self::upsert_theme_root::normalize_hex_rgb6;
use self::upsert_theme_root::{
    apply_set_mirror_margins, apply_set_page_background, apply_theme, collect_elem_text,
    core_prop_field_index, core_prop_values, push_settings_outcome_parts,
    resolve_root_metadata_part,
};

mod upsert_core_properties;
use self::upsert_core_properties::{
    apply_set_core_properties, apply_set_custom_properties, apply_set_default_tab_stop,
    apply_set_paragraph_composer, wml_val_element,
};
pub use self::upsert_core_properties::{
    read_app_properties_summary, read_core_language, read_core_properties, read_custom_properties,
    read_default_tab_stop_twips, read_paragraph_composer,
};

mod multilevel_lvl_element;
pub use self::multilevel_lvl_element::read_hyphenation_settings;
use self::multilevel_lvl_element::{
    apply_num_pr_updates_to_main, apply_set_hyphenation_settings, apply_set_mail_merge_settings,
    build_multilevel_lvl_element, find_numbering_part_ref, strip_stale_abstract_style_link,
    validate_multilevel_list_spec,
};
pub(crate) use self::multilevel_lvl_element::{
    insert_abstract_and_num_in_order, next_unused_wml_id,
};

mod lifecycle_op;
pub(crate) use self::lifecycle_op::apply_lifecycle_op;
#[cfg(test)]
use self::lifecycle_op::collect_paragraphs_in_order;
pub use self::lifecycle_op::list_numbering_definitions;

mod recompute_app_properties;
use self::recompute_app_properties::{
    apply_delete_bib_source, apply_recompute_app_properties_op, apply_set_citation_style,
    apply_set_web_settings_op, apply_upsert_bib_source,
};
pub use self::recompute_app_properties::{
    read_web_settings, recompute_app_properties, write_web_settings,
};

/// Summary of one `<w:num>` / `<w:abstractNum>` definition read from `word/numbering.xml` and `word/styles.xml`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NumberingDefinitionSummary {
    pub num_id: String,
    pub abstract_num_id: String,
    pub name: Option<String>,
    pub style_id: Option<String>,
    pub multi_level_type: Option<String>,
    pub levels: Vec<MultilevelListLevelSpec>,
    pub linked_styles: Vec<(u8, String)>,
}

mod serde_boxed_package {
    use rocx_contracts::ResourceLimits;
    use serde::{Deserializer, Serializer, de::Error as _};

    use crate::package::OoxmlPackage;

    pub(super) fn serialize<S: Serializer>(
        pkg: &OoxmlPackage,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        let bytes = pkg
            .to_bytes()
            .map_err(|err| serde::ser::Error::custom(err.to_string()))?;
        serializer.serialize_bytes(&bytes)
    }

    pub(super) fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Box<OoxmlPackage>, D::Error> {
        let bytes: Vec<u8> = serde::Deserialize::deserialize(deserializer)?;
        let (pkg, _) =
            OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).map_err(D::Error::custom)?;
        Ok(Box::new(pkg))
    }
}

/// Atomic package-level lifecycle operation executed through `TreePackageStore::apply_lifecycle_op`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum LifecycleOp {
    /// Creates a header or footer part, OPC relationship, `[Content_Types]` override, and section reference.
    CreateHeaderFooter {
        /// Zero-based section index in `word/document.xml`.
        section_index: usize,
        /// Header vs footer stream.
        kind: HeaderFooterKind,
        /// Slot type (`default`, `first`, `even`).
        hf_type: HeaderFooterType,
    },
    /// Removes a section's header/footer reference and garbage-collects orphaned parts/relationships.
    DeleteHeaderFooter {
        /// Zero-based section index in `word/document.xml`.
        section_index: usize,
        /// Header vs footer stream.
        kind: HeaderFooterKind,
        /// Slot type (`default`, `first`, `even`).
        hf_type: HeaderFooterType,
    },
    /// Links `section_index`'s header/footer slot to inherit from the previous section.
    LinkToPrevious {
        /// Zero-based section index (`>= 1`).
        section_index: usize,
        /// Header vs footer stream.
        kind: HeaderFooterKind,
        /// Slot type (`default`, `first`, `even`).
        hf_type: HeaderFooterType,
    },
    /// Unlinks `section_index`'s header/footer slot into an independent part.
    UnlinkFromPrevious {
        /// Zero-based section index (`>= 1`).
        section_index: usize,
        /// Header vs footer stream.
        kind: HeaderFooterKind,
        /// Slot type (`default`, `first`, `even`).
        hf_type: HeaderFooterType,
    },
    /// Configures `w:evenAndOddHeaders` in `word/settings.xml` and/or `w:titlePg` on target section(s).
    SetSectionFurnitureOptions {
        /// Enables/disables `<w:evenAndOddHeaders/>` in `word/settings.xml`.
        even_and_odd_headers: Option<bool>,
        /// Enables/disables `<w:titlePg/>` in `<w:sectPr>`.
        different_first_page: Option<bool>,
        /// Optional zero-based section index (`None` updates all sections for `different_first_page`).
        section_index: Option<usize>,
    },
    /// Sets or clears a text or picture watermark in the default header of target section(s).
    SetWatermark {
        /// Watermark payload or `WatermarkSpec::None` to clear.
        spec: WatermarkSpec,
        /// Optional zero-based section index (`None` targets document sections).
        section_index: Option<usize>,
    },
    /// Writes or removes `<w:documentProtection>` in `word/settings.xml` (`CT_Settings` order).
    SetDocumentProtection {
        /// Requested protection edit restriction (`ST_DocProtect`).
        edit: DocumentProtectionEdit,
        /// Whether protection enforcement is active (`@w:enforcement`).
        enforced: bool,
        /// Optional `@w:formatting` restriction flag.
        formatting_restrictions: Option<bool>,
    },
    /// Creates a footnote or endnote (`word/footnotes.xml` or `word/endnotes.xml` on demand) and inserts its body reference.
    InsertNote {
        /// Footnote vs endnote stream.
        note_kind: NoteKind,
        /// Target body paragraph [`NodeId`].
        paragraph_id: NodeId,
        /// UTF-16 insertion offset inside `paragraph_id`.
        offset: usize,
        /// Initial note body plain text.
        text: String,
    },
    /// Removes a footnote/endnote definition and all matching body references atomically.
    DeleteNote {
        /// Footnote vs endnote stream.
        note_kind: NoteKind,
        /// Positive `w:id` of the note to remove.
        note_id: i32,
    },
    /// Updates `<w:footnotePr>` or `<w:endnotePr>` in `word/settings.xml` (`None`) or a specific `<w:sectPr>` (`Some`).
    SetNoteProperties {
        /// Footnote vs endnote properties.
        note_kind: NoteKind,
        /// Optional zero-based section index (`None` writes to `word/settings.xml`).
        section_index: Option<usize>,
        /// Optional note placement (`w:pos`).
        position: Option<NotePosition>,
        /// Optional numbering format (`w:numFmt`).
        number_format: Option<NoteNumberFormat>,
        /// Optional starting number (`w:numStart`, `>= 1`).
        start_at: Option<u32>,
        /// Optional numbering restart rule (`w:numRestart`).
        restart: Option<NoteRestartRule>,
    },
    /// Creates or updates `word/theme/theme1.xml` (plus OPC relationship and content type) atomically.
    ApplyTheme {
        /// Optional theme display name written to `<a:theme name="...">`.
        name: Option<String>,
        /// Optional replacement `<a:clrScheme>` 12-color palette.
        colors: Option<Box<ThemeColorSchemeSpec>>,
        /// Optional replacement `<a:fontScheme>` major/minor typefaces.
        fonts: Option<Box<ThemeFontSchemeSpec>>,
    },
    /// Toggles `<w:mirrorMargins/>` in `word/settings.xml`.
    SetMirrorMargins(bool),
    /// Sets or clears `<w:background w:color="..."/>` in `word/document.xml` and
    /// `<w:displayBackgroundShape/>` in `word/settings.xml`.
    SetPageBackground {
        /// 6-digit uppercase/lowercase hex RGB without `#`, or `None` to clear page color.
        color_hex: Option<String>,
    },
    /// Creates or updates `docProps/core.xml` (plus `_rels/.rels` and `[Content_Types].xml`) atomically.
    SetCoreProperties(DocumentCoreProperties),
    /// Creates or updates `docProps/custom.xml` (plus `_rels/.rels` and `[Content_Types].xml`) atomically.
    SetCustomProperties(Vec<DocumentCustomProperty>),
    /// Sets or updates `rocxParagraphComposer` in `word/settings.xml` `<w:compat>`.
    SetParagraphComposer(ParagraphComposerMode),
    /// Sets or updates `<w:defaultTabStop w:val="..."/>` in `word/settings.xml`.
    SetDefaultTabStop {
        /// Default tab stop interval in twips (`1..=31_680`).
        twips: i32,
    },
    /// Updates automatic hyphenation (`w:autoHyphenation`, `w:consecutiveHyphenLimit`,
    /// `w:hyphenationZone`, `w:doNotHyphenateCaps`) and Keep-Standard `rocxHyphenation*` /
    /// `rocxWordSpacing*` compat settings in `word/settings.xml`.
    SetHyphenationSettings(HyphenationSettings),
    /// Inserts, updates, or clears `<w:mailMerge>` in `word/settings.xml`.
    SetMailMergeSettings(Option<Box<MailMergeSettings>>),
    /// Defines a multilevel or chapter-numbered list in `word/numbering.xml` (and optionally
    /// links named list / heading styles in `word/styles.xml`) and applies it to paragraphs.
    DefineMultilevelList {
        /// Multilevel list definition specification.
        spec: MultilevelListSpec,
        /// Body paragraph [`NodeId`]s to assign `(numId, initial_level)`.
        apply_to_paragraphs: Vec<NodeId>,
        /// Zero-based initial list level (`0..=8`) assigned to `apply_to_paragraphs`.
        initial_level: u8,
    },
    /// Restarts numbering at `start_value` via a sibling `<w:num>` + `<w:lvlOverride>/<w:startOverride>`
    /// or continues numbering by reconnecting to the nearest preceding list with the same `abstractNumId`.
    SetListNumberingValue {
        /// Target body paragraph [`NodeId`].
        paragraph_id: NodeId,
        /// `true` to restart with `start_value`; `false` to continue from preceding list.
        restart: bool,
        /// Starting ordinal (`0..=999_999`) when `restart == true`.
        start_value: u32,
    },
    /// Inserts or updates a bibliographic source in the document's `customXml` bibliography part.
    UpsertBibSource {
        /// Validated bibliographic source record keyed by `source.tag`.
        source: BibSource,
    },
    /// Deletes the bibliographic source identified by `tag` from `customXml`.
    DeleteBibSource {
        /// Source tag to remove.
        tag: String,
    },
    /// Updates the document-wide bibliography citation style (`SelectedStyle` / `StyleName`) in `customXml`.
    SetCitationStyle {
        /// Target citation style.
        style: CitationStyle,
    },
    /// Inserts `<w:subDoc r:id="..."/>` in `w:body` and creates its `External` `REL_TYPE_SUBDOCUMENT` link.
    InsertSubDocument {
        /// Optional top-level `w:body` block `NodeId` to insert after (`None` appends before trailing `w:sectPr`).
        insert_after_block_id: Option<NodeId>,
        /// Target path stored verbatim in the external OPC relationship (never fetched on open).
        target_path: String,
    },
    /// Removes `<w:subDoc r:id="..."/>` and its `REL_TYPE_SUBDOCUMENT` relationship atomically.
    RemoveSubDocument {
        /// Relationship `r:id` of the linked subdocument to unlink.
        rel_id: String,
    },
    /// Atomically reorders existing `<w:subDoc>` nodes inside `w:body` to match `rel_ids`.
    ReorderSubDocuments {
        /// Complete permutation of active subdocument relationship IDs.
        rel_ids: Vec<String>,
    },
    /// Unlinks one `<w:subDoc>` inline by replacing it with remapped blocks from `subdoc_package`.
    ReplaceSubDocumentWithBlocks {
        /// Relationship `r:id` of the `<w:subDoc>` entry to replace inline.
        rel_id: String,
        /// Already-loaded subdocument package whose body blocks and resources are merged inline.
        #[serde(with = "serde_boxed_package")]
        subdoc_package: Box<OoxmlPackage>,
        /// When `true`, inserts a `nextPage` section break separating the unlinked chapter.
        insert_section_break: bool,
    },
    /// Audits and strips selected identifying metadata, comments, revisions, RSIDs,
    /// printer/author settings, and embedded JPEG/PNG image metadata atomically.
    ScrubPrivacyMetadata(PrivacyScrubOptions),
    /// Recomputes `docProps/app.xml` statistics (`Pages`, `Words`, `Characters`, `CharactersWithSpaces`, `Paragraphs`, `Lines`, `Application`, `AppVersion`).
    RecomputeAppProperties {
        /// Optional laid-out page count override; computed from breaks when `None`.
        page_count: Option<u32>,
        /// Optional laid-out line count override; estimated from paragraphs/breaks when `None`.
        line_count: Option<u32>,
    },
    /// Creates or updates `word/webSettings.xml` (`w:optimizeForBrowser`, `w:allowPNG`, `w:divs`, etc.).
    SetWebSettings(WebSettingsSpec),
}

#[derive(Debug, Clone)]
pub(crate) struct LifecycleSummary {
    pub story: StoryScope,
    pub dirty_nodes: Vec<NodeId>,
    pub created_nodes: Vec<NodeId>,
    pub deleted_nodes: Vec<NodeId>,
    pub touched_parts: Vec<PartId>,
}

#[derive(Debug, Clone)]
enum SectionLocation {
    MidBodyParagraph {
        paragraph_id: NodeId,
        sect: Arc<OoxmlElement>,
    },
    BodyTrailing {
        sect: Option<Arc<OoxmlElement>>,
    },
}

impl SectionLocation {
    fn sect(&self) -> Option<&Arc<OoxmlElement>> {
        match self {
            Self::MidBodyParagraph { sect, .. } => Some(sect),
            Self::BodyTrailing { sect } => sect.as_ref(),
        }
    }
}

fn build_pict_wrapper(
    header_part: &OoxmlPart,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
    include_rels_ns: bool,
    children: Vec<OoxmlNode>,
) -> Arc<OoxmlElement> {
    let existing_bindings = header_part.root.namespace_bindings();
    let mut bindings = Vec::new();
    if builder.needs_wml_binding {
        bindings.push(NamespaceBinding {
            prefix: "w".to_owned(),
            namespace: XmlNamespace::Wml,
        });
    }
    if !existing_bindings
        .iter()
        .any(|b| b.prefix == "v" && b.namespace == XmlNamespace::Vml)
    {
        bindings.push(NamespaceBinding {
            prefix: "v".to_owned(),
            namespace: XmlNamespace::Vml,
        });
    }
    let office_ns = XmlNamespace::from_uri(OFFICE_VML_NS);
    if !existing_bindings
        .iter()
        .any(|b| b.prefix == "o" && b.namespace == office_ns)
    {
        bindings.push(NamespaceBinding {
            prefix: "o".to_owned(),
            namespace: office_ns,
        });
    }
    if include_rels_ns
        && !existing_bindings
            .iter()
            .any(|b| b.prefix == "r" && b.namespace == XmlNamespace::Rels)
    {
        bindings.push(NamespaceBinding {
            prefix: "r".to_owned(),
            namespace: XmlNamespace::Rels,
        });
    }
    Arc::new(OoxmlElement {
        id: alloc.alloc(),
        kind: NodeKind::Generic,
        prefix_tag: builder.prefix_tag,
        namespace: XmlNamespace::Wml,
        local_name: Arc::from("pict"),
        meta: ElementMeta::from_parts(builder.custom_prefix.clone(), Arc::from(bindings)),
        attributes: Box::new([]),
        children: children.into_boxed_slice(),
    })
}

struct TextWatermarkConfig<'a> {
    text: &'a str,
    font: &'a str,
    color: &'a str,
    diagonal: bool,
    semitransparent: bool,
}

struct NotePropsArgs {
    note_kind: NoteKind,
    section_index: Option<usize>,
    position: Option<NotePosition>,
    number_format: Option<NoteNumberFormat>,
    start_at: Option<u32>,
    restart: Option<NoteRestartRule>,
}

const MAX_THEME_FONT_NAME_LEN: usize = 64;

#[derive(Debug, Clone)]
struct DmlBuilder {
    prefix_tag: PrefixTag,
    custom_prefix: Option<Arc<str>>,
}

impl DmlBuilder {
    fn for_part(part: &OoxmlPart) -> Self {
        Self::for_bindings(part.root.namespace_bindings())
    }

    fn for_bindings(bindings: &[NamespaceBinding]) -> Self {
        if bindings
            .iter()
            .any(|b| b.prefix == "a" && b.namespace == XmlNamespace::DrawingMl)
        {
            return Self {
                prefix_tag: PrefixTag::A,
                custom_prefix: None,
            };
        }
        if let Some(bound) = bindings
            .iter()
            .find(|b| !b.prefix.is_empty() && b.namespace == XmlNamespace::DrawingMl)
        {
            return Self {
                prefix_tag: PrefixTag::Custom,
                custom_prefix: Some(Arc::from(bound.prefix.as_str())),
            };
        }
        if bindings
            .iter()
            .any(|b| b.prefix.is_empty() && b.namespace == XmlNamespace::DrawingMl)
        {
            return Self {
                prefix_tag: PrefixTag::None,
                custom_prefix: None,
            };
        }
        Self {
            prefix_tag: PrefixTag::A,
            custom_prefix: None,
        }
    }

    fn elem(
        &self,
        alloc: &mut NodeIdAllocator,
        local_name: &str,
        attributes: Vec<OoxmlAttribute>,
        children: Vec<OoxmlNode>,
    ) -> Arc<OoxmlElement> {
        Arc::new(OoxmlElement {
            id: alloc.alloc(),
            kind: NodeKind::Generic,
            prefix_tag: self.prefix_tag,
            namespace: XmlNamespace::DrawingMl,
            local_name: Arc::from(local_name),
            meta: ElementMeta::from_parts(self.custom_prefix.clone(), Arc::from([])),
            attributes: attributes.into_boxed_slice(),
            children: children.into_boxed_slice(),
        })
    }
}

const CORE_PROP_SPECS: [(&str, &str, &str, bool); 9] = [
    (DC_NS, "dc", "title", false),
    (DC_NS, "dc", "subject", false),
    (DC_NS, "dc", "creator", false),
    (CP_NS, "cp", "keywords", false),
    (DC_NS, "dc", "description", false),
    (CP_NS, "cp", "category", false),
    (CP_NS, "cp", "lastModifiedBy", false),
    (DCTERMS_NS, "dcterms", "created", true),
    (DCTERMS_NS, "dcterms", "modified", true),
];

const CUSTOM_PROP_FMTID: &str = "{D5CDD505-2E9C-101B-9397-08002B2CF9AE}";

const ROCX_PARAGRAPH_COMPOSER_NAME: &str = "rocxParagraphComposer";

const ROCX_HYPH_COMPAT_LEGACY_URI: &str = "https://rocx.dev/ooxml/compat";
const ROCX_HYPH_MIN_WORD_LEN: &str = "rocxHyphenationMinWordLength";
const ROCX_HYPH_MIN_LEADING: &str = "rocxHyphenationMinLeadingChars";
const ROCX_HYPH_MIN_TRAILING: &str = "rocxHyphenationMinTrailingChars";
const ROCX_HYPH_ACROSS_PAGE: &str = "rocxHyphenationAcrossPageRule";
const ROCX_WS_ENABLED: &str = "rocxWordSpacingEnabled";
const ROCX_WS_MIN_PCT: &str = "rocxWordSpacingMinPct";
const ROCX_WS_DESIRED_PCT: &str = "rocxWordSpacingDesiredPct";
const ROCX_WS_MAX_PCT: &str = "rocxWordSpacingMaxPct";

const MAX_LIST_ORDINAL: u32 = 999_999;
const MAX_LVL_TEXT_CHARS: usize = 64;
const ALLOWED_NUM_FORMATS: &[&str] = &[
    "decimal",
    "decimalZero",
    "upperRoman",
    "lowerRoman",
    "upperLetter",
    "lowerLetter",
    "ordinal",
    "cardinalText",
    "ordinalText",
    "hex",
    "chicago",
    "numberInDash",
    "bullet",
    "none",
    "ganada",
    "chosung",
    "koreanDigital",
    "koreanDigital2",
    "koreanCounting",
    "koreanLegal",
    "aiueo",
    "aiueoFullWidth",
    "iroha",
    "irohaFullWidth",
    "japaneseCounting",
    "japaneseDigitalTenThousand",
    "japaneseLegal",
    "ideographDigital",
    "chineseCounting",
    "chineseCountingThousand",
    "chineseLegalSimplified",
    "ideographTraditional",
    "ideographZodiac",
    "ideographZodiacTraditional",
    "ideographLegalTraditional",
    "taiwaneseCounting",
    "taiwaneseCountingThousand",
    "taiwaneseDigital",
    "hebrew1",
    "hebrew2",
    "arabicAlpha",
    "arabicAbjad",
    "hindiVowels",
    "hindiConsonants",
    "hindiNumbers",
    "hindiCounting",
    "thaiLetters",
    "thaiNumbers",
    "thaiCounting",
    "vietnameseCounting",
    "russianLower",
    "lowerRussian",
    "russianUpper",
    "upperRussian",
    "bahtText",
    "dollarText",
    "bulgarian",
    "lowerBulgarian",
    "bulgarianLower",
    "decimalFullWidth",
    "decimalFullWidth2",
    "decimalHalfWidth",
    "decimalEnclosedCircle",
    "decimalEnclosedCircleChinese",
    "decimalEnclosedFullstop",
    "decimalEnclosedParen",
    "ideographEnclosedCircle",
    "custom",
];

struct StyleNumberingLinks {
    num_style_by_num_id: BTreeMap<String, String>,
    para_links_by_num_id: BTreeMap<String, Vec<(u8, String)>>,
}

/// One `<w:div>` HTML division entry inside `word/webSettings.xml` (`<w:divs>`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct WebDivSpec {
    /// Division identifier (`w:div/@w:id`).
    pub id: String,
    /// Blockquote flag (`<w:blockQuote/>`).
    pub block_quote: bool,
    /// Body div flag (`<w:bodyDiv/>`).
    pub body_div: bool,
    /// Left margin in twips (`<w:marLeft w:val="..."/>`).
    pub mar_left_twips: Option<i32>,
    /// Right margin in twips (`<w:marRight w:val="..."/>`).
    pub mar_right_twips: Option<i32>,
    /// Top margin in twips (`<w:marTop w:val="..."/>`).
    pub mar_top_twips: Option<i32>,
    /// Bottom margin in twips (`<w:marBottom w:val="..."/>`).
    pub mar_bottom_twips: Option<i32>,
    /// Nested `<w:divsChild>/<w:div>` containers.
    pub children: Vec<WebDivSpec>,
}

/// WordprocessingML Web Publishing settings stored in `word/webSettings.xml`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct WebSettingsSpec {
    /// Nested `<w:divs>` division entries.
    pub divs: Vec<WebDivSpec>,
    /// HTML character encoding (`<w:encoding w:val="..."/>`).
    pub encoding: Option<String>,
    /// Optimize output for modern browsers (`<w:optimizeForBrowser/>`).
    pub optimize_for_browser: bool,
    /// Rely on VML for rendering shapes (`<w:relyOnVML/>`).
    pub rely_on_vml: bool,
    /// Allow PNG raster images in web export (`<w:allowPNG/>`).
    pub allow_png: bool,
    /// Disable CSS output (`<w:doNotRelyOnCSS/>`).
    pub do_not_rely_on_css: bool,
    /// Save as multi-file HTML instead of single-file MHTML (`<w:doNotSaveAsSingleFile/>`).
    pub do_not_save_as_single_file: bool,
    /// Place supporting files in same folder (`<w:doNotOrganizeInFolder/>`).
    pub do_not_organize_in_folder: bool,
    /// Restrict supporting filenames to 8.3 (`<w:doNotUseLongFileNames/>`).
    pub do_not_use_long_file_names: bool,
    /// Target pixels per inch (`<w:pixelsPerInch w:val="..."/>`).
    pub pixels_per_inch: Option<u32>,
    /// Target screen resolution token (`<w:targetScreenSz w:val="..."/>`, e.g. `"1024x768"`).
    pub target_screen_sz: Option<String>,
    /// Save smart tags as XML (`<w:saveSmartTagsAsXml/>`).
    pub save_smart_tags_as_xml: bool,
}

const MAX_WEB_DIV_DEPTH: usize = 16;
const MAX_WEB_DIV_COUNT: usize = 512;

#[derive(Default)]
struct DocStatsAccumulator {
    paragraphs: u32,
    words: u32,
    characters: u32,
    characters_with_spaces: u32,
    lines: u32,
    page_breaks: u32,
}

const WEB_SETTINGS_MANAGED_CHILDREN: &[&str] = &[
    "divs",
    "encoding",
    "optimizeForBrowser",
    "relyOnVML",
    "allowPNG",
    "doNotRelyOnCSS",
    "doNotSaveAsSingleFile",
    "doNotOrganizeInFolder",
    "doNotUseLongFileNames",
    "pixelsPerInch",
    "targetScreenSz",
    "saveSmartTagsAsXml",
];

#[cfg(test)]
mod tests;
