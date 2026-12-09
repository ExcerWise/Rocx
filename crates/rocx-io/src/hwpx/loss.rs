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
mod tests {
    use rocx_contracts::{PartId, ResourceLimits};
    use rocx_store::{
        CONTENT_TYPE_COMMENTS, CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_FOOTNOTES,
        CONTENT_TYPE_HEADER, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS, CONTENT_TYPE_XML,
        DRAWINGML_NS, OMML_NS, OPC_CONTENT_TYPES_NS, OPC_RELS_NS, OoxmlPackage, PIC_NS,
        REL_TYPE_COMMENTS, REL_TYPE_FOOTNOTES, REL_TYPE_HEADER, REL_TYPE_HYPERLINK, REL_TYPE_IMAGE,
        REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_SETTINGS, VML_NS, WML_NS, WP_NS, WPS_NS,
        ensure_raw_part, write_zip_deterministic,
    };

    use super::{HwpxLossCategory, inspect_hwpx_save_loss};

    fn package_with_parts(
        doc_xml: &str,
        extra_rels: &str,
        extra_parts: &[(&str, &str, &[u8])],
    ) -> OoxmlPackage {
        let mut ct = format!(
            r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="{CONTENT_TYPE_XML}"/><Default Extension="png" ContentType="image/png"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/>"#
        );
        for (path, content_type, _) in extra_parts {
            if !content_type.is_empty() {
                ct.push_str(&format!(
                    r#"<Override PartName="/{path}" ContentType="{content_type}"/>"#
                ));
            }
        }
        ct.push_str("</Types>");

        let root_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
        );
        let doc_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/>{extra_rels}</Relationships>"#
        );
        let settings_xml = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
        let mut entries: Vec<(String, &[u8])> = vec![
            ("[Content_Types].xml".to_owned(), ct.as_bytes()),
            ("_rels/.rels".to_owned(), root_rels.as_bytes()),
            (
                "word/_rels/document.xml.rels".to_owned(),
                doc_rels.as_bytes(),
            ),
            ("word/document.xml".to_owned(), doc_xml.as_bytes()),
            ("word/settings.xml".to_owned(), settings_xml.as_bytes()),
        ];
        for (path, _, bytes) in extra_parts {
            entries.push(((*path).to_owned(), bytes));
        }
        let zip = write_zip_deterministic(&entries).expect("write test zip");
        OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT)
            .expect("parse pkg")
            .0
    }

    #[test]
    fn clean_document_with_formatting_tables_images_notes_headers_and_links_has_no_loss() {
        let blank = OoxmlPackage::new_blank();
        let blank_insp = inspect_hwpx_save_loss(&blank);
        assert!(!blank_insp.has_unsupported_formatting());
        assert!(blank_insp.categories.is_empty());

        let doc_xml = format!(
            r#"<w:document xmlns:w="{WML_NS}" xmlns:r="{OPC_RELS_NS}" xmlns:wp="{WP_NS}" xmlns:a="{DRAWINGML_NS}" xmlns:pic="{PIC_NS}">
                <w:body>
                    <w:p>
                        <w:pPr><w:jc w:val="center"/></w:pPr>
                        <w:bookmarkStart w:id="1" w:name="bm1"/>
                        <w:r><w:rPr><w:b/><w:color w:val="1F4E79"/></w:rPr><w:t>Hello</w:t></w:r>
                        <w:bookmarkEnd w:id="1"/>
                        <w:hyperlink r:id="rIdLink"><w:r><w:t>Site</w:t></w:r></w:hyperlink>
                        <w:r><w:footnoteReference w:id="1"/></w:r>
                        <w:r><w:drawing><wp:inline><wp:extent cx="914400" cy="914400"/><wp:docPr id="1" name="Pic"/><a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/picture"><pic:pic><pic:nvPicPr><pic:cNvPr id="1" name="Pic"/><pic:cNvPicPr/></pic:nvPicPr><pic:blipFill><a:blip r:embed="rIdImg"/><a:stretch><a:fillRect/></a:stretch></pic:blipFill><pic:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="914400" cy="914400"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></pic:spPr></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing></w:r>
                    </w:p>
                    <w:tbl><w:tblGrid><w:gridCol w:w="2400"/></w:tblGrid><w:tr><w:tc><w:p><w:r><w:t>Cell</w:t></w:r></w:p></w:tc></w:tr></w:tbl>
                    <w:sectPr><w:headerReference w:type="default" r:id="rIdHdr"/><w:pgSz w:w="11906" w:h="16838"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
                </w:body>
            </w:document>"#
        );
        let header_xml = format!(
            r#"<w:hdr xmlns:w="{WML_NS}"><w:p><w:fldSimple w:instr=" PAGE "><w:r><w:t>1</w:t></w:r></w:fldSimple></w:p></w:hdr>"#
        );
        let footnotes_xml = format!(
            r#"<w:footnotes xmlns:w="{WML_NS}"><w:footnote w:id="1"><w:p><w:r><w:t>Note</w:t></w:r></w:p></w:footnote></w:footnotes>"#
        );
        let rels = format!(
            r#"<Relationship Id="rIdLink" Type="{REL_TYPE_HYPERLINK}" Target="https://example.org" TargetMode="External"/><Relationship Id="rIdImg" Type="{REL_TYPE_IMAGE}" Target="media/img1.png"/><Relationship Id="rIdHdr" Type="{REL_TYPE_HEADER}" Target="header1.xml"/><Relationship Id="rIdFn" Type="{REL_TYPE_FOOTNOTES}" Target="footnotes.xml"/>"#
        );
        let pkg = package_with_parts(
            &doc_xml,
            &rels,
            &[
                ("word/header1.xml", CONTENT_TYPE_HEADER, header_xml.as_bytes()),
                (
                    "word/footnotes.xml",
                    CONTENT_TYPE_FOOTNOTES,
                    footnotes_xml.as_bytes(),
                ),
                ("word/media/img1.png", "", &[0x89, b'P', b'N', b'G']),
            ],
        );
        let insp = inspect_hwpx_save_loss(&pkg);
        assert!(
            !insp.has_unsupported_formatting(),
            "unexpected HWPX loss categories: {:?}",
            insp.categories
        );
    }

    #[test]
    fn detects_all_hwpx_loss_categories_and_uses_valid_export_loss_i18n_keys() {
        let doc_xml = format!(
            r#"<w:document xmlns:w="{WML_NS}" xmlns:m="{OMML_NS}" xmlns:wps="{WPS_NS}" xmlns:v="{VML_NS}" xmlns:a="{DRAWINGML_NS}">
                <w:body>
                    <w:p>
                        <m:oMathPara><m:oMath><m:r><m:t>x</m:t></m:r></m:oMath></m:oMathPara>
                        <w:ins w:id="1" w:author="A"><w:r><w:t>Added</w:t></w:r></w:ins>
                        <w:del w:id="2" w:author="A"><w:r><w:delText>Removed</w:delText></w:r></w:del>
                        <w:r><w:drawing><wps:wsp/></w:drawing></w:r>
                        <w:r><w:pict><v:shape id="s1"/></w:pict></w:r>
                        <w:r><w:drawing><a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/chart"/></a:graphic></w:drawing></w:r>
                        <w:fldSimple w:instr=" TOC "><w:r><w:t>1</w:t></w:r></w:fldSimple>
                        <w:r><w:fldChar w:fldCharType="begin"/><w:instrText> FORMTEXT </w:instrText><w:fldChar w:fldCharType="end"/></w:r>
                    </w:p>
                    <w:sdt><w:sdtPr/><w:sdtContent><w:p><w:r><w:t>Ctrl</w:t></w:r></w:p></w:sdtContent></w:sdt>
                </w:body>
            </w:document>"#
        );
        let comments_xml = format!(
            r#"<w:comments xmlns:w="{WML_NS}"><w:comment w:id="1" w:author="A"><w:p><w:r><w:t>Hi</w:t></w:r></w:p></w:comment></w:comments>"#
        );
        let rels = format!(r#"<Relationship Id="rIdC" Type="{REL_TYPE_COMMENTS}" Target="comments.xml"/>"#);
        let mut pkg = package_with_parts(
            &doc_xml,
            &rels,
            &[(
                "word/comments.xml",
                CONTENT_TYPE_COMMENTS,
                comments_xml.as_bytes(),
            )],
        );
        ensure_raw_part(
            &mut pkg,
            PartId::new("word/vbaProject.bin").expect("vba part"),
            "application/octet-stream",
            vec![1, 2, 3],
        )
        .expect("attach vba");

        let insp = inspect_hwpx_save_loss(&pkg);
        assert!(insp.has_unsupported_formatting());
        assert_eq!(
            insp.categories,
            vec![
                HwpxLossCategory::ContentControlsAndForms,
                HwpxLossCategory::MathEquations,
                HwpxLossCategory::DrawingsAndShapes,
                HwpxLossCategory::EmbeddedObjectsAndMacros,
                HwpxLossCategory::CommentsAndRevisions,
                HwpxLossCategory::AdvancedSectionAndFieldFeatures,
            ]
        );
        for cat in &insp.categories {
            assert!(
                cat.i18n_key().starts_with("exportLoss.loss."),
                "unexpected i18n key {}",
                cat.i18n_key()
            );
            assert!(!cat.as_str().is_empty());
        }
    }

    #[test]
    fn non_raster_media_parts_flag_drawings_and_shapes_while_raster_media_does_not() {
        let doc_xml = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p><w:r><w:t>Media test</w:t></w:r></w:p></w:body></w:document>"#
        );
        for (path, mime) in [
            ("word/media/diagram.svg", "image/svg+xml"),
            ("word/media/vector.emf", "image/x-emf"),
            ("word/media/meta.wmf", "image/x-wmf"),
            ("word/media/scan.tiff", "image/tiff"),
        ] {
            let mut pkg = package_with_parts(&doc_xml, "", &[]);
            ensure_raw_part(
                &mut pkg,
                PartId::new(path).expect("media part"),
                mime,
                b"dummy".to_vec(),
            )
            .expect("attach non-raster media");
            let insp = inspect_hwpx_save_loss(&pkg);
            assert_eq!(
                insp.categories,
                vec![HwpxLossCategory::DrawingsAndShapes],
                "expected DrawingsAndShapes for {path}"
            );
        }

        let mut raster_pkg = package_with_parts(&doc_xml, "", &[]);
        ensure_raw_part(
            &mut raster_pkg,
            PartId::new("word/media/photo.png").expect("png part"),
            "image/png",
            vec![0x89, b'P', b'N', b'G'],
        )
        .expect("attach png");
        let raster_insp = inspect_hwpx_save_loss(&raster_pkg);
        assert!(raster_insp.categories.is_empty());
    }
}
