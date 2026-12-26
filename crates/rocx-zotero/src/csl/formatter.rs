//! Document-wide CSL 1.0.2 formatter driven by `hayagriva` with built-in fallback.

use hayagriva::citationberg::taxonomy::Locator;
use hayagriva::citationberg::{
    FontStyle, FontVariant, FontWeight, IndependentStyle, LocaleCode, LocaleFile, TextDecoration,
    VerticalAlign,
};
use hayagriva::{
    BibliographyDriver, BibliographyRequest, CitationItem, CitationRequest, CitePurpose, ElemChild,
    Entry, Formatted, LocatorPayload, SpecificLocator,
};
use rocx_contracts::{
    ZoteroBibOptions, ZoteroCitationCluster, ZoteroCitationItem, ZoteroLocatorLabel,
    ZoteroStyledParagraph, ZoteroStyledRun, sanitize_hyperlink_url,
};

use crate::csl::fallback::format_with_builtin_style;
use crate::csl::hayagriva_entry::csl_json_to_hayagriva_entry;
use crate::csl::html_runs::runs_to_plain_text;
use crate::csl::registry::{ResolvedCslStyle, validate_csl_xml_bounds};
use crate::error::ZoteroError;

/// Output of formatting all citation clusters and the bibliography for a document.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CslDocumentFormatOutput {
    /// Formatted rich-text runs for each input citation cluster (same order/length).
    pub cluster_runs: Vec<Vec<ZoteroStyledRun>>,
    /// Plain-text representation for each input citation cluster (same order/length).
    pub cluster_plain: Vec<String>,
    /// Sorted bibliography entry paragraphs.
    pub bibliography: Vec<ZoteroStyledParagraph>,
    /// `true` when the built-in 6-style fallback ran instead of a full `.csl` XML style.
    pub used_fallback: bool,
}

fn to_citationberg_locator(label: ZoteroLocatorLabel) -> Locator {
    match label {
        ZoteroLocatorLabel::Page => Locator::Page,
        ZoteroLocatorLabel::Book => Locator::Book,
        ZoteroLocatorLabel::Chapter => Locator::Chapter,
        ZoteroLocatorLabel::Column => Locator::Column,
        ZoteroLocatorLabel::Figure => Locator::Figure,
        ZoteroLocatorLabel::Folio => Locator::Folio,
        ZoteroLocatorLabel::Issue => Locator::Issue,
        ZoteroLocatorLabel::Line => Locator::Line,
        ZoteroLocatorLabel::Note => Locator::Note,
        ZoteroLocatorLabel::Opus => Locator::Opus,
        ZoteroLocatorLabel::Part => Locator::Part,
        ZoteroLocatorLabel::Paragraph => Locator::Paragraph,
        ZoteroLocatorLabel::Section => Locator::Section,
        ZoteroLocatorLabel::SubVerbo => Locator::SubVerbo,
        ZoteroLocatorLabel::Verse => Locator::Verse,
        ZoteroLocatorLabel::Volume => Locator::Volume,
    }
}

fn merge_push_run(out: &mut Vec<ZoteroStyledRun>, run: ZoteroStyledRun) {
    if run.text.is_empty() {
        return;
    }

    if let Some(last) = out.last_mut()
        && last.bold == run.bold
        && last.italic == run.italic
        && last.underline == run.underline
        && last.superscript == run.superscript
        && last.subscript == run.subscript
        && last.small_caps == run.small_caps
        && last.hyperlink_url == run.hyperlink_url
    {
        last.text.push_str(&run.text);
        return;
    }

    out.push(run);
}

fn push_formatted(formatted: &Formatted, hyperlink: Option<&str>, out: &mut Vec<ZoteroStyledRun>) {
    let f = formatted.formatting;
    let run = ZoteroStyledRun {
        text: formatted.text.clone(),
        bold: f.font_weight == FontWeight::Bold,
        italic: f.font_style == FontStyle::Italic,
        underline: f.text_decoration == TextDecoration::Underline,
        superscript: f.vertical_align == VerticalAlign::Sup,
        subscript: f.vertical_align == VerticalAlign::Sub,
        small_caps: f.font_variant == FontVariant::SmallCaps,
        hyperlink_url: hyperlink.and_then(sanitize_hyperlink_url),
    };

    merge_push_run(out, run);
}

fn elem_children_to_runs(children: &[ElemChild], out: &mut Vec<ZoteroStyledRun>) {
    for child in children {
        match child {
            ElemChild::Text(f) => push_formatted(f, None, out),
            ElemChild::Elem(el) => elem_children_to_runs(&el.children.0, out),
            ElemChild::Markup(m) => merge_push_run(out, ZoteroStyledRun::plain(m.clone())),
            ElemChild::Link { text, url } => push_formatted(text, Some(url.as_str()), out),
            ElemChild::Transparent { .. } => {}
        }
    }
}

fn build_citation_item<'a>(
    item: &'a ZoteroCitationItem,
    entry: &'a Entry,
) -> CitationItem<'a, Entry> {
    let locator = item
        .locator
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .map(|loc| {
            let label = to_citationberg_locator(item.label.unwrap_or(ZoteroLocatorLabel::Page));
            SpecificLocator(label, LocatorPayload::Str(loc))
        });
    let purpose = item.suppress_author.then_some(CitePurpose::Year);

    CitationItem::new(entry, locator, None, false, purpose)
}

fn apply_cluster_affixes(cluster: &ZoteroCitationCluster, runs: &mut Vec<ZoteroStyledRun>) {
    let first_prefix = cluster
        .citation_items
        .first()
        .and_then(|i| i.prefix.as_deref())
        .filter(|s| !s.is_empty());
    let last_suffix = cluster
        .citation_items
        .last()
        .and_then(|i| i.suffix.as_deref())
        .filter(|s| !s.is_empty());

    if let Some(pre) = first_prefix {
        runs.insert(0, ZoteroStyledRun::plain(pre));
    }

    if let Some(suf) = last_suffix {
        merge_push_run(runs, ZoteroStyledRun::plain(suf));
    }
}

fn format_with_hayagriva(
    clusters: &[ZoteroCitationCluster],
    style_xml: &str,
    locale_xml: Option<&str>,
    locale: &str,
) -> Result<CslDocumentFormatOutput, ZoteroError> {
    validate_csl_xml_bounds(style_xml)?;
    let style = IndependentStyle::from_xml(style_xml)
        .map_err(|err| ZoteroError::CslStyle(format!("invalid CSL style XML: {err}")))?;
    let mut locales = Vec::new();

    if let Some(lxml) = locale_xml
        && validate_csl_xml_bounds(lxml).is_ok()
        && let Ok(lf) = LocaleFile::from_xml(lxml)
    {
        locales.push(lf.into());
    }

    let owned_entries: Vec<Vec<Option<Entry>>> = clusters
        .iter()
        .enumerate()
        .map(|(ci, cluster)| {
            cluster
                .citation_items
                .iter()
                .enumerate()
                .map(|(ii, item)| {
                    csl_json_to_hayagriva_entry(&item.item_data, &format!("z_{ci}_{ii}"))
                })
                .collect()
        })
        .collect();
    let mut driver = BibliographyDriver::new();

    for (ci, cluster) in clusters.iter().enumerate() {
        let req_items: Vec<_> = cluster
            .citation_items
            .iter()
            .enumerate()
            .filter_map(|(ii, item)| {
                owned_entries[ci][ii]
                    .as_ref()
                    .map(|entry| build_citation_item(item, entry))
            })
            .collect();

        if !req_items.is_empty() {
            driver.citation(CitationRequest::from_items(req_items, &style, &locales));
        }
    }

    let locale_code = (!locale.trim().is_empty()).then(|| LocaleCode(locale.trim().to_owned()));
    let rendered = driver.finish(BibliographyRequest {
        style: &style,
        locale: locale_code,
        locale_files: &locales,
    });
    let mut cluster_runs = Vec::with_capacity(rendered.citations.len());
    let mut cluster_plain = Vec::with_capacity(rendered.citations.len());

    for (idx, c) in rendered.citations.iter().enumerate() {
        let mut runs = Vec::new();
        elem_children_to_runs(&c.citation.0, &mut runs);

        if let Some(cluster) = clusters.get(idx) {
            apply_cluster_affixes(cluster, &mut runs);
        }

        cluster_plain.push(runs_to_plain_text(&runs));
        cluster_runs.push(runs);
    }

    let hanging = style
        .bibliography
        .as_ref()
        .is_some_and(|b| b.hanging_indent)
        .then_some(720);
    let mut bibliography = Vec::new();

    if let Some(bib) = rendered.bibliography {
        for item in &bib.items {
            let mut runs = Vec::new();

            if let Some(ref first_field) = item.first_field {
                elem_children_to_runs(std::slice::from_ref(first_field), &mut runs);
                merge_push_run(&mut runs, ZoteroStyledRun::plain(" "));
            }

            elem_children_to_runs(&item.content.0, &mut runs);
            bibliography.push(ZoteroStyledParagraph {
                runs,
                style_id: Some("Bibliography".to_owned()),
                hanging_indent_twips: hanging,
            });
        }
    }

    Ok(CslDocumentFormatOutput {
        cluster_runs,
        cluster_plain,
        bibliography,
        used_fallback: false,
    })
}

/// Formats all citation clusters and bibliography entries using the resolved CSL style.
pub fn format_document_citations(
    clusters: &[ZoteroCitationCluster],
    bib_opts: Option<&ZoteroBibOptions>,
    style: &ResolvedCslStyle,
    locale: &str,
) -> Result<CslDocumentFormatOutput, ZoteroError> {
    match style {
        ResolvedCslStyle::CslXml {
            xml, locale_xml, ..
        } => format_with_hayagriva(clusters, xml, locale_xml.as_deref(), locale),
        ResolvedCslStyle::Builtin { style, .. } => {
            Ok(format_with_builtin_style(clusters, bib_opts, *style))
        }
    }
}
