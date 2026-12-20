use super::{
    AppliedOpSummary, Arc, ContentControlKind, ContentControlListItem, ContentControlLock,
    FormValidationRule, ImpactClass, NodeId, NodeIdAllocator, NodeKind, OoxmlElement, OoxmlNode,
    OoxmlPackage, OoxmlSignatureProvider, PartId, PartIndex, ROCX_EXT_NS, SDT_PR_SEQUENCE,
    SdtContentUpdate, SdtFormProps, SdtPropsUpdateArgs, StoreRejection, WmlBuilder, XmlNamespace,
    allocate_unique_sdt_id, ancestor_sdt_lock, authorize_signature_sdt_provider,
    build_form_validation_elem, build_kind_pr_elem, build_placeholder_elem,
    build_updated_sdt_content, check_block_subtree_removable, check_signature_sdt_target,
    collect_drawing_rel_ids, collect_subtree_ids, commit_part_to_package, elem_is_signature_marker,
    ensure_ns_bindings_if_absent, extract_sdt_display_text, find_element_indexed, find_sdt_pr,
    gc_removed_drawing_rel, has_revision_ancestor, is_signature_sdt, is_valid_block_container,
    read_placeholder_text, replace_element_in_part, sdt_content_index, sdt_is_locked,
    subtree_has_locked_sdt, subtree_has_revision_markup, validate_form_rule_definition,
    validate_inline_plain_text, validate_non_empty_xml, validate_sdt_kind_inputs,
};

pub(super) fn is_rocx_form_validation_elem(elem: &OoxmlElement) -> bool {
    elem.namespace.as_str() == ROCX_EXT_NS && elem.local_name.as_ref() == "formValidation"
}

pub(super) fn is_sdt_type_elem(elem: &OoxmlElement) -> bool {
    matches!(
        elem.kind,
        NodeKind::ContentControlText
            | NodeKind::ContentControlCheckbox
            | NodeKind::ContentControlDropDownList
            | NodeKind::ContentControlComboBox
            | NodeKind::ContentControlDate
            | NodeKind::ContentControlPicture
    ) || elem.is_wml("richText")
        || elem.is_wml("text")
        || elem.is_wml("picture")
        || elem.is_wml("date")
        || elem.is_wml("dropDownList")
        || elem.is_wml("comboBox")
        || elem.is_wml("group")
        || elem.is_wml("equation")
        || elem.is_wml("citation")
        || elem.is_wml("bibliography")
        || elem.is_wml("docPartObj")
        || elem.is_wml("docPartList")
        || elem.is_w14("checkbox")
        || (elem.namespace == XmlNamespace::W15
            && matches!(
                elem.local_name.as_ref(),
                "repeatingSection" | "repeatingSectionItem"
            ))
        || elem_is_signature_marker(elem)
}

pub(super) fn sdt_pr_seq_rank(elem: &OoxmlElement) -> usize {
    if is_rocx_form_validation_elem(elem) {
        return SDT_PR_SEQUENCE.len() + 1;
    }
    if elem.kind == NodeKind::RunProperties || elem.is_wml("rPr") {
        return 0;
    }
    if elem.kind == NodeKind::ContentControlDataBinding || elem.is_wml("dataBinding") {
        return 8;
    }
    if elem.namespace == XmlNamespace::Wml
        && let Some(pos) = SDT_PR_SEQUENCE
            .iter()
            .position(|&name| name == elem.local_name.as_ref())
    {
        return pos;
    }
    SDT_PR_SEQUENCE.len()
}

pub(super) fn insert_sdt_pr_child_in_schema_order(
    children: &mut Vec<OoxmlNode>,
    node: Arc<OoxmlElement>,
) {
    let rank = sdt_pr_seq_rank(&node);
    let pos = children
        .iter()
        .position(|c| c.as_element().is_none_or(|e| sdt_pr_seq_rank(e) > rank))
        .unwrap_or(children.len());
    children.insert(pos, OoxmlNode::Element(node));
}

pub(super) fn validate_sdt_props_update_args(
    args: &SdtPropsUpdateArgs<'_>,
) -> Result<(), StoreRejection> {
    if let Some(Some(a)) = args.alias {
        validate_non_empty_xml("SDT alias", a)?;
        validate_inline_plain_text("SDT alias", a)?;
    }
    if let Some(Some(t)) = args.tag {
        validate_non_empty_xml("SDT tag", t)?;
        validate_inline_plain_text("SDT tag", t)?;
    }
    if let Some(Some(p)) = args.placeholder {
        validate_non_empty_xml("SDT placeholder", p)?;
        validate_inline_plain_text("SDT placeholder", p)?;
    }
    if let Some(Some(rule)) = args.validation {
        validate_form_rule_definition(rule).map_err(StoreRejection::InvalidArgs)?;
    }
    if let Some(k) = args.kind {
        validate_sdt_kind_inputs(k)?;
    }
    Ok(())
}

pub(super) fn update_pr_scalar_wml(
    pr_children: &mut Vec<OoxmlNode>,
    local_name: &str,
    val: Option<&str>,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) {
    pr_children.retain(|n| n.as_element().is_none_or(|e| !e.is_wml(local_name)));
    if let Some(v) = val {
        insert_sdt_pr_child_in_schema_order(
            pr_children,
            builder.generic_wml(
                alloc.alloc(),
                local_name,
                vec![builder.attr("val", v)],
                Vec::new(),
            ),
        );
    }
}

pub(super) fn apply_placeholder_pr_update(
    pr_children: &mut Vec<OoxmlNode>,
    opt_ph: Option<&str>,
    can_activate_placeholder: bool,
    prev_showing_placeholder: bool,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Option<String> {
    pr_children.retain(|n| n.as_element().is_none_or(|e| !e.is_wml("placeholder")));
    match opt_ph {
        Some(ph_val) if !ph_val.is_empty() => {
            insert_sdt_pr_child_in_schema_order(
                pr_children,
                build_placeholder_elem(ph_val, builder, alloc),
            );
            if can_activate_placeholder {
                if !pr_children
                    .iter()
                    .any(|n| n.as_element().is_some_and(|e| e.is_wml("showingPlcHdr")))
                {
                    insert_sdt_pr_child_in_schema_order(
                        pr_children,
                        builder.generic_wml(alloc.alloc(), "showingPlcHdr", Vec::new(), Vec::new()),
                    );
                }
                return Some(ph_val.to_owned());
            }
            pr_children.retain(|n| n.as_element().is_none_or(|e| !e.is_wml("showingPlcHdr")));
            if prev_showing_placeholder {
                return Some(String::new());
            }
            None
        }
        _ => {
            pr_children.retain(|n| n.as_element().is_none_or(|e| !e.is_wml("showingPlcHdr")));
            if prev_showing_placeholder {
                Some(String::new())
            } else {
                None
            }
        }
    }
}

pub(super) fn apply_set_content_control_properties(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    args: &SdtPropsUpdateArgs<'_>,
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    validate_sdt_props_update_args(args)?;
    let sdt_id = args.sdt_id;

    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let sdt = find_element_indexed(&part, index, sdt_id)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    if sdt.kind != NodeKind::ContentControl {
        return Err(StoreRejection::InvalidOperation(
            "SetContentControlProperties target must be a content control".to_owned(),
        ));
    }
    if matches!(args.kind, Some(ContentControlKind::SignatureLine)) {
        authorize_signature_sdt_provider(args.signature_provider)?;
    }
    check_signature_sdt_target(&sdt, args.signature_provider)?;
    if has_revision_ancestor(&part, index, sdt_id) || subtree_has_revision_markup(&sdt) {
        return Err(StoreRejection::TrackedChangesUnsupported);
    }
    let anc = ancestor_sdt_lock(&part, index, sdt_id);
    if anc.content_locked || anc.wrapper_locked || anc.data_bound {
        return Err(StoreRejection::ContentControlLocked);
    }

    let prev_props = parse_sdt_form_props(&sdt);
    let (current_kind, _) = read_sdt_kind_and_meta(&sdt);
    let effective_kind = args.kind.unwrap_or(&current_kind);
    let current_text_empty = extract_sdt_display_text(&sdt).is_empty();
    let can_activate_placeholder = !matches!(
        effective_kind,
        ContentControlKind::Checkbox { .. } | ContentControlKind::Picture
    ) && (prev_props.showing_placeholder || current_text_empty);
    let builder = WmlBuilder::for_part(&part);
    let mut pr_children: Vec<OoxmlNode> = find_sdt_pr(&sdt)
        .map(|(_, pr)| pr.children.to_vec())
        .unwrap_or_default();

    if let Some(opt_alias) = args.alias {
        update_pr_scalar_wml(
            &mut pr_children,
            "alias",
            opt_alias.as_deref(),
            &builder,
            alloc,
        );
    }
    if let Some(opt_tag) = args.tag {
        update_pr_scalar_wml(&mut pr_children, "tag", opt_tag.as_deref(), &builder, alloc);
    }
    if let Some(next_lock) = args.lock {
        update_pr_scalar_wml(
            &mut pr_children,
            "lock",
            next_lock.as_wml_str(),
            &builder,
            alloc,
        );
    }
    let placeholder_content_override = args.placeholder.and_then(|opt_ph| {
        apply_placeholder_pr_update(
            &mut pr_children,
            opt_ph.as_deref(),
            can_activate_placeholder,
            prev_props.showing_placeholder,
            &builder,
            alloc,
        )
    });
    if let Some(opt_tab) = args.tab_index {
        let tab_str = opt_tab.map(|t| t.to_string());
        update_pr_scalar_wml(
            &mut pr_children,
            "tabIndex",
            tab_str.as_deref(),
            &builder,
            alloc,
        );
    }

    let next_required = args.required.unwrap_or(prev_props.required);
    let next_validation = match args.validation {
        Some(v) => v.clone(),
        None => prev_props.validation.clone(),
    };
    let has_validation = next_required
        || next_validation
            .as_ref()
            .is_some_and(|r| !matches!(r, FormValidationRule::None));
    if args.required.is_some() || args.validation.is_some() {
        pr_children.retain(|n| {
            n.as_element()
                .is_none_or(|e| !is_rocx_form_validation_elem(e))
        });
        if let Some(val_elem) =
            build_form_validation_elem(next_required, next_validation.as_ref(), alloc)
        {
            insert_sdt_pr_child_in_schema_order(&mut pr_children, val_elem);
        }
    }

    let mut needs_w14_ns = false;
    let mut needs_w15_ns = false;
    if let Some(next_kind) = args.kind {
        pr_children.retain(|n| n.as_element().is_none_or(|e| !is_sdt_type_elem(e)));
        insert_sdt_pr_child_in_schema_order(
            &mut pr_children,
            build_kind_pr_elem(next_kind, &builder, alloc),
        );
        if matches!(next_kind, ContentControlKind::Checkbox { .. }) {
            needs_w14_ns = true;
        }
        if matches!(
            next_kind,
            ContentControlKind::RepeatingSection { .. } | ContentControlKind::RepeatingSectionItem
        ) {
            needs_w15_ns = true;
        }
    }

    if !pr_children
        .iter()
        .any(|n| n.as_element().is_some_and(|e| e.is_wml("id")))
    {
        let sdt_num_id = allocate_unique_sdt_id(&part);
        insert_sdt_pr_child_in_schema_order(
            &mut pr_children,
            builder.generic_wml(
                alloc.alloc(),
                "id",
                vec![builder.attr("val", sdt_num_id.to_string())],
                Vec::new(),
            ),
        );
    }

    let mut next_sdt = match find_sdt_pr(&sdt) {
        Some((pr_idx, pr_elem)) => {
            let mut ch = sdt.children.to_vec();
            ch[pr_idx] = OoxmlNode::Element(pr_elem.with_children(pr_children));
            sdt.with_children(ch)
        }
        None => {
            let new_pr = builder.elem(
                alloc.alloc(),
                NodeKind::ContentControlProperties,
                "sdtPr",
                Vec::new(),
                pr_children,
            );
            let mut ch = Vec::with_capacity(sdt.children.len() + 1);
            ch.push(OoxmlNode::Element(new_pr));
            ch.extend(sdt.children.iter().cloned());
            sdt.with_children(ch)
        }
    };

    if let Some(replacement_txt) = placeholder_content_override
        && let Some(content_idx) = sdt_content_index(&next_sdt)
        && let Some(content) = next_sdt.children[content_idx].as_element()
    {
        let (updated_content, _) = build_updated_sdt_content(
            &part,
            index,
            &SdtContentUpdate {
                sdt: &next_sdt,
                content,
                value_text: &replacement_txt,
                allow_newlines: false,
            },
            &builder,
            alloc,
        )?;
        let mut ch = next_sdt.children.to_vec();
        ch[content_idx] = OoxmlNode::Element(updated_content);
        next_sdt = next_sdt.with_children(ch);
    }

    let mut extra_ns: Vec<(&'static str, XmlNamespace)> = Vec::new();
    if needs_w14_ns {
        extra_ns.push(("w14", XmlNamespace::W14));
    }
    if needs_w15_ns {
        extra_ns.push(("w15", XmlNamespace::W15));
    }
    if has_validation {
        extra_ns.push(("rocx", XmlNamespace::from_uri(ROCX_EXT_NS)));
    }
    if !extra_ns.is_empty() {
        next_sdt = ensure_ns_bindings_if_absent(&part, next_sdt, &extra_ns);
    }

    let updated_part = replace_element_in_part(&part, index, sdt_id, next_sdt)?;
    commit_part_to_package(pkg, index, updated_part);

    Ok(AppliedOpSummary {
        impact: ImpactClass::ParagraphLocal,
        dirty_nodes: vec![sdt_id],
        created_nodes: Vec::new(),
        deleted_nodes: Vec::new(),
        touched_parts: vec![target_part.clone()],
    })
}

pub(super) fn apply_remove_content_control(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    sdt_id: NodeId,
    keep_content: bool,
    signature_provider: Option<&dyn OoxmlSignatureProvider>,
) -> Result<AppliedOpSummary, StoreRejection> {
    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let sdt = find_element_indexed(&part, index, sdt_id)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    if sdt.kind != NodeKind::ContentControl {
        return Err(StoreRejection::InvalidOperation(
            "RemoveContentControl target must be a content control".to_owned(),
        ));
    }
    check_signature_sdt_target(&sdt, signature_provider)?;
    if has_revision_ancestor(&part, index, sdt_id) || subtree_has_revision_markup(&sdt) {
        return Err(StoreRejection::TrackedChangesUnsupported);
    }
    let anc = ancestor_sdt_lock(&part, index, sdt_id);
    if anc.wrapper_locked
        || anc.content_locked
        || anc.data_bound
        || sdt_is_locked(&sdt, true, false)
    {
        return Err(StoreRejection::ContentControlLocked);
    }

    let loc = index.location(sdt_id).ok_or(StoreRejection::NodeNotFound)?;
    let parent_id = loc.parent.ok_or(StoreRejection::NodeNotFound)?;
    let parent = find_element_indexed(&part, index, parent_id)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();

    let mut old_rel_ids = Vec::new();
    let mut next_children = parent.children.to_vec();
    let deleted = if keep_content {
        let kept_nodes = sdt_content_index(&sdt)
            .and_then(|i| sdt.children[i].as_element())
            .map_or_else(Vec::new, |c| c.children.to_vec());
        if is_valid_block_container(&parent) && kept_nodes.is_empty() {
            let _ = check_block_subtree_removable(&part, index, &sdt, parent_id, loc.story_root)?;
        }
        next_children.splice(loc.child_index..=loc.child_index, kept_nodes);
        vec![sdt_id]
    } else {
        if let Some(idx) = sdt_content_index(&sdt)
            && let Some(content) = sdt.children[idx].as_element()
            && subtree_has_locked_sdt(content)
        {
            return Err(StoreRejection::ContentControlLocked);
        }
        collect_drawing_rel_ids(&sdt, &mut old_rel_ids);
        let mut doomed = if is_valid_block_container(&parent) {
            check_block_subtree_removable(&part, index, &sdt, parent_id, loc.story_root)?
        } else {
            let mut ids = Vec::new();
            collect_subtree_ids(&sdt, &mut ids);
            ids
        };
        if doomed.is_empty() {
            doomed.push(sdt_id);
        }
        next_children.remove(loc.child_index);
        doomed
    };

    let updated_part =
        replace_element_in_part(&part, index, parent_id, parent.with_children(next_children))?;
    commit_part_to_package(pkg, index, updated_part.clone());

    let mut touched_parts = vec![target_part.clone()];
    for old_rid in old_rel_ids {
        gc_removed_drawing_rel(
            pkg,
            &updated_part,
            target_part,
            &old_rid,
            &mut touched_parts,
        )?;
    }

    let impact = if is_valid_block_container(&parent) {
        ImpactClass::FlowStructural
    } else {
        ImpactClass::ParagraphLocal
    };
    Ok(AppliedOpSummary {
        impact,
        dirty_nodes: vec![parent_id],
        created_nodes: Vec::new(),
        deleted_nodes: deleted,
        touched_parts,
    })
}

/// Parses `<w:lock>`, `<w:placeholder>`, `<w:showingPlcHdr>`, `<w:tabIndex>`, and `<rocx:formValidation>` from `<w:sdt>`.
#[must_use]
pub fn parse_sdt_form_props(sdt: &OoxmlElement) -> SdtFormProps {
    let mut out = SdtFormProps {
        lock: ContentControlLock::Unlocked,
        placeholder: None,
        showing_placeholder: false,
        tab_index: None,
        required: false,
        validation: None,
    };
    let Some((_, pr)) = find_sdt_pr(sdt) else {
        return out;
    };
    out.placeholder = read_placeholder_text(pr);
    for child in &pr.children {
        let Some(ce) = child.as_element() else {
            continue;
        };
        if ce.is_wml("lock")
            && let Some(val) = ce.wml_attr("val")
        {
            out.lock = match val {
                "sdtLocked" => ContentControlLock::SdtLocked,
                "contentLocked" => ContentControlLock::ContentLocked,
                "sdtContentLocked" => ContentControlLock::SdtContentLocked,
                _ => ContentControlLock::Unlocked,
            };
        } else if ce.is_wml("showingPlcHdr")
            && ce
                .wml_attr("val")
                .is_none_or(|v| v == "1" || v.eq_ignore_ascii_case("true"))
        {
            out.showing_placeholder = true;
        } else if ce.is_wml("tabIndex")
            && let Some(val) = ce.wml_attr("val")
            && let Ok(idx) = val.trim().parse::<u32>()
        {
            out.tab_index = Some(idx);
        } else if is_rocx_form_validation_elem(ce) {
            parse_rocx_form_validation_attrs(ce, &mut out);
        }
    }
    out
}

pub(super) fn parse_rocx_form_validation_attrs(elem: &OoxmlElement, out: &mut SdtFormProps) {
    out.required = elem
        .attr(&XmlNamespace::None, "required")
        .is_some_and(|v| v == "1" || v.eq_ignore_ascii_case("true"));
    let rule = match elem.attr(&XmlNamespace::None, "rule") {
        Some("email") => Some(FormValidationRule::Email),
        Some("phone") => Some(FormValidationRule::Phone),
        Some("zipCode") => Some(
            elem.attr(&XmlNamespace::None, "country")
                .and_then(rocx_contracts::PostalCountry::parse)
                .map_or(FormValidationRule::ZipCode, FormValidationRule::PostalCode),
        ),
        Some("numberRange") => {
            let min = elem
                .attr(&XmlNamespace::None, "min")
                .and_then(|s| s.parse::<f64>().ok())
                .filter(|v| v.is_finite());
            let max = elem
                .attr(&XmlNamespace::None, "max")
                .and_then(|s| s.parse::<f64>().ok())
                .filter(|v| v.is_finite());
            Some(FormValidationRule::NumberRange { min, max })
        }
        Some("regex") => {
            elem.attr(&XmlNamespace::None, "pattern")
                .map(|pat| FormValidationRule::Regex {
                    pattern: pat.to_owned(),
                    message: elem.attr(&XmlNamespace::None, "message").map(str::to_owned),
                })
        }
        _ => None,
    };
    if let Some(r) = rule
        && r.validate().is_ok()
    {
        out.validation = Some(r);
    }
}

pub(super) fn is_non_form_gallery_sdt(sdt: &OoxmlElement) -> bool {
    let Some((_, pr)) = find_sdt_pr(sdt) else {
        return false;
    };
    pr.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .any(|ce| {
            if ce.is_wml("equation")
                || ce.is_wml("bibliography")
                || ce.is_wml("citation")
                || ce.is_wml("group")
            {
                return true;
            }
            ce.is_wml("docPartObj")
                && ce
                    .children
                    .iter()
                    .filter_map(OoxmlNode::as_element)
                    .any(|g| {
                        g.is_wml("docPartGallery")
                            && g.wml_attr("val").is_some_and(|v| {
                                matches!(
                                    v,
                                    "Table of Contents"
                                        | "Table of Figures"
                                        | "Index"
                                        | "Bibliography"
                                        | "Cover Pages"
                                        | "Equations"
                                        | "Watermarks"
                                        | "Page Numbers"
                                )
                            })
                    })
        })
}

/// Returns `true` when `<w:sdt>` is a user-fillable form content control rather than a gallery
/// or digital signature control.
#[must_use]
pub fn is_form_eligible_sdt(sdt: &OoxmlElement) -> bool {
    !is_signature_sdt(sdt) && !is_non_form_gallery_sdt(sdt)
}

pub(super) fn find_picture_alt_in_elem(elem: &OoxmlElement, depth: usize) -> Option<String> {
    if depth > 24 {
        return None;
    }
    if elem.kind == NodeKind::DrawingDocPr
        && let Some(descr) = elem
            .attr(&XmlNamespace::None, "descr")
            .map(str::trim)
            .filter(|s| !s.is_empty())
    {
        return Some(descr.to_owned());
    }
    let mut cnv_fallback = None;
    for ce in elem.children.iter().filter_map(OoxmlNode::as_element) {
        if let Some(found) = find_picture_alt_in_elem(ce, depth + 1) {
            return Some(found);
        }
        if ce.namespace == XmlNamespace::Pic
            && ce.local_name.as_ref() == "cNvPr"
            && let Some(descr) = ce
                .attr(&XmlNamespace::None, "descr")
                .map(str::trim)
                .filter(|s| !s.is_empty())
        {
            cnv_fallback = Some(descr.to_owned());
        }
    }
    cnv_fallback
}

pub(super) fn sdt_contains_picture_blip(elem: &OoxmlElement, depth: usize) -> bool {
    if depth > 24 {
        return false;
    }
    if elem.kind == NodeKind::PictureBlip || elem.kind == NodeKind::Drawing {
        return true;
    }
    elem.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .any(|ce| sdt_contains_picture_blip(ce, depth + 1))
}

pub(super) fn parse_doc_part_meta(elem: &OoxmlElement) -> (Option<String>, Option<String>, bool) {
    let mut gallery = None;
    let mut category = None;
    let mut unique = false;
    for ch in elem.children.iter().filter_map(OoxmlNode::as_element) {
        if ch.is_wml("docPartGallery") {
            gallery = ch.wml_attr("val").map(str::to_owned);
        } else if ch.is_wml("docPartCategory") {
            category = ch.wml_attr("val").map(str::to_owned);
        } else if ch.is_wml("docPartUnique") {
            unique = true;
        }
    }
    (gallery, category, unique)
}

pub(super) fn read_sdt_kind_and_meta(sdt: &OoxmlElement) -> (ContentControlKind, Option<String>) {
    let Some((_, pr)) = find_sdt_pr(sdt) else {
        return (ContentControlKind::RichText, None);
    };
    for ce in pr.children.iter().filter_map(OoxmlNode::as_element) {
        match ce.kind {
            NodeKind::ContentControlText => return (ContentControlKind::PlainText, None),
            NodeKind::ContentControlPicture => return (ContentControlKind::Picture, None),
            NodeKind::ContentControlCheckbox => {
                let checked = ce
                    .children
                    .iter()
                    .filter_map(OoxmlNode::as_element)
                    .find(|e| e.kind == NodeKind::ContentControlChecked || e.is_w14("checked"))
                    .and_then(|e| {
                        e.attr(&XmlNamespace::W14, "val")
                            .or_else(|| e.attr(&XmlNamespace::None, "val"))
                    })
                    .is_some_and(|v| v == "1" || v.eq_ignore_ascii_case("true"));
                return (ContentControlKind::Checkbox { checked }, None);
            }
            NodeKind::ContentControlDropDownList | NodeKind::ContentControlComboBox => {
                let combo_box =
                    ce.kind == NodeKind::ContentControlComboBox || ce.is_wml("comboBox");
                let items = ce
                    .children
                    .iter()
                    .filter_map(OoxmlNode::as_element)
                    .filter(|i| i.kind == NodeKind::ContentControlListItem || i.is_wml("listItem"))
                    .map(|i| ContentControlListItem {
                        display_text: i.wml_attr("displayText").unwrap_or("").to_owned(),
                        value: i
                            .wml_attr("value")
                            .or_else(|| i.wml_attr("displayText"))
                            .unwrap_or("")
                            .to_owned(),
                    })
                    .collect();
                return (ContentControlKind::Dropdown { items, combo_box }, None);
            }
            NodeKind::ContentControlDate => {
                let full_date = ce
                    .wml_attr("fullDate")
                    .or_else(|| ce.attr(&XmlNamespace::None, "fullDate"))
                    .map(str::to_owned);
                let format = ce
                    .children
                    .iter()
                    .filter_map(OoxmlNode::as_element)
                    .find(|e| {
                        e.kind == NodeKind::ContentControlDateFormat || e.is_wml("dateFormat")
                    })
                    .and_then(|e| e.wml_attr("val"))
                    .map(str::to_owned);
                let locale = ce
                    .children
                    .iter()
                    .filter_map(OoxmlNode::as_element)
                    .find(|e| e.kind == NodeKind::ContentControlLid || e.is_wml("lid"))
                    .and_then(|e| e.wml_attr("val"))
                    .map(str::to_owned);
                return (ContentControlKind::Date { format, locale }, full_date);
            }
            _ if elem_is_signature_marker(ce) => return (ContentControlKind::SignatureLine, None),
            _ if ce.is_wml("richText") => return (ContentControlKind::RichText, None),
            _ if ce.is_wml("text") => return (ContentControlKind::PlainText, None),
            _ if ce.is_wml("picture") => return (ContentControlKind::Picture, None),
            _ if ce.is_wml("group") => return (ContentControlKind::Group, None),
            _ if ce.is_wml("equation") => return (ContentControlKind::Equation, None),
            _ if ce.is_wml("citation") => return (ContentControlKind::Citation, None),
            _ if ce.is_wml("bibliography") => return (ContentControlKind::Bibliography, None),
            _ if ce.is_wml("docPartObj") => {
                let (gallery, category, unique) = parse_doc_part_meta(ce);
                return (
                    ContentControlKind::DocPartObj {
                        gallery,
                        category,
                        unique,
                    },
                    None,
                );
            }
            _ if ce.is_wml("docPartList") => {
                let (gallery, category, unique) = parse_doc_part_meta(ce);
                return (
                    ContentControlKind::DocPartList {
                        gallery,
                        category,
                        unique,
                    },
                    None,
                );
            }
            _ if ce.namespace == XmlNamespace::W15
                && ce.local_name.as_ref() == "repeatingSection" =>
            {
                let section_title = ce
                    .children
                    .iter()
                    .filter_map(OoxmlNode::as_element)
                    .find(|c| {
                        c.namespace == XmlNamespace::W15 && c.local_name.as_ref() == "sectionTitle"
                    })
                    .and_then(|c| {
                        c.attr(&XmlNamespace::W15, "val")
                            .or_else(|| c.attr(&XmlNamespace::None, "val"))
                    })
                    .map(str::to_owned);
                let allow_insert_delete = !ce
                    .children
                    .iter()
                    .filter_map(OoxmlNode::as_element)
                    .any(|c| {
                        c.namespace == XmlNamespace::W15
                            && c.local_name.as_ref() == "doNotAllowInsertDeleteSection"
                            && c.attr(&XmlNamespace::W15, "val")
                                .is_none_or(|v| v != "0" && !v.eq_ignore_ascii_case("false"))
                    });
                return (
                    ContentControlKind::RepeatingSection {
                        section_title,
                        allow_insert_delete,
                    },
                    None,
                );
            }
            _ if ce.namespace == XmlNamespace::W15
                && ce.local_name.as_ref() == "repeatingSectionItem" =>
            {
                return (ContentControlKind::RepeatingSectionItem, None);
            }
            _ => {}
        }
    }
    (ContentControlKind::RichText, None)
}
