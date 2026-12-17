//! Localized starter `.dotx` template gallery across all 16 supported languages.

mod layouts_a;
mod layouts_b;
mod ooxml_builder;
pub mod strings;
mod table_helpers;

use rocx_contracts::ResourceLimits;

use crate::errors::StoreError;
use crate::package::OoxmlPackage;

use self::strings::locale_strings_for_folder;
use self::table_helpers::{GeomKind, geom_for_kind};

/// All 16 canonical language subfolders supported by the starter template gallery.
pub const GALLERY_LANGUAGE_TAGS: [&str; 16] = [
    "ar", "de", "en", "en-GB", "es", "fr", "he", "hi", "id", "ja", "ko", "pl", "pt-BR", "ru", "tr",
    "zh-CN",
];

/// Identifier for each of the 10 varied built-in starter `.dotx` templates.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(u8)]
pub enum GalleryTemplateId {
    ModernResume = 0,
    BusinessLetter = 1,
    ExecutiveReport = 2,
    ServiceInvoice = 3,
    Newsletter = 4,
    MeetingMinutes = 5,
    AcademicPaper = 6,
    EventFlyer = 7,
    AwardCertificate = 8,
    ProjectProposal = 9,
}

impl GalleryTemplateId {
    /// All 10 gallery templates in deterministic display order.
    pub const ALL: [Self; 10] = [
        Self::ModernResume,
        Self::BusinessLetter,
        Self::ExecutiveReport,
        Self::ServiceInvoice,
        Self::Newsletter,
        Self::MeetingMinutes,
        Self::AcademicPaper,
        Self::EventFlyer,
        Self::AwardCertificate,
        Self::ProjectProposal,
    ];

    /// Stable machine-readable slug identifier for this template archetype.
    #[must_use]
    pub const fn slug(self) -> &'static str {
        match self {
            Self::ModernResume => "modern-resume",
            Self::BusinessLetter => "business-letter",
            Self::ExecutiveReport => "executive-report",
            Self::ServiceInvoice => "service-invoice",
            Self::Newsletter => "newsletter",
            Self::MeetingMinutes => "meeting-minutes",
            Self::AcademicPaper => "academic-paper",
            Self::EventFlyer => "event-flyer",
            Self::AwardCertificate => "award-certificate",
            Self::ProjectProposal => "project-proposal",
        }
    }

    /// Parses a template archetype from its stable slug string.
    #[must_use]
    pub fn from_slug(slug: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|id| id.slug().eq_ignore_ascii_case(slug.trim()))
    }

    const fn geom_kind(self) -> GeomKind {
        match self {
            Self::ServiceInvoice => GeomKind::NarrowBusiness,
            Self::AcademicPaper => GeomKind::Academic,
            Self::EventFlyer => GeomKind::Compact,
            Self::AwardCertificate => GeomKind::Landscape,
            Self::ProjectProposal => GeomKind::Handbook,
            _ => GeomKind::Standard,
        }
    }

    const fn accent_hex(self) -> &'static str {
        match self {
            Self::ModernResume => "1B365D",
            Self::BusinessLetter => "1E4D3B",
            Self::ExecutiveReport => "1A3C6E",
            Self::ServiceInvoice => "C84B31",
            Self::Newsletter => "7A1C32",
            Self::MeetingMinutes => "0F6A73",
            Self::AcademicPaper => "6B1D2B",
            Self::EventFlyer => "312E81",
            Self::AwardCertificate => "B8860B",
            Self::ProjectProposal => "065F46",
        }
    }
}

/// Localized metadata describing one starter `.dotx` template in a language folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GalleryTemplateSpec {
    pub id: GalleryTemplateId,
    pub lang_folder: &'static str,
    pub file_stem: String,
    pub file_name: String,
    pub title: String,
    pub category: String,
    pub format_label: String,
    pub paper_format_id: &'static str,
    pub landscape: bool,
    pub accent_hex: &'static str,
}

fn strip_posix_suffix(tag: &str) -> &str {
    let trimmed = tag.trim();
    let before_mod = trimmed.split_once('@').map_or(trimmed, |(p, _)| p);
    before_mod.split_once('.').map_or(before_mod, |(p, _)| p)
}

/// Normalizes a BCP-47 or POSIX language tag into one of [`GALLERY_LANGUAGE_TAGS`], defaulting to `"en"`.
#[must_use]
pub fn normalize_gallery_lang_folder(lang_tag: &str) -> &'static str {
    let base = strip_posix_suffix(lang_tag);
    if base.is_empty() {
        return "en";
    }
    let mut parts = base.split(['-', '_']).filter(|s| !s.is_empty());
    let Some(primary) = parts.next() else {
        return "en";
    };
    if primary.eq_ignore_ascii_case("en") {
        let region = parts.find(|sub| {
            (sub.len() == 2 && sub.bytes().all(|b| b.is_ascii_alphabetic()))
                || (sub.len() == 3 && sub.bytes().all(|b| b.is_ascii_digit()))
        });
        return match region {
            Some(r) if r.eq_ignore_ascii_case("GB") => "en-GB",
            _ => "en",
        };
    }
    if primary.eq_ignore_ascii_case("ar") {
        "ar"
    } else if primary.eq_ignore_ascii_case("de") {
        "de"
    } else if primary.eq_ignore_ascii_case("es") {
        "es"
    } else if primary.eq_ignore_ascii_case("fr") {
        "fr"
    } else if primary.eq_ignore_ascii_case("he") || primary.eq_ignore_ascii_case("iw") {
        "he"
    } else if primary.eq_ignore_ascii_case("hi") {
        "hi"
    } else if primary.eq_ignore_ascii_case("id") || primary.eq_ignore_ascii_case("in") {
        "id"
    } else if primary.eq_ignore_ascii_case("ja") {
        "ja"
    } else if primary.eq_ignore_ascii_case("ko") {
        "ko"
    } else if primary.eq_ignore_ascii_case("pl") {
        "pl"
    } else if primary.eq_ignore_ascii_case("pt") {
        "pt-BR"
    } else if primary.eq_ignore_ascii_case("ru") {
        "ru"
    } else if primary.eq_ignore_ascii_case("tr") {
        "tr"
    } else if primary.eq_ignore_ascii_case("zh") {
        "zh-CN"
    } else {
        "en"
    }
}

/// Returns metadata for all 10 starter `.dotx` templates in `lang_tag`.
#[must_use]
pub fn gallery_templates_for_lang(lang_tag: &str) -> Vec<GalleryTemplateSpec> {
    let folder = normalize_gallery_lang_folder(lang_tag);
    let copy = locale_strings_for_folder(folder);
    GalleryTemplateId::ALL
        .into_iter()
        .map(|id| {
            let meta = copy.meta_for(id);
            let geom = geom_for_kind(folder, id.geom_kind());
            let format_label = match id.geom_kind() {
                GeomKind::Compact => copy.format_labels.compact_portrait.clone(),
                GeomKind::Handbook => copy.format_labels.handbook_portrait.clone(),
                GeomKind::Landscape => copy.format_labels.landscape.clone(),
                GeomKind::Standard | GeomKind::NarrowBusiness | GeomKind::Academic => {
                    copy.format_labels.standard_portrait.clone()
                }
            };
            GalleryTemplateSpec {
                id,
                lang_folder: folder,
                file_stem: meta.file_stem.to_owned(),
                file_name: format!("{}.dotx", meta.file_stem),
                title: meta.title.to_owned(),
                category: meta.category.to_owned(),
                format_label,
                paper_format_id: geom.paper_format_id,
                landscape: geom.landscape,
                accent_hex: id.accent_hex(),
            }
        })
        .collect()
}

/// Looks up localized gallery template metadata matching `file_name` (case-insensitive).
#[must_use]
pub fn gallery_template_metadata_by_filename(
    lang_tag: &str,
    file_name: &str,
) -> Option<GalleryTemplateSpec> {
    gallery_templates_for_lang(lang_tag)
        .into_iter()
        .find(|spec| spec.file_name.eq_ignore_ascii_case(file_name))
}

/// Generates deterministic `.dotx` archive bytes for `(id, lang_tag)`.
pub fn build_gallery_template_dotx_bytes(
    id: GalleryTemplateId,
    lang_tag: &str,
) -> Result<Vec<u8>, StoreError> {
    let folder = normalize_gallery_lang_folder(lang_tag);
    let copy = locale_strings_for_folder(folder);
    match id {
        GalleryTemplateId::ModernResume => layouts_a::build_modern_resume(folder, copy),
        GalleryTemplateId::BusinessLetter => layouts_a::build_business_letter(folder, copy),
        GalleryTemplateId::ExecutiveReport => layouts_a::build_executive_report(folder, copy),
        GalleryTemplateId::ServiceInvoice => layouts_a::build_service_invoice(folder, copy),
        GalleryTemplateId::Newsletter => layouts_a::build_newsletter(folder, copy),
        GalleryTemplateId::MeetingMinutes => layouts_b::build_meeting_minutes(folder, copy),
        GalleryTemplateId::AcademicPaper => layouts_b::build_academic_paper(folder, copy),
        GalleryTemplateId::EventFlyer => layouts_b::build_event_flyer(folder, copy),
        GalleryTemplateId::AwardCertificate => layouts_b::build_award_certificate(folder, copy),
        GalleryTemplateId::ProjectProposal => layouts_b::build_project_proposal(folder, copy),
    }
}

/// Builds and parses an [`OoxmlPackage`] (`PackageKind::Template`) for `(id, lang_tag)`.
#[must_use]
pub fn build_gallery_template_dotx(id: GalleryTemplateId, lang_tag: &str) -> OoxmlPackage {
    let bytes = build_gallery_template_dotx_bytes(id, lang_tag)
        .expect("static gallery template bytes must build cleanly");
    let (pkg, warnings) = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT)
        .expect("static gallery template package must parse cleanly");
    debug_assert!(warnings.is_empty());
    pkg
}

#[cfg(test)]
mod tests;
