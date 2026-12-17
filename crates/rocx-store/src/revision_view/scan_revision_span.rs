use super::{
    CONTENT_TYPE_COMMENTS, DocumentProtection, DocumentProtectionEdit, EngineError,
    MAX_INLINE_DEPTH, NodeKind, OoxmlElement, OoxmlNode, OoxmlPackage, OoxmlPart,
    PASSWORD_ATTRIBUTES, PartId, ProtectionPasswordTuple, ProtectionPasswordVerifier,
    REL_TYPE_COMMENTS, REL_TYPE_SETTINGS, SecretCredential, TargetMode, TrackingSettings,
    W16CEX_NS, W16SE_NS, XmlNamespace, resolve_internal_target,
};

pub(super) fn settings_part_of(pkg: &OoxmlPackage) -> Option<&OoxmlPart> {
    let main_id = pkg.main_part_id();
    for rel in pkg.relationships().for_owner(Some(main_id)) {
        if rel.rel_type == REL_TYPE_SETTINGS
            && rel.target_mode == TargetMode::Internal
            && let Some(target) = &rel.resolved_target
            && let Some(part) = pkg.part(target)
        {
            return Some(part);
        }
    }
    PartId::new("word/settings.xml")
        .ok()
        .and_then(|id| pkg.part(&id))
}

pub(super) fn settings_child<'a>(root: &'a OoxmlElement, local: &str) -> Option<&'a OoxmlElement> {
    root.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml(local))
        .map(std::sync::Arc::as_ref)
}

pub(super) fn settings_on_off(root: &OoxmlElement, local: &str) -> bool {
    let Some(elem) = settings_child(root, local) else {
        return false;
    };
    match elem.wml_attr("val") {
        None => true,
        Some(v) => !matches!(v, "0" | "false" | "off"),
    }
}

pub(super) fn protection_has_password(elem: &OoxmlElement) -> bool {
    elem.attributes.iter().any(|attr| {
        attr.namespace == XmlNamespace::Wml
            && PASSWORD_ATTRIBUTES.contains(&attr.local_name.as_ref())
            && !attr.value.is_empty()
    })
}

/// Reads `<w:documentProtection>` directly from a `word/settings.xml` root element.
#[must_use]
pub fn read_document_protection_from_element(settings_root: &OoxmlElement) -> DocumentProtection {
    let Some(elem) = settings_child(settings_root, "documentProtection") else {
        return DocumentProtection::default();
    };
    let edit = elem.wml_attr("edit").map_or(
        DocumentProtectionEdit::None,
        DocumentProtectionEdit::from_wml,
    );
    let password = protection_has_password(elem);
    if edit == DocumentProtectionEdit::None {
        return DocumentProtection {
            edit,
            enforced: false,
            password,
        };
    }
    let enforced = elem
        .wml_attr("enforcement")
        .is_some_and(|v| !matches!(v, "0" | "false" | "off"));
    DocumentProtection {
        edit,
        enforced,
        password,
    }
}

/// Reads tracking settings directly from a `word/settings.xml` root element.
#[must_use]
pub fn read_tracking_settings_from_element(settings_root: &OoxmlElement) -> TrackingSettings {
    let prot = read_document_protection_from_element(settings_root);
    TrackingSettings {
        track_revisions: settings_on_off(settings_root, "trackRevisions"),
        restricted_to_tracked_changes: prot.enforced
            && prot.edit == DocumentProtectionEdit::TrackedChanges,
        restricted_to_forms: prot.enforced && prot.edit == DocumentProtectionEdit::Forms,
        restricted_to_read_only: prot.enforced && prot.edit == DocumentProtectionEdit::ReadOnly,
        restricted_to_comments: prot.enforced && prot.edit == DocumentProtectionEdit::Comments,
        do_not_track_moves: settings_on_off(settings_root, "doNotTrackMoves"),
        do_not_track_formatting: settings_on_off(settings_root, "doNotTrackFormatting"),
    }
}

/// Reads tracking settings from `pkg`'s `word/settings.xml`.
#[must_use]
pub fn read_tracking_settings(pkg: &OoxmlPackage) -> TrackingSettings {
    settings_part_of(pkg).map_or_else(TrackingSettings::default, |part| {
        read_tracking_settings_from_element(&part.root)
    })
}

/// Reads `<w:documentProtection>` from `pkg`'s `word/settings.xml`.
#[must_use]
pub fn read_document_protection(pkg: &OoxmlPackage) -> DocumentProtection {
    settings_part_of(pkg).map_or_else(DocumentProtection::default, |part| {
        read_document_protection_from_element(&part.root)
    })
}

/// Reads `<w:formProt>` on a `<w:sectPr>` element.
///
/// Returns `None` when `<w:formProt>` is absent (inheriting document-level `edit="forms"`),
/// `Some(true)` when enabled (`<w:formProt/>` or `w:val="1"/"true"/"on"`), and `Some(false)`
/// when explicitly disabled (`w:val="0"/"false"/"off"`).
#[must_use]
pub fn read_section_form_protection(sect_pr: &OoxmlElement) -> Option<bool> {
    let fp = sect_pr
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|c| c.is_wml("formProt"))?;
    Some(fp.wml_attr("val").is_none_or(|v| {
        !matches!(
            v.trim().to_ascii_lowercase().as_str(),
            "0" | "false" | "off"
        )
    }))
}

/// Returns `true` when document protection enforces `edit="forms"` and `sect_pr` does not
/// explicitly disable form protection via `<w:formProt w:val="0"/>`.
#[must_use]
pub fn is_section_forms_protected(pkg: &OoxmlPackage, sect_pr: Option<&OoxmlElement>) -> bool {
    let prot = read_document_protection(pkg);
    if !prot.enforced || prot.edit != DocumentProtectionEdit::Forms {
        return false;
    }
    sect_pr
        .and_then(read_section_form_protection)
        .unwrap_or(true)
}

pub(super) fn non_empty_wml_attr(elem: &OoxmlElement, local: &str) -> Option<String> {
    elem.wml_attr(local)
        .filter(|v| !v.is_empty())
        .map(ToOwned::to_owned)
}

pub(super) fn parse_u32_wml_attr(elem: &OoxmlElement, local: &str) -> Option<u32> {
    elem.wml_attr(local)?.trim().parse::<u32>().ok()
}

pub(super) fn extract_ag_password_tuple(elem: &OoxmlElement) -> Option<ProtectionPasswordTuple> {
    let tuple = ProtectionPasswordTuple {
        algorithm_name: non_empty_wml_attr(elem, "algorithmName"),
        crypt_provider_type: non_empty_wml_attr(elem, "cryptProviderType"),
        crypt_algorithm_class: non_empty_wml_attr(elem, "cryptAlgorithmClass"),
        crypt_algorithm_type: non_empty_wml_attr(elem, "cryptAlgorithmType"),
        crypt_algorithm_sid: parse_u32_wml_attr(elem, "cryptAlgorithmSid"),
        spin_count: parse_u32_wml_attr(elem, "spinCount")
            .or_else(|| parse_u32_wml_attr(elem, "cryptSpinCount")),
        hash_b64: non_empty_wml_attr(elem, "hashValue"),
        salt_b64: non_empty_wml_attr(elem, "saltValue"),
        legacy_hash: non_empty_wml_attr(elem, "hash"),
        legacy_salt: non_empty_wml_attr(elem, "salt"),
    };
    (!tuple.is_empty()).then_some(tuple)
}

pub(super) fn read_protection_tuple_by_name(
    settings_root: &OoxmlElement,
    local: &str,
) -> Option<ProtectionPasswordTuple> {
    let elem = settings_child(settings_root, local)?;
    extract_ag_password_tuple(elem)
}

/// Reads the `AG_Password` attribute tuple from `<w:documentProtection>` in `settings_root`.
#[must_use]
pub fn read_document_protection_password_from_element(
    settings_root: &OoxmlElement,
) -> Option<ProtectionPasswordTuple> {
    read_protection_tuple_by_name(settings_root, "documentProtection")
}

/// Reads the `AG_Password` attribute tuple from `<w:documentProtection>` in `pkg`'s `word/settings.xml`.
#[must_use]
pub fn read_document_protection_password(pkg: &OoxmlPackage) -> Option<ProtectionPasswordTuple> {
    settings_part_of(pkg)
        .and_then(|part| read_document_protection_password_from_element(&part.root))
}

/// Reads the `AG_Password` attribute tuple from `<w:writeProtection>` in `pkg`'s `word/settings.xml`.
#[must_use]
pub fn read_write_protection_password(pkg: &OoxmlPackage) -> Option<ProtectionPasswordTuple> {
    settings_part_of(pkg)
        .and_then(|part| read_protection_tuple_by_name(&part.root, "writeProtection"))
}

pub(super) fn verify_optional_tuple(
    tuple: Option<ProtectionPasswordTuple>,
    credential: &SecretCredential,
    verifier: Option<&dyn ProtectionPasswordVerifier>,
) -> Result<bool, EngineError> {
    let (Some(tuple), Some(verifier)) = (tuple, verifier) else {
        return Ok(false);
    };
    verifier.verify_password(&tuple, credential)
}

/// Verifies `credential` against `<w:documentProtection>` `AG_Password` attributes using
/// `verifier`, failing closed (`Ok(false)`) when no password or verifier is present.
pub fn verify_document_protection_password(
    pkg: &OoxmlPackage,
    credential: &SecretCredential,
    verifier: Option<&dyn ProtectionPasswordVerifier>,
) -> Result<bool, EngineError> {
    verify_optional_tuple(read_document_protection_password(pkg), credential, verifier)
}

/// Verifies `credential` against `<w:writeProtection>` `AG_Password` attributes using
/// `verifier`, failing closed (`Ok(false)`) when no password or verifier is present.
pub fn verify_write_protection_password(
    pkg: &OoxmlPackage,
    credential: &SecretCredential,
    verifier: Option<&dyn ProtectionPasswordVerifier>,
) -> Result<bool, EngineError> {
    verify_optional_tuple(read_write_protection_password(pkg), credential, verifier)
}

/// Reads `<w:documentProtection>` and optionally verifies `credential` with `verifier`.
///
/// Always keeps the fail-closed unverified default (`verified == false`) when no verifier or
/// credential is supplied.
pub fn read_document_protection_with_verifier(
    pkg: &OoxmlPackage,
    credential: Option<&SecretCredential>,
    verifier: Option<&dyn ProtectionPasswordVerifier>,
) -> Result<(DocumentProtection, bool), EngineError> {
    let prot = read_document_protection(pkg);
    if !prot.password {
        return Ok((prot, false));
    }
    let Some(cred) = credential else {
        return Ok((prot, false));
    };
    let verified = verify_document_protection_password(pkg, cred, verifier)?;
    Ok((prot, verified))
}

pub(super) fn is_transparent_generic_inline(elem: &OoxmlElement) -> bool {
    elem.kind == NodeKind::Generic
        && elem.namespace == XmlNamespace::Wml
        && matches!(
            elem.local_name.as_ref(),
            "smartTag" | "dir" | "bdo" | "customXml"
        )
}

pub(super) fn is_custom_xml_range_start(elem: &OoxmlElement) -> bool {
    elem.namespace == XmlNamespace::Wml
        && matches!(
            elem.local_name.as_ref(),
            "customXmlInsRangeStart"
                | "customXmlDelRangeStart"
                | "customXmlMoveFromRangeStart"
                | "customXmlMoveToRangeStart"
        )
}

pub(super) fn is_custom_xml_range_marker(elem: &OoxmlElement) -> bool {
    is_custom_xml_range_start(elem)
        || (elem.namespace == XmlNamespace::Wml
            && matches!(
                elem.local_name.as_ref(),
                "customXmlInsRangeEnd"
                    | "customXmlDelRangeEnd"
                    | "customXmlMoveFromRangeEnd"
                    | "customXmlMoveToRangeEnd"
            ))
}

pub(super) fn is_skipped_in_final_text(elem: &OoxmlElement) -> bool {
    matches!(
        elem.kind,
        NodeKind::ParagraphProperties
            | NodeKind::RunProperties
            | NodeKind::RevisionDelete
            | NodeKind::RevisionMoveFrom
            | NodeKind::DeletedText
            | NodeKind::InstrText
            | NodeKind::FldChar
            | NodeKind::BookmarkStart
            | NodeKind::BookmarkEnd
            | NodeKind::CommentReference
    ) || elem.kind.is_range_marker_kind()
        || is_custom_xml_range_marker(elem)
        || (elem.kind == NodeKind::Generic
            && elem.namespace == XmlNamespace::Wml
            && matches!(
                elem.local_name.as_ref(),
                "del" | "moveFrom" | "delText" | "delInstrText" | "instrText" | "fldChar"
            ))
}

pub(super) fn push_final_char(ch: char, out: &mut Option<&mut String>, utf16_len: &mut usize) {
    if let Some(buf) = out.as_deref_mut() {
        buf.push(ch);
    }
    *utf16_len = utf16_len.saturating_add(ch.len_utf16());
}

pub(super) fn walk_final_inline_children(
    children: &[OoxmlNode],
    depth: usize,
    mut out: Option<&mut String>,
    utf16_len: &mut usize,
) {
    for child in children {
        if let Some(elem) = child.as_element() {
            walk_final_inline_elem(elem, depth + 1, out.as_deref_mut(), utf16_len);
        }
    }
}

pub(super) fn is_mention_element(elem: &OoxmlElement) -> bool {
    elem.local_name.as_ref() == "mention" && matches!(elem.namespace.as_str(), W16SE_NS | W16CEX_NS)
}

pub(super) fn attr_by_local<'a>(elem: &'a OoxmlElement, local: &str) -> Option<&'a str> {
    elem.attributes
        .iter()
        .find(|a| a.local_name.as_ref() == local)
        .map(|a| a.value.as_ref())
}

pub(super) fn walk_generic_final_inline(
    elem: &OoxmlElement,
    depth: usize,
    mut out: Option<&mut String>,
    utf16_len: &mut usize,
) {
    if elem.is_wml("noBreakHyphen") {
        push_final_char('\u{2011}', &mut out, utf16_len);
    } else if elem.is_wml("softHyphen") {
        push_final_char('\u{00AD}', &mut out, utf16_len);
    } else if elem.is_wml("sym") {
        push_final_char('(', &mut out, utf16_len);
    } else if is_mention_element(elem) {
        if elem.children.iter().any(|c| c.as_element().is_some()) {
            walk_final_inline_children(&elem.children, depth, out, utf16_len);
        } else if let Some(label) = attr_by_local(elem, "display")
            .or_else(|| attr_by_local(elem, "label"))
            .or_else(|| attr_by_local(elem, "text"))
        {
            if let Some(buf) = out.as_deref_mut() {
                buf.push_str(label);
            }
            *utf16_len = utf16_len.saturating_add(label.encode_utf16().count());
        }
    } else if elem.is_wml("r")
        || elem.is_wml("ins")
        || elem.is_wml("moveTo")
        || is_transparent_generic_inline(elem)
    {
        walk_final_inline_children(&elem.children, depth, out, utf16_len);
    }
}

pub(super) fn walk_final_inline_elem(
    elem: &OoxmlElement,
    depth: usize,
    mut out: Option<&mut String>,
    utf16_len: &mut usize,
) {
    if depth > MAX_INLINE_DEPTH || is_skipped_in_final_text(elem) {
        return;
    }
    match elem.kind {
        NodeKind::Text => {
            for child in &elem.children {
                if let Some(t) = child.as_text() {
                    if let Some(buf) = out.as_deref_mut() {
                        buf.push_str(&t.value);
                    }
                    *utf16_len = utf16_len.saturating_add(t.value.encode_utf16().count());
                }
            }
        }
        NodeKind::Tab => push_final_char('\t', &mut out, utf16_len),
        NodeKind::HardBreak => {
            let ch = if elem.local_name.as_ref() != "cr" && elem.wml_attr("type") == Some("page") {
                '\u{000C}'
            } else {
                '\n'
            };
            push_final_char(ch, &mut out, utf16_len);
        }
        NodeKind::Drawing | NodeKind::EmbeddedObject | NodeKind::NoteReference | NodeKind::Ruby => {
            push_final_char('\u{FFFC}', &mut out, utf16_len);
        }
        NodeKind::ContentControl => {
            if let Some(content) =
                elem.children
                    .iter()
                    .filter_map(OoxmlNode::as_element)
                    .find(|c| {
                        c.kind == NodeKind::ContentControlContent
                            || (c.kind == NodeKind::Generic && c.is_wml("sdtContent"))
                    })
            {
                walk_final_inline_children(&content.children, depth, out, utf16_len);
            }
        }
        NodeKind::Run
        | NodeKind::RevisionInsert
        | NodeKind::RevisionMoveTo
        | NodeKind::Hyperlink
        | NodeKind::FldSimple => {
            walk_final_inline_children(&elem.children, depth, out, utf16_len);
        }
        NodeKind::Generic => walk_generic_final_inline(elem, depth, out, utf16_len),
        _ => {}
    }
}

/// Projects Final ("No Markup") plain text for `paragraph`.
#[must_use]
pub fn project_final_paragraph_text(paragraph: &OoxmlElement) -> String {
    let mut out = String::new();
    let mut utf16_len = 0usize;
    for child in &paragraph.children {
        if let Some(elem) = child.as_element() {
            walk_final_inline_elem(elem, 0, Some(&mut out), &mut utf16_len);
        }
    }
    out
}

pub(super) fn is_property_revision_element(elem: &OoxmlElement) -> bool {
    elem.namespace == XmlNamespace::Wml
        && matches!(
            elem.local_name.as_ref(),
            "pPrChange"
                | "rPrChange"
                | "tblPrChange"
                | "tblPrExChange"
                | "trPrChange"
                | "tcPrChange"
                | "sectPrChange"
                | "tblGridChange"
        )
}

pub(super) fn is_cell_or_numbering_revision(elem: &OoxmlElement) -> bool {
    elem.namespace == XmlNamespace::Wml
        && matches!(
            elem.local_name.as_ref(),
            "cellIns" | "cellDel" | "cellMerge" | "numberingChange"
        )
}

pub(super) fn is_property_container(elem: &OoxmlElement) -> bool {
    matches!(
        elem.kind,
        NodeKind::ParagraphProperties | NodeKind::RunProperties | NodeKind::TableProperties
    ) || (elem.namespace == XmlNamespace::Wml
        && matches!(
            elem.local_name.as_ref(),
            "pPr" | "rPr" | "tblPr" | "tblPrEx" | "trPr" | "tcPr" | "numPr" | "sectPr"
        ))
}

pub(super) fn elem_has_revision_markup(
    elem: &OoxmlElement,
    inside_props: bool,
    depth: usize,
) -> bool {
    if depth > MAX_INLINE_DEPTH {
        return false;
    }
    if elem.kind.is_content_revision_kind()
        || matches!(
            elem.kind,
            NodeKind::DeletedText
                | NodeKind::MoveFromRangeStart
                | NodeKind::MoveFromRangeEnd
                | NodeKind::MoveToRangeStart
                | NodeKind::MoveToRangeEnd
        )
        || is_property_revision_element(elem)
        || is_cell_or_numbering_revision(elem)
        || is_custom_xml_range_marker(elem)
    {
        return true;
    }
    if elem.namespace == XmlNamespace::Wml
        && matches!(
            elem.local_name.as_ref(),
            "ins" | "del" | "moveFrom" | "moveTo" | "delText" | "delInstrText"
        )
    {
        return true;
    }
    // Do not cross into hosted textbox stories inside a drawing.
    if elem.is_wml("txbxContent") {
        return false;
    }
    let next_in_props = inside_props || is_property_container(elem);
    elem.children.iter().any(|child| {
        child
            .as_element()
            .is_some_and(|e| elem_has_revision_markup(e, next_in_props, depth + 1))
    })
}

/// Returns `true` when `paragraph` contains any revision markup.
#[must_use]
pub fn paragraph_has_revision_markup(paragraph: &OoxmlElement) -> bool {
    paragraph.children.iter().any(|child| {
        child
            .as_element()
            .is_some_and(|e| elem_has_revision_markup(e, false, 0))
    })
}

pub(super) fn utf16_len_in_final(elem: &OoxmlElement, depth: usize) -> usize {
    let mut utf16_len = 0usize;
    walk_final_inline_elem(elem, depth, None, &mut utf16_len);
    utf16_len
}

pub(super) fn span_intersects(q_start: usize, q_end: usize, s_start: usize, s_end: usize) -> bool {
    if q_start == q_end {
        s_start <= q_start && q_start <= s_end
    } else if s_start == s_end {
        q_start < s_start && q_end > s_start
    } else {
        q_start < s_end && q_end > s_start
    }
}

pub(super) fn is_inline_revision_wrapper(elem: &OoxmlElement) -> bool {
    elem.kind.is_content_revision_kind()
        || matches!(
            elem.kind,
            NodeKind::MoveFromRangeStart
                | NodeKind::MoveFromRangeEnd
                | NodeKind::MoveToRangeStart
                | NodeKind::MoveToRangeEnd
        )
        || (elem.kind == NodeKind::Generic
            && elem.namespace == XmlNamespace::Wml
            && matches!(
                elem.local_name.as_ref(),
                "ins" | "del" | "moveFrom" | "moveTo"
            ))
}

pub(super) fn scan_revision_span_touch(
    elem: &OoxmlElement,
    q_start: usize,
    q_end: usize,
    cursor: &mut usize,
    depth: usize,
) -> bool {
    if depth > MAX_INLINE_DEPTH {
        return false;
    }
    if is_inline_revision_wrapper(elem) {
        let span_start = *cursor;
        let span_len = utf16_len_in_final(elem, depth + 1);
        let span_end = span_start.saturating_add(span_len);
        *cursor = span_end;
        return span_intersects(q_start, q_end, span_start, span_end);
    }
    if elem.kind == NodeKind::Run || (elem.kind == NodeKind::Generic && elem.is_wml("r")) {
        let has_rev_child = elem
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .any(|c| {
                c.kind == NodeKind::DeletedText
                    || (c.kind == NodeKind::Generic && c.is_wml("delText"))
                    || (is_property_container(c) && elem_has_revision_markup(c, true, depth + 1))
            });
        let unit_len = utf16_len_in_final(elem, depth);
        let start = *cursor;
        *cursor = start.saturating_add(unit_len);
        return has_rev_child && span_intersects(q_start, q_end, start, *cursor);
    }
    if elem.kind == NodeKind::Hyperlink || elem.kind == NodeKind::FldSimple {
        for child in &elem.children {
            if let Some(child_elem) = child.as_element()
                && scan_revision_span_touch(child_elem, q_start, q_end, cursor, depth + 1)
            {
                return true;
            }
        }
        return false;
    }
    if elem.kind == NodeKind::ContentControl {
        for child in &elem.children {
            if let Some(content) = child.as_element()
                && (content.kind == NodeKind::ContentControlContent
                    || (content.kind == NodeKind::Generic && content.is_wml("sdtContent")))
            {
                for inner in &content.children {
                    if let Some(inner_elem) = inner.as_element()
                        && scan_revision_span_touch(inner_elem, q_start, q_end, cursor, depth + 1)
                    {
                        return true;
                    }
                }
            }
        }
        return false;
    }
    if is_transparent_generic_inline(elem) {
        for child in &elem.children {
            if let Some(child_elem) = child.as_element()
                && scan_revision_span_touch(child_elem, q_start, q_end, cursor, depth + 1)
            {
                return true;
            }
        }
        return false;
    }
    *cursor = (*cursor).saturating_add(utf16_len_in_final(elem, depth));
    false
}

/// Returns `true` when `[start_utf16, end_utf16]` intersects any revision-wrapped span in `paragraph`.
#[must_use]
pub fn paragraph_touches_revision_span(
    paragraph: &OoxmlElement,
    start_utf16: usize,
    end_utf16: usize,
) -> bool {
    let q_start = start_utf16.min(end_utf16);
    let q_end = start_utf16.max(end_utf16);
    let mut cursor = 0usize;
    for child in &paragraph.children {
        if let Some(elem) = child.as_element()
            && scan_revision_span_touch(elem, q_start, q_end, &mut cursor, 0)
        {
            return true;
        }
    }
    false
}

pub(super) fn find_related_part<'a>(
    pkg: &'a OoxmlPackage,
    owner: Option<&PartId>,
    rel_type: &str,
    expected_content_type: Option<&str>,
) -> Option<&'a OoxmlPart> {
    for rel in pkg.relationships().for_owner(owner) {
        if rel.rel_type != rel_type || rel.target_mode != TargetMode::Internal {
            continue;
        }
        let Ok(target) = resolve_internal_target(owner, &rel.raw_target) else {
            continue;
        };
        if let Some(part) = pkg.part(&target) {
            if let Some(expected) = expected_content_type
                && part.content_type != expected
            {
                continue;
            }
            return Some(part);
        }
    }
    None
}

pub(super) fn comments_part_of(pkg: &OoxmlPackage) -> Option<&OoxmlPart> {
    let main_id = pkg.main_part_id();
    if let Some(p) = find_related_part(
        pkg,
        Some(main_id),
        REL_TYPE_COMMENTS,
        Some(CONTENT_TYPE_COMMENTS),
    ) {
        return Some(p);
    }
    PartId::new("word/comments.xml")
        .ok()
        .and_then(|id| pkg.part(&id))
        .filter(|p| p.content_type == CONTENT_TYPE_COMMENTS)
}

pub(super) fn find_comment_sidecar_part<'a>(
    pkg: &'a OoxmlPackage,
    comments_part_id: &PartId,
    rel_type: &str,
    fallback_path: &str,
) -> Option<&'a OoxmlPart> {
    let main_id = pkg.main_part_id();
    find_related_part(pkg, Some(main_id), rel_type, None)
        .or_else(|| find_related_part(pkg, Some(comments_part_id), rel_type, None))
        .or_else(|| PartId::new(fallback_path).ok().and_then(|id| pkg.part(&id)))
}
