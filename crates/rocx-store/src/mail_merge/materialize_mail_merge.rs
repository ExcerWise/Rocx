use super::{
    AddressBlockArgs, Arc, BTreeMap, BatchEvalRuntime, BatchRecordCtx, GreetingLineArgs,
    InstrPiece, MAX_MAIL_MERGE_ROWS, MAX_MAIL_MERGE_XML_DEPTH, MAX_MATERIALIZED_BODY_BLOCKS,
    MailMergeBatchOptions, MailMergeDataset, MailMergeError, MailMergeFieldMapData,
    MailMergeRecordArtifact, MailMergeSeparateDocxResult, MailMergeSingleDocxResult,
    MaterializedRecordOutcome, NodeIdAllocator, NodeKind, OoxmlElement, OoxmlNode, OoxmlPackage,
    OoxmlPart, OoxmlText, PartId, REL_TYPE_FOOTER, REL_TYPE_HEADER, RawXmlElement, RawXmlNode,
    TargetMode, WarningCollector, WmlBuilder, append_materialized_runs, build_ooxml_part,
    build_section_break_paragraph, clone_elem_fresh, clone_node_fresh_and_remap,
    clone_section_hf_parts_if_needed, collect_element_text, ensure_part,
    evaluate_batch_field_instr, evaluate_conditional_with_nested, extract_run_rpr,
    find_first_run_rpr, find_fld_char_type, find_matching_fld_end, is_mail_merge_field_instr,
    is_mail_merge_keyword, max_bookmark_id_in_part, read_mail_merge_settings,
    replace_body_children, resolve_instr_pieces, resolve_merge_field_in_record,
    run_has_fld_char_begin, span_contains_mail_merge_field, split_body_blocks_and_sect_pr,
    validate_package_invariants, wml_attr_val, write_mail_merge_settings,
};

pub(super) fn lookup_mapped_column<'a>(
    field_map: &'a [MailMergeFieldMapData],
    canonical: &str,
) -> Option<&'a str> {
    field_map
        .iter()
        .find(|fm| {
            fm.canonical_name
                .as_deref()
                .is_some_and(|c| c.eq_ignore_ascii_case(canonical))
        })
        .and_then(|fm| fm.mapped_name.as_deref())
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

pub(super) fn lookup_record_column<'a>(
    record: &'a BTreeMap<String, String>,
    name: &str,
) -> Option<&'a str> {
    if let Some(v) = record.get(name) {
        return Some(v.as_str());
    }
    record
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(name))
        .map(|(_, v)| v.as_str())
}

pub(super) fn compact_ascii_alnum(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

/// Applies `\b` (before) and `\f` (after) affixes ONLY when `value` is non-empty.
///
/// When `vertical_formatting` (`\v`) is `false`, line breaks inside `value` are collapsed to spaces.
#[must_use]
pub fn format_merge_field_with_affixes(
    value: &str,
    before: Option<&str>,
    after: Option<&str>,
    vertical_formatting: bool,
) -> String {
    let normalized = if vertical_formatting {
        value.replace("\r\n", "\n").replace('\r', "\n")
    } else {
        value.replace("\r\n", " ").replace(['\r', '\n'], " ")
    };
    if normalized.is_empty() {
        return String::new();
    }
    let mut out = String::new();
    if let Some(b) = before {
        out.push_str(b);
    }
    out.push_str(&normalized);
    if let Some(a) = after {
        out.push_str(a);
    }
    out
}

pub(super) fn resolve_canonical_part(
    record: &BTreeMap<String, String>,
    field_map: &[MailMergeFieldMapData],
    canonical: &str,
) -> String {
    resolve_merge_field_in_record(record, field_map, canonical, true)
        .unwrap_or_default()
        .trim()
        .to_owned()
}

pub(super) fn render_placeholder_template(
    template: &str,
    record: &BTreeMap<String, String>,
    field_map: &[MailMergeFieldMapData],
) -> String {
    let mut out = String::new();
    let mut rest = template.replace("\r\n", "\n").replace('\r', "\n");
    while let Some(start) = rest.find("<<") {
        out.push_str(&rest[..start]);
        let after_start = &rest[start + 2..];
        if let Some(end) = after_start.find(">>") {
            let key = after_start[..end].trim();
            let mapped = canonical_alias_from_placeholder(key);
            if let Some(val) = resolve_merge_field_in_record(record, field_map, mapped, true) {
                out.push_str(val.trim());
            }
            rest = after_start[end + 2..].to_owned();
        } else {
            out.push_str("<<");
            rest = after_start.to_owned();
        }
    }
    out.push_str(&rest);
    out.lines()
        .map(|l| l.split_whitespace().collect::<Vec<_>>().join(" "))
        .filter(|l| !l.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

pub(super) fn canonical_alias_from_placeholder(token: &str) -> &str {
    match token.trim() {
        "_TITLE0_" => "Courtesy Title",
        "_FIRST0_" => "First Name",
        "_MIDDLE0_" => "Middle Name",
        "_LAST0_" => "Last Name",
        "_SUFFIX0_" => "Suffix",
        "_COMPANY_" => "Company",
        "_STREET1_" => "Address 1",
        "_STREET2_" => "Address 2",
        "_CITY_" => "City",
        "_STATE_" => "State",
        "_POSTAL_" => "Postal Code",
        "_COUNTRY_" => "Country or Region",
        other => other,
    }
}

/// Assembles a canonical postal address block from `record` and `<w:fieldMapData>`, omitting blank lines.
#[must_use]
pub fn assemble_address_block(
    record: &BTreeMap<String, String>,
    field_map: &[MailMergeFieldMapData],
    args: &AddressBlockArgs,
) -> String {
    if let Some(fmt) = args.format.as_deref().filter(|s| !s.trim().is_empty()) {
        return render_placeholder_template(fmt, record, field_map);
    }
    let mut lines = Vec::new();
    let name_parts: Vec<String> = [
        "Courtesy Title",
        "First Name",
        "Middle Name",
        "Last Name",
        "Suffix",
    ]
    .into_iter()
    .map(|k| resolve_canonical_part(record, field_map, k))
    .filter(|v| !v.is_empty())
    .collect();
    if !name_parts.is_empty() {
        lines.push(name_parts.join(" "));
    }
    let company = resolve_canonical_part(record, field_map, "Company");
    if !company.is_empty() {
        lines.push(company);
    }
    for street_key in ["Address 1", "Address 2"] {
        let street = resolve_canonical_part(record, field_map, street_key);
        if !street.is_empty() {
            lines.push(street);
        }
    }
    let city = resolve_canonical_part(record, field_map, "City");
    let state = resolve_canonical_part(record, field_map, "State");
    let postal = resolve_canonical_part(record, field_map, "Postal Code");
    let mut city_line = String::new();
    if !city.is_empty() {
        city_line.push_str(&city);
    }
    let state_postal = [state, postal]
        .into_iter()
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    if !state_postal.is_empty() {
        if !city_line.is_empty() {
            city_line.push_str(", ");
        }
        city_line.push_str(&state_postal);
    }
    if !city_line.is_empty() {
        lines.push(city_line);
    }
    let country = resolve_canonical_part(record, field_map, "Country or Region");
    let omit_country = args.country_inclusion == 0
        || (!country.is_empty()
            && (args.omit_country_if_same || args.country_inclusion == 2)
            && args
                .excluded_country
                .as_deref()
                .is_some_and(|ex| ex.trim().eq_ignore_ascii_case(&country)));
    if !country.is_empty() && !omit_country {
        lines.push(country);
    }
    lines.join("\n")
}

/// Assembles a greeting line from `record` and `<w:fieldMapData>`, using `\e` fallback when empty.
#[must_use]
pub fn assemble_greeting_line(
    record: &BTreeMap<String, String>,
    field_map: &[MailMergeFieldMapData],
    args: &GreetingLineArgs,
) -> String {
    let name_parts: Vec<String> = ["Courtesy Title", "First Name", "Last Name"]
        .into_iter()
        .map(|k| resolve_canonical_part(record, field_map, k))
        .filter(|v| !v.is_empty())
        .collect();
    if name_parts.is_empty() {
        return args.fallback.clone();
    }
    if let Some(fmt) = args.format.as_deref().filter(|s| !s.trim().is_empty()) {
        let rendered = render_placeholder_template(fmt, record, field_map);
        if !rendered.is_empty() {
            return rendered;
        }
        return args.fallback.clone();
    }
    format!("Dear {},", name_parts.join(" "))
}

/// Evaluates an OOXML comparison condition (`=`, `==`, `<>`, `!=`, `<`, `<=`, `>`, `>=`)
/// identically for `IF`, `COMPARE`, `NEXTIF`, and `SKIPIF`.
#[must_use]
pub fn eval_mail_merge_compare(lhs: &str, op: &str, rhs: &str) -> Option<bool> {
    let a = lhs.trim();
    let b = rhs.trim();
    if let (Ok(na), Ok(nb)) = (a.parse::<f64>(), b.parse::<f64>())
        && na.is_finite()
        && nb.is_finite()
    {
        return Some(match op {
            "=" | "==" => (na - nb).abs() < 1e-12,
            "<>" | "!=" => (na - nb).abs() >= 1e-12,
            "<" => na < nb,
            "<=" => na <= nb,
            ">" => na > nb,
            ">=" => na >= nb,
            _ => return None,
        });
    }
    Some(match op {
        "=" | "==" => a == b,
        "<>" | "!=" => a != b,
        "<" => a < b,
        "<=" => a <= b,
        ">" => a > b,
        ">=" => a >= b,
        _ => return None,
    })
}

/// Materializes all non-skipped records into one stitched `.docx` package separated by Next Page
/// section breaks, stripping `<w:mailMerge>` from `word/settings.xml`.
pub fn materialize_mail_merge_single_docx(
    template: &OoxmlPackage,
    dataset: &MailMergeDataset,
    opts: &MailMergeBatchOptions,
) -> Result<MailMergeSingleDocxResult, MailMergeError> {
    let (total_records, skipped_records, outcomes) = run_batch_records(template, dataset, opts)?;
    let merged_records = outcomes.len();
    let mut out_pkg = template.clone();
    write_mail_merge_settings(&mut out_pkg, None)?;

    if outcomes.is_empty() {
        let builder = WmlBuilder::for_part(out_pkg.main_part());
        let mut alloc = NodeIdAllocator::from_part(out_pkg.main_part());
        let mut main = out_pkg.main_part().clone();
        if let Some(body) = main
            .root
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.is_wml("body") || e.local_name.as_ref() == "body")
        {
            let sect = body
                .children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .find(|e| e.is_wml("sectPr") || e.local_name.as_ref() == "sectPr")
                .map(|s| OoxmlNode::Element(clone_elem_fresh(s, &mut alloc, 0)));
            let empty_p = OoxmlNode::Element(builder.elem(
                alloc.alloc(),
                NodeKind::Paragraph,
                "p",
                Vec::new(),
                Vec::new(),
            ));
            let mut new_body_children = vec![empty_p];
            if let Some(s) = sect {
                new_body_children.push(s);
            }
            main = replace_body_children(&main, new_body_children, &mut alloc);
            ensure_part(&mut out_pkg, main)?;
        }
        validate_package_invariants(&out_pkg)?;
        let docx_bytes = out_pkg.to_bytes()?;
        return Ok(MailMergeSingleDocxResult {
            total_records,
            merged_records: 0,
            skipped_records,
            package: out_pkg,
            docx_bytes,
        });
    }

    let first_pkg = &outcomes[0].package;
    out_pkg = first_pkg.clone();
    write_mail_merge_settings(&mut out_pkg, None)?;

    if outcomes.len() > 1 {
        let mut alloc = NodeIdAllocator::from_part(out_pkg.main_part());
        let mut next_bm_id = max_bookmark_id_in_part(out_pkg.main_part()).saturating_add(1);
        let mut combined_blocks: Vec<OoxmlNode> = Vec::new();
        let mut final_sect_pr: Option<Arc<OoxmlElement>> = None;

        for (idx, rec_out) in outcomes.iter().enumerate() {
            let is_last = idx + 1 == outcomes.len();
            let (mut blocks, rec_sect) = split_body_blocks_and_sect_pr(rec_out.package.main_part());
            if idx > 0 {
                blocks = blocks
                    .into_iter()
                    .map(|n| clone_node_fresh_and_remap(&n, &mut alloc, &mut next_bm_id, 0))
                    .collect();
            }
            let sect_cloned = rec_sect.map(|s| clone_elem_fresh(&s, &mut alloc, 0));
            let remapped_sect = if idx > 0 {
                match sect_cloned {
                    Some(s) => Some(clone_section_hf_parts_if_needed(
                        &mut out_pkg,
                        &rec_out.package,
                        &s,
                        rec_out.merge_seq,
                    )?),
                    None => None,
                }
            } else {
                sect_cloned
            };

            if combined_blocks.len().saturating_add(blocks.len()) > MAX_MATERIALIZED_BODY_BLOCKS {
                return Err(MailMergeError::LimitExceeded(format!(
                    "merged document exceeds maximum {MAX_MATERIALIZED_BODY_BLOCKS} body blocks"
                )));
            }
            combined_blocks.extend(blocks);
            if is_last {
                final_sect_pr = remapped_sect;
            } else {
                let break_p = build_section_break_paragraph(
                    out_pkg.main_part(),
                    remapped_sect.as_deref(),
                    &mut alloc,
                );
                combined_blocks.push(break_p);
            }
        }
        if let Some(sect) = final_sect_pr {
            combined_blocks.push(OoxmlNode::Element(sect));
        }
        let updated_main = replace_body_children(out_pkg.main_part(), combined_blocks, &mut alloc);
        ensure_part(&mut out_pkg, updated_main)?;
    }

    validate_package_invariants(&out_pkg)?;
    let docx_bytes = out_pkg.to_bytes()?;
    Ok(MailMergeSingleDocxResult {
        total_records,
        merged_records,
        skipped_records,
        package: out_pkg,
        docx_bytes,
    })
}

/// Materializes each non-skipped record into its own standalone `.docx` package with
/// `<w:mailMerge>` stripped from `word/settings.xml`.
pub fn materialize_mail_merge_separate_docx(
    template: &OoxmlPackage,
    dataset: &MailMergeDataset,
    opts: &MailMergeBatchOptions,
) -> Result<MailMergeSeparateDocxResult, MailMergeError> {
    let (total_records, skipped_records, outcomes) = run_batch_records(template, dataset, opts)?;
    let mut records = Vec::with_capacity(outcomes.len());
    let mut packages = Vec::with_capacity(outcomes.len());
    for outcome in outcomes {
        let mut pkg = outcome.package;
        write_mail_merge_settings(&mut pkg, None)?;
        validate_package_invariants(&pkg)?;
        let docx_bytes = pkg.to_bytes()?;
        records.push(MailMergeRecordArtifact {
            record_number: outcome.record_number,
            merge_seq: outcome.merge_seq,
            docx_bytes,
        });
        packages.push((outcome.record_number, outcome.merge_seq, pkg));
    }
    Ok(MailMergeSeparateDocxResult {
        total_records,
        merged_records: records.len(),
        skipped_records,
        records,
        packages,
    })
}

pub(super) fn run_batch_records(
    template: &OoxmlPackage,
    dataset: &MailMergeDataset,
    opts: &MailMergeBatchOptions,
) -> Result<(usize, usize, Vec<MaterializedRecordOutcome>), MailMergeError> {
    let settings = read_mail_merge_settings(template).unwrap_or_default();
    let field_map = settings.field_maps().to_vec();
    let cap = opts
        .max_records
        .unwrap_or(dataset.rows.len())
        .min(dataset.rows.len())
        .min(MAX_MAIL_MERGE_ROWS);

    let mut outcomes = Vec::new();
    let mut skipped_records = 0usize;
    let mut merge_seq = 0u32;
    let mut row_idx = 0usize;

    while row_idx < cap {
        let candidate_seq = merge_seq.saturating_add(1);
        let outcome = materialize_single_record_package(
            template,
            dataset,
            &field_map,
            row_idx,
            candidate_seq,
        )?;
        let step = outcome.consumed_records.max(1);
        if outcome.skipped {
            skipped_records = skipped_records.saturating_add(1);
        } else {
            merge_seq = candidate_seq;
            outcomes.push(outcome);
        }
        row_idx = row_idx.saturating_add(step);
    }
    Ok((cap, skipped_records, outcomes))
}

pub(super) fn materialize_single_record_package(
    template: &OoxmlPackage,
    dataset: &MailMergeDataset,
    field_map: &[MailMergeFieldMapData],
    base_record_index: usize,
    merge_seq: u32,
) -> Result<MaterializedRecordOutcome, MailMergeError> {
    let mut pkg = template.clone();
    let mut ctx = BatchRecordCtx {
        base_record_index,
        merge_seq,
        dataset,
        field_map,
        runtime: BatchEvalRuntime::default(),
    };
    let story_part_ids = collect_merge_target_part_ids(&pkg);
    for pid in story_part_ids {
        if let Some(part) = pkg.part(&pid).cloned() {
            let updated = materialize_part(&part, &mut ctx)?;
            ensure_part(&mut pkg, updated)?;
        }
        if ctx.runtime.skipped {
            break;
        }
    }
    let record_number = u32::try_from(base_record_index.saturating_add(1)).unwrap_or(u32::MAX);
    let consumed_records = ctx.runtime.record_offset.saturating_add(1);
    Ok(MaterializedRecordOutcome {
        record_number,
        merge_seq,
        consumed_records,
        skipped: ctx.runtime.skipped,
        package: pkg,
    })
}

pub(super) fn collect_merge_target_part_ids(pkg: &OoxmlPackage) -> Vec<PartId> {
    let mut ids = vec![pkg.main_part_id().clone()];
    for rel in pkg.relationships().for_owner(Some(pkg.main_part_id())) {
        if rel.target_mode == TargetMode::Internal
            && matches!(rel.rel_type.as_str(), REL_TYPE_HEADER | REL_TYPE_FOOTER)
            && let Some(target) = &rel.resolved_target
            && !ids.contains(target)
        {
            ids.push(target.clone());
        }
    }
    ids
}

pub(super) fn materialize_part(
    part: &OoxmlPart,
    ctx: &mut BatchRecordCtx<'_>,
) -> Result<OoxmlPart, MailMergeError> {
    let builder = WmlBuilder::for_part(part);
    let mut alloc = NodeIdAllocator::from_part(part);
    let new_root = materialize_element(&part.root, &builder, &mut alloc, ctx, 0)?;
    let mut warnings = WarningCollector::new(16);
    build_ooxml_part(
        part.part_id.clone(),
        part.content_type.clone(),
        &to_raw_element(&new_root, 0)?,
        &mut warnings,
    )
    .or_else(|_| {
        Ok(OoxmlPart {
            part_id: part.part_id.clone(),
            content_type: part.content_type.clone(),
            root: new_root,
        })
    })
}

pub(super) fn to_raw_element(
    elem: &OoxmlElement,
    depth: usize,
) -> Result<RawXmlElement, MailMergeError> {
    if depth > MAX_MAIL_MERGE_XML_DEPTH {
        return Err(MailMergeError::LimitExceeded(
            "XML nesting depth exceeded during mail merge materialization".to_owned(),
        ));
    }
    let mut children = Vec::with_capacity(elem.children.len());
    for child in &elem.children {
        match child {
            OoxmlNode::Element(e) => {
                children.push(RawXmlNode::Element(to_raw_element(e, depth + 1)?));
            }
            OoxmlNode::Text(t) => {
                children.push(RawXmlNode::Text(t.value.clone()));
            }
        }
    }
    Ok(RawXmlElement {
        namespace: elem.namespace.clone(),
        prefix: elem.prefix().map(Arc::from),
        local_name: Arc::clone(&elem.local_name),
        namespace_bindings: elem.namespace_bindings().to_vec(),
        attributes: elem
            .attributes
            .iter()
            .map(|a| crate::xml::RawXmlAttr {
                namespace: a.namespace.clone(),
                prefix: a.prefix.clone(),
                local_name: Arc::clone(&a.local_name),
                value: a.value.clone(),
            })
            .collect(),
        children,
    })
}

pub(super) fn materialize_element(
    elem: &OoxmlElement,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
    ctx: &mut BatchRecordCtx<'_>,
    depth: usize,
) -> Result<Arc<OoxmlElement>, MailMergeError> {
    if depth > MAX_MAIL_MERGE_XML_DEPTH {
        return Err(MailMergeError::LimitExceeded(
            "XML nesting depth exceeded during mail merge materialization".to_owned(),
        ));
    }
    if elem.is_wml("p") || elem.kind == NodeKind::Paragraph {
        return materialize_paragraph(elem, builder, alloc, ctx, depth);
    }
    let mut new_children = Vec::with_capacity(elem.children.len());
    for child in &elem.children {
        if ctx.runtime.skipped {
            break;
        }
        match child {
            OoxmlNode::Element(ce) => {
                new_children.push(OoxmlNode::Element(materialize_element(
                    ce,
                    builder,
                    alloc,
                    ctx,
                    depth + 1,
                )?));
            }
            OoxmlNode::Text(t) => {
                new_children.push(OoxmlNode::Text(Arc::new(OoxmlText {
                    id: alloc.alloc(),
                    value: t.value.clone(),
                })));
            }
        }
    }
    Ok(Arc::new(OoxmlElement {
        id: elem.id,
        kind: elem.kind,
        prefix_tag: elem.prefix_tag,
        namespace: elem.namespace.clone(),
        local_name: Arc::clone(&elem.local_name),
        meta: elem.meta.clone(),
        attributes: elem.attributes.clone(),
        children: new_children.into_boxed_slice(),
    }))
}

pub(super) fn materialize_paragraph(
    para: &OoxmlElement,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
    ctx: &mut BatchRecordCtx<'_>,
    depth: usize,
) -> Result<Arc<OoxmlElement>, MailMergeError> {
    let mut out_children = Vec::with_capacity(para.children.len());
    let children = &para.children;
    let mut i = 0usize;
    while i < children.len() {
        if ctx.runtime.skipped {
            break;
        }
        let Some(ce) = children[i].as_element() else {
            out_children.push(children[i].clone());
            i += 1;
            continue;
        };
        if ce.is_wml("fldSimple") {
            let instr = wml_attr_val(ce, "instr").unwrap_or("");
            if is_mail_merge_field_instr(instr) {
                let sample_rpr = find_first_run_rpr(ce);
                let text = evaluate_batch_field_instr(instr, ctx);
                if let Some(val) = text {
                    append_materialized_runs(
                        &val,
                        sample_rpr.as_deref(),
                        builder,
                        alloc,
                        &mut out_children,
                    );
                }
                i += 1;
                continue;
            }
        }
        if run_has_fld_char_begin(ce)
            && let Some(end_idx) = find_matching_fld_end(children, i)
            && let Some(replacement) =
                try_materialize_complex_field(&children[i..=end_idx], builder, alloc, ctx, depth)?
        {
            out_children.extend(replacement);
            i = end_idx + 1;
            continue;
        }
        out_children.push(OoxmlNode::Element(materialize_element(
            ce,
            builder,
            alloc,
            ctx,
            depth + 1,
        )?));
        i += 1;
    }
    Ok(para.with_children(out_children))
}

pub(super) fn try_materialize_complex_field(
    span: &[OoxmlNode],
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
    ctx: &mut BatchRecordCtx<'_>,
    _depth: usize,
) -> Result<Option<Vec<OoxmlNode>>, MailMergeError> {
    let mut instr_pieces: Vec<InstrPiece> = Vec::new();
    let mut seen_separate = false;
    let mut has_nested_mm_simple = false;
    let mut sample_rpr: Option<Arc<OoxmlElement>> = None;
    let mut first_instr_rpr: Option<Arc<OoxmlElement>> = None;
    let mut idx = 1usize;
    let mut field_depth = 1usize;

    while idx < span.len() {
        let Some(el) = span[idx].as_element() else {
            idx += 1;
            continue;
        };
        if el.is_wml("r") || el.kind == NodeKind::Run {
            if let Some(fc) = find_fld_char_type(el) {
                match fc {
                    "begin" => {
                        if !seen_separate && let Some(nested_end) = find_matching_fld_end(span, idx)
                        {
                            instr_pieces
                                .push(InstrPiece::NestedSpan(span[idx..=nested_end].to_vec()));
                            idx = nested_end + 1;
                            continue;
                        }
                        field_depth += 1;
                    }
                    "separate" if field_depth == 1 => {
                        seen_separate = true;
                        idx += 1;
                        continue;
                    }
                    "end" => {
                        field_depth = field_depth.saturating_sub(1);
                        if field_depth == 0 {
                            break;
                        }
                    }
                    _ => {}
                }
            }
            if seen_separate {
                if sample_rpr.is_none() {
                    sample_rpr = extract_run_rpr(el);
                }
            } else {
                if first_instr_rpr.is_none() {
                    first_instr_rpr = extract_run_rpr(el);
                }
                for child in el.children.iter().filter_map(OoxmlNode::as_element) {
                    if child.is_wml("instrText") {
                        let txt = collect_element_text(child);
                        instr_pieces.push(InstrPiece::Text(txt));
                    }
                }
            }
        } else if !seen_separate && el.is_wml("fldSimple") {
            let sub_instr = wml_attr_val(el, "instr").unwrap_or("");
            if is_mail_merge_field_instr(sub_instr) {
                has_nested_mm_simple = true;
                let eval = evaluate_batch_field_instr(sub_instr, ctx).unwrap_or_default();
                instr_pieces.push(InstrPiece::Text(eval));
            } else {
                instr_pieces.push(InstrPiece::Text(collect_element_text(el)));
            }
        }
        idx += 1;
    }

    let raw_head = instr_pieces
        .iter()
        .filter_map(|p| match p {
            InstrPiece::Text(t) => Some(t.as_str()),
            InstrPiece::NestedSpan(_) => None,
        })
        .collect::<String>();
    let head_kw = raw_head
        .split_whitespace()
        .next()
        .unwrap_or("")
        .to_ascii_uppercase();

    let is_mm_direct = is_mail_merge_keyword(&head_kw);
    let has_nested_mm = has_nested_mm_simple
        || instr_pieces.iter().any(
            |p| matches!(p, InstrPiece::NestedSpan(sub) if span_contains_mail_merge_field(sub, 0)),
        );
    if !is_mm_direct && !(head_kw == "IF" && has_nested_mm) {
        return Ok(None);
    }

    let rpr = sample_rpr.or(first_instr_rpr);
    let mut out = Vec::new();
    if matches!(head_kw.as_str(), "IF" | "NEXTIF" | "SKIPIF") && has_nested_mm {
        if let Some(val) = evaluate_conditional_with_nested(&head_kw, &instr_pieces, ctx)? {
            append_materialized_runs(&val, rpr.as_deref(), builder, alloc, &mut out);
        }
        return Ok(Some(out));
    }

    let full_instr = resolve_instr_pieces(&instr_pieces, ctx);
    if let Some(val) = evaluate_batch_field_instr(&full_instr, ctx) {
        append_materialized_runs(&val, rpr.as_deref(), builder, alloc, &mut out);
    }
    Ok(Some(out))
}
