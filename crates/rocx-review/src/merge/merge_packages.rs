use super::{
    Arc, BTreeMap, BTreeSet, CONTENT_TYPE_COMMENTS, CONTENT_TYPE_COMMENTS_EXTENDED, CommentService,
    EditSide, EmitParaRunCtx, ExtractedCommentThread, MAX_MERGE_DEPTH, MergeConflictPolicy,
    MergeContext, MergeOptions, MergeOutcome, MergeStats, MergeStoryParts, NodeId, NodeIdAllocator,
    NodeKind, NoteIdRemap, OoxmlElement, OoxmlNode, OoxmlPackage, OoxmlPart, ParaAnchorScanner,
    PartId, REL_TYPE_ENDNOTES, REL_TYPE_FOOTNOTES, ReviewError, RevisionInventory, SideSyncState,
    WmlCtx, XmlNamespace, alloc_free_num_id, apply_comments_and_conflicts, build_body_sect_pr,
    clone_fresh_ids, collect_matched_hf_pairs, elem_fingerprint_with_ctx, enable_track_revisions,
    ensure_part, find_notes_part_id, find_numbering_part_id, flatten_working_package,
    index_notes_by_id, index_numbering_defs, is_inline_unit_atom, is_story_xml_part,
    merge_block_slices, merge_matched_hf_stories, merge_matched_notes, merge_root_bindings,
    part_name_key, read_document_protection, remove_part, resolve_timestamp, sect_pr_signature,
    semantic_numbering_def_sig, split_story_blocks, strip_rsid_attrs, sync_numbering_from_revised,
    sync_referenced_notes, sync_styles_from_revised, upsert_settings_element,
    validate_author_identity, validate_package_invariants,
};

/// Performs a deterministic 3-way merge of `ours` and `theirs` relative to `base` without mutating
/// any input package, preserving reviewer attributions, deduplicating convergent edits, resolving
/// conflicts per `opts.conflict_policy`, and enabling `<w:trackRevisions/>`.
pub fn merge_packages(
    base: &OoxmlPackage,
    ours: &OoxmlPackage,
    theirs: &OoxmlPackage,
    opts: &MergeOptions,
) -> Result<MergeOutcome, ReviewError> {
    validate_author_identity(&opts.ours_author)?;
    validate_author_identity(&opts.theirs_author)?;
    let date = resolve_timestamp(opts.date_override.as_deref())?;

    let mut base_flat = flatten_working_package(base)?;
    let mut ours_flat = flatten_working_package(ours)?;
    let mut theirs_flat = flatten_working_package(theirs)?;

    let base_comments = extract_package_comments(&base_flat)?;
    let ours_comments = extract_package_comments(&ours_flat)?;
    let theirs_comments = extract_package_comments(&theirs_flat)?;

    strip_comment_markup_from_pkg(&mut base_flat)?;
    strip_comment_markup_from_pkg(&mut ours_flat)?;
    strip_comment_markup_from_pkg(&mut theirs_flat)?;

    if read_document_protection(&base_flat).enforced {
        upsert_settings_element(&mut base_flat, "documentProtection", None)?;
    }

    let (ours_hf, ours_hf_map) = pair_hf_maps(&base_flat, &ours_flat);
    let (theirs_hf, theirs_hf_map) = pair_hf_maps(&base_flat, &theirs_flat);
    let (ours_num_remap, theirs_num_remap) =
        build_three_way_num_id_remaps(&base_flat, &ours_flat, &theirs_flat);
    let (ours_note_remap, theirs_note_remap) =
        build_three_way_note_id_remaps(&base_flat, &ours_flat, &theirs_flat);
    let next_rev_id = rocx_store::allocate_next_revision_id(&base_flat)?;

    let mut ctx = MergeContext {
        out_pkg: base_flat,
        ours: SideSyncState {
            rev_flat: ours_flat,
            used_styles: BTreeSet::new(),
            used_num_ids: BTreeSet::new(),
            rev_num_id_remap: ours_num_remap,
            used_note_refs: BTreeMap::new(),
            note_id_remap: ours_note_remap,
            remapped_raw_parts: BTreeMap::new(),
            matched_hf_rev_to_out: ours_hf_map,
            remapped_hf_parts: BTreeMap::new(),
        },
        theirs: SideSyncState {
            rev_flat: theirs_flat,
            used_styles: BTreeSet::new(),
            used_num_ids: BTreeSet::new(),
            rev_num_id_remap: theirs_num_remap,
            used_note_refs: BTreeMap::new(),
            note_id_remap: theirs_note_remap,
            remapped_raw_parts: BTreeMap::new(),
            matched_hf_rev_to_out: theirs_hf_map,
            remapped_hf_parts: BTreeMap::new(),
        },
        ours_author: opts.ours_author.name.clone(),
        theirs_author: opts.theirs_author.name.clone(),
        date,
        next_rev_id,
        rev_count: 0,
        opts: opts.clone(),
        stats: MergeStats::default(),
        pending_conflicts: Vec::new(),
        pending_prop_conflict_props: BTreeSet::new(),
        anchor_map: BTreeMap::new(),
        fallback_first_para: BTreeMap::new(),
    };

    merge_body_part(&mut ctx)?;
    if opts.compare_headers_footers {
        merge_matched_hf_stories(&mut ctx, &ours_hf, &theirs_hf)?;
    }
    if opts.compare_notes {
        merge_matched_notes(&mut ctx)?;
    }

    sync_side_dependencies(&mut ctx, EditSide::Ours)?;
    sync_side_dependencies(&mut ctx, EditSide::Theirs)?;
    enable_track_revisions(&mut ctx.out_pkg)?;

    let merged_comments =
        apply_comments_and_conflicts(&mut ctx, &base_comments, &ours_comments, &theirs_comments)?;
    ctx.stats.merged_comments = merged_comments;

    validate_package_invariants(&ctx.out_pkg)?;
    let _ = RevisionInventory::scan(&ctx.out_pkg)?;

    Ok(MergeOutcome {
        package: ctx.out_pkg,
        stats: ctx.stats,
    })
}

pub(super) fn pair_hf_maps(
    base_pkg: &OoxmlPackage,
    side_pkg: &OoxmlPackage,
) -> (Vec<(PartId, PartId)>, BTreeMap<PartId, PartId>) {
    let pairs = collect_matched_hf_pairs(base_pkg, side_pkg);
    let mut map = BTreeMap::new();
    for (orig_pid, rev_pid) in &pairs {
        map.insert(rev_pid.clone(), orig_pid.clone());
    }
    (pairs, map)
}

pub(super) fn sync_side_dependencies(
    ctx: &mut MergeContext,
    side: EditSide,
) -> Result<(), ReviewError> {
    let mut sync = ctx.sync_ctx(side);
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
    Ok(())
}

// ---------------------------------------------------------------------------
// 3-way numbering and note ID collision remapping
// ---------------------------------------------------------------------------

pub(super) fn load_numbering_maps(
    pkg: &OoxmlPackage,
) -> (
    BTreeMap<String, Arc<OoxmlElement>>,
    BTreeMap<String, Arc<OoxmlElement>>,
) {
    let Some(pid) = find_numbering_part_id(pkg) else {
        return (BTreeMap::new(), BTreeMap::new());
    };
    let Some(part) = pkg.part(&pid) else {
        return (BTreeMap::new(), BTreeMap::new());
    };
    index_numbering_defs(part)
}

pub(super) fn build_three_way_num_id_remaps(
    base: &OoxmlPackage,
    ours: &OoxmlPackage,
    theirs: &OoxmlPackage,
) -> (BTreeMap<String, String>, BTreeMap<String, String>) {
    let (base_nums, base_abs) = load_numbering_maps(base);
    let (ours_nums, ours_abs) = load_numbering_maps(ours);
    let (theirs_nums, theirs_abs) = load_numbering_maps(theirs);

    let mut reserved: BTreeSet<String> = base_nums.keys().cloned().collect();
    reserved.extend(ours_nums.keys().cloned());
    reserved.extend(theirs_nums.keys().cloned());

    let mut effective_sigs: BTreeMap<String, String> = base_nums
        .iter()
        .map(|(nid, el)| (nid.clone(), semantic_numbering_def_sig(el, &base_abs)))
        .collect();

    let mut ours_remap = BTreeMap::new();
    for (nid, el) in &ours_nums {
        let sig = semantic_numbering_def_sig(el, &ours_abs);
        if let Some(existing_sig) = effective_sigs.get(nid)
            && *existing_sig != sig
        {
            let fresh = alloc_free_num_id(&reserved);
            reserved.insert(fresh.clone());
            effective_sigs.insert(fresh.clone(), sig);
            ours_remap.insert(nid.clone(), fresh);
        } else {
            effective_sigs.entry(nid.clone()).or_insert(sig);
        }
    }

    let mut theirs_remap = BTreeMap::new();
    for (nid, el) in &theirs_nums {
        let sig = semantic_numbering_def_sig(el, &theirs_abs);
        if let Some(existing_sig) = effective_sigs.get(nid)
            && *existing_sig != sig
        {
            if let Some((matching_id, _)) = effective_sigs
                .iter()
                .find(|(k, v)| **v == sig && !base_nums.contains_key(*k))
            {
                theirs_remap.insert(nid.clone(), matching_id.clone());
            } else {
                let fresh = alloc_free_num_id(&reserved);
                reserved.insert(fresh.clone());
                effective_sigs.insert(fresh.clone(), sig);
                theirs_remap.insert(nid.clone(), fresh);
            }
        } else {
            effective_sigs.entry(nid.clone()).or_insert(sig);
        }
    }

    (ours_remap, theirs_remap)
}

pub(super) fn load_notes_map(
    pkg: &OoxmlPackage,
    rel_type: &str,
    default_path: &str,
) -> BTreeMap<String, String> {
    let Some(pid) = find_notes_part_id(pkg, rel_type, default_path) else {
        return BTreeMap::new();
    };
    let Some(part) = pkg.part(&pid) else {
        return BTreeMap::new();
    };
    let (by_id, _) = index_notes_by_id(part);
    by_id
        .into_iter()
        .map(|(id, el)| (id, elem_fingerprint_with_ctx(&el, 0, None)))
        .collect()
}

pub(super) fn build_three_way_note_id_remaps(
    base: &OoxmlPackage,
    ours: &OoxmlPackage,
    theirs: &OoxmlPackage,
) -> (NoteIdRemap, NoteIdRemap) {
    let ours_remap = BTreeMap::new();
    let mut theirs_remap = BTreeMap::new();
    for (ref_local, rel_type, default_path) in [
        (
            "footnoteReference",
            REL_TYPE_FOOTNOTES,
            "word/footnotes.xml",
        ),
        ("endnoteReference", REL_TYPE_ENDNOTES, "word/endnotes.xml"),
    ] {
        let base_notes = load_notes_map(base, rel_type, default_path);
        let ours_notes = load_notes_map(ours, rel_type, default_path);
        let theirs_notes = load_notes_map(theirs, rel_type, default_path);
        let mut reserved: BTreeSet<String> = base_notes.keys().cloned().collect();
        reserved.extend(ours_notes.keys().cloned());
        reserved.extend(theirs_notes.keys().cloned());

        for (tid, tsig) in &theirs_notes {
            if !base_notes.contains_key(tid)
                && let Some(osig) = ours_notes.get(tid)
                && osig != tsig
            {
                let fresh = alloc_free_num_id(&reserved);
                reserved.insert(fresh.clone());
                theirs_remap.insert((ref_local.to_owned(), tid.clone()), fresh);
            }
        }
    }
    (ours_remap, theirs_remap)
}

// ---------------------------------------------------------------------------
// Comment extraction, stripping, deduplication, and attachment
// ---------------------------------------------------------------------------

pub(super) fn elem_utf16_len(elem: &OoxmlElement, depth: usize) -> usize {
    if depth > MAX_MERGE_DEPTH || is_skipped_comment_anchor_elem(elem) {
        return 0;
    }
    if elem.kind == NodeKind::Text || elem.is_wml("t") {
        return elem
            .children
            .iter()
            .filter_map(OoxmlNode::as_text)
            .map(|t| t.value.encode_utf16().count())
            .sum();
    }
    if is_inline_unit_atom(elem) {
        return 1;
    }
    if elem.kind == NodeKind::ContentControl || elem.is_wml("sdt") {
        if let Some(content) = elem
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|c| c.kind == NodeKind::ContentControlContent || c.is_wml("sdtContent"))
        {
            return content
                .children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .map(|c| elem_utf16_len(c, depth + 1))
                .sum();
        }
        return 0;
    }
    if elem.kind == NodeKind::Run
        || elem.is_wml("r")
        || elem.kind == NodeKind::Hyperlink
        || elem.is_wml("hyperlink")
        || elem.kind == NodeKind::FldSimple
        || elem.kind == NodeKind::RevisionInsert
        || elem.kind == NodeKind::RevisionMoveTo
        || (elem.kind == NodeKind::Generic
            && elem.namespace == XmlNamespace::Wml
            && matches!(
                elem.local_name.as_ref(),
                "ins" | "moveTo" | "smartTag" | "customXml"
            ))
    {
        return elem
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .map(|c| elem_utf16_len(c, depth + 1))
            .sum();
    }
    0
}

pub(super) fn is_skipped_comment_anchor_elem(elem: &OoxmlElement) -> bool {
    matches!(
        elem.kind,
        NodeKind::ParagraphProperties
            | NodeKind::RunProperties
            | NodeKind::BookmarkStart
            | NodeKind::BookmarkEnd
            | NodeKind::CommentRangeStart
            | NodeKind::CommentRangeEnd
            | NodeKind::CommentReference
            | NodeKind::RevisionDelete
            | NodeKind::RevisionMoveFrom
            | NodeKind::MoveFromRangeStart
            | NodeKind::MoveFromRangeEnd
            | NodeKind::MoveToRangeStart
            | NodeKind::MoveToRangeEnd
    ) || elem.kind.is_range_marker_kind()
        || (elem.namespace == XmlNamespace::Wml
            && matches!(
                elem.local_name.as_ref(),
                "pPr" | "rPr" | "del" | "moveFrom" | "proofErr"
            ))
}

pub(super) fn scan_story_comment_anchors(
    elem: &OoxmlElement,
    part_id: &PartId,
    anchors: &mut BTreeMap<String, (PartId, NodeId, usize, usize)>,
    first_para: &mut Option<NodeId>,
    depth: usize,
) {
    if depth > MAX_MERGE_DEPTH {
        return;
    }
    if elem.kind == NodeKind::Paragraph || elem.is_wml("p") {
        if first_para.is_none() {
            *first_para = Some(elem.id);
        }
        let mut scanner = ParaAnchorScanner::default();
        let mut cursor = 0usize;
        scanner.walk(&elem.children, &mut cursor, 0);
        for (cid, start) in scanner.starts {
            let end = scanner.ends.get(&cid).copied().unwrap_or(start).max(start);
            anchors
                .entry(cid)
                .or_insert_with(|| (part_id.clone(), elem.id, start, end));
        }
        for (cid, pos) in scanner.refs {
            anchors
                .entry(cid)
                .or_insert_with(|| (part_id.clone(), elem.id, pos, pos));
        }
        return;
    }
    for child in &elem.children {
        if let Some(ce) = child.as_element() {
            scan_story_comment_anchors(ce, part_id, anchors, first_para, depth + 1);
        }
    }
}

pub(super) fn extract_package_comments(
    pkg: &OoxmlPackage,
) -> Result<Vec<ExtractedCommentThread>, ReviewError> {
    let threads = CommentService::list_threads(pkg, None)?;
    if threads.is_empty() {
        return Ok(Vec::new());
    }
    let mut anchors = BTreeMap::new();
    let mut first_paras: BTreeMap<PartId, NodeId> = BTreeMap::new();
    for (part_id, part) in pkg.parts() {
        if is_story_xml_part(part) {
            let mut first_para = None;
            scan_story_comment_anchors(&part.root, part_id, &mut anchors, &mut first_para, 0);
            if let Some(fp) = first_para {
                first_paras.insert(part_id.clone(), fp);
            }
        }
    }

    let main_id = pkg.main_part_id();
    let mut out = Vec::with_capacity(threads.len());
    for thread in threads {
        let fallback_part = thread
            .anchored_part
            .clone()
            .unwrap_or_else(|| main_id.clone());
        let (part_id, para_node_id, start, end) = match anchors.get(&thread.root.id) {
            Some((pid, nid, s, e)) => (pid.clone(), *nid, *s, *e),
            None => {
                let Some(nid) = first_paras
                    .get(&fallback_part)
                    .or_else(|| first_paras.get(main_id))
                    .copied()
                else {
                    continue;
                };
                (fallback_part, nid, 0, 0)
            }
        };
        out.push(ExtractedCommentThread {
            root: thread.root,
            replies: thread.replies,
            done: thread.done,
            part_id,
            para_node_id,
            start,
            end,
        });
    }
    Ok(out)
}

pub(super) fn strip_comment_nodes_preserving_ids(
    elem: &Arc<OoxmlElement>,
    depth: usize,
) -> (Option<Arc<OoxmlElement>>, bool) {
    if depth > MAX_MERGE_DEPTH {
        return (Some(Arc::clone(elem)), false);
    }
    if matches!(
        elem.kind,
        NodeKind::CommentRangeStart | NodeKind::CommentRangeEnd | NodeKind::CommentReference
    ) || (elem.namespace == XmlNamespace::Wml
        && matches!(
            elem.local_name.as_ref(),
            "commentRangeStart" | "commentRangeEnd" | "commentReference"
        ))
    {
        return (
            None,
            elem.kind == NodeKind::CommentReference || elem.is_wml("commentReference"),
        );
    }

    let mut changed = false;
    let mut lost_ref = false;
    let mut next_children = Vec::with_capacity(elem.children.len());
    for child in &elem.children {
        let Some(ce) = child.as_element() else {
            next_children.push(child.clone());
            continue;
        };
        let (kept, sub_lost_ref) = strip_comment_nodes_preserving_ids(ce, depth + 1);
        if sub_lost_ref {
            lost_ref = true;
        }
        match kept {
            Some(k) => {
                if !Arc::ptr_eq(&k, ce) {
                    changed = true;
                }
                next_children.push(OoxmlNode::Element(k));
            }
            None => {
                changed = true;
            }
        }
    }

    if !changed {
        return (Some(Arc::clone(elem)), false);
    }
    let is_run = elem.kind == NodeKind::Run || elem.is_wml("r");
    let has_run_payload = next_children.iter().any(|n| match n {
        OoxmlNode::Text(_) => true,
        OoxmlNode::Element(e) => !(e.kind == NodeKind::RunProperties || e.is_wml("rPr")),
    });
    if lost_ref && is_run && !has_run_payload {
        return (None, false);
    }
    (Some(elem.with_children(next_children)), false)
}

pub(super) fn find_comments_ext_part_ids(pkg: &OoxmlPackage) -> Vec<PartId> {
    pkg.parts()
        .iter()
        .filter(|(pid, part)| {
            let key = part_name_key(pid.as_str());
            key == "word/comments.xml"
                || key == "word/commentsextended.xml"
                || part.root.kind == NodeKind::Comments
                || (part.root.namespace == XmlNamespace::W15
                    && part.root.local_name.as_ref() == "commentsEx")
                || part.content_type == CONTENT_TYPE_COMMENTS
                || part.content_type == CONTENT_TYPE_COMMENTS_EXTENDED
        })
        .map(|(pid, _)| pid.clone())
        .collect()
}

pub(super) fn strip_comment_markup_from_pkg(pkg: &mut OoxmlPackage) -> Result<(), ReviewError> {
    let story_ids: Vec<PartId> = pkg
        .parts()
        .values()
        .filter(|p| is_story_xml_part(p))
        .map(|p| p.part_id.clone())
        .collect();
    for pid in story_ids {
        let Some(part) = pkg.part(&pid).cloned() else {
            continue;
        };
        let (Some(next_root), _) = strip_comment_nodes_preserving_ids(&part.root, 0) else {
            continue;
        };
        if !Arc::ptr_eq(&next_root, &part.root) {
            ensure_part(
                pkg,
                OoxmlPart {
                    part_id: part.part_id,
                    content_type: part.content_type,
                    root: next_root,
                },
            )?;
        }
    }
    for c_pid in find_comments_ext_part_ids(pkg) {
        let _ = remove_part(pkg, &c_pid);
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// 3-way body, header/footer, and notes story coordination
// ---------------------------------------------------------------------------

pub(super) fn merge_body_part(ctx: &mut MergeContext) -> Result<(), ReviewError> {
    let base_id = ctx.out_pkg.main_part_id().clone();
    let ours_id = ctx.ours.rev_flat.main_part_id().clone();
    let theirs_id = ctx.theirs.rev_flat.main_part_id().clone();

    let base_part = ctx.out_pkg.main_part().clone();
    let ours_part = ctx.ours.rev_flat.main_part().clone();
    let theirs_part = ctx.theirs.rev_flat.main_part().clone();

    let Some(base_body) = find_body_elem(&base_part.root) else {
        return Ok(());
    };
    let Some(ours_body) = find_body_elem(&ours_part.root) else {
        return Ok(());
    };
    let Some(theirs_body) = find_body_elem(&theirs_part.root) else {
        return Ok(());
    };

    let builder = WmlCtx::for_part(&base_part);
    let mut alloc = NodeIdAllocator::new();
    let (base_blocks, base_sect_pr) = split_story_blocks(&base_body);
    let (ours_blocks, ours_sect_pr) = split_story_blocks(&ours_body);
    let (theirs_blocks, theirs_sect_pr) = split_story_blocks(&theirs_body);

    let story = MergeStoryParts {
        out_part: &base_id,
        ours_part: &ours_id,
        theirs_part: &theirs_id,
        builder: &builder,
    };
    let mut new_body_children = merge_block_slices(
        ctx,
        &base_blocks,
        &ours_blocks,
        &theirs_blocks,
        story,
        &mut alloc,
    )?;
    if let Some(sp) = merge_body_sect_pr(
        ctx,
        base_sect_pr.as_ref(),
        ours_sect_pr.as_ref(),
        theirs_sect_pr.as_ref(),
        story,
        &mut alloc,
    )? {
        new_body_children.push(OoxmlNode::Element(sp));
    }

    let new_body = builder.elem(
        alloc.alloc(),
        NodeKind::Body,
        "body",
        Vec::new(),
        new_body_children,
    );
    let merged_root_base = merge_root_bindings(
        &merge_root_bindings(&base_part.root, &ours_part.root),
        &theirs_part.root,
    );
    let mut root_children = Vec::new();
    for child in &base_part.root.children {
        if let Some(ce) = child.as_element()
            && (ce.kind == NodeKind::Body || ce.is_wml("body"))
        {
            root_children.push(OoxmlNode::Element(Arc::clone(&new_body)));
        } else if let Some(ce) = child.as_element() {
            root_children.push(OoxmlNode::Element(clone_fresh_ids(ce, &mut alloc)));
        }
    }
    let updated_root = Arc::new(OoxmlElement {
        id: alloc.alloc(),
        children: root_children.into_boxed_slice(),
        ..merged_root_base
    });
    ensure_part(
        &mut ctx.out_pkg,
        OoxmlPart {
            part_id: base_part.part_id,
            content_type: base_part.content_type,
            root: updated_root,
        },
    )?;
    Ok(())
}

pub(super) fn find_body_elem(root: &OoxmlElement) -> Option<Arc<OoxmlElement>> {
    root.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.kind == NodeKind::Body || e.is_wml("body"))
        .cloned()
}

pub(super) fn merge_body_sect_pr(
    ctx: &mut MergeContext,
    base_sp: Option<&Arc<OoxmlElement>>,
    ours_sp: Option<&Arc<OoxmlElement>>,
    theirs_sp: Option<&Arc<OoxmlElement>>,
    story: MergeStoryParts<'_>,
    alloc: &mut NodeIdAllocator,
) -> Result<Option<Arc<OoxmlElement>>, ReviewError> {
    let base_sig = base_sp.map(|s| sect_pr_signature(s, &ctx.out_pkg, story.out_part, None));
    let ours_sig = ours_sp.map(|s| {
        sect_pr_signature(
            s,
            &ctx.ours.rev_flat,
            story.ours_part,
            Some(&ctx.ours.matched_hf_rev_to_out),
        )
    });
    let theirs_sig = theirs_sp.map(|s| {
        sect_pr_signature(
            s,
            &ctx.theirs.rev_flat,
            story.theirs_part,
            Some(&ctx.theirs.matched_hf_rev_to_out),
        )
    });

    let ours_changed = ours_sig != base_sig;
    let theirs_changed = theirs_sig != base_sig;
    if !ours_changed && !theirs_changed {
        return Ok(base_sp.map(|sp| strip_rsid_attrs(sp, alloc)));
    }
    if !theirs_changed || (ours_changed && ours_sig == theirs_sig) {
        return run_side_sect_pr(ctx, EditSide::Ours, base_sp, ours_sp, story, alloc);
    }
    if !ours_changed {
        return run_side_sect_pr(ctx, EditSide::Theirs, base_sp, theirs_sp, story, alloc);
    }

    ctx.stats.conflict_count += 1;
    match ctx.opts.conflict_policy {
        MergeConflictPolicy::PreferTheirs => {
            run_side_sect_pr(ctx, EditSide::Theirs, base_sp, theirs_sp, story, alloc)
        }
        MergeConflictPolicy::PreferOurs => {
            run_side_sect_pr(ctx, EditSide::Ours, base_sp, ours_sp, story, alloc)
        }
        MergeConflictPolicy::KeepBothAsTracked => {
            if let Some(pid) = ctx.fallback_first_para.get(story.out_part).copied() {
                ctx.record_conflict_comment(story.out_part, pid, 0, 0);
            }
            run_side_sect_pr(ctx, EditSide::Ours, base_sp, ours_sp, story, alloc)
        }
    }
}

pub(super) fn run_side_sect_pr(
    ctx: &mut MergeContext,
    side: EditSide,
    base_sp: Option<&Arc<OoxmlElement>>,
    side_sp: Option<&Arc<OoxmlElement>>,
    story: MergeStoryParts<'_>,
    alloc: &mut NodeIdAllocator,
) -> Result<Option<Arc<OoxmlElement>>, ReviewError> {
    let rev_part = match side {
        EditSide::Ours => story.ours_part,
        EditSide::Theirs => story.theirs_part,
    };
    let emit_ctx = EmitParaRunCtx {
        builder: story.builder,
        orig_part: story.out_part,
        rev_part,
    };
    ctx.run_side_emit(side, |sctx| {
        build_body_sect_pr(base_sp, side_sp, &emit_ctx, sctx, alloc)
    })
}
