//! Pre-save loss scanner detecting OOXML features unsupported by OpenDocument Text (`.odt`).

use std::collections::BTreeSet;

use rocx_store::{
    NodeKind, OoxmlElement, OoxmlNode, OoxmlPackage, XmlNamespace, part_name_key, settings_part_id,
};

const MAX_ODT_LOSS_SCAN_DEPTH: usize = 64;
const MAX_FIELD_STACK_DEPTH: usize = 16;

const CHART_NS: &str = "http://schemas.openxmlformats.org/drawingml/2006/chart";
const DIAGRAM_NS: &str = "http://schemas.openxmlformats.org/drawingml/2006/diagram";
const WPG_NS: &str = "http://schemas.microsoft.com/office/word/2010/wordprocessingGroup";

const FORM_FIELD_CODES: &[&str] = &["FORMTEXT", "FORMCHECKBOX", "FORMDROPDOWN"];
const ADVANCED_FIELD_CODES: &[&str] = &[
    "TOC", "INDEX", "STYLEREF", "AUTONUM", "LISTNUM", "NOTEREF", "EQ", "IF", "XE", "TC",
];

/// High-level OOXML feature category stripped or degraded when saving a document as `.odt`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum OdtLossCategory {
    /// Structured Document Tags (`w:sdt`) and legacy Word form fields (`w:ffData`, `FORM*`).
    ContentControlsAndForms,
    /// Office Math Markup Language equations (`m:oMath`, `m:oMathPara`).
    MathEquations,
    /// Vector shapes, VML, charts, SmartArt, watermarks, custom wrap polygons, and image flips.
    DrawingsAndShapes,
    /// Embedded OLE objects, ActiveX controls, and VBA macro parts.
    EmbeddedObjectsAndMacros,
    /// Word document protection restrictions and attached `.dotx` template links.
    DocumentProtectionAndTemplates,
    /// Complex/calculated fields (`TOC`, `STYLEREF`, etc.) and vertical text.
    AdvancedSectionAndFieldFeatures,
    /// Tracked moves, table/row/cell/section property revisions, and paragraph-mark revisions.
    AdvancedReviewAndTracking,
}

impl OdtLossCategory {
    /// Returns the stable camelCase identifier string for IPC/JSON reporting.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::ContentControlsAndForms => "contentControlsAndForms",
            Self::MathEquations => "mathEquations",
            Self::DrawingsAndShapes => "drawingsAndShapes",
            Self::EmbeddedObjectsAndMacros => "embeddedObjectsAndMacros",
            Self::DocumentProtectionAndTemplates => "documentProtectionAndTemplates",
            Self::AdvancedSectionAndFieldFeatures => "advancedSectionAndFieldFeatures",
            Self::AdvancedReviewAndTracking => "advancedReviewAndTracking",
        }
    }

    /// Returns the `rocx-i18n` localization key describing this loss category.
    #[must_use]
    pub const fn i18n_key(self) -> &'static str {
        match self {
            Self::ContentControlsAndForms => "odtSave.loss.contentControlsAndForms",
            Self::MathEquations => "odtSave.loss.mathEquations",
            Self::DrawingsAndShapes => "odtSave.loss.drawingsAndShapes",
            Self::EmbeddedObjectsAndMacros => "odtSave.loss.embeddedObjectsAndMacros",
            Self::DocumentProtectionAndTemplates => "odtSave.loss.documentProtectionAndTemplates",
            Self::AdvancedSectionAndFieldFeatures => "odtSave.loss.advancedSectionAndFieldFeatures",
            Self::AdvancedReviewAndTracking => "odtSave.loss.advancedReviewAndTracking",
        }
    }
}

/// Result of scanning an [`OoxmlPackage`] for OOXML features unsupported by `.odt`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct OdtSaveInspection {
    /// Sorted, deduplicated list of feature categories lost or degraded on `.odt` save.
    pub categories: Vec<OdtLossCategory>,
}

impl OdtSaveInspection {
    /// Returns `true` when saving as `.odt` will strip or degrade one or more features.
    #[must_use]
    pub fn has_unsupported_formatting(&self) -> bool {
        !self.categories.is_empty()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct LnNumSig {
    count_by: String,
    distance: String,
    restart: String,
}

/// Inspects `pkg` before saving as `.odt` to report unsupported OOXML-only features.
#[must_use]
pub fn inspect_odt_save_loss(pkg: &OoxmlPackage) -> OdtSaveInspection {
    let mut cats = BTreeSet::new();

    inspect_package_parts_and_rels(pkg, &mut cats);
    inspect_settings_part(pkg, &mut cats);

    let main_id = pkg.main_part_id();
    for (part_id, part) in pkg.parts() {
        let key = part_name_key(part_id.as_str());
        if part_id == main_id || is_scannable_story_part(&key) {
            let mut field_stack = Vec::new();
            inspect_element(&part.root, 0, &mut field_stack, &mut cats);
            flush_field_stack(&mut field_stack, &mut cats);
        }
    }
    if let Some(main_part) = pkg.part(main_id) {
        let mut line_nums = Vec::new();
        collect_section_line_nums(&main_part.root, 0, &mut line_nums);
        if line_nums.len() > 1
            && line_nums.iter().any(Option::is_some)
            && line_nums.windows(2).any(|w| w[0] != w[1])
        {
            cats.insert(OdtLossCategory::AdvancedSectionAndFieldFeatures);
        }
    }

    OdtSaveInspection {
        categories: cats.into_iter().collect(),
    }
}

fn collect_section_line_nums(elem: &OoxmlElement, depth: usize, out: &mut Vec<Option<LnNumSig>>) {
    if depth > MAX_ODT_LOSS_SCAN_DEPTH {
        return;
    }
    if elem.is_wml("sectPr") {
        let sig = elem
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|c| c.is_wml("lnNumType"))
            .map(|ln| LnNumSig {
                count_by: ln.wml_attr("countBy").unwrap_or("1").trim().to_owned(),
                distance: ln.wml_attr("distance").unwrap_or("").trim().to_owned(),
                restart: ln
                    .wml_attr("restart")
                    .unwrap_or("continuous")
                    .trim()
                    .to_owned(),
            });
        out.push(sig);
        return;
    }
    for child in &elem.children {
        if let Some(ce) = child.as_element() {
            collect_section_line_nums(ce, depth + 1, out);
        }
    }
}

fn is_scannable_story_part(key: &str) -> bool {
    if !key.ends_with(".xml") {
        return false;
    }
    key == "word/footnotes.xml"
        || key == "word/endnotes.xml"
        || key == "word/comments.xml"
        || key.starts_with("word/header")
        || key.starts_with("word/footer")
}

fn inspect_package_parts_and_rels(pkg: &OoxmlPackage, cats: &mut BTreeSet<OdtLossCategory>) {
    for part_id in pkg.raw_parts().keys().chain(pkg.parts().keys()) {
        let key = part_name_key(part_id.as_str());
        if key.starts_with("word/embeddings/")
            || key.starts_with("word/activex/")
            || key.ends_with("vbaproject.bin")
            || key.ends_with("vbadata.xml")
        {
            cats.insert(OdtLossCategory::EmbeddedObjectsAndMacros);
        }
        if key.starts_with("word/charts/") || key.starts_with("word/diagrams/") {
            cats.insert(OdtLossCategory::DrawingsAndShapes);
        }
    }

    for rel in pkg.relationships().all() {
        if rel.rel_type
            == "http://schemas.openxmlformats.org/officeDocument/2006/relationships/chart"
            || rel.rel_type.contains("/diagram")
        {
            cats.insert(OdtLossCategory::DrawingsAndShapes);
        }
    }
}

fn inspect_settings_part(pkg: &OoxmlPackage, cats: &mut BTreeSet<OdtLossCategory>) {
    let Some(settings_id) = settings_part_id(pkg) else {
        return;
    };
    let Some(settings_part) = pkg.part(&settings_id) else {
        return;
    };
    scan_settings_tree(&settings_part.root, 0, cats);
}

fn scan_settings_tree(elem: &OoxmlElement, depth: usize, cats: &mut BTreeSet<OdtLossCategory>) {
    if depth > MAX_ODT_LOSS_SCAN_DEPTH {
        return;
    }
    if elem.is_wml("documentProtection") || elem.is_wml("attachedTemplate") {
        cats.insert(OdtLossCategory::DocumentProtectionAndTemplates);
    }
    for child in &elem.children {
        if let Some(ce) = child.as_element() {
            scan_settings_tree(ce, depth + 1, cats);
        }
    }
}

fn inspect_element(
    elem: &OoxmlElement,
    depth: usize,
    field_stack: &mut Vec<(String, bool)>,
    cats: &mut BTreeSet<OdtLossCategory>,
) {
    if depth > MAX_ODT_LOSS_SCAN_DEPTH {
        return;
    }

    if elem.is_wml("p") || elem.kind == NodeKind::Paragraph {
        let mut local_stack = Vec::new();
        inspect_children(&elem.children, depth + 1, &mut local_stack, cats);
        flush_field_stack(&mut local_stack, cats);
        return;
    }

    classify_element(elem, field_stack, cats);

    if elem.kind == NodeKind::ParagraphProperties || elem.is_wml("pPr") {
        inspect_ppr_element(elem, cats);
        return;
    }

    if elem.is_wml("sectPr") {
        inspect_sect_pr_element(elem, cats);
        return;
    }

    inspect_children(&elem.children, depth + 1, field_stack, cats);
}

fn inspect_children(
    children: &[OoxmlNode],
    depth: usize,
    field_stack: &mut Vec<(String, bool)>,
    cats: &mut BTreeSet<OdtLossCategory>,
) {
    if depth > MAX_ODT_LOSS_SCAN_DEPTH {
        return;
    }
    for child in children {
        if let Some(ce) = child.as_element() {
            inspect_element(ce, depth, field_stack, cats);
        }
    }
}

fn classify_element(
    elem: &OoxmlElement,
    field_stack: &mut Vec<(String, bool)>,
    cats: &mut BTreeSet<OdtLossCategory>,
) {
    classify_forms_and_fields(elem, field_stack, cats);
    classify_math_and_embedded(elem, cats);
    classify_drawings_and_shapes(elem, cats);
    classify_advanced_revisions(elem, cats);
}

fn classify_forms_and_fields(
    elem: &OoxmlElement,
    field_stack: &mut Vec<(String, bool)>,
    cats: &mut BTreeSet<OdtLossCategory>,
) {
    if elem.kind == NodeKind::ContentControl || elem.is_wml("sdt") || elem.is_wml("ffData") {
        cats.insert(OdtLossCategory::ContentControlsAndForms);
    }
    if (elem.kind == NodeKind::FldSimple || elem.is_wml("fldSimple"))
        && let Some(instr) = elem.wml_attr("instr")
    {
        inspect_field_instruction(instr, cats);
    }
    if elem.kind == NodeKind::FldChar || elem.is_wml("fldChar") {
        handle_fld_char(elem, field_stack, cats);
    }
    if elem.kind == NodeKind::InstrText || elem.is_wml("instrText") {
        let text = collect_element_text(elem);
        if let Some((buf, true)) = field_stack.last_mut() {
            buf.push_str(&text);
        } else {
            inspect_field_instruction(&text, cats);
        }
    }
}

fn handle_fld_char(
    elem: &OoxmlElement,
    field_stack: &mut Vec<(String, bool)>,
    cats: &mut BTreeSet<OdtLossCategory>,
) {
    match elem.wml_attr("fldCharType").map(str::trim) {
        Some("begin") if field_stack.len() < MAX_FIELD_STACK_DEPTH => {
            field_stack.push((String::new(), true));
        }
        Some("separate") => {
            if let Some((buf, active)) = field_stack.last_mut() {
                if *active {
                    inspect_field_instruction(buf, cats);
                }
                *active = false;
            }
        }
        Some("end") => {
            if let Some((buf, active)) = field_stack.pop()
                && active
            {
                inspect_field_instruction(&buf, cats);
            }
        }
        _ => {}
    }
}

fn flush_field_stack(field_stack: &mut Vec<(String, bool)>, cats: &mut BTreeSet<OdtLossCategory>) {
    while let Some((buf, active)) = field_stack.pop() {
        if active {
            inspect_field_instruction(&buf, cats);
        }
    }
}

fn inspect_field_instruction(instr: &str, cats: &mut BTreeSet<OdtLossCategory>) {
    let Some(first) = instr.split_whitespace().next() else {
        return;
    };
    let upper = first.to_ascii_uppercase();
    if FORM_FIELD_CODES.contains(&upper.as_str()) {
        cats.insert(OdtLossCategory::ContentControlsAndForms);
    }
    if ADVANCED_FIELD_CODES.contains(&upper.as_str()) {
        cats.insert(OdtLossCategory::AdvancedSectionAndFieldFeatures);
    }
}

fn classify_math_and_embedded(elem: &OoxmlElement, cats: &mut BTreeSet<OdtLossCategory>) {
    if elem.namespace == XmlNamespace::Omml {
        cats.insert(OdtLossCategory::MathEquations);
    }
    if elem.is_wml("object") || elem.is_wml("control") {
        cats.insert(OdtLossCategory::EmbeddedObjectsAndMacros);
    }
}

fn classify_drawings_and_shapes(elem: &OoxmlElement, cats: &mut BTreeSet<OdtLossCategory>) {
    let ns_uri = elem.namespace.as_str();
    if elem.namespace == XmlNamespace::Wps
        || elem.namespace == XmlNamespace::Vml
        || elem.is_wml("pict")
        || ns_uri == WPG_NS
        || ns_uri == CHART_NS
        || ns_uri == DIAGRAM_NS
    {
        cats.insert(OdtLossCategory::DrawingsAndShapes);
        return;
    }

    if elem.kind == NodeKind::DrawingWrapPolygon
        || (elem.namespace == XmlNamespace::Wp && elem.local_name.as_ref() == "wrapPolygon")
    {
        cats.insert(OdtLossCategory::DrawingsAndShapes);
        return;
    }

    if elem.namespace == XmlNamespace::DrawingMl
        && elem.local_name.as_ref() == "graphicData"
        && matches!(
            elem.attr(&XmlNamespace::None, "uri"),
            Some(CHART_NS | DIAGRAM_NS)
        )
    {
        cats.insert(OdtLossCategory::DrawingsAndShapes);
        return;
    }

    if is_watermark_marker(elem) || has_flipped_xfrm(elem) {
        cats.insert(OdtLossCategory::DrawingsAndShapes);
    }
}

fn is_watermark_marker(elem: &OoxmlElement) -> bool {
    if elem.kind == NodeKind::DrawingDocPr
        || (elem.namespace == XmlNamespace::Wp && elem.local_name.as_ref() == "docPr")
    {
        return elem.attr(&XmlNamespace::None, "name").is_some_and(|name| {
            let lower = name.to_ascii_lowercase();
            lower.contains("powerpluswatermark")
                || lower.contains("wordpicturewatermark")
                || lower.starts_with("watermark")
        });
    }
    false
}

fn has_flipped_xfrm(elem: &OoxmlElement) -> bool {
    if elem.kind != NodeKind::PictureTransform
        && !(elem.namespace == XmlNamespace::DrawingMl && elem.local_name.as_ref() == "xfrm")
    {
        return false;
    }
    ["flipH", "flipV"].into_iter().any(|attr| {
        elem.attr(&XmlNamespace::None, attr)
            .map(str::trim)
            .is_some_and(|val| val == "1" || val.eq_ignore_ascii_case("true"))
    })
}

fn classify_advanced_revisions(elem: &OoxmlElement, cats: &mut BTreeSet<OdtLossCategory>) {
    if matches!(
        elem.kind,
        NodeKind::RevisionMoveFrom | NodeKind::RevisionMoveTo
    ) {
        cats.insert(OdtLossCategory::AdvancedReviewAndTracking);
        return;
    }
    if elem.namespace == XmlNamespace::Wml
        && matches!(
            elem.local_name.as_ref(),
            "moveFrom" | "moveTo" | "tblPrChange" | "trPrChange" | "tcPrChange" | "sectPrChange"
        )
    {
        cats.insert(OdtLossCategory::AdvancedReviewAndTracking);
    }
}

fn inspect_ppr_element(p_pr: &OoxmlElement, cats: &mut BTreeSet<OdtLossCategory>) {
    for child in &p_pr.children {
        let Some(ce) = child.as_element() else {
            continue;
        };
        if ce.kind == NodeKind::RunProperties || ce.is_wml("rPr") {
            inspect_para_mark_rpr(ce, cats);
        } else if ce.is_wml("sectPr") {
            inspect_sect_pr_element(ce, cats);
        }
    }
}

fn inspect_para_mark_rpr(r_pr: &OoxmlElement, cats: &mut BTreeSet<OdtLossCategory>) {
    let has_mark_rev = r_pr
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .any(|ce| {
            matches!(
                ce.kind,
                NodeKind::RevisionInsert
                    | NodeKind::RevisionDelete
                    | NodeKind::RevisionMoveFrom
                    | NodeKind::RevisionMoveTo
            ) || (ce.namespace == XmlNamespace::Wml
                && matches!(
                    ce.local_name.as_ref(),
                    "ins" | "del" | "moveFrom" | "moveTo"
                ))
        });
    if has_mark_rev {
        cats.insert(OdtLossCategory::AdvancedReviewAndTracking);
    }
}

fn inspect_sect_pr_element(sect_pr: &OoxmlElement, cats: &mut BTreeSet<OdtLossCategory>) {
    for child in &sect_pr.children {
        let Some(ce) = child.as_element() else {
            continue;
        };
        if ce.namespace != XmlNamespace::Wml {
            continue;
        }
        match ce.local_name.as_ref() {
            "textDirection" => {
                if matches!(
                    ce.wml_attr("val").map(str::trim),
                    Some("tbRl" | "btLr" | "tbRlV")
                ) {
                    cats.insert(OdtLossCategory::AdvancedSectionAndFieldFeatures);
                }
            }
            "pgBorders" => {
                let non_default_display = matches!(
                    ce.wml_attr("display").map(str::trim),
                    Some("firstPage" | "notFirstPage")
                );
                let non_default_offset = ce.wml_attr("offsetFrom").map(str::trim) == Some("text");
                let non_default_z = ce.wml_attr("zOrder").map(str::trim) == Some("back");
                if non_default_display || non_default_offset || non_default_z {
                    cats.insert(OdtLossCategory::AdvancedSectionAndFieldFeatures);
                }
            }
            "lnNumType" => {
                let non_default_start = ce
                    .wml_attr("start")
                    .map(str::trim)
                    .is_some_and(|s| !s.is_empty() && s != "1");
                let new_section_restart =
                    ce.wml_attr("restart").map(str::trim) == Some("newSection");
                if non_default_start || new_section_restart {
                    cats.insert(OdtLossCategory::AdvancedSectionAndFieldFeatures);
                }
            }
            "sectPrChange" => {
                cats.insert(OdtLossCategory::AdvancedReviewAndTracking);
            }
            _ => {}
        }
    }
}

fn collect_element_text(elem: &OoxmlElement) -> String {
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
