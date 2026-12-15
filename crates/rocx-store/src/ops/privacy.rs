//! Privacy metadata inspection, lossless JPEG/PNG metadata scrubbing, and package scrub primitive.

use std::collections::BTreeSet;
use std::sync::Arc;

use memchr::memchr;
use rocx_contracts::{PartId, PrivacyAuditReport, PrivacyScrubOptions, PrivacyScrubReport};

use crate::errors::{StoreError, StoreRejection};
use crate::namespaces::{APP_PROPS_NS, W16CEX_NS, W16SE_NS, XmlNamespace};
use crate::opc::{
    REL_TYPE_COMMENTS, REL_TYPE_COMMENTS_EXTENDED, REL_TYPE_COMMENTS_EXTENSIBLE,
    REL_TYPE_COMMENTS_IDS, REL_TYPE_CORE_PROPERTIES, REL_TYPE_CUSTOM_PROPERTIES,
    REL_TYPE_EXTENDED_PROPERTIES, REL_TYPE_HYPERLINK, REL_TYPE_IMAGE, REL_TYPE_PEOPLE,
    REL_TYPE_PRINTER_SETTINGS, TargetMode,
};
use crate::opc_names::{part_name_key, rels_part_for};
use crate::ops::comments::{collect_active_package_authors, sync_people_part};
use crate::ops::lifecycle::{LifecycleSummary, read_app_properties_summary, read_core_properties};
use crate::ops::review::accept_all_revisions_in_part;
use crate::ops::text::is_run_like;
use crate::ops::{is_rpr, push_unique_part};
use crate::package::OoxmlPackage;
use crate::package_edit::{
    ensure_part, remove_empty_rels_part, remove_part, remove_relationship, sync_content_types_bytes,
};
use crate::revision_view::read_tracking_settings;
use crate::store::StoryScope;
use crate::tree::{NodeIdAllocator, NodeKind, OoxmlElement, OoxmlNode, OoxmlPart, OoxmlText};

const PNG_SIGNATURE: &[u8; 8] = b"\x89PNG\r\n\x1a\n";
const MAX_PNG_CHUNK_LEN: usize = 0x7FFF_FFFF;
const MAX_TREE_DEPTH: usize = 256;

const CRC32_TABLE: [u32; 256] = build_crc32_table();

const fn build_crc32_table() -> [u32; 256] {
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

fn crc32_bytes(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &b in data {
        let idx = ((crc ^ u32::from(b)) & 0xFF) as usize;
        crc = (crc >> 8) ^ CRC32_TABLE[idx];
    }
    !crc
}

const fn is_jpeg_standalone_marker(marker: u8) -> bool {
    marker == 0x00 || marker == 0x01 || (marker >= 0xD0 && marker <= 0xD8)
}

fn is_jpeg_metadata_marker(marker: u8, payload: &[u8], saw_exif: bool) -> bool {
    match marker {
        0xE1 | 0xE3..=0xEF | 0xFE => true,
        0xE2 => saw_exif || !payload.starts_with(b"ICC_PROFILE\0"),
        _ => false,
    }
}

fn skip_jpeg_entropy_scan(bytes: &[u8], start: usize) -> Option<usize> {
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

fn skip_jpeg_fill_bytes(bytes: &[u8], mut pos: usize) -> Option<(u8, usize)> {
    while pos < bytes.len() && bytes[pos] == 0xFF {
        pos += 1;
    }
    let marker = *bytes.get(pos)?;
    Some((marker, pos + 1))
}

fn scan_jpeg_segments(bytes: &[u8], mut emit: Option<&mut Vec<u8>>) -> Option<bool> {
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

const fn is_png_metadata_chunk(chunk_type: &[u8; 4]) -> bool {
    matches!(chunk_type, b"tEXt" | b"zTXt" | b"iTXt" | b"eXIf" | b"tIME")
}

fn read_png_chunk_bounds(bytes: &[u8], pos: usize) -> Option<(usize, usize, usize, [u8; 4])> {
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

fn scan_png_chunks(bytes: &[u8], mut emit: Option<&mut Vec<u8>>) -> Option<bool> {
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

fn image_has_metadata(bytes: &[u8]) -> bool {
    if bytes.starts_with(b"\xFF\xD8") {
        return scan_jpeg_segments(bytes, None) == Some(true);
    }
    if bytes.starts_with(PNG_SIGNATURE) {
        return scan_png_chunks(bytes, None) == Some(true);
    }
    false
}

fn map_store_err(err: StoreError) -> StoreRejection {
    match err {
        StoreError::TreeInvariant { code, .. } => StoreRejection::TreeInvariant(code),
        StoreError::PackageInvariant { code, .. } => StoreRejection::PackageInvariant(code),
        other => StoreRejection::InvalidOperation(other.to_string()),
    }
}

fn is_rels_part_path(part_id: &PartId) -> bool {
    let key = part_name_key(part_id.as_str());
    key == "_rels/.rels" || key.ends_with(".rels")
}

fn collect_modeled_non_rels_ids(pkg: &OoxmlPackage) -> Vec<PartId> {
    pkg.parts()
        .keys()
        .filter(|id| !is_rels_part_path(id))
        .cloned()
        .collect()
}

fn find_modeled_part_id(pkg: &OoxmlPackage, candidate: &PartId) -> Option<PartId> {
    let key = part_name_key(candidate.as_str());
    pkg.parts()
        .keys()
        .find(|pid| part_name_key(pid.as_str()) == key)
        .cloned()
}

fn find_raw_part_id(pkg: &OoxmlPackage, candidate: &PartId) -> Option<PartId> {
    let key = part_name_key(candidate.as_str());
    pkg.raw_parts()
        .keys()
        .find(|pid| part_name_key(pid.as_str()) == key)
        .cloned()
}

fn find_any_part_id(pkg: &OoxmlPackage, candidate: &PartId) -> Option<PartId> {
    find_modeled_part_id(pkg, candidate).or_else(|| find_raw_part_id(pkg, candidate))
}

fn resolve_root_part_id(pkg: &OoxmlPackage, rel_type: &str, fallback_path: &str) -> Option<PartId> {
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

fn collect_custom_property_part_ids(pkg: &OoxmlPackage) -> Vec<PartId> {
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

fn count_custom_props_in_part(pkg: &OoxmlPackage, pid: &PartId) -> usize {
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

fn is_comment_rel_type(rel_type: &str) -> bool {
    matches!(
        rel_type,
        REL_TYPE_COMMENTS
            | REL_TYPE_COMMENTS_EXTENDED
            | REL_TYPE_COMMENTS_IDS
            | REL_TYPE_COMMENTS_EXTENSIBLE
    )
}

fn collect_comment_part_ids(pkg: &OoxmlPackage) -> Vec<PartId> {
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

fn is_comment_marker(elem: &OoxmlElement) -> bool {
    matches!(
        elem.kind,
        NodeKind::CommentRangeStart | NodeKind::CommentRangeEnd | NodeKind::CommentReference
    ) || (elem.namespace == XmlNamespace::Wml
        && matches!(
            elem.local_name.as_ref(),
            "commentRangeStart" | "commentRangeEnd" | "commentReference"
        ))
}

fn collect_people_part_ids(pkg: &OoxmlPackage) -> Vec<PartId> {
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

fn count_people_records_in_part(pkg: &OoxmlPackage, pid: &PartId) -> usize {
    if let Some(part) = pkg.part(pid) {
        let person_count = part
            .root
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .filter(|e| e.local_name.as_ref() == "person" || e.local_name.as_ref() == "presenceInfo")
            .count();
        return person_count;
    }
    usize::from(pkg.raw_part(pid).is_some())
}

fn is_modern_comment_pii_elem_local(local: &str) -> bool {
    matches!(local, "mention" | "task" | "reaction")
}

fn count_comment_elem_own_pii(elem: &OoxmlElement) -> usize {
    let mut count = 0usize;
    if elem.wml_attr("author").is_some_and(|a| !a.is_empty() && a != "Author") {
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

fn count_extensible_elem_own_pii(elem: &OoxmlElement, local: &str) -> usize {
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

fn count_modern_comment_pii_in_elem(elem: &OoxmlElement, depth: usize) -> usize {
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

fn is_main_comments_part(pkg: &OoxmlPackage, part: &OoxmlPart) -> bool {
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

fn collect_comment_mailto_rids(pkg: &OoxmlPackage, pid: &PartId) -> BTreeSet<String> {
    pkg.relationships()
        .for_owner(Some(pid))
        .iter()
        .filter(|r| {
            r.rel_type == REL_TYPE_HYPERLINK
                && r.target_mode == TargetMode::External
                && r.raw_target.trim().to_ascii_lowercase().starts_with("mailto:")
        })
        .map(|r| r.id.clone())
        .collect()
}

fn count_people_and_comment_pii(pkg: &OoxmlPackage) -> usize {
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

fn attr_upper(elem: &OoxmlElement, local: &str) -> Option<String> {
    elem.attributes
        .iter()
        .find(|a| a.local_name.as_ref() == local)
        .map(|a| a.value.to_ascii_uppercase())
}

fn collect_defined_comments_from_parts(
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

fn collect_linked_durable_ids_and_orphans(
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

fn count_unlinked_ext_and_cex_entries(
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

fn collect_marker_comment_ids(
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

fn count_comments_across_package(pkg: &OoxmlPackage) -> usize {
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

fn is_counted_revision_local(local: &str) -> bool {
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

fn is_extra_revision_marker_local(local: &str) -> bool {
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

fn is_rsid_attr(attr: &crate::tree::OoxmlAttribute) -> bool {
    attr.namespace == XmlNamespace::Wml && attr.local_name.starts_with("rsid")
}

#[derive(Default)]
struct PartAuditStats {
    revisions: usize,
    rsids: usize,
    has_printer_or_xslt: bool,
}

fn scan_elem_audit_stats(elem: &OoxmlElement, depth: usize, stats: &mut PartAuditStats) {
    if depth > MAX_TREE_DEPTH {
        return;
    }
    stats.rsids += elem.attributes.iter().filter(|a| is_rsid_attr(a)).count();
    if elem.namespace == XmlNamespace::Wml {
        let local = elem.local_name.as_ref();
        if is_counted_revision_local(local) {
            stats.revisions += 1;
        }
        if matches!(local, "rsid" | "rsidRoot")
            || (local == "rsids"
                && !elem.children.iter().any(|c| {
                    c.as_element()
                        .is_some_and(|e| e.is_wml("rsid") || e.is_wml("rsidRoot"))
                }))
        {
            stats.rsids += 1;
        }
        if matches!(local, "printerSettings" | "saveThroughXslt") {
            stats.has_printer_or_xslt = true;
        }
    }
    for child in &elem.children {
        if let Some(ce) = child.as_element() {
            scan_elem_audit_stats(ce, depth + 1, stats);
        }
    }
}

fn collect_printer_settings_part_ids(pkg: &OoxmlPackage) -> Vec<PartId> {
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    for rel in pkg.relationships().all() {
        if (rel.rel_type == REL_TYPE_PRINTER_SETTINGS || rel.rel_type.ends_with("/printerSettings"))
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
        if key.starts_with("word/printersettings/") && seen.insert(key) {
            out.push(pid.clone());
        }
    }
    out
}

fn collect_image_part_ids(pkg: &OoxmlPackage) -> Vec<PartId> {
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    for pid in pkg.raw_parts().keys() {
        let key = part_name_key(pid.as_str());
        if key.starts_with("word/media/") && seen.insert(key) {
            out.push(pid.clone());
        }
    }
    for rel in pkg.relationships().all() {
        if rel.rel_type == REL_TYPE_IMAGE
            && rel.target_mode == TargetMode::Internal
            && let Some(target) = &rel.resolved_target
            && let Some(actual) = find_raw_part_id(pkg, target)
            && seen.insert(part_name_key(actual.as_str()))
        {
            out.push(actual);
        }
    }
    out
}

fn core_part_has_metadata(pkg: &OoxmlPackage) -> bool {
    let core = read_core_properties(pkg);
    if core.title.is_some()
        || core.subject.is_some()
        || core.creator.is_some()
        || core.keywords.is_some()
        || core.description.is_some()
        || core.category.is_some()
        || core.last_modified_by.is_some()
        || core.created.is_some()
        || core.modified.is_some()
    {
        return true;
    }
    resolve_root_part_id(pkg, REL_TYPE_CORE_PROPERTIES, "docProps/core.xml")
        .and_then(|pid| pkg.part(&pid))
        .is_some_and(|part| {
            part.root
                .children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .any(|e| {
                    e.children
                        .iter()
                        .any(|c| c.as_text().is_some_and(|t| !t.value.is_empty()))
                })
        })
}

/// Audits an OOXML package for identifying metadata, comments, revisions, RSIDs,
/// printer/XSLT settings, and embedded JPEG/PNG image metadata.
#[must_use]
pub fn audit_privacy_metadata(pkg: &OoxmlPackage) -> PrivacyAuditReport {
    let core = read_core_properties(pkg);
    let app = read_app_properties_summary(pkg);
    let custom_property_count = collect_custom_property_part_ids(pkg)
        .iter()
        .map(|pid| count_custom_props_in_part(pkg, pid))
        .sum();
    let comment_count = count_comments_across_package(pkg);

    let mut stats = PartAuditStats::default();
    for pid in collect_modeled_non_rels_ids(pkg) {
        if let Some(part) = pkg.part(&pid) {
            scan_elem_audit_stats(&part.root, 0, &mut stats);
        }
    }
    if read_tracking_settings(pkg).track_revisions {
        stats.revisions += 1;
    }

    let has_printer_rels = pkg.relationships().all().any(|r| {
        r.rel_type == REL_TYPE_PRINTER_SETTINGS || r.rel_type.ends_with("/printerSettings")
    });
    let has_printer_settings = stats.has_printer_or_xslt
        || has_printer_rels
        || !collect_printer_settings_part_ids(pkg).is_empty();

    let images_with_metadata = collect_image_part_ids(pkg)
        .iter()
        .filter(|pid| pkg.raw_part(pid).is_some_and(image_has_metadata))
        .count();
    let people_count = count_people_and_comment_pii(pkg);

    PrivacyAuditReport {
        has_core_metadata: core_part_has_metadata(pkg),
        author: core.creator,
        last_saved_by: core.last_modified_by,
        company: app.company,
        custom_property_count,
        comment_count,
        revision_count: stats.revisions,
        rsid_count: stats.rsids,
        has_printer_settings,
        images_with_metadata,
        people_count,
    }
}

fn scrub_core_properties_part(
    pkg: &mut OoxmlPackage,
    touched: &mut Vec<PartId>,
) -> Result<usize, StoreRejection> {
    let Some(core_id) = resolve_root_part_id(pkg, REL_TYPE_CORE_PROPERTIES, "docProps/core.xml")
    else {
        return Ok(0);
    };
    let Some(part) = pkg.part(&core_id).cloned() else {
        return Ok(0);
    };
    let mut cleared = 0usize;
    let mut next_children = Vec::with_capacity(part.root.children.len());
    for node in &part.root.children {
        if let Some(elem) = node.as_element() {
            if elem
                .children
                .iter()
                .any(|c| c.as_text().is_some_and(|t| !t.value.is_empty()))
            {
                cleared += 1;
            }
            continue;
        }
        next_children.push(node.clone());
    }
    if next_children.len() == part.root.children.len() && cleared == 0 {
        return Ok(0);
    }
    let updated = OoxmlPart {
        part_id: part.part_id,
        content_type: part.content_type,
        root: part.root.with_children(next_children),
    };
    ensure_part(pkg, updated).map_err(map_store_err)?;
    push_unique_part(touched, core_id);
    Ok(cleared)
}

fn is_app_elem_namespace(elem: &OoxmlElement) -> bool {
    elem.namespace.as_str() == APP_PROPS_NS || elem.namespace == XmlNamespace::None
}

fn elem_text_value(elem: &OoxmlElement) -> String {
    let mut out = String::new();
    for child in &elem.children {
        if let Some(t) = child.as_text() {
            out.push_str(&t.value);
        }
    }
    out
}

fn scrub_app_properties_part(
    pkg: &mut OoxmlPackage,
    touched: &mut Vec<PartId>,
) -> Result<usize, StoreRejection> {
    let Some(app_id) = resolve_root_part_id(pkg, REL_TYPE_EXTENDED_PROPERTIES, "docProps/app.xml")
    else {
        return Ok(0);
    };
    let Some(part) = pkg.part(&app_id).cloned() else {
        return Ok(0);
    };
    let mut alloc = NodeIdAllocator::from_part(&part);
    let mut cleared = 0usize;
    let mut changed = false;
    let mut next_children = Vec::with_capacity(part.root.children.len());

    for node in &part.root.children {
        let Some(elem) = node.as_element() else {
            next_children.push(node.clone());
            continue;
        };
        if !is_app_elem_namespace(elem) {
            next_children.push(node.clone());
            continue;
        }
        let local = elem.local_name.as_ref();
        if matches!(local, "Company" | "Manager" | "TotalTime" | "HyperlinkBase") {
            changed = true;
            if !elem_text_value(elem).is_empty() {
                cleared += 1;
            }
            continue;
        }
        if local == "Application" {
            let current = elem_text_value(elem);
            if !current.is_empty() && current != "Rocx" {
                changed = true;
                cleared += 1;
                let text_node = OoxmlNode::Text(Arc::new(OoxmlText {
                    id: alloc.alloc(),
                    value: Box::from("Rocx"),
                }));
                next_children.push(OoxmlNode::Element(elem.with_children(vec![text_node])));
                continue;
            }
        }
        next_children.push(node.clone());
    }

    if !changed {
        return Ok(0);
    }
    let updated = OoxmlPart {
        part_id: part.part_id,
        content_type: part.content_type,
        root: part.root.with_children(next_children),
    };
    ensure_part(pkg, updated).map_err(map_store_err)?;
    push_unique_part(touched, app_id);
    Ok(cleared)
}

fn scrub_custom_properties(
    pkg: &mut OoxmlPackage,
    touched: &mut Vec<PartId>,
) -> Result<usize, StoreRejection> {
    let mut removed = 0usize;
    for pid in collect_custom_property_part_ids(pkg) {
        let count = count_custom_props_in_part(pkg, &pid).max(1);
        if remove_part(pkg, &pid).map_err(map_store_err)? {
            removed += count;
            push_unique_part(touched, pid);
            if let Ok(root_rels) = rels_part_for(None) {
                push_unique_part(touched, root_rels);
            }
        }
    }
    let dangling: Vec<(Option<PartId>, String)> = pkg
        .relationships()
        .all()
        .filter(|r| r.rel_type == REL_TYPE_CUSTOM_PROPERTIES)
        .map(|r| (r.owner.clone(), r.id.clone()))
        .collect();
    for (owner, rid) in dangling {
        if remove_relationship(pkg, owner.as_ref(), &rid)
            .map_err(map_store_err)?
            .is_some()
            && let Ok(rels_id) = rels_part_for(owner.as_ref())
        {
            push_unique_part(touched, rels_id);
        }
    }
    Ok(removed)
}

fn strip_all_comment_markers_in_elem(
    elem: &Arc<OoxmlElement>,
) -> (Option<Arc<OoxmlElement>>, bool) {
    if is_comment_marker(elem) {
        return (None, true);
    }
    let mut changed = false;
    let mut lost_comment_ref = false;
    let mut next_children = Vec::with_capacity(elem.children.len());
    for child in &elem.children {
        let Some(ce) = child.as_element() else {
            next_children.push(child.clone());
            continue;
        };
        if is_comment_marker(ce) {
            changed = true;
            if ce.kind == NodeKind::CommentReference || ce.is_wml("commentReference") {
                lost_comment_ref = true;
            }
            continue;
        }
        let (kept, sub_changed) = strip_all_comment_markers_in_elem(ce);
        if sub_changed {
            changed = true;
        }
        if let Some(k) = kept {
            next_children.push(OoxmlNode::Element(k));
        }
    }
    if !changed {
        return (Some(Arc::clone(elem)), false);
    }
    if lost_comment_ref
        && is_run_like(elem)
        && !next_children
            .iter()
            .any(|c| c.as_element().is_some_and(|e| !is_rpr(e)) || c.is_text())
    {
        return (None, true);
    }
    (Some(elem.with_children(next_children)), true)
}

fn scrub_comments(
    pkg: &mut OoxmlPackage,
    touched: &mut Vec<PartId>,
) -> Result<usize, StoreRejection> {
    let expected_count = count_comments_across_package(pkg);
    for pid in collect_comment_part_ids(pkg) {
        if remove_part(pkg, &pid).map_err(map_store_err)? {
            push_unique_part(touched, pid);
        }
    }
    let dangling: Vec<(Option<PartId>, String)> = pkg
        .relationships()
        .all()
        .filter(|r| is_comment_rel_type(&r.rel_type))
        .map(|r| (r.owner.clone(), r.id.clone()))
        .collect();
    for (owner, rid) in dangling {
        if remove_relationship(pkg, owner.as_ref(), &rid)
            .map_err(map_store_err)?
            .is_some()
            && let Ok(rels_id) = rels_part_for(owner.as_ref())
        {
            push_unique_part(touched, rels_id);
        }
    }
    let main_id = pkg.main_part_id().clone();
    if let Ok(main_rels) = rels_part_for(Some(&main_id))
        && pkg.part(&main_rels).is_some()
    {
        push_unique_part(touched, main_rels);
    }

    for pid in collect_modeled_non_rels_ids(pkg) {
        let Some(part) = pkg.part(&pid).cloned() else {
            continue;
        };
        let (next_root_opt, changed) = strip_all_comment_markers_in_elem(&part.root);
        if !changed {
            continue;
        }
        let next_root = next_root_opt
            .ok_or_else(|| StoreRejection::InvalidOperation("missing part root".to_owned()))?;
        let updated = OoxmlPart {
            part_id: part.part_id,
            content_type: part.content_type,
            root: next_root,
        };
        ensure_part(pkg, updated).map_err(map_store_err)?;
        push_unique_part(touched, pid);
    }
    Ok(expected_count)
}

fn strip_extra_revision_markers_in_elem(
    elem: &Arc<OoxmlElement>,
    is_settings: bool,
) -> (Arc<OoxmlElement>, bool) {
    let mut changed = false;
    let mut next_children = Vec::with_capacity(elem.children.len());
    for child in &elem.children {
        let Some(ce) = child.as_element() else {
            next_children.push(child.clone());
            continue;
        };
        if ce.namespace == XmlNamespace::Wml
            && (is_extra_revision_marker_local(&ce.local_name)
                || (is_settings && ce.local_name.as_ref() == "trackRevisions"))
        {
            changed = true;
            continue;
        }
        let (updated_ce, sub_changed) = strip_extra_revision_markers_in_elem(ce, false);
        if sub_changed {
            changed = true;
        }
        next_children.push(OoxmlNode::Element(updated_ce));
    }
    if changed {
        (elem.with_children(next_children), true)
    } else {
        (Arc::clone(elem), false)
    }
}

fn scrub_revisions(
    pkg: &mut OoxmlPackage,
    touched: &mut Vec<PartId>,
) -> Result<usize, StoreRejection> {
    let mut resolved_count = usize::from(read_tracking_settings(pkg).track_revisions);
    let settings_key = crate::package_edit::settings_part_id(pkg)
        .map(|id| part_name_key(id.as_str()))
        .unwrap_or_else(|| "word/settings.xml".to_owned());

    for pid in collect_modeled_non_rels_ids(pkg) {
        let Some(orig_part) = pkg.part(&pid).cloned() else {
            continue;
        };
        let mut stats = PartAuditStats::default();
        scan_elem_audit_stats(&orig_part.root, 0, &mut stats);

        let mut part = orig_part;
        let mut changed = false;
        if let Some(accepted) = accept_all_revisions_in_part(&part)? {
            part = accepted;
            changed = true;
        }
        let is_settings = part_name_key(pid.as_str()) == settings_key;
        let (cleaned_root, extra_changed) =
            strip_extra_revision_markers_in_elem(&part.root, is_settings);
        if extra_changed {
            part = OoxmlPart {
                part_id: part.part_id,
                content_type: part.content_type,
                root: cleaned_root,
            };
            changed = true;
        }
        if changed {
            resolved_count += stats.revisions;
            ensure_part(pkg, part).map_err(map_store_err)?;
            push_unique_part(touched, pid);
        }
    }
    Ok(resolved_count)
}

fn strip_rsids_in_elem(
    elem: &Arc<OoxmlElement>,
    stripped: &mut usize,
) -> (Arc<OoxmlElement>, bool) {
    let has_rsid_attr = elem.attributes.iter().any(is_rsid_attr);
    let next_attrs: Vec<_> = if has_rsid_attr {
        let mut kept = Vec::with_capacity(elem.attributes.len());
        for attr in &elem.attributes {
            if is_rsid_attr(attr) {
                *stripped += 1;
            } else {
                kept.push(attr.clone());
            }
        }
        kept
    } else {
        Vec::new()
    };

    let mut children_changed = false;
    let mut next_children = Vec::with_capacity(elem.children.len());
    for child in &elem.children {
        let Some(ce) = child.as_element() else {
            next_children.push(child.clone());
            continue;
        };
        if ce.namespace == XmlNamespace::Wml
            && matches!(ce.local_name.as_ref(), "rsids" | "rsid" | "rsidRoot")
        {
            children_changed = true;
            let mut sub = PartAuditStats::default();
            scan_elem_audit_stats(ce, 0, &mut sub);
            *stripped += sub.rsids.max(1);
            continue;
        }
        let (updated_ce, sub_changed) = strip_rsids_in_elem(ce, stripped);
        if sub_changed {
            children_changed = true;
        }
        next_children.push(OoxmlNode::Element(updated_ce));
    }

    if !has_rsid_attr && !children_changed {
        return (Arc::clone(elem), false);
    }
    let mut out = if children_changed {
        elem.with_children(next_children)
    } else {
        Arc::clone(elem)
    };
    if has_rsid_attr {
        out = out.with_attributes(next_attrs);
    }
    (out, true)
}

fn scrub_rsids(pkg: &mut OoxmlPackage, touched: &mut Vec<PartId>) -> Result<usize, StoreRejection> {
    let mut stripped = 0usize;
    for pid in collect_modeled_non_rels_ids(pkg) {
        let Some(part) = pkg.part(&pid).cloned() else {
            continue;
        };
        let (next_root, changed) = strip_rsids_in_elem(&part.root, &mut stripped);
        if !changed {
            continue;
        }
        let updated = OoxmlPart {
            part_id: part.part_id,
            content_type: part.content_type,
            root: next_root,
        };
        ensure_part(pkg, updated).map_err(map_store_err)?;
        push_unique_part(touched, pid);
    }
    Ok(stripped)
}

fn strip_printer_and_xslt_in_elem(
    elem: &Arc<OoxmlElement>,
    removed_count: &mut usize,
    xslt_rel_ids: &mut BTreeSet<String>,
) -> (Arc<OoxmlElement>, bool) {
    let mut changed = false;
    let mut next_children = Vec::with_capacity(elem.children.len());
    for child in &elem.children {
        let Some(ce) = child.as_element() else {
            next_children.push(child.clone());
            continue;
        };
        if ce.namespace == XmlNamespace::Wml
            && matches!(
                ce.local_name.as_ref(),
                "printerSettings" | "saveThroughXslt"
            )
        {
            changed = true;
            *removed_count += 1;
            if ce.local_name.as_ref() == "saveThroughXslt"
                && let Some(rid) = ce.attr(&XmlNamespace::Rels, "id")
            {
                xslt_rel_ids.insert(rid.to_owned());
            }
            continue;
        }
        let (updated_ce, sub_changed) =
            strip_printer_and_xslt_in_elem(ce, removed_count, xslt_rel_ids);
        if sub_changed {
            changed = true;
        }
        next_children.push(OoxmlNode::Element(updated_ce));
    }
    if changed {
        (elem.with_children(next_children), true)
    } else {
        (Arc::clone(elem), false)
    }
}

fn part_matches_default_extension(part_name: &str, ext: &str) -> bool {
    let file_name = part_name.rsplit('/').next().unwrap_or(part_name);
    file_name
        .rsplit_once('.')
        .is_some_and(|(_, e)| e.eq_ignore_ascii_case(ext))
}

fn cleanup_unused_printer_content_type_defaults(pkg: &mut OoxmlPackage) -> Result<(), StoreError> {
    let printer_defaults: Vec<(String, String)> = pkg
        .content_types()
        .resolved_defaults()
        .iter()
        .filter(|(_, ct)| ct.to_ascii_lowercase().contains("printersettings"))
        .map(|(ext, ct)| (ext.clone(), ct.clone()))
        .collect();
    if printer_defaults.is_empty() {
        return Ok(());
    }

    let mut next_ct = (*pkg.content_types).clone();
    let mut changed = false;
    for (ext, ct) in printer_defaults {
        let in_use = pkg.parts().keys().chain(pkg.raw_parts().keys()).any(|pid| {
            part_matches_default_extension(pid.as_str(), &ext)
                && !pkg
                    .content_types()
                    .resolved_overrides()
                    .contains_key(&part_name_key(pid.as_str()))
                && pkg.content_types().resolve(pid.as_str()) == Some(ct.as_str())
        });
        if !in_use {
            changed |= next_ct.remove_default(&ext);
        }
    }
    if changed {
        let next_xml = sync_content_types_bytes(&pkg.content_types_xml, &next_ct)?;
        pkg.content_types = Arc::new(next_ct);
        pkg.content_types_xml = Arc::new(next_xml);
    }
    Ok(())
}

fn scrub_printer_and_author_settings(
    pkg: &mut OoxmlPackage,
    touched: &mut Vec<PartId>,
) -> Result<usize, StoreRejection> {
    let mut removed = 0usize;
    for pid in collect_printer_settings_part_ids(pkg) {
        if remove_part(pkg, &pid).map_err(map_store_err)? {
            removed += 1;
            push_unique_part(touched, pid);
        }
    }
    let dangling: Vec<(Option<PartId>, String)> = pkg
        .relationships()
        .all()
        .filter(|r| {
            r.rel_type == REL_TYPE_PRINTER_SETTINGS || r.rel_type.ends_with("/printerSettings")
        })
        .map(|r| (r.owner.clone(), r.id.clone()))
        .collect();
    for (owner, rid) in dangling {
        if remove_relationship(pkg, owner.as_ref(), &rid)
            .map_err(map_store_err)?
            .is_some()
        {
            removed += 1;
            if let Ok(rels_id) = rels_part_for(owner.as_ref()) {
                push_unique_part(touched, rels_id);
            }
        }
    }
    cleanup_unused_printer_content_type_defaults(pkg).map_err(map_store_err)?;

    let mut xslt_rels_by_part: Vec<(PartId, BTreeSet<String>)> = Vec::new();
    for pid in collect_modeled_non_rels_ids(pkg) {
        let Some(part) = pkg.part(&pid).cloned() else {
            continue;
        };
        let mut xslt_rids = BTreeSet::new();
        let (next_root, changed) =
            strip_printer_and_xslt_in_elem(&part.root, &mut removed, &mut xslt_rids);
        if !changed {
            continue;
        }
        let updated = OoxmlPart {
            part_id: part.part_id,
            content_type: part.content_type,
            root: next_root,
        };
        ensure_part(pkg, updated).map_err(map_store_err)?;
        push_unique_part(touched, pid.clone());
        if !xslt_rids.is_empty() {
            xslt_rels_by_part.push((pid, xslt_rids));
        }
    }
    for (owner, rids) in xslt_rels_by_part {
        for rid in rids {
            if remove_relationship(pkg, Some(&owner), &rid)
                .map_err(map_store_err)?
                .is_some()
                && let Ok(rels_id) = rels_part_for(Some(&owner))
            {
                push_unique_part(touched, rels_id);
            }
        }
    }
    Ok(removed)
}

fn scrub_media_images(pkg: &mut OoxmlPackage, touched: &mut Vec<PartId>) -> usize {
    let mut scrubbed = 0usize;
    for pid in collect_image_part_ids(pkg) {
        let Some(cleaned) = pkg.raw_part(&pid).and_then(scrub_image_metadata_bytes) else {
            continue;
        };
        Arc::make_mut(&mut pkg.raw_parts).insert(pid.clone(), cleaned);
        push_unique_part(touched, pid);
        scrubbed += 1;
    }
    scrubbed
}

fn scrub_people_parts(
    pkg: &mut OoxmlPackage,
    touched: &mut Vec<PartId>,
) -> Result<usize, StoreRejection> {
    let mut removed = 0usize;
    for pid in collect_people_part_ids(pkg) {
        let count = count_people_records_in_part(pkg, &pid).max(1);
        if remove_part(pkg, &pid).map_err(map_store_err)? {
            removed += count;
            push_unique_part(touched, pid);
        }
    }
    let dangling: Vec<(Option<PartId>, String)> = pkg
        .relationships()
        .all()
        .filter(|r| r.rel_type == REL_TYPE_PEOPLE)
        .map(|r| (r.owner.clone(), r.id.clone()))
        .collect();
    for (owner, rid) in dangling {
        if remove_relationship(pkg, owner.as_ref(), &rid)
            .map_err(map_store_err)?
            .is_some()
            && let Ok(rels_id) = rels_part_for(owner.as_ref())
        {
            push_unique_part(touched, rels_id);
        }
    }
    let main_id = pkg.main_part_id().clone();
    if let Ok(main_rels) = rels_part_for(Some(&main_id))
        && pkg.part(&main_rels).is_some()
        && removed > 0
    {
        push_unique_part(touched, main_rels);
    }
    Ok(removed)
}

fn prune_people_to_active_authors(
    pkg: &mut OoxmlPackage,
    touched: &mut Vec<PartId>,
) -> Result<usize, StoreRejection> {
    let before: usize = collect_people_part_ids(pkg)
        .iter()
        .map(|pid| count_people_records_in_part(pkg, pid))
        .sum();
    if before == 0 {
        return Ok(0);
    }
    let active = collect_active_package_authors(pkg);
    sync_people_part(pkg, &active, true, touched)?;
    let after: usize = collect_people_part_ids(pkg)
        .iter()
        .map(|pid| count_people_records_in_part(pkg, pid))
        .sum();
    Ok(before.saturating_sub(after))
}

fn scrub_comment_element_attributes(
    elem: Arc<OoxmlElement>,
    scrubbed: &mut usize,
    changed: &mut bool,
) -> Arc<OoxmlElement> {
    if elem.kind != NodeKind::Comment && !elem.is_wml("comment") {
        return elem;
    }
    let mut next_attrs = Vec::with_capacity(elem.attributes.len());
    let mut attr_changed = false;
    for attr in &elem.attributes {
        if attr.namespace == XmlNamespace::Wml && attr.local_name.as_ref() == "author" {
            if attr.value.as_ref() != "Author" {
                *scrubbed += 1;
                attr_changed = true;
                let mut updated_attr = attr.clone();
                updated_attr.value = Box::from("Author");
                next_attrs.push(updated_attr);
            } else {
                next_attrs.push(attr.clone());
            }
        } else if (attr.namespace == XmlNamespace::Wml
            && matches!(attr.local_name.as_ref(), "initials" | "date"))
            || matches!(
                attr.local_name.as_ref(),
                "userId" | "providerId" | "assignee" | "assigneeUserId"
            )
        {
            *scrubbed += 1;
            attr_changed = true;
        } else {
            next_attrs.push(attr.clone());
        }
    }
    if attr_changed {
        *changed = true;
        return elem.with_attributes(next_attrs);
    }
    elem
}

fn unwrap_scrubbed_comment_children(
    elem: &OoxmlElement,
    depth: usize,
    mailto_rids: &BTreeSet<String>,
    scrubbed: &mut usize,
    keep_non_elements: bool,
) -> Vec<OoxmlNode> {
    let mut unwrapped = Vec::new();
    for child in &elem.children {
        if let Some(ce) = child.as_element() {
            let (sub_nodes, _) = scrub_comment_inline_pii(ce, depth + 1, mailto_rids, scrubbed);
            unwrapped.extend(sub_nodes);
        } else if keep_non_elements {
            unwrapped.push(child.clone());
        }
    }
    unwrapped
}

fn scrub_comment_inline_pii(
    elem: &Arc<OoxmlElement>,
    depth: usize,
    mailto_rids: &BTreeSet<String>,
    scrubbed: &mut usize,
) -> (Vec<OoxmlNode>, bool) {
    if depth > MAX_TREE_DEPTH {
        return (vec![OoxmlNode::Element(Arc::clone(elem))], false);
    }
    let local = elem.local_name.as_ref();
    if is_modern_comment_pii_elem_local(local)
        && matches!(elem.namespace.as_str(), W16SE_NS | W16CEX_NS)
    {
        *scrubbed += 1;
        return (
            unwrap_scrubbed_comment_children(elem, depth, mailto_rids, scrubbed, false),
            true,
        );
    }
    if (elem.kind == NodeKind::Hyperlink || elem.is_wml("hyperlink"))
        && elem
            .attr(&XmlNamespace::Rels, "id")
            .is_some_and(|rid| mailto_rids.contains(rid))
    {
        *scrubbed += 1;
        return (
            unwrap_scrubbed_comment_children(elem, depth, mailto_rids, scrubbed, true),
            true,
        );
    }

    let mut changed = false;
    let mut next_children = Vec::with_capacity(elem.children.len());
    for child in &elem.children {
        let Some(ce) = child.as_element() else {
            next_children.push(child.clone());
            continue;
        };
        let (sub_nodes, sub_changed) =
            scrub_comment_inline_pii(ce, depth + 1, mailto_rids, scrubbed);
        changed |= sub_changed;
        next_children.extend(sub_nodes);
    }

    let out_elem = if changed {
        elem.with_children(next_children)
    } else {
        Arc::clone(elem)
    };
    let out_elem = scrub_comment_element_attributes(out_elem, scrubbed, &mut changed);
    (vec![OoxmlNode::Element(out_elem)], changed)
}

fn scrub_extensible_pii_elem(
    elem: &Arc<OoxmlElement>,
    depth: usize,
    scrubbed: &mut usize,
) -> (Option<Arc<OoxmlElement>>, bool) {
    if depth > MAX_TREE_DEPTH {
        return (Some(Arc::clone(elem)), false);
    }
    let local = elem.local_name.as_ref();
    if local == "mention" && matches!(elem.namespace.as_str(), W16SE_NS | W16CEX_NS) {
        *scrubbed += 1;
        return (None, true);
    }
    let mut changed = false;
    let mut next_attrs = Vec::with_capacity(elem.attributes.len());
    for attr in &elem.attributes {
        let attr_local = attr.local_name.as_ref();
        let is_reaction_author = local == "reaction" && attr_local == "author";
        if is_reaction_author {
            if attr.value.as_ref() != "Author" {
                *scrubbed += 1;
                changed = true;
                let mut updated = attr.clone();
                updated.value = Box::from("Author");
                next_attrs.push(updated);
            } else {
                next_attrs.push(attr.clone());
            }
        } else if matches!(
            attr_local,
            "dateUtc"
                | "date"
                | "assignee"
                | "assigneeUserId"
                | "providerId"
                | "userId"
                | "author"
        ) {
            *scrubbed += 1;
            changed = true;
        } else {
            next_attrs.push(attr.clone());
        }
    }

    let mut next_children = Vec::with_capacity(elem.children.len());
    for child in &elem.children {
        let Some(ce) = child.as_element() else {
            next_children.push(child.clone());
            continue;
        };
        let (kept, sub_changed) = scrub_extensible_pii_elem(ce, depth + 1, scrubbed);
        if sub_changed {
            changed = true;
        }
        if let Some(k) = kept {
            next_children.push(OoxmlNode::Element(k));
        }
    }
    if !changed {
        return (Some(Arc::clone(elem)), false);
    }
    (
        Some(elem.with_attributes(next_attrs).with_children(next_children)),
        true,
    )
}

fn scrub_modern_comment_pii(
    pkg: &mut OoxmlPackage,
    touched: &mut Vec<PartId>,
) -> Result<usize, StoreRejection> {
    let mut scrubbed = 0usize;
    for pid in collect_comment_part_ids(pkg) {
        let Some(part) = pkg.part(&pid).cloned() else {
            continue;
        };
        if is_main_comments_part(pkg, &part) {
            let mailto_rids = collect_comment_mailto_rids(pkg, &pid);
            let (nodes, changed) =
                scrub_comment_inline_pii(&part.root, 0, &mailto_rids, &mut scrubbed);
            if changed
                && let Some(OoxmlNode::Element(next_root)) = nodes.into_iter().next()
            {
                let updated = OoxmlPart {
                    part_id: part.part_id,
                    content_type: part.content_type,
                    root: next_root,
                };
                ensure_part(pkg, updated).map_err(map_store_err)?;
                push_unique_part(touched, pid.clone());
            }
            for rid in mailto_rids {
                if remove_relationship(pkg, Some(&pid), &rid)
                    .map_err(map_store_err)?
                    .is_some()
                    && let Ok(rels_id) = rels_part_for(Some(&pid))
                {
                    let _ = remove_empty_rels_part(pkg, Some(&pid)).map_err(map_store_err)?;
                    push_unique_part(touched, rels_id);
                }
            }
        } else if let (Some(OoxmlNode::Element(next_root)), true) = {
            let (opt, ch) = scrub_extensible_pii_elem(&part.root, 0, &mut scrubbed);
            (opt.map(OoxmlNode::Element), ch)
        } {
            let updated = OoxmlPart {
                part_id: part.part_id,
                content_type: part.content_type,
                root: next_root,
            };
            ensure_part(pkg, updated).map_err(map_store_err)?;
            push_unique_part(touched, pid);
        }
    }
    Ok(scrubbed)
}

pub(crate) fn apply_scrub_privacy_metadata_with_summary(
    pkg: &mut OoxmlPackage,
    opts: &PrivacyScrubOptions,
) -> Result<(PrivacyScrubReport, LifecycleSummary), StoreRejection> {
    let mut touched_parts = Vec::new();
    let mut report = PrivacyScrubReport::default();

    if opts.strip_core_properties {
        report.cleared_core_fields = scrub_core_properties_part(pkg, &mut touched_parts)?;
    }
    if opts.strip_app_properties {
        report.cleared_app_fields = scrub_app_properties_part(pkg, &mut touched_parts)?;
    }
    if opts.strip_custom_properties {
        report.removed_custom_properties = scrub_custom_properties(pkg, &mut touched_parts)?;
    }
    if opts.strip_comments {
        report.removed_comments = scrub_comments(pkg, &mut touched_parts)?;
    }
    if opts.accept_and_strip_revisions {
        report.resolved_revisions = scrub_revisions(pkg, &mut touched_parts)?;
    }
    if opts.strip_rsids {
        report.stripped_rsids = scrub_rsids(pkg, &mut touched_parts)?;
    }
    if opts.strip_printer_and_author_settings {
        report.removed_printer_settings =
            scrub_printer_and_author_settings(pkg, &mut touched_parts)?;
        report.removed_people += scrub_people_parts(pkg, &mut touched_parts)?;
        if !opts.strip_comments {
            report.removed_people += scrub_modern_comment_pii(pkg, &mut touched_parts)?;
        }
    } else if opts.strip_core_properties
        || (opts.strip_comments && opts.accept_and_strip_revisions)
    {
        report.removed_people += scrub_people_parts(pkg, &mut touched_parts)?;
    } else if opts.strip_comments || opts.accept_and_strip_revisions {
        report.removed_people += prune_people_to_active_authors(pkg, &mut touched_parts)?;
    }
    if opts.strip_image_metadata {
        report.scrubbed_images = scrub_media_images(pkg, &mut touched_parts);
    }

    pkg.validate_invariants().map_err(map_store_err)?;

    Ok((
        report,
        LifecycleSummary {
            story: StoryScope::Body,
            dirty_nodes: Vec::new(),
            created_nodes: Vec::new(),
            deleted_nodes: Vec::new(),
            touched_parts,
        },
    ))
}

/// Strips selected identifying metadata, comments, tracked revisions, RSIDs,
/// printer/author settings, and embedded JPEG/PNG metadata from `pkg`.
pub fn apply_scrub_privacy_metadata(
    pkg: &mut OoxmlPackage,
    opts: &PrivacyScrubOptions,
) -> Result<PrivacyScrubReport, StoreRejection> {
    apply_scrub_privacy_metadata_with_summary(pkg, opts).map(|(report, _)| report)
}

#[cfg(test)]
mod tests {
    use rocx_contracts::{PartId, PrivacyScrubOptions, ResourceLimits};

    use crate::namespaces::{
        APP_PROPS_NS, CP_NS, DC_NS, DCTERMS_NS, OPC_CONTENT_TYPES_NS, OPC_RELS_NS, RELS_NS, WML_NS,
        XSI_NS,
    };
    use crate::opc::{
        CONTENT_TYPE_COMMENTS, CONTENT_TYPE_CORE_PROPERTIES, CONTENT_TYPE_DOCUMENT_MAIN,
        CONTENT_TYPE_EXTENDED_PROPERTIES, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS,
        CONTENT_TYPE_STYLES, REL_TYPE_COMMENTS, REL_TYPE_CORE_PROPERTIES,
        REL_TYPE_EXTENDED_PROPERTIES, REL_TYPE_IMAGE, REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_SETTINGS,
        REL_TYPE_STYLES, read_zip_bounded, write_zip_deterministic,
    };
    use crate::ops::privacy::{
        PNG_SIGNATURE, apply_scrub_privacy_metadata, audit_privacy_metadata,
        scrub_image_metadata_bytes,
    };
    use crate::package::OoxmlPackage;
    use crate::revision_view::project_final_paragraph_text;
    use crate::store::{TransactionOptions, TreePackageStore};

    fn test_crc32(data: &[u8]) -> u32 {
        let mut crc = 0xFFFF_FFFFu32;
        for &b in data {
            crc ^= u32::from(b);
            for _ in 0..8 {
                let mask = (crc & 1).wrapping_neg();
                crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
            }
        }
        !crc
    }

    fn push_png_chunk(out: &mut Vec<u8>, tag: &[u8; 4], payload: &[u8]) {
        let len = u32::try_from(payload.len()).expect("png payload fits u32");
        out.extend_from_slice(&len.to_be_bytes());
        let start = out.len();
        out.extend_from_slice(tag);
        out.extend_from_slice(payload);
        let crc = test_crc32(&out[start..]);
        out.extend_from_slice(&crc.to_be_bytes());
    }

    fn build_png_with_metadata() -> Vec<u8> {
        let mut png = Vec::new();
        png.extend_from_slice(b"\x89PNG\r\n\x1a\n");
        let ihdr = [
            0, 0, 0, 1, // width = 1
            0, 0, 0, 1, // height = 1
            8, // bit depth
            2, // RGB
            0, 0, 0,
        ];
        push_png_chunk(&mut png, b"IHDR", &ihdr);
        push_png_chunk(&mut png, b"sRGB", &[0]);
        push_png_chunk(&mut png, b"tEXt", b"Owner\0CameraOwner");
        push_png_chunk(&mut png, b"eXIf", b"II*\0CameraOwner");
        push_png_chunk(&mut png, b"tIME", &[0x07, 0xEA, 11, 27, 14, 0, 0]);
        push_png_chunk(
            &mut png,
            b"IDAT",
            &[0x78, 0x9C, 0x63, 0x60, 0x00, 0x00, 0x00, 0x04, 0x00, 0x01],
        );
        push_png_chunk(&mut png, b"IEND", &[]);
        png
    }

    fn push_jpeg_segment(out: &mut Vec<u8>, marker: u8, payload: &[u8]) {
        out.push(0xFF);
        out.push(marker);
        let total_len = u16::try_from(payload.len() + 2).expect("jpeg segment fits u16");
        out.extend_from_slice(&total_len.to_be_bytes());
        out.extend_from_slice(payload);
    }

    fn build_jpeg_with_exif() -> Vec<u8> {
        let mut jpg = vec![0xFF, 0xD8];
        push_jpeg_segment(
            &mut jpg,
            0xE0,
            b"JFIF\0\x01\x01\x00\x00\x01\x00\x01\x00\x00",
        );
        push_jpeg_segment(&mut jpg, 0xE1, b"Exif\0\0CameraOwner");
        push_jpeg_segment(&mut jpg, 0xED, b"Photoshop 3.0\0CameraOwner");
        push_jpeg_segment(&mut jpg, 0xFE, b"CameraOwner comment");
        push_jpeg_segment(&mut jpg, 0xC0, &[8, 0, 1, 0, 1, 1, 1, 0x11, 0]);
        push_jpeg_segment(&mut jpg, 0xDA, &[1, 1, 0, 0, 63, 0]);
        jpg.extend_from_slice(&[0x12, 0xFF, 0x00, 0x34, 0xFF, 0xD9]);
        jpg
    }

    fn build_dirty_package() -> OoxmlPackage {
        let ct = format!(
            r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}">
                <Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/>
                <Default Extension="xml" ContentType="application/xml"/>
                <Default Extension="jpg" ContentType="image/jpeg"/>
                <Default Extension="png" ContentType="image/png"/>
                <Default Extension="bin" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.printerSettings"/>
                <Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/>
                <Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/>
                <Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/>
                <Override PartName="/word/comments.xml" ContentType="{CONTENT_TYPE_COMMENTS}"/>
                <Override PartName="/docProps/core.xml" ContentType="{CONTENT_TYPE_CORE_PROPERTIES}"/>
                <Override PartName="/docProps/app.xml" ContentType="{CONTENT_TYPE_EXTENDED_PROPERTIES}"/>
                <Override PartName="/docProps/custom.xml" ContentType="application/vnd.openxmlformats-officedocument.custom-properties+xml"/>
            </Types>"#
        );
        let root_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}">
                <Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/>
                <Relationship Id="rId2" Type="{REL_TYPE_CORE_PROPERTIES}" Target="docProps/core.xml"/>
                <Relationship Id="rId3" Type="{REL_TYPE_EXTENDED_PROPERTIES}" Target="docProps/app.xml"/>
                <Relationship Id="rId4" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/custom-properties" Target="docProps/custom.xml"/>
            </Relationships>"#
        );
        let doc_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}">
                <Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/>
                <Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/>
                <Relationship Id="rId3" Type="{REL_TYPE_COMMENTS}" Target="comments.xml"/>
                <Relationship Id="rId4" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/printerSettings" Target="printerSettings/printerSettings1.bin"/>
                <Relationship Id="rId5" Type="{REL_TYPE_IMAGE}" Target="media/photo.jpg"/>
                <Relationship Id="rId6" Type="{REL_TYPE_IMAGE}" Target="media/diagram.png"/>
            </Relationships>"#
        );
        let doc_xml = format!(
            r#"<w:document xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}">
                <w:body>
                    <w:p w:rsidR="00AA11BB" w:rsidRDefault="00AA11BB">
                        <w:commentRangeStart w:id="1"/>
                        <w:ins w:id="10" w:author="Alice Secret" w:date="2026-11-27T10:00:00Z">
                            <w:r w:rsidR="00AA11BB"><w:t>Kept text</w:t></w:r>
                        </w:ins>
                        <w:del w:id="11" w:author="Alice Secret" w:date="2026-11-27T10:01:00Z">
                            <w:r><w:delText>Removed secret</w:delText></w:r>
                        </w:del>
                        <w:commentRangeEnd w:id="1"/>
                        <w:r><w:commentReference w:id="1"/></w:r>
                    </w:p>
                    <w:sectPr w:rsidSect="00AA11BB">
                        <w:pgSz w:w="12240" w:h="15840"/>
                        <w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/>
                        <w:printerSettings r:id="rId4"/>
                    </w:sectPr>
                </w:body>
            </w:document>"#
        );
        let styles = format!(
            r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style></w:styles>"#
        );
        let settings = format!(
            r#"<w:settings xmlns:w="{WML_NS}">
                <w:trackRevisions/>
                <w:saveThroughXslt w:xslt="https://example.invalid/Alice Secret.xsl"/>
                <w:rsids><w:rsidRoot w:val="00AA11BB"/><w:rsid w:val="00AA11BB"/></w:rsids>
            </w:settings>"#
        );
        let comments = format!(
            r#"<w:comments xmlns:w="{WML_NS}">
                <w:comment w:id="1" w:author="Alice Secret" w:initials="AS" w:date="2026-11-27T10:02:00Z">
                    <w:p><w:r><w:t>Private note</w:t></w:r></w:p>
                </w:comment>
            </w:comments>"#
        );
        let core = format!(
            r#"<cp:coreProperties xmlns:cp="{CP_NS}" xmlns:dc="{DC_NS}" xmlns:dcterms="{DCTERMS_NS}" xmlns:xsi="{XSI_NS}">
                <dc:title>Confidential Title</dc:title>
                <dc:subject>Secret Subject</dc:subject>
                <dc:creator>Alice Secret</dc:creator>
                <cp:keywords>top-secret</cp:keywords>
                <dc:description>Private Description</dc:description>
                <cp:category>Restricted</cp:category>
                <cp:lastModifiedBy>Bob Reviewer</cp:lastModifiedBy>
                <dcterms:created xsi:type="dcterms:W3CDTF">2026-11-27T08:00:00Z</dcterms:created>
                <dcterms:modified xsi:type="dcterms:W3CDTF">2026-11-27T09:00:00Z</dcterms:modified>
            </cp:coreProperties>"#
        );
        let app = format!(
            r#"<Properties xmlns="{APP_PROPS_NS}">
                <Application>SecretApp</Application>
                <Company>SecretCorp</Company>
                <Manager>Alice Secret</Manager>
                <TotalTime>42</TotalTime>
                <Pages>1</Pages>
            </Properties>"#
        );
        let custom = r#"<Properties xmlns="http://schemas.openxmlformats.org/officeDocument/2006/custom-properties" xmlns:vt="http://schemas.openxmlformats.org/officeDocument/2006/docPropsVTypes">
                <property fmtid="{D5CDD505-2E9C-101B-9397-08002B2CF9AE}" pid="2" name="ClientCode">
                    <vt:lpwstr>ClientCode</vt:lpwstr>
                </property>
            </Properties>"#;
        let jpg = build_jpeg_with_exif();
        let png = build_png_with_metadata();
        let printer_bin = b"RAW_PRINTER_DEVMODE_Alice Secret".to_vec();

        let bytes = write_zip_deterministic(&[
            ("[Content_Types].xml".to_owned(), ct.as_bytes()),
            ("_rels/.rels".to_owned(), root_rels.as_bytes()),
            (
                "word/_rels/document.xml.rels".to_owned(),
                doc_rels.as_bytes(),
            ),
            ("word/document.xml".to_owned(), doc_xml.as_bytes()),
            ("word/styles.xml".to_owned(), styles.as_bytes()),
            ("word/settings.xml".to_owned(), settings.as_bytes()),
            ("word/comments.xml".to_owned(), comments.as_bytes()),
            ("docProps/core.xml".to_owned(), core.as_bytes()),
            ("docProps/app.xml".to_owned(), app.as_bytes()),
            ("docProps/custom.xml".to_owned(), custom.as_bytes()),
            ("word/media/photo.jpg".to_owned(), &jpg),
            ("word/media/diagram.png".to_owned(), &png),
            (
                "word/printerSettings/printerSettings1.bin".to_owned(),
                &printer_bin,
            ),
        ])
        .expect("build dirty zip");
        OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT)
            .expect("open dirty pkg")
            .0
    }

    fn contains_bytes(haystack: &[u8], needle: &[u8]) -> bool {
        haystack.windows(needle.len()).any(|w| w == needle)
    }

    fn assert_forbidden_bytes_absent(serialized: &[u8]) {
        let unzipped =
            read_zip_bounded(serialized, &ResourceLimits::DEFAULT).expect("unzip clean docx");
        for forbidden in [
            b"Alice Secret".as_slice(),
            b"Bob Reviewer".as_slice(),
            b"SecretCorp".as_slice(),
            b"SecretApp".as_slice(),
            b"ClientCode".as_slice(),
            b"Private note".as_slice(),
            b"Removed secret".as_slice(),
            b"00AA11BB".as_slice(),
            b"CameraOwner".as_slice(),
            b"printerSettings".as_slice(),
        ] {
            assert!(
                !contains_bytes(serialized, forbidden),
                "raw serialized docx still contains {:?}",
                String::from_utf8_lossy(forbidden)
            );
            for entry in &unzipped.entries {
                assert!(
                    !contains_bytes(&entry.bytes, forbidden),
                    "entry `{}` still contains {:?}",
                    entry.part_id,
                    String::from_utf8_lossy(forbidden)
                );
            }
        }
    }

    fn assert_before_audit(pkg: &OoxmlPackage) {
        let before_audit = audit_privacy_metadata(pkg);
        assert!(before_audit.has_findings());
        assert!(before_audit.has_core_metadata);
        assert_eq!(before_audit.author.as_deref(), Some("Alice Secret"));
        assert_eq!(before_audit.last_saved_by.as_deref(), Some("Bob Reviewer"));
        assert_eq!(before_audit.company.as_deref(), Some("SecretCorp"));
        assert_eq!(before_audit.custom_property_count, 1);
        assert_eq!(before_audit.comment_count, 1);
        assert!(before_audit.revision_count >= 2);
        assert!(before_audit.rsid_count >= 4);
        assert!(before_audit.has_printer_settings);
        assert_eq!(before_audit.images_with_metadata, 2);
    }

    fn assert_scrub_report_and_clean_state(
        store: &TreePackageStore,
        report: rocx_contracts::PrivacyScrubReport,
    ) {
        assert!(report.cleared_core_fields >= 9);
        assert!(report.cleared_app_fields >= 4);
        assert_eq!(report.removed_custom_properties, 1);
        assert_eq!(report.removed_comments, 1);
        assert!(report.resolved_revisions >= 2);
        assert!(report.stripped_rsids >= 4);
        assert!(report.removed_printer_settings >= 1);
        assert_eq!(report.scrubbed_images, 2);

        let after_audit = audit_privacy_metadata(store.package());
        assert!(
            !after_audit.has_findings(),
            "expected clean audit, got {after_audit:?}"
        );
        store
            .package()
            .validate_invariants()
            .expect("scrubbed package invariants valid");

        let body = &store.package().main_part().root.children[0]
            .as_element()
            .expect("body");
        let para = body.children[0].as_element().expect("para");
        assert_eq!(project_final_paragraph_text(para), "Kept text");

        let cleaned_jpg = store
            .package()
            .raw_part(&PartId::new("word/media/photo.jpg").unwrap())
            .expect("cleaned jpg present");
        assert_eq!(scrub_image_metadata_bytes(cleaned_jpg), None);
        assert!(cleaned_jpg.starts_with(b"\xFF\xD8"));
        assert!(cleaned_jpg.ends_with(b"\xFF\xD9"));

        let cleaned_png = store
            .package()
            .raw_part(&PartId::new("word/media/diagram.png").unwrap())
            .expect("cleaned png present");
        assert_eq!(scrub_image_metadata_bytes(cleaned_png), None);
        assert!(cleaned_png.starts_with(PNG_SIGNATURE));

        let serialized = store.package().to_bytes().expect("serialize clean docx");
        assert_forbidden_bytes_absent(&serialized);
    }

    fn assert_undo_redo_privacy(store: &mut TreePackageStore) {
        assert!(store.undo().is_some());
        let undone_audit = audit_privacy_metadata(store.package());
        assert!(undone_audit.has_findings());
        assert_eq!(undone_audit.author.as_deref(), Some("Alice Secret"));
        assert_eq!(undone_audit.company.as_deref(), Some("SecretCorp"));
        assert_eq!(undone_audit.comment_count, 1);
        assert_eq!(undone_audit.images_with_metadata, 2);

        assert!(store.redo().is_some());
        assert!(!audit_privacy_metadata(store.package()).has_findings());
    }

    #[test]
    fn privacy_audit_and_scrub_strip_all_identifying_bytes_and_undo_cleanly() {
        let pkg = build_dirty_package();
        assert_before_audit(&pkg);

        let mut store = TreePackageStore::new(pkg);
        let report = crate::scrub_privacy_metadata(
            &mut store,
            &PrivacyScrubOptions::all(),
            TransactionOptions::interactive(),
        )
        .expect("scrub privacy metadata succeeds");

        assert_scrub_report_and_clean_state(&store, report);
        assert_undo_redo_privacy(&mut store);
    }

    #[test]
    fn selective_privacy_scrub_and_lifecycle_op_and_protection_guards() {
        use crate::errors::StoreRejection;
        use crate::ops::LifecycleOp;
        use crate::revision_view::DocumentProtectionEdit;

        let pkg = build_dirty_package();
        let mut store = TreePackageStore::new(pkg);

        // Selective scrub: only clear core properties, leave comments/images untouched.
        let core_only = PrivacyScrubOptions {
            strip_core_properties: true,
            ..Default::default()
        };
        let partial = crate::scrub_privacy_metadata(
            &mut store,
            &core_only,
            TransactionOptions::interactive(),
        )
        .expect("core-only scrub succeeds");
        assert!(partial.cleared_core_fields >= 9);
        assert_eq!(partial.removed_comments, 0);
        assert_eq!(partial.scrubbed_images, 0);
        let audit_mid = audit_privacy_metadata(store.package());
        assert!(!audit_mid.has_core_metadata);
        assert_eq!(audit_mid.comment_count, 1);
        assert_eq!(audit_mid.images_with_metadata, 2);

        // LifecycleOp::ScrubPrivacyMetadata directly on TreePackageStore works cleanly.
        store
            .apply_lifecycle_op(
                &LifecycleOp::ScrubPrivacyMetadata(PrivacyScrubOptions::all()),
                TransactionOptions::interactive(),
            )
            .expect("direct LifecycleOp::ScrubPrivacyMetadata succeeds");
        assert!(!audit_privacy_metadata(store.package()).has_findings());

        // ReadOnly document protection rejects privacy scrub cleanly.
        store
            .apply_lifecycle_op(
                &LifecycleOp::SetDocumentProtection {
                    edit: DocumentProtectionEdit::ReadOnly,
                    enforced: true,
                    formatting_restrictions: None,
                },
                TransactionOptions::interactive(),
            )
            .expect("enable readOnly protection");
        let err = crate::scrub_privacy_metadata(
            &mut store,
            &PrivacyScrubOptions::all(),
            TransactionOptions::interactive(),
        )
        .expect_err("readOnly protection must reject scrub");
        assert_eq!(err, StoreRejection::DocumentProtected);
    }

    #[test]
    fn jpeg_fill_bytes_restart_markers_and_png_ztxt_itxt_scrubbing() {
        // JPEG with fill 0xFF bytes, APP1 EXIF, APP2 ICC after EXIF, APP12/13/14, and RST0 in scan.
        let mut jpg = vec![0xFF, 0xD8, 0xFF, 0xFF];
        jpg.push(0xE0);
        jpg.extend_from_slice(&16u16.to_be_bytes());
        jpg.extend_from_slice(b"JFIF\0\x01\x01\x00\x00\x01\x00\x01\x00\x00");
        push_jpeg_segment(&mut jpg, 0xE1, b"Exif\0\0Owner");
        push_jpeg_segment(&mut jpg, 0xE2, b"ICC_PROFILE\0\x01\x01");
        push_jpeg_segment(&mut jpg, 0xEC, b"Ducky");
        push_jpeg_segment(&mut jpg, 0xED, b"Photoshop");
        push_jpeg_segment(&mut jpg, 0xEE, b"Adobe");
        push_jpeg_segment(&mut jpg, 0xDA, &[1, 1, 0, 0, 63, 0]);
        jpg.extend_from_slice(&[0x12, 0xFF, 0xD0, 0xFF, 0x00, 0x34, 0xFF, 0xD9]);

        let cleaned_jpg = scrub_image_metadata_bytes(&jpg).expect("jpeg metadata stripped");
        assert_eq!(scrub_image_metadata_bytes(&cleaned_jpg), None);
        assert!(cleaned_jpg.starts_with(b"\xFF\xD8"));
        assert!(cleaned_jpg.ends_with(b"\xFF\xD9"));
        assert!(!contains_bytes(&cleaned_jpg, b"Owner"));
        assert!(!contains_bytes(&cleaned_jpg, b"Ducky"));
        assert!(!contains_bytes(&cleaned_jpg, b"Photoshop"));

        // PNG with zTXt and iTXt alongside PLTE/tRNS/gAMA/IDAT/IEND.
        let mut png = Vec::new();
        png.extend_from_slice(PNG_SIGNATURE);
        push_png_chunk(&mut png, b"IHDR", &[0, 0, 0, 1, 0, 0, 0, 1, 8, 3, 0, 0, 0]);
        push_png_chunk(&mut png, b"PLTE", &[0x11, 0x22, 0x33]);
        push_png_chunk(&mut png, b"tRNS", &[0xFF]);
        push_png_chunk(&mut png, b"gAMA", &[0, 0, 0xB1, 0x8F]);
        push_png_chunk(&mut png, b"zTXt", b"Author\0\0compressed");
        push_png_chunk(&mut png, b"iTXt", b"Comment\0\0\0\0\0SecretUTF8");
        push_png_chunk(
            &mut png,
            b"IDAT",
            &[0x78, 0x9C, 0x63, 0x60, 0x00, 0x00, 0x00, 0x04, 0x00, 0x01],
        );
        push_png_chunk(&mut png, b"IEND", &[]);

        let cleaned_png = scrub_image_metadata_bytes(&png).expect("png zTXt/iTXt stripped");
        assert_eq!(scrub_image_metadata_bytes(&cleaned_png), None);
        assert!(!contains_bytes(&cleaned_png, b"SecretUTF8"));
        assert!(contains_bytes(&cleaned_png, b"PLTE"));
        assert!(contains_bytes(&cleaned_png, b"tRNS"));
        assert!(contains_bytes(&cleaned_png, b"gAMA"));
    }

    #[test]
    fn image_scrubber_handles_malformed_and_clean_inputs_safely() {
        assert_eq!(scrub_image_metadata_bytes(b""), None);
        assert_eq!(scrub_image_metadata_bytes(b"not an image"), None);
        assert_eq!(scrub_image_metadata_bytes(b"\xFF\xD8"), None);
        assert_eq!(
            scrub_image_metadata_bytes(b"\xFF\xD8\xFF\xE1\x00\x01"),
            None
        );
        assert_eq!(
            scrub_image_metadata_bytes(b"\xFF\xD8\xFF\xE1\x00\x20"),
            None
        );
        assert_eq!(
            scrub_image_metadata_bytes(b"\x89PNG\r\n\x1a\n\x00\x00"),
            None
        );

        // Corrupt CRC on PNG must return None safely.
        let mut bad_crc_png = build_png_with_metadata();
        let last = bad_crc_png.len() - 1;
        bad_crc_png[last] ^= 0xFF;
        assert_eq!(scrub_image_metadata_bytes(&bad_crc_png), None);

        // Clean JPEG with JFIF + ICC_PROFILE (no EXIF) must return None.
        let mut clean_jpg = vec![0xFF, 0xD8];
        push_jpeg_segment(
            &mut clean_jpg,
            0xE0,
            b"JFIF\0\x01\x01\x00\x00\x01\x00\x01\x00\x00",
        );
        push_jpeg_segment(&mut clean_jpg, 0xE2, b"ICC_PROFILE\0\x01\x01");
        push_jpeg_segment(&mut clean_jpg, 0xDA, &[1, 1, 0, 0, 63, 0]);
        clean_jpg.extend_from_slice(&[0x12, 0xFF, 0xD9]);
        assert_eq!(scrub_image_metadata_bytes(&clean_jpg), None);

        // Clean package scrub is idempotent with zero changes.
        let mut clean_pkg = OoxmlPackage::new_blank();
        assert!(!audit_privacy_metadata(&clean_pkg).has_findings());
        let report = apply_scrub_privacy_metadata(&mut clean_pkg, &PrivacyScrubOptions::all())
            .expect("clean scrub succeeds");
        assert_eq!(report.cleared_core_fields, 0);
        assert_eq!(report.scrubbed_images, 0);
    }

    fn build_pkg_from_entries(entries: &[(String, &[u8])]) -> OoxmlPackage {
        let bytes = write_zip_deterministic(entries).expect("build test zip");
        OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT)
            .expect("open test pkg")
            .0
    }

    fn assert_clean_zip_lacks(pkg: &OoxmlPackage, needles: &[&[u8]]) {
        let serialized = pkg.to_bytes().expect("serialize pkg");
        let unzipped = read_zip_bounded(&serialized, &ResourceLimits::DEFAULT).expect("unzip");
        for needle in needles {
            assert!(
                !contains_bytes(&serialized, needle),
                "zip bytes still contain {:?}",
                String::from_utf8_lossy(needle)
            );
            for entry in &unzipped.entries {
                assert!(
                    !contains_bytes(&entry.bytes, needle),
                    "entry `{}` still contains {:?}",
                    entry.part_id,
                    String::from_utf8_lossy(needle)
                );
            }
        }
    }

    #[test]
    fn mid_body_sect_pr_change_and_pr_changes_scrub_cleanly() {
        let ct = format!(
            r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/></Types>"#
        );
        let root_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
        );
        let doc_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/></Relationships>"#
        );
        let doc_xml = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p>
                    <w:pPr>
                        <w:pPrChange w:id="49" w:author="Alice Secret" w:date="2026-11-27T10:00:00Z"><w:pPr/></w:pPrChange>
                        <w:sectPr>
                            <w:pgSz w:w="12240" w:h="15840"/>
                            <w:sectPrChange w:id="50" w:author="Alice Secret" w:date="2026-11-27T10:01:00Z">
                                <w:sectPr><w:pgSz w:w="11906" w:h="16838"/></w:sectPr>
                            </w:sectPrChange>
                        </w:sectPr>
                    </w:pPr>
                    <w:r><w:rPr><w:rPrChange w:id="51" w:author="Alice Secret"><w:rPr/></w:rPrChange></w:rPr><w:t>Sec1</w:t></w:r>
                </w:p>
                <w:tbl>
                    <w:tblPr><w:tblPrChange w:id="52" w:author="Alice Secret"><w:tblPr/></w:tblPrChange></w:tblPr>
                    <w:tblGrid><w:gridCol w:w="2400"/><w:tblGridChange w:id="53" w:author="Alice Secret"><w:tblGrid><w:gridCol w:w="1200"/></w:tblGrid></w:tblGridChange></w:tblGrid>
                    <w:tr>
                        <w:tblPrEx><w:tblPrExChange w:id="54" w:author="Alice Secret"><w:tblPrEx/></w:tblPrExChange></w:tblPrEx>
                        <w:trPr><w:trPrChange w:id="55" w:author="Alice Secret"><w:trPr/></w:trPrChange></w:trPr>
                        <w:tc>
                            <w:tcPr><w:tcPrChange w:id="56" w:author="Alice Secret"><w:tcPr/></w:tcPrChange></w:tcPr>
                            <w:p><w:r><w:t>Cell</w:t></w:r></w:p>
                        </w:tc>
                    </w:tr>
                </w:tbl>
                <w:sectPr>
                    <w:pgSz w:w="12240" w:h="15840"/>
                    <w:sectPrChange w:id="57" w:author="Alice Secret">
                        <w:sectPr><w:pgSz w:w="11906" w:h="16838"/></w:sectPr>
                    </w:sectPrChange>
                </w:sectPr>
            </w:body></w:document>"#
        );
        let styles = format!(
            r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style></w:styles>"#
        );
        let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
        let pkg = build_pkg_from_entries(&[
            ("[Content_Types].xml".to_owned(), ct.as_bytes()),
            ("_rels/.rels".to_owned(), root_rels.as_bytes()),
            (
                "word/_rels/document.xml.rels".to_owned(),
                doc_rels.as_bytes(),
            ),
            ("word/document.xml".to_owned(), doc_xml.as_bytes()),
            ("word/styles.xml".to_owned(), styles.as_bytes()),
            ("word/settings.xml".to_owned(), settings.as_bytes()),
        ]);

        let before = audit_privacy_metadata(&pkg);
        assert!(before.revision_count >= 9);

        let mut store = TreePackageStore::new(pkg);
        let report = crate::scrub_privacy_metadata(
            &mut store,
            &PrivacyScrubOptions::all(),
            TransactionOptions::interactive(),
        )
        .expect("scrub handles mid-body sectPrChange and *PrChange");
        assert!(report.resolved_revisions >= 9);
        assert!(!audit_privacy_metadata(store.package()).has_findings());
        assert_clean_zip_lacks(
            store.package(),
            &[
                b"Alice Secret",
                b"sectPrChange",
                b"pPrChange",
                b"rPrChange",
                b"tblPrChange",
                b"tblGridChange",
                b"tblPrExChange",
                b"trPrChange",
                b"tcPrChange",
            ],
        );
    }

    #[test]
    fn case_mismatched_non_media_image_scrubs_without_duplicate_part_name() {
        let ct = format!(
            r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Default Extension="jpg" ContentType="image/jpeg"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/></Types>"#
        );
        let root_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
        );
        let doc_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/><Relationship Id="rId3" Type="{REL_TYPE_IMAGE}" Target="../customImages/photo.jpg"/></Relationships>"#
        );
        let doc_xml = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p><w:r><w:t>Img</w:t></w:r></w:p><w:sectPr/></w:body></w:document>"#
        );
        let styles = format!(
            r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style></w:styles>"#
        );
        let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
        let jpg = build_jpeg_with_exif();

        let pkg = build_pkg_from_entries(&[
            ("[Content_Types].xml".to_owned(), ct.as_bytes()),
            ("_rels/.rels".to_owned(), root_rels.as_bytes()),
            (
                "word/_rels/document.xml.rels".to_owned(),
                doc_rels.as_bytes(),
            ),
            ("word/document.xml".to_owned(), doc_xml.as_bytes()),
            ("word/styles.xml".to_owned(), styles.as_bytes()),
            ("word/settings.xml".to_owned(), settings.as_bytes()),
            ("customImages/Photo.JPG".to_owned(), &jpg),
        ]);

        assert_eq!(audit_privacy_metadata(&pkg).images_with_metadata, 1);
        let mut store = TreePackageStore::new(pkg);
        let report = crate::scrub_privacy_metadata(
            &mut store,
            &PrivacyScrubOptions::all(),
            TransactionOptions::interactive(),
        )
        .expect("case-mismatched image scrubs without DuplicatePartName");
        assert_eq!(report.scrubbed_images, 1);
        assert!(!audit_privacy_metadata(store.package()).has_findings());
        assert!(
            store
                .package()
                .raw_parts()
                .contains_key(&PartId::new("customImages/Photo.JPG").unwrap())
        );
        assert_eq!(store.package().raw_parts().len(), 1);
        assert_clean_zip_lacks(store.package(), &[b"CameraOwner"]);
    }

    #[test]
    fn printer_settings_default_removed_even_when_bin_shared_with_override_ole() {
        let ct = format!(
            r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Default Extension="bin" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.printerSettings"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/><Override PartName="/word/embeddings/oleObject1.bin" ContentType="application/vnd.openxmlformats-officedocument.oleObject"/></Types>"#
        );
        let root_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
        );
        let doc_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/><Relationship Id="rId3" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/printerSettings" Target="printerSettings/printerSettings1.bin"/><Relationship Id="rId4" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/oleObject" Target="embeddings/oleObject1.bin"/></Relationships>"#
        );
        let doc_xml = format!(
            r#"<w:document xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}"><w:body><w:p><w:r><w:t>Doc</w:t></w:r></w:p><w:sectPr><w:printerSettings r:id="rId3"/></w:sectPr></w:body></w:document>"#
        );
        let styles = format!(
            r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style></w:styles>"#
        );
        let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);

        let pkg = build_pkg_from_entries(&[
            ("[Content_Types].xml".to_owned(), ct.as_bytes()),
            ("_rels/.rels".to_owned(), root_rels.as_bytes()),
            (
                "word/_rels/document.xml.rels".to_owned(),
                doc_rels.as_bytes(),
            ),
            ("word/document.xml".to_owned(), doc_xml.as_bytes()),
            ("word/styles.xml".to_owned(), styles.as_bytes()),
            ("word/settings.xml".to_owned(), settings.as_bytes()),
            (
                "word/printerSettings/printerSettings1.bin".to_owned(),
                b"DEVMODE_DATA",
            ),
            (
                "word/embeddings/oleObject1.bin".to_owned(),
                b"OLE_EMBED_PAYLOAD",
            ),
        ]);

        let mut store = TreePackageStore::new(pkg);
        let report = crate::scrub_privacy_metadata(
            &mut store,
            &PrivacyScrubOptions::all(),
            TransactionOptions::interactive(),
        )
        .expect("scrub removes printerSettings default despite shared .bin override");
        assert!(report.removed_printer_settings >= 1);
        assert!(!audit_privacy_metadata(store.package()).has_findings());
        assert!(
            store
                .package()
                .raw_part(&PartId::new("word/embeddings/oleObject1.bin").unwrap())
                .is_some()
        );
        assert_clean_zip_lacks(store.package(), &[b"printerSettings", b"DEVMODE_DATA"]);
    }

    #[test]
    fn trailing_and_pre_sect_pr_deleted_paragraph_mark_scrubs_cleanly() {
        let ct = format!(
            r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/></Types>"#
        );
        let root_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
        );
        let doc_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/></Relationships>"#
        );
        let doc_xml = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p><w:pPr><w:rPr><w:del w:id="73" w:author="Carol Secret"/></w:rPr></w:pPr><w:r><w:t>BeforeTable</w:t></w:r></w:p>
                <w:tbl><w:tblGrid><w:gridCol w:w="2400"/></w:tblGrid><w:tr><w:tc>
                    <w:p><w:pPr><w:rPr><w:del w:id="72" w:author="Bob Secret"/></w:rPr></w:pPr><w:r><w:t>CellEnd</w:t></w:r></w:p>
                </w:tc></w:tr></w:tbl>
                <w:p><w:pPr><w:rPr><w:del w:id="71" w:author="Alice Secret"/></w:rPr></w:pPr><w:r><w:t>BeforeSect</w:t></w:r></w:p>
                <w:sectPr/>
            </w:body></w:document>"#
        );
        let styles = format!(
            r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style></w:styles>"#
        );
        let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);

        let pkg = build_pkg_from_entries(&[
            ("[Content_Types].xml".to_owned(), ct.as_bytes()),
            ("_rels/.rels".to_owned(), root_rels.as_bytes()),
            (
                "word/_rels/document.xml.rels".to_owned(),
                doc_rels.as_bytes(),
            ),
            ("word/document.xml".to_owned(), doc_xml.as_bytes()),
            ("word/styles.xml".to_owned(), styles.as_bytes()),
            ("word/settings.xml".to_owned(), settings.as_bytes()),
        ]);

        let mut store = TreePackageStore::new(pkg);
        let report = crate::scrub_privacy_metadata(
            &mut store,
            &PrivacyScrubOptions::all(),
            TransactionOptions::interactive(),
        )
        .expect("unmergeable trailing/pre-sectPr deleted paragraph mark scrubs cleanly");
        assert!(report.resolved_revisions >= 3);
        assert!(!audit_privacy_metadata(store.package()).has_findings());
        assert_clean_zip_lacks(
            store.package(),
            &[b"Alice Secret", b"Bob Secret", b"Carol Secret"],
        );
        let body = store.package().main_part().root.children[0]
            .as_element()
            .expect("body");
        assert_eq!(
            project_final_paragraph_text(body.children[0].as_element().unwrap()),
            "BeforeTable"
        );
        assert_eq!(
            project_final_paragraph_text(body.children[2].as_element().unwrap()),
            "BeforeSect"
        );
    }

    fn build_modern_people_and_comments_pii_pkg() -> OoxmlPackage {
        use crate::namespaces::{RELS_NS, W14_NS, W15_NS, W16CEX_NS, W16CID_NS, W16SE_NS};
        use crate::opc::{
            CONTENT_TYPE_COMMENTS, CONTENT_TYPE_COMMENTS_EXTENDED,
            CONTENT_TYPE_COMMENTS_EXTENSIBLE, CONTENT_TYPE_COMMENTS_IDS, CONTENT_TYPE_PEOPLE,
            REL_TYPE_COMMENTS, REL_TYPE_COMMENTS_EXTENDED, REL_TYPE_COMMENTS_EXTENSIBLE,
            REL_TYPE_COMMENTS_IDS, REL_TYPE_HYPERLINK, REL_TYPE_PEOPLE,
        };

        let ct = format!(
            r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}">
                <Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/>
                <Default Extension="xml" ContentType="application/xml"/>
                <Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/>
                <Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/>
                <Override PartName="/word/comments.xml" ContentType="{CONTENT_TYPE_COMMENTS}"/>
                <Override PartName="/word/commentsExtended.xml" ContentType="{CONTENT_TYPE_COMMENTS_EXTENDED}"/>
                <Override PartName="/word/commentsIds.xml" ContentType="{CONTENT_TYPE_COMMENTS_IDS}"/>
                <Override PartName="/word/commentsExtensible.xml" ContentType="{CONTENT_TYPE_COMMENTS_EXTENSIBLE}"/>
                <Override PartName="/word/people.xml" ContentType="{CONTENT_TYPE_PEOPLE}"/>
            </Types>"#
        );
        let root_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
        );
        let doc_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}">
                <Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/>
                <Relationship Id="rId2" Type="{REL_TYPE_COMMENTS}" Target="comments.xml"/>
                <Relationship Id="rId3" Type="{REL_TYPE_COMMENTS_EXTENDED}" Target="commentsExtended.xml"/>
                <Relationship Id="rId4" Type="{REL_TYPE_COMMENTS_IDS}" Target="commentsIds.xml"/>
                <Relationship Id="rId5" Type="{REL_TYPE_COMMENTS_EXTENSIBLE}" Target="commentsExtensible.xml"/>
                <Relationship Id="rId6" Type="{REL_TYPE_PEOPLE}" Target="people.xml"/>
            </Relationships>"#
        );
        let doc_xml = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p><w:commentRangeStart w:id="1"/><w:r><w:t>Body</w:t></w:r><w:commentRangeEnd w:id="1"/><w:r><w:commentReference w:id="1"/></w:r></w:p></w:body></w:document>"#
        );
        let styles = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
        let comments = format!(
            r#"<w:comments xmlns:w="{WML_NS}" xmlns:w14="{W14_NS}" xmlns:w16se="{W16SE_NS}" xmlns:r="{RELS_NS}">
                <w:comment w:id="1" w:author="SecretAuthor" w:initials="SA" w:date="2026-12-01T10:00:00Z">
                    <w:p w14:paraId="11223344">
                        <w:hyperlink r:id="rIdMailto"><w:r><w:t>email</w:t></w:r></w:hyperlink>
                        <w16se:mention w16se:userId="secret@corp.example" w16se:handle="mailto:secret@corp.example"><w:r><w:t>@SecretMention</w:t></w:r></w16se:mention>
                    </w:p>
                </w:comment>
            </w:comments>"#
        );
        let comments_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rIdMailto" Type="{REL_TYPE_HYPERLINK}" Target="mailto:secret@corp.example" TargetMode="External"/></Relationships>"#
        );
        let comments_ext = format!(
            r#"<w15:commentsEx xmlns:w15="{W15_NS}"><w15:commentEx w15:paraId="11223344" w15:done="0"/></w15:commentsEx>"#
        );
        let comments_ids = format!(
            r#"<w16cid:commentsIds xmlns:w16cid="{W16CID_NS}"><w16cid:commentId w16cid:paraId="11223344" w16cid:durableId="99AABBCC"/></w16cid:commentsIds>"#
        );
        let comments_cex = format!(
            r#"<w16cex:commentsExtensible xmlns:w16cex="{W16CEX_NS}">
                <w16cex:commentExtensible w16cex:durableId="99AABBCC" w16cex:dateUtc="2026-12-01T10:00:00Z" w16cex:task="1" w16cex:assignee="SecretAssignee" w16cex:assigneeUserId="assignee@corp.example" w16cex:providerId="AD">
                    <w16cex:reaction w16cex:type="like" w16cex:author="SecretReactor" w16cex:userId="reactor@corp.example" w16cex:providerId="MSA" w16cex:dateUtc="2026-12-01T10:01:00Z"/>
                </w16cex:commentExtensible>
            </w16cex:commentsExtensible>"#
        );
        let people = format!(
            r#"<w15:people xmlns:w15="{W15_NS}">
                <w15:person w15:author="SecretAuthor"><w15:presenceInfo w15:providerId="AD" w15:userId="secret@corp.example"/></w15:person>
                <w15:person w15:author="SecretReactor"><w15:presenceInfo w15:providerId="MSA" w15:userId="reactor@corp.example"/></w15:person>
            </w15:people>"#
        );
        let bytes = write_zip_deterministic(&[
            ("[Content_Types].xml".to_owned(), ct.as_bytes()),
            ("_rels/.rels".to_owned(), root_rels.as_bytes()),
            (
                "word/_rels/document.xml.rels".to_owned(),
                doc_rels.as_bytes(),
            ),
            ("word/document.xml".to_owned(), doc_xml.as_bytes()),
            ("word/styles.xml".to_owned(), styles.as_bytes()),
            ("word/comments.xml".to_owned(), comments.as_bytes()),
            (
                "word/_rels/comments.xml.rels".to_owned(),
                comments_rels.as_bytes(),
            ),
            (
                "word/commentsExtended.xml".to_owned(),
                comments_ext.as_bytes(),
            ),
            ("word/commentsIds.xml".to_owned(), comments_ids.as_bytes()),
            (
                "word/commentsExtensible.xml".to_owned(),
                comments_cex.as_bytes(),
            ),
            ("word/people.xml".to_owned(), people.as_bytes()),
        ])
        .unwrap();
        OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT)
            .unwrap()
            .0
    }

    #[test]
    fn privacy_audit_and_scrub_detect_and_remove_people_and_modern_comment_pii() {
        let pkg = build_modern_people_and_comments_pii_pkg();
        let before = audit_privacy_metadata(&pkg);
        assert!(before.has_findings());
        assert_eq!(before.people_count, 15);
        assert_eq!(before.comment_count, 1);

        // 1) Selective scrub of author/people settings strips people.xml + comment PII while keeping structural comments.
        let mut selective_store = TreePackageStore::new(pkg.clone());
        let selective_report = crate::scrub_privacy_metadata(
            &mut selective_store,
            &PrivacyScrubOptions {
                strip_printer_and_author_settings: true,
                ..PrivacyScrubOptions::default()
            },
            TransactionOptions::interactive(),
        )
        .expect("selective scrub");
        assert_eq!(selective_report.removed_people, 15);
        assert_eq!(selective_report.removed_comments, 0);
        assert_clean_zip_lacks(
            selective_store.package(),
            &[
                b"SecretAuthor",
                b"SecretAssignee",
                b"SecretReactor",
                b"secret@corp.example",
                b"assignee@corp.example",
                b"reactor@corp.example",
            ],
        );
        let after_selective = audit_privacy_metadata(selective_store.package());
        assert_eq!(after_selective.people_count, 0);
        assert_eq!(after_selective.comment_count, 1);

        // 2) Full scrub strips people.xml, comments, and all modern comment sidecars with zero remaining findings.
        let mut full_store = TreePackageStore::new(pkg);
        let full_report = crate::scrub_privacy_metadata(
            &mut full_store,
            &PrivacyScrubOptions::all(),
            TransactionOptions::interactive(),
        )
        .expect("full scrub");
        assert_eq!(full_report.removed_people, 2);
        assert_eq!(full_report.removed_comments, 1);
        assert!(!audit_privacy_metadata(full_store.package()).has_findings());
        assert_clean_zip_lacks(
            full_store.package(),
            &[
                b"SecretAuthor",
                b"SecretAssignee",
                b"SecretReactor",
                b"secret@corp.example",
                b"commentsIds",
                b"commentsExtensible",
                b"people.xml",
            ],
        );
    }
}
