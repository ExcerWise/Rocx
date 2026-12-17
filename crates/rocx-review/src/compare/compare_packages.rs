use super::{
    Arc, BTreeMap, BTreeSet, CompareOptions, CompareOutcome, CompareStats, DiffOp,
    MAX_RECURSION_DEPTH, MyersMove, NodeIdAllocator, NodeKind, OoxmlAttribute, OoxmlElement,
    OoxmlNode, OoxmlPackage, OoxmlPart, OoxmlText, PackageSyncCtx, PartId, ReviewError,
    RevisionInventory, SideCompareCtx, SideSyncState, StoryScope, TransactionOptions, TreeDocOp,
    TreePackageStore, XmlNamespace, allocate_next_revision_id, build_rev_num_id_remap,
    clone_fresh_ids, collect_matched_hf_pairs, compare_body_part, compare_flat_story_part,
    compare_matched_notes, ensure_part, read_document_protection, resolve_timestamp,
    sync_numbering_from_revised, sync_referenced_notes, sync_styles_from_revised,
    upsert_settings_element, validate_author_identity, validate_package_invariants,
};

/// Compares `original` against `revised` without mutating either input package and generates
/// a redlined comparison package with `<w:trackRevisions/>` enabled.
///
/// Whole-block additions and removals are emitted as `<w:ins><w:p|tbl>` and `<w:del><w:p|tbl>`
/// wrappers (`NodeKind::Generic`) rather than paragraph-mark revisions; this is the intentional
/// M7 engine representation aligned with `rocx-store` (`AcceptRevisionIds`/`RejectRevisionIds`)
/// and `rocx-layout` (`block_revision_kind`) D9 resolution.
pub fn compare_packages(
    original: &OoxmlPackage,
    revised: &OoxmlPackage,
    opts: &CompareOptions,
) -> Result<CompareOutcome, ReviewError> {
    validate_author_identity(&opts.author)?;
    let date = resolve_timestamp(opts.date_override.as_deref())?;

    let mut out_pkg = flatten_working_package(original)?;
    let rev_flat = flatten_working_package(revised)?;

    if read_document_protection(&out_pkg).enforced {
        upsert_settings_element(&mut out_pkg, "documentProtection", None)?;
    }
    let next_rev_id = allocate_next_revision_id(&out_pkg)?;
    let matched_hf = collect_matched_hf_pairs(&out_pkg, &rev_flat);
    let mut matched_hf_rev_to_out = BTreeMap::new();
    for (orig_pid, rev_pid) in &matched_hf {
        matched_hf_rev_to_out.insert(rev_pid.clone(), orig_pid.clone());
    }
    let rev_num_id_remap = build_rev_num_id_remap(&out_pkg, &rev_flat);

    let mut rev_count = 0usize;
    let mut next_rev_id_val = next_rev_id;
    let mut stats = CompareStats::default();
    let mut side = SideSyncState {
        rev_flat,
        used_styles: BTreeSet::new(),
        used_num_ids: BTreeSet::new(),
        rev_num_id_remap,
        used_note_refs: BTreeMap::new(),
        note_id_remap: BTreeMap::new(),
        remapped_raw_parts: BTreeMap::new(),
        matched_hf_rev_to_out,
        remapped_hf_parts: BTreeMap::new(),
    };

    {
        let mut ctx = SideCompareCtx {
            author: &opts.author.name,
            date: &date,
            next_rev_id: &mut next_rev_id_val,
            rev_count: &mut rev_count,
            compare_formatting: opts.compare_formatting,
            compare_tables: opts.compare_tables,
            stats: &mut stats,
            out_pkg: &mut out_pkg,
            side: &mut side,
        };

        compare_body_part(&mut ctx)?;
        if opts.compare_headers_footers {
            for (orig_pid, rev_pid) in &matched_hf {
                compare_flat_story_part(orig_pid, rev_pid, &mut ctx)?;
            }
        }
        if opts.compare_notes {
            compare_matched_notes(&mut ctx)?;
        }
    }

    let mut sync = PackageSyncCtx {
        out_pkg: &mut out_pkg,
        side: &mut side,
    };
    sync_referenced_notes(&mut sync)?;
    for _ in 0..2 {
        let prev_styles = sync.side.used_styles.len();
        let prev_nums = sync.side.used_num_ids.len();
        sync_styles_from_revised(&mut sync)?;
        sync_numbering_from_revised(&mut sync)?;
        if sync.side.used_styles.len() == prev_styles && sync.side.used_num_ids.len() == prev_nums {
            break;
        }
    }
    enable_track_revisions(&mut out_pkg)?;

    validate_package_invariants(&out_pkg)?;
    let _ = RevisionInventory::scan(&out_pkg)?;

    Ok(CompareOutcome {
        package: out_pkg,
        stats,
    })
}

pub(super) fn xml_space_preserve_attr() -> OoxmlAttribute {
    OoxmlAttribute::new(
        XmlNamespace::Xml,
        "space",
        Some(Arc::from("xml")),
        "preserve",
    )
}

pub(super) fn text_needs_xml_space_preserve(text: &str) -> bool {
    if text.is_empty() {
        return false;
    }
    let bytes = text.as_bytes();
    matches!(bytes.first(), Some(b' ' | b'\t' | b'\r' | b'\n'))
        || matches!(bytes.last(), Some(b' ' | b'\t' | b'\r' | b'\n'))
        || bytes.contains(&b'\t')
}

pub(crate) fn flatten_working_package(pkg: &OoxmlPackage) -> Result<OoxmlPackage, ReviewError> {
    let inv = RevisionInventory::scan(pkg)?;
    let has_residual = package_has_any_revision_nodes(pkg);
    if inv.groups.is_empty() && !has_residual {
        return Ok(pkg.clone());
    }
    let mut working = pkg.clone();
    if read_document_protection(&working).enforced {
        upsert_settings_element(&mut working, "documentProtection", None)?;
    }

    let mut all_ids = BTreeSet::new();
    for group in &inv.groups {
        all_ids.extend(group.revision_ids.iter().cloned());
        for atom in &group.atoms {
            all_ids.insert(atom.revision_id().to_owned());
        }
    }

    if !all_ids.is_empty() {
        let mut store = TreePackageStore::new(working);
        let op = TreeDocOp::AcceptRevisionIds {
            revision_ids: all_ids,
        };
        if store
            .transact_story(StoryScope::Body, [op], TransactionOptions::interactive())
            .is_err()
        {
            for group in &inv.groups {
                if group.revision_ids.is_empty() {
                    continue;
                }
                let op = TreeDocOp::AcceptRevisionIds {
                    revision_ids: group.revision_ids.clone(),
                };
                let _ =
                    store.transact_story(StoryScope::Body, [op], TransactionOptions::interactive());
            }
        }
        working = store.package().clone();
    }

    strip_residual_revisions_in_all_stories(&mut working)?;
    Ok(working)
}

pub(super) fn is_revision_markup_name(local: &str) -> bool {
    matches!(
        local,
        "ins"
            | "del"
            | "cellIns"
            | "cellDel"
            | "cellMerge"
            | "numberingChange"
            | "moveFrom"
            | "moveTo"
            | "moveFromRangeStart"
            | "moveFromRangeEnd"
            | "moveToRangeStart"
            | "moveToRangeEnd"
            | "customXmlInsRangeStart"
            | "customXmlInsRangeEnd"
            | "customXmlDelRangeStart"
            | "customXmlDelRangeEnd"
            | "customXmlMoveFromRangeStart"
            | "customXmlMoveFromRangeEnd"
            | "customXmlMoveToRangeStart"
            | "customXmlMoveToRangeEnd"
            | "rPrChange"
            | "pPrChange"
            | "tblPrChange"
            | "tblPrExChange"
            | "trPrChange"
            | "tcPrChange"
            | "sectPrChange"
            | "tblGridChange"
    )
}

pub(super) fn elem_has_revision_nodes(elem: &OoxmlElement, depth: usize) -> bool {
    if depth > MAX_RECURSION_DEPTH {
        return false;
    }
    if elem.namespace == XmlNamespace::Wml && is_revision_markup_name(&elem.local_name) {
        return true;
    }
    elem.children.iter().any(|c| {
        c.as_element()
            .is_some_and(|ce| elem_has_revision_nodes(ce, depth + 1))
    })
}

pub(crate) fn is_story_xml_part(part: &OoxmlPart) -> bool {
    !part.part_id.as_str().ends_with(".rels")
        && part.root.namespace == XmlNamespace::Wml
        && matches!(
            part.root.local_name.as_ref(),
            "document" | "hdr" | "ftr" | "footnotes" | "endnotes"
        )
}

pub(super) fn package_has_any_revision_nodes(pkg: &OoxmlPackage) -> bool {
    pkg.parts()
        .values()
        .filter(|p| is_story_xml_part(p))
        .any(|p| elem_has_revision_nodes(&p.root, 0))
}

pub(super) fn strip_residual_revisions_in_all_stories(
    pkg: &mut OoxmlPackage,
) -> Result<(), ReviewError> {
    let story_ids: Vec<PartId> = pkg
        .parts()
        .values()
        .filter(|p| is_story_xml_part(p) && elem_has_revision_nodes(&p.root, 0))
        .map(|p| p.part_id.clone())
        .collect();
    for pid in story_ids {
        let Some(part) = pkg.part(&pid).cloned() else {
            continue;
        };
        let mut alloc = NodeIdAllocator::new();
        let next_nodes = strip_accept_elem(&part.root, false, &mut alloc, 0);
        if let Some(OoxmlNode::Element(new_root)) = next_nodes.into_iter().next() {
            ensure_part(
                pkg,
                OoxmlPart {
                    part_id: part.part_id,
                    content_type: part.content_type,
                    root: new_root,
                },
            )?;
        }
    }
    Ok(())
}

pub(super) fn tr_has_deleted_marker(tr: &OoxmlElement) -> bool {
    tr.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("trPr"))
        .is_some_and(|trpr| {
            trpr.children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .any(|c| c.is_wml("del"))
        })
}

pub(super) fn is_prop_container_name(local: &str) -> bool {
    matches!(
        local,
        "pPr" | "rPr" | "numPr" | "tblPr" | "tblPrEx" | "trPr" | "tcPr" | "sectPr" | "tblGrid"
    )
}

pub(super) fn is_table_row_elem(elem: &OoxmlElement) -> bool {
    elem.kind == NodeKind::TableRow || elem.is_wml("tr")
}

pub(super) fn should_drop_unwrapped_residual_wml(local: &str) -> bool {
    matches!(
        local,
        "del"
            | "delInstrText"
            | "moveFrom"
            | "moveFromRangeStart"
            | "moveFromRangeEnd"
            | "moveToRangeStart"
            | "moveToRangeEnd"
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

pub(super) fn clone_accept_elem_with_children(
    elem: &OoxmlElement,
    next_children: Vec<OoxmlNode>,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    Arc::new(OoxmlElement {
        id: alloc.alloc(),
        kind: elem.kind,
        prefix_tag: elem.prefix_tag,
        namespace: elem.namespace.clone(),
        local_name: Arc::clone(&elem.local_name),
        meta: elem.meta.clone(),
        attributes: elem.attributes.clone(),
        children: next_children.into_boxed_slice(),
    })
}

pub(super) fn strip_accept_table_rows(
    tbl: &OoxmlElement,
    alloc: &mut NodeIdAllocator,
    depth: usize,
) -> Arc<OoxmlElement> {
    let row_count = tbl
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .filter(|e| is_table_row_elem(e))
        .count();
    let del_count = tbl
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .filter(|e| is_table_row_elem(e) && tr_has_deleted_marker(e))
        .count();
    let drop_deleted_rows = del_count > 0 && del_count < row_count;

    let mut next_children = Vec::with_capacity(tbl.children.len());
    for child in &tbl.children {
        match child {
            OoxmlNode::Text(t) => next_children.push(OoxmlNode::Text(Arc::new(OoxmlText {
                id: alloc.alloc(),
                value: t.value.clone(),
            }))),
            OoxmlNode::Element(ce) => {
                if drop_deleted_rows && is_table_row_elem(ce) && tr_has_deleted_marker(ce) {
                    continue;
                }
                next_children.extend(strip_accept_elem(ce, false, alloc, depth + 1));
            }
        }
    }
    clone_accept_elem_with_children(tbl, next_children, alloc)
}

pub(super) fn strip_accept_elem(
    elem: &OoxmlElement,
    in_prop_container: bool,
    alloc: &mut NodeIdAllocator,
    depth: usize,
) -> Vec<OoxmlNode> {
    if depth > MAX_RECURSION_DEPTH {
        return vec![OoxmlNode::Element(clone_fresh_ids(elem, alloc))];
    }
    if elem.namespace == XmlNamespace::Wml {
        let local = elem.local_name.as_ref();
        if in_prop_container && is_revision_markup_name(local) {
            return Vec::new();
        }
        if !in_prop_container && should_drop_unwrapped_residual_wml(local) {
            return Vec::new();
        }
        if !in_prop_container && matches!(local, "ins" | "moveTo") {
            return strip_accept_children(&elem.children, false, alloc, depth);
        }
    }
    if elem.kind == NodeKind::Table || elem.is_wml("tbl") {
        return vec![OoxmlNode::Element(strip_accept_table_rows(
            elem, alloc, depth,
        ))];
    }

    let child_in_prop = in_prop_container
        || (elem.namespace == XmlNamespace::Wml && is_prop_container_name(&elem.local_name));
    let next_children = strip_accept_children(&elem.children, child_in_prop, alloc, depth);
    let is_emptied_rpr = (elem.kind == NodeKind::RunProperties || elem.is_wml("rPr"))
        && next_children.is_empty()
        && !elem.children.is_empty();
    if is_emptied_rpr {
        return Vec::new();
    }
    vec![OoxmlNode::Element(clone_accept_elem_with_children(
        elem,
        next_children,
        alloc,
    ))]
}

pub(super) fn strip_accept_children(
    children: &[OoxmlNode],
    in_prop_container: bool,
    alloc: &mut NodeIdAllocator,
    depth: usize,
) -> Vec<OoxmlNode> {
    let mut out = Vec::with_capacity(children.len());
    for child in children {
        match child {
            OoxmlNode::Text(t) => out.push(OoxmlNode::Text(Arc::new(OoxmlText {
                id: alloc.alloc(),
                value: t.value.clone(),
            }))),
            OoxmlNode::Element(ce) => {
                out.extend(strip_accept_elem(ce, in_prop_container, alloc, depth + 1));
            }
        }
    }
    out
}

pub(crate) fn enable_track_revisions(pkg: &mut OoxmlPackage) -> Result<(), ReviewError> {
    let mut store = TreePackageStore::new(pkg.clone());
    store.transact_story(
        StoryScope::Body,
        [TreeDocOp::SetTrackRevisions { enabled: true }],
        TransactionOptions::interactive(),
    )?;
    *pkg = store.package().clone();
    Ok(())
}

pub(crate) fn bounded_myers_diff<T: Eq>(a: &[T], b: &[T], max_steps: usize) -> Option<Vec<DiffOp>> {
    let min_len = a.len().min(b.len());
    let mut prefix = 0usize;
    while prefix < min_len && a[prefix] == b[prefix] {
        prefix += 1;
    }

    let mut suffix = 0usize;
    let rem_a = a.len() - prefix;
    let rem_b = b.len() - prefix;
    let max_suffix = rem_a.min(rem_b);
    while suffix < max_suffix && a[a.len() - 1 - suffix] == b[b.len() - 1 - suffix] {
        suffix += 1;
    }

    let mid_a = &a[prefix..a.len() - suffix];
    let mid_b = &b[prefix..b.len() - suffix];
    let mid_ops = if mid_a.is_empty() {
        (0..mid_b.len()).map(DiffOp::Insert).collect()
    } else if mid_b.is_empty() {
        (0..mid_a.len()).map(DiffOp::Delete).collect()
    } else {
        myers_core(mid_a, mid_b, max_steps)?
    };

    let mut out = Vec::with_capacity(prefix + mid_ops.len() + suffix);
    for i in 0..prefix {
        out.push(DiffOp::Equal(i, i));
    }
    for op in mid_ops {
        out.push(match op {
            DiffOp::Equal(i, j) => DiffOp::Equal(i + prefix, j + prefix),
            DiffOp::Delete(i) => DiffOp::Delete(i + prefix),
            DiffOp::Insert(j) => DiffOp::Insert(j + prefix),
        });
    }
    let tail_a = a.len() - suffix;
    let tail_b = b.len() - suffix;
    for s in 0..suffix {
        out.push(DiffOp::Equal(tail_a + s, tail_b + s));
    }
    Some(out)
}

pub(super) fn myers_core<T: Eq>(a: &[T], b: &[T], max_steps: usize) -> Option<Vec<DiffOp>> {
    let n = a.len();
    let m = b.len();
    let mut snake0 = 0usize;
    while snake0 < n && snake0 < m && a[snake0] == b[snake0] {
        snake0 += 1;
    }
    let mut trace: Vec<Vec<Option<usize>>> = vec![vec![Some(snake0)]];
    if snake0 == n && snake0 == m {
        return Some(backtrack_myers(&trace, 0, n, m));
    }

    let mut steps = 0usize;
    let max_d = n + m;
    for d in 1..=max_d {
        let prev = trace.last()?;
        let mut row = Vec::with_capacity(d + 1);
        for step_idx in 0..=d {
            steps += 1;
            if steps > max_steps {
                return None;
            }
            let x_end = expand_myers_cell(a, b, prev, d, step_idx);
            row.push(x_end);
            if x_end == Some(n) {
                let k = -(d as isize) + 2 * (step_idx as isize);
                let y_end = (n as isize - k) as usize;
                if y_end == m {
                    trace.push(row);
                    return Some(backtrack_myers(&trace, step_idx, n, m));
                }
            }
        }
        trace.push(row);
    }
    None
}

pub(super) fn expand_myers_cell<T: Eq>(
    a: &[T],
    b: &[T],
    prev: &[Option<usize>],
    d: usize,
    step_idx: usize,
) -> Option<usize> {
    let n = a.len();
    let m = b.len();
    let choice = choose_myers_step(prev, step_idx, d, n, m)?;
    let k = -(d as isize) + 2 * (step_idx as isize);
    let mut x = match choice {
        MyersMove::Down(px) | MyersMove::Right(px) => px,
    };
    let mut y = (x as isize - k) as usize;
    while x < n && y < m && a[x] == b[y] {
        x += 1;
        y += 1;
    }
    Some(x)
}

pub(super) fn choose_myers_step(
    prev: &[Option<usize>],
    step_idx: usize,
    d: usize,
    n: usize,
    m: usize,
) -> Option<MyersMove> {
    let k = -(d as isize) + 2 * (step_idx as isize);
    let down = if step_idx < d {
        prev[step_idx].filter(|&px| {
            let py = px as isize - k;
            py >= 0 && (py as usize) <= m
        })
    } else {
        None
    };
    let right = if step_idx > 0 {
        prev[step_idx - 1].and_then(|px| {
            let nx = px + 1;
            let ny = nx as isize - k;
            (nx <= n && ny >= 0 && (ny as usize) <= m).then_some(nx)
        })
    } else {
        None
    };

    match (down, right) {
        (Some(dx), Some(rx)) => {
            if dx >= rx {
                Some(MyersMove::Down(dx))
            } else {
                Some(MyersMove::Right(rx))
            }
        }
        (Some(dx), None) => Some(MyersMove::Down(dx)),
        (None, Some(rx)) => Some(MyersMove::Right(rx)),
        (None, None) => None,
    }
}

pub(super) fn backtrack_myers(
    trace: &[Vec<Option<usize>>],
    final_step_idx: usize,
    n: usize,
    m: usize,
) -> Vec<DiffOp> {
    let mut rev_ops = Vec::new();
    let mut step_idx = final_step_idx;

    for d in (1..trace.len()).rev() {
        let Some(curr_x) = trace[d][step_idx] else {
            break;
        };
        let prev = &trace[d - 1];
        let k = -(d as isize) + 2 * (step_idx as isize);
        let Some(mv) = choose_myers_step(prev, step_idx, d, n, m) else {
            break;
        };
        let x_start = match mv {
            MyersMove::Down(px) | MyersMove::Right(px) => px,
        };
        let y_start = (x_start as isize - k) as usize;
        for snake_off in (0..(curr_x - x_start)).rev() {
            rev_ops.push(DiffOp::Equal(x_start + snake_off, y_start + snake_off));
        }
        match mv {
            MyersMove::Down(_) => {
                rev_ops.push(DiffOp::Insert(y_start - 1));
            }
            MyersMove::Right(_) => {
                rev_ops.push(DiffOp::Delete(x_start - 1));
                step_idx -= 1;
            }
        }
    }

    if let Some(Some(snake0)) = trace.first().and_then(|r| r.first()) {
        for i in (0..*snake0).rev() {
            rev_ops.push(DiffOp::Equal(i, i));
        }
    }
    rev_ops.reverse();
    rev_ops
}

// ---------------------------------------------------------------------------
// Property normalization, equality & *PrChange helpers
// ---------------------------------------------------------------------------

pub(crate) fn is_rsid_attr(attr: &OoxmlAttribute) -> bool {
    attr.namespace == XmlNamespace::Wml && attr.local_name.starts_with("rsid")
}

pub(crate) fn is_transient_wml_meta(elem: &OoxmlElement, ignore_sect_pr: bool) -> bool {
    if elem.namespace != XmlNamespace::Wml {
        return false;
    }
    let local = elem.local_name.as_ref();
    matches!(
        local,
        "rsid"
            | "rsids"
            | "ins"
            | "del"
            | "cellIns"
            | "cellDel"
            | "cellMerge"
            | "numberingChange"
            | "delInstrText"
            | "moveFrom"
            | "moveTo"
            | "customXmlInsRangeStart"
            | "customXmlInsRangeEnd"
            | "customXmlDelRangeStart"
            | "customXmlDelRangeEnd"
            | "customXmlMoveFromRangeStart"
            | "customXmlMoveFromRangeEnd"
            | "customXmlMoveToRangeStart"
            | "customXmlMoveToRangeEnd"
            | "rPrChange"
            | "pPrChange"
            | "tblPrChange"
            | "tblPrExChange"
            | "trPrChange"
            | "tcPrChange"
            | "sectPrChange"
            | "tblGridChange"
    ) || (ignore_sect_pr && local == "sectPr")
}

pub(crate) fn strip_rsid_attrs(
    elem: &OoxmlElement,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    let attrs: Vec<OoxmlAttribute> = elem
        .attributes
        .iter()
        .filter(|a| !is_rsid_attr(a))
        .cloned()
        .collect();
    let children: Vec<OoxmlNode> = elem
        .children
        .iter()
        .map(|c| match c {
            OoxmlNode::Text(t) => OoxmlNode::Text(Arc::new(OoxmlText {
                id: alloc.alloc(),
                value: t.value.clone(),
            })),
            OoxmlNode::Element(ce) => OoxmlNode::Element(strip_rsid_attrs(ce, alloc)),
        })
        .collect();
    Arc::new(OoxmlElement {
        id: alloc.alloc(),
        kind: elem.kind,
        prefix_tag: elem.prefix_tag,
        namespace: elem.namespace.clone(),
        local_name: Arc::clone(&elem.local_name),
        meta: elem.meta.clone(),
        attributes: attrs.into_boxed_slice(),
        children: children.into_boxed_slice(),
    })
}

pub(crate) fn clean_prop_children(
    container: Option<&OoxmlElement>,
    ignore_sect_pr: bool,
    alloc: &mut NodeIdAllocator,
) -> Vec<OoxmlNode> {
    let Some(cont) = container else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for child in &cont.children {
        let Some(ce) = child.as_element() else {
            continue;
        };
        if is_transient_wml_meta(ce, ignore_sect_pr) {
            continue;
        }
        if ce.kind == NodeKind::RunProperties || ce.is_wml("rPr") {
            let inner = clean_prop_children(Some(ce), false, alloc);
            if !inner.is_empty() {
                out.push(OoxmlNode::Element(Arc::new(OoxmlElement {
                    id: alloc.alloc(),
                    kind: NodeKind::RunProperties,
                    prefix_tag: ce.prefix_tag,
                    namespace: ce.namespace.clone(),
                    local_name: Arc::clone(&ce.local_name),
                    meta: ce.meta.clone(),
                    attributes: Box::new([]),
                    children: inner.into_boxed_slice(),
                })));
            }
            continue;
        }
        out.push(OoxmlNode::Element(strip_rsid_attrs(ce, alloc)));
    }
    out
}
