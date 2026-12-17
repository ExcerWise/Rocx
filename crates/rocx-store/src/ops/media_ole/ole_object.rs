use super::{
    AppliedOpSummary, Arc, CONTENT_TYPE_OLE_OBJECT, EXECUTABLE_BLOCKLIST_EXTENSIONS, ElementMeta,
    EmbeddedObjectKind, INERT_OLE_ALLOWLIST_EXTENSIONS, ImpactClass, InlineInsertOptions,
    MACH_O_MAGICS, MAX_EMBEDDED_OBJECT_BYTES, MAX_FILENAME_BYTES, MAX_LABEL_CHARS,
    MAX_PROG_ID_CHARS, MAX_URL_BYTES, MediaExtMeta, NamespaceBinding, NodeIdAllocator, NodeKind,
    OLE_OFFICE_NS, OleInsertArgs, OoxmlAttribute, OoxmlElement, OoxmlNode, OoxmlPackage, PartId,
    PartIndex, PrefixTag, REL_TYPE_OLE_OBJECT, ROCX_EXT_NS, ROCX_MEDIA_EXT_URI, RelsAttrBuilder,
    ResourceLimits, StoreRejection, TargetMode, WmlBuilder, XmlNamespace, a_elem, add_relationship,
    allocate_unique_doc_pr_id, commit_part_to_package, ensure_ns_bindings_if_absent,
    ensure_raw_part, insert_inline_nodes_at_offset, is_valid_xml_text, map_store_err,
    part_exists_case_insensitive, push_unique_part, relative_media_target, rels_part_for,
    replace_element_in_part, require_paragraph_editable, sanitize_hyperlink_url, unprefixed_attr,
};

/// Returns `true` when `bytes` begins with an executable binary or script signature (`MZ`, `ELF`, Mach-O, shebang).
#[must_use]
pub fn has_executable_magic_bytes(bytes: &[u8]) -> bool {
    if bytes.starts_with(b"MZ") || bytes.starts_with(b"\x7FELF") {
        return true;
    }
    if bytes.len() >= 4 && MACH_O_MAGICS.iter().any(|magic| bytes.starts_with(magic)) {
        return true;
    }
    let after_bom = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
    after_bom.starts_with(b"#!")
}

pub(super) fn is_reserved_dos_name(stem: &str) -> bool {
    let base = stem.split('.').next().unwrap_or("");
    if base.eq_ignore_ascii_case("CON")
        || base.eq_ignore_ascii_case("PRN")
        || base.eq_ignore_ascii_case("AUX")
        || base.eq_ignore_ascii_case("NUL")
    {
        return true;
    }
    let bytes = base.as_bytes();
    bytes.len() == 4
        && matches!(bytes[3], b'1'..=b'9')
        && (base[..3].eq_ignore_ascii_case("COM") || base[..3].eq_ignore_ascii_case("LPT"))
}

/// Validates a leaf filename and extracts its lowercase ASCII extension without leading `.`.
pub fn validate_leaf_filename(raw: &str) -> Result<(String, String), StoreRejection> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.len() > MAX_FILENAME_BYTES
        || !is_valid_xml_text(trimmed)
        || trimmed.chars().any(char::is_control)
        || trimmed.contains(['/', '\\', ':', '\0'])
        || trimmed == "."
        || trimmed == ".."
        || trimmed.contains("..")
        || trimmed.ends_with('.')
        || raw != trimmed
    {
        return Err(StoreRejection::InvalidArgs(format!(
            "invalid attachment filename `{raw}`"
        )));
    }
    let Some((stem, ext)) = trimmed.rsplit_once('.') else {
        return Err(StoreRejection::InvalidArgs(format!(
            "attachment filename `{trimmed}` must include an allowlisted extension"
        )));
    };
    if stem.is_empty() || ext.is_empty() || !ext.is_ascii() || is_reserved_dos_name(stem) {
        return Err(StoreRejection::InvalidArgs(format!(
            "invalid attachment filename `{trimmed}`"
        )));
    }
    let ext_lower = ext.to_ascii_lowercase();
    if EXECUTABLE_BLOCKLIST_EXTENSIONS.contains(&ext_lower.as_str()) {
        return Err(StoreRejection::InvalidArgs(format!(
            "executable or script extension `.{ext_lower}` is blocked by security policy"
        )));
    }
    Ok((trimmed.to_owned(), ext_lower))
}

pub(super) fn check_payload_bounds_and_magic(bytes: &[u8]) -> Result<(), StoreRejection> {
    if bytes.is_empty() {
        return Err(StoreRejection::InvalidArgs(
            "embedded payload cannot be empty".to_owned(),
        ));
    }
    if bytes.len() > MAX_EMBEDDED_OBJECT_BYTES {
        return Err(StoreRejection::InvalidArgs(format!(
            "embedded payload ({} bytes) exceeds 16 MiB limit ({MAX_EMBEDDED_OBJECT_BYTES} bytes)",
            bytes.len()
        )));
    }
    if has_executable_magic_bytes(bytes) {
        return Err(StoreRejection::InvalidArgs(
            "executable binary or script header detected in embedded payload".to_owned(),
        ));
    }
    Ok(())
}

/// Validates an inert OLE attachment filename and payload bytes against allowlist, blocklist, magic bytes, and 16 MiB cap.
pub fn validate_ole_filename_and_bytes(
    filename: &str,
    bytes: &[u8],
) -> Result<(String, &'static str), StoreRejection> {
    let (clean_name, ext_lower) = validate_leaf_filename(filename)?;
    let Some(&canon_ext) = INERT_OLE_ALLOWLIST_EXTENSIONS
        .iter()
        .find(|&&allowed| allowed == ext_lower)
    else {
        return Err(StoreRejection::InvalidArgs(format!(
            "extension `.{ext_lower}` is not in the inert OLE attachment allowlist"
        )));
    };
    check_payload_bounds_and_magic(bytes)?;
    Ok((clean_name, canon_ext))
}

/// Validates a local audio/video media filename and payload bytes against allowlist, blocklist, magic bytes, and 16 MiB cap.
pub fn validate_media_filename_and_bytes(
    filename: &str,
    bytes: &[u8],
) -> Result<(String, &'static str, &'static str, bool), StoreRejection> {
    let (clean_name, ext_lower) = validate_leaf_filename(filename)?;
    let (canon_ext, mime, is_video) = match ext_lower.as_str() {
        "mp4" => ("mp4", "video/mp4", true),
        "webm" => ("webm", "video/webm", true),
        "mp3" => ("mp3", "audio/mpeg", false),
        "wav" => ("wav", "audio/wav", false),
        "ogg" => ("ogg", "audio/ogg", false),
        _ => {
            return Err(StoreRejection::InvalidArgs(format!(
                "extension `.{ext_lower}` is not in the embedded media allowlist"
            )));
        }
    };
    check_payload_bounds_and_magic(bytes)?;
    Ok((clean_name, canon_ext, mime, is_video))
}

/// Strictly validates an online media URL (`https://` or `http://` only via `sanitize_hyperlink_url`).
pub fn sanitize_online_media_url(raw: &str) -> Result<String, StoreRejection> {
    let Some(clean) = sanitize_hyperlink_url(raw) else {
        return Err(StoreRejection::InvalidArgs(
            "online media URL rejected by security sanitizer".to_owned(),
        ));
    };
    if !(clean.starts_with("https://") || clean.starts_with("http://")) {
        return Err(StoreRejection::InvalidArgs(
            "online media URL must use http:// or https://".to_owned(),
        ));
    }
    if clean.len() > MAX_URL_BYTES || !is_valid_xml_text(&clean) {
        return Err(StoreRejection::InvalidArgs(
            "online media URL exceeds length limit or contains invalid XML characters".to_owned(),
        ));
    }
    Ok(clean)
}

/// Formats a byte count into a compact human-readable label (`"512 B"`, `"12 KB"`, `"1.4 MB"`).
#[must_use]
pub fn format_byte_size_label(bytes: usize) -> String {
    if bytes < 1024 {
        format!("{bytes} B")
    } else if bytes < 1024 * 1024 {
        let kb = (bytes + 512) / 1024;
        format!("{kb} KB")
    } else {
        let tenths = (bytes * 10 + (1024 * 1024 / 2)) / (1024 * 1024);
        format!("{}.{} MB", tenths / 10, tenths % 10)
    }
}

/// Returns the default inert OLE `ProgID` for an allowlisted file extension.
#[must_use]
pub fn default_prog_id_for_ext(ext: &str) -> &'static str {
    match ext.to_ascii_lowercase().as_str() {
        "pdf" => "AcroExch.Document",
        "xlsx" => "Excel.Sheet.12",
        "pptx" => "PowerPoint.Show.12",
        "docx" => "Word.Document.12",
        "rtf" => "Word.RTF.8",
        "odt" => "opendocument.WriterDocument.1",
        _ => "Package",
    }
}

pub(super) fn check_raw_memory_budget(
    pkg: &OoxmlPackage,
    add_bytes: usize,
) -> Result<(), StoreRejection> {
    let current_raw: usize = pkg.raw_parts().values().map(Vec::len).sum();
    if current_raw.saturating_add(add_bytes) > ResourceLimits::DEFAULT.max_memory_bytes {
        return Err(StoreRejection::InvalidArgs(
            "adding embedded payload exceeds max_memory_bytes limit".to_owned(),
        ));
    }
    Ok(())
}

pub(super) fn validate_optional_label(
    label: Option<&str>,
) -> Result<Option<String>, StoreRejection> {
    let Some(raw) = label else {
        return Ok(None);
    };
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    if trimmed.chars().count() > MAX_LABEL_CHARS || !is_valid_xml_text(trimmed) {
        return Err(StoreRejection::InvalidArgs(
            "media label must be <= 256 valid XML 1.0 characters".to_owned(),
        ));
    }
    Ok(Some(trimmed.to_owned()))
}

pub(super) fn validate_prog_id(raw: Option<&str>, ext: &str) -> Result<String, StoreRejection> {
    let Some(val) = raw else {
        return Ok(default_prog_id_for_ext(ext).to_owned());
    };
    let trimmed = val.trim();
    if trimmed.is_empty() {
        return Ok(default_prog_id_for_ext(ext).to_owned());
    }
    if trimmed.chars().count() > MAX_PROG_ID_CHARS
        || trimmed.chars().any(char::is_control)
        || !is_valid_xml_text(trimmed)
    {
        return Err(StoreRejection::InvalidArgs(
            "OLE ProgID must be <= 128 valid XML 1.0 characters".to_owned(),
        ));
    }
    Ok(trimmed.to_owned())
}

pub(super) fn allocate_numbered_part_id(
    pkg: &OoxmlPackage,
    prefix: &str,
    ext: &str,
) -> Result<PartId, StoreRejection> {
    for idx in 1u32..100_000 {
        let candidate = format!("{prefix}{idx}.{ext}");
        if !part_exists_case_insensitive(pkg, &candidate) {
            return PartId::new(candidate)
                .map_err(|e| StoreRejection::InvalidOperation(e.to_string()));
        }
    }
    Err(StoreRejection::InvalidOperation(format!(
        "exhausted OPC part identifiers under `{prefix}`"
    )))
}

pub(super) fn url_host_label(url: &str) -> String {
    let rest = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))
        .unwrap_or(url);
    let host = rest.split(['/', '?', '#']).next().unwrap_or(rest);
    if host.is_empty() {
        "online".to_owned()
    } else {
        host.to_owned()
    }
}

pub(super) fn poster_backdrop_svg(kind: EmbeddedObjectKind, w_pt: i64, h_pt: i64) -> Vec<u8> {
    let fill = match kind {
        EmbeddedObjectKind::Video => "#0F172A",
        EmbeddedObjectKind::Audio => "#1E293B",
        EmbeddedObjectKind::OnlineMedia => "#172554",
        EmbeddedObjectKind::OleObject => "#334155",
    };
    let accent = match kind {
        EmbeddedObjectKind::Video => "#2563EB",
        EmbeddedObjectKind::Audio => "#0D9488",
        EmbeddedObjectKind::OnlineMedia => "#4F46E5",
        EmbeddedObjectKind::OleObject => "#475569",
    };
    format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {w_pt} {h_pt}" width="{w_pt}" height="{h_pt}"><rect width="{w_pt}" height="{h_pt}" rx="8" fill="{fill}"/><rect x="1" y="1" width="{}" height="{}" rx="7" fill="none" stroke="{accent}" stroke-width="1.5" stroke-opacity="0.65"/></svg>"#,
        (w_pt - 2).max(1),
        (h_pt - 2).max(1),
    )
    .into_bytes()
}

pub(super) fn rocx_ext_elem(
    alloc: &mut NodeIdAllocator,
    local: &str,
    attrs: Vec<OoxmlAttribute>,
    children: Vec<OoxmlNode>,
) -> Arc<OoxmlElement> {
    Arc::new(OoxmlElement {
        id: alloc.alloc(),
        kind: NodeKind::Generic,
        prefix_tag: PrefixTag::Custom,
        namespace: XmlNamespace::from_uri(ROCX_EXT_NS),
        local_name: Arc::from(local),
        meta: ElementMeta::from_parts(
            Some(Arc::from("rocx")),
            Arc::from([NamespaceBinding {
                prefix: "rocx".to_owned(),
                namespace: XmlNamespace::from_uri(ROCX_EXT_NS),
            }]),
        ),
        attributes: attrs.into_boxed_slice(),
        children: children.into_boxed_slice(),
    })
}

pub(super) fn ole_office_elem(
    alloc: &mut NodeIdAllocator,
    local: &str,
    attrs: Vec<OoxmlAttribute>,
) -> Arc<OoxmlElement> {
    Arc::new(OoxmlElement {
        id: alloc.alloc(),
        kind: NodeKind::Generic,
        prefix_tag: PrefixTag::Custom,
        namespace: XmlNamespace::from_uri(OLE_OFFICE_NS),
        local_name: Arc::from(local),
        meta: ElementMeta::from_parts(
            Some(Arc::from("o")),
            Arc::from([NamespaceBinding {
                prefix: "o".to_owned(),
                namespace: XmlNamespace::from_uri(OLE_OFFICE_NS),
            }]),
        ),
        attributes: attrs.into_boxed_slice(),
        children: Box::new([]),
    })
}

pub(crate) fn apply_insert_ole_object(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    args: OleInsertArgs<'_>,
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    let OleInsertArgs {
        paragraph_id,
        offset,
        filename,
        bytes,
        prog_id,
        display_as_icon,
    } = args;
    let (clean_name, ext) = validate_ole_filename_and_bytes(filename, bytes)?;
    check_raw_memory_budget(pkg, bytes.len())?;
    let resolved_prog_id = validate_prog_id(prog_id, ext)?;

    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let para =
        require_paragraph_editable(&part, index, paragraph_id, offset, offset, true)?.clone();

    let emb_id = allocate_numbered_part_id(pkg, "word/embeddings/oleObject", "bin")?;
    let rel_target = relative_media_target(target_part, &emb_id);
    ensure_raw_part(pkg, emb_id.clone(), CONTENT_TYPE_OLE_OBJECT, bytes.to_vec())
        .map_err(map_store_err)?;
    let rel_id = add_relationship(
        pkg,
        Some(target_part),
        REL_TYPE_OLE_OBJECT,
        &rel_target,
        TargetMode::Internal,
    )
    .map_err(map_store_err)?;

    let builder = WmlBuilder::for_part(&part);
    let rels_builder = RelsAttrBuilder::for_part(&part);
    let doc_pr_id = allocate_unique_doc_pr_id(&part);
    let badge = ext.to_ascii_uppercase();
    let draw_aspect = if display_as_icon { "Icon" } else { "Content" };
    let icon_flag = if display_as_icon { "1" } else { "0" };

    let ole_elem = ole_office_elem(
        alloc,
        "OLEObject",
        vec![
            unprefixed_attr("Type", "Embed"),
            unprefixed_attr("ProgID", resolved_prog_id),
            unprefixed_attr("DrawAspect", draw_aspect),
            unprefixed_attr("ObjectID", format!("_{doc_pr_id}")),
            rels_builder.attr("id", &rel_id),
        ],
    );
    let meta_elem = rocx_ext_elem(
        alloc,
        "attachment",
        vec![
            unprefixed_attr("filename", clean_name.as_str()),
            unprefixed_attr("kindBadge", badge.as_str()),
            unprefixed_attr("sizeBytes", bytes.len().to_string()),
            unprefixed_attr("displayAsIcon", icon_flag),
        ],
        Vec::new(),
    );

    let obj_id = alloc.alloc();
    let raw_obj = builder.elem(
        obj_id,
        NodeKind::EmbeddedObject,
        "object",
        vec![
            builder.attr("dxaOrig", "3600"),
            builder.attr("dyaOrig", "960"),
        ],
        vec![OoxmlNode::Element(ole_elem), OoxmlNode::Element(meta_elem)],
    );
    let with_ns = ensure_ns_bindings_if_absent(
        &part,
        raw_obj,
        &[
            ("o", XmlNamespace::from_uri(OLE_OFFICE_NS)),
            ("rocx", XmlNamespace::from_uri(ROCX_EXT_NS)),
        ],
    );
    let obj_elem = rels_builder.with_rels_binding_if_needed(with_ns);
    let run = builder.elem(
        alloc.alloc(),
        NodeKind::Run,
        "r",
        Vec::new(),
        vec![OoxmlNode::Element(obj_elem)],
    );

    let updated_para = insert_inline_nodes_at_offset(
        &para,
        offset,
        vec![OoxmlNode::Element(run)],
        InlineInsertOptions {
            allow_inside_hyperlink: true,
            allow_inside_sdt: true,
        },
        &builder,
        alloc,
    )?;
    let updated_part = replace_element_in_part(&part, index, paragraph_id, updated_para)?;
    commit_part_to_package(pkg, index, updated_part);

    let mut touched_parts = vec![target_part.clone(), emb_id];
    if let Ok(rels_part) = rels_part_for(Some(target_part)) {
        push_unique_part(&mut touched_parts, rels_part);
    }
    Ok(AppliedOpSummary {
        impact: ImpactClass::Global,
        dirty_nodes: vec![paragraph_id],
        created_nodes: vec![obj_id],
        deleted_nodes: Vec::new(),
        touched_parts,
    })
}

pub(super) fn attach_media_ext_to_blip(
    elem: &Arc<OoxmlElement>,
    meta: &MediaExtMeta<'_>,
    rels_builder: &RelsAttrBuilder,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    if elem.kind == NodeKind::PictureBlip {
        let mut ext_children = Vec::new();
        if let Some(m_rid) = meta.media_rel_id {
            let tag = match meta.kind {
                EmbeddedObjectKind::Audio => "audioFile",
                _ => "videoFile",
            };
            ext_children.push(OoxmlNode::Element(a_elem(
                alloc,
                NodeKind::Generic,
                tag,
                vec![rels_builder.attr("link", m_rid)],
                Vec::new(),
            )));
        }
        let kind_str = match meta.kind {
            EmbeddedObjectKind::Audio => "audio",
            EmbeddedObjectKind::Video => "video",
            EmbeddedObjectKind::OnlineMedia => "online",
            EmbeddedObjectKind::OleObject => "ole",
        };
        let mut rocx_attrs = vec![
            unprefixed_attr("kind", kind_str),
            unprefixed_attr("kindBadge", meta.kind_badge),
            unprefixed_attr("label", meta.label),
            unprefixed_attr("sizeBytes", meta.size_bytes.to_string()),
        ];
        if let Some(fname) = meta.filename {
            rocx_attrs.push(unprefixed_attr("filename", fname));
        }
        if let Some(url) = meta.online_url {
            rocx_attrs.push(unprefixed_attr("url", url));
        }
        ext_children.push(OoxmlNode::Element(rocx_ext_elem(
            alloc,
            "media",
            rocx_attrs,
            Vec::new(),
        )));

        let ext_node = OoxmlNode::Element(a_elem(
            alloc,
            NodeKind::Generic,
            "ext",
            vec![unprefixed_attr("uri", ROCX_MEDIA_EXT_URI)],
            ext_children,
        ));
        let mut children = elem.children.to_vec();
        children.push(OoxmlNode::Element(a_elem(
            alloc,
            NodeKind::Generic,
            "extLst",
            Vec::new(),
            vec![ext_node],
        )));
        return elem.with_children(children);
    }

    let mut changed = false;
    let next_children: Vec<OoxmlNode> = elem
        .children
        .iter()
        .map(|c| {
            if let Some(ce) = c.as_element() {
                let updated = attach_media_ext_to_blip(ce, meta, rels_builder, alloc);
                if !Arc::ptr_eq(&updated, ce) {
                    changed = true;
                }
                OoxmlNode::Element(updated)
            } else {
                c.clone()
            }
        })
        .collect();
    if changed {
        elem.with_children(next_children)
    } else {
        Arc::clone(elem)
    }
}

pub(super) fn attach_hlink_click_to_doc_pr(
    doc_pr: Arc<OoxmlElement>,
    link_rid: &str,
    rels_builder: &RelsAttrBuilder,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    let hlink = a_elem(
        alloc,
        NodeKind::Generic,
        "hlinkClick",
        vec![rels_builder.attr("id", link_rid)],
        Vec::new(),
    );
    let mut children = doc_pr.children.to_vec();
    children.push(OoxmlNode::Element(hlink));
    doc_pr.with_children(children)
}
