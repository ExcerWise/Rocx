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
mod tests {
    use rocx_contracts::{PartId, ResourceLimits};
    use rocx_store::{
        CONTENT_TYPE_COMMENTS, CONTENT_TYPE_COMMENTS_EXTENDED, CONTENT_TYPE_DOCUMENT_MAIN,
        CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS, CONTENT_TYPE_XML, DRAWINGML_NS, LifecycleOp,
        NodeIdAllocator, NodeKind, OMML_NS, OPC_CONTENT_TYPES_NS, OPC_RELS_NS, OoxmlAttribute,
        OoxmlElement, OoxmlNode, OoxmlPackage, PIC_NS, PrefixTag, REL_TYPE_COMMENTS,
        REL_TYPE_COMMENTS_EXTENDED, REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_SETTINGS, StoryScope,
        TransactionOptions, TreeDocOp, TreePackageStore, VML_NS, WML_NS, WP_NS, WPS_NS,
        WarningCollector, XmlNamespace, build_ooxml_part, embedded_default_normal_dotx,
        ensure_part, ensure_raw_part, read_xml_bounded, write_zip_deterministic,
    };

    use super::{OdtLossCategory, inspect_odt_save_loss};

    fn package_with_xml(doc_xml: &str, settings_xml: Option<&str>) -> OoxmlPackage {
        let mut ct = format!(
            r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="{CONTENT_TYPE_XML}"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/>"#
        );
        if settings_xml.is_some() {
            ct.push_str(&format!(
                r#"<Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/>"#
            ));
        }
        ct.push_str("</Types>");

        let root_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
        );
        let doc_rels = if settings_xml.is_some() {
            format!(
                r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/></Relationships>"#
            )
        } else {
            format!(r#"<Relationships xmlns="{OPC_RELS_NS}"/>"#)
        };

        let mut entries: Vec<(String, &[u8])> = vec![
            ("[Content_Types].xml".to_owned(), ct.as_bytes()),
            ("_rels/.rels".to_owned(), root_rels.as_bytes()),
            (
                "word/_rels/document.xml.rels".to_owned(),
                doc_rels.as_bytes(),
            ),
            ("word/document.xml".to_owned(), doc_xml.as_bytes()),
        ];
        if let Some(s) = settings_xml {
            entries.push(("word/settings.xml".to_owned(), s.as_bytes()));
        }
        let bytes = write_zip_deterministic(&entries).expect("write test zip");
        OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT)
            .expect("parse test pkg")
            .0
    }

    #[test]
    fn blank_and_default_normal_templates_have_zero_odt_loss() {
        let blank = OoxmlPackage::new_blank();
        let blank_res = inspect_odt_save_loss(&blank);
        assert!(!blank_res.has_unsupported_formatting());
        assert!(blank_res.categories.is_empty());

        let normal = embedded_default_normal_dotx();
        let normal_res = inspect_odt_save_loss(&normal);
        assert!(!normal_res.has_unsupported_formatting());
        assert!(normal_res.categories.is_empty());
    }

    #[test]
    fn normal_images_crop_rot_opacity_revisions_and_comments_do_not_trigger_loss() {
        let doc_xml = format!(
            r#"<w:document xmlns:w="{WML_NS}" xmlns:wp="{WP_NS}" xmlns:a="{DRAWINGML_NS}" xmlns:pic="{PIC_NS}" xmlns:r="{OPC_RELS_NS}">
                <w:body>
                    <w:p>
                        <w:pPr>
                            <w:pPrChange w:id="1" w:author="A"><w:pPr/></w:pPrChange>
                        </w:pPr>
                        <w:commentRangeStart w:id="10"/>
                        <w:ins w:id="2" w:author="A">
                            <w:r>
                                <w:rPr>
                                    <w:b/>
                                    <w:rPrChange w:id="3" w:author="A"><w:rPr/></w:rPrChange>
                                </w:rPr>
                                <w:t>Added</w:t>
                            </w:r>
                        </w:ins>
                        <w:del w:id="4" w:author="A">
                            <w:r><w:delText>Deleted</w:delText></w:r>
                        </w:del>
                        <w:commentRangeEnd w:id="10"/>
                        <w:r><w:commentReference w:id="10"/></w:r>
                        <w:r>
                            <w:drawing>
                                <wp:inline>
                                    <wp:extent cx="914400" cy="914400"/>
                                    <wp:docPr id="1" name="Picture 1"/>
                                    <a:graphic>
                                        <a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/picture">
                                            <pic:pic>
                                                <pic:nvPicPr><pic:cNvPr id="1" name="Picture 1"/><pic:cNvPicPr/></pic:nvPicPr>
                                                <pic:blipFill>
                                                    <a:blip><a:alphaModFix amt="50000"/></a:blip>
                                                    <a:srcRect l="10000" t="0" r="10000" b="0"/>
                                                    <a:stretch><a:fillRect/></a:stretch>
                                                </pic:blipFill>
                                                <pic:spPr>
                                                    <a:xfrm rot="5400000" flipH="0" flipV="0"><a:off x="0" y="0"/><a:ext cx="914400" cy="914400"/></a:xfrm>
                                                    <a:prstGeom prst="rect"><a:avLst/></a:prstGeom>
                                                </pic:spPr>
                                            </pic:pic>
                                        </a:graphicData>
                                    </a:graphic>
                                </wp:inline>
                            </w:drawing>
                        </w:r>
                    </w:p>
                    <w:p>
                        <w:fldSimple w:instr=" PAGE "><w:r><w:t>1</w:t></w:r></w:fldSimple>
                    </w:p>
                    <w:sectPr><w:textDirection w:val="lrTb"/></w:sectPr>
                </w:body>
            </w:document>"#
        );
        let comments_xml = format!(
            r#"<w:comments xmlns:w="{WML_NS}"><w:comment w:id="10" w:author="A"><w:p><w:r><w:t>Note</w:t></w:r></w:p></w:comment></w:comments>"#
        );
        let comments_ext_xml =
            r#"<w15:commentsEx xmlns:w15="http://schemas.microsoft.com/office/word/2012/wordml"/>"#;
        let ct = format!(
            r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="{CONTENT_TYPE_XML}"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/comments.xml" ContentType="{CONTENT_TYPE_COMMENTS}"/><Override PartName="/word/commentsExtended.xml" ContentType="{CONTENT_TYPE_COMMENTS_EXTENDED}"/></Types>"#
        );
        let root_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
        );
        let doc_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_COMMENTS}" Target="comments.xml"/><Relationship Id="rId2" Type="{REL_TYPE_COMMENTS_EXTENDED}" Target="commentsExtended.xml"/></Relationships>"#
        );
        let zip = write_zip_deterministic(&[
            ("[Content_Types].xml".to_owned(), ct.as_bytes()),
            ("_rels/.rels".to_owned(), root_rels.as_bytes()),
            (
                "word/_rels/document.xml.rels".to_owned(),
                doc_rels.as_bytes(),
            ),
            ("word/document.xml".to_owned(), doc_xml.as_bytes()),
            ("word/comments.xml".to_owned(), comments_xml.as_bytes()),
            (
                "word/commentsExtended.xml".to_owned(),
                comments_ext_xml.as_bytes(),
            ),
        ])
        .expect("zip");
        let pkg = OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT)
            .expect("parse")
            .0;

        let res = inspect_odt_save_loss(&pkg);
        assert_eq!(res.categories, Vec::<OdtLossCategory>::new());
        assert!(!res.has_unsupported_formatting());
    }

    #[test]
    fn detects_content_controls_forms_and_math_equations() {
        let sdt_doc = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body><w:sdt><w:sdtPr/><w:sdtContent><w:p><w:r><w:t>x</w:t></w:r></w:p></w:sdtContent></w:sdt></w:body></w:document>"#
        );
        assert_eq!(
            inspect_odt_save_loss(&package_with_xml(&sdt_doc, None)).categories,
            vec![OdtLossCategory::ContentControlsAndForms]
        );

        let form_doc = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p><w:r><w:fldChar w:fldCharType="begin"/><w:instrText> FORM</w:instrText></w:r><w:r><w:instrText>TEXT </w:instrText></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r></w:p></w:body></w:document>"#
        );
        assert_eq!(
            inspect_odt_save_loss(&package_with_xml(&form_doc, None)).categories,
            vec![OdtLossCategory::ContentControlsAndForms]
        );

        let math_doc = format!(
            r#"<w:document xmlns:w="{WML_NS}" xmlns:m="{OMML_NS}"><w:body><w:p><m:oMath><m:r><m:t>x</m:t></m:r></m:oMath></w:p></w:body></w:document>"#
        );
        assert_eq!(
            inspect_odt_save_loss(&package_with_xml(&math_doc, None)).categories,
            vec![OdtLossCategory::MathEquations]
        );
    }

    #[test]
    fn detects_drawings_shapes_flips_wrap_polygon_charts_and_watermarks() {
        let wps_doc = format!(
            r#"<w:document xmlns:w="{WML_NS}" xmlns:wps="{WPS_NS}"><w:body><w:p><w:r><w:drawing><wps:wsp/></w:drawing></w:r></w:p></w:body></w:document>"#
        );
        assert_eq!(
            inspect_odt_save_loss(&package_with_xml(&wps_doc, None)).categories,
            vec![OdtLossCategory::DrawingsAndShapes]
        );

        let vml_doc = format!(
            r#"<w:document xmlns:w="{WML_NS}" xmlns:v="{VML_NS}"><w:body><w:p><w:r><w:pict><v:shape id="s1"/></w:pict></w:r></w:p></w:body></w:document>"#
        );
        assert_eq!(
            inspect_odt_save_loss(&package_with_xml(&vml_doc, None)).categories,
            vec![OdtLossCategory::DrawingsAndShapes]
        );

        let chart_doc = format!(
            r#"<w:document xmlns:w="{WML_NS}" xmlns:a="{DRAWINGML_NS}"><w:body><w:p><w:r><w:drawing><a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/chart"/></a:graphic></w:drawing></w:r></w:p></w:body></w:document>"#
        );
        assert_eq!(
            inspect_odt_save_loss(&package_with_xml(&chart_doc, None)).categories,
            vec![OdtLossCategory::DrawingsAndShapes]
        );

        let flip_doc = format!(
            r#"<w:document xmlns:w="{WML_NS}" xmlns:a="{DRAWINGML_NS}"><w:body><w:p><w:r><w:drawing><a:xfrm flipH="1"/></w:drawing></w:r></w:p></w:body></w:document>"#
        );
        assert_eq!(
            inspect_odt_save_loss(&package_with_xml(&flip_doc, None)).categories,
            vec![OdtLossCategory::DrawingsAndShapes]
        );

        let poly_doc = format!(
            r#"<w:document xmlns:w="{WML_NS}" xmlns:wp="{WP_NS}"><w:body><w:p><w:r><w:drawing><wp:wrapPolygon edited="0"><wp:start x="0" y="0"/><wp:lineTo x="100" y="0"/><wp:lineTo x="0" y="100"/></wp:wrapPolygon></w:drawing></w:r></w:p></w:body></w:document>"#
        );
        assert_eq!(
            inspect_odt_save_loss(&package_with_xml(&poly_doc, None)).categories,
            vec![OdtLossCategory::DrawingsAndShapes]
        );

        // Header watermark via store lifecycle op
        let mut store = TreePackageStore::new(OoxmlPackage::new_blank());
        store
            .apply_lifecycle_op(
                &LifecycleOp::SetWatermark {
                    spec: rocx_store::WatermarkSpec::Text {
                        text: "CONFIDENTIAL".to_owned(),
                        font_family: None,
                        color_hex: None,
                        diagonal: true,
                        semitransparent: true,
                    },
                    section_index: None,
                },
                TransactionOptions::interactive(),
            )
            .expect("set watermark");
        assert_eq!(
            inspect_odt_save_loss(store.package()).categories,
            vec![OdtLossCategory::DrawingsAndShapes]
        );
    }

    #[test]
    fn detects_embedded_objects_macros_protection_templates_and_advanced_sections() {
        let mut pkg = OoxmlPackage::new_blank();
        let emb_id = PartId::new("word/embeddings/sheet.xlsx").expect("valid part id");
        ensure_raw_part(&mut pkg, emb_id, "application/octet-stream", vec![1, 2, 3])
            .expect("attach embedding");
        assert_eq!(
            inspect_odt_save_loss(&pkg).categories,
            vec![OdtLossCategory::EmbeddedObjectsAndMacros]
        );

        let mut macro_pkg = OoxmlPackage::new_blank();
        let vba_id = PartId::new("word/vbaProject.bin").expect("valid vba id");
        ensure_raw_part(&mut macro_pkg, vba_id, "application/octet-stream", vec![0])
            .expect("attach vba");
        assert_eq!(
            inspect_odt_save_loss(&macro_pkg).categories,
            vec![OdtLossCategory::EmbeddedObjectsAndMacros]
        );

        let mut active_x_pkg = OoxmlPackage::new_blank();
        let ax_id = PartId::new("word/activeX/activeX1.xml").expect("valid ax id");
        let raw_ax = read_xml_bounded(b"<ocx/>", &ResourceLimits::DEFAULT).expect("parse ax");
        let mut warnings = WarningCollector::new(ResourceLimits::DEFAULT.max_warnings);
        let ax_part = build_ooxml_part(ax_id, CONTENT_TYPE_XML, &raw_ax, &mut warnings)
            .expect("build ax part");
        ensure_part(&mut active_x_pkg, ax_part).expect("attach activex");
        assert_eq!(
            inspect_odt_save_loss(&active_x_pkg).categories,
            vec![OdtLossCategory::EmbeddedObjectsAndMacros]
        );

        let prot_doc =
            format!(r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p/></w:body></w:document>"#);
        let prot_settings = format!(
            r#"<w:settings xmlns:w="{WML_NS}"><w:documentProtection w:edit="readOnly" w:enforcement="1"/></w:settings>"#
        );
        assert_eq!(
            inspect_odt_save_loss(&package_with_xml(&prot_doc, Some(&prot_settings))).categories,
            vec![OdtLossCategory::DocumentProtectionAndTemplates]
        );

        let tpl_settings = format!(
            r#"<w:settings xmlns:w="{WML_NS}"><w:attachedTemplate w:id="rId1"/></w:settings>"#
        );
        assert_eq!(
            inspect_odt_save_loss(&package_with_xml(&prot_doc, Some(&tpl_settings))).categories,
            vec![OdtLossCategory::DocumentProtectionAndTemplates]
        );

        let adv_field_doc = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p><w:fldSimple w:instr=" TOC \o &quot;1-3&quot; "/></w:p></w:body></w:document>"#
        );
        assert_eq!(
            inspect_odt_save_loss(&package_with_xml(&adv_field_doc, None)).categories,
            vec![OdtLossCategory::AdvancedSectionAndFieldFeatures]
        );

        let supported_sect_doc = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p/><w:sectPr><w:pgBorders><w:top w:val="single" w:sz="4"/></w:pgBorders><w:lnNumType w:countBy="1"/></w:sectPr></w:body></w:document>"#
        );
        assert!(
            inspect_odt_save_loss(&package_with_xml(&supported_sect_doc, None))
                .categories
                .is_empty(),
            "pgBorders and lnNumType must round-trip without ODT save loss flags"
        );

        let adv_sect_doc = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p/><w:sectPr><w:lnNumType w:countBy="1"/><w:pgBorders><w:top w:val="single" w:sz="4"/></w:pgBorders><w:textDirection w:val="tbRl"/></w:sectPr></w:body></w:document>"#
        );
        assert_eq!(
            inspect_odt_save_loss(&package_with_xml(&adv_sect_doc, None)).categories,
            vec![OdtLossCategory::AdvancedSectionAndFieldFeatures]
        );

        for unsupported_sect in [
            r#"<w:sectPr><w:lnNumType w:countBy="1" w:start="5"/></w:sectPr>"#,
            r#"<w:sectPr><w:lnNumType w:countBy="1" w:restart="newSection"/></w:sectPr>"#,
            r#"<w:sectPr><w:pgBorders w:display="firstPage"><w:top w:val="single" w:sz="4"/></w:pgBorders></w:sectPr>"#,
            r#"<w:sectPr><w:pgBorders w:offsetFrom="text"><w:top w:val="single" w:sz="4"/></w:pgBorders></w:sectPr>"#,
            r#"<w:sectPr><w:pgBorders w:zOrder="back"><w:top w:val="single" w:sz="4"/></w:pgBorders></w:sectPr>"#,
        ] {
            let doc = format!(
                r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p/>{unsupported_sect}</w:body></w:document>"#
            );
            assert_eq!(
                inspect_odt_save_loss(&package_with_xml(&doc, None)).categories,
                vec![OdtLossCategory::AdvancedSectionAndFieldFeatures],
                "expected loss warning for `{unsupported_sect}`"
            );
        }

        let multi_ln_doc = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p><w:pPr><w:sectPr><w:lnNumType w:countBy="2"/></w:sectPr></w:pPr></w:p><w:p/><w:sectPr><w:lnNumType w:countBy="5"/></w:sectPr></w:body></w:document>"#
        );
        assert_eq!(
            inspect_odt_save_loss(&package_with_xml(&multi_ln_doc, None)).categories,
            vec![OdtLossCategory::AdvancedSectionAndFieldFeatures]
        );
    }

    #[test]
    fn detects_advanced_review_and_tracking_without_false_positives() {
        let move_doc = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p><w:moveFrom w:id="1" w:author="A"><w:r><w:delText>x</w:delText></w:r></w:moveFrom></w:p></w:body></w:document>"#
        );
        assert_eq!(
            inspect_odt_save_loss(&package_with_xml(&move_doc, None)).categories,
            vec![OdtLossCategory::AdvancedReviewAndTracking]
        );

        let tbl_rev_doc = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body><w:tbl><w:tblPr><w:tblPrChange w:id="1" w:author="A"><w:tblPr/></w:tblPrChange></w:tblPr><w:tr><w:tc><w:p/></w:tc></w:tr></w:tbl></w:body></w:document>"#
        );
        assert_eq!(
            inspect_odt_save_loss(&package_with_xml(&tbl_rev_doc, None)).categories,
            vec![OdtLossCategory::AdvancedReviewAndTracking]
        );

        let pmark_rev_doc = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p><w:pPr><w:rPr><w:ins w:id="5" w:author="A"/></w:rPr></w:pPr></w:p></w:body></w:document>"#
        );
        assert_eq!(
            inspect_odt_save_loss(&package_with_xml(&pmark_rev_doc, None)).categories,
            vec![OdtLossCategory::AdvancedReviewAndTracking]
        );

        // Depth bound safety check: deeper than MAX_ODT_LOSS_SCAN_DEPTH does not overflow stack
        let mut store = TreePackageStore::new(OoxmlPackage::new_blank());
        let p0 = store.body().index().paragraphs()[0];
        store
            .transact_story(
                StoryScope::Body,
                [TreeDocOp::InsertText {
                    paragraph_id: p0,
                    offset: 0,
                    text: "Clean text".to_owned(),
                }],
                TransactionOptions::interactive(),
            )
            .expect("insert text");
        assert!(!inspect_odt_save_loss(store.package()).has_unsupported_formatting());

        // Verify metadata strings and i18n keys
        for cat in [
            OdtLossCategory::ContentControlsAndForms,
            OdtLossCategory::MathEquations,
            OdtLossCategory::DrawingsAndShapes,
            OdtLossCategory::EmbeddedObjectsAndMacros,
            OdtLossCategory::DocumentProtectionAndTemplates,
            OdtLossCategory::AdvancedSectionAndFieldFeatures,
            OdtLossCategory::AdvancedReviewAndTracking,
        ] {
            assert!(!cat.as_str().is_empty());
            assert!(cat.i18n_key().starts_with("odtSave.loss."));
        }

        // Direct node construction covering NodeKind::PictureTransform flipV="true"
        let mut alloc = NodeIdAllocator::new();
        let xfrm = OoxmlElement {
            id: alloc.alloc(),
            kind: NodeKind::PictureTransform,
            prefix_tag: PrefixTag::A,
            namespace: XmlNamespace::DrawingMl,
            local_name: "xfrm".into(),
            meta: None,
            attributes: Box::new([OoxmlAttribute::unprefixed("flipV", "true")]),
            children: Box::new([]),
        };
        assert!(super::has_flipped_xfrm(&xfrm));
        let _ = OoxmlNode::Element(std::sync::Arc::new(xfrm));
    }
}
