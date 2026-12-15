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

fn dotted_placeholder_pattern(ilvl: u8) -> String {
    let mut out = String::new();
    for i in 0..=ilvl {
        if i > 0 {
            out.push('.');
        }
        out.push('%');
        out.push(char::from(b'1' + i));
    }
    out
}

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

fn map_store_err(err: StoreError) -> StoreRejection {
    match err {
        StoreError::TreeInvariant { code, .. } => StoreRejection::TreeInvariant(code),
        StoreError::PackageInvariant { code, .. } => StoreRejection::PackageInvariant(code),
        other => StoreRejection::InvalidOperation(other.to_string()),
    }
}

pub(crate) fn push_unique_part(list: &mut Vec<PartId>, part_id: PartId) {
    if !list.contains(&part_id) {
        list.push(part_id);
    }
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

fn collect_sections(main_part: &OoxmlPart) -> Result<Vec<SectionLocation>, StoreRejection> {
    let body = find_body(main_part)?;
    let mut sections: Vec<SectionLocation> = collect_mid_body_section_owners(main_part)
        .into_iter()
        .map(|(paragraph_id, sect)| SectionLocation::MidBodyParagraph { paragraph_id, sect })
        .collect();
    sections.push(SectionLocation::BodyTrailing {
        sect: body_sect_pr(body).cloned(),
    });
    Ok(sections)
}

fn default_sect_pr(builder: &WmlBuilder, alloc: &mut NodeIdAllocator) -> Arc<OoxmlElement> {
    let pg_sz = builder.generic_wml(
        alloc.alloc(),
        "pgSz",
        vec![builder.attr("w", "12240"), builder.attr("h", "15840")],
        Vec::new(),
    );
    let pg_mar = builder.generic_wml(
        alloc.alloc(),
        "pgMar",
        vec![
            builder.attr("top", "1440"),
            builder.attr("right", "1440"),
            builder.attr("bottom", "1440"),
            builder.attr("left", "1440"),
            builder.attr("header", "720"),
            builder.attr("footer", "720"),
            builder.attr("gutter", "0"),
        ],
        Vec::new(),
    );
    builder.generic_wml(
        alloc.alloc(),
        "sectPr",
        Vec::new(),
        vec![OoxmlNode::Element(pg_sz), OoxmlNode::Element(pg_mar)],
    )
}

fn sect_schema_rank(elem: &OoxmlElement) -> usize {
    if elem.namespace != XmlNamespace::Wml {
        return CT_SECTPR_SEQUENCE.len();
    }
    CT_SECTPR_SEQUENCE
        .iter()
        .position(|&name| name == elem.local_name.as_ref())
        .unwrap_or(CT_SECTPR_SEQUENCE.len())
}

fn insert_sect_child_ordered(sect_children: &mut Vec<OoxmlNode>, new_elem: Arc<OoxmlElement>) {
    let target_rank = sect_schema_rank(&new_elem);
    let pos = sect_children
        .iter()
        .position(|c| {
            c.as_element()
                .is_some_and(|ce| sect_schema_rank(ce) > target_rank)
        })
        .unwrap_or(sect_children.len());
    sect_children.insert(pos, OoxmlNode::Element(new_elem));
}

fn update_section_at(
    main_part: &OoxmlPart,
    section_index: usize,
    mutate: impl FnOnce(
        Option<&Arc<OoxmlElement>>,
        &WmlBuilder,
        &mut NodeIdAllocator,
    ) -> Result<Arc<OoxmlElement>, StoreRejection>,
) -> Result<(OoxmlPart, NodeId), StoreRejection> {
    let sections = collect_sections(main_part)?;
    let loc = sections
        .get(section_index)
        .ok_or(StoreRejection::OutOfBounds)?
        .clone();
    if let Some(sect) = loc.sect()
        && subtree_has_revision_markup(sect)
    {
        return Err(StoreRejection::TrackedChangesUnsupported);
    }

    let index = PartIndex::build(main_part);
    let builder = WmlBuilder::for_part(main_part);
    let mut alloc = NodeIdAllocator::from_part(main_part);

    if let SectionLocation::MidBodyParagraph { paragraph_id, .. } = &loc
        && ancestor_sdt_lock(main_part, &index, *paragraph_id).content_locked
    {
        return Err(StoreRejection::ContentControlLocked);
    }

    let next_sect = mutate(loc.sect(), &builder, &mut alloc)?;
    let sect_id = next_sect.id;

    let updated_part = match loc {
        SectionLocation::MidBodyParagraph { paragraph_id, .. } => {
            let para = find_element_indexed(main_part, &index, paragraph_id)
                .ok_or(StoreRejection::NodeNotFound)?
                .clone();
            let mut next_ppr: Vec<OoxmlNode> = find_ppr(&para)
                .map_or(&[][..], |(_, p)| &p.children)
                .iter()
                .filter(|n| n.as_element().is_none_or(|e| !e.is_wml("sectPr")))
                .cloned()
                .collect();
            next_ppr.push(OoxmlNode::Element(next_sect));
            let updated_para =
                update_paragraph_with_ppr_children(&para, next_ppr, &builder, &mut alloc);
            replace_element_in_part(main_part, &index, paragraph_id, updated_para)?
        }
        SectionLocation::BodyTrailing { .. } => {
            let body = find_body(main_part)?.clone();
            let mut next_body_children: Vec<OoxmlNode> = body
                .children
                .iter()
                .filter(|n| n.as_element().is_none_or(|e| !e.is_wml("sectPr")))
                .cloned()
                .collect();
            next_body_children.push(OoxmlNode::Element(next_sect));
            let updated_body = body.with_children(next_body_children);
            replace_element_in_part(main_part, &index, body.id, updated_body)?
        }
    };

    Ok((updated_part, sect_id))
}

fn find_hf_ref(
    sect: &OoxmlElement,
    kind: HeaderFooterKind,
    hf_type: HeaderFooterType,
) -> Option<&Arc<OoxmlElement>> {
    let ref_local = kind.ref_local();
    let expected_type = hf_type.as_wml_str();
    sect.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml(ref_local) && e.wml_attr("type").unwrap_or("default") == expected_type)
}

fn collect_all_hf_rel_ids(main_part: &OoxmlPart) -> HashSet<String> {
    let mut ids = HashSet::new();
    if let Ok(sections) = collect_sections(main_part) {
        for loc in sections {
            if let Some(sect) = loc.sect() {
                for child in &sect.children {
                    if let Some(ce) = child.as_element()
                        && (ce.is_wml("headerReference") || ce.is_wml("footerReference"))
                        && let Some(rid) = ce.attr(&XmlNamespace::Rels, "id")
                    {
                        ids.insert(rid.to_owned());
                    }
                }
            }
        }
    }
    ids
}

pub(crate) fn part_exists_case_insensitive(pkg: &OoxmlPackage, candidate: &str) -> bool {
    let key = part_name_key(candidate);
    pkg.parts().keys().any(|k| part_name_key(k.as_str()) == key)
        || pkg
            .raw_parts()
            .keys()
            .any(|k| part_name_key(k.as_str()) == key)
}

fn allocate_hf_part_id(
    pkg: &OoxmlPackage,
    kind: HeaderFooterKind,
) -> Result<PartId, StoreRejection> {
    let stem = kind.part_stem();
    for idx in 1u32..10_000 {
        let name = format!("word/{stem}{idx}.xml");
        if !part_exists_case_insensitive(pkg, &name) {
            return PartId::new(name).map_err(|e| StoreRejection::InvalidOperation(e.to_string()));
        }
    }
    Err(StoreRejection::InvalidOperation(
        "exhausted header/footer part names".to_owned(),
    ))
}

fn build_empty_hf_part(part_id: PartId, kind: HeaderFooterKind) -> OoxmlPart {
    let mut alloc = NodeIdAllocator::new();
    let p_id = alloc.alloc();
    let root_id = alloc.alloc();
    let p = Arc::new(OoxmlElement {
        id: p_id,
        kind: NodeKind::Paragraph,
        prefix_tag: PrefixTag::W,
        namespace: XmlNamespace::Wml,
        local_name: Arc::from("p"),
        meta: None,
        attributes: Box::new([]),
        children: Box::new([]),
    });
    let root = Arc::new(OoxmlElement {
        id: root_id,
        kind: NodeKind::Generic,
        prefix_tag: PrefixTag::W,
        namespace: XmlNamespace::Wml,
        local_name: Arc::from(kind.root_local()),
        meta: ElementMeta::from_parts(
            None,
            Arc::from(vec![NamespaceBinding {
                prefix: "w".to_owned(),
                namespace: XmlNamespace::Wml,
            }]),
        ),
        attributes: Box::new([]),
        children: Box::new([OoxmlNode::Element(p)]),
    });
    OoxmlPart {
        part_id,
        content_type: kind.content_type().to_owned(),
        root,
    }
}

fn build_hf_reference_elem(
    main_part: &OoxmlPart,
    kind: HeaderFooterKind,
    hf_type: HeaderFooterType,
    rel_id: &str,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    let has_r = main_part
        .root
        .namespace_bindings()
        .iter()
        .any(|b| b.prefix == "r" && b.namespace == XmlNamespace::Rels);
    let r_prefix: Arc<str> = main_part
        .root
        .namespace_bindings()
        .iter()
        .find(|b| !b.prefix.is_empty() && b.namespace == XmlNamespace::Rels)
        .map_or_else(|| Arc::from("r"), |b| Arc::from(b.prefix.as_str()));

    let mut bindings = Vec::new();
    if builder.needs_wml_binding {
        bindings.push(NamespaceBinding {
            prefix: "w".to_owned(),
            namespace: XmlNamespace::Wml,
        });
    }
    if !has_r && r_prefix.as_ref() == "r" {
        bindings.push(NamespaceBinding {
            prefix: "r".to_owned(),
            namespace: XmlNamespace::Rels,
        });
    }
    let attrs = vec![
        builder.attr("type", hf_type.as_wml_str()),
        OoxmlAttribute::new(XmlNamespace::Rels, "id", Some(r_prefix), rel_id),
    ];
    Arc::new(OoxmlElement {
        id: alloc.alloc(),
        kind: NodeKind::Generic,
        prefix_tag: builder.prefix_tag,
        namespace: XmlNamespace::Wml,
        local_name: Arc::from(kind.ref_local()),
        meta: ElementMeta::from_parts(builder.custom_prefix.clone(), Arc::from(bindings)),
        attributes: attrs.into_boxed_slice(),
        children: Box::new([]),
    })
}

fn relative_from_word_dir(part_id: &PartId) -> String {
    part_id
        .as_str()
        .strip_prefix("word/")
        .map_or_else(|| format!("/{}", part_id.as_str()), str::to_owned)
}

pub(crate) fn is_part_targeted_by_any_rel(pkg: &OoxmlPackage, target: &PartId) -> bool {
    let target_key = part_name_key(target.as_str());
    pkg.relationships().all().any(|rel| {
        rel.target_mode == TargetMode::Internal
            && rel
                .resolved_target
                .as_ref()
                .is_some_and(|t| part_name_key(t.as_str()) == target_key)
    })
}

fn gc_unreferenced_hf_part(
    pkg: &mut OoxmlPackage,
    removed_rid: &str,
    touched_parts: &mut Vec<PartId>,
) -> Result<(), StoreRejection> {
    let main_id = pkg.main_part_id().clone();
    let still_referenced = collect_all_hf_rel_ids(pkg.main_part()).contains(removed_rid);
    if still_referenced {
        return Ok(());
    }

    let target_part = pkg
        .relationships()
        .find_by_id(Some(&main_id), removed_rid)
        .and_then(|r| (r.target_mode == TargetMode::Internal).then(|| r.resolved_target.clone()))
        .flatten();

    if remove_relationship(pkg, Some(&main_id), removed_rid)
        .map_err(map_store_err)?
        .is_some()
        && let Ok(doc_rels) = rels_part_for(Some(&main_id))
    {
        push_unique_part(touched_parts, doc_rels);
    }

    if let Some(hf_part_id) = target_part
        && !is_part_targeted_by_any_rel(pkg, &hf_part_id)
    {
        let child_targets: Vec<PartId> = pkg
            .relationships()
            .for_owner(Some(&hf_part_id))
            .iter()
            .filter_map(|r| {
                (r.target_mode == TargetMode::Internal && r.rel_type == REL_TYPE_IMAGE)
                    .then(|| r.resolved_target.clone())
                    .flatten()
            })
            .collect();

        if let Ok(hf_rels_id) = rels_part_for(Some(&hf_part_id))
            && pkg.part(&hf_rels_id).is_some()
        {
            push_unique_part(touched_parts, hf_rels_id);
        }
        if remove_part(pkg, &hf_part_id).map_err(map_store_err)? {
            push_unique_part(touched_parts, hf_part_id);
        }
        for media_id in child_targets {
            if !is_part_targeted_by_any_rel(pkg, &media_id)
                && remove_part(pkg, &media_id).map_err(map_store_err)?
            {
                push_unique_part(touched_parts, media_id);
            }
        }
    }
    Ok(())
}

fn apply_create_hf(
    pkg: &mut OoxmlPackage,
    section_index: usize,
    kind: HeaderFooterKind,
    hf_type: HeaderFooterType,
) -> Result<LifecycleSummary, StoreRejection> {
    let main_id = pkg.main_part_id().clone();
    let sections = collect_sections(pkg.main_part())?;
    let loc = sections
        .get(section_index)
        .ok_or(StoreRejection::OutOfBounds)?;
    if let Some(sect) = loc.sect()
        && find_hf_ref(sect, kind, hf_type).is_some()
    {
        return Err(StoreRejection::InvalidOperation(format!(
            "{:?} ({}) already exists on section {section_index}",
            kind,
            hf_type.as_wml_str()
        )));
    }

    let hf_part_id = allocate_hf_part_id(pkg, kind)?;
    let hf_part = build_empty_hf_part(hf_part_id.clone(), kind);
    ensure_part(pkg, hf_part).map_err(map_store_err)?;

    let rel_target = relative_from_word_dir(&hf_part_id);
    let rel_id = add_relationship(
        pkg,
        Some(&main_id),
        kind.rel_type(),
        &rel_target,
        TargetMode::Internal,
    )
    .map_err(map_store_err)?;

    let main_snapshot = pkg.main_part().clone();
    let (updated_main, sect_id) =
        update_section_at(&main_snapshot, section_index, |sect, builder, alloc| {
            let base = match sect {
                Some(s) => Arc::clone(s),
                None => default_sect_pr(builder, alloc),
            };
            let mut children = base.children.to_vec();
            let ref_elem =
                build_hf_reference_elem(&main_snapshot, kind, hf_type, &rel_id, builder, alloc);
            insert_sect_child_ordered(&mut children, ref_elem);
            Ok(base.with_children(children))
        })?;
    ensure_part(pkg, updated_main).map_err(map_store_err)?;

    let mut touched = vec![main_id.clone(), hf_part_id];
    if let Ok(doc_rels) = rels_part_for(Some(&main_id)) {
        push_unique_part(&mut touched, doc_rels);
    }

    Ok(LifecycleSummary {
        story: StoryScope::HeaderFooter { rel_id },
        dirty_nodes: vec![sect_id],
        created_nodes: Vec::new(),
        deleted_nodes: Vec::new(),
        touched_parts: touched,
    })
}

fn apply_delete_hf(
    pkg: &mut OoxmlPackage,
    section_index: usize,
    kind: HeaderFooterKind,
    hf_type: HeaderFooterType,
) -> Result<LifecycleSummary, StoreRejection> {
    let main_id = pkg.main_part_id().clone();
    let main_snapshot = pkg.main_part().clone();
    let mut removed_rid: Option<String> = None;

    let (updated_main, sect_id) =
        update_section_at(&main_snapshot, section_index, |sect, _, _| {
            let existing = sect.ok_or(StoreRejection::NodeNotFound)?;
            let target_ref =
                find_hf_ref(existing, kind, hf_type).ok_or(StoreRejection::NodeNotFound)?;
            removed_rid = target_ref
                .attr(&XmlNamespace::Rels, "id")
                .map(str::to_owned);
            let next_children: Vec<OoxmlNode> = existing
                .children
                .iter()
                .filter(|c| c.as_element().is_none_or(|e| e.id != target_ref.id))
                .cloned()
                .collect();
            Ok(existing.with_children(next_children))
        })?;
    ensure_part(pkg, updated_main).map_err(map_store_err)?;

    let mut touched = vec![main_id];
    if let Some(ref rid) = removed_rid {
        gc_unreferenced_hf_part(pkg, rid, &mut touched)?;
    }

    Ok(LifecycleSummary {
        story: StoryScope::Body,
        dirty_nodes: vec![sect_id],
        created_nodes: Vec::new(),
        deleted_nodes: Vec::new(),
        touched_parts: touched,
    })
}

fn apply_link_to_previous(
    pkg: &mut OoxmlPackage,
    section_index: usize,
    kind: HeaderFooterKind,
    hf_type: HeaderFooterType,
) -> Result<LifecycleSummary, StoreRejection> {
    if section_index == 0 {
        return Err(StoreRejection::InvalidOperation(
            "section 0 has no previous section".to_owned(),
        ));
    }
    let sections = collect_sections(pkg.main_part())?;
    let loc = sections
        .get(section_index)
        .ok_or(StoreRejection::OutOfBounds)?;
    let has_own_ref = loc
        .sect()
        .is_some_and(|s| find_hf_ref(s, kind, hf_type).is_some());
    if !has_own_ref {
        return Ok(LifecycleSummary {
            story: StoryScope::Body,
            dirty_nodes: Vec::new(),
            created_nodes: Vec::new(),
            deleted_nodes: Vec::new(),
            touched_parts: Vec::new(),
        });
    }
    apply_delete_hf(pkg, section_index, kind, hf_type)
}

fn clone_hf_part_for_unlink(
    pkg: &mut OoxmlPackage,
    source_part_id: &PartId,
    new_part_id: PartId,
    touched_parts: &mut Vec<PartId>,
) -> Result<(), StoreRejection> {
    let source = pkg
        .part(source_part_id)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let mut alloc = NodeIdAllocator::new();
    let new_root = clone_subtree_fresh_ids(&source.root, &mut alloc);
    let cloned_part = OoxmlPart {
        part_id: new_part_id.clone(),
        content_type: source.content_type,
        root: new_root,
    };
    ensure_part(pkg, cloned_part).map_err(map_store_err)?;

    let source_rels = pkg.relationships().for_owner(Some(source_part_id)).to_vec();
    if !source_rels.is_empty() {
        for rel in source_rels {
            let _ = add_relationship_preserving_id(
                pkg,
                Some(&new_part_id),
                &rel.id,
                &rel.rel_type,
                &rel.raw_target,
                rel.target_mode,
            )
            .map_err(map_store_err)?;
        }
        if let Ok(new_rels_id) = rels_part_for(Some(&new_part_id)) {
            push_unique_part(touched_parts, new_rels_id);
        }
    }
    Ok(())
}

fn apply_unlink_from_previous(
    pkg: &mut OoxmlPackage,
    section_index: usize,
    kind: HeaderFooterKind,
    hf_type: HeaderFooterType,
) -> Result<LifecycleSummary, StoreRejection> {
    if section_index == 0 {
        return Err(StoreRejection::InvalidOperation(
            "section 0 has no previous section".to_owned(),
        ));
    }
    let main_id = pkg.main_part_id().clone();
    let sections = collect_sections(pkg.main_part())?;
    let cur_loc = sections
        .get(section_index)
        .ok_or(StoreRejection::OutOfBounds)?;

    let own_ref_rid = cur_loc
        .sect()
        .and_then(|s| find_hf_ref(s, kind, hf_type))
        .and_then(|r| r.attr(&XmlNamespace::Rels, "id"))
        .map(str::to_owned);

    let shared_with_other = own_ref_rid.as_ref().is_some_and(|rid| {
        sections.iter().enumerate().any(|(idx, s)| {
            idx != section_index
                && s.sect().is_some_and(|e| {
                    find_hf_ref(e, kind, hf_type).and_then(|r| r.attr(&XmlNamespace::Rels, "id"))
                        == Some(rid.as_str())
                })
        })
    });
    if own_ref_rid.is_some() && !shared_with_other {
        return Ok(LifecycleSummary {
            story: StoryScope::HeaderFooter {
                rel_id: own_ref_rid.unwrap_or_default(),
            },
            dirty_nodes: Vec::new(),
            created_nodes: Vec::new(),
            deleted_nodes: Vec::new(),
            touched_parts: Vec::new(),
        });
    }

    let source_rid = own_ref_rid.clone().or_else(|| {
        (0..section_index).rev().find_map(|idx| {
            sections[idx]
                .sect()
                .and_then(|s| find_hf_ref(s, kind, hf_type))
                .and_then(|r| r.attr(&XmlNamespace::Rels, "id"))
                .map(str::to_owned)
        })
    });

    let source_part_id = source_rid
        .as_deref()
        .and_then(|rid| pkg.relationships().find_by_id(Some(&main_id), rid))
        .and_then(|r| (r.target_mode == TargetMode::Internal).then(|| r.resolved_target.clone()))
        .flatten();

    let new_part_id = allocate_hf_part_id(pkg, kind)?;
    let mut touched = vec![main_id.clone(), new_part_id.clone()];
    match source_part_id {
        Some(ref src_id) => {
            clone_hf_part_for_unlink(pkg, src_id, new_part_id.clone(), &mut touched)?
        }
        None => {
            let empty = build_empty_hf_part(new_part_id.clone(), kind);
            ensure_part(pkg, empty).map_err(map_store_err)?;
        }
    }

    let rel_target = relative_from_word_dir(&new_part_id);
    let new_rid = add_relationship(
        pkg,
        Some(&main_id),
        kind.rel_type(),
        &rel_target,
        TargetMode::Internal,
    )
    .map_err(map_store_err)?;

    let main_snapshot = pkg.main_part().clone();
    let expected_type = hf_type.as_wml_str();
    let (updated_main, sect_id) =
        update_section_at(&main_snapshot, section_index, |sect, builder, alloc| {
            let base = match sect {
                Some(s) => Arc::clone(s),
                None => default_sect_pr(builder, alloc),
            };
            let mut children: Vec<OoxmlNode> = base
                .children
                .iter()
                .filter(|c| {
                    c.as_element().is_none_or(|e| {
                        !(e.is_wml(kind.ref_local())
                            && e.wml_attr("type").unwrap_or("default") == expected_type)
                    })
                })
                .cloned()
                .collect();
            let ref_elem =
                build_hf_reference_elem(&main_snapshot, kind, hf_type, &new_rid, builder, alloc);
            insert_sect_child_ordered(&mut children, ref_elem);
            Ok(base.with_children(children))
        })?;
    ensure_part(pkg, updated_main).map_err(map_store_err)?;

    if let Ok(doc_rels) = rels_part_for(Some(&main_id)) {
        push_unique_part(&mut touched, doc_rels);
    }

    Ok(LifecycleSummary {
        story: StoryScope::HeaderFooter { rel_id: new_rid },
        dirty_nodes: vec![sect_id],
        created_nodes: Vec::new(),
        deleted_nodes: Vec::new(),
        touched_parts: touched,
    })
}

fn wml_flag_element(local_name: &str) -> OoxmlElement {
    OoxmlElement {
        id: NodeId(1),
        kind: NodeKind::Generic,
        prefix_tag: PrefixTag::W,
        namespace: XmlNamespace::Wml,
        local_name: Arc::from(local_name),
        meta: None,
        attributes: Box::new([]),
        children: Box::new([]),
    }
}

fn apply_set_section_furniture_options(
    pkg: &mut OoxmlPackage,
    even_and_odd_headers: Option<bool>,
    different_first_page: Option<bool>,
    section_index: Option<usize>,
) -> Result<LifecycleSummary, StoreRejection> {
    let mut touched = Vec::new();
    let mut dirty = Vec::new();

    if let Some(first_pg) = different_first_page {
        let total = collect_sections(pkg.main_part())?.len();
        let targets: Vec<usize> = match section_index {
            Some(idx) => {
                if idx >= total {
                    return Err(StoreRejection::OutOfBounds);
                }
                vec![idx]
            }
            None => (0..total).collect(),
        };

        for idx in targets {
            let main_snapshot = pkg.main_part().clone();
            let (updated_main, sect_id) =
                update_section_at(&main_snapshot, idx, |sect, builder, alloc| {
                    let base = match sect {
                        Some(s) => Arc::clone(s),
                        None => default_sect_pr(builder, alloc),
                    };
                    let mut children: Vec<OoxmlNode> = base
                        .children
                        .iter()
                        .filter(|n| n.as_element().is_none_or(|e| !e.is_wml("titlePg")))
                        .cloned()
                        .collect();
                    if first_pg {
                        let tp =
                            builder.generic_wml(alloc.alloc(), "titlePg", Vec::new(), Vec::new());
                        upsert_sect_child(&mut children, "titlePg", tp);
                    }
                    Ok(base.with_children(children))
                })?;
            ensure_part(pkg, updated_main).map_err(map_store_err)?;
            dirty.push(sect_id);
        }
        push_unique_part(&mut touched, pkg.main_part_id().clone());
    } else if let Some(idx) = section_index {
        let total = collect_sections(pkg.main_part())?.len();
        if idx >= total {
            return Err(StoreRejection::OutOfBounds);
        }
    }

    if let Some(even_odd) = even_and_odd_headers {
        let elem = even_odd.then(|| wml_flag_element("evenAndOddHeaders"));
        let outcome =
            upsert_settings_element(pkg, "evenAndOddHeaders", elem).map_err(map_store_err)?;
        if let Some(sp) = outcome.settings_part_id {
            push_unique_part(&mut touched, sp);
        }
        if let Some(rp) = outcome.rels_part_id {
            push_unique_part(&mut touched, rp);
        }
    }

    Ok(LifecycleSummary {
        story: StoryScope::Body,
        dirty_nodes: dirty,
        created_nodes: Vec::new(),
        deleted_nodes: Vec::new(),
        touched_parts: touched,
    })
}

fn is_watermark_shape(elem: &OoxmlElement) -> bool {
    elem.namespace == XmlNamespace::Vml
        && elem.local_name.as_ref() == "shape"
        && elem.attr(&XmlNamespace::None, "id").is_some_and(|id| {
            id.starts_with("PowerPlusWaterMarkObject") || id.starts_with("WordPictureWatermark")
        })
}

fn subtree_has_watermark_shape(elem: &OoxmlElement) -> bool {
    if is_watermark_shape(elem) {
        return true;
    }
    elem.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .any(|c| subtree_has_watermark_shape(c))
}

fn collect_vml_imagedata_rids(elem: &OoxmlElement, out: &mut Vec<String>) {
    if elem.namespace == XmlNamespace::Vml
        && elem.local_name.as_ref() == "imagedata"
        && let Some(rid) = elem.attr(&XmlNamespace::Rels, "id")
    {
        out.push(rid.to_owned());
    }
    for child in &elem.children {
        if let Some(ce) = child.as_element() {
            collect_vml_imagedata_rids(ce, out);
        }
    }
}

fn part_references_rel_id(elem: &OoxmlElement, rel_id: &str) -> bool {
    if elem
        .attributes
        .iter()
        .any(|a| a.namespace == XmlNamespace::Rels && a.value.as_ref() == rel_id)
    {
        return true;
    }
    elem.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .any(|ce| part_references_rel_id(ce, rel_id))
}

fn strip_watermarks_from_header(
    pkg: &mut OoxmlPackage,
    header_part_id: &PartId,
    touched_parts: &mut Vec<PartId>,
) -> Result<bool, StoreRejection> {
    let part = pkg
        .part(header_part_id)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    if subtree_has_revision_markup(&part.root) {
        return Err(StoreRejection::TrackedChangesUnsupported);
    }

    let mut removed_rids = Vec::new();
    let mut changed = false;
    let mut next_hdr_children = Vec::with_capacity(part.root.children.len());

    for child in &part.root.children {
        let Some(p) = child.as_element() else {
            next_hdr_children.push(child.clone());
            continue;
        };
        if p.kind == NodeKind::Paragraph && subtree_has_watermark_shape(p) {
            let mut kept_runs = Vec::new();
            for pc in &p.children {
                if let Some(r) = pc.as_element()
                    && r.kind == NodeKind::Run
                    && subtree_has_watermark_shape(r)
                {
                    collect_vml_imagedata_rids(r, &mut removed_rids);
                    changed = true;
                    continue;
                }
                kept_runs.push(pc.clone());
            }
            let has_non_ppr = kept_runs
                .iter()
                .any(|n| n.as_element().is_some_and(|e| !is_ppr(e)));
            if has_non_ppr {
                next_hdr_children.push(OoxmlNode::Element(p.with_children(kept_runs)));
            }
        } else {
            next_hdr_children.push(child.clone());
        }
    }

    if !changed {
        return Ok(false);
    }

    let has_para = next_hdr_children.iter().any(|n| {
        n.as_element()
            .is_some_and(|e| e.kind == NodeKind::Paragraph)
    });
    if !has_para {
        let builder = WmlBuilder::for_part(&part);
        let mut alloc = NodeIdAllocator::from_part(&part);
        next_hdr_children.push(OoxmlNode::Element(builder.elem(
            alloc.alloc(),
            NodeKind::Paragraph,
            "p",
            Vec::new(),
            Vec::new(),
        )));
    }

    let updated = OoxmlPart {
        part_id: part.part_id,
        content_type: part.content_type,
        root: part.root.with_children(next_hdr_children),
    };
    let updated_root = Arc::clone(&updated.root);
    ensure_part(pkg, updated).map_err(map_store_err)?;
    push_unique_part(touched_parts, header_part_id.clone());

    for rid in removed_rids {
        if part_references_rel_id(&updated_root, &rid) {
            continue;
        }
        let target_media = pkg
            .relationships()
            .find_by_id(Some(header_part_id), &rid)
            .and_then(|r| {
                (r.target_mode == TargetMode::Internal).then(|| r.resolved_target.clone())
            })
            .flatten();
        if remove_relationship(pkg, Some(header_part_id), &rid)
            .map_err(map_store_err)?
            .is_some()
            && let Ok(hf_rels) = rels_part_for(Some(header_part_id))
        {
            push_unique_part(touched_parts, hf_rels);
        }
        if let Some(media_id) = target_media
            && !is_part_targeted_by_any_rel(pkg, &media_id)
            && remove_part(pkg, &media_id).map_err(map_store_err)?
        {
            push_unique_part(touched_parts, media_id);
        }
    }
    Ok(true)
}

fn validate_watermark_font(font: &str) -> Result<(), StoreRejection> {
    validate_non_empty_xml("watermark font_family", font)?;
    if font.contains(['"', '\'', ';', '<', '>', '&', ':', '{', '}']) {
        return Err(StoreRejection::InvalidArgs(
            "watermark font_family contains disallowed CSS characters".to_owned(),
        ));
    }
    Ok(())
}

fn normalize_watermark_color(raw: &str) -> Result<String, StoreRejection> {
    let trimmed = raw.strip_prefix('#').unwrap_or(raw);
    if trimmed.len() == 6 && trimmed.bytes().all(|b| b.is_ascii_hexdigit()) {
        Ok(trimmed.to_ascii_uppercase())
    } else {
        Err(StoreRejection::InvalidArgs(format!(
            "watermark color_hex `{raw}` must be 6 hex digits"
        )))
    }
}

fn vml_elem(
    alloc: &mut NodeIdAllocator,
    local_name: &str,
    attrs: Vec<OoxmlAttribute>,
    children: Vec<OoxmlNode>,
) -> Arc<OoxmlElement> {
    Arc::new(OoxmlElement {
        id: alloc.alloc(),
        kind: NodeKind::Generic,
        prefix_tag: PrefixTag::V,
        namespace: XmlNamespace::Vml,
        local_name: Arc::from(local_name),
        meta: None,
        attributes: attrs.into_boxed_slice(),
        children: children.into_boxed_slice(),
    })
}

fn office_attr(local_name: &str, value: &str) -> OoxmlAttribute {
    OoxmlAttribute::new(
        XmlNamespace::from_uri(OFFICE_VML_NS),
        local_name,
        Some(Arc::from("o")),
        value,
    )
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

fn build_text_watermark_paragraph(
    header_part: &OoxmlPart,
    cfg: &TextWatermarkConfig<'_>,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    let shapetype = vml_elem(
        alloc,
        "shapetype",
        vec![
            OoxmlAttribute::unprefixed("id", "_x0000_t136"),
            OoxmlAttribute::unprefixed("coordsize", "21600,21600"),
            office_attr("spt", "136"),
            OoxmlAttribute::unprefixed("adj", "10800"),
            OoxmlAttribute::unprefixed("path", "m@7,l@8,m@5,21600l@6,21600e"),
        ],
        Vec::new(),
    );

    let rot = if cfg.diagonal { ";rotation:315" } else { "" };
    let shape_style = format!(
        "position:absolute;margin-left:0;margin-top:0;width:468pt;height:117pt{rot};z-index:-251657216;mso-position-horizontal:center;mso-position-horizontal-relative:margin;mso-position-vertical:center;mso-position-vertical-relative:margin"
    );
    let fill_opacity = if cfg.semitransparent { ".5" } else { "1" };
    let v_fill = vml_elem(
        alloc,
        "fill",
        vec![OoxmlAttribute::unprefixed("opacity", fill_opacity)],
        Vec::new(),
    );
    let textpath = vml_elem(
        alloc,
        "textpath",
        vec![
            OoxmlAttribute::unprefixed(
                "style",
                format!("font-family:\"{}\";font-size:1pt", cfg.font),
            ),
            OoxmlAttribute::unprefixed("string", cfg.text),
        ],
        Vec::new(),
    );
    let shape = vml_elem(
        alloc,
        "shape",
        vec![
            OoxmlAttribute::unprefixed("id", "PowerPlusWaterMarkObject1"),
            office_attr("spid", "_x0000_s2049"),
            OoxmlAttribute::unprefixed("type", "#_x0000_t136"),
            OoxmlAttribute::unprefixed("style", shape_style),
            office_attr("allowincell", "f"),
            OoxmlAttribute::unprefixed("fillcolor", format!("#{}", cfg.color)),
            OoxmlAttribute::unprefixed("stroked", "f"),
        ],
        vec![OoxmlNode::Element(v_fill), OoxmlNode::Element(textpath)],
    );

    let pict = build_pict_wrapper(
        header_part,
        builder,
        alloc,
        false,
        vec![OoxmlNode::Element(shapetype), OoxmlNode::Element(shape)],
    );
    let no_proof = builder.generic_wml(alloc.alloc(), "noProof", Vec::new(), Vec::new());
    let rpr = builder.elem(
        alloc.alloc(),
        NodeKind::RunProperties,
        "rPr",
        Vec::new(),
        vec![OoxmlNode::Element(no_proof)],
    );
    let run = builder.elem(
        alloc.alloc(),
        NodeKind::Run,
        "r",
        Vec::new(),
        vec![OoxmlNode::Element(rpr), OoxmlNode::Element(pict)],
    );
    builder.elem(
        alloc.alloc(),
        NodeKind::Paragraph,
        "p",
        Vec::new(),
        vec![OoxmlNode::Element(run)],
    )
}

fn extension_for_image_mime(content_type: &str) -> &'static str {
    let essence = content_type
        .split_once(';')
        .map_or(content_type, |(h, _)| h)
        .trim();
    if essence.eq_ignore_ascii_case("image/png") {
        "png"
    } else if essence.eq_ignore_ascii_case("image/jpeg")
        || essence.eq_ignore_ascii_case("image/jpg")
    {
        "jpg"
    } else if essence.eq_ignore_ascii_case("image/gif") {
        "gif"
    } else if essence.eq_ignore_ascii_case("image/bmp") {
        "bmp"
    } else if essence.eq_ignore_ascii_case("image/tiff") {
        "tiff"
    } else if essence.eq_ignore_ascii_case("image/webp") {
        "webp"
    } else if essence.eq_ignore_ascii_case("image/jxl") {
        "jxl"
    } else if essence.eq_ignore_ascii_case("image/svg+xml") {
        "svg"
    } else {
        "bin"
    }
}

fn allocate_media_part_id(pkg: &OoxmlPackage, ext: &str) -> Result<PartId, StoreRejection> {
    for idx in 1u32..10_000 {
        let name = format!("word/media/image{idx}.{ext}");
        if !part_exists_case_insensitive(pkg, &name) {
            return PartId::new(name).map_err(|e| StoreRejection::InvalidOperation(e.to_string()));
        }
    }
    Err(StoreRejection::InvalidOperation(
        "exhausted media part names".to_owned(),
    ))
}

fn format_watermark_pt(pt: f64) -> String {
    let rounded = (pt * 100.0).round() / 100.0;
    let formatted = format!("{rounded:.2}");
    formatted
        .trim_end_matches('0')
        .trim_end_matches('.')
        .to_owned()
}

fn build_picture_watermark_paragraph(
    header_part: &OoxmlPart,
    img_rid: &str,
    washout: bool,
    scale_pct: Option<u16>,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    let dim_pt = match scale_pct {
        None => "468".to_owned(),
        Some(pct) => format_watermark_pt(468.0 * f64::from(pct) / 100.0),
    };
    let shape_style = format!(
        "position:absolute;margin-left:0;margin-top:0;width:{dim_pt}pt;height:{dim_pt}pt;z-index:-251656192;mso-position-horizontal:center;mso-position-horizontal-relative:margin;mso-position-vertical:center;mso-position-vertical-relative:margin"
    );
    let shapetype = vml_elem(
        alloc,
        "shapetype",
        vec![
            OoxmlAttribute::unprefixed("id", "_x0000_t75"),
            OoxmlAttribute::unprefixed("coordsize", "21600,21600"),
            office_attr("spt", "75"),
            office_attr("preferrelative", "t"),
            OoxmlAttribute::unprefixed("path", "m@4@5l@4@11@9@11@9@5xe"),
            OoxmlAttribute::unprefixed("filled", "f"),
            OoxmlAttribute::unprefixed("stroked", "f"),
        ],
        Vec::new(),
    );
    let mut img_attrs = vec![
        OoxmlAttribute::new(XmlNamespace::Rels, "id", Some(Arc::from("r")), img_rid),
        office_attr("title", ""),
    ];
    if washout {
        img_attrs.push(OoxmlAttribute::unprefixed("gain", "19661f"));
        img_attrs.push(OoxmlAttribute::unprefixed("blacklevel", "22938f"));
    }
    let imagedata = vml_elem(alloc, "imagedata", img_attrs, Vec::new());
    let shape = vml_elem(
        alloc,
        "shape",
        vec![
            OoxmlAttribute::unprefixed("id", "WordPictureWatermark1"),
            office_attr("spid", "_x0000_s2050"),
            OoxmlAttribute::unprefixed("type", "#_x0000_t75"),
            OoxmlAttribute::unprefixed("style", shape_style),
            office_attr("allowincell", "f"),
        ],
        vec![OoxmlNode::Element(imagedata)],
    );
    let pict = build_pict_wrapper(
        header_part,
        builder,
        alloc,
        true,
        vec![OoxmlNode::Element(shapetype), OoxmlNode::Element(shape)],
    );
    let no_proof = builder.generic_wml(alloc.alloc(), "noProof", Vec::new(), Vec::new());
    let rpr = builder.elem(
        alloc.alloc(),
        NodeKind::RunProperties,
        "rPr",
        Vec::new(),
        vec![OoxmlNode::Element(no_proof)],
    );
    let run = builder.elem(
        alloc.alloc(),
        NodeKind::Run,
        "r",
        Vec::new(),
        vec![OoxmlNode::Element(rpr), OoxmlNode::Element(pict)],
    );
    builder.elem(
        alloc.alloc(),
        NodeKind::Paragraph,
        "p",
        Vec::new(),
        vec![OoxmlNode::Element(run)],
    )
}

fn ensure_default_header_for_section(
    pkg: &mut OoxmlPackage,
    section_index: usize,
    touched_parts: &mut Vec<PartId>,
) -> Result<PartId, StoreRejection> {
    let main_id = pkg.main_part_id().clone();
    let sections = collect_sections(pkg.main_part())?;
    let loc = sections
        .get(section_index)
        .ok_or(StoreRejection::OutOfBounds)?;
    if let Some(sect) = loc.sect()
        && let Some(href) = find_hf_ref(sect, HeaderFooterKind::Header, HeaderFooterType::Default)
        && let Some(rid) = href.attr(&XmlNamespace::Rels, "id")
        && let Some(rel) = pkg.relationships().find_by_id(Some(&main_id), rid)
        && rel.target_mode == TargetMode::Internal
        && let Some(target) = &rel.resolved_target
        && pkg.part(target).is_some()
    {
        return Ok(target.clone());
    }

    let summary = apply_create_hf(
        pkg,
        section_index,
        HeaderFooterKind::Header,
        HeaderFooterType::Default,
    )?;
    for p in summary.touched_parts {
        push_unique_part(touched_parts, p);
    }
    let sections_after = collect_sections(pkg.main_part())?;
    let rid = sections_after[section_index]
        .sect()
        .and_then(|s| find_hf_ref(s, HeaderFooterKind::Header, HeaderFooterType::Default))
        .and_then(|r| r.attr(&XmlNamespace::Rels, "id"))
        .ok_or(StoreRejection::NodeNotFound)?;
    pkg.relationships()
        .find_by_id(Some(&main_id), rid)
        .and_then(|r| r.resolved_target.clone())
        .ok_or(StoreRejection::NodeNotFound)
}

fn apply_set_watermark(
    pkg: &mut OoxmlPackage,
    spec: &WatermarkSpec,
    section_index: Option<usize>,
) -> Result<LifecycleSummary, StoreRejection> {
    match spec {
        WatermarkSpec::None => {}
        WatermarkSpec::Text {
            text,
            font_family,
            color_hex,
            ..
        } => {
            validate_non_empty_xml("watermark text", text)?;
            if let Some(font) = font_family {
                validate_watermark_font(font)?;
            }
            if let Some(color) = color_hex {
                let _ = normalize_watermark_color(color)?;
            }
        }
        WatermarkSpec::Picture {
            image_bytes,
            content_type,
            scale_pct,
            ..
        } => {
            if image_bytes.is_empty() {
                return Err(StoreRejection::InvalidArgs(
                    "picture watermark image_bytes cannot be empty".to_owned(),
                ));
            }
            if let Some(pct) = scale_pct
                && !(10..=500).contains(pct)
            {
                return Err(StoreRejection::InvalidArgs(format!(
                    "picture watermark scale_pct `{pct}` must be within 10..=500"
                )));
            }
            let essence = content_type
                .split_once(';')
                .map_or(content_type.as_str(), |(h, _)| h)
                .trim();
            if !essence.to_ascii_lowercase().starts_with("image/")
                || !is_conventional_mime(content_type)
            {
                return Err(StoreRejection::InvalidArgs(format!(
                    "unsupported watermark image content_type `{content_type}`"
                )));
            }
        }
    }

    let total_sections = collect_sections(pkg.main_part())?.len();
    let target_sections: Vec<usize> = match section_index {
        Some(idx) => {
            if idx >= total_sections {
                return Err(StoreRejection::OutOfBounds);
            }
            vec![idx]
        }
        None => {
            let main_id = pkg.main_part_id().clone();
            let sections = collect_sections(pkg.main_part())?;
            let mut indices = vec![0];
            for (idx, loc) in sections.iter().enumerate().skip(1) {
                if let Some(sect) = loc.sect()
                    && let Some(href) =
                        find_hf_ref(sect, HeaderFooterKind::Header, HeaderFooterType::Default)
                    && let Some(rid) = href.attr(&XmlNamespace::Rels, "id")
                    && pkg
                        .relationships()
                        .find_by_id(Some(&main_id), rid)
                        .is_some()
                {
                    indices.push(idx);
                }
            }
            indices
        }
    };

    let mut touched = Vec::new();
    if matches!(spec, WatermarkSpec::None) {
        let main_id = pkg.main_part_id().clone();
        let sections = collect_sections(pkg.main_part())?;
        let mut seen_parts = HashSet::new();
        for idx in target_sections {
            if let Some(sect) = sections[idx].sect()
                && let Some(href) =
                    find_hf_ref(sect, HeaderFooterKind::Header, HeaderFooterType::Default)
                && let Some(rid) = href.attr(&XmlNamespace::Rels, "id")
                && let Some(rel) = pkg.relationships().find_by_id(Some(&main_id), rid)
                && let Some(target) = rel.resolved_target.clone()
                && seen_parts.insert(part_name_key(target.as_str()))
            {
                let _ = strip_watermarks_from_header(pkg, &target, &mut touched)?;
            }
        }
        return Ok(LifecycleSummary {
            story: StoryScope::Body,
            dirty_nodes: Vec::new(),
            created_nodes: Vec::new(),
            deleted_nodes: Vec::new(),
            touched_parts: touched,
        });
    }

    let mut header_targets = Vec::new();
    let mut seen_parts = HashSet::new();
    for idx in target_sections {
        let hdr_id = ensure_default_header_for_section(pkg, idx, &mut touched)?;
        if seen_parts.insert(part_name_key(hdr_id.as_str())) {
            header_targets.push(hdr_id);
        }
    }

    for hdr_id in header_targets {
        let _ = strip_watermarks_from_header(pkg, &hdr_id, &mut touched)?;
        let hdr_part = pkg
            .part(&hdr_id)
            .ok_or(StoreRejection::NodeNotFound)?
            .clone();
        let builder = WmlBuilder::for_part(&hdr_part);
        let mut alloc = NodeIdAllocator::from_part(&hdr_part);

        let wm_para = match spec {
            WatermarkSpec::None => unreachable!(),
            WatermarkSpec::Text {
                text,
                font_family,
                color_hex,
                diagonal,
                semitransparent,
            } => {
                let font = font_family.as_deref().unwrap_or("Calibri");
                let color = match color_hex {
                    Some(c) => normalize_watermark_color(c)?,
                    None => "C0C0C0".to_owned(),
                };
                build_text_watermark_paragraph(
                    &hdr_part,
                    &TextWatermarkConfig {
                        text,
                        font,
                        color: &color,
                        diagonal: *diagonal,
                        semitransparent: *semitransparent,
                    },
                    &builder,
                    &mut alloc,
                )
            }
            WatermarkSpec::Picture {
                image_bytes,
                content_type,
                washout,
                scale_pct,
            } => {
                let ext = extension_for_image_mime(content_type);
                let media_id = allocate_media_part_id(pkg, ext)?;
                ensure_raw_part(pkg, media_id.clone(), content_type, image_bytes.clone())
                    .map_err(map_store_err)?;
                push_unique_part(&mut touched, media_id.clone());
                let rel_target = format!("../{}", media_id.as_str());
                let img_rid = add_relationship(
                    pkg,
                    Some(&hdr_id),
                    REL_TYPE_IMAGE,
                    &rel_target,
                    TargetMode::Internal,
                )
                .map_err(map_store_err)?;
                if let Ok(hf_rels) = rels_part_for(Some(&hdr_id)) {
                    push_unique_part(&mut touched, hf_rels);
                }
                build_picture_watermark_paragraph(
                    &hdr_part, &img_rid, *washout, *scale_pct, &builder, &mut alloc,
                )
            }
        };

        let mut next_children = Vec::with_capacity(hdr_part.root.children.len() + 1);
        next_children.push(OoxmlNode::Element(wm_para));
        next_children.extend(hdr_part.root.children.iter().cloned());
        let updated_hdr = OoxmlPart {
            part_id: hdr_part.part_id,
            content_type: hdr_part.content_type,
            root: hdr_part.root.with_children(next_children),
        };
        ensure_part(pkg, updated_hdr).map_err(map_store_err)?;
        push_unique_part(&mut touched, hdr_id);
    }

    Ok(LifecycleSummary {
        story: StoryScope::Body,
        dirty_nodes: Vec::new(),
        created_nodes: Vec::new(),
        deleted_nodes: Vec::new(),
        touched_parts: touched,
    })
}

fn apply_set_document_protection(
    pkg: &mut OoxmlPackage,
    edit: DocumentProtectionEdit,
    enforced: bool,
    formatting_restrictions: Option<bool>,
) -> Result<LifecycleSummary, StoreRejection> {
    if edit == DocumentProtectionEdit::None && enforced {
        return Err(StoreRejection::InvalidArgs(
            "enforced protection requires an edit mode other than None".to_owned(),
        ));
    }

    let outcome = if edit == DocumentProtectionEdit::None {
        upsert_settings_element(pkg, "documentProtection", None).map_err(map_store_err)?
    } else {
        let mut attrs = vec![
            OoxmlAttribute::wml("edit", edit.as_wml_str()),
            OoxmlAttribute::wml("enforcement", if enforced { "1" } else { "0" }),
        ];
        if let Some(fmt) = formatting_restrictions {
            attrs.push(OoxmlAttribute::wml(
                "formatting",
                if fmt { "1" } else { "0" },
            ));
        }
        let elem = OoxmlElement {
            id: NodeId(1),
            kind: NodeKind::Generic,
            prefix_tag: PrefixTag::W,
            namespace: XmlNamespace::Wml,
            local_name: Arc::from("documentProtection"),
            meta: None,
            attributes: attrs.into_boxed_slice(),
            children: Box::new([]),
        };
        upsert_settings_element(pkg, "documentProtection", Some(elem)).map_err(map_store_err)?
    };

    let mut touched = Vec::new();
    if let Some(sp) = outcome.settings_part_id {
        push_unique_part(&mut touched, sp);
    }
    if let Some(rp) = outcome.rels_part_id {
        push_unique_part(&mut touched, rp);
    }

    Ok(LifecycleSummary {
        story: StoryScope::Body,
        dirty_nodes: Vec::new(),
        created_nodes: Vec::new(),
        deleted_nodes: Vec::new(),
        touched_parts: touched,
    })
}

fn note_part_meta(note_kind: NoteKind) -> (&'static str, &'static str, &'static str, &'static str) {
    match note_kind {
        NoteKind::Footnote => (
            "word/footnotes.xml",
            CONTENT_TYPE_FOOTNOTES,
            REL_TYPE_FOOTNOTES,
            "footnotes.xml",
        ),
        NoteKind::Endnote => (
            "word/endnotes.xml",
            CONTENT_TYPE_ENDNOTES,
            REL_TYPE_ENDNOTES,
            "endnotes.xml",
        ),
    }
}

fn note_element_names(
    note_kind: NoteKind,
) -> (&'static str, &'static str, &'static str, &'static str) {
    match note_kind {
        NoteKind::Footnote => ("footnotes", "footnote", "footnoteReference", "footnoteRef"),
        NoteKind::Endnote => ("endnotes", "endnote", "endnoteReference", "endnoteRef"),
    }
}

pub(crate) fn resolve_notes_part_id(pkg: &OoxmlPackage, note_kind: NoteKind) -> Option<PartId> {
    let main_id = pkg.main_part_id();
    let (default_path, _, rel_type, _) = note_part_meta(note_kind);
    for rel in pkg.relationships().for_owner(Some(main_id)) {
        if rel.rel_type == rel_type
            && rel.target_mode == TargetMode::Internal
            && let Some(target) = &rel.resolved_target
            && pkg.part(target).is_some()
        {
            return Some(target.clone());
        }
    }
    PartId::new(default_path)
        .ok()
        .filter(|id| pkg.part(id).is_some())
}

fn build_separator_note(
    note_kind: NoteKind,
    id_val: &str,
    sep_type: &str,
    sep_kind: NodeKind,
    sep_local: &str,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    let (_, note_local, _, _) = note_element_names(note_kind);
    let sep_elem = builder.elem(alloc.alloc(), sep_kind, sep_local, Vec::new(), Vec::new());
    let run = builder.elem(
        alloc.alloc(),
        NodeKind::Run,
        "r",
        Vec::new(),
        vec![OoxmlNode::Element(sep_elem)],
    );
    let para = builder.elem(
        alloc.alloc(),
        NodeKind::Paragraph,
        "p",
        Vec::new(),
        vec![OoxmlNode::Element(run)],
    );
    builder.elem(
        alloc.alloc(),
        NodeKind::Note,
        note_local,
        vec![builder.attr("type", sep_type), builder.attr("id", id_val)],
        vec![OoxmlNode::Element(para)],
    )
}

pub(crate) fn ensure_notes_part_with_separators(
    pkg: &mut OoxmlPackage,
    note_kind: NoteKind,
    touched_parts: &mut Vec<PartId>,
) -> Result<OoxmlPart, StoreRejection> {
    let main_id = pkg.main_part_id().clone();
    let (default_path, content_type, rel_type, rel_target) = note_part_meta(note_kind);
    let (root_local, _, _, _) = note_element_names(note_kind);
    let root_kind = match note_kind {
        NoteKind::Footnote => NodeKind::Footnotes,
        NoteKind::Endnote => NodeKind::Endnotes,
    };

    let (part_id, mut part) = if let Some(existing_id) = resolve_notes_part_id(pkg, note_kind) {
        let existing = pkg
            .part(&existing_id)
            .ok_or(StoreRejection::NodeNotFound)?
            .clone();
        (existing_id, existing)
    } else {
        let pid = PartId::new(default_path)
            .map_err(|e| StoreRejection::InvalidOperation(e.to_string()))?;
        let mut alloc = NodeIdAllocator::new();
        let root = Arc::new(OoxmlElement {
            id: alloc.alloc(),
            kind: root_kind,
            prefix_tag: PrefixTag::W,
            namespace: XmlNamespace::Wml,
            local_name: Arc::from(root_local),
            meta: ElementMeta::from_parts(
                None,
                Arc::from(vec![NamespaceBinding {
                    prefix: "w".to_owned(),
                    namespace: XmlNamespace::Wml,
                }]),
            ),
            attributes: Box::new([]),
            children: Box::new([]),
        });
        let created = OoxmlPart {
            part_id: pid.clone(),
            content_type: content_type.to_owned(),
            root,
        };
        (pid, created)
    };

    let builder = WmlBuilder::for_part(&part);
    let mut alloc = NodeIdAllocator::from_part(&part);
    let has_sep = part.root.children.iter().any(|c| {
        c.as_element()
            .is_some_and(|e| e.kind == NodeKind::Note && e.wml_attr("id") == Some("-1"))
    });
    let has_cont_sep = part.root.children.iter().any(|c| {
        c.as_element()
            .is_some_and(|e| e.kind == NodeKind::Note && e.wml_attr("id") == Some("0"))
    });

    if !has_sep || !has_cont_sep {
        let mut prefix_notes = Vec::new();
        if !has_sep {
            prefix_notes.push(OoxmlNode::Element(build_separator_note(
                note_kind,
                "-1",
                "separator",
                NodeKind::Separator,
                "separator",
                &builder,
                &mut alloc,
            )));
        }
        if !has_cont_sep {
            prefix_notes.push(OoxmlNode::Element(build_separator_note(
                note_kind,
                "0",
                "continuationSeparator",
                NodeKind::ContinuationSeparator,
                "continuationSeparator",
                &builder,
                &mut alloc,
            )));
        }
        prefix_notes.extend(part.root.children.iter().cloned());
        part.root = part.root.with_children(prefix_notes);
    }

    ensure_part(pkg, part.clone()).map_err(map_store_err)?;
    let has_rel = pkg
        .relationships()
        .find_by_type(Some(&main_id), rel_type)
        .is_some();
    if !has_rel {
        add_relationship(
            pkg,
            Some(&main_id),
            rel_type,
            rel_target,
            TargetMode::Internal,
        )
        .map_err(map_store_err)?;
        if let Ok(doc_rels) = rels_part_for(Some(&main_id)) {
            push_unique_part(touched_parts, doc_rels);
        }
    }
    push_unique_part(touched_parts, part_id);
    Ok(part)
}

pub(crate) fn allocate_positive_note_id(notes_part: &OoxmlPart) -> i32 {
    let mut used = HashSet::new();
    let mut max_id = 0i32;
    for child in &notes_part.root.children {
        if let Some(ce) = child.as_element()
            && ce.kind == NodeKind::Note
            && let Some(raw) = ce.wml_attr("id")
            && let Some(id) = parse_i32_bytes(raw.as_bytes())
        {
            used.insert(id);
            if id > max_id {
                max_id = id;
            }
        }
    }
    let mut next = max_id.saturating_add(1).max(1);
    while used.contains(&next) {
        next = next.saturating_add(1);
    }
    next
}

fn insert_run_at_offset(
    children: &[OoxmlNode],
    offset: usize,
    run: Arc<OoxmlElement>,
    depth: usize,
) -> (Vec<OoxmlNode>, bool) {
    if depth > MAX_INLINE_DEPTH {
        return (children.to_vec(), false);
    }
    let mut cursor = 0usize;
    let mut out = Vec::with_capacity(children.len() + 1);
    let mut inserted = false;

    for child in children {
        let Some(ce) = child.as_element() else {
            out.push(child.clone());
            continue;
        };
        if inserted || is_ppr(ce) || is_skipped_inline(ce) {
            out.push(child.clone());
            continue;
        }
        let len = elem_utf16_len(ce);
        let c_start = cursor;
        let c_end = cursor + len;

        if offset == c_start {
            out.push(OoxmlNode::Element(Arc::clone(&run)));
            out.push(child.clone());
            inserted = true;
            cursor = c_end;
            continue;
        }

        if offset > c_start && offset < c_end {
            if ce.kind == NodeKind::Hyperlink
                || ce.kind == NodeKind::FldSimple
                || is_transparent_inline_wrapper(ce)
            {
                let (nested, did) = insert_run_at_offset(
                    &ce.children,
                    offset - c_start,
                    Arc::clone(&run),
                    depth + 1,
                );
                out.push(OoxmlNode::Element(ce.with_children(nested)));
                inserted = did;
                cursor = c_end;
                continue;
            } else if (ce.kind == NodeKind::ContentControl || ce.is_wml("sdt"))
                && let Some(idx) = sdt_content_index(ce)
                && let Some(content) = ce.children[idx].as_element()
            {
                let (nested, did) = insert_run_at_offset(
                    &content.children,
                    offset - c_start,
                    Arc::clone(&run),
                    depth + 1,
                );
                let mut next_sdt = ce.children.to_vec();
                next_sdt[idx] = OoxmlNode::Element(content.with_children(nested));
                out.push(OoxmlNode::Element(ce.with_children(next_sdt)));
                inserted = did;
                cursor = c_end;
                continue;
            }
        }

        out.push(child.clone());
        cursor = c_end;
        if cursor == offset && len > 0 {
            out.push(OoxmlNode::Element(Arc::clone(&run)));
            inserted = true;
        }
    }

    if !inserted && depth == 0 {
        out.push(OoxmlNode::Element(run));
        inserted = true;
    }
    (out, inserted)
}

fn apply_insert_note(
    pkg: &mut OoxmlPackage,
    note_kind: NoteKind,
    paragraph_id: NodeId,
    offset: usize,
    text: &str,
) -> Result<LifecycleSummary, StoreRejection> {
    validate_inline_plain_text("note text", text)?;
    let main_id = pkg.main_part_id().clone();
    let main_part = pkg.main_part().clone();
    let main_index = PartIndex::build(&main_part);
    let body = find_body(&main_part)?;
    let loc = main_index
        .location(paragraph_id)
        .ok_or(StoreRejection::NodeNotFound)?;
    if loc.story_root != body.id {
        return Err(StoreRejection::InvalidOperation(
            "footnotes and endnotes can only be anchored inside the main body story".to_owned(),
        ));
    }
    let para =
        require_paragraph_editable(&main_part, &main_index, paragraph_id, offset, offset, true)?;

    let mut touched = vec![main_id];
    let notes_part = ensure_notes_part_with_separators(pkg, note_kind, &mut touched)?;
    if subtree_has_revision_markup(&notes_part.root) {
        return Err(StoreRejection::TrackedChangesUnsupported);
    }

    let note_num_id = allocate_positive_note_id(&notes_part);
    let note_id_str = note_num_id.to_string();
    let (_, note_local, ref_local, note_ref_local) = note_element_names(note_kind);

    let notes_builder = WmlBuilder::for_part(&notes_part);
    let mut notes_alloc = NodeIdAllocator::from_part(&notes_part);
    let vert_align = notes_builder.generic_wml(
        notes_alloc.alloc(),
        "vertAlign",
        vec![notes_builder.attr("val", "superscript")],
        Vec::new(),
    );
    let note_rpr = notes_builder.elem(
        notes_alloc.alloc(),
        NodeKind::RunProperties,
        "rPr",
        Vec::new(),
        vec![OoxmlNode::Element(vert_align)],
    );
    let note_ref_mark = notes_builder.elem(
        notes_alloc.alloc(),
        NodeKind::NoteRef,
        note_ref_local,
        Vec::new(),
        Vec::new(),
    );
    let mut note_p_children = vec![OoxmlNode::Element(notes_builder.elem(
        notes_alloc.alloc(),
        NodeKind::Run,
        "r",
        Vec::new(),
        vec![
            OoxmlNode::Element(note_rpr),
            OoxmlNode::Element(note_ref_mark),
        ],
    ))];
    if !text.is_empty() {
        let t_elem = notes_builder.text_elem(&mut notes_alloc, text);
        note_p_children.push(OoxmlNode::Element(notes_builder.elem(
            notes_alloc.alloc(),
            NodeKind::Run,
            "r",
            Vec::new(),
            vec![OoxmlNode::Element(t_elem)],
        )));
    }
    let note_para = notes_builder.elem(
        notes_alloc.alloc(),
        NodeKind::Paragraph,
        "p",
        Vec::new(),
        note_p_children,
    );
    let note_elem_id = notes_alloc.alloc();
    let note_elem = notes_builder.elem(
        note_elem_id,
        NodeKind::Note,
        note_local,
        vec![notes_builder.attr("id", note_id_str.as_str())],
        vec![OoxmlNode::Element(note_para)],
    );
    let mut next_notes_children = notes_part.root.children.to_vec();
    next_notes_children.push(OoxmlNode::Element(note_elem));
    let updated_notes = OoxmlPart {
        part_id: notes_part.part_id,
        content_type: notes_part.content_type,
        root: notes_part.root.with_children(next_notes_children),
    };
    ensure_part(pkg, updated_notes).map_err(map_store_err)?;

    let body_builder = WmlBuilder::for_part(&main_part);
    let mut body_alloc = NodeIdAllocator::from_part(&main_part);
    let split_para = split_paragraph_runs_at(para, offset, &body_builder, &mut body_alloc)?;
    let ref_vert = body_builder.generic_wml(
        body_alloc.alloc(),
        "vertAlign",
        vec![body_builder.attr("val", "superscript")],
        Vec::new(),
    );
    let ref_rpr = body_builder.elem(
        body_alloc.alloc(),
        NodeKind::RunProperties,
        "rPr",
        Vec::new(),
        vec![OoxmlNode::Element(ref_vert)],
    );
    let ref_elem_id = body_alloc.alloc();
    let ref_elem = body_builder.elem(
        ref_elem_id,
        NodeKind::NoteReference,
        ref_local,
        vec![body_builder.attr("id", note_id_str)],
        Vec::new(),
    );
    let ref_run = body_builder.elem(
        body_alloc.alloc(),
        NodeKind::Run,
        "r",
        Vec::new(),
        vec![OoxmlNode::Element(ref_rpr), OoxmlNode::Element(ref_elem)],
    );
    let (next_para_children, _) = insert_run_at_offset(&split_para.children, offset, ref_run, 0);
    let updated_para = split_para.with_children(next_para_children);
    let updated_main =
        replace_element_in_part(&main_part, &main_index, paragraph_id, updated_para)?;
    ensure_part(pkg, updated_main).map_err(map_store_err)?;

    Ok(LifecycleSummary {
        story: StoryScope::NotesPart { note_kind },
        dirty_nodes: vec![paragraph_id],
        created_nodes: vec![note_elem_id, ref_elem_id],
        deleted_nodes: Vec::new(),
        touched_parts: touched,
    })
}

fn collect_note_ref_ids(
    elem: &OoxmlElement,
    ref_local: &str,
    note_id_str: &str,
    out: &mut Vec<NodeId>,
) {
    if elem.kind == NodeKind::NoteReference
        && elem.local_name.as_ref() == ref_local
        && elem.wml_attr("id") == Some(note_id_str)
    {
        out.push(elem.id);
    }
    for child in &elem.children {
        if let Some(ce) = child.as_element() {
            collect_note_ref_ids(ce, ref_local, note_id_str, out);
        }
    }
}

fn has_revision_ancestor(part: &OoxmlPart, index: &PartIndex, node_id: NodeId) -> bool {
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

fn strip_note_references_in_node(
    elem: &Arc<OoxmlElement>,
    doomed: &HashSet<NodeId>,
) -> Option<Arc<OoxmlElement>> {
    if elem.kind == NodeKind::Run {
        let mut changed = false;
        let mut kept = Vec::with_capacity(elem.children.len());
        for child in &elem.children {
            if let Some(ce) = child.as_element()
                && doomed.contains(&ce.id)
            {
                changed = true;
                continue;
            }
            kept.push(child.clone());
        }
        if !changed {
            return Some(Arc::clone(elem));
        }
        let has_content = kept
            .iter()
            .any(|c| c.as_element().is_none_or(|e| !is_rpr(e)));
        return has_content.then(|| elem.with_children(kept));
    }

    let mut changed = false;
    let mut next_children = Vec::with_capacity(elem.children.len());
    for child in &elem.children {
        match child {
            OoxmlNode::Text(_) => next_children.push(child.clone()),
            OoxmlNode::Element(ce) => match strip_note_references_in_node(ce, doomed) {
                Some(updated) => {
                    if !Arc::ptr_eq(&updated, ce) {
                        changed = true;
                    }
                    next_children.push(OoxmlNode::Element(updated));
                }
                None => {
                    changed = true;
                }
            },
        }
    }
    if changed {
        Some(elem.with_children(next_children))
    } else {
        Some(Arc::clone(elem))
    }
}

fn apply_delete_note(
    pkg: &mut OoxmlPackage,
    note_kind: NoteKind,
    note_id: i32,
) -> Result<LifecycleSummary, StoreRejection> {
    if note_id <= 0 {
        return Err(StoreRejection::InvalidArgs(
            "DeleteNote requires a positive note_id (cannot delete separator notes)".to_owned(),
        ));
    }
    let notes_part_id =
        resolve_notes_part_id(pkg, note_kind).ok_or(StoreRejection::NodeNotFound)?;
    let notes_part = pkg
        .part(&notes_part_id)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let note_id_str = note_id.to_string();
    let target_note = notes_part
        .root
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.kind == NodeKind::Note && e.wml_attr("id") == Some(note_id_str.as_str()))
        .ok_or(StoreRejection::NodeNotFound)?;
    if subtree_has_revision_markup(target_note) {
        return Err(StoreRejection::TrackedChangesUnsupported);
    }
    let doomed_note_node_id = target_note.id;

    let main_id = pkg.main_part_id().clone();
    let main_part = pkg.main_part().clone();
    let main_index = PartIndex::build(&main_part);
    let (_, _, ref_local, _) = note_element_names(note_kind);

    let mut doomed_refs = Vec::new();
    collect_note_ref_ids(&main_part.root, ref_local, &note_id_str, &mut doomed_refs);
    for &rid in &doomed_refs {
        if has_revision_ancestor(&main_part, &main_index, rid) {
            return Err(StoreRejection::TrackedChangesUnsupported);
        }
        let lock = ancestor_sdt_lock(&main_part, &main_index, rid);
        if lock.content_locked || lock.data_bound {
            return Err(StoreRejection::ContentControlLocked);
        }
    }

    let next_notes_children: Vec<OoxmlNode> = notes_part
        .root
        .children
        .iter()
        .filter(|c| c.as_element().is_none_or(|e| e.id != doomed_note_node_id))
        .cloned()
        .collect();
    let updated_notes = OoxmlPart {
        part_id: notes_part.part_id,
        content_type: notes_part.content_type,
        root: notes_part.root.with_children(next_notes_children),
    };
    ensure_part(pkg, updated_notes).map_err(map_store_err)?;

    let mut touched = vec![notes_part_id];
    if !doomed_refs.is_empty() {
        let doomed_set: HashSet<NodeId> = doomed_refs.iter().copied().collect();
        let next_main_root = strip_note_references_in_node(&main_part.root, &doomed_set)
            .unwrap_or_else(|| Arc::clone(&main_part.root));
        let updated_main = OoxmlPart {
            part_id: main_part.part_id,
            content_type: main_part.content_type,
            root: next_main_root,
        };
        ensure_part(pkg, updated_main).map_err(map_store_err)?;
        push_unique_part(&mut touched, main_id);
    }

    let mut deleted = vec![doomed_note_node_id];
    deleted.extend(doomed_refs);
    Ok(LifecycleSummary {
        story: StoryScope::NotesPart { note_kind },
        dirty_nodes: Vec::new(),
        created_nodes: Vec::new(),
        deleted_nodes: deleted,
        touched_parts: touched,
    })
}

struct NotePropsArgs {
    note_kind: NoteKind,
    section_index: Option<usize>,
    position: Option<NotePosition>,
    number_format: Option<NoteNumberFormat>,
    start_at: Option<u32>,
    restart: Option<NoteRestartRule>,
}

fn build_note_pr_element(
    existing: Option<&Arc<OoxmlElement>>,
    pr_local: &str,
    args: &NotePropsArgs,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    let trailing: Vec<OoxmlNode> = existing
        .map(|e| {
            e.children
                .iter()
                .filter(|c| {
                    c.as_element().is_none_or(|ce| {
                        !matches!(
                            ce.local_name.as_ref(),
                            "pos" | "numFmt" | "numStart" | "numRestart"
                        )
                    })
                })
                .map(|c| match c {
                    OoxmlNode::Element(ce) => {
                        OoxmlNode::Element(clone_subtree_fresh_ids(ce, alloc))
                    }
                    OoxmlNode::Text(_t) => c.clone(),
                })
                .collect()
        })
        .unwrap_or_default();

    let mut existing_vals: [Option<Arc<OoxmlElement>>; 4] = [None, None, None, None];
    if let Some(ex) = existing {
        for (slot, name) in ["pos", "numFmt", "numStart", "numRestart"]
            .iter()
            .enumerate()
        {
            existing_vals[slot] = ex
                .children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .find(|c| c.is_wml(name))
                .map(|c| clone_subtree_fresh_ids(c, alloc));
        }
    }

    if let Some(pos) = args.position {
        existing_vals[0] = Some(builder.generic_wml(
            alloc.alloc(),
            "pos",
            vec![builder.attr("val", pos.as_wml_str())],
            Vec::new(),
        ));
    }
    if let Some(fmt) = args.number_format {
        existing_vals[1] = Some(builder.generic_wml(
            alloc.alloc(),
            "numFmt",
            vec![builder.attr("val", fmt.as_wml_str())],
            Vec::new(),
        ));
    }
    if let Some(start) = args.start_at {
        existing_vals[2] = Some(builder.generic_wml(
            alloc.alloc(),
            "numStart",
            vec![builder.attr("val", start.to_string())],
            Vec::new(),
        ));
    }
    if let Some(restart) = args.restart {
        existing_vals[3] = Some(builder.generic_wml(
            alloc.alloc(),
            "numRestart",
            vec![builder.attr("val", restart.as_wml_str())],
            Vec::new(),
        ));
    }

    let mut children = Vec::with_capacity(4 + trailing.len());
    for item in existing_vals.into_iter().flatten() {
        children.push(OoxmlNode::Element(item));
    }
    children.extend(trailing);
    builder.generic_wml(alloc.alloc(), pr_local, Vec::new(), children)
}

fn apply_set_note_properties(
    pkg: &mut OoxmlPackage,
    args: NotePropsArgs,
) -> Result<LifecycleSummary, StoreRejection> {
    if args.start_at == Some(0) {
        return Err(StoreRejection::InvalidArgs(
            "note start_at must be >= 1".to_owned(),
        ));
    }
    if let Some(pos) = args.position {
        let valid = match args.note_kind {
            NoteKind::Footnote => {
                matches!(pos, NotePosition::PageBottom | NotePosition::BeneathText)
            }
            NoteKind::Endnote => matches!(pos, NotePosition::SectEnd | NotePosition::DocEnd),
        };
        if !valid {
            return Err(StoreRejection::InvalidArgs(format!(
                "note position {:?} is incompatible with {:?}",
                pos, args.note_kind
            )));
        }
    }

    let pr_local = match args.note_kind {
        NoteKind::Footnote => "footnotePr",
        NoteKind::Endnote => "endnotePr",
    };

    let mut touched = Vec::new();
    let mut dirty = Vec::new();

    match args.section_index {
        None => {
            let outcome =
                update_settings_element_with(pkg, pr_local, |builder, alloc, existing| {
                    Some(build_note_pr_element(
                        existing, pr_local, &args, builder, alloc,
                    ))
                })
                .map_err(map_store_err)?;
            if let Some(sp) = outcome.settings_part_id {
                push_unique_part(&mut touched, sp);
            }
            if let Some(rp) = outcome.rels_part_id {
                push_unique_part(&mut touched, rp);
            }
        }
        Some(idx) => {
            let main_snapshot = pkg.main_part().clone();
            let (updated_main, sect_id) =
                update_section_at(&main_snapshot, idx, |sect, builder, alloc| {
                    let base = match sect {
                        Some(s) => Arc::clone(s),
                        None => default_sect_pr(builder, alloc),
                    };
                    let existing_pr = sect_child(&base, pr_local);
                    let next_pr =
                        build_note_pr_element(existing_pr, pr_local, &args, builder, alloc);
                    let mut children = base.children.to_vec();
                    upsert_sect_child(&mut children, pr_local, next_pr);
                    Ok(base.with_children(children))
                })?;
            ensure_part(pkg, updated_main).map_err(map_store_err)?;
            push_unique_part(&mut touched, pkg.main_part_id().clone());
            dirty.push(sect_id);
        }
    }

    Ok(LifecycleSummary {
        story: StoryScope::Body,
        dirty_nodes: dirty,
        created_nodes: Vec::new(),
        deleted_nodes: Vec::new(),
        touched_parts: touched,
    })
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

fn default_office_colors() -> ThemeColorSchemeSpec {
    ThemeColorSchemeSpec {
        name: "Office".to_owned(),
        dk1: "000000".to_owned(),
        lt1: "FFFFFF".to_owned(),
        dk2: "44546A".to_owned(),
        lt2: "E7E6E6".to_owned(),
        accent1: "4472C4".to_owned(),
        accent2: "ED7D31".to_owned(),
        accent3: "A5A5A5".to_owned(),
        accent4: "FFC000".to_owned(),
        accent5: "5B9BD5".to_owned(),
        accent6: "70AD47".to_owned(),
        hlink: "0563C1".to_owned(),
        fol_hlink: "954F72".to_owned(),
    }
}

fn default_office_fonts() -> ThemeFontSchemeSpec {
    ThemeFontSchemeSpec {
        name: "Office".to_owned(),
        major_latin: "Calibri Light".to_owned(),
        minor_latin: "Calibri".to_owned(),
        major_east_asia: Some(String::new()),
        minor_east_asia: Some(String::new()),
        major_cs: Some(String::new()),
        minor_cs: Some(String::new()),
    }
}

fn normalize_hex_rgb6(label: &str, raw: &str) -> Result<String, StoreRejection> {
    let trimmed = raw.trim();
    let hex = trimmed.strip_prefix('#').unwrap_or(trimmed);
    if hex.len() == 6 && hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Ok(hex.to_ascii_uppercase());
    }
    if hex.len() == 3 && hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        let b = hex.as_bytes();
        let expanded = format!(
            "{0}{0}{1}{1}{2}{2}",
            char::from(b[0]),
            char::from(b[1]),
            char::from(b[2])
        );
        return Ok(expanded.to_ascii_uppercase());
    }
    Err(StoreRejection::InvalidArgs(format!(
        "{label} `{raw}` must be a 6-digit hex RGB color"
    )))
}

fn validate_theme_font_name(label: &str, raw: &str) -> Result<String, StoreRejection> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > MAX_THEME_FONT_NAME_LEN || !is_valid_xml_text(trimmed)
    {
        return Err(StoreRejection::InvalidArgs(format!(
            "{label} must be 1..={MAX_THEME_FONT_NAME_LEN} valid XML characters"
        )));
    }
    Ok(trimmed.to_owned())
}

fn validate_optional_font_name(
    label: &str,
    raw: Option<&str>,
) -> Result<Option<String>, StoreRejection> {
    let Some(v) = raw else {
        return Ok(None);
    };
    let trimmed = v.trim();
    if trimmed.len() > MAX_THEME_FONT_NAME_LEN || !is_valid_xml_text(trimmed) {
        return Err(StoreRejection::InvalidArgs(format!(
            "{label} exceeds {MAX_THEME_FONT_NAME_LEN} chars or contains invalid XML text"
        )));
    }
    Ok(Some(trimmed.to_owned()))
}

fn validate_color_scheme_spec(
    spec: &ThemeColorSchemeSpec,
) -> Result<ThemeColorSchemeSpec, StoreRejection> {
    validate_non_empty_xml("colors.name", &spec.name)?;
    Ok(ThemeColorSchemeSpec {
        name: spec.name.trim().to_owned(),
        dk1: normalize_hex_rgb6("colors.dk1", &spec.dk1)?,
        lt1: normalize_hex_rgb6("colors.lt1", &spec.lt1)?,
        dk2: normalize_hex_rgb6("colors.dk2", &spec.dk2)?,
        lt2: normalize_hex_rgb6("colors.lt2", &spec.lt2)?,
        accent1: normalize_hex_rgb6("colors.accent1", &spec.accent1)?,
        accent2: normalize_hex_rgb6("colors.accent2", &spec.accent2)?,
        accent3: normalize_hex_rgb6("colors.accent3", &spec.accent3)?,
        accent4: normalize_hex_rgb6("colors.accent4", &spec.accent4)?,
        accent5: normalize_hex_rgb6("colors.accent5", &spec.accent5)?,
        accent6: normalize_hex_rgb6("colors.accent6", &spec.accent6)?,
        hlink: normalize_hex_rgb6("colors.hlink", &spec.hlink)?,
        fol_hlink: normalize_hex_rgb6("colors.fol_hlink", &spec.fol_hlink)?,
    })
}

fn validate_font_scheme_spec(
    spec: &ThemeFontSchemeSpec,
) -> Result<ThemeFontSchemeSpec, StoreRejection> {
    validate_non_empty_xml("fonts.name", &spec.name)?;
    Ok(ThemeFontSchemeSpec {
        name: spec.name.trim().to_owned(),
        major_latin: validate_theme_font_name("fonts.major_latin", &spec.major_latin)?,
        minor_latin: validate_theme_font_name("fonts.minor_latin", &spec.minor_latin)?,
        major_east_asia: validate_optional_font_name(
            "fonts.major_east_asia",
            spec.major_east_asia.as_deref(),
        )?,
        minor_east_asia: validate_optional_font_name(
            "fonts.minor_east_asia",
            spec.minor_east_asia.as_deref(),
        )?,
        major_cs: validate_optional_font_name("fonts.major_cs", spec.major_cs.as_deref())?,
        minor_cs: validate_optional_font_name("fonts.minor_cs", spec.minor_cs.as_deref())?,
    })
}

fn is_dml(elem: &OoxmlElement, local: &str) -> bool {
    elem.namespace == XmlNamespace::DrawingMl && elem.local_name.as_ref() == local
}

fn build_clr_scheme_elem(
    spec: &ThemeColorSchemeSpec,
    existing: Option<&OoxmlElement>,
    builder: &DmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    let slots: [(&str, &str); 12] = [
        ("dk1", &spec.dk1),
        ("lt1", &spec.lt1),
        ("dk2", &spec.dk2),
        ("lt2", &spec.lt2),
        ("accent1", &spec.accent1),
        ("accent2", &spec.accent2),
        ("accent3", &spec.accent3),
        ("accent4", &spec.accent4),
        ("accent5", &spec.accent5),
        ("accent6", &spec.accent6),
        ("hlink", &spec.hlink),
        ("folHlink", &spec.fol_hlink),
    ];
    let mut children: Vec<OoxmlNode> = slots
        .into_iter()
        .map(|(slot_name, hex)| {
            let srgb = builder.elem(
                alloc,
                "srgbClr",
                vec![OoxmlAttribute::unprefixed("val", hex)],
                Vec::new(),
            );
            OoxmlNode::Element(builder.elem(
                alloc,
                slot_name,
                Vec::new(),
                vec![OoxmlNode::Element(srgb)],
            ))
        })
        .collect();
    if let Some(prev) = existing {
        for node in &prev.children {
            if let Some(ce) = node.as_element()
                && !matches!(
                    ce.local_name.as_ref(),
                    "dk1"
                        | "lt1"
                        | "dk2"
                        | "lt2"
                        | "accent1"
                        | "accent2"
                        | "accent3"
                        | "accent4"
                        | "accent5"
                        | "accent6"
                        | "hlink"
                        | "folHlink"
                )
            {
                children.push(OoxmlNode::Element(clone_subtree_fresh_ids(ce, alloc)));
            }
        }
    }
    builder.elem(
        alloc,
        "clrScheme",
        vec![OoxmlAttribute::unprefixed("name", spec.name.as_str())],
        children,
    )
}

fn build_font_collection_elem(
    local: &str,
    latin: &str,
    ea: Option<&str>,
    cs: Option<&str>,
    existing: Option<&OoxmlElement>,
    builder: &DmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    let existing_attr = |child_name: &str| -> String {
        existing
            .and_then(|p| {
                p.children
                    .iter()
                    .filter_map(OoxmlNode::as_element)
                    .find(|e| is_dml(e, child_name))
            })
            .and_then(|e| e.attr(&XmlNamespace::None, "typeface"))
            .unwrap_or("")
            .to_owned()
    };
    let ea_val = ea.map_or_else(|| existing_attr("ea"), str::to_owned);
    let cs_val = cs.map_or_else(|| existing_attr("cs"), str::to_owned);

    let mut children = vec![
        OoxmlNode::Element(builder.elem(
            alloc,
            "latin",
            vec![OoxmlAttribute::unprefixed("typeface", latin)],
            Vec::new(),
        )),
        OoxmlNode::Element(builder.elem(
            alloc,
            "ea",
            vec![OoxmlAttribute::unprefixed("typeface", ea_val)],
            Vec::new(),
        )),
        OoxmlNode::Element(builder.elem(
            alloc,
            "cs",
            vec![OoxmlAttribute::unprefixed("typeface", cs_val)],
            Vec::new(),
        )),
    ];
    if let Some(prev) = existing {
        for node in &prev.children {
            if let Some(ce) = node.as_element()
                && !(ce.namespace == XmlNamespace::DrawingMl
                    && matches!(ce.local_name.as_ref(), "latin" | "ea" | "cs"))
            {
                children.push(OoxmlNode::Element(clone_subtree_fresh_ids(ce, alloc)));
            }
        }
    }
    builder.elem(alloc, local, Vec::new(), children)
}

fn build_font_scheme_elem(
    spec: &ThemeFontSchemeSpec,
    existing: Option<&OoxmlElement>,
    builder: &DmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    let existing_major = existing.and_then(|p| {
        p.children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| is_dml(e, "majorFont"))
    });
    let existing_minor = existing.and_then(|p| {
        p.children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| is_dml(e, "minorFont"))
    });
    let mut children = vec![
        OoxmlNode::Element(build_font_collection_elem(
            "majorFont",
            &spec.major_latin,
            spec.major_east_asia.as_deref(),
            spec.major_cs.as_deref(),
            existing_major.map(Arc::as_ref),
            builder,
            alloc,
        )),
        OoxmlNode::Element(build_font_collection_elem(
            "minorFont",
            &spec.minor_latin,
            spec.minor_east_asia.as_deref(),
            spec.minor_cs.as_deref(),
            existing_minor.map(Arc::as_ref),
            builder,
            alloc,
        )),
    ];
    if let Some(prev) = existing {
        for node in &prev.children {
            if let Some(ce) = node.as_element()
                && !(ce.namespace == XmlNamespace::DrawingMl
                    && matches!(ce.local_name.as_ref(), "majorFont" | "minorFont"))
            {
                children.push(OoxmlNode::Element(clone_subtree_fresh_ids(ce, alloc)));
            }
        }
    }
    builder.elem(
        alloc,
        "fontScheme",
        vec![OoxmlAttribute::unprefixed("name", spec.name.as_str())],
        children,
    )
}

fn build_default_fmt_scheme(
    builder: &DmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    let lists = [
        "fillStyleLst",
        "lnStyleLst",
        "effectStyleLst",
        "bgFillStyleLst",
    ];
    let children = lists
        .into_iter()
        .map(|name| OoxmlNode::Element(builder.elem(alloc, name, Vec::new(), Vec::new())))
        .collect();
    builder.elem(
        alloc,
        "fmtScheme",
        vec![OoxmlAttribute::unprefixed("name", "Office")],
        children,
    )
}

fn update_theme_elements(
    existing_te: Option<&OoxmlElement>,
    colors: Option<&ThemeColorSchemeSpec>,
    fonts: Option<&ThemeFontSchemeSpec>,
    builder: &DmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    let existing_clr = existing_te.and_then(|te| {
        te.children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| is_dml(e, "clrScheme"))
    });
    let existing_font = existing_te.and_then(|te| {
        te.children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| is_dml(e, "fontScheme"))
    });
    let next_clr = if let Some(spec) = colors {
        build_clr_scheme_elem(spec, existing_clr.map(Arc::as_ref), builder, alloc)
    } else if let Some(prev) = existing_clr {
        clone_subtree_fresh_ids(prev, alloc)
    } else {
        build_clr_scheme_elem(&default_office_colors(), None, builder, alloc)
    };
    let next_font = if let Some(spec) = fonts {
        build_font_scheme_elem(spec, existing_font.map(Arc::as_ref), builder, alloc)
    } else if let Some(prev) = existing_font {
        clone_subtree_fresh_ids(prev, alloc)
    } else {
        build_font_scheme_elem(&default_office_fonts(), None, builder, alloc)
    };

    let mut trailing = Vec::new();
    let mut saw_fmt_scheme = false;
    if let Some(te) = existing_te {
        for node in &te.children {
            if let Some(ce) = node.as_element() {
                if is_dml(ce, "clrScheme") || is_dml(ce, "fontScheme") {
                    continue;
                }
                if is_dml(ce, "fmtScheme") {
                    saw_fmt_scheme = true;
                }
                trailing.push(OoxmlNode::Element(clone_subtree_fresh_ids(ce, alloc)));
            }
        }
    }
    if !saw_fmt_scheme {
        trailing.insert(
            0,
            OoxmlNode::Element(build_default_fmt_scheme(builder, alloc)),
        );
    }

    let mut children = Vec::with_capacity(2 + trailing.len());
    children.push(OoxmlNode::Element(next_clr));
    children.push(OoxmlNode::Element(next_font));
    children.extend(trailing);
    builder.elem(alloc, "themeElements", Vec::new(), children)
}

fn upsert_theme_root(
    existing_part: Option<&OoxmlPart>,
    part_id: PartId,
    name: Option<&str>,
    colors: Option<&ThemeColorSchemeSpec>,
    fonts: Option<&ThemeFontSchemeSpec>,
) -> OoxmlPart {
    let builder = existing_part.map_or(
        DmlBuilder {
            prefix_tag: PrefixTag::A,
            custom_prefix: None,
        },
        DmlBuilder::for_part,
    );
    let mut alloc = NodeIdAllocator::new();
    let existing_root = existing_part.map(|p| p.root.as_ref());
    let existing_te = existing_root.and_then(|r| {
        r.children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| is_dml(e, "themeElements"))
    });
    let next_te = update_theme_elements(
        existing_te.map(Arc::as_ref),
        colors,
        fonts,
        &builder,
        &mut alloc,
    );

    let mut children = vec![OoxmlNode::Element(next_te)];
    if let Some(root) = existing_root {
        for node in &root.children {
            if let Some(ce) = node.as_element()
                && !is_dml(ce, "themeElements")
            {
                children.push(OoxmlNode::Element(clone_subtree_fresh_ids(ce, &mut alloc)));
            }
        }
    }

    let mut attrs: Vec<OoxmlAttribute> = existing_root
        .map(|r| {
            r.attributes
                .iter()
                .filter(|a| !(a.namespace == XmlNamespace::None && a.local_name.as_ref() == "name"))
                .cloned()
                .collect()
        })
        .unwrap_or_default();
    let theme_name = name.map(str::to_owned).or_else(|| {
        existing_root
            .and_then(|r| r.attr(&XmlNamespace::None, "name"))
            .map(str::to_owned)
    });
    attrs.push(OoxmlAttribute::unprefixed(
        "name",
        theme_name.as_deref().unwrap_or("Office Theme"),
    ));

    let bindings: Arc<[NamespaceBinding]> = existing_root.map_or_else(
        || {
            Arc::from(vec![NamespaceBinding {
                prefix: "a".to_owned(),
                namespace: XmlNamespace::DrawingMl,
            }])
        },
        |r| Arc::from(r.namespace_bindings()),
    );
    let root = Arc::new(OoxmlElement {
        id: alloc.alloc(),
        kind: NodeKind::Generic,
        prefix_tag: builder.prefix_tag,
        namespace: XmlNamespace::DrawingMl,
        local_name: Arc::from("theme"),
        meta: ElementMeta::from_parts(builder.custom_prefix, bindings),
        attributes: attrs.into_boxed_slice(),
        children: children.into_boxed_slice(),
    });
    OoxmlPart {
        part_id,
        content_type: CONTENT_TYPE_THEME.to_owned(),
        root,
    }
}

fn resolve_target_theme_part(pkg: &OoxmlPackage) -> Result<(PartId, bool), StoreRejection> {
    let main_id = pkg.main_part_id();
    for rel in pkg.relationships().for_owner(Some(main_id)) {
        if rel.rel_type == REL_TYPE_THEME
            && rel.target_mode == TargetMode::Internal
            && let Some(target) = &rel.resolved_target
            && pkg.part(target).is_some()
        {
            return Ok((target.clone(), true));
        }
    }
    let default_id = PartId::new("word/theme/theme1.xml")
        .map_err(|e| StoreRejection::InvalidOperation(e.to_string()))?;
    if pkg.part(&default_id).is_some() {
        return Ok((default_id, false));
    }
    if part_exists_case_insensitive(pkg, default_id.as_str()) {
        return Err(StoreRejection::InvalidOperation(
            "word/theme/theme1.xml exists as non-XML raw part".to_owned(),
        ));
    }
    Ok((default_id, false))
}

fn apply_theme(
    pkg: &mut OoxmlPackage,
    name: Option<&str>,
    colors: Option<&ThemeColorSchemeSpec>,
    fonts: Option<&ThemeFontSchemeSpec>,
) -> Result<LifecycleSummary, StoreRejection> {
    if name.is_none() && colors.is_none() && fonts.is_none() {
        return Err(StoreRejection::InvalidArgs(
            "ApplyTheme requires at least one of name, colors, or fonts".to_owned(),
        ));
    }
    let clean_name = match name {
        Some(n) => {
            validate_non_empty_xml("theme.name", n)?;
            Some(n.trim().to_owned())
        }
        None => None,
    };
    let clean_colors = colors.map(validate_color_scheme_spec).transpose()?;
    let clean_fonts = fonts.map(validate_font_scheme_spec).transpose()?;

    let main_id = pkg.main_part_id().clone();
    let (theme_part_id, has_rel) = resolve_target_theme_part(pkg)?;
    let existing = pkg.part(&theme_part_id).cloned();
    let updated = upsert_theme_root(
        existing.as_ref(),
        theme_part_id.clone(),
        clean_name.as_deref(),
        clean_colors.as_ref(),
        clean_fonts.as_ref(),
    );
    ensure_part(pkg, updated).map_err(map_store_err)?;

    let mut touched = vec![theme_part_id.clone()];
    if !has_rel {
        let rel_target = relative_from_word_dir(&theme_part_id);
        add_relationship(
            pkg,
            Some(&main_id),
            REL_TYPE_THEME,
            &rel_target,
            TargetMode::Internal,
        )
        .map_err(map_store_err)?;
        if let Ok(doc_rels) = rels_part_for(Some(&main_id)) {
            push_unique_part(&mut touched, doc_rels);
        }
    }

    Ok(LifecycleSummary {
        story: StoryScope::Body,
        dirty_nodes: Vec::new(),
        created_nodes: Vec::new(),
        deleted_nodes: Vec::new(),
        touched_parts: touched,
    })
}

fn push_settings_outcome_parts(
    touched: &mut Vec<PartId>,
    outcome: crate::package_edit::SettingsEditOutcome,
) {
    if let Some(sp) = outcome.settings_part_id {
        push_unique_part(touched, sp);
    }
    if let Some(rp) = outcome.rels_part_id {
        push_unique_part(touched, rp);
    }
}

fn apply_set_mirror_margins(
    pkg: &mut OoxmlPackage,
    enabled: bool,
) -> Result<LifecycleSummary, StoreRejection> {
    let elem = enabled.then(|| wml_flag_element("mirrorMargins"));
    let outcome = upsert_settings_element(pkg, "mirrorMargins", elem).map_err(map_store_err)?;
    let mut touched = Vec::new();
    push_settings_outcome_parts(&mut touched, outcome);
    Ok(LifecycleSummary {
        story: StoryScope::Body,
        dirty_nodes: Vec::new(),
        created_nodes: Vec::new(),
        deleted_nodes: Vec::new(),
        touched_parts: touched,
    })
}

fn apply_set_page_background(
    pkg: &mut OoxmlPackage,
    color_hex: Option<&str>,
) -> Result<LifecycleSummary, StoreRejection> {
    let normalized = color_hex
        .map(|raw| normalize_hex_rgb6("background.color", raw))
        .transpose()?;
    let main_snapshot = pkg.main_part().clone();
    let prev_bg_id = main_snapshot
        .root
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("background"))
        .map(|e| e.id);

    let mut touched = Vec::new();
    let mut dirty = Vec::new();
    let mut created = Vec::new();
    let mut deleted = Vec::new();

    if normalized.is_some() || prev_bg_id.is_some() {
        let mut alloc = NodeIdAllocator::from_part(&main_snapshot);
        let builder = WmlBuilder::for_part(&main_snapshot);
        let mut children: Vec<OoxmlNode> = main_snapshot
            .root
            .children
            .iter()
            .filter(|n| n.as_element().is_none_or(|e| !e.is_wml("background")))
            .cloned()
            .collect();
        if let Some(hex) = normalized.as_deref() {
            let bg_id = alloc.alloc();
            let bg = builder.generic_wml(
                bg_id,
                "background",
                vec![builder.attr("color", hex)],
                Vec::new(),
            );
            let insert_at = children
                .iter()
                .position(|n| n.as_element().is_some_and(|e| e.is_wml("body")))
                .unwrap_or(children.len());
            children.insert(insert_at, OoxmlNode::Element(bg));
            dirty.push(main_snapshot.root.id);
            if let Some(old_id) = prev_bg_id {
                deleted.push(old_id);
            }
            created.push(bg_id);
        } else if let Some(old_id) = prev_bg_id {
            dirty.push(main_snapshot.root.id);
            deleted.push(old_id);
        }

        let updated_main = OoxmlPart {
            part_id: main_snapshot.part_id.clone(),
            content_type: main_snapshot.content_type.clone(),
            root: main_snapshot.root.with_children(children),
        };
        ensure_part(pkg, updated_main).map_err(map_store_err)?;
        push_unique_part(&mut touched, main_snapshot.part_id);
    }

    let settings_elem = normalized
        .as_ref()
        .map(|_| wml_flag_element("displayBackgroundShape"));
    let outcome = upsert_settings_element(pkg, "displayBackgroundShape", settings_elem)
        .map_err(map_store_err)?;
    push_settings_outcome_parts(&mut touched, outcome);

    Ok(LifecycleSummary {
        story: StoryScope::Body,
        dirty_nodes: dirty,
        created_nodes: created,
        deleted_nodes: deleted,
        touched_parts: touched,
    })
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

fn core_prop_values(props: &DocumentCoreProperties) -> [Option<&str>; 9] {
    [
        props.title.as_deref(),
        props.subject.as_deref(),
        props.creator.as_deref(),
        props.keywords.as_deref(),
        props.description.as_deref(),
        props.category.as_deref(),
        props.last_modified_by.as_deref(),
        props.created.as_deref(),
        props.modified.as_deref(),
    ]
}

fn core_prop_field_index(elem: &OoxmlElement) -> Option<usize> {
    let ns = elem.namespace.as_str();
    let local = elem.local_name.as_ref();
    CORE_PROP_SPECS
        .iter()
        .position(|&(spec_ns, _, spec_local, _)| ns == spec_ns && local == spec_local)
}

fn resolve_root_metadata_part(
    pkg: &OoxmlPackage,
    rel_type: &str,
    default_path: &str,
) -> Option<(PartId, bool)> {
    if let Some(rel) = pkg.relationships().find_by_type(None, rel_type)
        && rel.target_mode == TargetMode::Internal
        && let Some(target) = &rel.resolved_target
    {
        return Some((target.clone(), true));
    }
    PartId::new(default_path)
        .ok()
        .map(|fallback| (fallback, false))
}

fn collect_elem_text(elem: &OoxmlElement) -> Option<String> {
    let mut text = String::new();
    for child in &elem.children {
        if let Some(t) = child.as_text() {
            text.push_str(&t.value);
        }
    }
    if text.is_empty() { None } else { Some(text) }
}

/// Reads Dublin Core & package core properties from `docProps/core.xml` if present.
#[must_use]
pub fn read_core_properties(pkg: &OoxmlPackage) -> DocumentCoreProperties {
    let Some((part_id, _)) =
        resolve_root_metadata_part(pkg, REL_TYPE_CORE_PROPERTIES, "docProps/core.xml")
    else {
        return DocumentCoreProperties::default();
    };
    let Some(part) = pkg.part(&part_id) else {
        return DocumentCoreProperties::default();
    };
    let mut out = DocumentCoreProperties::default();
    for child in &part.root.children {
        let Some(elem) = child.as_element() else {
            continue;
        };
        let Some(idx) = core_prop_field_index(elem) else {
            continue;
        };
        let text = collect_elem_text(elem);
        match idx {
            0 => out.title = text,
            1 => out.subject = text,
            2 => out.creator = text,
            3 => out.keywords = text,
            4 => out.description = text,
            5 => out.category = text,
            6 => out.last_modified_by = text,
            7 => out.created = text,
            8 => out.modified = text,
            _ => {}
        }
    }
    out
}

/// Reads Dublin Core `dc:language` from `docProps/core.xml` if present and non-empty.
#[must_use]
pub fn read_core_language(pkg: &OoxmlPackage) -> Option<String> {
    let (part_id, _) =
        resolve_root_metadata_part(pkg, REL_TYPE_CORE_PROPERTIES, "docProps/core.xml")?;
    let part = pkg.part(&part_id)?;
    for child in &part.root.children {
        let Some(elem) = child.as_element() else {
            continue;
        };
        if elem.namespace.as_str() == DC_NS && elem.local_name.as_ref() == "language" {
            return collect_elem_text(elem)
                .map(|s| s.trim().to_owned())
                .filter(|s| !s.is_empty());
        }
    }
    None
}

/// Reads read-only extended application properties summary from `docProps/app.xml` if present.
#[must_use]
pub fn read_app_properties_summary(pkg: &OoxmlPackage) -> AppPropertiesSummary {
    let Some((part_id, _)) =
        resolve_root_metadata_part(pkg, REL_TYPE_EXTENDED_PROPERTIES, "docProps/app.xml")
    else {
        return AppPropertiesSummary::default();
    };
    let Some(part) = pkg.part(&part_id) else {
        return AppPropertiesSummary::default();
    };
    let mut out = AppPropertiesSummary::default();
    for child in &part.root.children {
        let Some(elem) = child.as_element() else {
            continue;
        };
        let ns = elem.namespace.as_str();
        if ns != APP_PROPS_NS && elem.namespace != XmlNamespace::None {
            continue;
        }
        let Some(text) = collect_elem_text(elem) else {
            continue;
        };
        match elem.local_name.as_ref() {
            "Application" => out.application = Some(text),
            "AppVersion" => out.app_version = Some(text),
            "Template" => out.template = Some(text),
            "Company" => out.company = Some(text),
            "Pages" => out.pages = text.trim().parse::<u32>().ok(),
            "Words" => out.words = text.trim().parse::<u32>().ok(),
            "Characters" => out.characters = text.trim().parse::<u32>().ok(),
            "CharactersWithSpaces" => out.characters_with_spaces = text.trim().parse::<u32>().ok(),
            "Paragraphs" => out.paragraphs = text.trim().parse::<u32>().ok(),
            "Lines" => out.lines = text.trim().parse::<u32>().ok(),
            _ => {}
        }
    }
    out
}

fn ensure_core_ns_bindings(existing: &[NamespaceBinding]) -> Vec<NamespaceBinding> {
    let mut bindings = existing.to_vec();
    for (prefix, uri) in [
        ("cp", CP_NS),
        ("dc", DC_NS),
        ("dcterms", DCTERMS_NS),
        ("dcmitype", DCMITYPE_NS),
        ("xsi", XSI_NS),
    ] {
        if !bindings.iter().any(|b| b.prefix == prefix) {
            bindings.push(NamespaceBinding {
                prefix: prefix.to_owned(),
                namespace: XmlNamespace::from_uri(uri),
            });
        }
    }
    bindings
}

fn build_core_prop_element(
    alloc: &mut NodeIdAllocator,
    spec_idx: usize,
    value: &str,
) -> Arc<OoxmlElement> {
    let (ns_uri, prefix, local, needs_w3cdtf) = CORE_PROP_SPECS[spec_idx];
    let attributes = if needs_w3cdtf {
        Box::from([OoxmlAttribute::new(
            XmlNamespace::Xsi,
            "type",
            Some(Arc::from("xsi")),
            "dcterms:W3CDTF".to_owned(),
        )])
    } else {
        Box::from([])
    };
    Arc::new(OoxmlElement {
        id: alloc.alloc(),
        kind: NodeKind::Generic,
        prefix_tag: PrefixTag::Custom,
        namespace: XmlNamespace::from_uri(ns_uri),
        local_name: Arc::from(local),
        meta: ElementMeta::from_parts(Some(Arc::from(prefix)), Arc::from([])),
        attributes,
        children: Box::from([OoxmlNode::Text(Arc::new(OoxmlText {
            id: alloc.alloc(),
            value: Box::from(value),
        }))]),
    })
}

fn upsert_core_properties_part(
    existing: Option<&OoxmlPart>,
    part_id: PartId,
    props: &DocumentCoreProperties,
) -> OoxmlPart {
    let values = core_prop_values(props);
    let mut written = [false; 9];
    let mut alloc = existing.map_or_else(NodeIdAllocator::new, NodeIdAllocator::from_part);

    let (root_base, existing_children) = if let Some(part) = existing {
        (Arc::clone(&part.root), part.root.children.to_vec())
    } else {
        let root = Arc::new(OoxmlElement {
            id: alloc.alloc(),
            kind: NodeKind::Generic,
            prefix_tag: PrefixTag::Custom,
            namespace: XmlNamespace::from_uri(CP_NS),
            local_name: Arc::from("coreProperties"),
            meta: ElementMeta::from_parts(
                Some(Arc::from("cp")),
                Arc::from(ensure_core_ns_bindings(&[])),
            ),
            attributes: Box::new([]),
            children: Box::new([]),
        });
        (root, Vec::new())
    };

    let mut next_children = Vec::with_capacity(existing_children.len() + 9);
    for node in existing_children {
        let Some(elem) = node.as_element() else {
            next_children.push(node);
            continue;
        };
        let Some(idx) = core_prop_field_index(elem) else {
            next_children.push(node);
            continue;
        };
        if written[idx] {
            continue;
        }
        written[idx] = true;
        if let Some(val) = values[idx].filter(|v| !v.is_empty()) {
            next_children.push(OoxmlNode::Element(build_core_prop_element(
                &mut alloc, idx, val,
            )));
        }
    }
    for (idx, val_opt) in values.iter().enumerate() {
        if !written[idx]
            && let Some(val) = val_opt.filter(|v| !v.is_empty())
        {
            next_children.push(OoxmlNode::Element(build_core_prop_element(
                &mut alloc, idx, val,
            )));
        }
    }

    let bindings = ensure_core_ns_bindings(root_base.namespace_bindings());
    let custom_prefix = root_base
        .meta
        .as_ref()
        .and_then(|m| m.custom_prefix.clone());
    let next_root = Arc::new(OoxmlElement {
        id: root_base.id,
        kind: root_base.kind,
        prefix_tag: root_base.prefix_tag,
        namespace: root_base.namespace.clone(),
        local_name: Arc::clone(&root_base.local_name),
        meta: ElementMeta::from_parts(custom_prefix, Arc::from(bindings)),
        attributes: root_base.attributes.clone(),
        children: next_children.into_boxed_slice(),
    });
    OoxmlPart {
        part_id,
        content_type: CONTENT_TYPE_CORE_PROPERTIES.to_owned(),
        root: next_root,
    }
}

const CUSTOM_PROP_FMTID: &str = "{D5CDD505-2E9C-101B-9397-08002B2CF9AE}";

fn custom_prop_type_from_vt(local_name: &str) -> CustomPropertyType {
    match local_name {
        "i1" | "i2" | "i4" | "i8" | "ui1" | "ui2" | "ui4" | "ui8" | "r4" | "r8" | "decimal"
        | "int" | "uint" => CustomPropertyType::Number,
        "filetime" | "date" => CustomPropertyType::Date,
        "bool" => CustomPropertyType::Boolean,
        _ => CustomPropertyType::Text,
    }
}

fn custom_prop_vt_elem_name(prop: &DocumentCustomProperty) -> &'static str {
    match prop.prop_type {
        CustomPropertyType::Text => "lpwstr",
        CustomPropertyType::Number => {
            if prop.value.trim().parse::<i32>().is_ok() {
                "i4"
            } else {
                "r8"
            }
        }
        CustomPropertyType::Date => "filetime",
        CustomPropertyType::Boolean => "bool",
    }
}

fn normalize_custom_prop_text(prop: &DocumentCustomProperty) -> String {
    match prop.prop_type {
        CustomPropertyType::Boolean => match prop.value.trim().to_ascii_lowercase().as_str() {
            "true" | "1" => "true".to_owned(),
            _ => "false".to_owned(),
        },
        _ => prop.value.clone(),
    }
}

/// Reads typed custom properties from `docProps/custom.xml` if present.
#[must_use]
pub fn read_custom_properties(pkg: &OoxmlPackage) -> Vec<DocumentCustomProperty> {
    let Some((part_id, _)) =
        resolve_root_metadata_part(pkg, REL_TYPE_CUSTOM_PROPERTIES, "docProps/custom.xml")
    else {
        return Vec::new();
    };
    let Some(part) = pkg.part(&part_id) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for child in &part.root.children {
        let Some(prop_el) = child.as_element() else {
            continue;
        };
        if prop_el.local_name.as_ref() != "property" {
            continue;
        }
        let Some(name) = prop_el
            .attributes
            .iter()
            .find(|a| a.local_name.as_ref() == "name" && a.namespace == XmlNamespace::None)
            .map(|a| a.value.trim().to_owned())
            .filter(|n| !n.is_empty())
        else {
            continue;
        };
        let vt_el = prop_el.children.iter().find_map(OoxmlNode::as_element);
        let prop_type = vt_el.map_or(CustomPropertyType::Text, |e| {
            custom_prop_type_from_vt(&e.local_name)
        });
        let value = vt_el.and_then(|e| collect_elem_text(e)).unwrap_or_default();
        out.push(DocumentCustomProperty {
            name,
            prop_type,
            value,
        });
    }
    out
}

fn ensure_custom_ns_bindings(existing: &[NamespaceBinding]) -> Vec<NamespaceBinding> {
    let mut bindings = existing.to_vec();
    if !bindings.iter().any(|b| b.prefix.is_empty()) {
        bindings.push(NamespaceBinding {
            prefix: String::new(),
            namespace: XmlNamespace::from_uri(CUSTOM_PROPS_NS),
        });
    }
    if !bindings.iter().any(|b| b.prefix == "vt") {
        bindings.push(NamespaceBinding {
            prefix: "vt".to_owned(),
            namespace: XmlNamespace::from_uri(VT_NS),
        });
    }
    bindings
}

fn build_custom_prop_element(
    alloc: &mut NodeIdAllocator,
    pid: usize,
    prop: &DocumentCustomProperty,
) -> Arc<OoxmlElement> {
    let vt_local = custom_prop_vt_elem_name(prop);
    let normalized = normalize_custom_prop_text(prop);
    let vt_elem = Arc::new(OoxmlElement {
        id: alloc.alloc(),
        kind: NodeKind::Generic,
        prefix_tag: PrefixTag::Custom,
        namespace: XmlNamespace::from_uri(VT_NS),
        local_name: Arc::from(vt_local),
        meta: ElementMeta::from_parts(Some(Arc::from("vt")), Arc::from([])),
        attributes: Box::from([]),
        children: Box::from([OoxmlNode::Text(Arc::new(OoxmlText {
            id: alloc.alloc(),
            value: Box::from(normalized),
        }))]),
    });
    Arc::new(OoxmlElement {
        id: alloc.alloc(),
        kind: NodeKind::Generic,
        prefix_tag: PrefixTag::None,
        namespace: XmlNamespace::from_uri(CUSTOM_PROPS_NS),
        local_name: Arc::from("property"),
        meta: None,
        attributes: Box::from([
            OoxmlAttribute::new(
                XmlNamespace::None,
                "fmtid",
                None,
                CUSTOM_PROP_FMTID.to_owned(),
            ),
            OoxmlAttribute::new(XmlNamespace::None, "pid", None, pid.to_string()),
            OoxmlAttribute::new(
                XmlNamespace::None,
                "name",
                None,
                prop.name.trim().to_owned(),
            ),
        ]),
        children: Box::from([OoxmlNode::Element(vt_elem)]),
    })
}

fn upsert_custom_properties_part(
    existing: Option<&OoxmlPart>,
    part_id: PartId,
    props: &[DocumentCustomProperty],
) -> OoxmlPart {
    let mut alloc = existing.map_or_else(NodeIdAllocator::new, NodeIdAllocator::from_part);
    let root_base = if let Some(part) = existing {
        Arc::clone(&part.root)
    } else {
        Arc::new(OoxmlElement {
            id: alloc.alloc(),
            kind: NodeKind::Generic,
            prefix_tag: PrefixTag::None,
            namespace: XmlNamespace::from_uri(CUSTOM_PROPS_NS),
            local_name: Arc::from("Properties"),
            meta: ElementMeta::from_parts(None, Arc::from(ensure_custom_ns_bindings(&[]))),
            attributes: Box::new([]),
            children: Box::new([]),
        })
    };
    let children: Vec<OoxmlNode> = props
        .iter()
        .enumerate()
        .map(|(idx, prop)| OoxmlNode::Element(build_custom_prop_element(&mut alloc, idx + 2, prop)))
        .collect();
    let bindings = ensure_custom_ns_bindings(root_base.namespace_bindings());
    let custom_prefix = root_base
        .meta
        .as_ref()
        .and_then(|m| m.custom_prefix.clone());
    let next_root = Arc::new(OoxmlElement {
        id: root_base.id,
        kind: root_base.kind,
        prefix_tag: root_base.prefix_tag,
        namespace: root_base.namespace.clone(),
        local_name: Arc::clone(&root_base.local_name),
        meta: ElementMeta::from_parts(custom_prefix, Arc::from(bindings)),
        attributes: root_base.attributes.clone(),
        children: children.into_boxed_slice(),
    });
    OoxmlPart {
        part_id,
        content_type: CONTENT_TYPE_CUSTOM_PROPERTIES.to_owned(),
        root: next_root,
    }
}

fn apply_set_custom_properties(
    pkg: &mut OoxmlPackage,
    props: &[DocumentCustomProperty],
) -> Result<LifecycleSummary, StoreRejection> {
    validate_custom_properties_list(props)
        .map_err(|err| StoreRejection::InvalidArgs(err.to_string()))?;

    let (custom_part_id, has_rel) =
        resolve_root_metadata_part(pkg, REL_TYPE_CUSTOM_PROPERTIES, "docProps/custom.xml")
            .ok_or_else(|| {
                StoreRejection::InvalidArgs("invalid custom properties part path".to_owned())
            })?;
    let existing = pkg.part(&custom_part_id).cloned();
    let updated = upsert_custom_properties_part(existing.as_ref(), custom_part_id.clone(), props);
    ensure_part(pkg, updated).map_err(map_store_err)?;

    let mut touched = vec![custom_part_id.clone()];
    if !has_rel {
        add_relationship(
            pkg,
            None,
            REL_TYPE_CUSTOM_PROPERTIES,
            custom_part_id.as_str(),
            TargetMode::Internal,
        )
        .map_err(map_store_err)?;
        if let Ok(root_rels) = rels_part_for(None) {
            push_unique_part(&mut touched, root_rels);
        }
    }

    Ok(LifecycleSummary {
        story: StoryScope::Body,
        dirty_nodes: Vec::new(),
        created_nodes: Vec::new(),
        deleted_nodes: Vec::new(),
        touched_parts: touched,
    })
}

fn apply_set_core_properties(
    pkg: &mut OoxmlPackage,
    props: &DocumentCoreProperties,
) -> Result<LifecycleSummary, StoreRejection> {
    props
        .validate()
        .map_err(|err| StoreRejection::InvalidArgs(err.to_string()))?;

    let (core_part_id, has_rel) =
        resolve_root_metadata_part(pkg, REL_TYPE_CORE_PROPERTIES, "docProps/core.xml").ok_or_else(
            || StoreRejection::InvalidArgs("invalid core properties part path".to_owned()),
        )?;
    let existing = pkg.part(&core_part_id).cloned();
    let updated = upsert_core_properties_part(existing.as_ref(), core_part_id.clone(), props);
    ensure_part(pkg, updated).map_err(map_store_err)?;

    let mut touched = vec![core_part_id.clone()];
    if !has_rel {
        add_relationship(
            pkg,
            None,
            REL_TYPE_CORE_PROPERTIES,
            core_part_id.as_str(),
            TargetMode::Internal,
        )
        .map_err(map_store_err)?;
        if let Ok(root_rels) = rels_part_for(None) {
            push_unique_part(&mut touched, root_rels);
        }
    }

    Ok(LifecycleSummary {
        story: StoryScope::Body,
        dirty_nodes: Vec::new(),
        created_nodes: Vec::new(),
        deleted_nodes: Vec::new(),
        touched_parts: touched,
    })
}

const ROCX_PARAGRAPH_COMPOSER_NAME: &str = "rocxParagraphComposer";

const fn paragraph_composer_wml_val(mode: ParagraphComposerMode) -> &'static str {
    match mode {
        ParagraphComposerMode::Greedy => "greedy",
        ParagraphComposerMode::MultiLine => "multiLine",
    }
}

fn is_rocx_composer_setting(node: &OoxmlNode) -> bool {
    node.as_element().is_some_and(|e| {
        e.is_wml("compatSetting")
            && e.wml_attr("name") == Some(ROCX_PARAGRAPH_COMPOSER_NAME)
            && e.wml_attr("uri") == Some(ROCX_EXT_NS)
    })
}

fn collect_composer_vals_from_part(part: &OoxmlPart) -> Vec<Option<&str>> {
    part.root
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .filter(|e| e.is_wml("compat"))
        .flat_map(|compat| compat.children.iter())
        .filter(|node| is_rocx_composer_setting(node))
        .map(|node| node.as_element().and_then(|e| e.wml_attr("val")))
        .collect()
}

/// Reads the `rocxParagraphComposer` setting from `word/settings.xml` (`Greedy` default).
#[must_use]
pub fn read_paragraph_composer(pkg: &OoxmlPackage) -> ParagraphComposerMode {
    let Some(settings_id) = crate::package_edit::settings_part_id(pkg) else {
        return ParagraphComposerMode::Greedy;
    };
    let Some(part) = pkg.part(&settings_id) else {
        return ParagraphComposerMode::Greedy;
    };
    let mut mode = ParagraphComposerMode::Greedy;
    for val in collect_composer_vals_from_part(part) {
        mode = match val {
            Some("multiLine") => ParagraphComposerMode::MultiLine,
            _ => ParagraphComposerMode::Greedy,
        };
    }
    mode
}

/// Reads `<w:defaultTabStop w:val="..."/>` from `word/settings.xml`, if present and valid.
#[must_use]
pub fn read_default_tab_stop_twips(pkg: &OoxmlPackage) -> Option<i32> {
    let settings_id = crate::package_edit::settings_part_id(pkg)?;
    let part = pkg.part(&settings_id)?;
    part.root
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .rfind(|e| e.is_wml("defaultTabStop"))
        .and_then(|e| e.wml_attr("val"))
        .and_then(|v| v.trim().parse::<i32>().ok())
        .filter(|&twips| (1..=MAX_TWIPS_SIGNED).contains(&twips))
}

fn apply_set_default_tab_stop(
    pkg: &mut OoxmlPackage,
    twips: i32,
) -> Result<LifecycleSummary, StoreRejection> {
    if !(1..=MAX_TWIPS_SIGNED).contains(&twips) {
        return Err(StoreRejection::InvalidArgs(format!(
            "defaultTabStop twips `{twips}` out of bounds (expected 1..={MAX_TWIPS_SIGNED})"
        )));
    }
    let elem = wml_val_element("defaultTabStop", twips.to_string());
    let outcome =
        upsert_settings_element(pkg, "defaultTabStop", Some(elem)).map_err(map_store_err)?;
    let mut touched = Vec::new();
    push_settings_outcome_parts(&mut touched, outcome);
    Ok(LifecycleSummary {
        story: StoryScope::Body,
        dirty_nodes: Vec::new(),
        created_nodes: Vec::new(),
        deleted_nodes: Vec::new(),
        touched_parts: touched,
    })
}

fn apply_set_paragraph_composer(
    pkg: &mut OoxmlPackage,
    mode: ParagraphComposerMode,
) -> Result<LifecycleSummary, StoreRejection> {
    let target_val = paragraph_composer_wml_val(mode);
    if let Some(settings_id) = crate::package_edit::settings_part_id(pkg)
        && let Some(part) = pkg.part(&settings_id)
    {
        let vals = collect_composer_vals_from_part(part);
        if vals.len() == 1 && vals[0] == Some(target_val) {
            return Ok(LifecycleSummary {
                story: StoryScope::Body,
                dirty_nodes: Vec::new(),
                created_nodes: Vec::new(),
                deleted_nodes: Vec::new(),
                touched_parts: Vec::new(),
            });
        }
    }

    let outcome = update_settings_element_with(pkg, "compat", |builder, alloc, existing| {
        let mut children: Vec<OoxmlNode> = existing
            .map(|e| {
                e.children
                    .iter()
                    .filter(|n| !is_rocx_composer_setting(n))
                    .cloned()
                    .collect()
            })
            .unwrap_or_default();
        let setting = builder.generic_wml(
            alloc.alloc(),
            "compatSetting",
            vec![
                builder.attr("name", ROCX_PARAGRAPH_COMPOSER_NAME),
                builder.attr("uri", ROCX_EXT_NS),
                builder.attr("val", target_val),
            ],
            Vec::new(),
        );
        children.push(OoxmlNode::Element(setting));
        let id = existing.map_or_else(|| alloc.alloc(), |e| e.id);
        Some(builder.generic_wml(id, "compat", Vec::new(), children))
    })
    .map_err(map_store_err)?;

    let mut touched = Vec::new();
    push_settings_outcome_parts(&mut touched, outcome);
    Ok(LifecycleSummary {
        story: StoryScope::Body,
        dirty_nodes: Vec::new(),
        created_nodes: Vec::new(),
        deleted_nodes: Vec::new(),
        touched_parts: touched,
    })
}

const ROCX_HYPH_COMPAT_LEGACY_URI: &str = "https://rocx.dev/ooxml/compat";
const ROCX_HYPH_MIN_WORD_LEN: &str = "rocxHyphenationMinWordLength";
const ROCX_HYPH_MIN_LEADING: &str = "rocxHyphenationMinLeadingChars";
const ROCX_HYPH_MIN_TRAILING: &str = "rocxHyphenationMinTrailingChars";
const ROCX_HYPH_ACROSS_PAGE: &str = "rocxHyphenationAcrossPageRule";
const ROCX_WS_ENABLED: &str = "rocxWordSpacingEnabled";
const ROCX_WS_MIN_PCT: &str = "rocxWordSpacingMinPct";
const ROCX_WS_DESIRED_PCT: &str = "rocxWordSpacingDesiredPct";
const ROCX_WS_MAX_PCT: &str = "rocxWordSpacingMaxPct";

fn wml_val_element(local_name: &str, val: impl Into<Box<str>>) -> OoxmlElement {
    OoxmlElement {
        id: NodeId(1),
        kind: NodeKind::Generic,
        prefix_tag: PrefixTag::W,
        namespace: XmlNamespace::Wml,
        local_name: Arc::from(local_name),
        meta: None,
        attributes: Box::new([OoxmlAttribute::new(
            XmlNamespace::Wml,
            "val",
            Some(Arc::from("w")),
            val,
        )]),
        children: Box::new([]),
    }
}

fn is_rocx_hyphenation_compat_setting(node: &OoxmlNode) -> bool {
    node.as_element().is_some_and(|e| {
        e.is_wml("compatSetting")
            && matches!(
                e.wml_attr("uri"),
                Some(ROCX_EXT_NS) | Some(ROCX_HYPH_COMPAT_LEGACY_URI)
            )
            && e.wml_attr("name").is_some_and(|n| {
                matches!(
                    n,
                    ROCX_HYPH_MIN_WORD_LEN
                        | ROCX_HYPH_MIN_LEADING
                        | ROCX_HYPH_MIN_TRAILING
                        | ROCX_HYPH_ACROSS_PAGE
                        | ROCX_WS_ENABLED
                        | ROCX_WS_MIN_PCT
                        | ROCX_WS_DESIRED_PCT
                        | ROCX_WS_MAX_PCT
                )
            })
    })
}

fn apply_compat_hyphenation_setting(settings: &mut HyphenationSettings, name: &str, val: &str) {
    let trimmed = val.trim();
    match name {
        ROCX_HYPH_MIN_WORD_LEN => {
            if let Ok(v) = trimmed.parse::<u8>() {
                settings.min_word_length = v.clamp(
                    HyphenationSettings::MIN_WORD_LENGTH,
                    HyphenationSettings::MAX_WORD_LENGTH,
                );
            }
        }
        ROCX_HYPH_MIN_LEADING => {
            if let Ok(v) = trimmed.parse::<u8>() {
                settings.min_leading_chars = v.clamp(
                    HyphenationSettings::MIN_EDGE_CHARS,
                    HyphenationSettings::MAX_EDGE_CHARS,
                );
            }
        }
        ROCX_HYPH_MIN_TRAILING => {
            if let Ok(v) = trimmed.parse::<u8>() {
                settings.min_trailing_chars = v.clamp(
                    HyphenationSettings::MIN_EDGE_CHARS,
                    HyphenationSettings::MAX_EDGE_CHARS,
                );
            }
        }
        ROCX_HYPH_ACROSS_PAGE => {
            if let Some(rule) = HyphenationAcrossPageRule::from_id_str(trimmed) {
                settings.across_page_rule = rule;
            }
        }
        ROCX_WS_ENABLED => {
            settings.word_spacing.enabled =
                crate::styles::model::wml_on_off_attr(Some(trimmed), true);
        }
        ROCX_WS_MIN_PCT => {
            if let Ok(v) = trimmed.parse::<u16>() {
                settings.word_spacing.min_pct = v.clamp(
                    WordSpacingControl::MIN_PCT_LOWER,
                    WordSpacingControl::MIN_PCT_UPPER,
                );
            }
        }
        ROCX_WS_DESIRED_PCT => {
            if let Ok(v) = trimmed.parse::<u16>() {
                settings.word_spacing.desired_pct = v.clamp(
                    WordSpacingControl::MIN_PCT_LOWER,
                    WordSpacingControl::DESIRED_PCT_UPPER,
                );
            }
        }
        ROCX_WS_MAX_PCT => {
            if let Ok(v) = trimmed.parse::<u16>() {
                settings.word_spacing.max_pct = v.clamp(
                    WordSpacingControl::MAX_PCT_LOWER,
                    WordSpacingControl::MAX_PCT_UPPER,
                );
            }
        }
        _ => {}
    }
}

fn sanitize_read_hyphenation_settings(settings: &mut HyphenationSettings) {
    let min_combined =
        u16::from(settings.min_leading_chars) + u16::from(settings.min_trailing_chars);
    if min_combined > u16::from(settings.min_word_length) {
        if min_combined <= u16::from(HyphenationSettings::MAX_WORD_LENGTH) {
            settings.min_word_length = min_combined as u8;
        } else {
            settings.min_word_length = HyphenationSettings::DEFAULT_MIN_WORD_LENGTH;
            settings.min_leading_chars = HyphenationSettings::DEFAULT_EDGE_CHARS;
            settings.min_trailing_chars = HyphenationSettings::DEFAULT_EDGE_CHARS;
        }
    }
    if settings.word_spacing.desired_pct < settings.word_spacing.min_pct {
        settings.word_spacing.desired_pct = settings.word_spacing.min_pct;
    }
    if settings.word_spacing.max_pct < settings.word_spacing.desired_pct {
        settings.word_spacing.max_pct = settings
            .word_spacing
            .desired_pct
            .max(WordSpacingControl::MAX_PCT_LOWER);
    }
}

fn apply_settings_child_hyphenation(settings: &mut HyphenationSettings, elem: &OoxmlElement) {
    if elem.namespace != XmlNamespace::Wml {
        return;
    }
    match elem.local_name.as_ref() {
        "autoHyphenation" => {
            settings.auto_hyphenation =
                crate::styles::model::wml_on_off_attr(elem.wml_attr("val"), true);
        }
        "doNotHyphenateCaps" => {
            settings.hyphenate_caps =
                !crate::styles::model::wml_on_off_attr(elem.wml_attr("val"), true);
        }
        "hyphenationZone" => {
            if let Some(tw) = elem
                .wml_attr("val")
                .and_then(|v| v.trim().parse::<u32>().ok())
            {
                settings.hyphenation_zone_twips = tw.min(HyphenationSettings::MAX_ZONE_TWIPS);
            }
        }
        "consecutiveHyphenLimit" => {
            if let Some(n) = elem
                .wml_attr("val")
                .and_then(|v| v.trim().parse::<u16>().ok())
            {
                settings.consecutive_hyphen_limit =
                    n.min(HyphenationSettings::MAX_CONSECUTIVE_LIMIT);
            }
        }
        "compat" => {
            for child in &elem.children {
                if is_rocx_hyphenation_compat_setting(child)
                    && let Some(ce) = child.as_element()
                    && let (Some(name), Some(val)) = (ce.wml_attr("name"), ce.wml_attr("val"))
                {
                    apply_compat_hyphenation_setting(settings, name, val);
                }
            }
        }
        _ => {}
    }
}

/// Reads document-level automatic hyphenation and word-spacing settings from `word/settings.xml`.
#[must_use]
pub fn read_hyphenation_settings(pkg: &OoxmlPackage) -> HyphenationSettings {
    let mut settings = HyphenationSettings::default();
    let Some(settings_id) = crate::package_edit::settings_part_id(pkg) else {
        return settings;
    };
    let Some(part) = pkg.part(&settings_id) else {
        return settings;
    };
    for node in &part.root.children {
        if let Some(elem) = node.as_element() {
            apply_settings_child_hyphenation(&mut settings, elem);
        }
    }
    sanitize_read_hyphenation_settings(&mut settings);
    settings
}

fn collect_non_default_hyphenation_compat(
    settings: HyphenationSettings,
) -> Vec<(&'static str, String)> {
    let defaults = HyphenationSettings::default();
    let mut entries = Vec::new();
    if settings.min_word_length != defaults.min_word_length {
        entries.push((ROCX_HYPH_MIN_WORD_LEN, settings.min_word_length.to_string()));
    }
    if settings.min_leading_chars != defaults.min_leading_chars {
        entries.push((
            ROCX_HYPH_MIN_LEADING,
            settings.min_leading_chars.to_string(),
        ));
    }
    if settings.min_trailing_chars != defaults.min_trailing_chars {
        entries.push((
            ROCX_HYPH_MIN_TRAILING,
            settings.min_trailing_chars.to_string(),
        ));
    }
    if settings.across_page_rule != defaults.across_page_rule {
        entries.push((
            ROCX_HYPH_ACROSS_PAGE,
            settings.across_page_rule.as_id_str().to_owned(),
        ));
    }
    if settings.word_spacing.enabled {
        entries.push((ROCX_WS_ENABLED, "1".to_owned()));
    }
    if settings.word_spacing.min_pct != defaults.word_spacing.min_pct {
        entries.push((ROCX_WS_MIN_PCT, settings.word_spacing.min_pct.to_string()));
    }
    if settings.word_spacing.desired_pct != defaults.word_spacing.desired_pct {
        entries.push((
            ROCX_WS_DESIRED_PCT,
            settings.word_spacing.desired_pct.to_string(),
        ));
    }
    if settings.word_spacing.max_pct != defaults.word_spacing.max_pct {
        entries.push((ROCX_WS_MAX_PCT, settings.word_spacing.max_pct.to_string()));
    }
    entries
}

fn apply_set_hyphenation_settings(
    pkg: &mut OoxmlPackage,
    settings: HyphenationSettings,
) -> Result<LifecycleSummary, StoreRejection> {
    settings
        .validate()
        .map_err(|err| StoreRejection::InvalidArgs(err.to_string()))?;

    let mut touched = Vec::new();
    let auto_elem = settings
        .auto_hyphenation
        .then(|| wml_flag_element("autoHyphenation"));
    push_settings_outcome_parts(
        &mut touched,
        upsert_settings_element(pkg, "autoHyphenation", auto_elem).map_err(map_store_err)?,
    );

    let limit_elem = (settings.consecutive_hyphen_limit > 0).then(|| {
        wml_val_element(
            "consecutiveHyphenLimit",
            settings.consecutive_hyphen_limit.to_string(),
        )
    });
    push_settings_outcome_parts(
        &mut touched,
        upsert_settings_element(pkg, "consecutiveHyphenLimit", limit_elem)
            .map_err(map_store_err)?,
    );

    let zone_elem = (settings.auto_hyphenation
        || settings.hyphenation_zone_twips != HyphenationSettings::DEFAULT_ZONE_TWIPS)
        .then(|| {
            wml_val_element(
                "hyphenationZone",
                settings.hyphenation_zone_twips.to_string(),
            )
        });
    push_settings_outcome_parts(
        &mut touched,
        upsert_settings_element(pkg, "hyphenationZone", zone_elem).map_err(map_store_err)?,
    );

    let caps_elem = (!settings.hyphenate_caps).then(|| wml_flag_element("doNotHyphenateCaps"));
    push_settings_outcome_parts(
        &mut touched,
        upsert_settings_element(pkg, "doNotHyphenateCaps", caps_elem).map_err(map_store_err)?,
    );

    let compat_entries = collect_non_default_hyphenation_compat(settings);
    let has_existing_hyph_compat = crate::package_edit::settings_part_id(pkg)
        .and_then(|id| pkg.part(&id))
        .is_some_and(|part| {
            part.root
                .children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .filter(|e| e.is_wml("compat"))
                .flat_map(|c| c.children.iter())
                .any(is_rocx_hyphenation_compat_setting)
        });
    if has_existing_hyph_compat || !compat_entries.is_empty() {
        let outcome = update_settings_element_with(pkg, "compat", |builder, alloc, existing| {
            let mut children: Vec<OoxmlNode> = existing
                .map(|e| {
                    e.children
                        .iter()
                        .filter(|n| !is_rocx_hyphenation_compat_setting(n))
                        .cloned()
                        .collect()
                })
                .unwrap_or_default();
            for (name, val) in &compat_entries {
                let setting = builder.generic_wml(
                    alloc.alloc(),
                    "compatSetting",
                    vec![
                        builder.attr("name", *name),
                        builder.attr("uri", ROCX_EXT_NS),
                        builder.attr("val", val.as_str()),
                    ],
                    Vec::new(),
                );
                children.push(OoxmlNode::Element(setting));
            }
            if children.is_empty() {
                return None;
            }
            let id = existing.map_or_else(|| alloc.alloc(), |e| e.id);
            Some(builder.generic_wml(id, "compat", Vec::new(), children))
        })
        .map_err(map_store_err)?;
        push_settings_outcome_parts(&mut touched, outcome);
    }

    Ok(LifecycleSummary {
        story: StoryScope::Body,
        dirty_nodes: Vec::new(),
        created_nodes: Vec::new(),
        deleted_nodes: Vec::new(),
        touched_parts: touched,
    })
}

fn apply_set_mail_merge_settings(
    pkg: &mut OoxmlPackage,
    settings: Option<&MailMergeSettings>,
) -> Result<LifecycleSummary, StoreRejection> {
    if let Some(s) = settings {
        validate_mail_merge_settings(s).map_err(|err| StoreRejection::InvalidArgs(err.to_string()))?;
    }
    let outcome = write_mail_merge_settings(pkg, settings).map_err(map_store_err)?;
    let mut touched = Vec::new();
    push_settings_outcome_parts(&mut touched, outcome);
    Ok(LifecycleSummary {
        story: StoryScope::Body,
        dirty_nodes: Vec::new(),
        created_nodes: Vec::new(),
        deleted_nodes: Vec::new(),
        touched_parts: touched,
    })
}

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

fn validate_level_spec(
    lvl: &MultilevelListLevelSpec,
    seen_ilvls: &mut BTreeSet<u8>,
    seen_styles: &mut BTreeSet<String>,
) -> Result<(), StoreRejection> {
    if lvl.ilvl > 8 {
        return Err(StoreRejection::InvalidArgs(format!(
            "multilevel list level {} must be 0..=8",
            lvl.ilvl
        )));
    }
    if !seen_ilvls.insert(lvl.ilvl) {
        return Err(StoreRejection::InvalidArgs(format!(
            "duplicate ilvl {} in multilevel list",
            lvl.ilvl
        )));
    }
    if lvl.start > MAX_LIST_ORDINAL {
        return Err(StoreRejection::InvalidArgs(format!(
            "list start {} exceeds maximum {MAX_LIST_ORDINAL}",
            lvl.start
        )));
    }
    if !ALLOWED_NUM_FORMATS.contains(&lvl.num_fmt.as_str()) {
        return Err(StoreRejection::InvalidArgs(format!(
            "unsupported numFmt `{}`",
            lvl.num_fmt
        )));
    }
    if let Some(ref custom_fmt) = lvl.custom_format {
        if lvl.num_fmt != "custom" {
            return Err(StoreRejection::InvalidArgs(
                "custom_format is only valid when numFmt is `custom`".to_owned(),
            ));
        }
        validate_non_empty_xml("custom_format", custom_fmt)?;
        if custom_fmt.chars().count() > MAX_LVL_TEXT_CHARS {
            return Err(StoreRejection::InvalidArgs(format!(
                "custom_format exceeds {MAX_LVL_TEXT_CHARS} characters"
            )));
        }
    }
    if !is_valid_xml_text(&lvl.lvl_text) || lvl.lvl_text.chars().count() > MAX_LVL_TEXT_CHARS {
        return Err(StoreRejection::InvalidArgs(format!(
            "lvlText must be valid XML text with at most {MAX_LVL_TEXT_CHARS} characters"
        )));
    }
    if !matches!(lvl.lvl_jc.as_str(), "left" | "center" | "right") {
        return Err(StoreRejection::InvalidArgs(format!(
            "unsupported lvlJc `{}`",
            lvl.lvl_jc
        )));
    }
    if !matches!(lvl.suff.as_str(), "tab" | "space" | "nothing") {
        return Err(StoreRejection::InvalidArgs(format!(
            "unsupported suff `{}`",
            lvl.suff
        )));
    }
    if lvl.lvl_restart.is_some_and(|r| r > 9) {
        return Err(StoreRejection::InvalidArgs(
            "lvlRestart must be 0..=9".to_owned(),
        ));
    }
    if let Some(ref sid) = lvl.linked_style_id {
        validate_non_empty_xml("linked_style_id", sid)?;
        if sid.chars().count() > 128 {
            return Err(StoreRejection::InvalidArgs(
                "linked_style_id exceeds 128 characters".to_owned(),
            ));
        }
        if !seen_styles.insert(sid.clone()) {
            return Err(StoreRejection::InvalidArgs(format!(
                "duplicate linked_style_id `{sid}` in multilevel list"
            )));
        }
    }
    if lvl.indent_left_twips < 0
        || lvl.indent_left_twips > MAX_TWIPS_SIGNED
        || lvl.hanging_twips < 0
        || lvl.hanging_twips > MAX_TWIPS_SIGNED
    {
        return Err(StoreRejection::InvalidArgs(
            "level indents must be non-negative and within valid twips bounds".to_owned(),
        ));
    }
    Ok(())
}

fn validate_multilevel_list_spec(
    spec: &MultilevelListSpec,
    initial_level: u8,
) -> Result<(), StoreRejection> {
    if initial_level > 8 {
        return Err(StoreRejection::InvalidArgs(format!(
            "initial_level {initial_level} must be 0..=8"
        )));
    }
    if spec.levels.is_empty() || spec.levels.len() > 9 {
        return Err(StoreRejection::InvalidArgs(
            "multilevel list must specify 1..=9 levels".to_owned(),
        ));
    }
    if let Some(ref name) = spec.name {
        validate_non_empty_xml("name", name)?;
        if name.chars().count() > 128 {
            return Err(StoreRejection::InvalidArgs(
                "list name exceeds 128 characters".to_owned(),
            ));
        }
    }
    if let Some(ref sid) = spec.style_id {
        validate_ncname("style_id", sid)?;
        if sid.chars().count() > 128 {
            return Err(StoreRejection::InvalidArgs(
                "style_id exceeds 128 characters".to_owned(),
            ));
        }
    }
    let mut seen_ilvls = BTreeSet::new();
    let mut seen_styles = BTreeSet::new();
    for lvl in &spec.levels {
        validate_level_spec(lvl, &mut seen_ilvls, &mut seen_styles)?;
    }
    Ok(())
}

fn find_numbering_part_ref(pkg: &OoxmlPackage) -> Option<&OoxmlPart> {
    let main_id = pkg.main_part_id();
    for rel in pkg.relationships().for_owner(Some(main_id)) {
        if rel.rel_type == REL_TYPE_NUMBERING
            && rel.target_mode == TargetMode::Internal
            && let Some(target) = &rel.resolved_target
            && let Some(part) = pkg.part(target)
        {
            return Some(part);
        }
    }
    let fallback = PartId::new("word/numbering.xml").ok()?;
    pkg.part(&fallback)
}

pub(crate) fn next_unused_wml_id(
    part: &OoxmlPart,
    elem_local: &str,
    attr_local: &str,
    min_id: u32,
) -> u32 {
    let used: BTreeSet<u32> = part
        .root
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .filter(|e| e.is_wml(elem_local))
        .filter_map(|e| e.wml_attr(attr_local))
        .filter_map(|v| v.parse::<u32>().ok())
        .collect();
    (min_id..).find(|id| !used.contains(id)).unwrap_or(min_id)
}

fn build_multilevel_lvl_element(
    spec: &MultilevelListLevelSpec,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    let mut children = Vec::with_capacity(10);
    children.push(OoxmlNode::Element(builder.generic_wml(
        alloc.alloc(),
        "start",
        vec![builder.attr("val", spec.start.to_string())],
        Vec::new(),
    )));
    let mut num_fmt_attrs = vec![builder.attr("val", spec.num_fmt.as_str())];
    if spec.num_fmt == "custom"
        && let Some(ref custom_fmt) = spec.custom_format
    {
        num_fmt_attrs.push(builder.attr("format", custom_fmt.as_str()));
    }
    children.push(OoxmlNode::Element(builder.generic_wml(
        alloc.alloc(),
        "numFmt",
        num_fmt_attrs,
        Vec::new(),
    )));
    if let Some(restart) = spec.lvl_restart {
        children.push(OoxmlNode::Element(builder.generic_wml(
            alloc.alloc(),
            "lvlRestart",
            vec![builder.attr("val", restart.to_string())],
            Vec::new(),
        )));
    }
    if let Some(ref style_id) = spec.linked_style_id {
        children.push(OoxmlNode::Element(builder.generic_wml(
            alloc.alloc(),
            "pStyle",
            vec![builder.attr("val", style_id.as_str())],
            Vec::new(),
        )));
    }
    if spec.is_lgl {
        children.push(OoxmlNode::Element(builder.generic_wml(
            alloc.alloc(),
            "isLgl",
            Vec::new(),
            Vec::new(),
        )));
    }
    children.push(OoxmlNode::Element(builder.generic_wml(
        alloc.alloc(),
        "suff",
        vec![builder.attr("val", spec.suff.as_str())],
        Vec::new(),
    )));
    children.push(OoxmlNode::Element(builder.generic_wml(
        alloc.alloc(),
        "lvlText",
        vec![builder.attr("val", spec.lvl_text.as_str())],
        Vec::new(),
    )));
    children.push(OoxmlNode::Element(builder.generic_wml(
        alloc.alloc(),
        "lvlJc",
        vec![builder.attr("val", spec.lvl_jc.as_str())],
        Vec::new(),
    )));
    let ind = builder.generic_wml(
        alloc.alloc(),
        "ind",
        vec![
            builder.attr("left", spec.indent_left_twips.to_string()),
            builder.attr("hanging", spec.hanging_twips.to_string()),
        ],
        Vec::new(),
    );
    children.push(OoxmlNode::Element(builder.elem(
        alloc.alloc(),
        NodeKind::ParagraphProperties,
        "pPr",
        Vec::new(),
        vec![OoxmlNode::Element(ind)],
    )));
    if spec.num_fmt == "bullet" {
        let rfonts = builder.generic_wml(
            alloc.alloc(),
            "rFonts",
            vec![
                builder.attr("ascii", "Symbol"),
                builder.attr("hAnsi", "Symbol"),
                builder.attr("hint", "default"),
            ],
            Vec::new(),
        );
        children.push(OoxmlNode::Element(builder.elem(
            alloc.alloc(),
            NodeKind::RunProperties,
            "rPr",
            Vec::new(),
            vec![OoxmlNode::Element(rfonts)],
        )));
    }
    builder.generic_wml(
        alloc.alloc(),
        "lvl",
        vec![builder.attr("ilvl", spec.ilvl.to_string())],
        children,
    )
}

fn strip_stale_abstract_style_link(root: &Arc<OoxmlElement>, style_id: &str) -> Arc<OoxmlElement> {
    let mut root_changed = false;
    let mut next_root_children = Vec::with_capacity(root.children.len());
    for node in &root.children {
        if let Some(elem) = node.as_element()
            && elem.is_wml("abstractNum")
        {
            let has_stale = elem
                .children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .any(|c| c.is_wml("styleLink") && c.wml_attr("val") == Some(style_id));
            if has_stale {
                let filtered: Vec<OoxmlNode> = elem
                    .children
                    .iter()
                    .filter(|n| {
                        n.as_element().is_none_or(|c| {
                            !(c.is_wml("styleLink") && c.wml_attr("val") == Some(style_id))
                        })
                    })
                    .cloned()
                    .collect();
                next_root_children.push(OoxmlNode::Element(elem.with_children(filtered)));
                root_changed = true;
                continue;
            }
        }
        next_root_children.push(node.clone());
    }
    if root_changed {
        root.with_children(next_root_children)
    } else {
        Arc::clone(root)
    }
}

pub(crate) fn insert_abstract_and_num_in_order(
    root: &Arc<OoxmlElement>,
    abstract_num: Option<Arc<OoxmlElement>>,
    num_elem: Arc<OoxmlElement>,
) -> Arc<OoxmlElement> {
    let mut next_children = Vec::with_capacity(root.children.len() + 2);
    let mut inserted_abs = abstract_num.is_none();
    let mut inserted_num = false;
    for child in &root.children {
        let is_num = child.as_element().is_some_and(|e| e.is_wml("num"));
        let is_cleanup = child
            .as_element()
            .is_some_and(|e| e.is_wml("numIdMacAtCleanup"));
        if (is_num || is_cleanup) && !inserted_abs {
            if let Some(ref abs) = abstract_num {
                next_children.push(OoxmlNode::Element(Arc::clone(abs)));
            }
            inserted_abs = true;
        }
        if is_cleanup && !inserted_num {
            next_children.push(OoxmlNode::Element(Arc::clone(&num_elem)));
            inserted_num = true;
        }
        next_children.push(child.clone());
    }
    if !inserted_abs && let Some(abs) = abstract_num {
        next_children.push(OoxmlNode::Element(abs));
    }
    if !inserted_num {
        next_children.push(OoxmlNode::Element(num_elem));
    }
    root.with_children(next_children)
}

fn rewrite_paragraphs_num_pr(
    elem: &Arc<OoxmlElement>,
    updates: &BTreeMap<NodeId, (String, u8)>,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    if elem.is_wml("p")
        && let Some((num_id, ilvl)) = updates.get(&elem.id)
    {
        let ppr_children = find_ppr(elem).map_or(&[][..], |(_, p)| &p.children);
        let mut next_ppr: Vec<OoxmlNode> = ppr_children
            .iter()
            .filter(|n| n.as_element().is_none_or(|e| !e.is_wml("numPr")))
            .cloned()
            .collect();
        next_ppr.push(OoxmlNode::Element(build_num_pr(
            *ilvl, num_id, builder, alloc,
        )));
        return update_paragraph_with_ppr_children(elem, next_ppr, builder, alloc);
    }
    let mut changed = false;
    let mut next_children = Vec::with_capacity(elem.children.len());
    for child in &elem.children {
        if let Some(ce) = child.as_element() {
            let rewritten = rewrite_paragraphs_num_pr(ce, updates, builder, alloc);
            if !Arc::ptr_eq(&rewritten, ce) {
                changed = true;
            }
            next_children.push(OoxmlNode::Element(rewritten));
        } else {
            next_children.push(child.clone());
        }
    }
    if changed {
        elem.with_children(next_children)
    } else {
        Arc::clone(elem)
    }
}

fn apply_num_pr_updates_to_main(
    pkg: &mut OoxmlPackage,
    updates: &BTreeMap<NodeId, (String, u8)>,
    dirty_nodes: &mut Vec<NodeId>,
    touched: &mut Vec<PartId>,
) -> Result<(), StoreRejection> {
    if updates.is_empty() {
        return Ok(());
    }
    let main_id = pkg.main_part_id().clone();
    let main_part = pkg.main_part().clone();
    let main_index = PartIndex::build(&main_part);
    for &pid in updates.keys() {
        let para = find_element_indexed(&main_part, &main_index, pid)
            .filter(|e| e.is_wml("p"))
            .ok_or(StoreRejection::NodeNotFound)?;
        if subtree_has_revision_markup(para) {
            return Err(StoreRejection::TrackedChangesUnsupported);
        }
        if ancestor_sdt_lock(&main_part, &main_index, pid).content_locked {
            return Err(StoreRejection::ContentControlLocked);
        }
    }
    let mut alloc = NodeIdAllocator::from_part(&main_part);
    let builder = WmlBuilder::for_part(&main_part);
    let next_root = rewrite_paragraphs_num_pr(&main_part.root, updates, &builder, &mut alloc);
    let next_part = OoxmlPart {
        part_id: main_part.part_id.clone(),
        content_type: main_part.content_type.clone(),
        root: next_root,
    };
    ensure_part(pkg, next_part).map_err(map_store_err)?;
    push_unique_part(touched, main_id);
    dirty_nodes.extend(updates.keys().copied());
    Ok(())
}

fn apply_define_multilevel_list(
    pkg: &mut OoxmlPackage,
    spec: &MultilevelListSpec,
    apply_to_paragraphs: &[NodeId],
    initial_level: u8,
) -> Result<LifecycleSummary, StoreRejection> {
    validate_multilevel_list_spec(spec, initial_level)?;

    let main_id = pkg.main_part_id().clone();
    let rels_id = rels_part_for(Some(&main_id)).map_err(map_store_err)?;
    let prev_rels_root = pkg.part(&rels_id).map(|p| Arc::clone(&p.root));
    let num_part_id = ensure_numbering_part(pkg).map_err(map_store_err)?;
    let num_part = pkg
        .part(&num_part_id)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();

    let mut touched = vec![num_part_id.clone()];
    if pkg.part(&rels_id).is_some_and(|p| {
        prev_rels_root
            .as_ref()
            .is_none_or(|pr| !Arc::ptr_eq(pr, &p.root))
    }) {
        push_unique_part(&mut touched, rels_id);
    }

    let abs_id = next_unused_wml_id(&num_part, "abstractNum", "abstractNumId", 0);
    let num_id = next_unused_wml_id(&num_part, "num", "numId", 1);
    let abs_id_str = abs_id.to_string();
    let num_id_str = num_id.to_string();

    let mut alloc = NodeIdAllocator::from_part(&num_part);
    let builder = WmlBuilder::for_part(&num_part);

    let mut abs_children = Vec::with_capacity(spec.levels.len() + 3);
    abs_children.push(OoxmlNode::Element(builder.generic_wml(
        alloc.alloc(),
        "multiLevelType",
        vec![builder.attr("val", "multilevel")],
        Vec::new(),
    )));
    if let Some(ref name) = spec.name {
        abs_children.push(OoxmlNode::Element(builder.generic_wml(
            alloc.alloc(),
            "name",
            vec![builder.attr("val", name.as_str())],
            Vec::new(),
        )));
    }
    if let Some(ref style_id) = spec.style_id {
        abs_children.push(OoxmlNode::Element(builder.generic_wml(
            alloc.alloc(),
            "styleLink",
            vec![builder.attr("val", style_id.as_str())],
            Vec::new(),
        )));
    }
    let mut sorted_levels = spec.levels.clone();
    sorted_levels.sort_by_key(|l| l.ilvl);
    for lvl in &sorted_levels {
        abs_children.push(OoxmlNode::Element(build_multilevel_lvl_element(
            lvl, &builder, &mut alloc,
        )));
    }

    let abstract_num = builder.generic_wml(
        alloc.alloc(),
        "abstractNum",
        vec![builder.attr("abstractNumId", abs_id_str.as_str())],
        abs_children,
    );
    let num_elem = builder.generic_wml(
        alloc.alloc(),
        "num",
        vec![builder.attr("numId", num_id_str.as_str())],
        vec![OoxmlNode::Element(builder.generic_wml(
            alloc.alloc(),
            "abstractNumId",
            vec![builder.attr("val", abs_id_str.as_str())],
            Vec::new(),
        ))],
    );
    let base_root = if let Some(ref style_id) = spec.style_id {
        strip_stale_abstract_style_link(&num_part.root, style_id)
    } else {
        Arc::clone(&num_part.root)
    };
    let next_root = insert_abstract_and_num_in_order(&base_root, Some(abstract_num), num_elem);
    ensure_part(
        pkg,
        OoxmlPart {
            part_id: num_part.part_id,
            content_type: num_part.content_type,
            root: next_root,
        },
    )
    .map_err(map_store_err)?;

    if let Some(ref style_id) = spec.style_id {
        let display_name = spec.name.as_deref().unwrap_or(style_id.as_str());
        for p in upsert_numbering_style_link(pkg, style_id, display_name, &num_id_str)? {
            push_unique_part(&mut touched, p);
        }
    }

    let style_links: Vec<(String, u8)> = sorted_levels
        .iter()
        .filter_map(|l| l.linked_style_id.clone().map(|sid| (sid, l.ilvl)))
        .collect();
    if !style_links.is_empty() {
        for p in upsert_paragraph_style_num_links(pkg, &style_links, &num_id_str)? {
            push_unique_part(&mut touched, p);
        }
    }

    let mut updates = BTreeMap::new();
    for &pid in apply_to_paragraphs {
        updates.insert(pid, (num_id_str.clone(), initial_level));
    }
    let mut dirty_nodes = Vec::new();
    apply_num_pr_updates_to_main(pkg, &updates, &mut dirty_nodes, &mut touched)?;

    Ok(LifecycleSummary {
        story: StoryScope::Body,
        dirty_nodes,
        created_nodes: Vec::new(),
        deleted_nodes: Vec::new(),
        touched_parts: touched,
    })
}

fn collect_paragraphs_in_order<'a>(elem: &'a OoxmlElement, out: &mut Vec<&'a Arc<OoxmlElement>>) {
    for child in &elem.children {
        if let Some(ce) = child.as_element() {
            if ce.is_wml("p") {
                out.push(ce);
            } else {
                collect_paragraphs_in_order(ce, out);
            }
        }
    }
}

fn paragraph_effective_num_pr(pkg: &OoxmlPackage, para: &OoxmlElement) -> Option<(String, u8)> {
    let ppr = find_ppr(para).map(|(_, p)| p);
    let direct = ppr.and_then(|p| {
        p.children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.is_wml("numPr"))
    });
    let mut direct_ilvl = None;
    if let Some(num_pr) = direct {
        direct_ilvl = num_pr
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.is_wml("ilvl"))
            .and_then(|e| e.wml_attr("val"))
            .and_then(|v| v.parse::<u8>().ok())
            .filter(|&v| v <= 8);
        if let Some(num_id) = num_pr
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.is_wml("numId"))
            .and_then(|e| e.wml_attr("val"))
        {
            if num_id == "0" {
                return None;
            }
            return Some((num_id.to_owned(), direct_ilvl.unwrap_or(0)));
        }
    }
    let p_style = ppr.and_then(|p| {
        p.children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.is_wml("pStyle"))
            .and_then(|e| e.wml_attr("val"))
    })?;
    let (style_num_id, style_ilvl) = resolve_style_num_pr(pkg, p_style)?;
    Some((style_num_id, direct_ilvl.unwrap_or(style_ilvl)))
}

fn build_num_to_abstract_map(num_part: &OoxmlPart) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    for node in &num_part.root.children {
        if let Some(elem) = node.as_element()
            && elem.is_wml("num")
            && let Some(num_id) = elem.wml_attr("numId")
            && let Some(abs_id) = elem
                .children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .find(|e| e.is_wml("abstractNumId"))
                .and_then(|e| e.wml_attr("val"))
        {
            out.insert(num_id.to_owned(), abs_id.to_owned());
        }
    }
    out
}

fn resolve_effective_abstract_id(
    pkg: &OoxmlPackage,
    num_part: &OoxmlPart,
    num_to_abs: &BTreeMap<String, String>,
    num_id: &str,
) -> Option<String> {
    let mut current_abs = num_to_abs.get(num_id)?.clone();
    let mut visited = BTreeSet::new();
    for _ in 0..8 {
        if !visited.insert(current_abs.clone()) {
            return None;
        }
        let abs_elem = num_part
            .root
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| {
                e.is_wml("abstractNum") && e.wml_attr("abstractNumId") == Some(&current_abs)
            })?;
        let link = abs_elem
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.is_wml("numStyleLink"))
            .and_then(|e| e.wml_attr("val"));
        let Some(style_id) = link else {
            return Some(current_abs);
        };
        let (linked_num_id, _) = resolve_style_num_pr(pkg, style_id)?;
        current_abs = num_to_abs.get(&linked_num_id)?.clone();
    }
    None
}

fn apply_set_list_numbering_value(
    pkg: &mut OoxmlPackage,
    paragraph_id: NodeId,
    restart: bool,
    start_value: u32,
) -> Result<LifecycleSummary, StoreRejection> {
    if restart && start_value > MAX_LIST_ORDINAL {
        return Err(StoreRejection::InvalidArgs(format!(
            "start_value {start_value} exceeds maximum {MAX_LIST_ORDINAL}"
        )));
    }
    let num_part = find_numbering_part_ref(pkg)
        .ok_or_else(|| {
            StoreRejection::InvalidOperation("document has no numbering.xml".to_owned())
        })?
        .clone();
    let num_to_abs = build_num_to_abstract_map(&num_part);

    let main_part = pkg.main_part().clone();
    let mut paras = Vec::new();
    collect_paragraphs_in_order(&main_part.root, &mut paras);
    let target_idx = paras
        .iter()
        .position(|p| p.id == paragraph_id)
        .ok_or(StoreRejection::NodeNotFound)?;
    let (old_num_id, target_ilvl) =
        paragraph_effective_num_pr(pkg, paras[target_idx]).ok_or_else(|| {
            StoreRejection::InvalidOperation("paragraph is not part of a numbered list".to_owned())
        })?;
    let target_abs = resolve_effective_abstract_id(pkg, &num_part, &num_to_abs, &old_num_id)
        .ok_or_else(|| {
            StoreRejection::InvalidOperation(format!(
                "numbering definition for numId `{old_num_id}` is missing"
            ))
        })?;

    let mut touched = Vec::new();
    let new_num_id = if restart {
        let minted = next_unused_wml_id(&num_part, "num", "numId", 1).to_string();
        let mut alloc = NodeIdAllocator::from_part(&num_part);
        let builder = WmlBuilder::for_part(&num_part);
        let lvl_override = builder.generic_wml(
            alloc.alloc(),
            "lvlOverride",
            vec![builder.attr("ilvl", target_ilvl.to_string())],
            vec![OoxmlNode::Element(builder.generic_wml(
                alloc.alloc(),
                "startOverride",
                vec![builder.attr("val", start_value.to_string())],
                Vec::new(),
            ))],
        );
        let num_elem = builder.generic_wml(
            alloc.alloc(),
            "num",
            vec![builder.attr("numId", minted.as_str())],
            vec![
                OoxmlNode::Element(builder.generic_wml(
                    alloc.alloc(),
                    "abstractNumId",
                    vec![builder.attr("val", target_abs.as_str())],
                    Vec::new(),
                )),
                OoxmlNode::Element(lvl_override),
            ],
        );
        let next_root = insert_abstract_and_num_in_order(&num_part.root, None, num_elem);
        let num_part_id = num_part.part_id.clone();
        ensure_part(
            pkg,
            OoxmlPart {
                part_id: num_part.part_id,
                content_type: num_part.content_type,
                root: next_root,
            },
        )
        .map_err(map_store_err)?;
        push_unique_part(&mut touched, num_part_id);
        minted
    } else {
        let prev_match = paras[..target_idx].iter().rev().find_map(|p| {
            let (nid, _) = paragraph_effective_num_pr(pkg, p)?;
            let abs = resolve_effective_abstract_id(pkg, &num_part, &num_to_abs, &nid)?;
            (abs == target_abs).then_some(nid)
        });
        prev_match.ok_or_else(|| {
            StoreRejection::InvalidOperation(
                "no preceding list sharing the same numbering definition to continue from"
                    .to_owned(),
            )
        })?
    };

    let mut updates = BTreeMap::new();
    if restart || new_num_id != old_num_id {
        updates.insert(paragraph_id, (new_num_id.clone(), target_ilvl));
        for p in &paras[target_idx + 1..] {
            let Some((nid, ilvl)) = paragraph_effective_num_pr(pkg, p) else {
                break;
            };
            if nid != old_num_id {
                break;
            }
            updates.insert(p.id, (new_num_id.clone(), ilvl));
        }
    }
    let mut dirty_nodes = Vec::new();
    apply_num_pr_updates_to_main(pkg, &updates, &mut dirty_nodes, &mut touched)?;

    Ok(LifecycleSummary {
        story: StoryScope::Body,
        dirty_nodes,
        created_nodes: Vec::new(),
        deleted_nodes: Vec::new(),
        touched_parts: touched,
    })
}

fn parse_lvl_summary(elem: &OoxmlElement) -> Option<MultilevelListLevelSpec> {
    let ilvl = elem
        .wml_attr("ilvl")
        .and_then(|v| v.parse::<u8>().ok())
        .filter(|&v| v <= 8)?;
    let child_attr = |local: &str, attr: &str| -> Option<&str> {
        elem.children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.is_wml(local))
            .and_then(|e| e.wml_attr(attr))
    };
    let start = child_attr("start", "val")
        .and_then(|v| v.parse::<u32>().ok())
        .unwrap_or(1);
    let num_fmt = child_attr("numFmt", "val").unwrap_or("decimal").to_owned();
    let custom_format = child_attr("numFmt", "format")
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let lvl_text = child_attr("lvlText", "val").unwrap_or("").to_owned();
    let lvl_jc = child_attr("lvlJc", "val").unwrap_or("left").to_owned();
    let suff = child_attr("suff", "val").unwrap_or("tab").to_owned();
    let is_lgl = elem
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .any(|e| e.is_wml("isLgl") && e.wml_attr("val").is_none_or(|v| v != "0" && v != "false"));
    let lvl_restart = child_attr("lvlRestart", "val").and_then(|v| v.parse::<u8>().ok());
    let linked_style_id = child_attr("pStyle", "val").map(str::to_owned);
    let ind = find_ppr(elem).and_then(|(_, ppr)| {
        ppr.children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.is_wml("ind"))
    });
    let indent_left_twips = ind
        .and_then(|i| i.wml_attr("left").or_else(|| i.wml_attr("start")))
        .and_then(|v| v.parse::<i32>().ok())
        .unwrap_or(0);
    let hanging_twips = ind
        .and_then(|i| i.wml_attr("hanging"))
        .and_then(|v| v.parse::<i32>().ok())
        .unwrap_or(0);
    Some(MultilevelListLevelSpec {
        ilvl,
        start,
        num_fmt,
        custom_format,
        lvl_text,
        lvl_jc,
        suff,
        is_lgl,
        lvl_restart,
        linked_style_id,
        indent_left_twips,
        hanging_twips,
    })
}

struct StyleNumberingLinks {
    num_style_by_num_id: BTreeMap<String, String>,
    para_links_by_num_id: BTreeMap<String, Vec<(u8, String)>>,
}

fn collect_style_numbering_links(pkg: &OoxmlPackage) -> StyleNumberingLinks {
    let mut num_style_by_num_id = BTreeMap::new();
    let mut para_links_by_num_id: BTreeMap<String, Vec<(u8, String)>> = BTreeMap::new();
    let Some(styles_part) = crate::styles::model::styles_part(pkg) else {
        return StyleNumberingLinks {
            num_style_by_num_id,
            para_links_by_num_id,
        };
    };
    for node in &styles_part.root.children {
        let Some(style_elem) = node.as_element().filter(|e| e.is_wml("style")) else {
            continue;
        };
        let Some(style_id) = style_elem.wml_attr("styleId") else {
            continue;
        };
        let style_type = style_elem.wml_attr("type").unwrap_or("paragraph");
        let Some((_, ppr)) = find_ppr(style_elem) else {
            continue;
        };
        let Some(num_pr) = ppr
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.is_wml("numPr"))
        else {
            continue;
        };
        let Some(num_id) = num_pr
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.is_wml("numId"))
            .and_then(|e| e.wml_attr("val"))
            .filter(|&v| v != "0")
        else {
            continue;
        };
        if style_type == "numbering" {
            num_style_by_num_id
                .entry(num_id.to_owned())
                .or_insert_with(|| style_id.to_owned());
        } else if style_type == "paragraph" {
            let ilvl = num_pr
                .children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .find(|e| e.is_wml("ilvl"))
                .and_then(|e| e.wml_attr("val"))
                .and_then(|v| v.parse::<u8>().ok())
                .filter(|&v| v <= 8)
                .unwrap_or(0);
            para_links_by_num_id
                .entry(num_id.to_owned())
                .or_default()
                .push((ilvl, style_id.to_owned()));
        }
    }
    StyleNumberingLinks {
        num_style_by_num_id,
        para_links_by_num_id,
    }
}

/// Lists all `<w:num>` / `<w:abstractNum>` numbering definitions and linked list/paragraph styles.
#[must_use]
pub fn list_numbering_definitions(pkg: &OoxmlPackage) -> Vec<NumberingDefinitionSummary> {
    let Some(num_part) = find_numbering_part_ref(pkg) else {
        return Vec::new();
    };
    struct ParsedAbs {
        name: Option<String>,
        style_link: Option<String>,
        multi_level_type: Option<String>,
        levels: Vec<MultilevelListLevelSpec>,
    }
    let mut abstracts: BTreeMap<String, ParsedAbs> = BTreeMap::new();
    for node in &num_part.root.children {
        let Some(elem) = node.as_element().filter(|e| e.is_wml("abstractNum")) else {
            continue;
        };
        let Some(abs_id) = elem.wml_attr("abstractNumId") else {
            continue;
        };
        let child_val = |local: &str| -> Option<String> {
            elem.children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .find(|e| e.is_wml(local))
                .and_then(|e| e.wml_attr("val"))
                .map(str::to_owned)
        };
        let mut levels: Vec<MultilevelListLevelSpec> = elem
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .filter(|e| e.is_wml("lvl"))
            .filter_map(|e| parse_lvl_summary(e))
            .collect();
        levels.sort_by_key(|l| l.ilvl);
        abstracts.insert(
            abs_id.to_owned(),
            ParsedAbs {
                name: child_val("name"),
                style_link: child_val("styleLink").or_else(|| child_val("numStyleLink")),
                multi_level_type: child_val("multiLevelType"),
                levels,
            },
        );
    }

    let style_links = collect_style_numbering_links(pkg);
    let claimed_style_ids: BTreeSet<&str> = style_links
        .num_style_by_num_id
        .values()
        .map(String::as_str)
        .collect();
    let mut out = Vec::new();
    for node in &num_part.root.children {
        let Some(elem) = node.as_element().filter(|e| e.is_wml("num")) else {
            continue;
        };
        let Some(num_id) = elem.wml_attr("numId") else {
            continue;
        };
        let Some(abs_id) = elem
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.is_wml("abstractNumId"))
            .and_then(|e| e.wml_attr("val"))
        else {
            continue;
        };
        let has_lvl_override = elem
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .any(|e| e.is_wml("lvlOverride"));
        let abs = abstracts.get(abs_id);
        let style_id = style_links
            .num_style_by_num_id
            .get(num_id)
            .cloned()
            .or_else(|| {
                if has_lvl_override {
                    return None;
                }
                abs.and_then(|a| a.style_link.as_ref())
                    .filter(|sid| !claimed_style_ids.contains(sid.as_str()))
                    .cloned()
            });
        let mut linked_styles: Vec<(u8, String)> = abs
            .map(|a| {
                a.levels
                    .iter()
                    .filter_map(|l| l.linked_style_id.clone().map(|s| (l.ilvl, s)))
                    .collect()
            })
            .unwrap_or_default();
        if let Some(para_links) = style_links.para_links_by_num_id.get(num_id) {
            for link in para_links {
                if !linked_styles.contains(link) {
                    linked_styles.push(link.clone());
                }
            }
        }
        linked_styles.sort();
        out.push(NumberingDefinitionSummary {
            num_id: num_id.to_owned(),
            abstract_num_id: abs_id.to_owned(),
            name: abs.and_then(|a| a.name.clone()),
            style_id,
            multi_level_type: abs.and_then(|a| a.multi_level_type.clone()),
            levels: abs.map(|a| a.levels.clone()).unwrap_or_default(),
            linked_styles,
        });
    }
    out
}

pub(crate) fn apply_lifecycle_op(
    pkg: &mut OoxmlPackage,
    op: &LifecycleOp,
) -> Result<LifecycleSummary, StoreRejection> {
    match op {
        LifecycleOp::CreateHeaderFooter {
            section_index,
            kind,
            hf_type,
        } => apply_create_hf(pkg, *section_index, *kind, *hf_type),
        LifecycleOp::DeleteHeaderFooter {
            section_index,
            kind,
            hf_type,
        } => apply_delete_hf(pkg, *section_index, *kind, *hf_type),
        LifecycleOp::LinkToPrevious {
            section_index,
            kind,
            hf_type,
        } => apply_link_to_previous(pkg, *section_index, *kind, *hf_type),
        LifecycleOp::UnlinkFromPrevious {
            section_index,
            kind,
            hf_type,
        } => apply_unlink_from_previous(pkg, *section_index, *kind, *hf_type),
        LifecycleOp::SetSectionFurnitureOptions {
            even_and_odd_headers,
            different_first_page,
            section_index,
        } => apply_set_section_furniture_options(
            pkg,
            *even_and_odd_headers,
            *different_first_page,
            *section_index,
        ),
        LifecycleOp::SetWatermark {
            spec,
            section_index,
        } => apply_set_watermark(pkg, spec, *section_index),
        LifecycleOp::SetDocumentProtection {
            edit,
            enforced,
            formatting_restrictions,
        } => apply_set_document_protection(pkg, *edit, *enforced, *formatting_restrictions),
        LifecycleOp::InsertNote {
            note_kind,
            paragraph_id,
            offset,
            text,
        } => apply_insert_note(pkg, *note_kind, *paragraph_id, *offset, text),
        LifecycleOp::DeleteNote { note_kind, note_id } => {
            apply_delete_note(pkg, *note_kind, *note_id)
        }
        LifecycleOp::SetNoteProperties {
            note_kind,
            section_index,
            position,
            number_format,
            start_at,
            restart,
        } => apply_set_note_properties(
            pkg,
            NotePropsArgs {
                note_kind: *note_kind,
                section_index: *section_index,
                position: *position,
                number_format: *number_format,
                start_at: *start_at,
                restart: *restart,
            },
        ),
        LifecycleOp::ApplyTheme {
            name,
            colors,
            fonts,
        } => apply_theme(pkg, name.as_deref(), colors.as_deref(), fonts.as_deref()),
        LifecycleOp::SetMirrorMargins(enabled) => apply_set_mirror_margins(pkg, *enabled),
        LifecycleOp::SetPageBackground { color_hex } => {
            apply_set_page_background(pkg, color_hex.as_deref())
        }
        LifecycleOp::SetCoreProperties(props) => apply_set_core_properties(pkg, props),
        LifecycleOp::SetCustomProperties(props) => apply_set_custom_properties(pkg, props),
        LifecycleOp::SetParagraphComposer(mode) => apply_set_paragraph_composer(pkg, *mode),
        LifecycleOp::SetDefaultTabStop { twips } => apply_set_default_tab_stop(pkg, *twips),
        LifecycleOp::SetHyphenationSettings(settings) => {
            apply_set_hyphenation_settings(pkg, *settings)
        }
        LifecycleOp::SetMailMergeSettings(settings) => {
            apply_set_mail_merge_settings(pkg, settings.as_deref())
        }
        LifecycleOp::DefineMultilevelList {
            spec,
            apply_to_paragraphs,
            initial_level,
        } => apply_define_multilevel_list(pkg, spec, apply_to_paragraphs, *initial_level),
        LifecycleOp::SetListNumberingValue {
            paragraph_id,
            restart,
            start_value,
        } => apply_set_list_numbering_value(pkg, *paragraph_id, *restart, *start_value),
        LifecycleOp::UpsertBibSource { source } => apply_upsert_bib_source(pkg, source),
        LifecycleOp::DeleteBibSource { tag } => apply_delete_bib_source(pkg, tag),
        LifecycleOp::SetCitationStyle { style } => apply_set_citation_style(pkg, *style),
        LifecycleOp::InsertSubDocument {
            insert_after_block_id,
            target_path,
        } => crate::master_doc::apply_insert_subdocument(pkg, *insert_after_block_id, target_path),
        LifecycleOp::RemoveSubDocument { rel_id } => {
            crate::master_doc::apply_remove_subdocument(pkg, rel_id)
        }
        LifecycleOp::ReorderSubDocuments { rel_ids } => {
            crate::master_doc::apply_reorder_subdocuments(pkg, rel_ids)
        }
        LifecycleOp::ReplaceSubDocumentWithBlocks {
            rel_id,
            subdoc_package,
            insert_section_break,
        } => crate::master_doc::apply_replace_subdocument_with_blocks(
            pkg,
            rel_id,
            subdoc_package,
            *insert_section_break,
        ),
        LifecycleOp::ScrubPrivacyMetadata(opts) => {
            crate::ops::privacy::apply_scrub_privacy_metadata_with_summary(pkg, opts)
                .map(|(_, summary)| summary)
        }
        LifecycleOp::RecomputeAppProperties {
            page_count,
            line_count,
        } => apply_recompute_app_properties_op(pkg, *page_count, *line_count),
        LifecycleOp::SetWebSettings(spec) => apply_set_web_settings_op(pkg, spec),
    }
}

fn apply_upsert_bib_source(
    pkg: &mut OoxmlPackage,
    source: &BibSource,
) -> Result<LifecycleSummary, StoreRejection> {
    source.validate()?;
    let mut store = read_bibliography_from_package(pkg);
    if !store.sources.contains_key(&source.tag) && store.sources.len() >= MAX_BIB_SOURCES {
        return Err(StoreRejection::InvalidArgs(format!(
            "bibliography sources exceed limit of {MAX_BIB_SOURCES}"
        )));
    }
    store.sources.insert(source.tag.clone(), source.clone());
    let touched_parts =
        write_bibliography_to_package_with_parts(pkg, &store).map_err(map_store_err)?;
    Ok(LifecycleSummary {
        story: StoryScope::Body,
        dirty_nodes: Vec::new(),
        created_nodes: Vec::new(),
        deleted_nodes: Vec::new(),
        touched_parts,
    })
}

fn apply_delete_bib_source(
    pkg: &mut OoxmlPackage,
    tag: &str,
) -> Result<LifecycleSummary, StoreRejection> {
    validate_non_empty_xml("bibliography tag", tag)?;
    let mut store = read_bibliography_from_package(pkg);
    if store.sources.remove(tag).is_none() {
        return Err(StoreRejection::NodeNotFound);
    }
    let touched_parts =
        write_bibliography_to_package_with_parts(pkg, &store).map_err(map_store_err)?;
    Ok(LifecycleSummary {
        story: StoryScope::Body,
        dirty_nodes: Vec::new(),
        created_nodes: Vec::new(),
        deleted_nodes: Vec::new(),
        touched_parts,
    })
}

fn apply_set_citation_style(
    pkg: &mut OoxmlPackage,
    style: CitationStyle,
) -> Result<LifecycleSummary, StoreRejection> {
    let mut store = read_bibliography_from_package(pkg);
    store.selected_style = style;
    let touched_parts =
        write_bibliography_to_package_with_parts(pkg, &store).map_err(map_store_err)?;
    Ok(LifecycleSummary {
        story: StoryScope::Body,
        dirty_nodes: Vec::new(),
        created_nodes: Vec::new(),
        deleted_nodes: Vec::new(),
        touched_parts,
    })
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

fn rocx_app_version_string() -> String {
    let ver = env!("CARGO_PKG_VERSION");
    let mut parts = ver.split('.');
    let major = parts
        .next()
        .and_then(|s| s.parse::<u32>().ok())
        .unwrap_or(0);
    let minor = parts
        .next()
        .and_then(|s| s.parse::<u32>().ok())
        .unwrap_or(3);
    format!("{major}.{minor:04}")
}

#[derive(Default)]
struct DocStatsAccumulator {
    paragraphs: u32,
    words: u32,
    characters: u32,
    characters_with_spaces: u32,
    lines: u32,
    page_breaks: u32,
}

fn count_paragraph_breaks_and_sections(
    elem: &OoxmlElement,
    depth: usize,
    acc: &mut DocStatsAccumulator,
) {
    if depth > 64 {
        return;
    }
    if elem.namespace == XmlNamespace::Wml {
        match elem.local_name.as_ref() {
            "del" | "moveFrom" => return,
            "lastRenderedPageBreak" => {
                acc.page_breaks = acc.page_breaks.saturating_add(1);
            }
            "br" => {
                let kind = elem.wml_attr("type").unwrap_or("textWrapping");
                if kind == "page" {
                    acc.page_breaks = acc.page_breaks.saturating_add(1);
                } else {
                    acc.lines = acc.lines.saturating_add(1);
                }
            }
            "sectPr" => {
                let break_type = elem
                    .children
                    .iter()
                    .filter_map(OoxmlNode::as_element)
                    .find(|c| c.is_wml("type"))
                    .and_then(|c| c.wml_attr("val"));
                if !matches!(break_type, Some("continuous")) {
                    acc.page_breaks = acc.page_breaks.saturating_add(1);
                }
            }
            _ => {}
        }
    }
    for ch in &elem.children {
        if let Some(ce) = ch.as_element() {
            count_paragraph_breaks_and_sections(ce, depth + 1, acc);
        }
    }
}

fn collect_body_stats(elem: &OoxmlElement, depth: usize, acc: &mut DocStatsAccumulator) {
    if depth > 128 {
        return;
    }
    if elem.namespace == XmlNamespace::Wml && matches!(elem.local_name.as_ref(), "del" | "moveFrom")
    {
        return;
    }
    if elem.kind == NodeKind::Paragraph || elem.is_wml("p") {
        acc.paragraphs = acc.paragraphs.saturating_add(1);
        let text = crate::revision_view::project_final_paragraph_text(elem);
        let words = u32::try_from(text.split_whitespace().count()).unwrap_or(u32::MAX);
        let chars_ws = u32::try_from(text.chars().count()).unwrap_or(u32::MAX);
        let chars_no_ws =
            u32::try_from(text.chars().filter(|c| !c.is_whitespace()).count()).unwrap_or(u32::MAX);
        acc.words = acc.words.saturating_add(words);
        acc.characters_with_spaces = acc.characters_with_spaces.saturating_add(chars_ws);
        acc.characters = acc.characters.saturating_add(chars_no_ws);
        acc.lines = acc.lines.saturating_add((chars_ws / 80).saturating_add(1));
        count_paragraph_breaks_and_sections(elem, 0, acc);
        return;
    }
    for ch in &elem.children {
        if let Some(ce) = ch.as_element() {
            collect_body_stats(ce, depth + 1, acc);
        }
    }
}

fn build_app_prop_elem(
    alloc: &mut NodeIdAllocator,
    local_name: &str,
    value: &str,
) -> Arc<OoxmlElement> {
    Arc::new(OoxmlElement {
        id: alloc.alloc(),
        kind: NodeKind::Generic,
        prefix_tag: PrefixTag::None,
        namespace: XmlNamespace::from_uri(APP_PROPS_NS),
        local_name: Arc::from(local_name),
        meta: None,
        attributes: Box::from([]),
        children: Box::from([OoxmlNode::Text(Arc::new(OoxmlText {
            id: alloc.alloc(),
            value: Box::from(value),
        }))]),
    })
}

fn ensure_app_ns_bindings(existing: &[NamespaceBinding]) -> Vec<NamespaceBinding> {
    let mut bindings = existing.to_vec();
    if !bindings
        .iter()
        .any(|b| b.prefix.is_empty() && b.namespace.as_str() == APP_PROPS_NS)
    {
        bindings.push(NamespaceBinding {
            prefix: String::new(),
            namespace: XmlNamespace::from_uri(APP_PROPS_NS),
        });
    }
    bindings
}

fn merge_app_properties_children(
    existing_children: &[OoxmlNode],
    updates: &[(&str, String); 8],
    alloc: &mut NodeIdAllocator,
) -> Vec<OoxmlNode> {
    let mut written = [false; 8];
    let mut next_children = Vec::with_capacity(existing_children.len() + 8);
    for child in existing_children {
        let Some(elem) = child.as_element() else {
            next_children.push(child.clone());
            continue;
        };
        let is_app_ns =
            elem.namespace.as_str() == APP_PROPS_NS || elem.namespace == XmlNamespace::None;
        if is_app_ns
            && let Some(idx) = updates
                .iter()
                .position(|(name, _)| *name == elem.local_name.as_ref())
        {
            if !written[idx] {
                written[idx] = true;
                next_children.push(OoxmlNode::Element(build_app_prop_elem(
                    alloc,
                    updates[idx].0,
                    &updates[idx].1,
                )));
            }
            continue;
        }
        next_children.push(child.clone());
    }
    for (idx, (name, val)) in updates.iter().enumerate() {
        if !written[idx] {
            next_children.push(OoxmlNode::Element(build_app_prop_elem(alloc, name, val)));
        }
    }
    next_children
}

/// Recomputes `docProps/app.xml` document statistics (`Pages`, `Words`, `Characters`,
/// `CharactersWithSpaces`, `Paragraphs`, `Lines`, `Application`, `AppVersion`) from `pkg`.
pub fn recompute_app_properties(
    pkg: &mut OoxmlPackage,
    page_count_override: Option<u32>,
    line_count_override: Option<u32>,
) -> Result<AppPropertiesSummary, StoreRejection> {
    recompute_app_properties_with_parts(pkg, page_count_override, line_count_override)
        .map(|(summary, _)| summary)
}

fn recompute_app_properties_with_parts(
    pkg: &mut OoxmlPackage,
    page_count_override: Option<u32>,
    line_count_override: Option<u32>,
) -> Result<(AppPropertiesSummary, Vec<PartId>), StoreRejection> {
    let mut acc = DocStatsAccumulator::default();
    if let Ok(body) = find_body(pkg.main_part()) {
        collect_body_stats(body, 0, &mut acc);
    }
    let pages = page_count_override
        .unwrap_or_else(|| acc.page_breaks.saturating_add(1).max(1))
        .max(1);
    let lines = line_count_override.unwrap_or(acc.lines);

    let (app_part_id, has_rel) =
        resolve_root_metadata_part(pkg, REL_TYPE_EXTENDED_PROPERTIES, "docProps/app.xml")
            .ok_or_else(|| StoreRejection::InvalidArgs("invalid app properties path".to_owned()))?;
    let existing = pkg.part(&app_part_id).cloned();
    let mut alloc = existing
        .as_ref()
        .map_or_else(NodeIdAllocator::new, NodeIdAllocator::from_part);

    let updates: [(&str, String); 8] = [
        ("Application", "Rocx".to_owned()),
        ("AppVersion", rocx_app_version_string()),
        ("Pages", pages.to_string()),
        ("Words", acc.words.to_string()),
        ("Characters", acc.characters.to_string()),
        ("CharactersWithSpaces", acc.characters_with_spaces.to_string()),
        ("Paragraphs", acc.paragraphs.to_string()),
        ("Lines", lines.to_string()),
    ];

    let root_base = if let Some(part) = &existing {
        Arc::clone(&part.root)
    } else {
        Arc::new(OoxmlElement {
            id: alloc.alloc(),
            kind: NodeKind::Generic,
            prefix_tag: PrefixTag::None,
            namespace: XmlNamespace::from_uri(APP_PROPS_NS),
            local_name: Arc::from("Properties"),
            meta: ElementMeta::from_parts(None, Arc::from(ensure_app_ns_bindings(&[]))),
            attributes: Box::new([]),
            children: Box::new([]),
        })
    };
    let next_children =
        merge_app_properties_children(&root_base.children, &updates, &mut alloc);
    let bindings = ensure_app_ns_bindings(root_base.namespace_bindings());
    let custom_prefix = root_base
        .meta
        .as_ref()
        .and_then(|m| m.custom_prefix.clone());
    let next_root = Arc::new(OoxmlElement {
        id: root_base.id,
        kind: root_base.kind,
        prefix_tag: root_base.prefix_tag,
        namespace: root_base.namespace.clone(),
        local_name: Arc::clone(&root_base.local_name),
        meta: ElementMeta::from_parts(custom_prefix, Arc::from(bindings)),
        attributes: root_base.attributes.clone(),
        children: next_children.into_boxed_slice(),
    });
    ensure_part(
        pkg,
        OoxmlPart {
            part_id: app_part_id.clone(),
            content_type: CONTENT_TYPE_EXTENDED_PROPERTIES.to_owned(),
            root: next_root,
        },
    )
    .map_err(map_store_err)?;

    let mut touched = vec![app_part_id.clone()];
    if !has_rel {
        add_relationship(
            pkg,
            None,
            REL_TYPE_EXTENDED_PROPERTIES,
            app_part_id.as_str(),
            TargetMode::Internal,
        )
        .map_err(map_store_err)?;
        if let Ok(root_rels) = rels_part_for(None) {
            push_unique_part(&mut touched, root_rels);
        }
    }
    Ok((read_app_properties_summary(pkg), touched))
}

fn apply_recompute_app_properties_op(
    pkg: &mut OoxmlPackage,
    page_count: Option<u32>,
    line_count: Option<u32>,
) -> Result<LifecycleSummary, StoreRejection> {
    let (_, touched_parts) = recompute_app_properties_with_parts(pkg, page_count, line_count)?;
    Ok(LifecycleSummary {
        story: StoryScope::Body,
        dirty_nodes: Vec::new(),
        created_nodes: Vec::new(),
        deleted_nodes: Vec::new(),
        touched_parts,
    })
}

fn web_settings_part_id(pkg: &OoxmlPackage) -> Option<(PartId, bool)> {
    let main_id = pkg.main_part_id();
    if let Some(rel) = pkg
        .relationships()
        .find_by_type(Some(main_id), REL_TYPE_WEB_SETTINGS)
        && rel.target_mode == TargetMode::Internal
        && let Some(target) = &rel.resolved_target
    {
        return Some((target.clone(), true));
    }
    PartId::new("word/webSettings.xml")
        .ok()
        .map(|fallback| (fallback, false))
}

fn wml_on_off_flag(elem: &OoxmlElement) -> bool {
    elem.wml_attr("val")
        .is_none_or(|v| matches!(v.trim(), "1" | "true" | "on"))
}

fn parse_web_div(elem: &OoxmlElement, depth: usize) -> Option<WebDivSpec> {
    if depth > MAX_WEB_DIV_DEPTH || !elem.is_wml("div") {
        return None;
    }
    let id = elem.wml_attr("id")?.to_owned();
    let mut spec = WebDivSpec {
        id,
        ..WebDivSpec::default()
    };
    for child in elem.children.iter().filter_map(OoxmlNode::as_element) {
        if child.namespace != XmlNamespace::Wml {
            continue;
        }
        match child.local_name.as_ref() {
            "blockQuote" => spec.block_quote = wml_on_off_flag(child),
            "bodyDiv" => spec.body_div = wml_on_off_flag(child),
            "marLeft" => spec.mar_left_twips = child.wml_attr("val").and_then(|v| v.parse().ok()),
            "marRight" => {
                spec.mar_right_twips = child.wml_attr("val").and_then(|v| v.parse().ok());
            }
            "marTop" => spec.mar_top_twips = child.wml_attr("val").and_then(|v| v.parse().ok()),
            "marBottom" => {
                spec.mar_bottom_twips = child.wml_attr("val").and_then(|v| v.parse().ok());
            }
            "divsChild" => {
                for sub in child.children.iter().filter_map(OoxmlNode::as_element) {
                    if let Some(parsed) = parse_web_div(sub, depth + 1) {
                        spec.children.push(parsed);
                    }
                }
            }
            _ => {}
        }
    }
    Some(spec)
}

/// Reads `word/webSettings.xml` properties if present in `pkg`.
#[must_use]
pub fn read_web_settings(pkg: &OoxmlPackage) -> Option<WebSettingsSpec> {
    let (part_id, _) = web_settings_part_id(pkg)?;
    let part = pkg.part(&part_id)?;
    let mut out = WebSettingsSpec::default();
    for child in part.root.children.iter().filter_map(OoxmlNode::as_element) {
        if child.namespace != XmlNamespace::Wml {
            continue;
        }
        match child.local_name.as_ref() {
            "divs" => {
                for div_el in child.children.iter().filter_map(OoxmlNode::as_element) {
                    if let Some(parsed) = parse_web_div(div_el, 0) {
                        out.divs.push(parsed);
                    }
                }
            }
            "encoding" => out.encoding = child.wml_attr("val").map(str::to_owned),
            "optimizeForBrowser" => out.optimize_for_browser = wml_on_off_flag(child),
            "relyOnVML" => out.rely_on_vml = wml_on_off_flag(child),
            "allowPNG" => out.allow_png = wml_on_off_flag(child),
            "doNotRelyOnCSS" => out.do_not_rely_on_css = wml_on_off_flag(child),
            "doNotSaveAsSingleFile" => out.do_not_save_as_single_file = wml_on_off_flag(child),
            "doNotOrganizeInFolder" => out.do_not_organize_in_folder = wml_on_off_flag(child),
            "doNotUseLongFileNames" => out.do_not_use_long_file_names = wml_on_off_flag(child),
            "pixelsPerInch" => {
                out.pixels_per_inch = child.wml_attr("val").and_then(|v| v.trim().parse().ok());
            }
            "targetScreenSz" => out.target_screen_sz = child.wml_attr("val").map(str::to_owned),
            "saveSmartTagsAsXml" => out.save_smart_tags_as_xml = wml_on_off_flag(child),
            _ => {}
        }
    }
    Some(out)
}

fn validate_web_divs(
    divs: &[WebDivSpec],
    depth: usize,
    total_count: &mut usize,
) -> Result<(), StoreRejection> {
    if depth > MAX_WEB_DIV_DEPTH {
        return Err(StoreRejection::InvalidArgs(format!(
            "webSettings div nesting exceeds {MAX_WEB_DIV_DEPTH}"
        )));
    }
    for div in divs {
        *total_count += 1;
        if *total_count > MAX_WEB_DIV_COUNT {
            return Err(StoreRejection::InvalidArgs(format!(
                "webSettings div count exceeds {MAX_WEB_DIV_COUNT}"
            )));
        }
        validate_non_empty_xml("webSettings div id", &div.id)?;
        validate_inline_plain_text("webSettings div id", &div.id)?;
        for (label, val) in [
            ("marLeft", div.mar_left_twips),
            ("marRight", div.mar_right_twips),
            ("marTop", div.mar_top_twips),
            ("marBottom", div.mar_bottom_twips),
        ] {
            if let Some(m) = val
                && !(0..=MAX_TWIPS_SIGNED).contains(&m)
            {
                return Err(StoreRejection::InvalidArgs(format!(
                    "webSettings div {label} ({m}) out of range 0..={MAX_TWIPS_SIGNED}"
                )));
            }
        }
        validate_web_divs(&div.children, depth + 1, total_count)?;
    }
    Ok(())
}

fn build_web_div_elem(
    div: &WebDivSpec,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    let mut ch = Vec::new();
    if div.block_quote {
        ch.push(OoxmlNode::Element(builder.generic_wml(
            alloc.alloc(),
            "blockQuote",
            Vec::new(),
            Vec::new(),
        )));
    }
    if div.body_div {
        ch.push(OoxmlNode::Element(builder.generic_wml(
            alloc.alloc(),
            "bodyDiv",
            Vec::new(),
            Vec::new(),
        )));
    }
    for (local, val) in [
        ("marLeft", div.mar_left_twips),
        ("marRight", div.mar_right_twips),
        ("marTop", div.mar_top_twips),
        ("marBottom", div.mar_bottom_twips),
    ] {
        if let Some(v) = val {
            ch.push(OoxmlNode::Element(builder.generic_wml(
                alloc.alloc(),
                local,
                vec![builder.attr("val", v.to_string())],
                Vec::new(),
            )));
        }
    }
    if !div.children.is_empty() {
        let sub_divs: Vec<OoxmlNode> = div
            .children
            .iter()
            .map(|c| OoxmlNode::Element(build_web_div_elem(c, builder, alloc)))
            .collect();
        ch.push(OoxmlNode::Element(builder.generic_wml(
            alloc.alloc(),
            "divsChild",
            Vec::new(),
            sub_divs,
        )));
    }
    builder.generic_wml(
        alloc.alloc(),
        "div",
        vec![builder.attr("id", div.id.as_str())],
        ch,
    )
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

fn build_web_settings_children(
    existing: &[OoxmlNode],
    spec: &WebSettingsSpec,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Vec<OoxmlNode> {
    let mut next: Vec<OoxmlNode> = Vec::new();
    if !spec.divs.is_empty() {
        let div_nodes = spec
            .divs
            .iter()
            .map(|d| OoxmlNode::Element(build_web_div_elem(d, builder, alloc)))
            .collect();
        next.push(OoxmlNode::Element(builder.generic_wml(
            alloc.alloc(),
            "divs",
            Vec::new(),
            div_nodes,
        )));
    }
    if let Some(enc) = spec.encoding.as_deref() {
        next.push(OoxmlNode::Element(builder.generic_wml(
            alloc.alloc(),
            "encoding",
            vec![builder.attr("val", enc)],
            Vec::new(),
        )));
    }
    for (local, enabled) in [
        ("optimizeForBrowser", spec.optimize_for_browser),
        ("relyOnVML", spec.rely_on_vml),
        ("allowPNG", spec.allow_png),
        ("doNotRelyOnCSS", spec.do_not_rely_on_css),
        ("doNotSaveAsSingleFile", spec.do_not_save_as_single_file),
        ("doNotOrganizeInFolder", spec.do_not_organize_in_folder),
        ("doNotUseLongFileNames", spec.do_not_use_long_file_names),
    ] {
        if enabled {
            next.push(OoxmlNode::Element(builder.generic_wml(
                alloc.alloc(),
                local,
                Vec::new(),
                Vec::new(),
            )));
        }
    }
    if let Some(ppi) = spec.pixels_per_inch {
        next.push(OoxmlNode::Element(builder.generic_wml(
            alloc.alloc(),
            "pixelsPerInch",
            vec![builder.attr("val", ppi.to_string())],
            Vec::new(),
        )));
    }
    if let Some(sz) = spec.target_screen_sz.as_deref() {
        next.push(OoxmlNode::Element(builder.generic_wml(
            alloc.alloc(),
            "targetScreenSz",
            vec![builder.attr("val", sz)],
            Vec::new(),
        )));
    }
    if spec.save_smart_tags_as_xml {
        next.push(OoxmlNode::Element(builder.generic_wml(
            alloc.alloc(),
            "saveSmartTagsAsXml",
            Vec::new(),
            Vec::new(),
        )));
    }
    for node in existing {
        if node.as_element().is_none_or(|e| {
            e.namespace != XmlNamespace::Wml
                || !WEB_SETTINGS_MANAGED_CHILDREN.contains(&e.local_name.as_ref())
        }) {
            next.push(node.clone());
        }
    }
    next
}

fn write_web_settings_with_parts(
    pkg: &mut OoxmlPackage,
    spec: &WebSettingsSpec,
) -> Result<(PartId, Vec<PartId>), StoreRejection> {
    let mut div_count = 0usize;
    validate_web_divs(&spec.divs, 0, &mut div_count)?;
    if let Some(enc) = spec.encoding.as_deref() {
        validate_non_empty_xml("webSettings encoding", enc)?;
        validate_inline_plain_text("webSettings encoding", enc)?;
    }
    if let Some(sz) = spec.target_screen_sz.as_deref() {
        validate_non_empty_xml("webSettings targetScreenSz", sz)?;
        validate_inline_plain_text("webSettings targetScreenSz", sz)?;
    }

    let (part_id, has_rel) = web_settings_part_id(pkg)
        .ok_or_else(|| StoreRejection::InvalidArgs("invalid webSettings part path".to_owned()))?;
    let existing = pkg.part(&part_id).cloned();
    let mut alloc = existing
        .as_ref()
        .map_or_else(NodeIdAllocator::new, NodeIdAllocator::from_part);

    let root_base = if let Some(part) = &existing {
        Arc::clone(&part.root)
    } else {
        Arc::new(OoxmlElement {
            id: alloc.alloc(),
            kind: NodeKind::Generic,
            prefix_tag: PrefixTag::W,
            namespace: XmlNamespace::Wml,
            local_name: Arc::from("webSettings"),
            meta: ElementMeta::from_parts(
                None,
                Arc::from([NamespaceBinding {
                    prefix: "w".to_owned(),
                    namespace: XmlNamespace::Wml,
                }]),
            ),
            attributes: Box::new([]),
            children: Box::new([]),
        })
    };
    let builder = WmlBuilder::for_bindings(root_base.namespace_bindings());
    let next_children =
        build_web_settings_children(&root_base.children, spec, &builder, &mut alloc);

    ensure_part(
        pkg,
        OoxmlPart {
            part_id: part_id.clone(),
            content_type: CONTENT_TYPE_WEB_SETTINGS.to_owned(),
            root: root_base.with_children(next_children),
        },
    )
    .map_err(map_store_err)?;

    let mut touched = vec![part_id.clone()];
    if !has_rel {
        let main_id = pkg.main_part_id().clone();
        let rel_target = part_id
            .as_str()
            .strip_prefix("word/")
            .unwrap_or(part_id.as_str())
            .to_owned();
        add_relationship(
            pkg,
            Some(&main_id),
            REL_TYPE_WEB_SETTINGS,
            &rel_target,
            TargetMode::Internal,
        )
        .map_err(map_store_err)?;
        if let Ok(main_rels) = rels_part_for(Some(&main_id)) {
            push_unique_part(&mut touched, main_rels);
        }
    }
    Ok((part_id, touched))
}

/// Creates or updates `word/webSettings.xml`, wiring `[Content_Types].xml` and `word/_rels/document.xml.rels`.
pub fn write_web_settings(
    pkg: &mut OoxmlPackage,
    spec: &WebSettingsSpec,
) -> Result<PartId, StoreRejection> {
    write_web_settings_with_parts(pkg, spec).map(|(part_id, _)| part_id)
}

fn apply_set_web_settings_op(
    pkg: &mut OoxmlPackage,
    spec: &WebSettingsSpec,
) -> Result<LifecycleSummary, StoreRejection> {
    let (_, touched_parts) = write_web_settings_with_parts(pkg, spec)?;
    Ok(LifecycleSummary {
        story: StoryScope::Body,
        dirty_nodes: Vec::new(),
        created_nodes: Vec::new(),
        deleted_nodes: Vec::new(),
        touched_parts,
    })
}

#[cfg(test)]
mod tests {
    use rocx_contracts::{PartId, ResourceLimits};

    use super::{
        HeaderFooterKind, HeaderFooterType, LifecycleOp, NoteNumberFormat, NotePosition,
        NoteRestartRule, WatermarkSpec,
    };
    use crate::errors::StoreRejection;
    use crate::namespaces::{OPC_CONTENT_TYPES_NS, OPC_RELS_NS, RELS_NS, VML_NS, WML_NS};
    use crate::opc::{
        CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_HEADER, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS,
        CONTENT_TYPE_STYLES, CONTENT_TYPE_THEME, REL_TYPE_HEADER, REL_TYPE_HYPERLINK,
        REL_TYPE_IMAGE, REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_SETTINGS, REL_TYPE_STYLES,
        REL_TYPE_THEME, TargetMode, write_zip_deterministic,
    };
    use crate::ops::TreeDocOp;
    use crate::oracle::{canonical_ooxml_fingerprint, diff_semantic_digests, semantic_digest};
    use crate::package::OoxmlPackage;
    use crate::package_edit::settings_part_id;
    use crate::revision_view::DocumentProtectionEdit;
    use crate::store::{NoteKind, StoryScope, TransactionOptions, TreePackageStore};
    use crate::tree::OoxmlNode;

    fn two_section_pkg(sec1_unprotected: bool, forms_enforced: bool) -> OoxmlPackage {
        let ct = format!(
            r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/></Types>"#
        );
        let root_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
        );
        let doc_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/></Relationships>"#
        );
        let styles = format!(
            r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style></w:styles>"#
        );
        let prot = if forms_enforced {
            r#"<w:documentProtection w:edit="forms" w:enforcement="1"/>"#
        } else {
            ""
        };
        let settings = format!(r#"<w:settings xmlns:w="{WML_NS}">{prot}</w:settings>"#);
        let form_prot = if sec1_unprotected {
            r#"<w:formProt w:val="0"/>"#
        } else {
            ""
        };
        let doc = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p><w:r><w:t>Sec0</w:t></w:r></w:p>
                <w:p><w:pPr><w:sectPr/></w:pPr></w:p>
                <w:p><w:r><w:t>Sec1</w:t></w:r></w:p>
                <w:sectPr>{form_prot}</w:sectPr>
            </w:body></w:document>"#
        );
        let bytes = write_zip_deterministic(&[
            ("[Content_Types].xml".to_owned(), ct.as_bytes()),
            ("_rels/.rels".to_owned(), root_rels.as_bytes()),
            (
                "word/_rels/document.xml.rels".to_owned(),
                doc_rels.as_bytes(),
            ),
            ("word/document.xml".to_owned(), doc.as_bytes()),
            ("word/styles.xml".to_owned(), styles.as_bytes()),
            ("word/settings.xml".to_owned(), settings.as_bytes()),
        ])
        .expect("zip");
        OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT)
            .expect("open")
            .0
    }

    #[test]
    fn unlink_link_previous_undo_history_and_picture_watermark_gc() {
        let mut store = TreePackageStore::new(two_section_pkg(false, false));

        store
            .apply_lifecycle_op(
                &LifecycleOp::CreateHeaderFooter {
                    section_index: 0,
                    kind: HeaderFooterKind::Header,
                    hf_type: HeaderFooterType::Default,
                },
                TransactionOptions::interactive(),
            )
            .expect("create sec0 header");

        store
            .apply_lifecycle_op(
                &LifecycleOp::UnlinkFromPrevious {
                    section_index: 1,
                    kind: HeaderFooterKind::Header,
                    hf_type: HeaderFooterType::Default,
                },
                TransactionOptions::interactive(),
            )
            .expect("unlink sec1 header");

        let main_id = store.package().main_part_id().clone();
        let header_rels: Vec<_> = store
            .package()
            .relationships()
            .for_owner(Some(&main_id))
            .iter()
            .filter(|r| r.rel_type == REL_TYPE_HEADER)
            .map(|r| r.id.clone())
            .collect();
        assert_eq!(header_rels.len(), 2);

        let sec1_scope = StoryScope::HeaderFooter {
            rel_id: header_rels[1].clone(),
        };
        let sec1_p0 = store
            .story_store(sec1_scope.clone())
            .unwrap()
            .index()
            .paragraphs()[0];
        store
            .transact_story(
                sec1_scope.clone(),
                [TreeDocOp::InsertText {
                    paragraph_id: sec1_p0,
                    offset: 0,
                    text: "Sec1Hdr".to_owned(),
                }],
                TransactionOptions::interactive(),
            )
            .expect("edit unlinked header");

        // Link back to previous: deletes sec1 header part & rel cleanly.
        let hdr2_part = PartId::new("word/header2.xml").unwrap();
        store
            .apply_lifecycle_op(
                &LifecycleOp::LinkToPrevious {
                    section_index: 1,
                    kind: HeaderFooterKind::Header,
                    hf_type: HeaderFooterType::Default,
                },
                TransactionOptions::interactive(),
            )
            .expect("link sec1 header back to previous");
        assert!(store.package().part(&hdr2_part).is_none());
        assert!(store.open_story(&sec1_scope).is_none());

        // Multi-step Undo across deleted story store restores header2 AND lets Story undo pop "Sec1Hdr"!
        assert!(store.undo().is_some());
        assert!(store.package().part(&hdr2_part).is_some());
        assert!(store.undo().is_some());
        assert!(store.redo().is_some());
        assert!(store.redo().is_some());
        assert!(store.package().part(&hdr2_part).is_none());

        // Set picture watermark on section 0, then replace with None to verify media GC.
        let tiny_png: Vec<u8> = vec![
            0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, b'I', b'H',
            b'D', b'R',
        ];
        // Out-of-bounds scale_pct must reject cleanly.
        assert!(matches!(
            store.apply_lifecycle_op(
                &LifecycleOp::SetWatermark {
                    spec: WatermarkSpec::Picture {
                        image_bytes: tiny_png.clone(),
                        content_type: "image/png".to_owned(),
                        washout: true,
                        scale_pct: Some(5),
                    },
                    section_index: Some(0),
                },
                TransactionOptions::interactive(),
            ),
            Err(StoreRejection::InvalidArgs(_))
        ));

        store
            .apply_lifecycle_op(
                &LifecycleOp::SetWatermark {
                    spec: WatermarkSpec::Picture {
                        image_bytes: tiny_png,
                        content_type: "image/png".to_owned(),
                        washout: true,
                        scale_pct: Some(50),
                    },
                    section_index: Some(0),
                },
                TransactionOptions::interactive(),
            )
            .expect("set picture watermark");
        let media_part = PartId::new("word/media/image1.png").unwrap();
        let hdr1_part = PartId::new("word/header1.xml").unwrap();
        assert!(store.package().raw_part(&media_part).is_some());
        assert!(
            store
                .package()
                .relationships()
                .for_owner(Some(&hdr1_part))
                .iter()
                .any(|r| r.rel_type == REL_TYPE_IMAGE)
        );

        let saved_pic = store.snapshot().to_bytes().expect("save pic watermark");
        let (reopened_pic, warnings) =
            OoxmlPackage::from_bytes(&saved_pic, &ResourceLimits::DEFAULT).expect("reopen");
        assert!(warnings.is_empty());
        assert_eq!(
            canonical_ooxml_fingerprint(store.package().main_part()),
            canonical_ooxml_fingerprint(reopened_pic.main_part())
        );
        assert!(
            diff_semantic_digests(
                &semantic_digest(store.package()),
                &semantic_digest(&reopened_pic)
            )
            .is_empty()
        );

        // Clear watermark -> GCs orphaned media part and image rel.
        store
            .apply_lifecycle_op(
                &LifecycleOp::SetWatermark {
                    spec: WatermarkSpec::None,
                    section_index: Some(0),
                },
                TransactionOptions::interactive(),
            )
            .expect("clear watermark");
        assert!(store.package().raw_part(&media_part).is_none());
        assert!(
            store
                .package()
                .relationships()
                .for_owner(Some(&hdr1_part))
                .iter()
                .all(|r| r.rel_type != REL_TYPE_IMAGE)
        );
    }

    #[test]
    fn forms_protection_and_note_properties_work_across_sections_and_settings() {
        let mut store = TreePackageStore::new(two_section_pkg(true, true));
        let sec0_p = store.body().index().paragraphs()[0];
        let sec1_p = store.body().index().paragraphs()[2];

        // Protected section 0 blocks Table/Hyperlink/Bookmark ops AND package lifecycle ops.
        assert_eq!(
            store.transact_story(
                StoryScope::Body,
                [TreeDocOp::InsertTable {
                    anchor_block_id: sec0_p,
                    insert_after: true,
                    rows: 2,
                    cols: 2,
                    column_widths_twips: None,
                    style_id: None,
                }],
                TransactionOptions::interactive(),
            ),
            Err(StoreRejection::DocumentProtected)
        );
        assert_eq!(
            store.transact_story(
                StoryScope::Body,
                [TreeDocOp::InsertHyperlink {
                    paragraph_id: sec0_p,
                    start: 0,
                    end: 4,
                    url: Some("https://example.com".to_owned()),
                    anchor: None,
                    tooltip: None,
                }],
                TransactionOptions::interactive(),
            ),
            Err(StoreRejection::DocumentProtected)
        );
        assert_eq!(
            store.transact_story(
                StoryScope::Body,
                [TreeDocOp::InsertBookmark {
                    paragraph_id: sec0_p,
                    start: 0,
                    end: 4,
                    name: "BlockedMark".to_owned(),
                }],
                TransactionOptions::interactive(),
            ),
            Err(StoreRejection::DocumentProtected)
        );
        assert_eq!(
            store.apply_lifecycle_op(
                &LifecycleOp::CreateHeaderFooter {
                    section_index: 0,
                    kind: HeaderFooterKind::Header,
                    hf_type: HeaderFooterType::Default,
                },
                TransactionOptions::interactive(),
            ),
            Err(StoreRejection::DocumentProtected)
        );

        // Unprotected section 1 (<w:formProt w:val="0"/>) allows table, link, and bookmark ops.
        store
            .transact_story(
                StoryScope::Body,
                [
                    TreeDocOp::InsertBookmark {
                        paragraph_id: sec1_p,
                        start: 0,
                        end: 4,
                        name: "AllowedMark".to_owned(),
                    },
                    TreeDocOp::InsertHyperlink {
                        paragraph_id: sec1_p,
                        start: 0,
                        end: 4,
                        url: Some("https://allowed.example".to_owned()),
                        anchor: None,
                        tooltip: None,
                    },
                    TreeDocOp::InsertTable {
                        anchor_block_id: sec1_p,
                        insert_after: true,
                        rows: 2,
                        cols: 2,
                        column_widths_twips: None,
                        style_id: None,
                    },
                ],
                TransactionOptions::interactive(),
            )
            .expect("unprotected forms section permits edits");

        // Unprotect document even while enforced, then verify section-level and settings-level SetNoteProperties.
        store
            .apply_lifecycle_op(
                &LifecycleOp::SetDocumentProtection {
                    edit: DocumentProtectionEdit::None,
                    enforced: false,
                    formatting_restrictions: None,
                },
                TransactionOptions::interactive(),
            )
            .expect("unprotect");

        store
            .apply_lifecycle_op(
                &LifecycleOp::SetNoteProperties {
                    note_kind: NoteKind::Footnote,
                    section_index: Some(0),
                    position: Some(NotePosition::BeneathText),
                    number_format: Some(NoteNumberFormat::LowerLetter),
                    start_at: Some(2),
                    restart: Some(NoteRestartRule::EachPage),
                },
                TransactionOptions::interactive(),
            )
            .expect("set section footnotePr");
        store
            .apply_lifecycle_op(
                &LifecycleOp::SetNoteProperties {
                    note_kind: NoteKind::Footnote,
                    section_index: None,
                    position: Some(NotePosition::PageBottom),
                    number_format: Some(NoteNumberFormat::Decimal),
                    start_at: Some(1),
                    restart: Some(NoteRestartRule::Continuous),
                },
                TransactionOptions::interactive(),
            )
            .expect("set settings footnotePr");

        let sid = settings_part_id(store.package()).unwrap();
        assert!(
            store
                .package()
                .part(&sid)
                .unwrap()
                .root
                .children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .any(|e| e.is_wml("footnotePr"))
        );

        let saved = store.snapshot().to_bytes().expect("save");
        let (reopened, warnings) =
            OoxmlPackage::from_bytes(&saved, &ResourceLimits::DEFAULT).expect("reopen");
        assert!(warnings.is_empty());
        assert_eq!(
            canonical_ooxml_fingerprint(store.package().main_part()),
            canonical_ooxml_fingerprint(reopened.main_part())
        );
        assert!(
            diff_semantic_digests(
                &semantic_digest(store.package()),
                &semantic_digest(&reopened)
            )
            .is_empty()
        );
    }

    #[test]
    fn unlink_from_previous_preserves_non_contiguous_and_custom_rel_ids() {
        let ct = format!(
            r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Default Extension="png" ContentType="image/png"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/><Override PartName="/word/header1.xml" ContentType="{CONTENT_TYPE_HEADER}"/></Types>"#
        );
        let root_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
        );
        let doc_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/><Relationship Id="rId3" Type="{REL_TYPE_HEADER}" Target="header1.xml"/></Relationships>"#
        );
        let hdr_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId2" Type="{REL_TYPE_IMAGE}" Target="media/image1.png"/><Relationship Id="rIdImg1" Type="{REL_TYPE_HYPERLINK}" Target="https://custom-rid.example" TargetMode="External"/></Relationships>"#
        );
        let styles = format!(
            r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style></w:styles>"#
        );
        let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
        let hdr1_xml = format!(
            r#"<w:hdr xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}" xmlns:v="{VML_NS}"><w:p><w:r><w:pict><v:shape id="LogoShape" style="width:10pt;height:10pt"><v:imagedata r:id="rId2"/></v:shape></w:pict></w:r><w:hyperlink r:id="rIdImg1"><w:r><w:t>Site</w:t></w:r></w:hyperlink></w:p></w:hdr>"#
        );
        let doc_xml = format!(
            r#"<w:document xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}"><w:body>
                <w:p><w:r><w:t>Sec0</w:t></w:r></w:p>
                <w:p><w:pPr><w:sectPr><w:headerReference w:type="default" r:id="rId3"/></w:sectPr></w:pPr></w:p>
                <w:p><w:r><w:t>Sec1</w:t></w:r></w:p>
                <w:sectPr/>
            </w:body></w:document>"#
        );
        let tiny_png: Vec<u8> = vec![
            0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, b'I', b'H',
            b'D', b'R',
        ];
        let bytes = write_zip_deterministic(&[
            ("[Content_Types].xml".to_owned(), ct.as_bytes()),
            ("_rels/.rels".to_owned(), root_rels.as_bytes()),
            (
                "word/_rels/document.xml.rels".to_owned(),
                doc_rels.as_bytes(),
            ),
            (
                "word/_rels/header1.xml.rels".to_owned(),
                hdr_rels.as_bytes(),
            ),
            ("word/document.xml".to_owned(), doc_xml.as_bytes()),
            ("word/styles.xml".to_owned(), styles.as_bytes()),
            ("word/settings.xml".to_owned(), settings.as_bytes()),
            ("word/header1.xml".to_owned(), hdr1_xml.as_bytes()),
            ("word/media/image1.png".to_owned(), &tiny_png),
        ])
        .expect("zip");
        let (pkg, _) = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).expect("open");
        let mut store = TreePackageStore::new(pkg);

        store
            .apply_lifecycle_op(
                &LifecycleOp::UnlinkFromPrevious {
                    section_index: 1,
                    kind: HeaderFooterKind::Header,
                    hf_type: HeaderFooterType::Default,
                },
                TransactionOptions::interactive(),
            )
            .expect("unlink header with non-contiguous/custom rIds");

        let hdr2_id = PartId::new("word/header2.xml").unwrap();
        let hdr2_rels = store.package().relationships().for_owner(Some(&hdr2_id));
        let rel_img = hdr2_rels
            .iter()
            .find(|r| r.id == "rId2")
            .expect("rId2 must be preserved");
        assert_eq!(rel_img.rel_type, REL_TYPE_IMAGE);
        assert_eq!(
            rel_img.resolved_target.as_ref().map(PartId::as_str),
            Some("word/media/image1.png")
        );

        let rel_link = hdr2_rels
            .iter()
            .find(|r| r.id == "rIdImg1")
            .expect("rIdImg1 must be preserved");
        assert_eq!(rel_link.rel_type, REL_TYPE_HYPERLINK);
        assert_eq!(rel_link.raw_target, "https://custom-rid.example");
        assert_eq!(rel_link.target_mode, TargetMode::External);

        // Verify a new hyperlink inserted in the unlinked header allocates a fresh non-colliding rId.
        let hdr2_scope = StoryScope::HeaderFooter {
            rel_id: store
                .package()
                .relationships()
                .for_owner(Some(store.package().main_part_id()))
                .iter()
                .find(|r| r.raw_target == "header2.xml")
                .unwrap()
                .id
                .clone(),
        };
        let hdr2_p0 = store
            .story_store(hdr2_scope.clone())
            .unwrap()
            .index()
            .paragraphs()[0];
        store
            .transact_story(
                hdr2_scope,
                [
                    TreeDocOp::InsertText {
                        paragraph_id: hdr2_p0,
                        offset: 4,
                        text: " More".to_owned(),
                    },
                    TreeDocOp::InsertHyperlink {
                        paragraph_id: hdr2_p0,
                        start: 5,
                        end: 9,
                        url: Some("https://extra.example".to_owned()),
                        anchor: None,
                        tooltip: None,
                    },
                ],
                TransactionOptions::interactive(),
            )
            .expect("add non-colliding hyperlink in unlinked header");

        let saved = store.snapshot().to_bytes().expect("save");
        let (reopened, warnings) =
            OoxmlPackage::from_bytes(&saved, &ResourceLimits::DEFAULT).expect("reopen");
        assert!(warnings.is_empty());
        assert_eq!(
            canonical_ooxml_fingerprint(store.package().main_part()),
            canonical_ooxml_fingerprint(reopened.main_part())
        );
        assert!(
            diff_semantic_digests(
                &semantic_digest(store.package()),
                &semantic_digest(&reopened)
            )
            .is_empty()
        );
    }

    #[test]
    fn apply_theme_updates_theme1_xml_preserving_unknown_nodes_and_undoes() {
        let mut store = TreePackageStore::new(OoxmlPackage::new_blank());
        let colors = super::ThemeColorSchemeSpec {
            name: "Facet".to_owned(),
            dk1: "000000".to_owned(),
            lt1: "FFFFFF".to_owned(),
            dk2: "2C3C43".to_owned(),
            lt2: "ECECEC".to_owned(),
            accent1: "90C226".to_owned(),
            accent2: "54A021".to_owned(),
            accent3: "E6B91E".to_owned(),
            accent4: "E76618".to_owned(),
            accent5: "C42F1A".to_owned(),
            accent6: "918655".to_owned(),
            hlink: "99CA3C".to_owned(),
            fol_hlink: "B9D181".to_owned(),
        };
        let fonts = super::ThemeFontSchemeSpec {
            name: "Facet".to_owned(),
            major_latin: "Trebuchet MS".to_owned(),
            minor_latin: "Trebuchet MS".to_owned(),
            major_east_asia: None,
            minor_east_asia: None,
            major_cs: None,
            minor_cs: None,
        };
        store
            .apply_lifecycle_op(
                &LifecycleOp::ApplyTheme {
                    name: Some("Facet".to_owned()),
                    colors: Some(Box::new(colors)),
                    fonts: Some(Box::new(fonts)),
                },
                TransactionOptions::interactive(),
            )
            .expect("apply theme on blank package");
        crate::package_edit::validate_package_invariants(store.package())
            .expect("package invariants valid after theme creation");
        let theme_id = PartId::new("word/theme/theme1.xml").unwrap();
        assert!(store.package().part(&theme_id).is_some());
        assert!(store.undo().is_some());
        assert!(store.package().part(&theme_id).is_none());
        assert!(store.redo().is_some());
        assert!(store.package().part(&theme_id).is_some());
    }

    fn build_rich_existing_theme_store() -> TreePackageStore {
        let a_ns = crate::namespaces::DRAWINGML_NS;
        let ct_xml = format!(
            r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/theme/theme1.xml" ContentType="{CONTENT_TYPE_THEME}"/></Types>"#
        );
        let root_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
        );
        let doc_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rIdTheme" Type="{REL_TYPE_THEME}" Target="theme/theme1.xml"/></Relationships>"#
        );
        let doc_xml =
            format!(r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p/></w:body></w:document>"#);
        let custom_theme_xml = format!(
            r#"<a:theme xmlns:a="{a_ns}" name="Existing">
  <a:themeElements>
    <a:clrScheme name="ExistingClr">
      <a:dk1><a:sysClr val="windowText" lastClr="000000"/></a:dk1>
      <a:lt1><a:sysClr val="window" lastClr="FFFFFF"/></a:lt1>
      <a:dk2><a:srgbClr val="111111"/></a:dk2>
      <a:lt2><a:srgbClr val="EEEEEE"/></a:lt2>
      <a:accent1><a:srgbClr val="123456"/></a:accent1>
      <a:accent2><a:srgbClr val="234567"/></a:accent2>
      <a:accent3><a:srgbClr val="345678"/></a:accent3>
      <a:accent4><a:srgbClr val="456789"/></a:accent4>
      <a:accent5><a:srgbClr val="56789A"/></a:accent5>
      <a:accent6><a:srgbClr val="6789AB"/></a:accent6>
      <a:hlink><a:srgbClr val="0000FF"/></a:hlink>
      <a:folHlink><a:srgbClr val="800080"/></a:folHlink>
      <a:extLst><a:ext uri="{{11111111-1111-1111-1111-111111111111}}"/></a:extLst>
    </a:clrScheme>
    <a:fontScheme name="ExistingFont">
      <a:majorFont>
        <a:latin typeface="Calibri Light"/>
        <a:ea typeface=""/>
        <a:cs typeface=""/>
        <a:font script="Jpan" typeface="Yu Gothic"/>
      </a:majorFont>
      <a:minorFont>
        <a:latin typeface="Calibri"/>
        <a:ea typeface=""/>
        <a:cs typeface=""/>
      </a:minorFont>
    </a:fontScheme>
    <a:fmtScheme name="KeepFmt"><a:fillStyleLst><a:noFill/></a:fillStyleLst><a:lnStyleLst/><a:effectStyleLst/><a:bgFillStyleLst/></a:fmtScheme>
  </a:themeElements>
  <a:objectDefaults/>
  <a:extraClrSchemeLst><a:extraClrScheme><a:clrScheme name="Alt"/></a:extraClrScheme></a:extraClrSchemeLst>
  <a:extLst><a:ext uri="{{22222222-2222-2222-2222-222222222222}}"/></a:extLst>
</a:theme>"#
        );
        let zip_bytes = write_zip_deterministic(&[
            ("[Content_Types].xml".to_owned(), ct_xml.as_bytes()),
            ("_rels/.rels".to_owned(), root_rels.as_bytes()),
            (
                "word/_rels/document.xml.rels".to_owned(),
                doc_rels.as_bytes(),
            ),
            ("word/document.xml".to_owned(), doc_xml.as_bytes()),
            (
                "word/theme/theme1.xml".to_owned(),
                custom_theme_xml.as_bytes(),
            ),
        ])
        .unwrap();
        let (pkg, _) = OoxmlPackage::from_bytes(&zip_bytes, &ResourceLimits::DEFAULT).unwrap();
        TreePackageStore::new(pkg)
    }

    #[test]
    fn apply_theme_preserves_unknown_xml_nodes_and_rejects_invalid_inputs() {
        let theme_id = PartId::new("word/theme/theme1.xml").unwrap();
        let mut rich_store = build_rich_existing_theme_store();

        let ion_colors = super::ThemeColorSchemeSpec {
            name: "Ion".to_owned(),
            dk1: "000000".to_owned(),
            lt1: "FFFFFF".to_owned(),
            dk2: "3B3838".to_owned(),
            lt2: "E7E6E6".to_owned(),
            accent1: "b01513".to_owned(),
            accent2: "EA6312".to_owned(),
            accent3: "E6B729".to_owned(),
            accent4: "6AAC90".to_owned(),
            accent5: "54849A".to_owned(),
            accent6: "9E5E9B".to_owned(),
            hlink: "58C1BA".to_owned(),
            fol_hlink: "90A8B1".to_owned(),
        };
        rich_store
            .apply_lifecycle_op(
                &LifecycleOp::ApplyTheme {
                    name: None,
                    colors: Some(Box::new(ion_colors.clone())),
                    fonts: None,
                },
                TransactionOptions::interactive(),
            )
            .expect("colors-only apply");
        let serialized_after_clr = String::from_utf8(
            crate::serialize_ooxml_part(rich_store.package().part(&theme_id).unwrap()).unwrap(),
        )
        .unwrap();
        assert!(serialized_after_clr.contains(r#"name="Existing""#));
        assert!(serialized_after_clr.contains(r#"val="B01513""#));
        assert!(serialized_after_clr.contains(r#"<a:fontScheme name="ExistingFont">"#));
        assert!(serialized_after_clr.contains(r#"<a:fmtScheme name="KeepFmt">"#));
        assert!(serialized_after_clr.contains(r#"<a:objectDefaults/>"#));
        assert!(serialized_after_clr.contains(r#"<a:extraClrSchemeLst>"#));
        assert!(serialized_after_clr.contains(r#"<a:extLst>"#));
        assert!(serialized_after_clr.contains(r#"script="Jpan""#));

        rich_store
            .apply_lifecycle_op(
                &LifecycleOp::ApplyTheme {
                    name: None,
                    colors: None,
                    fonts: Some(Box::new(super::ThemeFontSchemeSpec {
                        name: "Organic".to_owned(),
                        major_latin: "Garamond".to_owned(),
                        minor_latin: "Garamond".to_owned(),
                        major_east_asia: None,
                        minor_east_asia: None,
                        major_cs: None,
                        minor_cs: None,
                    })),
                },
                TransactionOptions::interactive(),
            )
            .expect("fonts-only apply");
        let serialized_after_font = String::from_utf8(
            crate::serialize_ooxml_part(rich_store.package().part(&theme_id).unwrap()).unwrap(),
        )
        .unwrap();
        assert!(serialized_after_font.contains(r#"<a:clrScheme name="Ion">"#));
        assert!(serialized_after_font.contains(r#"<a:fontScheme name="Organic">"#));
        assert!(serialized_after_font.contains(r#"typeface="Garamond""#));
        assert!(serialized_after_font.contains(r#"script="Jpan""#));
        assert!(serialized_after_font.contains(r#"<a:fmtScheme name="KeepFmt">"#));

        let saved = rich_store.snapshot().to_bytes().expect("save");
        let (reopened, warnings) =
            OoxmlPackage::from_bytes(&saved, &ResourceLimits::DEFAULT).expect("reopen");
        assert!(warnings.is_empty());
        crate::package_edit::validate_package_invariants(&reopened).expect("reopened valid");
        assert!(
            diff_semantic_digests(
                &semantic_digest(rich_store.package()),
                &semantic_digest(&reopened)
            )
            .is_empty()
        );

        assert!(matches!(
            rich_store.apply_lifecycle_op(
                &LifecycleOp::ApplyTheme {
                    name: None,
                    colors: None,
                    fonts: None,
                },
                TransactionOptions::interactive(),
            ),
            Err(StoreRejection::InvalidArgs(_))
        ));
        let mut bad_colors = ion_colors;
        bad_colors.accent1 = "GGGGGG".to_owned();
        assert!(matches!(
            rich_store.apply_lifecycle_op(
                &LifecycleOp::ApplyTheme {
                    name: None,
                    colors: Some(Box::new(bad_colors)),
                    fonts: None,
                },
                TransactionOptions::interactive(),
            ),
            Err(StoreRejection::InvalidArgs(_))
        ));
        assert!(matches!(
            rich_store.apply_lifecycle_op(
                &LifecycleOp::ApplyTheme {
                    name: None,
                    colors: None,
                    fonts: Some(Box::new(super::ThemeFontSchemeSpec {
                        name: "Bad".to_owned(),
                        major_latin: " ".to_owned(),
                        minor_latin: "Calibri".to_owned(),
                        major_east_asia: None,
                        minor_east_asia: None,
                        major_cs: None,
                        minor_cs: None,
                    })),
                },
                TransactionOptions::interactive(),
            ),
            Err(StoreRejection::InvalidArgs(_))
        ));
        rich_store
            .apply_lifecycle_op(
                &LifecycleOp::SetDocumentProtection {
                    edit: crate::revision_view::DocumentProtectionEdit::ReadOnly,
                    enforced: true,
                    formatting_restrictions: None,
                },
                TransactionOptions::interactive(),
            )
            .unwrap();
        assert!(matches!(
            rich_store.apply_lifecycle_op(
                &LifecycleOp::ApplyTheme {
                    name: Some("Blocked".to_owned()),
                    colors: None,
                    fonts: None,
                },
                TransactionOptions::interactive(),
            ),
            Err(StoreRejection::DocumentProtected)
        ));
    }

    #[test]
    fn mirror_margins_and_page_background_lifecycle_ops() {
        let pkg = two_section_pkg(false, false);
        let mut store = TreePackageStore::new(pkg);

        // Clearing when absent is a valid no-op.
        store
            .apply_lifecycle_op(
                &LifecycleOp::SetPageBackground { color_hex: None },
                TransactionOptions::interactive(),
            )
            .expect("clear when absent");
        store
            .apply_lifecycle_op(
                &LifecycleOp::SetMirrorMargins(false),
                TransactionOptions::interactive(),
            )
            .expect("clear mirrorMargins when absent");

        // Setting mirror margins & background updates settings + document.xml cleanly.
        store
            .apply_lifecycle_op(
                &LifecycleOp::SetMirrorMargins(true),
                TransactionOptions::interactive(),
            )
            .expect("set mirror margins");
        store
            .apply_lifecycle_op(
                &LifecycleOp::SetPageBackground {
                    color_hex: Some("aabbcc".to_owned()),
                },
                TransactionOptions::interactive(),
            )
            .expect("set background");

        let main_part = store.package().main_part();
        let bg = main_part
            .root
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.is_wml("background"))
            .expect("w:background");
        assert_eq!(bg.wml_attr("color"), Some("AABBCC"));
        let settings_part = store
            .package()
            .part(&settings_part_id(store.package()).expect("settings id"))
            .expect("settings part");
        assert!(
            settings_part
                .root
                .children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .any(|e| e.is_wml("mirrorMargins"))
        );
        assert!(
            settings_part
                .root
                .children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .any(|e| e.is_wml("displayBackgroundShape"))
        );

        // Clearing removes both w:background and w:displayBackgroundShape, plus mirrorMargins.
        store
            .apply_lifecycle_op(
                &LifecycleOp::SetPageBackground { color_hex: None },
                TransactionOptions::interactive(),
            )
            .expect("clear background");
        store
            .apply_lifecycle_op(
                &LifecycleOp::SetMirrorMargins(false),
                TransactionOptions::interactive(),
            )
            .expect("clear mirror margins");
        assert!(
            !store
                .package()
                .main_part()
                .root
                .children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .any(|e| e.is_wml("background"))
        );
        let settings_after = store
            .package()
            .part(&settings_part_id(store.package()).expect("settings id"))
            .expect("settings part");
        assert!(
            !settings_after
                .root
                .children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .any(|e| e.is_wml("displayBackgroundShape") || e.is_wml("mirrorMargins"))
        );

        // Accepts #RGB/#RRGGBB shorthand (Issue 11) and rejects invalid hex on read-only or bad tokens.
        for bad in ["", "GGGGGG", "12345", "#12345G"] {
            assert!(matches!(
                store.apply_lifecycle_op(
                    &LifecycleOp::SetPageBackground {
                        color_hex: Some(bad.to_owned()),
                    },
                    TransactionOptions::interactive(),
                ),
                Err(StoreRejection::InvalidArgs(_))
            ));
        }
        store
            .apply_lifecycle_op(
                &LifecycleOp::SetDocumentProtection {
                    edit: crate::revision_view::DocumentProtectionEdit::ReadOnly,
                    enforced: true,
                    formatting_restrictions: None,
                },
                TransactionOptions::interactive(),
            )
            .unwrap();
        assert!(matches!(
            store.apply_lifecycle_op(
                &LifecycleOp::SetMirrorMargins(true),
                TransactionOptions::interactive(),
            ),
            Err(StoreRejection::DocumentProtected)
        ));
    }

    #[test]
    fn core_properties_and_drawing_decorative_roundtrip_and_undo() {
        use rocx_contracts::{DocumentCoreProperties, MAX_CORE_PROP_BYTES};

        // 1. Blank package starts with empty core properties; SetCoreProperties creates docProps/core.xml + rel + content type.
        let mut store = TreePackageStore::new(OoxmlPackage::new_blank());
        assert_eq!(
            crate::read_core_properties(store.package()),
            DocumentCoreProperties::default()
        );
        let initial_props = DocumentCoreProperties {
            title: Some("Annual Plan".to_owned()),
            subject: Some("Strategy".to_owned()),
            creator: Some("Ada Lovelace".to_owned()),
            keywords: Some("plan, 2026".to_owned()),
            description: Some("Executive overview".to_owned()),
            category: Some("Planning".to_owned()),
            last_modified_by: Some("Grace Hopper".to_owned()),
            created: Some("2026-11-25T10:00:00Z".to_owned()),
            modified: Some("2026-11-25T11:00:00Z".to_owned()),
        };
        store
            .apply_lifecycle_op(
                &LifecycleOp::SetCoreProperties(initial_props.clone()),
                TransactionOptions::interactive(),
            )
            .expect("SetCoreProperties must succeed");
        store.package().validate_invariants().unwrap();
        assert_eq!(crate::read_core_properties(store.package()), initial_props);

        // Round-trip through ZIP serialization/deserialization.
        let zip_bytes = store.package().to_bytes().expect("serialize docx");
        let (reopened, _warnings) =
            OoxmlPackage::from_bytes(&zip_bytes, &ResourceLimits::DEFAULT).expect("reopen docx");
        assert_eq!(crate::read_core_properties(&reopened), initial_props);

        // Rejects invalid XML control characters and > 4 KiB values atomically.
        for bad in [
            DocumentCoreProperties {
                title: Some("Bad\u{0000}Title".to_owned()),
                ..Default::default()
            },
            DocumentCoreProperties {
                description: Some("A".repeat(MAX_CORE_PROP_BYTES + 1)),
                ..Default::default()
            },
        ] {
            assert!(matches!(
                store.apply_lifecycle_op(
                    &LifecycleOp::SetCoreProperties(bad),
                    TransactionOptions::interactive(),
                ),
                Err(StoreRejection::InvalidArgs(_))
            ));
        }
        assert_eq!(crate::read_core_properties(store.package()), initial_props);

        // Undo/redo restores prior absence/presence atomically.
        store.undo().expect("undo SetCoreProperties");
        store.package().validate_invariants().unwrap();
        assert_eq!(
            crate::read_core_properties(store.package()),
            DocumentCoreProperties::default()
        );
        store.redo().expect("redo SetCoreProperties");
        store.package().validate_invariants().unwrap();
        assert_eq!(crate::read_core_properties(store.package()), initial_props);

        // 2. Existing docProps/core.xml unknown elements are preserved & docProps/app.xml is summarized.
        let ct_with_props = format!(
            r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/><Override PartName="/docProps/core.xml" ContentType="{}"/><Override PartName="/docProps/app.xml" ContentType="{}"/></Types>"#,
            crate::CONTENT_TYPE_CORE_PROPERTIES,
            crate::CONTENT_TYPE_EXTENDED_PROPERTIES,
        );
        let root_rels_with_props = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/><Relationship Id="rId2" Type="{}" Target="docProps/core.xml"/><Relationship Id="rId3" Type="{}" Target="docProps/app.xml"/></Relationships>"#,
            crate::REL_TYPE_CORE_PROPERTIES,
            crate::REL_TYPE_EXTENDED_PROPERTIES,
        );
        let doc_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/></Relationships>"#
        );
        let core_xml = format!(
            r#"<cp:coreProperties xmlns:cp="{}" xmlns:dc="{}" xmlns:dcterms="{}" xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance"><dc:title>Old Title</dc:title><cp:revision>7</cp:revision><cp:contentStatus>Draft</cp:contentStatus></cp:coreProperties>"#,
            crate::CP_NS,
            crate::DC_NS,
            crate::DCTERMS_NS,
        );
        let app_xml = format!(
            r#"<Properties xmlns="{}"><Application>RocxTest</Application><AppVersion>15.0</AppVersion><Pages>3</Pages><Words>420</Words><Paragraphs>12</Paragraphs></Properties>"#,
            crate::APP_PROPS_NS,
        );
        let doc_xml = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p><w:r><w:t>Hello</w:t></w:r></w:p><w:sectPr/></w:body></w:document>"#
        );
        let styles_xml = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
        let settings_xml = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
        let zip_props = write_zip_deterministic(&[
            ("[Content_Types].xml".to_owned(), ct_with_props.as_bytes()),
            ("_rels/.rels".to_owned(), root_rels_with_props.as_bytes()),
            (
                "word/_rels/document.xml.rels".to_owned(),
                doc_rels.as_bytes(),
            ),
            ("word/document.xml".to_owned(), doc_xml.as_bytes()),
            ("word/styles.xml".to_owned(), styles_xml.as_bytes()),
            ("word/settings.xml".to_owned(), settings_xml.as_bytes()),
            ("docProps/core.xml".to_owned(), core_xml.as_bytes()),
            ("docProps/app.xml".to_owned(), app_xml.as_bytes()),
        ])
        .unwrap();
        let (props_pkg, _) =
            OoxmlPackage::from_bytes(&zip_props, &ResourceLimits::DEFAULT).unwrap();
        let app_summary = crate::read_app_properties_summary(&props_pkg);
        assert_eq!(app_summary.application.as_deref(), Some("RocxTest"));
        assert_eq!(app_summary.pages, Some(3));
        assert_eq!(app_summary.words, Some(420));
        assert_eq!(app_summary.paragraphs, Some(12));

        let mut props_store = TreePackageStore::new(props_pkg);
        props_store
            .apply_lifecycle_op(
                &LifecycleOp::SetCoreProperties(DocumentCoreProperties {
                    title: Some("New Title".to_owned()),
                    creator: Some("Author".to_owned()),
                    ..Default::default()
                }),
                TransactionOptions::interactive(),
            )
            .unwrap();
        let core_part = props_store
            .package()
            .part(&PartId::new("docProps/core.xml").unwrap())
            .unwrap();
        let core_serialized = crate::serialize_ooxml_part(core_part).unwrap();
        let core_str = String::from_utf8(core_serialized).unwrap();
        assert!(core_str.contains("New Title"));
        assert!(core_str.contains("revision>7<"));
        assert!(core_str.contains("contentStatus>Draft<"));

        // 3. Drawing decorative flag round-trip & undo.
        let p0 = store.body().index().paragraphs()[0];
        let png = [
            0x89u8, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48,
            0x44, 0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00,
            0x00, 0x1F, 0x15, 0xC4, 0x89, 0x00, 0x00, 0x00, 0x0A, 0x49, 0x44, 0x41, 0x54, 0x78,
            0x9C, 0x63, 0x00, 0x01, 0x00, 0x00, 0x05, 0x00, 0x01, 0x0D, 0x0A, 0x2D, 0xB4, 0x00,
            0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
        ];
        let ins_change = store
            .transact_story(
                StoryScope::Body,
                [TreeDocOp::InsertDrawing {
                    paragraph_id: p0,
                    offset: 0,
                    width_emu: 914_400,
                    height_emu: 914_400,
                    content_type: "image/png".to_owned(),
                    bytes: png.to_vec(),
                    name: "Banner".to_owned(),
                    alt_text: Some("Banner".to_owned()),
                    anchor: None,
                }],
                TransactionOptions::interactive(),
            )
            .unwrap();
        let drawing_id = ins_change.created_nodes[0];
        let before_drawing =
            crate::ops::find_element_in_part(store.package().main_part(), drawing_id)
                .expect("drawing exists");
        assert!(!crate::read_drawing_decorative(before_drawing));

        store
            .transact_story(
                StoryScope::Body,
                [TreeDocOp::SetDrawingMetadata {
                    drawing_id,
                    name: None,
                    alt_text: None,
                    title: None,
                    hyperlink: None,
                    decorative: Some(true),
                }],
                TransactionOptions::interactive(),
            )
            .expect("set decorative true");
        let after_drawing =
            crate::ops::find_element_in_part(store.package().main_part(), drawing_id)
                .expect("drawing exists");
        assert!(crate::read_drawing_decorative(after_drawing));
        let doc_xml_str =
            String::from_utf8(crate::serialize_ooxml_part(store.package().main_part()).unwrap())
                .unwrap();
        assert_eq!(
            doc_xml_str
                .matches("{C183D7F6-B498-43B3-948B-1728B52AA6E4}")
                .count(),
            2
        );
        assert_eq!(doc_xml_str.matches("adec:decorative").count(), 2);

        // Reopen ZIP preserves decorative flag.
        let dec_bytes = store.package().to_bytes().unwrap();
        let (reopened_dec, _) =
            OoxmlPackage::from_bytes(&dec_bytes, &ResourceLimits::DEFAULT).unwrap();
        let reopened_idx = crate::PartIndex::build(reopened_dec.main_part());
        let reopened_drawing_id = reopened_idx.drawings()[0];
        let reopened_drawing =
            crate::ops::find_element_in_part(reopened_dec.main_part(), reopened_drawing_id)
                .unwrap();
        assert!(crate::read_drawing_decorative(reopened_drawing));

        // Undo / redo decorative flag cleanly.
        store.undo().expect("undo decorative");
        let undone_drawing =
            crate::ops::find_element_in_part(store.package().main_part(), drawing_id).unwrap();
        assert!(!crate::read_drawing_decorative(undone_drawing));
        store.redo().expect("redo decorative");
        let redone_drawing =
            crate::ops::find_element_in_part(store.package().main_part(), drawing_id).unwrap();
        assert!(crate::read_drawing_decorative(redone_drawing));

        // Some(false) clears cleanly.
        store
            .transact_story(
                StoryScope::Body,
                [TreeDocOp::SetDrawingMetadata {
                    drawing_id,
                    name: None,
                    alt_text: None,
                    title: None,
                    hyperlink: None,
                    decorative: Some(false),
                }],
                TransactionOptions::interactive(),
            )
            .expect("clear decorative");
        let cleared_drawing =
            crate::ops::find_element_in_part(store.package().main_part(), drawing_id).unwrap();
        assert!(!crate::read_drawing_decorative(cleared_drawing));
    }

    #[test]
    fn paragraph_composer_compat_setting_roundtrips_and_undoes() {
        use rocx_contracts::ParagraphComposerMode;

        let pkg = two_section_pkg(false, false);
        let mut store = TreePackageStore::new(pkg);
        assert_eq!(
            crate::read_paragraph_composer(store.package()),
            ParagraphComposerMode::Greedy
        );

        let chg = store
            .apply_lifecycle_op(
                &LifecycleOp::SetParagraphComposer(ParagraphComposerMode::MultiLine),
                TransactionOptions::interactive(),
            )
            .expect("set multiLine composer");
        assert_ne!(chg.from_revision, chg.to_revision);
        assert_eq!(
            crate::read_paragraph_composer(store.package()),
            ParagraphComposerMode::MultiLine
        );
        crate::validate_package_invariants(store.package()).expect("valid package invariants");

        let settings_id = settings_part_id(store.package()).expect("settings part exists");
        let settings_xml = String::from_utf8(
            crate::serialize_ooxml_part(store.package().part(&settings_id).unwrap()).unwrap(),
        )
        .unwrap();
        assert!(settings_xml.contains("w:compatSetting"));
        assert!(settings_xml.contains("rocxParagraphComposer"));
        assert!(settings_xml.contains(crate::ROCX_EXT_NS));
        assert!(settings_xml.contains("multiLine"));

        let saved = store.package().to_bytes().unwrap();
        let (reopened, _) = OoxmlPackage::from_bytes(&saved, &ResourceLimits::DEFAULT).unwrap();
        assert_eq!(
            crate::read_paragraph_composer(&reopened),
            ParagraphComposerMode::MultiLine
        );

        store.undo().expect("undo composer");
        assert_eq!(
            crate::read_paragraph_composer(store.package()),
            ParagraphComposerMode::Greedy
        );
        store.redo().expect("redo composer");
        assert_eq!(
            crate::read_paragraph_composer(store.package()),
            ParagraphComposerMode::MultiLine
        );

        store
            .apply_lifecycle_op(
                &LifecycleOp::SetParagraphComposer(ParagraphComposerMode::Greedy),
                TransactionOptions::interactive(),
            )
            .expect("set greedy composer");
        assert_eq!(
            crate::read_paragraph_composer(store.package()),
            ParagraphComposerMode::Greedy
        );
        crate::validate_package_invariants(store.package()).expect("valid greedy package");
    }

    #[test]
    fn multilevel_restart_and_style_id_redefinition_deduplicates_list_styles() {
        let pkg = two_section_pkg(false, false);
        let mut store = TreePackageStore::new(pkg);
        let mut paras = Vec::new();
        super::collect_paragraphs_in_order(&store.package().main_part().root, &mut paras);
        let p0 = paras[0].id;
        let p2 = paras[2].id;

        let mut spec1 = super::MultilevelListSpec::preset("legal").expect("legal preset");
        spec1.style_id = Some("NamedStyle".to_owned());
        spec1.name = Some("Named Style".to_owned());
        store
            .apply_lifecycle_op(
                &LifecycleOp::DefineMultilevelList {
                    spec: spec1,
                    apply_to_paragraphs: vec![p0, p2],
                    initial_level: 0,
                },
                TransactionOptions::interactive(),
            )
            .expect("define NamedStyle");

        // Restart p2 at 5 -> mints sibling <w:num> sharing abstractNumId.
        store
            .apply_lifecycle_op(
                &LifecycleOp::SetListNumberingValue {
                    paragraph_id: p2,
                    restart: true,
                    start_value: 5,
                },
                TransactionOptions::interactive(),
            )
            .expect("restart NamedStyle at 5");

        let defs_after_restart = super::list_numbering_definitions(store.package());
        let named_count = defs_after_restart
            .iter()
            .filter(|d| d.style_id.as_deref() == Some("NamedStyle"))
            .count();
        assert_eq!(
            named_count, 1,
            "restart sibling must not duplicate styleId `NamedStyle`: {defs_after_restart:?}"
        );

        // Redefine NamedStyle with decimalOutline -> must update styleId cleanly with no stale <w:styleLink>.
        let mut spec2 =
            super::MultilevelListSpec::preset("decimalOutline").expect("decimalOutline");
        spec2.style_id = Some("NamedStyle".to_owned());
        spec2.name = Some("Named Style v2".to_owned());
        store
            .apply_lifecycle_op(
                &LifecycleOp::DefineMultilevelList {
                    spec: spec2,
                    apply_to_paragraphs: Vec::new(),
                    initial_level: 0,
                },
                TransactionOptions::interactive(),
            )
            .expect("redefine NamedStyle");

        let defs_after_redef = super::list_numbering_definitions(store.package());
        let named_defs: Vec<_> = defs_after_redef
            .iter()
            .filter(|d| d.style_id.as_deref() == Some("NamedStyle"))
            .collect();
        assert_eq!(
            named_defs.len(),
            1,
            "redefining NamedStyle must yield exactly 1 definition with styleId `NamedStyle`: {defs_after_redef:?}"
        );
        assert_eq!(named_defs[0].name.as_deref(), Some("Named Style v2"));

        // Ensure stale <w:styleLink w:val="NamedStyle"/> was stripped from the older abstractNum.
        let num_part = super::find_numbering_part_ref(store.package()).expect("numbering.xml");
        let style_link_count = num_part
            .root
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .filter(|e| e.is_wml("abstractNum"))
            .filter(|e| {
                e.children
                    .iter()
                    .filter_map(OoxmlNode::as_element)
                    .any(|c| c.is_wml("styleLink") && c.wml_attr("val") == Some("NamedStyle"))
            })
            .count();
        assert_eq!(style_link_count, 1);
    }

    #[test]
    fn multilevel_list_validation_rejects_invalid_specs() {
        let mut store = TreePackageStore::new(two_section_pkg(false, false));
        let base_lvl = super::MultilevelListLevelSpec {
            ilvl: 0,
            start: 1,
            num_fmt: "decimal".to_owned(),
            custom_format: None,
            lvl_text: "%1.".to_owned(),
            lvl_jc: "left".to_owned(),
            suff: "tab".to_owned(),
            is_lgl: false,
            lvl_restart: None,
            linked_style_id: None,
            indent_left_twips: 720,
            hanging_twips: 360,
        };

        let run_def =
            |store: &mut TreePackageStore, spec: super::MultilevelListSpec, initial_level: u8| {
                store.apply_lifecycle_op(
                    &LifecycleOp::DefineMultilevelList {
                        spec,
                        apply_to_paragraphs: Vec::new(),
                        initial_level,
                    },
                    TransactionOptions::interactive(),
                )
            };

        // 1. ilvl > 8
        let mut bad_ilvl = base_lvl.clone();
        bad_ilvl.ilvl = 9;
        assert!(matches!(
            run_def(
                &mut store,
                super::MultilevelListSpec {
                    name: None,
                    style_id: None,
                    levels: vec![bad_ilvl]
                },
                0
            ),
            Err(StoreRejection::InvalidArgs(_))
        ));

        // 2. unknown numFmt
        let mut bad_fmt = base_lvl.clone();
        bad_fmt.num_fmt = "bogusFmt".to_owned();
        assert!(matches!(
            run_def(
                &mut store,
                super::MultilevelListSpec {
                    name: None,
                    style_id: None,
                    levels: vec![bad_fmt]
                },
                0
            ),
            Err(StoreRejection::InvalidArgs(_))
        ));

        // 3. lvl_text > 64 chars
        let mut bad_text = base_lvl.clone();
        bad_text.lvl_text = "x".repeat(65);
        assert!(matches!(
            run_def(
                &mut store,
                super::MultilevelListSpec {
                    name: None,
                    style_id: None,
                    levels: vec![bad_text]
                },
                0
            ),
            Err(StoreRejection::InvalidArgs(_))
        ));

        // 4. negative indents
        let mut neg_left = base_lvl.clone();
        neg_left.indent_left_twips = -1;
        assert!(matches!(
            run_def(
                &mut store,
                super::MultilevelListSpec {
                    name: None,
                    style_id: None,
                    levels: vec![neg_left]
                },
                0
            ),
            Err(StoreRejection::InvalidArgs(_))
        ));
        let mut neg_hang = base_lvl.clone();
        neg_hang.hanging_twips = -10;
        assert!(matches!(
            run_def(
                &mut store,
                super::MultilevelListSpec {
                    name: None,
                    style_id: None,
                    levels: vec![neg_hang]
                },
                0
            ),
            Err(StoreRejection::InvalidArgs(_))
        ));

        // 5. duplicate ilvl
        assert!(matches!(
            run_def(
                &mut store,
                super::MultilevelListSpec {
                    name: None,
                    style_id: None,
                    levels: vec![base_lvl.clone(), base_lvl.clone()]
                },
                0
            ),
            Err(StoreRejection::InvalidArgs(_))
        ));

        // 6. duplicate linked_style_id across levels
        let mut l0 = base_lvl.clone();
        l0.linked_style_id = Some("Heading1".to_owned());
        let mut l1 = base_lvl.clone();
        l1.ilvl = 1;
        l1.linked_style_id = Some("Heading1".to_owned());
        assert!(matches!(
            run_def(
                &mut store,
                super::MultilevelListSpec {
                    name: None,
                    style_id: None,
                    levels: vec![l0, l1]
                },
                0
            ),
            Err(StoreRejection::InvalidArgs(_))
        ));

        // 7. initial_level > 8 and empty levels
        assert!(matches!(
            run_def(
                &mut store,
                super::MultilevelListSpec {
                    name: None,
                    style_id: None,
                    levels: vec![base_lvl.clone()]
                },
                9
            ),
            Err(StoreRejection::InvalidArgs(_))
        ));
        assert!(matches!(
            run_def(
                &mut store,
                super::MultilevelListSpec {
                    name: None,
                    style_id: None,
                    levels: Vec::new()
                },
                0
            ),
            Err(StoreRejection::InvalidArgs(_))
        ));

        // 8. custom_format on non-custom numFmt rejected
        let mut bad_custom = base_lvl;
        bad_custom.custom_format = Some("000".to_owned());
        assert!(matches!(
            run_def(
                &mut store,
                super::MultilevelListSpec {
                    name: None,
                    style_id: None,
                    levels: vec![bad_custom]
                },
                0
            ),
            Err(StoreRejection::InvalidArgs(_))
        ));
    }

    #[test]
    fn multilevel_list_accepts_extended_st_number_formats_and_custom_format() {
        let mut store = TreePackageStore::new(two_section_pkg(false, false));
        let formats = [
            ("aiueo", None),
            ("hebrew1", None),
            ("arabicAlpha", None),
            ("russianLower", None),
            ("decimalFullWidth", None),
            ("taiwaneseCounting", None),
            ("bahtText", None),
            ("dollarText", None),
            ("custom", Some("000".to_owned())),
        ];
        let levels: Vec<super::MultilevelListLevelSpec> = formats
            .iter()
            .enumerate()
            .map(|(i, (fmt, custom))| super::MultilevelListLevelSpec {
                ilvl: i as u8,
                start: 1,
                num_fmt: (*fmt).to_owned(),
                custom_format: custom.clone(),
                lvl_text: format!("%{}.", i + 1),
                lvl_jc: "left".to_owned(),
                suff: "tab".to_owned(),
                is_lgl: false,
                lvl_restart: None,
                linked_style_id: None,
                indent_left_twips: 720 * (i as i32 + 1),
                hanging_twips: 360,
            })
            .collect();

        store
            .apply_lifecycle_op(
                &LifecycleOp::DefineMultilevelList {
                    spec: super::MultilevelListSpec {
                        name: Some("ExtendedFormats".to_owned()),
                        style_id: None,
                        levels,
                    },
                    apply_to_paragraphs: Vec::new(),
                    initial_level: 0,
                },
                TransactionOptions::interactive(),
            )
            .expect("extended ST_NumberFormat values must be accepted");

        let defs = super::list_numbering_definitions(store.package());
        assert_eq!(defs.len(), 1);
        assert_eq!(defs[0].levels.len(), 9);
        assert_eq!(defs[0].levels[0].num_fmt, "aiueo");
        assert_eq!(defs[0].levels[8].num_fmt, "custom");
        assert_eq!(defs[0].levels[8].custom_format.as_deref(), Some("000"));
    }

    #[test]
    fn set_list_numbering_value_rejections_and_guards() {
        let mut store = TreePackageStore::new(two_section_pkg(false, false));
        let mut paras = Vec::new();
        super::collect_paragraphs_in_order(&store.package().main_part().root, &mut paras);
        let p0 = paras[0].id;
        let p2 = paras[2].id;

        // 1. Missing numbering.xml
        assert!(matches!(
            store.apply_lifecycle_op(
                &LifecycleOp::SetListNumberingValue {
                    paragraph_id: p0,
                    restart: true,
                    start_value: 1,
                },
                TransactionOptions::interactive(),
            ),
            Err(StoreRejection::InvalidOperation(_))
        ));

        // Define list on p2 only (p0 is NOT in a list).
        store
            .apply_lifecycle_op(
                &LifecycleOp::DefineMultilevelList {
                    spec: super::MultilevelListSpec::preset("decimalOutline").expect("preset"),
                    apply_to_paragraphs: vec![p2],
                    initial_level: 0,
                },
                TransactionOptions::interactive(),
            )
            .expect("define list on p2");

        // 2. Paragraph not in a list
        assert!(matches!(
            store.apply_lifecycle_op(
                &LifecycleOp::SetListNumberingValue {
                    paragraph_id: p0,
                    restart: true,
                    start_value: 2,
                },
                TransactionOptions::interactive(),
            ),
            Err(StoreRejection::InvalidOperation(_))
        ));

        // 3. No preceding list to continue from
        assert!(matches!(
            store.apply_lifecycle_op(
                &LifecycleOp::SetListNumberingValue {
                    paragraph_id: p2,
                    restart: false,
                    start_value: 0,
                },
                TransactionOptions::interactive(),
            ),
            Err(StoreRejection::InvalidOperation(_))
        ));

        // 4. Locked SDT wrapper rejects mutation on target paragraph
        let ct = format!(
            r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/></Types>"#
        );
        let root_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
        );
        let doc = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:sdt><w:sdtPr><w:lock w:val="sdtContentLocked"/></w:sdtPr><w:sdtContent>
                    <w:p><w:r><w:t>Locked</w:t></w:r></w:p>
                </w:sdtContent></w:sdt>
                <w:p><w:r><w:t>Tracked</w:t></w:r><w:ins w:id="1" w:author="A"><w:r><w:t>Ins</w:t></w:r></w:ins></w:p>
                <w:sectPr/>
            </w:body></w:document>"#
        );
        let bytes = write_zip_deterministic(&[
            ("[Content_Types].xml".to_owned(), ct.as_bytes()),
            ("_rels/.rels".to_owned(), root_rels.as_bytes()),
            ("word/document.xml".to_owned(), doc.as_bytes()),
        ])
        .expect("zip");
        let pkg = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT)
            .expect("open")
            .0;
        let mut locked_store = TreePackageStore::new(pkg);
        let mut locked_paras = Vec::new();
        super::collect_paragraphs_in_order(
            &locked_store.package().main_part().root,
            &mut locked_paras,
        );
        let locked_p = locked_paras[0].id;
        let tracked_p = locked_paras[1].id;

        assert!(matches!(
            locked_store.apply_lifecycle_op(
                &LifecycleOp::DefineMultilevelList {
                    spec: super::MultilevelListSpec::preset("decimalOutline").expect("preset"),
                    apply_to_paragraphs: vec![locked_p],
                    initial_level: 0,
                },
                TransactionOptions::interactive(),
            ),
            Err(StoreRejection::ContentControlLocked)
        ));
        assert!(matches!(
            locked_store.apply_lifecycle_op(
                &LifecycleOp::DefineMultilevelList {
                    spec: super::MultilevelListSpec::preset("decimalOutline").expect("preset"),
                    apply_to_paragraphs: vec![tracked_p],
                    initial_level: 0,
                },
                TransactionOptions::interactive(),
            ),
            Err(StoreRejection::TrackedChangesUnsupported)
        ));
    }

    #[test]
    fn hyphenation_settings_and_suppress_auto_hyphens_round_trip_and_undo() {
        use rocx_contracts::{HyphenationAcrossPageRule, HyphenationSettings, WordSpacingControl};

        use crate::OoxmlProperty;

        let pkg = two_section_pkg(false, false);
        let mut store = TreePackageStore::new(pkg);
        assert_eq!(
            crate::read_hyphenation_settings(store.package()),
            HyphenationSettings::default()
        );

        let custom = HyphenationSettings {
            auto_hyphenation: true,
            hyphenate_caps: false,
            hyphenation_zone_twips: 540,
            consecutive_hyphen_limit: 3,
            min_word_length: 6,
            min_leading_chars: 3,
            min_trailing_chars: 2,
            across_page_rule: HyphenationAcrossPageRule::MoveLine,
            word_spacing: WordSpacingControl {
                enabled: true,
                min_pct: 85,
                desired_pct: 105,
                max_pct: 140,
            },
        };
        let chg = store
            .apply_lifecycle_op(
                &LifecycleOp::SetHyphenationSettings(custom),
                TransactionOptions::interactive(),
            )
            .expect("set custom hyphenation settings");
        assert_ne!(chg.from_revision, chg.to_revision);
        assert_eq!(crate::read_hyphenation_settings(store.package()), custom);
        crate::validate_package_invariants(store.package()).expect("valid package invariants");

        let settings_id = settings_part_id(store.package()).expect("settings part exists");
        let settings_part = store.package().part(&settings_id).unwrap();
        let names: Vec<&str> = settings_part
            .root
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .map(|e| e.local_name.as_ref())
            .collect();
        let pos_auto = names
            .iter()
            .position(|&n| n == "autoHyphenation")
            .expect("autoHyphenation");
        let pos_limit = names
            .iter()
            .position(|&n| n == "consecutiveHyphenLimit")
            .expect("consecutiveHyphenLimit");
        let pos_zone = names
            .iter()
            .position(|&n| n == "hyphenationZone")
            .expect("hyphenationZone");
        let pos_caps = names
            .iter()
            .position(|&n| n == "doNotHyphenateCaps")
            .expect("doNotHyphenateCaps");
        let pos_compat = names.iter().position(|&n| n == "compat").expect("compat");
        assert!(pos_auto < pos_limit && pos_limit < pos_zone && pos_zone < pos_caps);
        assert!(pos_caps < pos_compat);

        let settings_xml =
            String::from_utf8(crate::serialize_ooxml_part(settings_part).unwrap()).unwrap();
        assert!(settings_xml.contains("rocxHyphenation"));
        assert!(settings_xml.contains("rocxWordSpacing"));

        let saved = store.package().to_bytes().unwrap();
        let (reopened, _) = OoxmlPackage::from_bytes(&saved, &ResourceLimits::DEFAULT).unwrap();
        assert_eq!(crate::read_hyphenation_settings(&reopened), custom);

        // Restoring default clears hyphenation elements and all rocx* hyphenation/word-spacing compat settings.
        store
            .apply_lifecycle_op(
                &LifecycleOp::SetHyphenationSettings(HyphenationSettings::default()),
                TransactionOptions::interactive(),
            )
            .expect("restore default hyphenation settings");
        assert_eq!(
            crate::read_hyphenation_settings(store.package()),
            HyphenationSettings::default()
        );
        let restored_xml = String::from_utf8(
            crate::serialize_ooxml_part(store.package().part(&settings_id).unwrap()).unwrap(),
        )
        .unwrap();
        assert!(!restored_xml.contains("autoHyphenation"));
        assert!(!restored_xml.contains("doNotHyphenateCaps"));
        assert!(!restored_xml.contains("hyphenationZone"));
        assert!(!restored_xml.contains("consecutiveHyphenLimit"));
        assert!(!restored_xml.contains("rocxHyphenation"));
        assert!(!restored_xml.contains("rocxWordSpacing"));
        crate::validate_package_invariants(store.package()).expect("valid restored invariants");

        // Paragraph-level suppressAutoHyphens round-trips in schema order and supports undo/redo.
        let mut paras = Vec::new();
        super::collect_paragraphs_in_order(&store.package().main_part().root, &mut paras);
        let p0 = paras[0].id;
        store
            .transact_story(
                StoryScope::Body,
                [TreeDocOp::SetParagraphProperties {
                    paragraph_id: p0,
                    properties: vec![
                        OoxmlProperty::flag("keepNext"),
                        OoxmlProperty::val("jc", "center"),
                    ],
                    suppress_line_numbers: None,
                    suppress_auto_hyphens: Some(true),
                }],
                TransactionOptions::interactive(),
            )
            .expect("set suppressAutoHyphens");
        crate::validate_package_invariants(store.package())
            .expect("valid after suppressAutoHyphens");

        let p0_elem = crate::ops::find_element_in_part(store.package().main_part(), p0).unwrap();
        let (_, ppr) = crate::ops::find_ppr(p0_elem).expect("pPr present");
        let ppr_names: Vec<&str> = ppr
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .map(|e| e.local_name.as_ref())
            .collect();
        let pos_kn = ppr_names.iter().position(|&n| n == "keepNext").unwrap();
        let pos_sah = ppr_names
            .iter()
            .position(|&n| n == "suppressAutoHyphens")
            .unwrap();
        let pos_jc = ppr_names.iter().position(|&n| n == "jc").unwrap();
        assert!(pos_kn < pos_sah && pos_sah < pos_jc);

        store.undo().expect("undo suppressAutoHyphens");
        let p0_undone = crate::ops::find_element_in_part(store.package().main_part(), p0).unwrap();
        let has_sah_undone = crate::ops::find_ppr(p0_undone).is_some_and(|(_, p)| {
            p.children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .any(|e| e.is_wml("suppressAutoHyphens"))
        });
        assert!(!has_sah_undone);

        store.redo().expect("redo suppressAutoHyphens");
        let p0_redone = crate::ops::find_element_in_part(store.package().main_part(), p0).unwrap();
        let has_sah_redone = crate::ops::find_ppr(p0_redone).is_some_and(|(_, p)| {
            p.children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .any(|e| e.is_wml("suppressAutoHyphens"))
        });
        assert!(has_sah_redone);
    }

    #[test]
    fn hyphenation_edge_cases_compat_preservation_clamping_and_style_override() {
        use rocx_contracts::{
            HyphenationAcrossPageRule, HyphenationSettings, ParagraphComposerMode,
            WordSpacingControl,
        };

        use crate::OoxmlProperty;
        use crate::namespaces::{OPC_CONTENT_TYPES_NS, OPC_RELS_NS};
        use crate::opc::{
            CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS,
            CONTENT_TYPE_STYLES, REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_SETTINGS, REL_TYPE_STYLES,
            write_zip_deterministic,
        };
        use crate::revision_view::DocumentProtectionEdit;

        // 1) Default SetHyphenationSettings on clean doc is a no-op; unrelated compatSettings survive.
        let pkg = two_section_pkg(false, false);
        let mut store = TreePackageStore::new(pkg);
        let noop = store
            .apply_lifecycle_op(
                &LifecycleOp::SetHyphenationSettings(HyphenationSettings::default()),
                TransactionOptions::interactive(),
            )
            .expect("default on clean doc is valid");
        assert_eq!(noop.from_revision, noop.to_revision);

        store
            .apply_lifecycle_op(
                &LifecycleOp::SetParagraphComposer(ParagraphComposerMode::MultiLine),
                TransactionOptions::interactive(),
            )
            .expect("set multiLine composer");
        let custom = HyphenationSettings {
            auto_hyphenation: true,
            hyphenate_caps: true,
            hyphenation_zone_twips: 360,
            consecutive_hyphen_limit: 0,
            min_word_length: 7,
            min_leading_chars: 2,
            min_trailing_chars: 3,
            across_page_rule: HyphenationAcrossPageRule::MoveWord,
            word_spacing: WordSpacingControl {
                enabled: true,
                min_pct: 75,
                desired_pct: 100,
                max_pct: 150,
            },
        };
        store
            .apply_lifecycle_op(
                &LifecycleOp::SetHyphenationSettings(custom),
                TransactionOptions::interactive(),
            )
            .expect("apply custom hyphenation");
        assert_eq!(
            crate::read_paragraph_composer(store.package()),
            ParagraphComposerMode::MultiLine
        );
        assert_eq!(crate::read_hyphenation_settings(store.package()), custom);

        store
            .apply_lifecycle_op(
                &LifecycleOp::SetHyphenationSettings(HyphenationSettings::default()),
                TransactionOptions::interactive(),
            )
            .expect("restore default keeps paragraph composer");
        assert_eq!(
            crate::read_paragraph_composer(store.package()),
            ParagraphComposerMode::MultiLine
        );

        // 2) Invalid settings rejected; ReadOnly document protection rejects SetHyphenationSettings.
        let invalid = HyphenationSettings {
            hyphenation_zone_twips: 20_000,
            ..HyphenationSettings::default()
        };
        assert!(matches!(
            store.apply_lifecycle_op(
                &LifecycleOp::SetHyphenationSettings(invalid),
                TransactionOptions::interactive(),
            ),
            Err(StoreRejection::InvalidArgs(_))
        ));
        store
            .apply_lifecycle_op(
                &LifecycleOp::SetDocumentProtection {
                    edit: DocumentProtectionEdit::ReadOnly,
                    enforced: true,
                    formatting_restrictions: None,
                },
                TransactionOptions::interactive(),
            )
            .expect("protect doc");
        assert!(matches!(
            store.apply_lifecycle_op(
                &LifecycleOp::SetHyphenationSettings(custom),
                TransactionOptions::interactive(),
            ),
            Err(StoreRejection::DocumentProtected)
        ));

        // 3) External XML clamping/sanitization and style-inherited suppressAutoHyphens override.
        let ct = format!(
            r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/></Types>"#
        );
        let root_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
        );
        let doc_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/></Relationships>"#
        );
        let styles = format!(
            r#"<w:styles xmlns:w="{WML_NS}">
                <w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style>
                <w:style w:type="paragraph" w:styleId="NoHyph">
                    <w:name w:val="NoHyph"/>
                    <w:basedOn w:val="Normal"/>
                    <w:pPr><w:suppressAutoHyphens/></w:pPr>
                </w:style>
            </w:styles>"#
        );
        let doc = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p><w:pPr><w:pStyle w:val="NoHyph"/></w:pPr><w:r><w:t>P0</w:t></w:r></w:p>
                <w:p><w:pPr><w:suppressAutoHyphens/></w:pPr><w:r><w:t>P1</w:t></w:r></w:p>
                <w:sectPr><w:pgSz w:w="12240" w:h="15840"/></w:sectPr>
            </w:body></w:document>"#
        );
        let settings = format!(
            r#"<w:settings xmlns:w="{WML_NS}">
                <w:autoHyphenation/>
                <w:consecutiveHyphenLimit w:val="999"/>
                <w:hyphenationZone w:val="99999"/>
                <w:doNotHyphenateCaps w:val="0"/>
                <w:compat>
                    <w:compatSetting w:name="rocxHyphenationMinLeadingChars" w:uri="https://rocx.dev/ooxml/compat" w:val="10"/>
                    <w:compatSetting w:name="rocxHyphenationMinTrailingChars" w:uri="https://rocx.dev/ooxml/compat" w:val="10"/>
                    <w:compatSetting w:name="rocxHyphenationMinWordLength" w:uri="https://rocx.dev/ooxml/compat" w:val="4"/>
                    <w:compatSetting w:name="rocxHyphenationAcrossPageRule" w:uri="https://rocx.dev/ooxml/compat" w:val="move_line"/>
                    <w:compatSetting w:name="rocxWordSpacingEnabled" w:uri="https://rocx.dev/ooxml/compat" w:val="1"/>
                    <w:compatSetting w:name="rocxWordSpacingMinPct" w:uri="https://rocx.dev/ooxml/compat" w:val="95"/>
                    <w:compatSetting w:name="rocxWordSpacingDesiredPct" w:uri="https://rocx.dev/ooxml/compat" w:val="60"/>
                    <w:compatSetting w:name="rocxWordSpacingMaxPct" w:uri="https://rocx.dev/ooxml/compat" w:val="90"/>
                </w:compat>
            </w:settings>"#
        );
        let bytes = write_zip_deterministic(&[
            ("[Content_Types].xml".to_owned(), ct.as_bytes()),
            ("_rels/.rels".to_owned(), root_rels.as_bytes()),
            (
                "word/_rels/document.xml.rels".to_owned(),
                doc_rels.as_bytes(),
            ),
            ("word/document.xml".to_owned(), doc.as_bytes()),
            ("word/styles.xml".to_owned(), styles.as_bytes()),
            ("word/settings.xml".to_owned(), settings.as_bytes()),
        ])
        .expect("zip fixture");
        let (ext_pkg, _) = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).expect("pkg");
        let parsed = crate::read_hyphenation_settings(&ext_pkg);
        assert!(parsed.validate().is_ok());
        assert!(parsed.auto_hyphenation);
        assert!(parsed.hyphenate_caps);
        assert_eq!(parsed.consecutive_hyphen_limit, 50);
        assert_eq!(parsed.hyphenation_zone_twips, 14_400);
        assert_eq!(parsed.min_leading_chars, 10);
        assert_eq!(parsed.min_trailing_chars, 10);
        assert_eq!(parsed.min_word_length, 20);
        assert_eq!(parsed.across_page_rule, HyphenationAcrossPageRule::MoveLine);
        assert!(parsed.word_spacing.enabled);
        assert_eq!(parsed.word_spacing.min_pct, 95);
        assert_eq!(parsed.word_spacing.desired_pct, 95);
        assert_eq!(parsed.word_spacing.max_pct, 100);

        let mut ext_store = TreePackageStore::new(ext_pkg);
        let paras = ext_store.body().index().paragraphs().to_vec();
        ext_store
            .transact_story(
                StoryScope::Body,
                [
                    TreeDocOp::SetParagraphProperties {
                        paragraph_id: paras[0],
                        properties: vec![OoxmlProperty::val("pStyle", "NoHyph")],
                        suppress_line_numbers: None,
                        suppress_auto_hyphens: Some(false),
                    },
                    TreeDocOp::SetParagraphProperties {
                        paragraph_id: paras[1],
                        properties: Vec::new(),
                        suppress_line_numbers: None,
                        suppress_auto_hyphens: Some(false),
                    },
                ],
                TransactionOptions::interactive(),
            )
            .expect("override suppressAutoHyphens");

        let sah_attr = |s: &TreePackageStore, pid| -> Option<Option<String>> {
            let el = crate::ops::find_element_in_part(s.package().main_part(), pid).unwrap();
            let (_, ppr) = crate::ops::find_ppr(el)?;
            let sah = ppr
                .children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .find(|e| e.is_wml("suppressAutoHyphens"))?;
            Some(sah.wml_attr("val").map(str::to_owned))
        };
        assert_eq!(sah_attr(&ext_store, paras[0]), Some(Some("0".to_owned())));
        assert_eq!(sah_attr(&ext_store, paras[1]), None);

        // None preserves existing w:val="0" on paras[0].
        ext_store
            .transact_story(
                StoryScope::Body,
                [TreeDocOp::SetParagraphProperties {
                    paragraph_id: paras[0],
                    properties: vec![
                        OoxmlProperty::val("pStyle", "NoHyph"),
                        OoxmlProperty::val("jc", "left"),
                    ],
                    suppress_line_numbers: None,
                    suppress_auto_hyphens: None,
                }],
                TransactionOptions::interactive(),
            )
            .expect("preserve suppressAutoHyphens");
        assert_eq!(sah_attr(&ext_store, paras[0]), Some(Some("0".to_owned())));
        crate::validate_package_invariants(ext_store.package()).expect("valid package");
    }

    #[test]
    fn normalize_hex_rgb6_accepts_hash_and_shorthand_rgb() {
        assert_eq!(
            super::normalize_hex_rgb6("test", "#ff00aa").unwrap(),
            "FF00AA"
        );
        assert_eq!(
            super::normalize_hex_rgb6("test", "123456").unwrap(),
            "123456"
        );
        assert_eq!(super::normalize_hex_rgb6("test", "#f0a").unwrap(), "FF00AA");
        assert!(super::normalize_hex_rgb6("test", "#12").is_err());
        assert!(super::normalize_hex_rgb6("test", "zzzzzz").is_err());
    }

    #[test]
    fn default_tab_stop_roundtrips_and_validates_bounds() {
        let pkg = OoxmlPackage::new_blank();
        let mut store = TreePackageStore::new(pkg);
        assert_eq!(
            super::read_default_tab_stop_twips(store.package()),
            Some(720)
        );

        store
            .apply_lifecycle_op(
                &LifecycleOp::SetDefaultTabStop { twips: 540 },
                TransactionOptions::interactive(),
            )
            .expect("set valid default tab stop");
        assert_eq!(
            super::read_default_tab_stop_twips(store.package()),
            Some(540)
        );
        crate::validate_package_invariants(store.package()).expect("valid pkg");

        assert!(matches!(
            store.apply_lifecycle_op(
                &LifecycleOp::SetDefaultTabStop { twips: 0 },
                TransactionOptions::interactive(),
            ),
            Err(StoreRejection::InvalidArgs(_))
        ));
    }

    #[test]
    fn custom_properties_roundtrip_validation_and_undo() {
        use rocx_contracts::{CustomPropertyType, DocumentCustomProperty};

        let mut store = TreePackageStore::new(OoxmlPackage::new_blank());
        assert!(super::read_custom_properties(store.package()).is_empty());

        let props = vec![
            DocumentCustomProperty {
                name: "Department".to_owned(),
                prop_type: CustomPropertyType::Text,
                value: "Engineering".to_owned(),
            },
            DocumentCustomProperty {
                name: "Revision".to_owned(),
                prop_type: CustomPropertyType::Number,
                value: "12".to_owned(),
            },
            DocumentCustomProperty {
                name: "Weight".to_owned(),
                prop_type: CustomPropertyType::Number,
                value: "3.5".to_owned(),
            },
            DocumentCustomProperty {
                name: "Published".to_owned(),
                prop_type: CustomPropertyType::Boolean,
                value: "true".to_owned(),
            },
            DocumentCustomProperty {
                name: "TargetDate".to_owned(),
                prop_type: CustomPropertyType::Date,
                value: "2026-04-12T00:00:00Z".to_owned(),
            },
        ];
        store
            .apply_lifecycle_op(
                &LifecycleOp::SetCustomProperties(props.clone()),
                TransactionOptions::interactive(),
            )
            .expect("set custom properties");
        assert_eq!(super::read_custom_properties(store.package()), props);
        crate::validate_package_invariants(store.package()).expect("valid package");

        store
            .apply_lifecycle_op(
                &LifecycleOp::SetCustomProperties(vec![props[0].clone()]),
                TransactionOptions::interactive(),
            )
            .expect("shrink custom properties");
        assert_eq!(super::read_custom_properties(store.package()).len(), 1);
        let _ = store.undo().expect("undo");
        assert_eq!(super::read_custom_properties(store.package()), props);

        let bad_dup = vec![
            DocumentCustomProperty {
                name: "Key".to_owned(),
                prop_type: CustomPropertyType::Text,
                value: "1".to_owned(),
            },
            DocumentCustomProperty {
                name: "key".to_owned(),
                prop_type: CustomPropertyType::Text,
                value: "2".to_owned(),
            },
        ];
        assert!(matches!(
            store.apply_lifecycle_op(
                &LifecycleOp::SetCustomProperties(bad_dup),
                TransactionOptions::interactive(),
            ),
            Err(StoreRejection::InvalidArgs(_))
        ));
    }

    #[test]
    fn set_mail_merge_settings_supports_undo_and_redo() {
        let pkg = two_section_pkg(false, false);
        let mut store = TreePackageStore::new(pkg);
        assert!(crate::read_mail_merge_settings(store.package()).is_none());

        let mm = crate::MailMergeSettings {
            main_document_type: crate::MailMergeMainDocType::MailingLabels,
            data_type: crate::MailMergeDataType::TextFile,
            query: Some("SELECT * FROM contacts.csv".to_owned()),
            ..Default::default()
        };
        store
            .apply_lifecycle_op(
                &LifecycleOp::SetMailMergeSettings(Some(Box::new(mm.clone()))),
                TransactionOptions::interactive(),
            )
            .expect("apply SetMailMergeSettings");
        assert_eq!(crate::read_mail_merge_settings(store.package()), Some(mm.clone()));

        let _ = store.undo().expect("undo SetMailMergeSettings");
        assert!(crate::read_mail_merge_settings(store.package()).is_none());

        let _ = store.redo().expect("redo SetMailMergeSettings");
        assert_eq!(crate::read_mail_merge_settings(store.package()), Some(mm));
    }

    #[test]
    fn recompute_app_properties_updates_counts_and_never_emits_mit() {
        let mut pkg = OoxmlPackage::new_blank();
        let mut doc_store = crate::TreeDocumentStore::new(pkg);
        let p0 = doc_store.index().paragraphs()[0];
        doc_store
            .transact([
                crate::TreeDocOp::InsertText {
                    paragraph_id: p0,
                    offset: 0,
                    text: "Hello world from Rocx".to_owned(),
                },
                crate::TreeDocOp::SplitParagraph {
                    paragraph_id: p0,
                    offset: 11,
                    tail_style_id: None,
                },
            ])
            .expect("insert text");
        pkg = doc_store.snapshot();

        let summary = super::recompute_app_properties(&mut pkg, Some(2), None).expect("recompute");
        assert_eq!(summary.application.as_deref(), Some("Rocx"));
        assert!(!summary.application.as_deref().unwrap_or("").contains("MIT"));
        assert!(summary.app_version.is_some());
        assert_eq!(summary.pages, Some(2));
        assert_eq!(summary.words, Some(4));
        assert_eq!(summary.characters, Some(18));
        assert_eq!(summary.characters_with_spaces, Some(21));
        assert_eq!(summary.paragraphs, Some(2));
        assert!(summary.lines.unwrap_or(0) >= 2);

        let bytes = pkg.to_bytes().expect("serialize");
        let (reloaded, _) = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).expect("reload");
        assert_eq!(super::read_app_properties_summary(&reloaded), summary);
    }

    #[test]
    fn web_settings_read_write_round_trip_with_divs_and_flags() {
        let mut pkg = OoxmlPackage::new_blank();
        assert!(super::read_web_settings(&pkg).is_none());

        let spec = super::WebSettingsSpec {
            divs: vec![super::WebDivSpec {
                id: "1001".to_owned(),
                block_quote: true,
                body_div: false,
                mar_left_twips: Some(720),
                mar_right_twips: Some(720),
                mar_top_twips: Some(120),
                mar_bottom_twips: Some(120),
                children: vec![super::WebDivSpec {
                    id: "1002".to_owned(),
                    body_div: true,
                    ..Default::default()
                }],
            }],
            encoding: Some("utf-8".to_owned()),
            optimize_for_browser: true,
            allow_png: true,
            pixels_per_inch: Some(96),
            target_screen_sz: Some("1024x768".to_owned()),
            ..Default::default()
        };
        super::write_web_settings(&mut pkg, &spec).expect("write webSettings");
        assert_eq!(super::read_web_settings(&pkg), Some(spec.clone()));

        let bytes = pkg.to_bytes().expect("serialize");
        let (mut reloaded, _) =
            OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).expect("reload");
        assert_eq!(super::read_web_settings(&reloaded), Some(spec.clone()));

        // Inject an unknown trailing extension element and verify managed children remain ahead of it.
        let ws_id = PartId::new("word/webSettings.xml").unwrap();
        let ws_part = reloaded.part(&ws_id).unwrap().clone();
        let builder = crate::ops::WmlBuilder::for_part(&ws_part);
        let mut alloc = crate::tree::NodeIdAllocator::from_part(&ws_part);
        let mut ws_children = ws_part.root.children.to_vec();
        ws_children.push(crate::tree::OoxmlNode::Element(builder.generic_wml(
            alloc.alloc(),
            "customExtStub",
            Vec::new(),
            Vec::new(),
        )));
        crate::package_edit::ensure_part(
            &mut reloaded,
            crate::tree::OoxmlPart {
                part_id: ws_id.clone(),
                content_type: ws_part.content_type.clone(),
                root: ws_part.root.with_children(ws_children),
            },
        )
        .unwrap();
        super::write_web_settings(&mut reloaded, &spec).expect("rewrite webSettings");
        let after = reloaded.part(&ws_id).unwrap();
        let last_local = after
            .root
            .children
            .last()
            .and_then(crate::tree::OoxmlNode::as_element)
            .map(|e| e.local_name.as_ref());
        assert_eq!(last_local, Some("customExtStub"));
    }
}
