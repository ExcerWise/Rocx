use super::{
    BTreeSet, BibAuthor, BibSource, BibSourceType, CitationStyle, CommandError, EditorSession,
    LifecycleOp, PartUpdateTarget, StoreRejection, StoryScope, TransactionOptions, TreeDocOp,
    Value, check_target_node_editable, collect_bibliography_sdt_ops, ensure_selection_editable,
    find_element_in_part, format_bibliography_entries_from_store, is_xml_safe, json,
    localized_reason, obj_or_empty, opt_bool, opt_node_id, opt_str, opt_usize,
    read_bibliography_from_package, reject_unknown_keys, req_str, u32_to_usize,
};

pub(super) fn bib_author_to_json(author: &BibAuthor) -> Value {
    json!({
        "first": author.first,
        "middle": author.middle,
        "last": author.last,
        "corporate": author.corporate,
    })
}

pub(super) fn bib_source_to_json(source: &BibSource) -> Value {
    json!({
        "tag": source.tag,
        "sourceType": source.source_type.as_ooxml_str(),
        "title": source.title,
        "authors": source.authors.iter().map(bib_author_to_json).collect::<Vec<_>>(),
        "year": source.year,
        "publisher": source.publisher,
        "city": source.city,
        "journalName": source.journal_name,
        "volume": source.volume,
        "issue": source.issue,
        "pages": source.pages,
        "url": source.url,
        "doi": source.doi,
        "accessDate": source.access_date,
    })
}

pub(super) fn parse_bib_author(val: &Value) -> Result<BibAuthor, CommandError> {
    let obj = val.as_object().ok_or_else(|| {
        CommandError::BadRequest("bibliography author must be an object".to_owned())
    })?;
    reject_unknown_keys(obj, &["first", "middle", "last", "corporate"])?;
    let corporate = opt_str(obj, "corporate")?
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);
    Ok(BibAuthor {
        first: opt_str(obj, "first")?.unwrap_or("").trim().to_owned(),
        middle: opt_str(obj, "middle")?.unwrap_or("").trim().to_owned(),
        last: opt_str(obj, "last")?.unwrap_or("").trim().to_owned(),
        corporate,
    })
}

pub(super) fn parse_bib_authors(val: Option<&Value>) -> Result<Vec<BibAuthor>, CommandError> {
    let Some(raw) = val else {
        return Ok(Vec::new());
    };
    let arr = raw
        .as_array()
        .ok_or_else(|| CommandError::BadRequest("`authors` must be an array".to_owned()))?;
    if arr.len() > rocx_store::MAX_BIB_AUTHORS {
        return Err(CommandError::Rejected(StoreRejection::InvalidArgs(
            format!("authors exceed maximum of {}", rocx_store::MAX_BIB_AUTHORS),
        )));
    }
    arr.iter().map(parse_bib_author).collect()
}

pub(super) fn parse_bib_source(
    map: &serde_json::Map<String, Value>,
) -> Result<BibSource, CommandError> {
    let tag = req_str(map, "tag")?.trim().to_owned();
    let source_type = match opt_str(map, "sourceType")? {
        None => BibSourceType::Book,
        Some(raw) => BibSourceType::from_ooxml_str(raw).ok_or_else(|| {
            CommandError::BadRequest(format!("unsupported bibliography sourceType `{raw}`"))
        })?,
    };
    let authors = parse_bib_authors(map.get("authors"))?;
    let source = BibSource {
        tag,
        source_type,
        title: opt_str(map, "title")?.unwrap_or("").to_owned(),
        authors,
        year: opt_str(map, "year")?.unwrap_or("").to_owned(),
        publisher: opt_str(map, "publisher")?.unwrap_or("").to_owned(),
        city: opt_str(map, "city")?.unwrap_or("").to_owned(),
        journal_name: opt_str(map, "journalName")?.unwrap_or("").to_owned(),
        volume: opt_str(map, "volume")?.unwrap_or("").to_owned(),
        issue: opt_str(map, "issue")?.unwrap_or("").to_owned(),
        pages: opt_str(map, "pages")?.unwrap_or("").to_owned(),
        url: opt_str(map, "url")?.unwrap_or("").to_owned(),
        doi: opt_str(map, "doi")?.unwrap_or("").to_owned(),
        access_date: opt_str(map, "accessDate")?.unwrap_or("").to_owned(),
    };
    source.validate()?;
    Ok(source)
}

pub(super) fn exec_bibliography_list_sources(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &[])?;
    let bib = read_bibliography_from_package(session.package());
    let sources: Vec<Value> = bib.sources.values().map(bib_source_to_json).collect();
    Ok((
        false,
        json!({
            "selectedStyle": bib.selected_style.as_id_str(),
            "sources": sources,
        }),
    ))
}

pub(super) fn exec_bibliography_upsert_source(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(
        map,
        &[
            "tag",
            "sourceType",
            "title",
            "authors",
            "year",
            "publisher",
            "city",
            "journalName",
            "volume",
            "issue",
            "pages",
            "url",
            "doi",
            "accessDate",
        ],
    )?;
    let source = parse_bib_source(map)?;
    let tag = source.tag.clone();
    session.apply_lifecycle_op(
        &LifecycleOp::UpsertBibSource { source },
        TransactionOptions::interactive(),
    )?;
    Ok((true, json!({ "tag": tag })))
}

pub(super) fn exec_bibliography_delete_source(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &["tag"])?;
    let tag = req_str(map, "tag")?.trim().to_owned();
    session.apply_lifecycle_op(
        &LifecycleOp::DeleteBibSource { tag: tag.clone() },
        TransactionOptions::interactive(),
    )?;
    Ok((true, json!({ "deletedTag": tag })))
}

pub(super) fn exec_bibliography_set_style(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &["style"])?;
    let raw = req_str(map, "style")?;
    let style = CitationStyle::from_id_str(raw)
        .ok_or_else(|| CommandError::BadRequest(format!("unsupported citation style `{raw}`")))?;
    session.apply_lifecycle_op(
        &LifecycleOp::SetCitationStyle { style },
        TransactionOptions::interactive(),
    )?;
    Ok((true, json!({ "selectedStyle": style.as_id_str() })))
}

pub(super) fn exec_bibliography_insert_citation(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(
        map,
        &[
            "paragraphId",
            "offset",
            "tag",
            "pages",
            "suppressAuthor",
            "suppressYear",
            "suppressTitle",
        ],
    )?;
    ensure_selection_editable(session)?;
    let story = session.selection().story().clone();
    let ordered = session.ordered_selection();
    let paragraph_id = opt_node_id(map, "paragraphId")?.unwrap_or(ordered.start.paragraph_id);
    let offset =
        opt_usize(map, "offset")?.unwrap_or_else(|| u32_to_usize(ordered.start.utf16_offset));
    check_target_node_editable(session, &story, paragraph_id)?;

    let tag = req_str(map, "tag")?.trim().to_owned();
    let bib = read_bibliography_from_package(session.package());
    if !bib.sources.contains_key(&tag) {
        return Err(CommandError::Rejected(StoreRejection::InvalidArgs(
            format!("unknown bibliography source tag `{tag}`"),
        )));
    }
    let pages = opt_str(map, "pages")?
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);
    if let Some(ref p) = pages
        && (!is_xml_safe(p) || p.len() > rocx_store::MAX_BIB_FIELD_LEN)
    {
        return Err(CommandError::Rejected(StoreRejection::InvalidArgs(
            "invalid citation pages".to_owned(),
        )));
    }
    let suppress_author = opt_bool(map, "suppressAuthor")?.unwrap_or(false);
    let suppress_year = opt_bool(map, "suppressYear")?.unwrap_or(false);
    let suppress_title = opt_bool(map, "suppressTitle")?.unwrap_or(false);

    session.transact_story(
        story,
        [TreeDocOp::InsertCitation {
            paragraph_id,
            offset,
            tag: tag.clone(),
            pages,
            suppress_author,
            suppress_year,
            suppress_title,
        }],
        TransactionOptions::interactive(),
    )?;
    Ok((
        true,
        json!({
            "paragraphId": paragraph_id.0,
            "offset": offset,
            "tag": tag,
        }),
    ))
}

pub(super) fn exec_bibliography_insert_bibliography(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &["insertAfterParagraphId", "title"])?;
    ensure_selection_editable(session)?;
    if !matches!(session.selection().story(), StoryScope::Body) {
        return Err(CommandError::Rejected(StoreRejection::InvalidOperation(
            localized_reason(session, "disabledReason.bodyOnlyToc"),
        )));
    }
    let insert_after_paragraph_id = if map.contains_key("insertAfterParagraphId") {
        opt_node_id(map, "insertAfterParagraphId")?
    } else {
        Some(session.ordered_selection().start.paragraph_id)
    };
    if let Some(pid) = insert_after_paragraph_id {
        check_target_node_editable(session, &StoryScope::Body, pid)?;
    }

    let title = opt_str(map, "title")?.unwrap_or("Bibliography").to_owned();
    if !is_xml_safe(&title) || title.len() > rocx_store::MAX_BIB_FIELD_LEN {
        return Err(CommandError::Rejected(StoreRejection::InvalidArgs(
            "invalid bibliography title".to_owned(),
        )));
    }
    let layout = session.ensure_print_layout_arc()?;
    let bib = read_bibliography_from_package(session.package());
    let entries = format_bibliography_entries_from_store(&bib, &layout.cited_tags);

    let change = session.transact_story(
        StoryScope::Body,
        [TreeDocOp::InsertBibliography {
            insert_after_paragraph_id,
            title,
            entries,
        }],
        TransactionOptions::interactive(),
    )?;
    let bib_id = change.created_nodes.iter().copied().find(|&id| {
        find_element_in_part(session.package().main_part(), id).is_some_and(|e| e.is_wml("sdt"))
    });
    Ok((true, json!({ "bibliographyId": bib_id.map(|id| id.0) })))
}

pub(super) fn exec_bibliography_update_bibliography(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &["bibliographyId"])?;
    ensure_selection_editable(session)?;
    let target_id = opt_node_id(map, "bibliographyId")?;

    let layout = session.ensure_print_layout_arc()?;
    let bib = read_bibliography_from_package(session.package());
    let mut ops = Vec::new();
    if let Some(bibliography_id) = target_id {
        let entries = format_bibliography_entries_from_store(&bib, &layout.cited_tags);
        ops.push(TreeDocOp::ReplaceBibliographyResult {
            bibliography_id,
            entries,
        });
    } else {
        let mut covered = BTreeSet::new();
        let pkg = session.package();
        let target = PartUpdateTarget {
            pkg,
            part_id: pkg.main_part_id(),
            part: pkg.main_part(),
            index: session.store().body().index(),
        };
        collect_bibliography_sdt_ops(&target, &bib, &layout.cited_tags, &mut ops, &mut covered);
    }

    if ops.is_empty() {
        return Ok((false, json!({ "updatedCount": 0 })));
    }
    let updated_count = ops.len();
    session.transact_story(StoryScope::Body, ops, TransactionOptions::interactive())?;
    Ok((true, json!({ "updatedCount": updated_count })))
}
