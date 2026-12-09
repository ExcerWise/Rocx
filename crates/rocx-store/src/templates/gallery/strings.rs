//! Embedded UTF-8 localized copy packs for the 10 built-in `.dotx` starter templates.

use std::collections::BTreeMap;
use std::sync::LazyLock;

use serde::Deserialize;

use super::{GALLERY_LANGUAGE_TAGS, GalleryTemplateId};

/// Localized short labels for the four template paper geometries.
#[derive(Debug, Clone, Deserialize)]
pub struct FormatLabels {
    pub standard_portrait: String,
    pub compact_portrait: String,
    pub handbook_portrait: String,
    pub landscape: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ModernResumeCopy {
    pub file_stem: String,
    pub title: String,
    pub category: String,
    pub description: String,
    pub full_name: String,
    pub headline: String,
    pub contact_heading: String,
    pub email: String,
    pub phone: String,
    pub location: String,
    pub website: String,
    pub skills_heading: String,
    pub skills: Vec<String>,
    pub languages_heading: String,
    pub languages: Vec<String>,
    pub certifications_heading: String,
    pub certifications: Vec<String>,
    pub summary_heading: String,
    pub summary_body: String,
    pub experience_heading: String,
    pub exp1_role: String,
    pub exp1_period: String,
    pub exp1_bullets: Vec<String>,
    pub exp2_role: String,
    pub exp2_period: String,
    pub exp2_bullets: Vec<String>,
    pub education_heading: String,
    pub education_degree: String,
    pub education_period: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct BusinessLetterCopy {
    pub file_stem: String,
    pub title: String,
    pub category: String,
    pub description: String,
    pub sender_company: String,
    pub sender_tagline: String,
    pub sender_address: String,
    pub sender_contact: String,
    pub date_line: String,
    pub recipient_name: String,
    pub recipient_title: String,
    pub recipient_company: String,
    pub recipient_address: String,
    pub subject: String,
    pub salutation: String,
    pub body_paragraphs: Vec<String>,
    pub closing: String,
    pub signer_name: String,
    pub signer_role: String,
    pub footer_note: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ExecutiveReportCopy {
    pub file_stem: String,
    pub title: String,
    pub category: String,
    pub description: String,
    pub cover_kicker: String,
    pub cover_title: String,
    pub cover_subtitle: String,
    pub meta_prepared_for_label: String,
    pub meta_prepared_for_val: String,
    pub meta_author_label: String,
    pub meta_author_val: String,
    pub meta_date_label: String,
    pub meta_date_val: String,
    pub meta_version_label: String,
    pub meta_version_val: String,
    pub header_text: String,
    pub footer_label: String,
    pub page_label: String,
    pub of_label: String,
    pub exec_summary_heading: String,
    pub callout_title: String,
    pub callout_body: String,
    pub analysis_heading: String,
    pub analysis_body: String,
    pub kpi_heading: String,
    pub kpi_headers: [String; 4],
    pub kpi_rows: Vec<[String; 4]>,
    pub findings_heading: String,
    pub findings: Vec<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ServiceInvoiceCopy {
    pub file_stem: String,
    pub title: String,
    pub category: String,
    pub description: String,
    pub company_name: String,
    pub company_address: String,
    pub company_contact: String,
    pub invoice_badge: String,
    pub bill_to_heading: String,
    pub client_name: String,
    pub client_address: String,
    pub client_email: String,
    pub meta_heading: String,
    pub invoice_no_label: String,
    pub invoice_no_val: String,
    pub issue_date_label: String,
    pub issue_date_val: String,
    pub due_date_label: String,
    pub due_date_val: String,
    pub po_label: String,
    pub po_val: String,
    pub table_headers: [String; 4],
    pub line_items: Vec<[String; 4]>,
    pub subtotal_label: String,
    pub subtotal_val: String,
    pub tax_label: String,
    pub tax_val: String,
    pub total_label: String,
    pub total_val: String,
    pub terms_heading: String,
    pub terms_body: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct NewsletterCopy {
    pub file_stem: String,
    pub title: String,
    pub category: String,
    pub description: String,
    pub masthead_title: String,
    pub masthead_subtitle: String,
    pub issue_line: String,
    pub lead_heading: String,
    pub lead_paragraphs: Vec<String>,
    pub spotlight_title: String,
    pub spotlight_body: String,
    pub side_heading: String,
    pub side_paragraphs: Vec<String>,
    pub footer_note: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct MeetingMinutesCopy {
    pub file_stem: String,
    pub title: String,
    pub category: String,
    pub description: String,
    pub header_kicker: String,
    pub doc_title: String,
    pub meta_date_label: String,
    pub meta_date_val: String,
    pub meta_time_label: String,
    pub meta_time_val: String,
    pub meta_location_label: String,
    pub meta_location_val: String,
    pub meta_chair_label: String,
    pub meta_chair_val: String,
    pub meta_recorder_label: String,
    pub meta_recorder_val: String,
    pub meta_attendees_label: String,
    pub meta_attendees_val: String,
    pub agenda_heading: String,
    pub agenda_items: Vec<String>,
    pub decisions_heading: String,
    pub decisions_body: String,
    pub actions_heading: String,
    pub actions_headers: [String; 4],
    pub actions_rows: Vec<[String; 4]>,
    pub next_meeting_note: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct AcademicPaperCopy {
    pub file_stem: String,
    pub title: String,
    pub category: String,
    pub description: String,
    pub running_header: String,
    pub paper_title: String,
    pub authors: String,
    pub affiliation: String,
    pub abstract_heading: String,
    pub abstract_body: String,
    pub keywords_line: String,
    pub sec1_heading: String,
    pub sec1_body: String,
    pub sec2_heading: String,
    pub sec2_body: String,
    pub table_caption: String,
    pub table_headers: [String; 3],
    pub table_rows: Vec<[String; 3]>,
    pub sec3_heading: String,
    pub sec3_body: String,
    pub references_heading: String,
    pub references: Vec<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct EventFlyerCopy {
    pub file_stem: String,
    pub title: String,
    pub category: String,
    pub description: String,
    pub kicker: String,
    pub headline: String,
    pub subheadline: String,
    pub when_label: String,
    pub when_value: String,
    pub where_label: String,
    pub where_value: String,
    pub highlights_heading: String,
    pub highlights: Vec<String>,
    pub cta_text: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct AwardCertificateCopy {
    pub file_stem: String,
    pub title: String,
    pub category: String,
    pub description: String,
    pub org_name: String,
    pub title_text: String,
    pub subtitle_text: String,
    pub presented_to_label: String,
    pub recipient_name: String,
    pub citation_body: String,
    pub date_label: String,
    pub date_val: String,
    pub signature_label: String,
    pub signature_val: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ProjectProposalCopy {
    pub file_stem: String,
    pub title: String,
    pub category: String,
    pub description: String,
    pub kicker: String,
    pub doc_title: String,
    pub subtitle: String,
    pub meta_client_label: String,
    pub meta_client_val: String,
    pub meta_ref_label: String,
    pub meta_ref_val: String,
    pub meta_lead_label: String,
    pub meta_lead_val: String,
    pub meta_date_label: String,
    pub meta_date_val: String,
    pub sec_overview_heading: String,
    pub sec_overview_body: String,
    pub sec_objectives_heading: String,
    pub objectives: Vec<String>,
    pub sec_milestones_heading: String,
    pub milestone_headers: [String; 4],
    pub milestone_rows: Vec<[String; 4]>,
    pub sec_signoff_heading: String,
    pub signoff_note: String,
    pub footer_note: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct TemplatesCollectionCopy {
    pub modern_resume: ModernResumeCopy,
    pub business_letter: BusinessLetterCopy,
    pub executive_report: ExecutiveReportCopy,
    pub service_invoice: ServiceInvoiceCopy,
    pub newsletter: NewsletterCopy,
    pub meeting_minutes: MeetingMinutesCopy,
    pub academic_paper: AcademicPaperCopy,
    pub event_flyer: EventFlyerCopy,
    pub award_certificate: AwardCertificateCopy,
    pub project_proposal: ProjectProposalCopy,
}

/// Complete localized copy pack for one template language subfolder.
#[derive(Debug, Clone, Deserialize)]
pub struct LocaleTemplateStrings {
    pub locale: String,
    pub ooxml_lang: String,
    pub format_labels: FormatLabels,
    pub templates: TemplatesCollectionCopy,
}

/// Summary metadata extracted uniformly for any [`GalleryTemplateId`].
pub struct TemplateMetaRef<'a> {
    pub file_stem: &'a str,
    pub title: &'a str,
    pub category: &'a str,
    pub description: &'a str,
}

impl LocaleTemplateStrings {
    /// Returns uniform metadata `(file_stem, title, category, description)` for `id`.
    #[must_use]
    pub fn meta_for(&self, id: GalleryTemplateId) -> TemplateMetaRef<'_> {
        let t = &self.templates;
        match id {
            GalleryTemplateId::ModernResume => TemplateMetaRef {
                file_stem: &t.modern_resume.file_stem,
                title: &t.modern_resume.title,
                category: &t.modern_resume.category,
                description: &t.modern_resume.description,
            },
            GalleryTemplateId::BusinessLetter => TemplateMetaRef {
                file_stem: &t.business_letter.file_stem,
                title: &t.business_letter.title,
                category: &t.business_letter.category,
                description: &t.business_letter.description,
            },
            GalleryTemplateId::ExecutiveReport => TemplateMetaRef {
                file_stem: &t.executive_report.file_stem,
                title: &t.executive_report.title,
                category: &t.executive_report.category,
                description: &t.executive_report.description,
            },
            GalleryTemplateId::ServiceInvoice => TemplateMetaRef {
                file_stem: &t.service_invoice.file_stem,
                title: &t.service_invoice.title,
                category: &t.service_invoice.category,
                description: &t.service_invoice.description,
            },
            GalleryTemplateId::Newsletter => TemplateMetaRef {
                file_stem: &t.newsletter.file_stem,
                title: &t.newsletter.title,
                category: &t.newsletter.category,
                description: &t.newsletter.description,
            },
            GalleryTemplateId::MeetingMinutes => TemplateMetaRef {
                file_stem: &t.meeting_minutes.file_stem,
                title: &t.meeting_minutes.title,
                category: &t.meeting_minutes.category,
                description: &t.meeting_minutes.description,
            },
            GalleryTemplateId::AcademicPaper => TemplateMetaRef {
                file_stem: &t.academic_paper.file_stem,
                title: &t.academic_paper.title,
                category: &t.academic_paper.category,
                description: &t.academic_paper.description,
            },
            GalleryTemplateId::EventFlyer => TemplateMetaRef {
                file_stem: &t.event_flyer.file_stem,
                title: &t.event_flyer.title,
                category: &t.event_flyer.category,
                description: &t.event_flyer.description,
            },
            GalleryTemplateId::AwardCertificate => TemplateMetaRef {
                file_stem: &t.award_certificate.file_stem,
                title: &t.award_certificate.title,
                category: &t.award_certificate.category,
                description: &t.award_certificate.description,
            },
            GalleryTemplateId::ProjectProposal => TemplateMetaRef {
                file_stem: &t.project_proposal.file_stem,
                title: &t.project_proposal.title,
                category: &t.project_proposal.category,
                description: &t.project_proposal.description,
            },
        }
    }
}

fn raw_template_locale_json(folder: &str) -> Option<&'static str> {
    match folder {
        "ar" => Some(include_str!(
            "../../../assets/template_locales/ar.json"
        )),
        "de" => Some(include_str!(
            "../../../assets/template_locales/de.json"
        )),
        "en" => Some(include_str!(
            "../../../assets/template_locales/en.json"
        )),
        "en-GB" => Some(include_str!(
            "../../../assets/template_locales/en-GB.json"
        )),
        "es" => Some(include_str!(
            "../../../assets/template_locales/es.json"
        )),
        "fr" => Some(include_str!(
            "../../../assets/template_locales/fr.json"
        )),
        "he" => Some(include_str!(
            "../../../assets/template_locales/he.json"
        )),
        "hi" => Some(include_str!(
            "../../../assets/template_locales/hi.json"
        )),
        "id" => Some(include_str!(
            "../../../assets/template_locales/id.json"
        )),
        "ja" => Some(include_str!(
            "../../../assets/template_locales/ja.json"
        )),
        "ko" => Some(include_str!(
            "../../../assets/template_locales/ko.json"
        )),
        "pl" => Some(include_str!(
            "../../../assets/template_locales/pl.json"
        )),
        "pt-BR" => Some(include_str!(
            "../../../assets/template_locales/pt-BR.json"
        )),
        "ru" => Some(include_str!(
            "../../../assets/template_locales/ru.json"
        )),
        "tr" => Some(include_str!(
            "../../../assets/template_locales/tr.json"
        )),
        "zh-CN" => Some(include_str!(
            "../../../assets/template_locales/zh-CN.json"
        )),
        _ => None,
    }
}

static LOCALE_PACKS: LazyLock<BTreeMap<&'static str, LocaleTemplateStrings>> =
    LazyLock::new(|| {
        let mut map = BTreeMap::new();
        for tag in GALLERY_LANGUAGE_TAGS {
            let raw = raw_template_locale_json(tag)
                .unwrap_or_else(|| panic!("missing embedded template locale JSON for `{tag}`"));
            let parsed: LocaleTemplateStrings = serde_json::from_str(raw)
                .unwrap_or_else(|e| panic!("invalid template locale JSON `{tag}`: {e}"));
            map.insert(tag, parsed);
        }
        map
    });

/// Returns the parsed localized template copy pack for normalized folder tag `folder`.
#[must_use]
pub fn locale_strings_for_folder(folder: &str) -> &'static LocaleTemplateStrings {
    LOCALE_PACKS
        .get(folder)
        .or_else(|| LOCALE_PACKS.get("en"))
        .expect("embedded en template locale pack must exist")
}
