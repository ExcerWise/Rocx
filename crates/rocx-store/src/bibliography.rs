//! OOXML `customXml` Bibliography source store, validation, and 6-style academic citation formatter.

use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use rocx_contracts::{CitationStyle, PartId, sanitize_hyperlink_url};
use serde::{Deserialize, Serialize};

use crate::errors::{StoreError, StoreRejection};
use crate::namespaces::{BIB_NS, DS_NS, PrefixTag, XmlNamespace};
use crate::opc::{CONTENT_TYPE_XML, REL_TYPE_CUSTOM_XML, REL_TYPE_CUSTOM_XML_PROPS, TargetMode};
use crate::opc_names::{part_name_key, rels_part_for};
use crate::package::OoxmlPackage;
use crate::package_edit::{add_relationship, ensure_part};
use crate::tree::{
    ElementMeta, NodeIdAllocator, NodeKind, OoxmlAttribute, OoxmlElement, OoxmlNode, OoxmlPart,
    OoxmlText,
};
use crate::xml::NamespaceBinding;
use crate::xml_util::is_valid_xml_text;

pub use crate::opc::CONTENT_TYPE_CUSTOM_XML_PROPS;

/// Maximum bibliographic sources permitted per OOXML document.
pub const MAX_BIB_SOURCES: usize = 2_000;
/// Maximum contributors/authors permitted on a single bibliographic source.
pub const MAX_BIB_AUTHORS: usize = 32;
/// Maximum UTF-8 byte length permitted on any bibliographic text field.
pub const MAX_BIB_FIELD_LEN: usize = 1_024;
/// Maximum ASCII byte length permitted on [`BibSource::tag`].
const MAX_BIB_TAG_LEN: usize = 64;

/// OOXML `ST_SourceType` bibliography source category (all 17 standard variants).
#[repr(u8)]
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize,
)]
pub enum BibSourceType {
    /// Printed or electronic book (`Book`).
    #[default]
    Book = 0,
    /// Peer-reviewed journal article (`JournalArticle`).
    JournalArticle = 1,
    /// Published conference proceedings paper (`ConferenceProceedings`).
    ConferenceProceedings = 2,
    /// Technical or institutional report (`Report`).
    Report = 3,
    /// Online website or web page (`InternetSite`).
    InternetSite = 4,
    /// Chapter or section inside an edited book (`BookSection`).
    BookSection = 5,
    /// Periodical or magazine article (`ArticleInAPeriodical`).
    ArticleInAPeriodical = 6,
    /// Miscellaneous source (`Misc`).
    Misc = 7,
    /// Audio or sound recording (`SoundRecording`).
    SoundRecording = 8,
    /// Live or recorded stage performance (`Performance`).
    Performance = 9,
    /// Visual art or exhibition work (`Art`).
    Art = 10,
    /// Specific document hosted on a website (`DocumentFromInternetSite`).
    DocumentFromInternetSite = 11,
    /// Motion picture or video recording (`Film`).
    Film = 12,
    /// Published or conducted interview (`Interview`).
    Interview = 13,
    /// Registered patent (`Patent`).
    Patent = 14,
    /// Electronic medium or software/dataset (`ElectronicSource`).
    ElectronicSource = 15,
    /// Legal case or court decision (`Case`).
    Case = 16,
}

impl BibSourceType {
    /// All 17 canonical OOXML `ST_SourceType` variants in display order.
    pub const ALL: [Self; 17] = [
        Self::Book,
        Self::BookSection,
        Self::JournalArticle,
        Self::ArticleInAPeriodical,
        Self::ConferenceProceedings,
        Self::Report,
        Self::SoundRecording,
        Self::Performance,
        Self::Art,
        Self::DocumentFromInternetSite,
        Self::InternetSite,
        Self::Film,
        Self::Interview,
        Self::Patent,
        Self::ElectronicSource,
        Self::Case,
        Self::Misc,
    ];

    /// Canonical OOXML `ST_SourceType` element text token.
    #[must_use]
    pub const fn as_ooxml_str(self) -> &'static str {
        match self {
            Self::Book => "Book",
            Self::BookSection => "BookSection",
            Self::JournalArticle => "JournalArticle",
            Self::ArticleInAPeriodical => "ArticleInAPeriodical",
            Self::ConferenceProceedings => "ConferenceProceedings",
            Self::Report => "Report",
            Self::SoundRecording => "SoundRecording",
            Self::Performance => "Performance",
            Self::Art => "Art",
            Self::DocumentFromInternetSite => "DocumentFromInternetSite",
            Self::InternetSite => "InternetSite",
            Self::Film => "Film",
            Self::Interview => "Interview",
            Self::Patent => "Patent",
            Self::ElectronicSource => "ElectronicSource",
            Self::Case => "Case",
            Self::Misc => "Misc",
        }
    }

    /// Parses an OOXML `ST_SourceType` token or friendly UI alias (case-insensitive).
    #[must_use]
    pub fn from_ooxml_str(val: &str) -> Option<Self> {
        match val.trim().to_ascii_lowercase().as_str() {
            "book" => Some(Self::Book),
            "booksection" | "chapter" => Some(Self::BookSection),
            "journalarticle" | "journal" => Some(Self::JournalArticle),
            "articleinaperiodical" | "periodical" => Some(Self::ArticleInAPeriodical),
            "conferenceproceedings" | "conference" => Some(Self::ConferenceProceedings),
            "report" => Some(Self::Report),
            "soundrecording" | "sound" | "audio" => Some(Self::SoundRecording),
            "performance" => Some(Self::Performance),
            "art" | "artwork" => Some(Self::Art),
            "documentfrominternetsite" | "webdocument" => Some(Self::DocumentFromInternetSite),
            "internetsite" | "website" => Some(Self::InternetSite),
            "film" | "movie" | "video" => Some(Self::Film),
            "interview" => Some(Self::Interview),
            "patent" => Some(Self::Patent),
            "electronicsource" | "electronic" => Some(Self::ElectronicSource),
            "case" | "legalcase" => Some(Self::Case),
            "misc" | "miscellaneous" => Some(Self::Misc),
            _ => None,
        }
    }

    /// Returns `true` when the work title is conventionally quoted in MLA/Chicago/IEEE entries.
    #[must_use]
    pub const fn is_quoted_title_work(self) -> bool {
        matches!(
            self,
            Self::JournalArticle
                | Self::ConferenceProceedings
                | Self::BookSection
                | Self::ArticleInAPeriodical
                | Self::DocumentFromInternetSite
                | Self::Interview
        )
    }

    /// Optional medium/type tag for non-print or specialized OOXML `ST_SourceType` entries.
    #[must_use]
    pub const fn medium_descriptor(self) -> Option<&'static str> {
        match self {
            Self::SoundRecording => Some("Sound recording"),
            Self::Performance => Some("Performance"),
            Self::Art => Some("Artwork"),
            Self::Film => Some("Film"),
            Self::Interview => Some("Interview"),
            Self::Patent => Some("Patent"),
            Self::ElectronicSource => Some("Electronic source"),
            Self::Case => Some("Legal case"),
            _ => None,
        }
    }
}

/// Individual or corporate author entry inside [`BibSource::authors`].
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize)]
pub struct BibAuthor {
    /// Given / first name.
    pub first: String,
    /// Middle name or initial.
    pub middle: String,
    /// Family / last name.
    pub last: String,
    /// Optional corporate / organizational author name.
    pub corporate: Option<String>,
}

/// One bibliographic source record stored in `customXml/item*.xml` (`<b:Source>`).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize)]
pub struct BibSource {
    /// Unique ASCII citation tag (`1..=64` printable non-space ASCII bytes without quotes or backslashes).
    pub tag: String,
    /// OOXML source classification (`ST_SourceType`).
    pub source_type: BibSourceType,
    /// Title of work.
    pub title: String,
    /// Ordered personal or corporate contributors.
    pub authors: Vec<BibAuthor>,
    /// Publication year string.
    pub year: String,
    /// Publisher or organization name.
    pub publisher: String,
    /// Publication city/location.
    pub city: String,
    /// Journal, proceedings, or site name.
    pub journal_name: String,
    /// Volume identifier.
    pub volume: String,
    /// Issue number.
    pub issue: String,
    /// Page range (`"12-34"`).
    pub pages: String,
    /// Source URL (validated with `sanitize_hyperlink_url` when non-empty).
    pub url: String,
    /// Digital Object Identifier.
    pub doi: String,
    /// Access date string for web sources.
    pub access_date: String,
}

mod bibliography_fields;
#[cfg(test)]
use self::bibliography_fields::ns_elem;
pub(crate) use self::bibliography_fields::write_bibliography_to_package_with_parts;
use self::bibliography_fields::{
    author_inline_name, format_inline_authors, format_page_ref, validate_bib_author,
    validate_bib_field, validate_bib_tag, wrap_parens,
};
pub use self::bibliography_fields::{
    read_bibliography_from_package, write_bibliography_to_package,
};

mod format;

pub use self::format::{
    format_bibliography_entry, format_inline_citation, sort_bibliography_sources,
};

impl BibSource {
    /// Validates XML 1.0 well-formedness, ASCII tag bounds, author limits, field lengths, and URL safety.
    pub fn validate(&self) -> Result<(), StoreRejection> {
        validate_bib_tag(&self.tag)?;
        if self.authors.len() > MAX_BIB_AUTHORS {
            return Err(StoreRejection::InvalidArgs(format!(
                "bibliography authors count exceeds {MAX_BIB_AUTHORS}"
            )));
        }
        for author in &self.authors {
            validate_bib_author(author)?;
        }
        for (label, value) in [
            ("title", self.title.as_str()),
            ("year", self.year.as_str()),
            ("publisher", self.publisher.as_str()),
            ("city", self.city.as_str()),
            ("journalName", self.journal_name.as_str()),
            ("volume", self.volume.as_str()),
            ("issue", self.issue.as_str()),
            ("pages", self.pages.as_str()),
            ("url", self.url.as_str()),
            ("doi", self.doi.as_str()),
            ("accessDate", self.access_date.as_str()),
        ] {
            validate_bib_field(label, value)?;
        }
        let url_trimmed = self.url.trim();
        if !url_trimmed.is_empty() && sanitize_hyperlink_url(url_trimmed).is_none() {
            return Err(StoreRejection::InvalidArgs(format!(
                "bibliography URL `{url_trimmed}` rejected by hyperlink allowlist"
            )));
        }
        Ok(())
    }
}

/// Document-level bibliography catalog and active citation style.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct BibliographyStore {
    /// Active document-wide citation formatting style.
    pub selected_style: CitationStyle,
    /// Bibliographic sources keyed by unique ASCII `tag`.
    pub sources: BTreeMap<String, BibSource>,
}

#[cfg(test)]
mod tests;
