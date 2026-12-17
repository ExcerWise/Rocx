use super::{
    BTreeSet, BibliographyStore, CaretPosition, CitationStyle, CommandError, DocumentLayout,
    DocumentSelection, EditorSession, FieldKind, FieldScanEnv, HeaderFooterKind, HeaderFooterType,
    IndexSpec, LifecycleOp, NodeId, NodeKind, NoteKind, OoxmlElement, OoxmlPackage,
    ParaFieldScanner, PartIndex, PartUpdateTarget, SectionPageSetupSpec, StoreRejection,
    StoryScope, TransactionOptions, TreeDocOp, Value, WatermarkSpec,
    build_alphabetical_index_entries, collect_bibliography_sdt_ops, collect_index_sdt_ops,
    collect_toc_sdt_ops, ensure_selection_editable, find_element_in_part,
    format_bibliography_entries_from_store, format_index_paragraphs, format_inline_citation,
    is_table_formula_updatable, json, obj_or_empty, opt_bool, opt_i32, opt_str, opt_usize,
    parse_field_instruction, probe_image_natural_size_pt, read_bibliography_from_package,
    read_image_payload, read_section_hf_state, reject_unknown_keys, req_str,
    section_anchor_paragraph, story_part_and_id, table_has_formula_field, validate_hex_rgb,
};

pub(super) fn format_index_summary(layout: &DocumentLayout) -> Option<String> {
    if layout.index_entries.is_empty() {
        return None;
    }
    let spec = IndexSpec::default();
    let groups = build_alphabetical_index_entries(&layout.index_entries, &spec, &layout.bookmarks);
    let paras = format_index_paragraphs(&groups, &spec);
    if paras.is_empty() {
        return None;
    }
    let parts: Vec<&str> = paras.iter().map(|p| p.text.as_str()).collect();
    Some(parts.join("; "))
}

pub(super) fn append_text_children(el: &OoxmlElement, out: &mut String) {
    for ch in &el.children {
        if let Some(t) = ch.as_text() {
            out.push_str(&t.value);
        }
    }
}

pub(super) fn collect_part_field_update_ops(
    env: &FieldScanEnv<'_>,
    covered_sdts: &BTreeSet<NodeId>,
    ops: &mut Vec<TreeDocOp>,
) {
    let mut stack = vec![&env.target.part.root];
    while let Some(el) = stack.pop() {
        if (el.kind == NodeKind::ContentControl || el.is_wml("sdt"))
            && covered_sdts.contains(&el.id)
        {
            continue;
        }
        if el.kind == NodeKind::Paragraph {
            let mut scanner = ParaFieldScanner::default();
            scanner.step(el, env, ops);
            continue;
        }
        for ch in el.children.iter().rev() {
            if let Some(ce) = ch.as_element() {
                stack.push(ce);
            }
        }
    }
}

pub(super) fn resolve_special_or_settled_field(
    field_id: NodeId,
    instr: &str,
    env: &FieldScanEnv<'_>,
) -> Option<String> {
    if let Some(val) = env.settled_fields.get(&field_id) {
        return Some(val.clone());
    }
    let upper = instr.trim_start().to_ascii_uppercase();
    if upper.starts_with("INDEX") {
        return env.index_summary.map(ToOwned::to_owned);
    }
    if upper.starts_with("BIBLIOGRAPHY") && !env.bibliography.sources.is_empty() {
        let entries = format_bibliography_entries_from_store(env.bibliography, env.cited_tags);
        if !entries.is_empty() {
            return Some(entries.join("; "));
        }
    }
    if let FieldKind::Citation {
        tag,
        pages,
        suppress_author,
        suppress_year,
        suppress_title,
    } = parse_field_instruction(instr)
        && let Some(source) = env.bibliography.sources.get(&tag)
    {
        let ieee_index = (env.bibliography.selected_style == CitationStyle::Ieee).then(|| {
            env.cited_tags
                .iter()
                .filter(|t| env.bibliography.sources.contains_key(t.as_str()))
                .position(|t| t == &tag)
                .map_or(1, |idx| idx + 1)
        });
        return Some(format_inline_citation(
            source,
            env.bibliography.selected_style,
            ieee_index,
            pages.as_deref(),
            suppress_author,
            suppress_year,
            suppress_title,
        ));
    }
    None
}

pub(super) fn story_scope_list_for_update_all(pkg: &OoxmlPackage) -> Vec<StoryScope> {
    let mut scopes = vec![StoryScope::Body];
    let main_id = pkg.main_part_id();
    for rel in pkg.relationships().for_owner(Some(main_id)) {
        let rt = rel.rel_type.as_str();
        if rt == rocx_store::REL_TYPE_HEADER || rt == rocx_store::REL_TYPE_FOOTER {
            scopes.push(StoryScope::HeaderFooter {
                rel_id: rel.id.clone(),
            });
        } else if rt == rocx_store::REL_TYPE_FOOTNOTES {
            scopes.push(StoryScope::NotesPart {
                note_kind: NoteKind::Footnote,
            });
        } else if rt == rocx_store::REL_TYPE_ENDNOTES {
            scopes.push(StoryScope::NotesPart {
                note_kind: NoteKind::Endnote,
            });
        }
    }
    scopes
}

pub(super) fn exec_fields_update_all(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &[])?;
    ensure_selection_editable(session)?;

    let (any_changed, updated_count) = refresh_all_fields_in_session(session)?;
    Ok((
        any_changed,
        json!({
            "updatedCount": updated_count,
        }),
    ))
}

pub(super) fn collect_body_field_ops(
    target: &PartUpdateTarget<'_>,
    layout: &DocumentLayout,
    bibliography: &BibliographyStore,
    ops: &mut Vec<TreeDocOp>,
    covered_sdts: &mut BTreeSet<NodeId>,
) {
    for &tbl_id in target.index.tables() {
        if let Some(tbl) = find_element_in_part(target.part, tbl_id)
            && table_has_formula_field(tbl)
            && is_table_formula_updatable(target.pkg, target.part_id, target.index, tbl_id)
        {
            ops.push(TreeDocOp::RefreshTableFormulas { table_id: tbl_id });
        }
    }
    collect_toc_sdt_ops(target, layout, ops, covered_sdts);
    collect_index_sdt_ops(target, layout, ops, covered_sdts);
    collect_bibliography_sdt_ops(target, bibliography, &layout.cited_tags, ops, covered_sdts);
}

pub(super) fn commit_per_story_field_ops(
    session: &mut EditorSession,
    per_story_ops: Vec<(StoryScope, Vec<TreeDocOp>)>,
) -> Result<(bool, usize), CommandError> {
    if per_story_ops.is_empty() {
        return Ok((false, 0));
    }
    if per_story_ops.len() == 1 {
        if let Some((scope, ops)) = per_story_ops.into_iter().next() {
            let count = ops.len();
            let change = session.transact_story(scope, ops, TransactionOptions::interactive())?;
            let changed =
                change.from_revision != change.to_revision || !change.touched_parts.is_empty();
            return Ok((changed, count));
        }
        return Ok((false, 0));
    }
    let active_story = session.selection().story().clone();
    let sel_before = session.final_selection_mark();
    session.with_atomic_package_undo(active_story, Some(sel_before), |store| {
        let mut updated_count = 0usize;
        let mut any_changed = false;
        for (scope, ops) in per_story_ops {
            updated_count += ops.len();
            let change =
                store.transact_story(scope, ops, TransactionOptions::with_history(false))?;
            if change.from_revision != change.to_revision || !change.touched_parts.is_empty() {
                any_changed = true;
            }
        }
        Ok(((any_changed, updated_count), Some(sel_before)))
    })
}

pub(super) fn refresh_all_fields_in_session(
    session: &mut EditorSession,
) -> Result<(bool, usize), CommandError> {
    let (layout, settled_fields) = session.collect_settled_field_values()?;
    let index_summary = format_index_summary(&layout);
    let bibliography = read_bibliography_from_package(session.package());
    let pkg = session.package();

    let mut per_story_ops: Vec<(StoryScope, Vec<TreeDocOp>)> = Vec::new();
    let scopes = story_scope_list_for_update_all(pkg);

    for scope in scopes {
        let Some((part_id, part)) = story_part_and_id(pkg, &scope) else {
            continue;
        };
        let owned_idx;
        let index = if matches!(scope, StoryScope::Body) {
            session.store().body().index()
        } else if let Some(open_story) = session.store().open_story(&scope) {
            open_story.index()
        } else {
            owned_idx = PartIndex::build(part);
            &owned_idx
        };
        let target = PartUpdateTarget {
            pkg,
            part_id: &part_id,
            part,
            index,
        };
        let mut ops = Vec::new();
        let mut covered_sdts = BTreeSet::new();
        if matches!(scope, StoryScope::Body) {
            collect_body_field_ops(&target, &layout, &bibliography, &mut ops, &mut covered_sdts);
        }
        let env = FieldScanEnv {
            target: &target,
            settled_fields: &settled_fields,
            index_summary: index_summary.as_deref(),
            bibliography: &bibliography,
            cited_tags: &layout.cited_tags,
        };
        collect_part_field_update_ops(&env, &covered_sdts, &mut ops);
        if matches!(scope, StoryScope::Body) && session.is_master_expanded() {
            ops.retain(|op| {
                let target_id = match op {
                    TreeDocOp::SetFieldResult { field_start_id, .. } => Some(*field_start_id),
                    TreeDocOp::ReplaceTocResult { toc_id, .. } => Some(*toc_id),
                    TreeDocOp::ReplaceIndexResult { index_id, .. } => Some(*index_id),
                    TreeDocOp::ReplaceBibliographyResult {
                        bibliography_id, ..
                    } => Some(*bibliography_id),
                    _ => None,
                };
                !target_id
                    .is_some_and(|id| session.owning_subdoc_for_node(id).is_some_and(|e| e.locked))
            });
        }
        if !ops.is_empty() {
            per_story_ops.push((scope, ops));
        }
    }

    commit_per_story_field_ops(session, per_story_ops)
}

pub(super) fn exec_insert_watermark(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let section_index = opt_usize(map, "sectionIndex")?;
    let kind = opt_str(map, "spec")?
        .or(opt_str(map, "kind")?)
        .unwrap_or("text");
    let spec = match kind {
        "none" => WatermarkSpec::None,
        "text" => {
            let text = req_str(map, "text")?.to_owned();
            let font_family = opt_str(map, "fontFamily")?.map(ToOwned::to_owned);
            let color_hex = match opt_str(map, "colorHex")? {
                None => None,
                Some(raw) => Some(validate_hex_rgb(raw)?),
            };
            WatermarkSpec::Text {
                text,
                font_family,
                color_hex,
                diagonal: opt_bool(map, "diagonal")?.unwrap_or(true),
                semitransparent: opt_bool(map, "semitransparent")?.unwrap_or(true),
            }
        }
        "picture" => {
            let (bytes, inferred_mime) = read_image_payload(session, map)?;
            let content_type = opt_str(map, "contentType")?
                .map(ToOwned::to_owned)
                .or(inferred_mime)
                .unwrap_or_else(|| "image/png".to_owned());
            let scale_pct =
                validate_picture_watermark_payload(&bytes, &content_type, map.get("scalePct"))?;
            WatermarkSpec::Picture {
                image_bytes: bytes,
                content_type,
                washout: opt_bool(map, "washout")?.unwrap_or(true),
                scale_pct,
            }
        }
        other => {
            return Err(CommandError::BadRequest(format!(
                "unsupported watermark spec `{other}`"
            )));
        }
    };
    session.apply_lifecycle_op(
        &LifecycleOp::SetWatermark {
            spec,
            section_index,
        },
        TransactionOptions::interactive(),
    )?;
    Ok((true, json!({})))
}

pub(super) fn validate_picture_watermark_payload(
    bytes: &[u8],
    content_type: &str,
    raw_scale: Option<&Value>,
) -> Result<Option<u16>, CommandError> {
    if !content_type.starts_with("image/") {
        return Err(CommandError::BadRequest(format!(
            "unsupported watermark image MIME `{content_type}`"
        )));
    }
    if probe_image_natural_size_pt(bytes, Some(content_type)).is_none() {
        return Err(CommandError::BadRequest(
            "invalid or unsupported watermark image payload".to_owned(),
        ));
    }
    match raw_scale {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) if s.eq_ignore_ascii_case("auto") => Ok(None),
        Some(Value::Number(n)) => {
            let Some(pct) = n.as_f64() else {
                return Err(CommandError::BadRequest(
                    "`scalePct` must be `auto` or 10..=500".to_owned(),
                ));
            };
            if !pct.is_finite() || !(10.0..=500.0).contains(&pct) {
                return Err(CommandError::BadRequest(
                    "`scalePct` must be `auto` or 10..=500".to_owned(),
                ));
            }
            Ok(Some(pct.round() as u16))
        }
        Some(_) => Err(CommandError::BadRequest(
            "`scalePct` must be `auto` or 10..=500".to_owned(),
        )),
    }
}

pub(super) fn exec_design_page_color(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let color_hex = match map.get("color") {
        None | Some(Value::Null) => None,
        Some(_) => {
            let raw = req_str(map, "color")?;
            if raw.eq_ignore_ascii_case("clear") || raw.eq_ignore_ascii_case("none") {
                None
            } else {
                Some(validate_hex_rgb(raw)?)
            }
        }
    };
    session.apply_lifecycle_op(
        &LifecycleOp::SetPageBackground { color_hex },
        TransactionOptions::interactive(),
    )?;
    Ok((true, json!({})))
}

pub(super) fn hf_kind_str(kind: HeaderFooterKind) -> &'static str {
    match kind {
        HeaderFooterKind::Header => "header",
        HeaderFooterKind::Footer => "footer",
    }
}

pub(super) fn parse_hf_kind(raw: &str) -> Result<HeaderFooterKind, CommandError> {
    match raw {
        "header" => Ok(HeaderFooterKind::Header),
        "footer" => Ok(HeaderFooterKind::Footer),
        other => Err(CommandError::BadRequest(format!(
            "unsupported header/footer kind `{other}`"
        ))),
    }
}

pub(super) fn parse_hf_type(raw: &str) -> Result<HeaderFooterType, CommandError> {
    match raw {
        "default" => Ok(HeaderFooterType::Default),
        "first" => Ok(HeaderFooterType::First),
        "even" => Ok(HeaderFooterType::Even),
        other => Err(CommandError::BadRequest(format!(
            "unsupported header/footer type `{other}`"
        ))),
    }
}

pub(super) fn find_hf_slot_by_rel_id(
    pkg: &rocx_store::OoxmlPackage,
    rel_id: &str,
) -> Option<(usize, HeaderFooterKind, HeaderFooterType)> {
    let sec_count = read_section_hf_state(pkg, 0).section_count;
    let pairs = [
        (HeaderFooterKind::Header, HeaderFooterType::Default),
        (HeaderFooterKind::Header, HeaderFooterType::First),
        (HeaderFooterKind::Header, HeaderFooterType::Even),
        (HeaderFooterKind::Footer, HeaderFooterType::Default),
        (HeaderFooterKind::Footer, HeaderFooterType::First),
        (HeaderFooterKind::Footer, HeaderFooterType::Even),
    ];
    for own_only in [true, false] {
        for sec_idx in 0..sec_count {
            let summary = read_section_hf_state(pkg, sec_idx);
            for (kind, hf_type) in pairs {
                let slot = summary.slot(kind, hf_type);
                if (!own_only || slot.has_own_part) && slot.rel_id.as_deref() == Some(rel_id) {
                    return Some((sec_idx, kind, hf_type));
                }
            }
        }
    }
    None
}

/// Returns the active zero-based section index for Header/Footer operations.
#[must_use]
pub fn active_header_footer_section_index(session: &EditorSession) -> usize {
    active_hf_section_and_slot(session).0
}

pub(crate) fn active_hf_section_and_slot(
    session: &EditorSession,
) -> (usize, Option<(HeaderFooterKind, HeaderFooterType, String)>) {
    if let StoryScope::HeaderFooter { rel_id } = session.selection().story() {
        if let Some((sec_idx, kind, hf_type)) = session.active_hf_context() {
            let summary = read_section_hf_state(session.package(), sec_idx);
            if sec_idx < summary.section_count
                && summary.slot(kind, hf_type).rel_id.as_deref() == Some(rel_id.as_str())
            {
                return (sec_idx, Some((kind, hf_type, rel_id.clone())));
            }
        }
        if let Some((sec_idx, kind, hf_type)) = find_hf_slot_by_rel_id(session.package(), rel_id) {
            return (sec_idx, Some((kind, hf_type, rel_id.clone())));
        }
        return (0, None);
    }
    let anchor = matches!(session.selection().story(), StoryScope::Body)
        .then(|| session.ordered_selection().start.paragraph_id);
    let (sec_idx, _) =
        super::super::styles::resolve_section_index_and_elem(session.package().main_part(), anchor);
    (sec_idx, None)
}

pub(super) fn enter_hf_slot(
    session: &mut EditorSession,
    section_index: usize,
    kind: HeaderFooterKind,
    hf_type: HeaderFooterType,
    create_if_missing: bool,
) -> Result<(bool, Value), CommandError> {
    let summary = read_section_hf_state(session.package(), section_index);
    if section_index >= summary.section_count {
        return Err(CommandError::Rejected(StoreRejection::OutOfBounds));
    }
    let existing_rid = summary.slot(kind, hf_type).rel_id.clone();
    let rel_id = match existing_rid {
        Some(rid) => rid,
        None if create_if_missing => {
            session.apply_lifecycle_op(
                &LifecycleOp::CreateHeaderFooter {
                    section_index,
                    kind,
                    hf_type,
                },
                TransactionOptions::interactive(),
            )?;
            read_section_hf_state(session.package(), section_index)
                .slot(kind, hf_type)
                .rel_id
                .clone()
                .ok_or(CommandError::Rejected(StoreRejection::NodeNotFound))?
        }
        None => return Err(CommandError::Rejected(StoreRejection::NodeNotFound)),
    };
    session.set_story_and_collapse(StoryScope::HeaderFooter {
        rel_id: rel_id.clone(),
    })?;
    session.set_active_hf_context(Some((section_index, kind, hf_type)));
    Ok((
        true,
        json!({
            "relId": rel_id,
            "sectionIndex": section_index,
            "kind": hf_kind_str(kind),
            "type": hf_type.as_wml_str(),
        }),
    ))
}

pub(super) fn close_hf_story(session: &mut EditorSession) -> Result<(bool, Value), CommandError> {
    if !matches!(session.selection().story(), StoryScope::HeaderFooter { .. }) {
        return Ok((false, json!({})));
    }
    let (sec_idx, _) = active_hf_section_and_slot(session);
    let anchor_para = section_anchor_paragraph(session.package(), sec_idx)
        .ok()
        .flatten()
        .or_else(|| session.store().body().index().paragraphs().first().copied())
        .unwrap_or(NodeId(0));
    let main_part_id = session.package().main_part_id().clone();
    session.set_selection(DocumentSelection::collapsed(
        StoryScope::Body,
        CaretPosition {
            part_id: main_part_id,
            paragraph_id: anchor_para,
            utf16_offset: 0,
        },
    ))?;
    Ok((true, json!({})))
}

pub(super) fn exec_hf_set_distances(
    session: &mut EditorSession,
    map: &serde_json::Map<String, Value>,
    section_index: usize,
) -> Result<(bool, Value), CommandError> {
    let header_distance_twips = opt_i32(map, "headerDistanceTwips")?;
    let footer_distance_twips = opt_i32(map, "footerDistanceTwips")?;
    if header_distance_twips.is_none() && footer_distance_twips.is_none() {
        return Err(CommandError::BadRequest(
            "setDistances requires `headerDistanceTwips` and/or `footerDistanceTwips`".to_owned(),
        ));
    }
    session.transact_story(
        StoryScope::Body,
        [TreeDocOp::SetSectionPageSetup(Box::new(
            SectionPageSetupSpec {
                header_distance_twips,
                footer_distance_twips,
                section_index: Some(section_index),
                ..SectionPageSetupSpec::default()
            },
        ))],
        TransactionOptions::interactive(),
    )?;
    Ok((true, json!({})))
}

pub(super) fn exec_hf_navigate(
    session: &mut EditorSession,
    action: &str,
    map: &serde_json::Map<String, Value>,
) -> Result<(bool, Value), CommandError> {
    let (cur_sec, cur_slot) = active_hf_section_and_slot(session);
    let cur_kind = cur_slot.as_ref().map_or(HeaderFooterKind::Header, |s| s.0);
    let cur_type = cur_slot.as_ref().map_or(HeaderFooterType::Default, |s| s.1);
    let hf_type = match opt_str(map, "type")? {
        Some(raw) => parse_hf_type(raw)?,
        None => cur_type,
    };
    let create_if_missing = opt_bool(map, "createIfMissing")?.unwrap_or(true);
    match action {
        "goToHeader" | "goToFooter" => {
            let target_sec = opt_usize(map, "sectionIndex")?.unwrap_or(cur_sec);
            let target_kind = if action == "goToHeader" {
                HeaderFooterKind::Header
            } else {
                HeaderFooterKind::Footer
            };
            enter_hf_slot(session, target_sec, target_kind, hf_type, create_if_missing)
        }
        "prevSection" | "nextSection" => {
            let base_sec = opt_usize(map, "sectionIndex")?.unwrap_or(cur_sec);
            let target_kind = match opt_str(map, "kind")? {
                Some(raw) => parse_hf_kind(raw)?,
                None => cur_kind,
            };
            let count = read_section_hf_state(session.package(), 0).section_count;
            let target_sec = if action == "prevSection" {
                base_sec
                    .checked_sub(1)
                    .ok_or(CommandError::Rejected(StoreRejection::OutOfBounds))?
            } else {
                let next = base_sec + 1;
                if next >= count {
                    return Err(CommandError::Rejected(StoreRejection::OutOfBounds));
                }
                next
            };
            enter_hf_slot(session, target_sec, target_kind, hf_type, create_if_missing)
        }
        _ => Err(CommandError::BadRequest(format!(
            "unsupported headerFooter action `{action}`"
        ))),
    }
}

pub(super) fn sync_selection_after_hf_lifecycle(
    session: &mut EditorSession,
    action: &str,
    section_index: usize,
    kind: HeaderFooterKind,
    hf_type: HeaderFooterType,
) -> Result<(), CommandError> {
    let StoryScope::HeaderFooter { rel_id: cur_rid } = session.selection().story().clone() else {
        return Ok(());
    };
    if action == "delete" {
        let still_valid = session
            .package()
            .relationships()
            .find_by_id(Some(session.package().main_part_id()), &cur_rid)
            .is_some();
        if !still_valid {
            let _ = close_hf_story(session)?;
        }
        return Ok(());
    }
    if matches!(action, "linkToPrevious" | "unlinkFromPrevious") {
        let summary = read_section_hf_state(session.package(), section_index);
        if let Some(next_rid) = summary.slot(kind, hf_type).rel_id.clone() {
            session.set_story_and_collapse(StoryScope::HeaderFooter { rel_id: next_rid })?;
            session.set_active_hf_context(Some((section_index, kind, hf_type)));
        } else {
            let _ = close_hf_story(session)?;
        }
    }
    Ok(())
}

pub(super) fn exec_header_footer_state(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let (active_sec, active_slot) = active_hf_section_and_slot(session);
    let section_index = opt_usize(map, "sectionIndex")?.unwrap_or(active_sec);
    let summary = read_section_hf_state(session.package(), section_index);
    if section_index >= summary.section_count {
        return Err(CommandError::Rejected(StoreRejection::OutOfBounds));
    }
    let Value::Object(mut out) = serde_json::to_value(&summary)
        .map_err(|e| CommandError::BadRequest(format!("serialize headerFooter state: {e}")))?
    else {
        return Err(CommandError::BadRequest(
            "expected JSON object for headerFooter state".to_owned(),
        ));
    };
    out.insert(
        "inHeaderFooter".to_owned(),
        Value::Bool(active_slot.is_some()),
    );
    out.insert("activeSectionIndex".to_owned(), json!(active_sec));
    out.insert(
        "activeKind".to_owned(),
        active_slot
            .as_ref()
            .map_or(Value::Null, |(k, _, _)| json!(hf_kind_str(*k))),
    );
    out.insert(
        "activeType".to_owned(),
        active_slot
            .as_ref()
            .map_or(Value::Null, |(_, t, _)| json!(t.as_wml_str())),
    );
    out.insert(
        "activeRelId".to_owned(),
        active_slot
            .as_ref()
            .map_or(Value::Null, |(_, _, r)| json!(r)),
    );
    Ok((false, Value::Object(out)))
}

pub(super) fn exec_insert_header_footer(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let action = opt_str(map, "action")?.unwrap_or("create");
    let (active_sec, _) = active_hf_section_and_slot(session);
    let section_index = opt_usize(map, "sectionIndex")?.unwrap_or(active_sec);
    match action {
        "setOptions" => {
            session.apply_lifecycle_op(
                &LifecycleOp::SetSectionFurnitureOptions {
                    even_and_odd_headers: opt_bool(map, "evenAndOddHeaders")?,
                    different_first_page: opt_bool(map, "differentFirstPage")?,
                    section_index: opt_usize(map, "sectionIndex")?,
                },
                TransactionOptions::interactive(),
            )?;
            return Ok((true, json!({})));
        }
        "setDistances" => return exec_hf_set_distances(session, map, section_index),
        "close" => return close_hf_story(session),
        "goToHeader" | "goToFooter" | "prevSection" | "nextSection" => {
            return exec_hf_navigate(session, action, map);
        }
        _ => {}
    }
    let kind = parse_hf_kind(opt_str(map, "kind")?.unwrap_or("header"))?;
    let hf_type = parse_hf_type(opt_str(map, "type")?.unwrap_or("default"))?;
    if action == "enter" {
        let create_if_missing = opt_bool(map, "createIfMissing")?.unwrap_or(false);
        return enter_hf_slot(session, section_index, kind, hf_type, create_if_missing);
    }
    let op = match action {
        "create" => LifecycleOp::CreateHeaderFooter {
            section_index,
            kind,
            hf_type,
        },
        "delete" => LifecycleOp::DeleteHeaderFooter {
            section_index,
            kind,
            hf_type,
        },
        "linkToPrevious" => LifecycleOp::LinkToPrevious {
            section_index,
            kind,
            hf_type,
        },
        "unlinkFromPrevious" => LifecycleOp::UnlinkFromPrevious {
            section_index,
            kind,
            hf_type,
        },
        other => {
            return Err(CommandError::BadRequest(format!(
                "unsupported headerFooter action `{other}`"
            )));
        }
    };
    session.apply_lifecycle_op(&op, TransactionOptions::interactive())?;
    sync_selection_after_hf_lifecycle(session, action, section_index, kind, hf_type)?;
    Ok((true, json!({})))
}
