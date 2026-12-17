use super::{
    BTreeSet, CRC32_TABLE, MAX_PNG_CHUNK_LEN, MAX_TREE_DEPTH, NodeKind, OoxmlElement, OoxmlNode,
    OoxmlPackage, OoxmlPart, PNG_SIGNATURE, PartId, REL_TYPE_COMMENTS, REL_TYPE_COMMENTS_EXTENDED,
    REL_TYPE_COMMENTS_EXTENSIBLE, REL_TYPE_COMMENTS_IDS, REL_TYPE_CUSTOM_PROPERTIES,
    REL_TYPE_HYPERLINK, REL_TYPE_PEOPLE, StoreError, StoreRejection, TargetMode, W16CEX_NS,
    W16SE_NS, XmlNamespace, memchr, part_name_key,
};

pub(super) const fn build_crc32_table() -> [u32; 256] {
    let mut table = [0u32; 256];
    let mut i = 0usize;
    while i < 256 {
        let mut crc = i as u32;
        let mut bit = 0;
        while bit < 8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
            bit += 1;
        }
        table[i] = crc;
        i += 1;
    }
    table
}

pub(super) fn crc32_bytes(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &b in data {
        let idx = ((crc ^ u32::from(b)) & 0xFF) as usize;
        crc = (crc >> 8) ^ CRC32_TABLE[idx];
    }
    !crc
}

pub(super) const fn is_jpeg_standalone_marker(marker: u8) -> bool {
    marker == 0x00 || marker == 0x01 || (marker >= 0xD0 && marker <= 0xD8)
}

pub(super) fn is_jpeg_metadata_marker(marker: u8, payload: &[u8], saw_exif: bool) -> bool {
    match marker {
        0xE1 | 0xE3..=0xEF | 0xFE => true,
        0xE2 => saw_exif || !payload.starts_with(b"ICC_PROFILE\0"),
        _ => false,
    }
}

pub(super) fn skip_jpeg_entropy_scan(bytes: &[u8], start: usize) -> Option<usize> {
    let mut pos = start;
    while pos < bytes.len() {
        let rel = memchr(0xFF, &bytes[pos..])?;
        let ff = pos + rel;
        let next = *bytes.get(ff + 1)?;
        match next {
            0x00 | 0xD0..=0xD7 => pos = ff + 2,
            0xFF => pos = ff + 1,
            _ => return Some(ff),
        }
    }
    None
}

pub(super) fn skip_jpeg_fill_bytes(bytes: &[u8], mut pos: usize) -> Option<(u8, usize)> {
    while pos < bytes.len() && bytes[pos] == 0xFF {
        pos += 1;
    }
    let marker = *bytes.get(pos)?;
    Some((marker, pos + 1))
}

pub(super) fn scan_jpeg_segments(bytes: &[u8], mut emit: Option<&mut Vec<u8>>) -> Option<bool> {
    if bytes.len() < 4 || bytes[0] != 0xFF || bytes[1] != 0xD8 {
        return None;
    }
    if let Some(out) = emit.as_deref_mut() {
        out.extend_from_slice(&[0xFF, 0xD8]);
    }
    let mut pos = 2usize;
    let mut stripped = false;
    let mut saw_exif = false;

    while pos < bytes.len() {
        if bytes[pos] != 0xFF {
            return None;
        }
        let (marker, next_pos) = skip_jpeg_fill_bytes(bytes, pos)?;
        pos = next_pos;

        if marker == 0xD9 {
            if let Some(out) = emit.as_deref_mut() {
                out.extend_from_slice(&[0xFF, 0xD9]);
            }
            return Some(stripped);
        }
        if is_jpeg_standalone_marker(marker) {
            if let Some(out) = emit.as_deref_mut() {
                out.extend_from_slice(&[0xFF, marker]);
            }
            continue;
        }

        let len_bytes: [u8; 2] = bytes.get(pos..pos + 2)?.try_into().ok()?;
        let seg_len = usize::from(u16::from_be_bytes(len_bytes));
        if seg_len < 2 {
            return None;
        }
        let seg_end = pos.checked_add(seg_len)?;
        let payload = bytes.get(pos + 2..seg_end)?;
        pos = seg_end;

        if marker == 0xDA {
            if let Some(out) = emit.as_deref_mut() {
                out.extend_from_slice(&[0xFF, marker]);
                out.extend_from_slice(&len_bytes);
                out.extend_from_slice(payload);
            }
            let next_marker = skip_jpeg_entropy_scan(bytes, pos)?;
            if let Some(out) = emit.as_deref_mut() {
                out.extend_from_slice(&bytes[pos..next_marker]);
            }
            pos = next_marker;
        } else if is_jpeg_metadata_marker(marker, payload, saw_exif) {
            if marker == 0xE1 {
                saw_exif = true;
            }
            stripped = true;
        } else if let Some(out) = emit.as_deref_mut() {
            out.extend_from_slice(&[0xFF, marker]);
            out.extend_from_slice(&len_bytes);
            out.extend_from_slice(payload);
        }
    }
    None
}

pub(super) const fn is_png_metadata_chunk(chunk_type: &[u8; 4]) -> bool {
    matches!(chunk_type, b"tEXt" | b"zTXt" | b"iTXt" | b"eXIf" | b"tIME")
}

pub(super) fn read_png_chunk_bounds(
    bytes: &[u8],
    pos: usize,
) -> Option<(usize, usize, usize, [u8; 4])> {
    let len_bytes: [u8; 4] = bytes.get(pos..pos + 4)?.try_into().ok()?;
    let len = usize::try_from(u32::from_be_bytes(len_bytes)).ok()?;
    if len > MAX_PNG_CHUNK_LEN {
        return None;
    }
    let type_start = pos + 4;
    let data_start = pos + 8;
    let data_end = data_start.checked_add(len)?;
    let chunk_end = data_end.checked_add(4)?;
    if chunk_end > bytes.len() {
        return None;
    }
    let chunk_type: [u8; 4] = bytes[type_start..data_start].try_into().ok()?;
    if !chunk_type.iter().all(u8::is_ascii_alphabetic) {
        return None;
    }
    let stored_crc = u32::from_be_bytes(bytes[data_end..chunk_end].try_into().ok()?);
    if crc32_bytes(&bytes[type_start..data_end]) != stored_crc {
        return None;
    }
    Some((len, data_end, chunk_end, chunk_type))
}

pub(super) fn scan_png_chunks(bytes: &[u8], mut emit: Option<&mut Vec<u8>>) -> Option<bool> {
    if !bytes.starts_with(PNG_SIGNATURE) {
        return None;
    }
    if let Some(out) = emit.as_deref_mut() {
        out.extend_from_slice(PNG_SIGNATURE);
    }
    let mut pos = PNG_SIGNATURE.len();
    let mut saw_ihdr = false;
    let mut saw_iend = false;
    let mut stripped = false;

    while pos < bytes.len() {
        let (len, _data_end, chunk_end, chunk_type) = read_png_chunk_bounds(bytes, pos)?;
        if !saw_ihdr {
            if &chunk_type != b"IHDR" {
                return None;
            }
            saw_ihdr = true;
        }
        if is_png_metadata_chunk(&chunk_type) {
            stripped = true;
        } else if let Some(out) = emit.as_deref_mut() {
            out.extend_from_slice(&bytes[pos..chunk_end]);
        }
        pos = chunk_end;
        if &chunk_type == b"IEND" {
            if len != 0 {
                return None;
            }
            saw_iend = true;
            break;
        }
    }

    (saw_ihdr && saw_iend).then_some(stripped)
}

/// Losslessly strips EXIF/XMP/IPTC/comment metadata from JPEG bytes and
/// `tEXt`/`zTXt`/`iTXt`/`eXIf`/`tIME` chunks from PNG bytes.
///
/// Returns `Some(cleaned)` only when valid metadata markers or chunks were removed,
/// leaving entropy-coded JPEG scan data and CRC-validated PNG chunks intact.
#[must_use]
pub fn scrub_image_metadata_bytes(bytes: &[u8]) -> Option<Vec<u8>> {
    if bytes.starts_with(b"\xFF\xD8") {
        let mut out = Vec::with_capacity(bytes.len());
        let stripped = scan_jpeg_segments(bytes, Some(&mut out))?;
        return stripped.then_some(out);
    }
    if bytes.starts_with(PNG_SIGNATURE) {
        let mut out = Vec::with_capacity(bytes.len());
        let stripped = scan_png_chunks(bytes, Some(&mut out))?;
        return stripped.then_some(out);
    }
    None
}

pub(super) fn image_has_metadata(bytes: &[u8]) -> bool {
    if bytes.starts_with(b"\xFF\xD8") {
        return scan_jpeg_segments(bytes, None) == Some(true);
    }
    if bytes.starts_with(PNG_SIGNATURE) {
        return scan_png_chunks(bytes, None) == Some(true);
    }
    false
}

pub(super) fn map_store_err(err: StoreError) -> StoreRejection {
    match err {
        StoreError::TreeInvariant { code, .. } => StoreRejection::TreeInvariant(code),
        StoreError::PackageInvariant { code, .. } => StoreRejection::PackageInvariant(code),
        other => StoreRejection::InvalidOperation(other.to_string()),
    }
}

pub(super) fn is_rels_part_path(part_id: &PartId) -> bool {
    let key = part_name_key(part_id.as_str());
    key == "_rels/.rels" || key.ends_with(".rels")
}

pub(super) fn collect_modeled_non_rels_ids(pkg: &OoxmlPackage) -> Vec<PartId> {
    pkg.parts()
        .keys()
        .filter(|id| !is_rels_part_path(id))
        .cloned()
        .collect()
}

pub(super) fn find_modeled_part_id(pkg: &OoxmlPackage, candidate: &PartId) -> Option<PartId> {
    let key = part_name_key(candidate.as_str());
    pkg.parts()
        .keys()
        .find(|pid| part_name_key(pid.as_str()) == key)
        .cloned()
}

pub(super) fn find_raw_part_id(pkg: &OoxmlPackage, candidate: &PartId) -> Option<PartId> {
    let key = part_name_key(candidate.as_str());
    pkg.raw_parts()
        .keys()
        .find(|pid| part_name_key(pid.as_str()) == key)
        .cloned()
}

pub(super) fn find_any_part_id(pkg: &OoxmlPackage, candidate: &PartId) -> Option<PartId> {
    find_modeled_part_id(pkg, candidate).or_else(|| find_raw_part_id(pkg, candidate))
}

pub(super) fn resolve_root_part_id(
    pkg: &OoxmlPackage,
    rel_type: &str,
    fallback_path: &str,
) -> Option<PartId> {
    if let Some(rel) = pkg.relationships().find_by_type(None, rel_type)
        && rel.target_mode == TargetMode::Internal
        && let Some(target) = &rel.resolved_target
        && let Some(actual) = find_modeled_part_id(pkg, target)
    {
        return Some(actual);
    }
    PartId::new(fallback_path)
        .ok()
        .and_then(|id| find_modeled_part_id(pkg, &id))
}

pub(super) fn collect_custom_property_part_ids(pkg: &OoxmlPackage) -> Vec<PartId> {
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    for rel in pkg.relationships().for_owner(None) {
        if rel.rel_type == REL_TYPE_CUSTOM_PROPERTIES
            && rel.target_mode == TargetMode::Internal
            && let Some(target) = &rel.resolved_target
            && let Some(actual) = find_any_part_id(pkg, target)
            && seen.insert(part_name_key(actual.as_str()))
        {
            out.push(actual);
        }
    }
    for pid in pkg.parts().keys().chain(pkg.raw_parts().keys()) {
        if part_name_key(pid.as_str()) == "docprops/custom.xml"
            && seen.insert(part_name_key(pid.as_str()))
        {
            out.push(pid.clone());
        }
    }
    out
}

pub(super) fn count_custom_props_in_part(pkg: &OoxmlPackage, pid: &PartId) -> usize {
    if let Some(part) = pkg.part(pid) {
        return part
            .root
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .filter(|e| e.local_name.as_ref() == "property")
            .count();
    }
    usize::from(pkg.raw_part(pid).is_some())
}

pub(super) fn is_comment_rel_type(rel_type: &str) -> bool {
    matches!(
        rel_type,
        REL_TYPE_COMMENTS
            | REL_TYPE_COMMENTS_EXTENDED
            | REL_TYPE_COMMENTS_IDS
            | REL_TYPE_COMMENTS_EXTENSIBLE
    )
}

pub(super) fn collect_comment_part_ids(pkg: &OoxmlPackage) -> Vec<PartId> {
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    for rel in pkg.relationships().all() {
        if is_comment_rel_type(&rel.rel_type)
            && rel.target_mode == TargetMode::Internal
            && let Some(target) = &rel.resolved_target
            && let Some(actual) = find_any_part_id(pkg, target)
            && seen.insert(part_name_key(actual.as_str()))
        {
            out.push(actual);
        }
    }
    for pid in pkg.parts().keys().chain(pkg.raw_parts().keys()) {
        let key = part_name_key(pid.as_str());
        if key.starts_with("word/comments")
            && key.ends_with(".xml")
            && !key.ends_with(".rels")
            && seen.insert(key)
        {
            out.push(pid.clone());
        }
    }
    out
}

pub(super) fn is_comment_marker(elem: &OoxmlElement) -> bool {
    matches!(
        elem.kind,
        NodeKind::CommentRangeStart | NodeKind::CommentRangeEnd | NodeKind::CommentReference
    ) || (elem.namespace == XmlNamespace::Wml
        && matches!(
            elem.local_name.as_ref(),
            "commentRangeStart" | "commentRangeEnd" | "commentReference"
        ))
}

pub(super) fn collect_people_part_ids(pkg: &OoxmlPackage) -> Vec<PartId> {
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    for rel in pkg.relationships().all() {
        if rel.rel_type == REL_TYPE_PEOPLE
            && rel.target_mode == TargetMode::Internal
            && let Some(target) = &rel.resolved_target
            && let Some(actual) = find_any_part_id(pkg, target)
            && seen.insert(part_name_key(actual.as_str()))
        {
            out.push(actual);
        }
    }
    for pid in pkg.parts().keys().chain(pkg.raw_parts().keys()) {
        let key = part_name_key(pid.as_str());
        if key == "word/people.xml" && seen.insert(key) {
            out.push(pid.clone());
        }
    }
    out
}

pub(super) fn count_people_records_in_part(pkg: &OoxmlPackage, pid: &PartId) -> usize {
    if let Some(part) = pkg.part(pid) {
        let person_count = part
            .root
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .filter(|e| {
                e.local_name.as_ref() == "person" || e.local_name.as_ref() == "presenceInfo"
            })
            .count();
        return person_count;
    }
    usize::from(pkg.raw_part(pid).is_some())
}

pub(super) fn is_modern_comment_pii_elem_local(local: &str) -> bool {
    matches!(local, "mention" | "task" | "reaction")
}

pub(super) fn count_comment_elem_own_pii(elem: &OoxmlElement) -> usize {
    let mut count = 0usize;
    if elem
        .wml_attr("author")
        .is_some_and(|a| !a.is_empty() && a != "Author")
    {
        count += 1;
    }
    if elem.wml_attr("initials").is_some_and(|s| !s.is_empty()) {
        count += 1;
    }
    if elem.wml_attr("date").is_some_and(|s| !s.is_empty()) {
        count += 1;
    }
    count
}

pub(super) fn count_extensible_elem_own_pii(elem: &OoxmlElement, local: &str) -> usize {
    match local {
        "commentExtensible" => elem
            .attributes
            .iter()
            .filter(|attr| {
                matches!(
                    attr.local_name.as_ref(),
                    "dateUtc" | "assignee" | "assigneeUserId" | "providerId" | "userId" | "author"
                ) && !attr.value.is_empty()
            })
            .count(),
        "task" => elem
            .attributes
            .iter()
            .filter(|attr| {
                matches!(
                    attr.local_name.as_ref(),
                    "assignee" | "assigneeUserId" | "providerId" | "userId"
                ) && !attr.value.is_empty()
            })
            .count(),
        "reaction" => elem
            .attributes
            .iter()
            .filter(|attr| {
                let l = attr.local_name.as_ref();
                ((l == "author" && attr.value.as_ref() != "Author")
                    || matches!(l, "userId" | "providerId" | "dateUtc" | "date"))
                    && !attr.value.is_empty()
            })
            .count(),
        _ if is_modern_comment_pii_elem_local(local)
            && matches!(elem.namespace.as_str(), W16SE_NS | W16CEX_NS) =>
        {
            1
        }
        _ => 0,
    }
}

pub(super) fn count_modern_comment_pii_in_elem(elem: &OoxmlElement, depth: usize) -> usize {
    if depth > MAX_TREE_DEPTH {
        return 0;
    }
    let local = elem.local_name.as_ref();
    let mut count = if elem.kind == NodeKind::Comment || elem.is_wml("comment") {
        count_comment_elem_own_pii(elem)
    } else {
        count_extensible_elem_own_pii(elem, local)
    };
    for child in &elem.children {
        if let Some(ce) = child.as_element() {
            count += count_modern_comment_pii_in_elem(ce, depth + 1);
        }
    }
    count
}

pub(super) fn is_main_comments_part(pkg: &OoxmlPackage, part: &OoxmlPart) -> bool {
    if part_name_key(part.part_id.as_str()) == "word/comments.xml" {
        return true;
    }
    if part
        .root
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .any(|e| e.kind == NodeKind::Comment || e.is_wml("comment"))
    {
        return true;
    }
    let target_key = part_name_key(part.part_id.as_str());
    pkg.relationships().all().any(|r| {
        r.rel_type == REL_TYPE_COMMENTS
            && r.target_mode == TargetMode::Internal
            && r.resolved_target
                .as_ref()
                .is_some_and(|t| part_name_key(t.as_str()) == target_key)
    })
}

pub(super) fn collect_comment_mailto_rids(pkg: &OoxmlPackage, pid: &PartId) -> BTreeSet<String> {
    pkg.relationships()
        .for_owner(Some(pid))
        .iter()
        .filter(|r| {
            r.rel_type == REL_TYPE_HYPERLINK
                && r.target_mode == TargetMode::External
                && r.raw_target
                    .trim()
                    .to_ascii_lowercase()
                    .starts_with("mailto:")
        })
        .map(|r| r.id.clone())
        .collect()
}

pub(super) fn count_people_and_comment_pii(pkg: &OoxmlPackage) -> usize {
    let mut total: usize = collect_people_part_ids(pkg)
        .iter()
        .map(|pid| count_people_records_in_part(pkg, pid))
        .sum();
    for pid in collect_comment_part_ids(pkg) {
        if let Some(part) = pkg.part(&pid) {
            total += count_modern_comment_pii_in_elem(&part.root, 0);
            if is_main_comments_part(pkg, part) {
                total += collect_comment_mailto_rids(pkg, &pid).len();
            }
        }
    }
    total
}

pub(super) fn attr_upper(elem: &OoxmlElement, local: &str) -> Option<String> {
    elem.attributes
        .iter()
        .find(|a| a.local_name.as_ref() == local)
        .map(|a| a.value.to_ascii_uppercase())
}

pub(super) fn collect_defined_comments_from_parts(
    pkg: &OoxmlPackage,
    comment_parts: &[PartId],
) -> (usize, BTreeSet<String>, BTreeSet<String>) {
    let mut defined_ids = BTreeSet::new();
    let mut defined_para_ids = BTreeSet::new();
    let mut total = 0usize;
    for pid in comment_parts {
        let Some(part) = pkg.part(pid) else {
            continue;
        };
        for elem in part.root.children.iter().filter_map(OoxmlNode::as_element) {
            if elem.kind != NodeKind::Comment && !elem.is_wml("comment") {
                continue;
            }
            total += 1;
            if let Some(id) = elem.wml_attr("id") {
                defined_ids.insert(id.to_owned());
            }
            for inner in elem.children.iter().filter_map(OoxmlNode::as_element) {
                if let Some(pid_attr) = inner.attr(&XmlNamespace::W14, "paraId") {
                    defined_para_ids.insert(pid_attr.to_ascii_uppercase());
                }
            }
        }
    }
    (total, defined_ids, defined_para_ids)
}

pub(super) fn collect_linked_durable_ids_and_orphans(
    pkg: &OoxmlPackage,
    comment_parts: &[PartId],
    defined_para_ids: &BTreeSet<String>,
) -> (BTreeSet<String>, usize) {
    let mut defined_durable_ids = BTreeSet::new();
    let mut orphans = 0usize;
    for pid in comment_parts {
        let Some(part) = pkg.part(pid) else {
            continue;
        };
        for elem in part.root.children.iter().filter_map(OoxmlNode::as_element) {
            if elem.local_name.as_ref() != "commentId" {
                continue;
            }
            let Some(p_val) = attr_upper(elem, "paraId") else {
                continue;
            };
            if defined_para_ids.contains(&p_val) {
                if let Some(d_val) = attr_upper(elem, "durableId") {
                    defined_durable_ids.insert(d_val);
                }
            } else {
                orphans += 1;
            }
        }
    }
    (defined_durable_ids, orphans)
}

pub(super) fn count_unlinked_ext_and_cex_entries(
    pkg: &OoxmlPackage,
    comment_parts: &[PartId],
    defined_para_ids: &BTreeSet<String>,
    defined_durable_ids: &BTreeSet<String>,
) -> usize {
    let mut orphans = 0usize;
    for pid in comment_parts {
        let Some(part) = pkg.part(pid) else {
            continue;
        };
        for elem in part.root.children.iter().filter_map(OoxmlNode::as_element) {
            match elem.local_name.as_ref() {
                "commentEx"
                    if attr_upper(elem, "paraId")
                        .is_none_or(|pv| !defined_para_ids.contains(&pv)) =>
                {
                    orphans += 1;
                }
                "commentExtensible"
                    if attr_upper(elem, "durableId")
                        .is_none_or(|dv| !defined_durable_ids.contains(&dv)) =>
                {
                    orphans += 1;
                }
                _ => {}
            }
        }
    }
    orphans
}

pub(super) fn collect_marker_comment_ids(
    elem: &OoxmlElement,
    depth: usize,
    out: &mut BTreeSet<String>,
    unnamed_markers: &mut usize,
) {
    if depth > MAX_TREE_DEPTH {
        return;
    }
    if is_comment_marker(elem) {
        match elem.wml_attr("id") {
            Some(id) if !id.is_empty() => {
                out.insert(id.to_owned());
            }
            _ => *unnamed_markers += 1,
        }
        return;
    }
    for child in &elem.children {
        if let Some(ce) = child.as_element() {
            collect_marker_comment_ids(ce, depth + 1, out, unnamed_markers);
        }
    }
}

pub(super) fn count_comments_across_package(pkg: &OoxmlPackage) -> usize {
    let comment_parts = collect_comment_part_ids(pkg);
    let (mut total, defined_ids, defined_para_ids) =
        collect_defined_comments_from_parts(pkg, &comment_parts);
    let (defined_durable_ids, orphan_cids) =
        collect_linked_durable_ids_and_orphans(pkg, &comment_parts, &defined_para_ids);
    total += orphan_cids;
    total += count_unlinked_ext_and_cex_entries(
        pkg,
        &comment_parts,
        &defined_para_ids,
        &defined_durable_ids,
    );

    let mut marker_ids = BTreeSet::new();
    let mut unnamed = 0usize;
    for pid in collect_modeled_non_rels_ids(pkg) {
        if let Some(part) = pkg.part(&pid) {
            collect_marker_comment_ids(&part.root, 0, &mut marker_ids, &mut unnamed);
        }
    }
    for id in marker_ids {
        if !defined_ids.contains(&id) {
            total += 1;
        }
    }
    total + unnamed
}

pub(super) fn is_counted_revision_local(local: &str) -> bool {
    matches!(
        local,
        "ins"
            | "del"
            | "moveFrom"
            | "moveTo"
            | "moveFromRangeStart"
            | "moveToRangeStart"
            | "rPrChange"
            | "pPrChange"
            | "tblPrChange"
            | "tblPrExChange"
            | "trPrChange"
            | "tcPrChange"
            | "sectPrChange"
            | "tblGridChange"
            | "cellIns"
            | "cellDel"
            | "cellMerge"
            | "numberingChange"
            | "customXmlInsRangeStart"
            | "customXmlDelRangeStart"
            | "customXmlMoveFromRangeStart"
            | "customXmlMoveToRangeStart"
    )
}

pub(super) fn is_extra_revision_marker_local(local: &str) -> bool {
    matches!(
        local,
        "rPrChange"
            | "pPrChange"
            | "tblPrChange"
            | "tblPrExChange"
            | "trPrChange"
            | "tcPrChange"
            | "sectPrChange"
            | "tblGridChange"
            | "cellIns"
            | "cellDel"
            | "cellMerge"
            | "numberingChange"
            | "customXmlInsRangeStart"
            | "customXmlInsRangeEnd"
            | "customXmlDelRangeStart"
            | "customXmlDelRangeEnd"
            | "customXmlMoveFromRangeStart"
            | "customXmlMoveFromRangeEnd"
            | "customXmlMoveToRangeStart"
            | "customXmlMoveToRangeEnd"
    )
}
