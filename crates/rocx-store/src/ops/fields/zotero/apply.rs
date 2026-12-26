use std::sync::Arc;

use rocx_contracts::{
    NodeId, PartId, ZoteroStyledParagraph, ZoteroStyledRun, sanitize_hyperlink_url,
};

use super::scan::scan_zotero_bibliographies;
use super::{
    format_zotero_bibl_instruction, is_allowed_zotero_addin_instruction, is_zotero_instr_text,
};
use crate::opc::{REL_TYPE_HYPERLINK, TargetMode};
use crate::ops::ensure_ns_bindings_if_absent;
use crate::ops::fields::{
    AppliedOpSummary, ImpactClass, InlineInsertOptions, NodeIdAllocator, NodeKind, OoxmlElement,
    OoxmlNode, OoxmlPackage, OoxmlPart, OoxmlText, PartIndex, StoreRejection, WmlBuilder,
    XmlNamespace, ancestor_sdt_lock, clone_subtree_fresh_ids, collect_subtree_ids,
    commit_part_to_package, find_body_insertion_tail, find_element_indexed, has_revision_ancestor,
    insert_inline_nodes_at_offset, is_run_like, replace_element_in_part,
    require_paragraph_editable, resolve_block_insertion, subtree_has_locked_sdt,
    subtree_has_revision_markup, validate_inline_plain_text,
};
use crate::package_edit::add_relationship;
use crate::tree::OoxmlAttribute;

const MAX_ZOTERO_BIB_PARAS: usize = 5_000;
const MAX_ZOTERO_RUNS_PER_CLUSTER: usize = 512;

pub(in super::super) struct ZoteroInsertCitationArgs<'a> {
    pub(in super::super) paragraph_id: NodeId,
    pub(in super::super) offset: usize,
    pub(in super::super) instruction: &'a str,
    pub(in super::super) runs: &'a [ZoteroStyledRun],
}

pub(in super::super) struct ZoteroUpdateCitationArgs<'a> {
    pub(in super::super) begin_fld_char_id: NodeId,
    pub(in super::super) instruction: Option<&'a str>,
    pub(in super::super) runs: &'a [ZoteroStyledRun],
}

pub(in super::super) struct ZoteroInsertBibArgs<'a> {
    pub(in super::super) insert_after_paragraph_id: Option<NodeId>,
    pub(in super::super) instruction: &'a str,
    pub(in super::super) paragraphs: &'a [ZoteroStyledParagraph],
}

pub(in super::super) struct ZoteroReplaceBibArgs<'a> {
    pub(in super::super) begin_fld_char_id: NodeId,
    pub(in super::super) instruction: Option<&'a str>,
    pub(in super::super) paragraphs: &'a [ZoteroStyledParagraph],
}

fn zotero_instr_text_elem(
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
    instr: &str,
) -> Arc<OoxmlElement> {
    let leaf = Arc::new(OoxmlText {
        id: alloc.alloc(),
        value: instr.into(),
    });
    let preserve = OoxmlAttribute::new(
        XmlNamespace::Xml,
        "space",
        Some(Arc::from("xml")),
        "preserve",
    );

    builder.elem(
        alloc.alloc(),
        NodeKind::InstrText,
        "instrText",
        vec![preserve],
        vec![OoxmlNode::Text(leaf)],
    )
}

fn zotero_fld_char_run(
    fld_type: &str,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> (NodeId, OoxmlNode) {
    let fc_id = alloc.alloc();
    let fc = builder.elem(
        fc_id,
        NodeKind::FldChar,
        "fldChar",
        vec![builder.attr("fldCharType", fld_type)],
        Vec::new(),
    );
    let run = builder.elem(
        alloc.alloc(),
        NodeKind::Run,
        "r",
        Vec::new(),
        vec![OoxmlNode::Element(fc)],
    );

    (fc_id, OoxmlNode::Element(run))
}

fn is_style_override_local(local: &str) -> bool {
    matches!(
        local,
        "b" | "bCs" | "i" | "iCs" | "u" | "vertAlign" | "smallCaps"
    )
}

fn push_overlay_rpr_children(
    spec: &ZoteroStyledRun,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
    ch: &mut Vec<OoxmlNode>,
) {
    if spec.bold {
        ch.push(OoxmlNode::Element(builder.generic_wml(
            alloc.alloc(),
            "b",
            Vec::new(),
            Vec::new(),
        )));
    }

    if spec.italic {
        ch.push(OoxmlNode::Element(builder.generic_wml(
            alloc.alloc(),
            "i",
            Vec::new(),
            Vec::new(),
        )));
    }

    if spec.small_caps {
        ch.push(OoxmlNode::Element(builder.generic_wml(
            alloc.alloc(),
            "smallCaps",
            Vec::new(),
            Vec::new(),
        )));
    }

    if spec.underline {
        ch.push(OoxmlNode::Element(builder.generic_wml(
            alloc.alloc(),
            "u",
            vec![builder.attr("val", "single")],
            Vec::new(),
        )));
    }

    if spec.superscript {
        ch.push(OoxmlNode::Element(builder.generic_wml(
            alloc.alloc(),
            "vertAlign",
            vec![builder.attr("val", "superscript")],
            Vec::new(),
        )));
    } else if spec.subscript {
        ch.push(OoxmlNode::Element(builder.generic_wml(
            alloc.alloc(),
            "vertAlign",
            vec![builder.attr("val", "subscript")],
            Vec::new(),
        )));
    }
}

fn build_styled_rpr(
    spec: &ZoteroStyledRun,
    base_rpr: Option<&Arc<OoxmlElement>>,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Option<Arc<OoxmlElement>> {
    let has_overlay = spec.bold
        || spec.italic
        || spec.underline
        || spec.superscript
        || spec.subscript
        || spec.small_caps;

    if !has_overlay && base_rpr.is_none() {
        return None;
    }

    let mut ch = Vec::new();

    if let Some(base) = base_rpr {
        for c in &base.children {
            if let Some(el) = c.as_element()
                && !(has_overlay && is_style_override_local(el.local_name.as_ref()))
            {
                ch.push(OoxmlNode::Element(clone_subtree_fresh_ids(el, alloc)));
            }
        }
    }

    push_overlay_rpr_children(spec, builder, alloc, &mut ch);

    if ch.is_empty() {
        return None;
    }

    Some(builder.elem(
        alloc.alloc(),
        NodeKind::RunProperties,
        "rPr",
        Vec::new(),
        ch,
    ))
}

fn wrap_in_hyperlink(
    run_node: OoxmlNode,
    safe_url: &str,
    part: &OoxmlPart,
    pkg: &mut OoxmlPackage,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Result<(OoxmlNode, Option<PartId>), StoreRejection> {
    let target_part = &part.part_id;
    let rid = add_relationship(
        pkg,
        Some(target_part),
        REL_TYPE_HYPERLINK,
        safe_url,
        TargetMode::External,
    )
    .map_err(|err| StoreRejection::InvalidOperation(err.to_string()))?;
    let rels_id = crate::opc_names::rels_part_for(Some(target_part)).ok();
    let rid_attr = OoxmlAttribute::new(XmlNamespace::Rels, "id", Some(Arc::from("r")), rid);
    let link = builder.elem(
        alloc.alloc(),
        NodeKind::Hyperlink,
        "hyperlink",
        vec![rid_attr],
        vec![run_node],
    );
    let bound = ensure_ns_bindings_if_absent(part, link, &[("r", XmlNamespace::Rels)]);

    Ok((OoxmlNode::Element(bound), rels_id))
}

/// Converts styled runs into OOXML `<w:r>` / `<w:hyperlink>` nodes, registering validated
/// external hyperlink relationships inside `part`'s `.rels`.
pub(crate) fn build_styled_runs_nodes(
    runs: &[ZoteroStyledRun],
    base_rpr: Option<&Arc<OoxmlElement>>,
    part: &OoxmlPart,
    pkg: &mut OoxmlPackage,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Result<(Vec<OoxmlNode>, Vec<PartId>), StoreRejection> {
    if runs.len() > MAX_ZOTERO_RUNS_PER_CLUSTER {
        return Err(StoreRejection::InvalidArgs(format!(
            "Zotero styled run count exceeds {MAX_ZOTERO_RUNS_PER_CLUSTER}"
        )));
    }

    let mut nodes = Vec::with_capacity(runs.len());
    let mut touched_rels = Vec::new();

    for spec in runs {
        if spec.text.is_empty() {
            continue;
        }
        validate_inline_plain_text("Zotero styled run", &spec.text)?;

        let mut run_children = Vec::with_capacity(2);

        if let Some(rpr) = build_styled_rpr(spec, base_rpr, builder, alloc) {
            run_children.push(OoxmlNode::Element(rpr));
        }

        run_children.push(OoxmlNode::Element(builder.text_elem(alloc, &spec.text)));
        let run_node = OoxmlNode::Element(builder.elem(
            alloc.alloc(),
            NodeKind::Run,
            "r",
            Vec::new(),
            run_children,
        ));

        if let Some(raw_url) = spec.hyperlink_url.as_deref()
            && let Some(safe_url) = sanitize_hyperlink_url(raw_url)
        {
            let (link_node, rels_id) =
                wrap_in_hyperlink(run_node, &safe_url, part, pkg, builder, alloc)?;

            if let Some(rid) = rels_id
                && !touched_rels.contains(&rid)
            {
                touched_rels.push(rid);
            }
            nodes.push(link_node);
        } else {
            nodes.push(run_node);
        }
    }

    Ok((nodes, touched_rels))
}

pub(in super::super) fn apply_insert_zotero_citation(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    args: &ZoteroInsertCitationArgs<'_>,
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    if !is_allowed_zotero_addin_instruction(args.instruction) {
        return Err(StoreRejection::InvalidArgs(
            "invalid Zotero citation instruction".to_owned(),
        ));
    }

    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let para = require_paragraph_editable(
        &part,
        index,
        args.paragraph_id,
        args.offset,
        args.offset,
        true,
    )?;
    let builder = WmlBuilder::for_part(&part);

    let (begin_id, begin_run) = zotero_fld_char_run("begin", &builder, alloc);
    let instr_run = OoxmlNode::Element(builder.elem(
        alloc.alloc(),
        NodeKind::Run,
        "r",
        Vec::new(),
        vec![OoxmlNode::Element(zotero_instr_text_elem(
            &builder,
            alloc,
            &format!(" {} ", args.instruction.trim()),
        ))],
    ));
    let (_, sep_run) = zotero_fld_char_run("separate", &builder, alloc);
    let (_, end_run) = zotero_fld_char_run("end", &builder, alloc);
    let (result_nodes, touched_rels) =
        build_styled_runs_nodes(args.runs, None, &part, pkg, &builder, alloc)?;

    let mut field_runs = Vec::with_capacity(4 + result_nodes.len());
    field_runs.push(begin_run);
    field_runs.push(instr_run);
    field_runs.push(sep_run);
    field_runs.extend(result_nodes);
    field_runs.push(end_run);

    let updated_para = insert_inline_nodes_at_offset(
        para,
        args.offset,
        field_runs,
        InlineInsertOptions {
            allow_inside_hyperlink: false,
            allow_inside_sdt: true,
        },
        &builder,
        alloc,
    )?;
    let updated_part = replace_element_in_part(&part, index, args.paragraph_id, updated_para)?;
    commit_part_to_package(pkg, index, updated_part);

    let mut touched_parts = vec![target_part.clone()];
    touched_parts.extend(touched_rels);

    Ok(AppliedOpSummary {
        impact: ImpactClass::TextLocal,
        dirty_nodes: vec![args.paragraph_id],
        created_nodes: vec![begin_id],
        deleted_nodes: Vec::new(),
        touched_parts,
    })
}

fn find_para_containing_node(part: &OoxmlPart, target_id: NodeId) -> Option<Arc<OoxmlElement>> {
    let mut stack = vec![&part.root];

    while let Some(el) = stack.pop() {
        if el.kind == NodeKind::Paragraph && subtree_contains_id(el, target_id) {
            return Some(Arc::clone(el));
        }

        for ch in el.children.iter().rev() {
            if let Some(ce) = ch.as_element() {
                stack.push(ce);
            }
        }
    }

    None
}

fn subtree_contains_id(elem: &OoxmlElement, target_id: NodeId) -> bool {
    elem.id == target_id
        || elem
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .any(|c| subtree_contains_id(c, target_id))
}

pub(in super::super) fn apply_update_zotero_citation(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    args: &ZoteroUpdateCitationArgs<'_>,
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    if let Some(instr) = args.instruction
        && !is_allowed_zotero_addin_instruction(instr)
    {
        return Err(StoreRejection::InvalidArgs(
            "invalid Zotero citation instruction".to_owned(),
        ));
    }

    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let para = find_para_containing_node(&part, args.begin_fld_char_id)
        .ok_or(StoreRejection::NodeNotFound)?;

    if has_revision_ancestor(&part, index, para.id) || subtree_has_revision_markup(&para) {
        return Err(StoreRejection::TrackedChangesUnsupported);
    }

    let anc = ancestor_sdt_lock(&part, index, para.id);

    if anc.content_locked || anc.data_bound {
        return Err(StoreRejection::ContentControlLocked);
    }

    let builder = WmlBuilder::for_part(&part);
    let normalized = super::super::normalize_field_runs_if_packed(
        &para.children,
        args.begin_fld_char_id,
        &builder,
        alloc,
    );
    let span = super::super::find_complex_field_span(&normalized, args.begin_fld_char_id)?;
    let (result_nodes, touched_rels) = build_styled_runs_nodes(
        args.runs,
        span.result_rpr.as_ref(),
        &part,
        pkg,
        &builder,
        alloc,
    )?;

    let mut next_children = Vec::with_capacity(normalized.len() + result_nodes.len());
    next_children.extend_from_slice(&normalized[..=span.begin_run_idx]);

    if let Some(new_instr) = args.instruction {
        let instr_run = OoxmlNode::Element(builder.elem(
            alloc.alloc(),
            NodeKind::Run,
            "r",
            Vec::new(),
            vec![OoxmlNode::Element(zotero_instr_text_elem(
                &builder,
                alloc,
                &format!(" {} ", new_instr.trim()),
            ))],
        ));
        next_children.push(instr_run);
        let (_, sep_run) = zotero_fld_char_run("separate", &builder, alloc);
        next_children.push(sep_run);
    } else if let Some(sep_idx) = span.sep_run_idx {
        next_children.extend_from_slice(&normalized[span.begin_run_idx + 1..=sep_idx]);
    } else {
        next_children.extend_from_slice(&normalized[span.begin_run_idx + 1..span.end_run_idx]);
        let (_, sep_run) = zotero_fld_char_run("separate", &builder, alloc);
        next_children.push(sep_run);
    }

    next_children.extend(result_nodes);
    next_children.extend_from_slice(&normalized[span.end_run_idx..]);

    let updated_para = para.with_children(next_children);
    let updated_part = replace_element_in_part(&part, index, para.id, updated_para)?;
    commit_part_to_package(pkg, index, updated_part);

    let mut touched_parts = vec![target_part.clone()];
    touched_parts.extend(touched_rels);

    Ok(AppliedOpSummary {
        impact: ImpactClass::TextLocal,
        dirty_nodes: vec![para.id],
        created_nodes: Vec::new(),
        deleted_nodes: Vec::new(),
        touched_parts,
    })
}

fn build_bib_para_ppr(
    spec: &ZoteroStyledParagraph,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> OoxmlNode {
    let style_id = spec.style_id.as_deref().unwrap_or("Bibliography");
    let mut ch = vec![OoxmlNode::Element(builder.generic_wml(
        alloc.alloc(),
        "pStyle",
        vec![builder.attr("val", style_id)],
        Vec::new(),
    ))];

    if let Some(hanging) = spec.hanging_indent_twips
        && hanging > 0
    {
        ch.push(OoxmlNode::Element(builder.generic_wml(
            alloc.alloc(),
            "ind",
            vec![
                builder.attr("left", hanging.to_string()),
                builder.attr("hanging", hanging.to_string()),
            ],
            Vec::new(),
        )));
    }

    OoxmlNode::Element(builder.elem(
        alloc.alloc(),
        NodeKind::ParagraphProperties,
        "pPr",
        Vec::new(),
        ch,
    ))
}

fn build_zotero_bib_paragraphs(
    instruction: &str,
    paragraphs: &[ZoteroStyledParagraph],
    part: &OoxmlPart,
    pkg: &mut OoxmlPackage,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Result<(NodeId, Vec<OoxmlNode>, Vec<PartId>), StoreRejection> {
    if paragraphs.len() > MAX_ZOTERO_BIB_PARAS {
        return Err(StoreRejection::InvalidArgs(format!(
            "Zotero bibliography exceeds {MAX_ZOTERO_BIB_PARAS} paragraphs"
        )));
    }

    let (begin_id, begin_run) = zotero_fld_char_run("begin", builder, alloc);
    let instr_run = OoxmlNode::Element(builder.elem(
        alloc.alloc(),
        NodeKind::Run,
        "r",
        Vec::new(),
        vec![OoxmlNode::Element(zotero_instr_text_elem(
            builder,
            alloc,
            &format!(" {} ", instruction.trim()),
        ))],
    ));
    let (_, sep_run) = zotero_fld_char_run("separate", builder, alloc);
    let (_, end_run) = zotero_fld_char_run("end", builder, alloc);
    let mut touched_rels = Vec::new();

    if paragraphs.is_empty() {
        let ppr = build_bib_para_ppr(&ZoteroStyledParagraph::default(), builder, alloc);
        let para = OoxmlNode::Element(builder.elem(
            alloc.alloc(),
            NodeKind::Paragraph,
            "p",
            Vec::new(),
            vec![ppr, begin_run, instr_run, sep_run, end_run],
        ));

        return Ok((begin_id, vec![para], touched_rels));
    }

    let total = paragraphs.len();
    let mut out = Vec::with_capacity(total);

    for (idx, spec) in paragraphs.iter().enumerate() {
        let (run_nodes, rels) =
            build_styled_runs_nodes(&spec.runs, None, part, pkg, builder, alloc)?;

        for r in rels {
            if !touched_rels.contains(&r) {
                touched_rels.push(r);
            }
        }

        let mut ch = Vec::with_capacity(run_nodes.len() + 5);
        ch.push(build_bib_para_ppr(spec, builder, alloc));

        if idx == 0 {
            ch.push(begin_run.clone());
            ch.push(instr_run.clone());
            ch.push(sep_run.clone());
        }

        ch.extend(run_nodes);

        if idx + 1 == total {
            ch.push(end_run.clone());
        }

        out.push(OoxmlNode::Element(builder.elem(
            alloc.alloc(),
            NodeKind::Paragraph,
            "p",
            Vec::new(),
            ch,
        )));
    }

    Ok((begin_id, out, touched_rels))
}

pub(in super::super) fn apply_insert_zotero_bibliography(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    args: &ZoteroInsertBibArgs<'_>,
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    if !is_allowed_zotero_addin_instruction(args.instruction) {
        return Err(StoreRejection::InvalidArgs(
            "invalid Zotero bibliography instruction".to_owned(),
        ));
    }

    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let (parent_id, parent, insert_pos) = match args.insert_after_paragraph_id {
        Some(anchor_id) => {
            resolve_block_insertion(&part, index, anchor_id, true, "InsertZoteroBibliography")?
        }
        None => find_body_insertion_tail(&part, index)?,
    };

    let builder = WmlBuilder::for_part(&part);
    let (begin_id, bib_paras, touched_rels) = build_zotero_bib_paragraphs(
        args.instruction,
        args.paragraphs,
        &part,
        pkg,
        &builder,
        alloc,
    )?;

    let mut next_children = parent.children.to_vec();
    next_children.splice(insert_pos..insert_pos, bib_paras);
    let updated_parent = parent.with_children(next_children);
    let updated_part = replace_element_in_part(&part, index, parent_id, updated_parent)?;
    commit_part_to_package(pkg, index, updated_part);

    let mut touched_parts = vec![target_part.clone()];
    touched_parts.extend(touched_rels);

    Ok(AppliedOpSummary {
        impact: ImpactClass::FlowStructural,
        dirty_nodes: vec![parent_id],
        created_nodes: vec![begin_id],
        deleted_nodes: Vec::new(),
        touched_parts,
    })
}

pub(in super::super) fn apply_replace_zotero_bibliography(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    args: &ZoteroReplaceBibArgs<'_>,
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    if let Some(instr) = args.instruction
        && !is_allowed_zotero_addin_instruction(instr)
    {
        return Err(StoreRejection::InvalidArgs(
            "invalid Zotero bibliography instruction".to_owned(),
        ));
    }

    let found = scan_zotero_bibliographies(pkg)
        .into_iter()
        .find(|b| b.begin_fld_char_id == args.begin_fld_char_id)
        .ok_or(StoreRejection::NodeNotFound)?;
    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let container = find_element_indexed(&part, index, found.container_id)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();

    if has_revision_ancestor(&part, index, container.id) {
        return Err(StoreRejection::TrackedChangesUnsupported);
    }

    let anc = ancestor_sdt_lock(&part, index, container.id);

    if anc.content_locked || anc.data_bound {
        return Err(StoreRejection::ContentControlLocked);
    }

    for node in &container.children[found.start_para_idx..=found.end_para_idx] {
        if let Some(el) = node.as_element()
            && (subtree_has_revision_markup(el) || subtree_has_locked_sdt(el))
        {
            return Err(StoreRejection::ContentControlLocked);
        }
    }

    let next_instr = match args.instruction {
        Some(i) => i.to_owned(),
        None => format_zotero_bibl_instruction(&found.options)?,
    };
    let builder = WmlBuilder::for_part(&part);
    let (new_begin_id, new_paras, touched_rels) =
        build_zotero_bib_paragraphs(&next_instr, args.paragraphs, &part, pkg, &builder, alloc)?;

    let mut deleted = Vec::new();

    for node in &container.children[found.start_para_idx..=found.end_para_idx] {
        if let Some(el) = node.as_element() {
            collect_subtree_ids(el, &mut deleted);
        }
    }

    let mut next_children = container.children.to_vec();
    next_children.splice(found.start_para_idx..=found.end_para_idx, new_paras);
    let updated_container = container.with_children(next_children);
    let updated_part =
        replace_element_in_part(&part, index, found.container_id, updated_container)?;
    commit_part_to_package(pkg, index, updated_part);

    let mut touched_parts = vec![target_part.clone()];
    touched_parts.extend(touched_rels);

    Ok(AppliedOpSummary {
        impact: ImpactClass::FlowStructural,
        dirty_nodes: vec![found.container_id],
        created_nodes: vec![new_begin_id],
        deleted_nodes: deleted,
        touched_parts,
    })
}

fn find_inline_field_end(
    children: &[OoxmlNode],
    start: usize,
) -> Option<(Option<usize>, usize, String)> {
    let mut depth = 0usize;
    let mut sep_idx = None;
    let mut instr = String::new();

    for (scan, node) in children.iter().enumerate().skip(start) {
        let Some(el) = node.as_element() else {
            continue;
        };

        if !is_run_like(el) {
            continue;
        }

        for rc in &el.children {
            let Some(re) = rc.as_element() else {
                continue;
            };

            if re.kind == NodeKind::FldChar || re.is_wml("fldChar") {
                match re.wml_attr("fldCharType") {
                    Some("begin") => depth += 1,
                    Some("separate") if depth == 1 && sep_idx.is_none() => sep_idx = Some(scan),
                    Some("end") => {
                        depth = depth.saturating_sub(1);

                        if depth == 0 {
                            return Some((sep_idx, scan, instr));
                        }
                    }
                    _ => {}
                }
            } else if (re.kind == NodeKind::InstrText || re.is_wml("instrText"))
                && depth == 1
                && sep_idx.is_none()
            {
                for t in &re.children {
                    if let Some(txt) = t.as_text() {
                        instr.push_str(&txt.value);
                    }
                }
            }
        }
    }

    None
}

fn run_starts_field(node: &OoxmlNode) -> bool {
    node.as_element().is_some_and(|run| {
        is_run_like(run)
            && run.children.iter().any(|c| {
                c.as_element().is_some_and(|e| {
                    (e.kind == NodeKind::FldChar || e.is_wml("fldChar"))
                        && e.wml_attr("fldCharType") == Some("begin")
                })
            })
    })
}

fn unlink_zotero_fields_in_para(children: &[OoxmlNode]) -> (Vec<OoxmlNode>, usize) {
    let mut out = Vec::with_capacity(children.len());
    let mut idx = 0usize;
    let mut unlinked = 0usize;

    while idx < children.len() {
        if !run_starts_field(&children[idx]) {
            out.push(children[idx].clone());
            idx += 1;
            continue;
        }

        if let Some((sep_idx, end_idx, instr)) = find_inline_field_end(children, idx)
            && is_zotero_instr_text(&instr)
        {
            unlinked += 1;

            if let Some(sep) = sep_idx {
                out.extend_from_slice(&children[sep + 1..end_idx]);
            }
            idx = end_idx + 1;
        } else {
            out.push(children[idx].clone());
            idx += 1;
        }
    }

    (out, unlinked)
}

fn run_is_bibl_chrome(run: &OoxmlElement, depth: &mut usize, seen_sep: &mut bool) -> bool {
    let mut is_chrome = false;

    for rc in &run.children {
        let Some(re) = rc.as_element() else {
            continue;
        };

        if re.kind == NodeKind::FldChar || re.is_wml("fldChar") {
            is_chrome = true;

            match re.wml_attr("fldCharType") {
                Some("begin") => *depth += 1,
                Some("separate") if *depth == 1 => *seen_sep = true,
                Some("end") => *depth = depth.saturating_sub(1),
                _ => {}
            }
        } else if (re.kind == NodeKind::InstrText || re.is_wml("instrText"))
            && *depth >= 1
            && !*seen_sep
        {
            is_chrome = true;
        }
    }

    is_chrome
}

fn strip_zotero_bibl_chrome(nodes: &[OoxmlNode], start: usize, end: usize) -> Vec<OoxmlNode> {
    let mut out = Vec::with_capacity(nodes.len());
    out.extend_from_slice(&nodes[..start]);
    let mut depth = 0usize;
    let mut seen_sep = false;

    for node in &nodes[start..=end] {
        let Some(para) = node.as_element() else {
            out.push(node.clone());
            continue;
        };

        if para.kind != NodeKind::Paragraph {
            out.push(node.clone());
            continue;
        }

        let mut kept = Vec::with_capacity(para.children.len());

        for ch in &para.children {
            let Some(run) = ch.as_element() else {
                kept.push(ch.clone());
                continue;
            };

            if !is_run_like(run) {
                if seen_sep || depth == 0 {
                    kept.push(ch.clone());
                }
                continue;
            }

            if !run_is_bibl_chrome(run, &mut depth, &mut seen_sep) && (seen_sep || depth == 0) {
                kept.push(ch.clone());
            }
        }

        out.push(OoxmlNode::Element(para.with_children(kept)));
    }

    out.extend_from_slice(&nodes[end + 1..]);
    out
}

fn unlink_zotero_in_elem(elem: &Arc<OoxmlElement>, unlinked: &mut usize) -> Arc<OoxmlElement> {
    if elem.kind == NodeKind::Paragraph {
        let (next_children, count) = unlink_zotero_fields_in_para(&elem.children);
        *unlinked += count;

        return if count > 0 {
            elem.with_children(next_children)
        } else {
            Arc::clone(elem)
        };
    }

    let mut changed = false;
    let mut next_children = Vec::with_capacity(elem.children.len());

    for ch in &elem.children {
        if let Some(ce) = ch.as_element() {
            let before = *unlinked;
            let next_ce = unlink_zotero_in_elem(ce, unlinked);

            if *unlinked != before || !Arc::ptr_eq(&next_ce, ce) {
                changed = true;
            }
            next_children.push(OoxmlNode::Element(next_ce));
        } else {
            next_children.push(ch.clone());
        }
    }

    if changed {
        elem.with_children(next_children)
    } else {
        Arc::clone(elem)
    }
}

pub(in super::super) fn apply_unlink_zotero_fields(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
) -> Result<AppliedOpSummary, StoreRejection> {
    let mut part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let mut unlinked = 0usize;

    if target_part == pkg.main_part_id() {
        let mut bibs = scan_zotero_bibliographies(pkg);
        bibs.sort_by_key(|a| std::cmp::Reverse(a.start_para_idx));

        for bib in bibs {
            if let Some(container) = find_element_indexed(&part, index, bib.container_id).cloned() {
                let stripped = strip_zotero_bibl_chrome(
                    &container.children,
                    bib.start_para_idx,
                    bib.end_para_idx,
                );
                part = replace_element_in_part(
                    &part,
                    index,
                    bib.container_id,
                    container.with_children(stripped),
                )?;
                unlinked += 1;
            }
        }
    }

    let next_root = unlink_zotero_in_elem(&part.root, &mut unlinked);

    if unlinked == 0 {
        return Ok(AppliedOpSummary {
            impact: ImpactClass::TextLocal,
            dirty_nodes: Vec::new(),
            created_nodes: Vec::new(),
            deleted_nodes: Vec::new(),
            touched_parts: Vec::new(),
        });
    }

    let updated = OoxmlPart {
        part_id: part.part_id,
        content_type: part.content_type,
        root: next_root,
    };
    commit_part_to_package(pkg, index, updated);

    Ok(AppliedOpSummary {
        impact: ImpactClass::FlowStructural,
        dirty_nodes: Vec::new(),
        created_nodes: Vec::new(),
        deleted_nodes: Vec::new(),
        touched_parts: vec![target_part.clone()],
    })
}
