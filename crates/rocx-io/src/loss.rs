//! Unified pre-export loss scanner across all supported document formats.

use std::collections::BTreeSet;

use rocx_store::{
    OoxmlElement, OoxmlNode, OoxmlPackage, XmlNamespace, has_vba_macros, part_name_key,
};

use crate::{FormatId, inspect_hwpx_save_loss, inspect_markdown_save_loss, inspect_odt_save_loss};

const MAX_LOSS_SCAN_DEPTH: usize = 64;
const CHART_NS: &str = "http://schemas.openxmlformats.org/drawingml/2006/chart";
const DIAGRAM_NS: &str = "http://schemas.openxmlformats.org/drawingml/2006/diagram";
const WPG_NS: &str = "http://schemas.microsoft.com/office/word/2010/wordprocessingGroup";
const FORM_FIELD_CODES: &[&str] = &["FORMTEXT", "FORMCHECKBOX", "FORMDROPDOWN"];
const ADVANCED_FIELD_CODES: &[&str] = &[
    "TOC", "INDEX", "STYLEREF", "AUTONUM", "LISTNUM", "NOTEREF", "EQ", "IF", "XE", "TC",
];

/// Structured export compatibility loss summary for one target format.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExportLossReport {
    /// Target export format inspected.
    pub format: FormatId,
    /// Stable camelCase loss category identifiers.
    pub categories: Vec<String>,
    /// Localization keys in `rocx-i18n` describing each reported loss category.
    pub i18n_keys: Vec<String>,
}

impl ExportLossReport {
    /// Returns `true` when exporting to `self.format` will strip or degrade one or more features.
    #[must_use]
    pub fn has_loss(&self) -> bool {
        !self.categories.is_empty()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
enum UnifiedLossCategory {
    StylesAndFormatting,
    HeadersFootersAndSections,
    DrawingsAndShapes,
    ContentControlsAndFields,
    MathEquations,
    CommentsAndRevisions,
    EmbeddedObjectsAndMacros,
}

impl UnifiedLossCategory {
    const fn as_str(self) -> &'static str {
        match self {
            Self::StylesAndFormatting => "stylesAndFormatting",
            Self::HeadersFootersAndSections => "headersFootersAndSections",
            Self::DrawingsAndShapes => "drawingsAndShapes",
            Self::ContentControlsAndFields => "contentControlsAndFields",
            Self::MathEquations => "mathEquations",
            Self::CommentsAndRevisions => "commentsAndRevisions",
            Self::EmbeddedObjectsAndMacros => "embeddedObjectsAndMacros",
        }
    }

    const fn i18n_key(self) -> &'static str {
        match self {
            Self::StylesAndFormatting => "exportLoss.loss.stylesAndFormatting",
            Self::HeadersFootersAndSections => "exportLoss.loss.headersFootersAndSections",
            Self::DrawingsAndShapes => "exportLoss.loss.drawingsAndShapes",
            Self::ContentControlsAndFields => "exportLoss.loss.contentControlsAndFields",
            Self::MathEquations => "exportLoss.loss.mathEquations",
            Self::CommentsAndRevisions => "exportLoss.loss.commentsAndRevisions",
            Self::EmbeddedObjectsAndMacros => "exportLoss.loss.embeddedObjectsAndMacros",
        }
    }
}

#[derive(Default)]
struct PackageSignals {
    has_formatting_or_styles: bool,
    has_tables: bool,
    has_hyperlinks: bool,
    has_notes: bool,
    has_raster_images: bool,
    has_shapes_or_charts: bool,
    has_embedded_or_macros: bool,
    has_math: bool,
    has_content_controls_or_forms: bool,
    has_non_hyperlink_field: bool,
    has_advanced_field: bool,
    has_comments_or_revisions: bool,
    has_headers_or_footers: bool,
    has_non_default_page_layout: bool,
    has_rtf_unsupported_section: bool,
    sect_pr_count: usize,
}

/// Inspects `pkg` before exporting to `format` to report unsupported features.
#[must_use]
pub fn inspect_format_export_loss(pkg: &OoxmlPackage, format: &FormatId) -> ExportLossReport {
    match format {
        FormatId::Markdown => {
            let md = inspect_markdown_save_loss(pkg);
            ExportLossReport {
                format: format.clone(),
                categories: md
                    .categories
                    .iter()
                    .map(|c| c.as_str().to_owned())
                    .collect(),
                i18n_keys: md
                    .categories
                    .iter()
                    .map(|c| c.i18n_key().to_owned())
                    .collect(),
            }
        }
        FormatId::Odt | FormatId::Fodt => {
            let odt = inspect_odt_save_loss(pkg);
            ExportLossReport {
                format: format.clone(),
                categories: odt
                    .categories
                    .iter()
                    .map(|c| c.as_str().to_owned())
                    .collect(),
                i18n_keys: odt
                    .categories
                    .iter()
                    .map(|c| c.i18n_key().to_owned())
                    .collect(),
            }
        }
        FormatId::Hwpx => {
            let hwpx = inspect_hwpx_save_loss(pkg);
            ExportLossReport {
                format: format.clone(),
                categories: hwpx
                    .categories
                    .iter()
                    .map(|c| c.as_str().to_owned())
                    .collect(),
                i18n_keys: hwpx
                    .categories
                    .iter()
                    .map(|c| c.i18n_key().to_owned())
                    .collect(),
            }
        }
        FormatId::PlainText | FormatId::Rtf | FormatId::Html | FormatId::Epub => {
            let signals = collect_package_signals(pkg);
            let cats = classify_loss_for_format(&signals, format);
            ExportLossReport {
                format: format.clone(),
                categories: cats.iter().map(|c| c.as_str().to_owned()).collect(),
                i18n_keys: cats.iter().map(|c| c.i18n_key().to_owned()).collect(),
            }
        }
        FormatId::Docx | FormatId::Dotx => {
            if has_vba_macros(pkg) {
                ExportLossReport {
                    format: format.clone(),
                    categories: vec![
                        UnifiedLossCategory::EmbeddedObjectsAndMacros
                            .as_str()
                            .to_owned(),
                    ],
                    i18n_keys: vec![
                        UnifiedLossCategory::EmbeddedObjectsAndMacros
                            .i18n_key()
                            .to_owned(),
                    ],
                }
            } else {
                ExportLossReport {
                    format: format.clone(),
                    categories: Vec::new(),
                    i18n_keys: Vec::new(),
                }
            }
        }
        FormatId::Docm
        | FormatId::Dotm
        | FormatId::Doc
        | FormatId::Wpd
        | FormatId::Pdf
        | FormatId::Custom(_) => ExportLossReport {
            format: format.clone(),
            categories: Vec::new(),
            i18n_keys: Vec::new(),
        },
    }
}

fn classify_loss_for_format(
    signals: &PackageSignals,
    format: &FormatId,
) -> BTreeSet<UnifiedLossCategory> {
    let mut cats = BTreeSet::new();
    if signals.has_math {
        cats.insert(UnifiedLossCategory::MathEquations);
    }
    if signals.has_embedded_or_macros {
        cats.insert(UnifiedLossCategory::EmbeddedObjectsAndMacros);
    }
    if signals.has_comments_or_revisions {
        cats.insert(UnifiedLossCategory::CommentsAndRevisions);
    }
    match format {
        FormatId::PlainText => classify_plain_text_loss(signals, &mut cats),
        FormatId::Rtf => classify_rtf_loss(signals, &mut cats),
        FormatId::Html | FormatId::Epub => classify_web_book_loss(signals, &mut cats),
        _ => {}
    }
    cats
}

fn classify_plain_text_loss(signals: &PackageSignals, cats: &mut BTreeSet<UnifiedLossCategory>) {
    if signals.has_formatting_or_styles
        || signals.has_tables
        || signals.has_hyperlinks
        || signals.has_notes
    {
        cats.insert(UnifiedLossCategory::StylesAndFormatting);
    }
    if signals.has_raster_images || signals.has_shapes_or_charts {
        cats.insert(UnifiedLossCategory::DrawingsAndShapes);
    }
    if signals.has_headers_or_footers
        || signals.has_non_default_page_layout
        || signals.sect_pr_count > 1
    {
        cats.insert(UnifiedLossCategory::HeadersFootersAndSections);
    }
    if signals.has_content_controls_or_forms || signals.has_non_hyperlink_field {
        cats.insert(UnifiedLossCategory::ContentControlsAndFields);
    }
}

fn classify_rtf_loss(signals: &PackageSignals, cats: &mut BTreeSet<UnifiedLossCategory>) {
    if signals.has_content_controls_or_forms || signals.has_advanced_field {
        cats.insert(UnifiedLossCategory::ContentControlsAndFields);
    }
    if signals.has_shapes_or_charts {
        cats.insert(UnifiedLossCategory::DrawingsAndShapes);
    }
    if signals.has_headers_or_footers
        || signals.has_rtf_unsupported_section
        || signals.sect_pr_count > 1
    {
        cats.insert(UnifiedLossCategory::HeadersFootersAndSections);
    }
}

fn classify_web_book_loss(signals: &PackageSignals, cats: &mut BTreeSet<UnifiedLossCategory>) {
    if signals.has_headers_or_footers
        || signals.has_non_default_page_layout
        || signals.sect_pr_count > 1
    {
        cats.insert(UnifiedLossCategory::HeadersFootersAndSections);
    }
    if signals.has_content_controls_or_forms || signals.has_non_hyperlink_field {
        cats.insert(UnifiedLossCategory::ContentControlsAndFields);
    }
    if signals.has_shapes_or_charts {
        cats.insert(UnifiedLossCategory::DrawingsAndShapes);
    }
}

fn collect_package_signals(pkg: &OoxmlPackage) -> PackageSignals {
    let mut signals = PackageSignals::default();
    scan_package_parts(pkg, &mut signals);
    scan_relationships(pkg, &mut signals);

    let main_id = pkg.main_part_id();
    for (part_id, part) in pkg.parts() {
        let key = part_name_key(part_id.as_str());
        if part_id == main_id {
            if elem_has_child_wml(&part.root, "background") {
                signals.has_non_default_page_layout = true;
            }
            scan_element_tree(&part.root, 0, &mut signals);
        } else if is_story_part(&key) {
            scan_element_tree(&part.root, 0, &mut signals);
        }
    }
    signals
}

fn scan_package_parts(pkg: &OoxmlPackage, signals: &mut PackageSignals) {
    for part_id in pkg.raw_parts().keys().chain(pkg.parts().keys()) {
        let key = part_name_key(part_id.as_str());
        if key.starts_with("word/embeddings/")
            || key.starts_with("word/activex/")
            || key.ends_with("vbaproject.bin")
            || key.ends_with("vbadata.xml")
        {
            signals.has_embedded_or_macros = true;
        } else if key.starts_with("word/charts/") || key.starts_with("word/diagrams/") {
            signals.has_shapes_or_charts = true;
        } else if key.starts_with("word/media/") {
            signals.has_raster_images = true;
        }
    }

    for (part_id, part) in pkg.parts() {
        let key = part_name_key(part_id.as_str());
        if key == "word/comments.xml" && has_wml_descendant(&part.root, "comment", 0) {
            signals.has_comments_or_revisions = true;
        } else if (key.starts_with("word/header") || key.starts_with("word/footer"))
            && key.ends_with(".xml")
            && header_footer_has_content(&part.root, 0)
        {
            signals.has_headers_or_footers = true;
        } else if key == "word/footnotes.xml" || key == "word/endnotes.xml" {
            scan_notes_part(&part.root, signals);
        }
    }
}

fn scan_relationships(pkg: &OoxmlPackage, signals: &mut PackageSignals) {
    for rel in pkg.relationships().all() {
        if rel.rel_type
            == "http://schemas.openxmlformats.org/officeDocument/2006/relationships/chart"
            || rel.rel_type.contains("/diagram")
        {
            signals.has_shapes_or_charts = true;
        }
    }
}

fn scan_notes_part(root: &OoxmlElement, signals: &mut PackageSignals) {
    for child in &root.children {
        let Some(el) = child.as_element() else {
            continue;
        };
        if !el.is_wml("footnote") && !el.is_wml("endnote") {
            continue;
        }
        let id = el.wml_attr("id").and_then(|s| s.trim().parse::<i32>().ok());
        let ntype = el.wml_attr("type").map(str::trim);
        if id.is_some_and(|v| v > 0)
            && !matches!(
                ntype,
                Some("separator" | "continuationSeparator" | "continuationNotice")
            )
        {
            signals.has_notes = true;
            scan_element_tree(el, 0, signals);
        }
    }
}

fn scan_element_tree(elem: &OoxmlElement, depth: usize, signals: &mut PackageSignals) {
    if depth > MAX_LOSS_SCAN_DEPTH {
        return;
    }
    classify_single_element(elem, signals);
    for child in &elem.children {
        if let Some(ce) = child.as_element() {
            scan_element_tree(ce, depth + 1, signals);
        }
    }
}

fn classify_single_element(elem: &OoxmlElement, signals: &mut PackageSignals) {
    if elem.namespace == XmlNamespace::Omml {
        signals.has_math = true;
        return;
    }
    if classify_shape_or_drawing(elem, signals) {
        return;
    }
    if elem.namespace != XmlNamespace::Wml {
        return;
    }
    classify_wml_element(elem, signals);
}

fn classify_shape_or_drawing(elem: &OoxmlElement, signals: &mut PackageSignals) -> bool {
    let ns_uri = elem.namespace.as_str();
    if elem.namespace == XmlNamespace::Wps
        || elem.namespace == XmlNamespace::Vml
        || elem.is_wml("pict")
        || ns_uri == WPG_NS
        || ns_uri == CHART_NS
        || ns_uri == DIAGRAM_NS
    {
        signals.has_shapes_or_charts = true;
        return true;
    }
    if elem.namespace == XmlNamespace::DrawingMl
        && elem.local_name.as_ref() == "graphicData"
        && matches!(
            elem.attr(&XmlNamespace::None, "uri"),
            Some(CHART_NS | DIAGRAM_NS)
        )
    {
        signals.has_shapes_or_charts = true;
        return true;
    }
    if elem.is_wml("drawing") {
        signals.has_raster_images = true;
        return false;
    }
    false
}

fn classify_wml_element(elem: &OoxmlElement, signals: &mut PackageSignals) {
    match elem.local_name.as_ref() {
        "tbl" => signals.has_tables = true,
        "hyperlink" => signals.has_hyperlinks = true,
        "footnoteReference" | "endnoteReference" => signals.has_notes = true,
        "object" | "control" => signals.has_embedded_or_macros = true,
        "sdt" | "ffData" => signals.has_content_controls_or_forms = true,
        "fldSimple" => {
            if let Some(instr) = elem.wml_attr("instr") {
                classify_field_instruction(instr, signals);
            }
        }
        "instrText" => classify_field_instruction(&collect_text(elem), signals),
        "pPr" => inspect_ppr_signals(elem, signals),
        "rPr" => inspect_rpr_signals(elem, signals),
        "sectPr" => {
            signals.sect_pr_count = signals.sect_pr_count.saturating_add(1);
            inspect_sect_pr_signals(elem, signals);
        }
        "bookmarkStart" if elem.wml_attr("name") != Some("_GoBack") => {
            signals.has_comments_or_revisions = true;
        }
        "ins" | "del" | "moveFrom" | "moveTo" | "rPrChange" | "pPrChange" | "tblPrChange"
        | "trPrChange" | "tcPrChange" | "sectPrChange" | "tblGridChange" | "commentRangeStart"
        | "commentRangeEnd" | "commentReference" => {
            signals.has_comments_or_revisions = true;
        }
        _ => {}
    }
}

fn classify_field_instruction(instr: &str, signals: &mut PackageSignals) {
    let Some(first) = instr.split_whitespace().next() else {
        return;
    };
    let upper = first.to_ascii_uppercase();
    if upper == "HYPERLINK" {
        signals.has_hyperlinks = true;
        return;
    }
    signals.has_non_hyperlink_field = true;
    if FORM_FIELD_CODES.contains(&upper.as_str()) {
        signals.has_content_controls_or_forms = true;
    }
    if ADVANCED_FIELD_CODES.contains(&upper.as_str()) {
        signals.has_advanced_field = true;
    }
}

fn inspect_ppr_signals(p_pr: &OoxmlElement, signals: &mut PackageSignals) {
    for child in &p_pr.children {
        let Some(ce) = child.as_element() else {
            continue;
        };
        if ce.namespace != XmlNamespace::Wml {
            continue;
        }
        match ce.local_name.as_ref() {
            "pStyle" => {
                if ce
                    .wml_attr("val")
                    .is_some_and(|v| !v.trim().eq_ignore_ascii_case("normal"))
                {
                    signals.has_formatting_or_styles = true;
                }
            }
            "outlineLvl" | "numPr" | "jc" | "ind" | "spacing" | "tabs" | "pBdr" | "shd"
            | "pageBreakBefore" | "keepNext" | "keepLines" | "bidi" | "framePr" => {
                signals.has_formatting_or_styles = true;
            }
            _ => {}
        }
    }
}

fn inspect_rpr_signals(r_pr: &OoxmlElement, signals: &mut PackageSignals) {
    for child in &r_pr.children {
        let Some(ce) = child.as_element() else {
            continue;
        };
        if ce.namespace != XmlNamespace::Wml {
            continue;
        }
        match ce.local_name.as_ref() {
            "b" | "bCs" | "i" | "iCs" | "u" | "strike" | "dstrike" | "vertAlign" | "color"
            | "highlight" | "shd" | "sz" | "szCs" | "rFonts" | "rStyle" => {
                signals.has_formatting_or_styles = true;
            }
            _ => {}
        }
    }
}

fn inspect_sect_pr_signals(sect_pr: &OoxmlElement, signals: &mut PackageSignals) {
    for child in &sect_pr.children {
        let Some(ce) = child.as_element() else {
            continue;
        };
        if ce.namespace != XmlNamespace::Wml {
            continue;
        }
        match ce.local_name.as_ref() {
            "pgSz" => check_pg_sz(ce, signals),
            "pgMar" => check_pg_mar(ce, signals),
            "cols" => {
                if ce
                    .wml_attr("num")
                    .and_then(|v| v.trim().parse::<u32>().ok())
                    .is_some_and(|n| n > 1)
                {
                    signals.has_non_default_page_layout = true;
                    signals.has_rtf_unsupported_section = true;
                }
            }
            "pgBorders" | "lnNumType" => {
                signals.has_non_default_page_layout = true;
                signals.has_rtf_unsupported_section = true;
            }
            "titlePg" => {
                signals.has_non_default_page_layout = true;
            }
            "textDirection"
                if matches!(
                    ce.wml_attr("val").map(str::trim),
                    Some("tbRl" | "btLr" | "tbRlV")
                ) =>
            {
                signals.has_non_default_page_layout = true;
                signals.has_rtf_unsupported_section = true;
            }
            "sectPrChange" => signals.has_comments_or_revisions = true,
            _ => {}
        }
    }
}

fn check_pg_sz(elem: &OoxmlElement, signals: &mut PackageSignals) {
    let orient_bad = elem.wml_attr("orient") == Some("landscape");
    let w = elem.wml_attr("w").map(str::trim);
    let h = elem.wml_attr("h").map(str::trim);
    let is_letter = w.is_none_or(|v| v == "12240") && h.is_none_or(|v| v == "15840");
    let is_a4 = w == Some("11906") && h == Some("16838");
    if orient_bad || !(is_letter || is_a4) {
        signals.has_non_default_page_layout = true;
    }
}

fn check_pg_mar(elem: &OoxmlElement, signals: &mut PackageSignals) {
    let vals: Vec<Option<&str>> = ["top", "right", "bottom", "left"]
        .into_iter()
        .map(|attr| elem.wml_attr(attr).map(str::trim))
        .collect();
    let is_standard = |target: &str| vals.iter().all(|v| v.is_none_or(|s| s == target));
    if !(is_standard("1440") || is_standard("1134") || is_standard("1417")) {
        signals.has_non_default_page_layout = true;
    }
}

fn is_story_part(key: &str) -> bool {
    key.ends_with(".xml") && (key.starts_with("word/header") || key.starts_with("word/footer"))
}

fn elem_has_child_wml(elem: &OoxmlElement, local: &str) -> bool {
    elem.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .any(|ce| ce.is_wml(local))
}

fn has_wml_descendant(elem: &OoxmlElement, local: &str, depth: usize) -> bool {
    if depth > MAX_LOSS_SCAN_DEPTH {
        return false;
    }
    elem.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .any(|ce| ce.is_wml(local) || has_wml_descendant(ce, local, depth + 1))
}

fn header_footer_has_content(elem: &OoxmlElement, depth: usize) -> bool {
    if depth > MAX_LOSS_SCAN_DEPTH {
        return false;
    }
    if elem.is_wml("drawing") || elem.is_wml("pict") || elem.namespace == XmlNamespace::Omml {
        return true;
    }
    for child in &elem.children {
        match child {
            OoxmlNode::Text(txt) if elem.is_wml("t") && !txt.value.trim().is_empty() => {
                return true;
            }
            OoxmlNode::Element(ce) if header_footer_has_content(ce, depth + 1) => return true,
            _ => {}
        }
    }
    false
}

fn collect_text(elem: &OoxmlElement) -> String {
    let mut out = String::new();
    for child in &elem.children {
        if let Some(txt) = child.as_text() {
            out.push_str(&txt.value);
        }
    }
    out
}

#[cfg(test)]
mod tests;
