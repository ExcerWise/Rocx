use super::{
    ACCEPTED_RUN_PROPERTIES, ADDITIVE_RUN_PROPERTIES, AppliedOpSummary, Arc, BTreeSet,
    DocLanguageRewriteCtx, ElementMeta, EmphasisMark, FontVariationCoord, ImpactClass,
    MAX_KERNING_HALF_PT, MAX_VARIATION_AXES, NamespaceBinding, NodeId, NodeIdAllocator, NodeKind,
    OoxmlAttribute, OoxmlElement, OoxmlNode, OoxmlPackage, OoxmlPart, OoxmlProperty,
    OpenTypeFeatureSettings, PartId, PartIndex, ROCX_EXT_NS, RubySpec, RunLanguageSpec,
    RunTypographySpec, SetRunLanguageInput, SetRunTypographyInput, StoreRejection,
    TypographyPrefixes, W14_TYPO_LOCALS, WmlBuilder, XmlNamespace, build_rocx_font_vars_elem,
    build_w14_typography_elems, check_inline_range_not_locked, clone_subtree_fresh_ids,
    commit_part_to_package, elem_utf16_len, find_rpr, is_ppr, is_run_like,
    is_transparent_inline_wrapper, paragraph_touches_revision_span, paragraph_utf16_len,
    replace_element_in_part, require_paragraph_editable, resolve_typography_prefixes,
    rewrite_run_language, rewrite_run_rpr, sdt_content_index, sdt_own_lock_state,
    sort_property_children, split_paragraph_runs_at, subtree_has_revision_markup,
    validate_inline_plain_text, validate_non_empty_xml, validate_optional_lang_tag,
    validate_properties, wrap_run_rpr,
};

pub(super) fn ensure_root_typography_namespaces(
    part: OoxmlPart,
    prefixes: &TypographyPrefixes,
    needs_w14: bool,
    needs_rocx: bool,
) -> OoxmlPart {
    if !needs_w14 && !needs_rocx {
        return part;
    }
    let root = &part.root;
    let mut bindings = root.namespace_bindings().to_vec();
    let mut bindings_changed = false;
    let mut ensure_binding = |prefix: &str, ns: XmlNamespace| {
        if !bindings
            .iter()
            .any(|b| b.prefix == prefix && b.namespace == ns)
        {
            bindings.push(NamespaceBinding {
                prefix: prefix.to_owned(),
                namespace: ns,
            });
            bindings_changed = true;
        }
    };
    ensure_binding(&prefixes.mc, XmlNamespace::Mc);
    if needs_w14 {
        ensure_binding(&prefixes.w14, XmlNamespace::W14);
    }
    if needs_rocx {
        ensure_binding(&prefixes.rocx, XmlNamespace::from_uri(ROCX_EXT_NS));
    }

    let mut attrs = root.attributes.to_vec();
    let existing_ignorable = attrs
        .iter()
        .position(|a| a.namespace == XmlNamespace::Mc && a.local_name.as_ref() == "Ignorable");
    let mut tokens: Vec<String> = existing_ignorable
        .map(|idx| {
            attrs[idx]
                .value
                .split_whitespace()
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default();
    let mut ignorable_changed = existing_ignorable.is_none();
    for (needed, tok) in [
        (needs_w14, prefixes.w14.as_str()),
        (needs_rocx, prefixes.rocx.as_str()),
    ] {
        if needed && !tokens.iter().any(|t| t == tok) {
            tokens.push(tok.to_owned());
            ignorable_changed = true;
        }
    }
    if !bindings_changed && !ignorable_changed {
        return part;
    }
    if ignorable_changed {
        let joined = tokens.join(" ");
        let mc_attr = OoxmlAttribute::new(
            XmlNamespace::Mc,
            "Ignorable",
            (!prefixes.mc.is_empty()).then(|| Arc::from(prefixes.mc.as_str())),
            joined,
        );
        match existing_ignorable {
            Some(idx) => attrs[idx] = mc_attr,
            None => attrs.push(mc_attr),
        }
    }
    let custom_prefix = root.meta.as_deref().and_then(|m| m.custom_prefix.clone());
    let next_root = Arc::new(OoxmlElement {
        id: root.id,
        kind: root.kind,
        prefix_tag: root.prefix_tag,
        namespace: root.namespace.clone(),
        local_name: Arc::clone(&root.local_name),
        meta: ElementMeta::from_parts(custom_prefix, Arc::from(bindings)),
        attributes: attrs.into_boxed_slice(),
        children: root.children.clone(),
    });
    OoxmlPart {
        part_id: part.part_id,
        content_type: part.content_type,
        root: next_root,
    }
}

pub(super) fn filter_rpr_typography_children(
    prior_children: &[OoxmlNode],
    clear_ot: bool,
    clear_vars: bool,
    clear_scale: bool,
    clear_kern: bool,
    extra_capacity: usize,
) -> Vec<OoxmlNode> {
    let rocx_ns = XmlNamespace::from_uri(ROCX_EXT_NS);
    let mut out = Vec::with_capacity(prior_children.len() + extra_capacity);
    for child in prior_children {
        let Some(ce) = child.as_element() else {
            out.push(child.clone());
            continue;
        };
        let drop_w14 = clear_ot
            && ce.namespace == XmlNamespace::W14
            && W14_TYPO_LOCALS.contains(&ce.local_name.as_ref());
        let drop_rocx =
            clear_vars && ce.namespace == rocx_ns && ce.local_name.as_ref() == "fontVars";
        let drop_w = clear_scale && ce.is_wml("w");
        let drop_kern = clear_kern && ce.is_wml("kern");
        if drop_w14 || drop_rocx || drop_w || drop_kern {
            continue;
        }
        out.push(child.clone());
    }
    out
}

pub(super) fn rewrite_run_typography(
    run: &Arc<OoxmlElement>,
    spec: &RunTypographySpec<'_>,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Result<Arc<OoxmlElement>, StoreRejection> {
    let existing_rpr = find_rpr(run).map(|(_, e)| e);
    if existing_rpr.is_some_and(|r| subtree_has_revision_markup(r)) {
        return Err(StoreRejection::TrackedChangesUnsupported);
    }
    let prior_children = existing_rpr.map_or(&[][..], |r| &r.children);
    let mut next_rpr_children = filter_rpr_typography_children(
        prior_children,
        spec.opentype.is_some(),
        spec.variations.is_some(),
        spec.char_scale_pct.is_some(),
        spec.kerning_min_half_pt.is_some(),
        8,
    );
    if let Some(Some(pct)) = spec.char_scale_pct {
        next_rpr_children.push(OoxmlNode::Element(builder.generic_wml(
            alloc.alloc(),
            "w",
            vec![builder.attr("val", pct.to_string())],
            Vec::new(),
        )));
    }
    if let Some(Some(hp)) = spec.kerning_min_half_pt {
        next_rpr_children.push(OoxmlNode::Element(builder.generic_wml(
            alloc.alloc(),
            "kern",
            vec![builder.attr("val", hp.to_string())],
            Vec::new(),
        )));
    }
    if let Some(ot) = spec.opentype {
        next_rpr_children.extend(build_w14_typography_elems(ot, &spec.prefixes.w14, alloc));
    }
    if let Some(vars) = spec.variations
        && !vars.is_empty()
    {
        next_rpr_children.push(OoxmlNode::Element(build_rocx_font_vars_elem(
            vars,
            &spec.prefixes.rocx,
            alloc,
        )));
    }
    let sorted = sort_property_children("rPr", next_rpr_children);
    Ok(wrap_run_rpr(run, existing_rpr, sorted, builder, alloc))
}

pub(super) fn rewrite_runs_in_range<F>(
    children: &[OoxmlNode],
    range_start: usize,
    range_end: usize,
    rewrite_run: &mut F,
) -> Result<Vec<OoxmlNode>, StoreRejection>
where
    F: FnMut(&Arc<OoxmlElement>) -> Result<Arc<OoxmlElement>, StoreRejection>,
{
    let mut cursor = 0usize;
    let mut out = Vec::with_capacity(children.len());

    for child in children {
        let Some(ce) = child.as_element() else {
            out.push(child.clone());
            continue;
        };
        if is_ppr(ce) {
            out.push(child.clone());
            continue;
        }
        let len = elem_utf16_len(ce);
        let c_start = cursor;
        let c_end = cursor + len;
        cursor = c_end;

        let overlaps = len > 0 && c_start >= range_start && c_end <= range_end;
        if is_run_like(ce) && overlaps {
            out.push(OoxmlNode::Element(rewrite_run(ce)?));
        } else if (ce.kind == NodeKind::Hyperlink
            || ce.kind == NodeKind::FldSimple
            || is_transparent_inline_wrapper(ce))
            && c_start < range_end
            && c_end > range_start
        {
            let nested = rewrite_runs_in_range(
                &ce.children,
                range_start.saturating_sub(c_start),
                (range_end - c_start).min(len),
                rewrite_run,
            )?;
            out.push(OoxmlNode::Element(ce.with_children(nested)));
        } else if (ce.kind == NodeKind::ContentControl || ce.is_wml("sdt"))
            && c_start < range_end
            && c_end > range_start
            && let Some(content_idx) = sdt_content_index(ce)
            && let Some(content) = ce.children[content_idx].as_element()
        {
            let nested = rewrite_runs_in_range(
                &content.children,
                range_start.saturating_sub(c_start),
                (range_end - c_start).min(len),
                rewrite_run,
            )?;
            let mut next_sdt_children = ce.children.to_vec();
            next_sdt_children[content_idx] = OoxmlNode::Element(content.with_children(nested));
            out.push(OoxmlNode::Element(ce.with_children(next_sdt_children)));
        } else {
            out.push(child.clone());
        }
    }
    Ok(out)
}

pub(super) fn apply_set_run_properties(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    op_data: (NodeId, usize, usize, &[OoxmlProperty]),
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    let (paragraph_id, start, end, properties) = op_data;
    if start >= end {
        return Err(StoreRejection::InvalidArgs(
            "SetRunProperties requires start < end".to_owned(),
        ));
    }
    validate_properties(
        properties,
        &ACCEPTED_RUN_PROPERTIES,
        &ADDITIVE_RUN_PROPERTIES,
    )?;
    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let para = require_paragraph_editable(&part, index, paragraph_id, start, end, true)?;
    let builder = WmlBuilder::for_part(&part);

    let split_start = split_paragraph_runs_at(para, start, &builder, alloc)?;
    let split_both = split_paragraph_runs_at(&split_start, end, &builder, alloc)?;
    let updated_children = rewrite_runs_in_range(&split_both.children, start, end, &mut |run| {
        rewrite_run_rpr(run, properties, &builder, alloc)
    })?;
    let updated_para = split_both.with_children(updated_children);
    let updated_part = replace_element_in_part(&part, index, paragraph_id, updated_para)?;
    commit_part_to_package(pkg, index, updated_part);

    Ok(AppliedOpSummary {
        impact: ImpactClass::ParagraphLocal,
        dirty_nodes: vec![paragraph_id],
        created_nodes: Vec::new(),
        deleted_nodes: Vec::new(),
        touched_parts: vec![target_part.clone()],
    })
}

pub(super) fn apply_set_run_language(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    input: &SetRunLanguageInput<'_>,
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    if input.start >= input.end {
        return Err(StoreRejection::InvalidArgs(
            "SetRunLanguage requires start < end".to_owned(),
        ));
    }
    validate_optional_lang_tag("lang", input.lang.map(|o| o.as_deref()))?;
    validate_optional_lang_tag("east_asia", input.east_asia.map(|o| o.as_deref()))?;
    validate_optional_lang_tag("bidi", input.bidi.map(|o| o.as_deref()))?;

    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let para = require_paragraph_editable(
        &part,
        index,
        input.paragraph_id,
        input.start,
        input.end,
        true,
    )?;
    let builder = WmlBuilder::for_part(&part);

    let split_start = split_paragraph_runs_at(para, input.start, &builder, alloc)?;
    let split_both = split_paragraph_runs_at(&split_start, input.end, &builder, alloc)?;
    let spec = RunLanguageSpec {
        lang: input.lang.map(|o| o.as_deref()),
        east_asia: input.east_asia.map(|o| o.as_deref()),
        bidi: input.bidi.map(|o| o.as_deref()),
        no_proof: input.no_proof,
    };
    let updated_children =
        rewrite_runs_in_range(&split_both.children, input.start, input.end, &mut |run| {
            rewrite_run_language(run, &spec, &builder, alloc)
        })?;
    let updated_para = split_both.with_children(updated_children);
    let updated_part = replace_element_in_part(&part, index, input.paragraph_id, updated_para)?;
    commit_part_to_package(pkg, index, updated_part);

    Ok(AppliedOpSummary {
        impact: ImpactClass::ParagraphLocal,
        dirty_nodes: vec![input.paragraph_id],
        created_nodes: Vec::new(),
        deleted_nodes: Vec::new(),
        touched_parts: vec![target_part.clone()],
    })
}

pub(super) fn is_elem_content_or_data_locked(elem: &OoxmlElement) -> bool {
    if elem.kind != NodeKind::ContentControl && !elem.is_wml("sdt") {
        return false;
    }
    let lock = sdt_own_lock_state(elem);
    lock.content_locked || lock.data_bound
}

pub(super) fn rewrite_container_children_language(
    elem: &Arc<OoxmlElement>,
    in_locked_sdt: bool,
    ctx: &mut DocLanguageRewriteCtx<'_>,
) -> Result<Arc<OoxmlElement>, StoreRejection> {
    if matches!(
        elem.kind,
        NodeKind::RunProperties | NodeKind::ParagraphProperties | NodeKind::Text
    ) {
        return Ok(Arc::clone(elem));
    }
    let mut changed = false;
    let mut next_children: Vec<OoxmlNode> = Vec::with_capacity(elem.children.len());
    for child in &elem.children {
        let OoxmlNode::Element(ce) = child else {
            next_children.push(child.clone());
            continue;
        };
        let next_ce = rewrite_document_language_subtree(ce, in_locked_sdt, ctx)?;
        if !Arc::ptr_eq(&next_ce, ce) {
            changed = true;
        }
        next_children.push(OoxmlNode::Element(next_ce));
    }
    if changed {
        Ok(elem.with_children(next_children))
    } else {
        Ok(Arc::clone(elem))
    }
}

pub(super) fn rewrite_paragraph_language(
    para: &Arc<OoxmlElement>,
    in_locked_sdt: bool,
    ctx: &mut DocLanguageRewriteCtx<'_>,
) -> Result<Arc<OoxmlElement>, StoreRejection> {
    let len = paragraph_utf16_len(para);
    let updated_para = if len > 0 {
        if paragraph_touches_revision_span(para, 0, len) {
            return Err(StoreRejection::TrackedChangesUnsupported);
        }
        if in_locked_sdt {
            return Err(StoreRejection::ContentControlLocked);
        }
        check_inline_range_not_locked(para, 0, len)?;
        let updated_children = rewrite_runs_in_range(&para.children, 0, len, &mut |run| {
            rewrite_run_language(run, &ctx.spec, ctx.builder, ctx.alloc)
        })?;
        ctx.dirty_nodes.push(para.id);
        para.with_children(updated_children)
    } else {
        Arc::clone(para)
    };
    rewrite_container_children_language(&updated_para, in_locked_sdt, ctx)
}

pub(super) fn rewrite_document_language_subtree(
    elem: &Arc<OoxmlElement>,
    in_locked_sdt: bool,
    ctx: &mut DocLanguageRewriteCtx<'_>,
) -> Result<Arc<OoxmlElement>, StoreRejection> {
    let locked = in_locked_sdt || is_elem_content_or_data_locked(elem);
    if elem.kind == NodeKind::Paragraph {
        return rewrite_paragraph_language(elem, locked, ctx);
    }
    rewrite_container_children_language(elem, locked, ctx)
}

pub(super) fn apply_set_document_language(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    spec: RunLanguageSpec<'_>,
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    validate_optional_lang_tag("lang", spec.lang)?;
    validate_optional_lang_tag("east_asia", spec.east_asia)?;
    validate_optional_lang_tag("bidi", spec.bidi)?;

    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let builder = WmlBuilder::for_part(&part);
    let mut ctx = DocLanguageRewriteCtx {
        spec,
        builder: &builder,
        alloc,
        dirty_nodes: Vec::new(),
    };
    let next_root = rewrite_document_language_subtree(&part.root, false, &mut ctx)?;
    if ctx.dirty_nodes.is_empty() {
        return Ok(AppliedOpSummary {
            impact: ImpactClass::ParagraphLocal,
            dirty_nodes: Vec::new(),
            created_nodes: Vec::new(),
            deleted_nodes: Vec::new(),
            touched_parts: Vec::new(),
        });
    }
    let updated_part = OoxmlPart {
        part_id: part.part_id.clone(),
        content_type: part.content_type.clone(),
        root: next_root,
    };
    commit_part_to_package(pkg, index, updated_part);

    Ok(AppliedOpSummary {
        impact: ImpactClass::Global,
        dirty_nodes: ctx.dirty_nodes,
        created_nodes: Vec::new(),
        deleted_nodes: Vec::new(),
        touched_parts: vec![target_part.clone()],
    })
}

pub(super) fn validate_set_run_typography(
    input: &SetRunTypographyInput<'_>,
) -> Result<(), StoreRejection> {
    if input.start >= input.end {
        return Err(StoreRejection::InvalidArgs(
            "SetRunTypography requires start < end".to_owned(),
        ));
    }
    if let Some(Some(pct)) = input.char_scale_pct
        && !(1..=600).contains(&pct)
    {
        return Err(StoreRejection::InvalidArgs(format!(
            "character scale {pct}% must be in 1..=600"
        )));
    }
    if let Some(Some(hp)) = input.kerning_min_half_pt
        && hp > MAX_KERNING_HALF_PT
    {
        return Err(StoreRejection::InvalidArgs(format!(
            "kerning threshold {hp} half-points must be in 0..={MAX_KERNING_HALF_PT}"
        )));
    }
    if let Some(vars) = input.variations {
        validate_axes(vars)?;
    }
    Ok(())
}

fn validate_axes(vars: &[FontVariationCoord]) -> Result<(), StoreRejection> {
    if vars.len() > MAX_VARIATION_AXES {
        return Err(StoreRejection::InvalidArgs(format!(
            "variable font axis count {} exceeds MAX_VARIATION_AXES ({MAX_VARIATION_AXES})",
            vars.len()
        )));
    }
    let mut seen = BTreeSet::new();
    for coord in vars {
        FontVariationCoord::new(coord.tag, coord.value)
            .map_err(|err| StoreRejection::InvalidArgs(err.to_string()))?;
        if !seen.insert(coord.tag) {
            return Err(StoreRejection::InvalidArgs(format!(
                "duplicate variation axis tag `{}`",
                coord.tag_str()
            )));
        }
    }
    Ok(())
}

pub(super) fn apply_set_run_typography(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    input: &SetRunTypographyInput<'_>,
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    validate_set_run_typography(input)?;

    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let para = require_paragraph_editable(
        &part,
        index,
        input.paragraph_id,
        input.start,
        input.end,
        true,
    )?;
    let builder = WmlBuilder::for_part(&part);
    let prefixes = resolve_typography_prefixes(&part.root);

    let split_start = split_paragraph_runs_at(para, input.start, &builder, alloc)?;
    let split_both = split_paragraph_runs_at(&split_start, input.end, &builder, alloc)?;
    let spec = RunTypographySpec {
        opentype: input.opentype.map(OpenTypeFeatureSettings::sanitized),
        variations: input.variations,
        char_scale_pct: input.char_scale_pct,
        kerning_min_half_pt: input.kerning_min_half_pt,
        prefixes: &prefixes,
    };
    let updated_children =
        rewrite_runs_in_range(&split_both.children, input.start, input.end, &mut |run| {
            rewrite_run_typography(run, &spec, &builder, alloc)
        })?;
    let updated_para = split_both.with_children(updated_children);
    let updated_part = replace_element_in_part(&part, index, input.paragraph_id, updated_para)?;
    let needs_w14 = spec.opentype.is_some_and(|ot| !ot.is_default());
    let needs_rocx = spec.variations.is_some_and(|v| !v.is_empty());
    let final_part =
        ensure_root_typography_namespaces(updated_part, &prefixes, needs_w14, needs_rocx);
    commit_part_to_package(pkg, index, final_part);

    Ok(AppliedOpSummary {
        impact: ImpactClass::ParagraphLocal,
        dirty_nodes: vec![input.paragraph_id],
        created_nodes: Vec::new(),
        deleted_nodes: Vec::new(),
        touched_parts: vec![target_part.clone()],
    })
}

pub(super) fn rewrite_run_emphasis_mark(
    run: &Arc<OoxmlElement>,
    mark: EmphasisMark,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Result<Arc<OoxmlElement>, StoreRejection> {
    let existing_rpr = find_rpr(run).map(|(_, e)| e);
    if existing_rpr.is_some_and(|r| subtree_has_revision_markup(r)) {
        return Err(StoreRejection::TrackedChangesUnsupported);
    }
    let prior_children = existing_rpr.map_or(&[][..], |r| &r.children);
    let mut next: Vec<OoxmlNode> = prior_children
        .iter()
        .filter(|c| !c.as_element().is_some_and(|e| e.is_wml("em")))
        .cloned()
        .collect();
    if mark != EmphasisMark::None {
        next.push(OoxmlNode::Element(builder.generic_wml(
            alloc.alloc(),
            "em",
            vec![builder.attr("val", mark.as_wml())],
            Vec::new(),
        )));
    }
    let sorted = sort_property_children("rPr", next);
    Ok(wrap_run_rpr(run, existing_rpr, sorted, builder, alloc))
}

pub(super) fn apply_set_emphasis_mark(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    (paragraph_id, start, end, mark): (NodeId, usize, usize, EmphasisMark),
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    if start >= end {
        return Err(StoreRejection::InvalidArgs(
            "SetEmphasisMark requires start < end".to_owned(),
        ));
    }
    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let para = require_paragraph_editable(&part, index, paragraph_id, start, end, true)?;
    let builder = WmlBuilder::for_part(&part);
    let split_start = split_paragraph_runs_at(para, start, &builder, alloc)?;
    let split_both = split_paragraph_runs_at(&split_start, end, &builder, alloc)?;
    let updated_children = rewrite_runs_in_range(&split_both.children, start, end, &mut |run| {
        rewrite_run_emphasis_mark(run, mark, &builder, alloc)
    })?;
    let updated_para = split_both.with_children(updated_children);
    let updated_part = replace_element_in_part(&part, index, paragraph_id, updated_para)?;
    commit_part_to_package(pkg, index, updated_part);

    Ok(AppliedOpSummary {
        impact: ImpactClass::ParagraphLocal,
        dirty_nodes: vec![paragraph_id],
        created_nodes: Vec::new(),
        deleted_nodes: Vec::new(),
        touched_parts: vec![target_part.clone()],
    })
}

pub(super) fn validate_ruby_spec(spec: &RubySpec) -> Result<(), StoreRejection> {
    validate_inline_plain_text("ruby rt_text", &spec.rt_text)?;
    if spec.rt_text.is_empty() {
        return Err(StoreRejection::InvalidArgs(
            "ruby rt_text cannot be empty".to_owned(),
        ));
    }
    if let Some(ref base) = spec.base_text {
        validate_inline_plain_text("ruby base_text", base)?;
        if base.is_empty() {
            return Err(StoreRejection::InvalidArgs(
                "ruby base_text cannot be empty when provided".to_owned(),
            ));
        }
    }
    if spec.hps == 0 || spec.hps > 3276 || spec.hps_base_text == 0 || spec.hps_base_text > 3276 {
        return Err(StoreRejection::InvalidArgs(
            "ruby hps/hps_base_text must be in 1..=3276 half-points".to_owned(),
        ));
    }
    if spec.hps_raise > 3276 {
        return Err(StoreRejection::InvalidArgs(
            "ruby hps_raise must be in 0..=3276 half-points".to_owned(),
        ));
    }
    validate_non_empty_xml("ruby lid", &spec.lid)?;
    Ok(())
}

pub(super) fn build_ruby_pr_elem(
    spec: &RubySpec,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    let mk = |name: &str, val: &str, alloc: &mut NodeIdAllocator| {
        OoxmlNode::Element(builder.generic_wml(
            alloc.alloc(),
            name,
            vec![builder.attr("val", val)],
            Vec::new(),
        ))
    };
    let hps_s = spec.hps.to_string();
    let raise_s = spec.hps_raise.to_string();
    let base_s = spec.hps_base_text.to_string();
    let children = vec![
        mk("rubyAlign", spec.align.as_wml(), alloc),
        mk("hps", &hps_s, alloc),
        mk("hpsRaise", &raise_s, alloc),
        mk("hpsBaseText", &base_s, alloc),
        mk("lid", &spec.lid, alloc),
    ];
    builder.elem(
        alloc.alloc(),
        NodeKind::RubyProperties,
        "rubyPr",
        Vec::new(),
        children,
    )
}

pub(super) fn build_ruby_content_run(
    text: &str,
    size_hp: u16,
    template_rpr: Option<&Arc<OoxmlElement>>,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    let mut rpr_children: Vec<OoxmlNode> = template_rpr
        .map(|r| {
            r.children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .filter(|e| !e.is_wml("sz") && !e.is_wml("szCs"))
                .map(|e| OoxmlNode::Element(clone_subtree_fresh_ids(e, alloc)))
                .collect()
        })
        .unwrap_or_default();
    let hp_str = size_hp.to_string();
    rpr_children.push(OoxmlNode::Element(builder.generic_wml(
        alloc.alloc(),
        "sz",
        vec![builder.attr("val", hp_str.as_str())],
        Vec::new(),
    )));
    rpr_children.push(OoxmlNode::Element(builder.generic_wml(
        alloc.alloc(),
        "szCs",
        vec![builder.attr("val", hp_str.as_str())],
        Vec::new(),
    )));
    let sorted_rpr = sort_property_children("rPr", rpr_children);
    let rpr = builder.elem(
        alloc.alloc(),
        NodeKind::RunProperties,
        "rPr",
        Vec::new(),
        sorted_rpr,
    );
    let t_elem = builder.text_elem(alloc, text);
    builder.elem(
        alloc.alloc(),
        NodeKind::Run,
        "r",
        Vec::new(),
        vec![OoxmlNode::Element(rpr), OoxmlNode::Element(t_elem)],
    )
}

pub(super) fn build_ruby_elem(
    spec: &RubySpec,
    base_text: &str,
    template_rpr: Option<&Arc<OoxmlElement>>,
    existing_base: Option<Arc<OoxmlElement>>,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    let ruby_pr = build_ruby_pr_elem(spec, builder, alloc);
    let rt_run = build_ruby_content_run(&spec.rt_text, spec.hps, template_rpr, builder, alloc);
    let rt = builder.elem(
        alloc.alloc(),
        NodeKind::RubyText,
        "rt",
        Vec::new(),
        vec![OoxmlNode::Element(rt_run)],
    );
    let ruby_base = existing_base.unwrap_or_else(|| {
        let base_run =
            build_ruby_content_run(base_text, spec.hps_base_text, template_rpr, builder, alloc);
        builder.elem(
            alloc.alloc(),
            NodeKind::RubyBase,
            "rubyBase",
            Vec::new(),
            vec![OoxmlNode::Element(base_run)],
        )
    });
    builder.elem(
        alloc.alloc(),
        NodeKind::Ruby,
        "ruby",
        Vec::new(),
        vec![
            OoxmlNode::Element(ruby_pr),
            OoxmlNode::Element(rt),
            OoxmlNode::Element(ruby_base),
        ],
    )
}

pub(crate) fn apply_style_typography(
    part: OoxmlPart,
    id: &str,
    typography: &crate::StyleTypography,
    alloc: &mut NodeIdAllocator,
) -> Result<OoxmlPart, StoreRejection> {
    let vars = typography.coordinates()?;
    validate_axes(&vars)?;
    let prefixes = resolve_typography_prefixes(&part.root);
    let builder = WmlBuilder::for_part(&part);
    let mut children = part.root.children.to_vec();
    for child in &mut children {
        let Some(style) = child.as_element() else {
            continue;
        };
        if !style.is_wml("style") || style.wml_attr("styleId") != Some(id) {
            continue;
        }
        let spec = RunTypographySpec {
            opentype: Some(typography.features.sanitized()),
            variations: Some(&vars),
            char_scale_pct: None,
            kerning_min_half_pt: None,
            prefixes: &prefixes,
        };
        let updated = rewrite_run_typography(style, &spec, &builder, alloc)?;
        *child = OoxmlNode::Element(
            updated.with_children(sort_property_children("style", updated.children.to_vec())),
        );
        break;
    }
    let part = OoxmlPart {
        root: part.root.with_children(children),
        ..part
    };
    Ok(ensure_root_typography_namespaces(
        part,
        &prefixes,
        !typography.features.is_default(),
        !vars.is_empty(),
    ))
}
