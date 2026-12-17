//! Pre-save loss scanner detecting OOXML features unsupported or degraded by Hancom HWPX (`.hwpx`).

use std::collections::BTreeSet;

use rocx_store::{NodeKind, OoxmlElement, OoxmlNode, OoxmlPackage, XmlNamespace, part_name_key};

const MAX_HWPX_LOSS_SCAN_DEPTH: usize = 64;
const MAX_FIELD_STACK_DEPTH: usize = 16;

const CHART_NS: &str = "http://schemas.openxmlformats.org/drawingml/2006/chart";
const DIAGRAM_NS: &str = "http://schemas.openxmlformats.org/drawingml/2006/diagram";
const WPG_NS: &str = "http://schemas.microsoft.com/office/word/2010/wordprocessingGroup";

const FORM_FIELD_CODES: &[&str] = &["FORMTEXT", "FORMCHECKBOX", "FORMDROPDOWN"];
const ADVANCED_FIELD_CODES: &[&str] = &[
    "TOC", "INDEX", "STYLEREF", "AUTONUM", "LISTNUM", "NOTEREF", "EQ", "IF", "XE", "TC",
];

/// High-level OOXML feature category stripped or degraded when saving a document as `.hwpx`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum HwpxLossCategory {
    /// Structured Document Tags (`w:sdt`) and legacy Word form fields (`w:ffData`, `FORM*`).
    ContentControlsAndForms,
    /// Office Math Markup Language equations (`m:oMath`, `m:oMathPara`).
    MathEquations,
    /// Vector shapes, VML, charts, SmartArt, watermarks, custom wrap polygons, and image flips.
    DrawingsAndShapes,
    /// Embedded OLE objects, ActiveX controls, and VBA macro parts.
    EmbeddedObjectsAndMacros,
    /// Comments and tracked revisions (`w:comment*`, `w:ins`, `w:del`, `*Change`).
    CommentsAndRevisions,
    /// Calculated fields (`TOC`, `INDEX`, etc.), page borders, line numbering, and vertical text.
    AdvancedSectionAndFieldFeatures,
}

impl HwpxLossCategory {
    /// Returns the stable camelCase identifier string for IPC/JSON reporting.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::ContentControlsAndForms => "contentControlsAndForms",
            Self::MathEquations => "mathEquations",
            Self::DrawingsAndShapes => "drawingsAndShapes",
            Self::EmbeddedObjectsAndMacros => "embeddedObjectsAndMacros",
            Self::CommentsAndRevisions => "commentsAndRevisions",
            Self::AdvancedSectionAndFieldFeatures => "advancedSectionAndFieldFeatures",
        }
    }

    /// Returns the `rocx-i18n` localization key describing this loss category.
    #[must_use]
    pub const fn i18n_key(self) -> &'static str {
        match self {
            Self::ContentControlsAndForms => "exportLoss.loss.contentControlsAndFields",
            Self::MathEquations => "exportLoss.loss.mathEquations",
            Self::DrawingsAndShapes => "exportLoss.loss.drawingsAndShapes",
            Self::EmbeddedObjectsAndMacros => "exportLoss.loss.embeddedObjectsAndMacros",
            Self::CommentsAndRevisions => "exportLoss.loss.commentsAndRevisions",
            Self::AdvancedSectionAndFieldFeatures => "exportLoss.loss.headersFootersAndSections",
        }
    }
}

/// Result of scanning an [`OoxmlPackage`] for OOXML features unsupported by `.hwpx`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct HwpxSaveInspection {
    /// Sorted, deduplicated list of feature categories lost or degraded on `.hwpx` save.
    pub categories: Vec<HwpxLossCategory>,
}

impl HwpxSaveInspection {
    /// Returns `true` when saving as `.hwpx` will strip or degrade one or more features.
    #[must_use]
    pub fn has_unsupported_formatting(&self) -> bool {
        !self.categories.is_empty()
    }
}

/// Inspects `pkg` before saving as `.hwpx` to report unsupported OOXML-only features.
#[must_use]
pub fn inspect_hwpx_save_loss(pkg: &OoxmlPackage) -> HwpxSaveInspection {
    let mut cats = BTreeSet::new();

    inspect_package_parts_and_rels(pkg, &mut cats);

    let main_id = pkg.main_part_id();
    for (part_id, part) in pkg.parts() {
        let key = part_name_key(part_id.as_str());
        if part_id == main_id {
            if elem_has_child_wml(&part.root, "background") {
                cats.insert(HwpxLossCategory::AdvancedSectionAndFieldFeatures);
            }
            let mut field_stack = Vec::new();
            inspect_element(&part.root, 0, &mut field_stack, &mut cats);
            flush_field_stack(&mut field_stack, &mut cats);
        } else if is_scannable_story_part(&key) {
            let mut field_stack = Vec::new();
            inspect_element(&part.root, 0, &mut field_stack, &mut cats);
            flush_field_stack(&mut field_stack, &mut cats);
        }
    }

    HwpxSaveInspection {
        categories: cats.into_iter().collect(),
    }
}

fn is_scannable_story_part(key: &str) -> bool {
    if !key.ends_with(".xml") {
        return false;
    }
    key == "word/footnotes.xml"
        || key == "word/endnotes.xml"
        || key.starts_with("word/header")
        || key.starts_with("word/footer")
}

fn is_supported_raster_media_key(key: &str) -> bool {
    let filename = key.rsplit('/').next().unwrap_or(key);
    let ext = filename.rsplit_once('.').map(|(_, ext)| ext);
    matches!(ext, Some("png" | "jpg" | "jpeg" | "gif" | "bmp" | "webp"))
}

fn inspect_package_parts_and_rels(pkg: &OoxmlPackage, cats: &mut BTreeSet<HwpxLossCategory>) {
    for part_id in pkg.raw_parts().keys().chain(pkg.parts().keys()) {
        let key = part_name_key(part_id.as_str());
        if key.starts_with("word/embeddings/")
            || key.starts_with("word/activex/")
            || key.ends_with("vbaproject.bin")
            || key.ends_with("vbadata.xml")
        {
            cats.insert(HwpxLossCategory::EmbeddedObjectsAndMacros);
        }
        if key.starts_with("word/charts/")
            || key.starts_with("word/diagrams/")
            || (key.starts_with("word/media/") && !is_supported_raster_media_key(&key))
        {
            cats.insert(HwpxLossCategory::DrawingsAndShapes);
        }
    }

    for (part_id, part) in pkg.parts() {
        if part_name_key(part_id.as_str()) == "word/comments.xml"
            && has_wml_descendant(&part.root, "comment", 0)
        {
            cats.insert(HwpxLossCategory::CommentsAndRevisions);
        }
    }

    for rel in pkg.relationships().all() {
        if rel.rel_type
            == "http://schemas.openxmlformats.org/officeDocument/2006/relationships/chart"
            || rel.rel_type.contains("/diagram")
        {
            cats.insert(HwpxLossCategory::DrawingsAndShapes);
        }
    }
}

fn inspect_element(
    elem: &OoxmlElement,
    depth: usize,
    field_stack: &mut Vec<(String, bool)>,
    cats: &mut BTreeSet<HwpxLossCategory>,
) {
    if depth > MAX_HWPX_LOSS_SCAN_DEPTH {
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
    cats: &mut BTreeSet<HwpxLossCategory>,
) {
    if depth > MAX_HWPX_LOSS_SCAN_DEPTH {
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
    cats: &mut BTreeSet<HwpxLossCategory>,
) {
    classify_forms_and_fields(elem, field_stack, cats);
    classify_math_and_embedded(elem, cats);
    classify_drawings_and_shapes(elem, cats);
    classify_comments_and_revisions(elem, cats);
}

fn classify_forms_and_fields(
    elem: &OoxmlElement,
    field_stack: &mut Vec<(String, bool)>,
    cats: &mut BTreeSet<HwpxLossCategory>,
) {
    if elem.kind == NodeKind::ContentControl || elem.is_wml("sdt") || elem.is_wml("ffData") {
        cats.insert(HwpxLossCategory::ContentControlsAndForms);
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
    cats: &mut BTreeSet<HwpxLossCategory>,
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

fn flush_field_stack(field_stack: &mut Vec<(String, bool)>, cats: &mut BTreeSet<HwpxLossCategory>) {
    while let Some((buf, active)) = field_stack.pop() {
        if active {
            inspect_field_instruction(&buf, cats);
        }
    }
}

fn inspect_field_instruction(instr: &str, cats: &mut BTreeSet<HwpxLossCategory>) {
    let Some(first) = instr.split_whitespace().next() else {
        return;
    };
    let upper = first.to_ascii_uppercase();
    if FORM_FIELD_CODES.contains(&upper.as_str()) {
        cats.insert(HwpxLossCategory::ContentControlsAndForms);
    }
    if ADVANCED_FIELD_CODES.contains(&upper.as_str()) {
        cats.insert(HwpxLossCategory::AdvancedSectionAndFieldFeatures);
    }
}

fn classify_math_and_embedded(elem: &OoxmlElement, cats: &mut BTreeSet<HwpxLossCategory>) {
    if elem.namespace == XmlNamespace::Omml {
        cats.insert(HwpxLossCategory::MathEquations);
    }
    if elem.is_wml("object") || elem.is_wml("control") {
        cats.insert(HwpxLossCategory::EmbeddedObjectsAndMacros);
    }
}

fn classify_drawings_and_shapes(elem: &OoxmlElement, cats: &mut BTreeSet<HwpxLossCategory>) {
    let ns_uri = elem.namespace.as_str();
    if elem.namespace == XmlNamespace::Wps
        || elem.namespace == XmlNamespace::Vml
        || elem.is_wml("pict")
        || ns_uri == WPG_NS
        || ns_uri == CHART_NS
        || ns_uri == DIAGRAM_NS
    {
        cats.insert(HwpxLossCategory::DrawingsAndShapes);
        return;
    }

    if elem.kind == NodeKind::DrawingWrapPolygon
        || (elem.namespace == XmlNamespace::Wp && elem.local_name.as_ref() == "wrapPolygon")
    {
        cats.insert(HwpxLossCategory::DrawingsAndShapes);
        return;
    }

    if elem.namespace == XmlNamespace::DrawingMl
        && elem.local_name.as_ref() == "graphicData"
        && matches!(
            elem.attr(&XmlNamespace::None, "uri"),
            Some(CHART_NS | DIAGRAM_NS)
        )
    {
        cats.insert(HwpxLossCategory::DrawingsAndShapes);
        return;
    }

    if is_watermark_marker(elem) || has_flipped_xfrm(elem) {
        cats.insert(HwpxLossCategory::DrawingsAndShapes);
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

fn classify_comments_and_revisions(elem: &OoxmlElement, cats: &mut BTreeSet<HwpxLossCategory>) {
    if matches!(
        elem.kind,
        NodeKind::RevisionInsert
            | NodeKind::RevisionDelete
            | NodeKind::RevisionMoveFrom
            | NodeKind::RevisionMoveTo
            | NodeKind::CommentRangeStart
            | NodeKind::CommentRangeEnd
            | NodeKind::CommentReference
    ) {
        cats.insert(HwpxLossCategory::CommentsAndRevisions);
        return;
    }
    if elem.namespace == XmlNamespace::Wml
        && matches!(
            elem.local_name.as_ref(),
            "ins"
                | "del"
                | "moveFrom"
                | "moveTo"
                | "rPrChange"
                | "pPrChange"
                | "tblPrChange"
                | "trPrChange"
                | "tcPrChange"
                | "sectPrChange"
                | "tblGridChange"
                | "commentRangeStart"
                | "commentRangeEnd"
                | "commentReference"
        )
    {
        cats.insert(HwpxLossCategory::CommentsAndRevisions);
    }
}

fn inspect_ppr_element(p_pr: &OoxmlElement, cats: &mut BTreeSet<HwpxLossCategory>) {
    for child in &p_pr.children {
        let Some(ce) = child.as_element() else {
            continue;
        };
        if ce.is_wml("rPr") || ce.kind == NodeKind::RunProperties {
            if ce.children.iter().filter_map(OoxmlNode::as_element).any(|c| {
                c.namespace == XmlNamespace::Wml
                    && matches!(
                        c.local_name.as_ref(),
                        "ins" | "del" | "moveFrom" | "moveTo" | "rPrChange"
                    )
            }) {
                cats.insert(HwpxLossCategory::CommentsAndRevisions);
            }
        } else if ce.is_wml("pPrChange") {
            cats.insert(HwpxLossCategory::CommentsAndRevisions);
        } else if ce.is_wml("sectPr") {
            inspect_sect_pr_element(ce, cats);
        }
    }
}

fn inspect_sect_pr_element(sect_pr: &OoxmlElement, cats: &mut BTreeSet<HwpxLossCategory>) {
    for child in &sect_pr.children {
        let Some(ce) = child.as_element() else {
            continue;
        };
        if ce.namespace != XmlNamespace::Wml {
            continue;
        }
        match ce.local_name.as_ref() {
            "pgBorders" | "lnNumType" => {
                cats.insert(HwpxLossCategory::AdvancedSectionAndFieldFeatures);
            }
            "textDirection"
                if matches!(
                    ce.wml_attr("val").map(str::trim),
                    Some("tbRl" | "btLr" | "tbRlV")
                ) =>
            {
                cats.insert(HwpxLossCategory::AdvancedSectionAndFieldFeatures);
            }
            "sectPrChange" => {
                cats.insert(HwpxLossCategory::CommentsAndRevisions);
            }
            _ => {}
        }
    }
}

fn elem_has_child_wml(elem: &OoxmlElement, local: &str) -> bool {
    elem.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .any(|ce| ce.is_wml(local))
}

fn has_wml_descendant(elem: &OoxmlElement, local: &str, depth: usize) -> bool {
    if depth > MAX_HWPX_LOSS_SCAN_DEPTH {
        return false;
    }
    elem.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .any(|ce| ce.is_wml(local) || has_wml_descendant(ce, local, depth + 1))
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
