use super::{
    Arc, AuthorColorIndex, BTreeMap, BTreeSet, BlockWalkCtx, FormValidationRule, LegacyFormField,
    LegacyFormKind, MAX_INLINE_DEPTH, MAX_MARKUP_AUTHORS, MAX_MARKUP_SCAN_NODES, MarkupFilter,
    MarkupViewMode, MceContext, MceScope, NodeId, NodeKind, OoxmlElement, OoxmlNode, OoxmlPackage,
    PartId, PlainTextScan, REL_TYPE_SUBDOCUMENT, RevisionKind, SdtKind, SdtMetadata, SdtTextScan,
    StoryBlock, StoryParagraph, TargetMode, XmlNamespace, effective_p_pr_for_mode, find_wml_child,
    find_wml_val, is_form_eligible_sdt, on_off_is_true, parse_sdt_form_props,
    validate_form_field_value,
};

pub(super) fn scan_part_for_markup(
    root: &OoxmlElement,
    visited_nodes: &mut usize,
    authors: &mut BTreeSet<String>,
    comment_authors: &mut BTreeMap<String, String>,
) {
    let mut stack = vec![root];
    while let Some(elem) = stack.pop() {
        if *visited_nodes >= MAX_MARKUP_SCAN_NODES {
            break;
        }
        *visited_nodes += 1;
        record_elem_markup_metadata(elem, authors, comment_authors);
        for child in elem.children.iter().rev() {
            if let Some(ce) = child.as_element() {
                stack.push(ce);
            }
        }
    }
}

pub(super) fn record_elem_markup_metadata(
    elem: &OoxmlElement,
    authors: &mut BTreeSet<String>,
    comment_authors: &mut BTreeMap<String, String>,
) {
    let is_comment = elem.kind == NodeKind::Comment
        || (elem.namespace == XmlNamespace::Wml && elem.local_name.as_ref() == "comment");
    if is_comment {
        let author = elem_author_opt(elem);
        if let Some(a) = author
            && authors.len() < MAX_MARKUP_AUTHORS
        {
            authors.insert(a.to_owned());
        }
        if let Some(id) = elem_wml_id_opt(elem)
            && comment_authors.len() < MAX_MARKUP_AUTHORS
        {
            comment_authors.insert(id.to_owned(), author.unwrap_or("").to_owned());
        }
        return;
    }
    if is_revision_author_elem(elem)
        && let Some(a) = elem_author_opt(elem)
        && authors.len() < MAX_MARKUP_AUTHORS
    {
        authors.insert(a.to_owned());
    }
}

pub(super) fn is_revision_author_elem(elem: &OoxmlElement) -> bool {
    matches!(
        elem.kind,
        NodeKind::RevisionInsert
            | NodeKind::RevisionDelete
            | NodeKind::RevisionMoveFrom
            | NodeKind::RevisionMoveTo
    ) || (elem.namespace == XmlNamespace::Wml
        && matches!(
            elem.local_name.as_ref(),
            "ins"
                | "del"
                | "moveFrom"
                | "moveTo"
                | "rPrChange"
                | "pPrChange"
                | "tblPrChange"
                | "tblPrExChange"
                | "trPrChange"
                | "tcPrChange"
                | "sectPrChange"
                | "tblGridChange"
                | "numberingChange"
                | "cellIns"
                | "cellDel"
                | "cellMerge"
                | "customXmlInsRangeStart"
                | "customXmlDelRangeStart"
                | "customXmlMoveFromRangeStart"
                | "customXmlMoveToRangeStart"
        ))
}

pub(super) fn compute_markup_catalog_digest(
    author_colors: &BTreeMap<String, AuthorColorIndex>,
    comment_authors: &BTreeMap<String, String>,
) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    let mix = |hash: &mut u64, bytes: &[u8]| {
        for &b in bytes {
            *hash ^= u64::from(b);
            *hash = hash.wrapping_mul(0x0100_0000_01b3);
        }
    };
    mix(&mut h, &(author_colors.len() as u64).to_le_bytes());
    for (author, color) in author_colors {
        mix(&mut h, &(author.len() as u64).to_le_bytes());
        mix(&mut h, author.as_bytes());
        mix(&mut h, &[color.0]);
    }
    mix(&mut h, &(comment_authors.len() as u64).to_le_bytes());
    for (id, author) in comment_authors {
        mix(&mut h, &(id.len() as u64).to_le_bytes());
        mix(&mut h, id.as_bytes());
        mix(&mut h, &(author.len() as u64).to_le_bytes());
        mix(&mut h, author.as_bytes());
    }
    h
}

/// Walks a block container (`w:body`, `w:hdr`, `w:ftr`, `w:tc`, `w:txbxContent`) recursively,
/// flattening `NodeKind::ContentControl` and final-markup revision wrappers.
#[must_use]
pub fn walk_story_blocks(
    part_id: &PartId,
    container: &OoxmlElement,
) -> (Vec<StoryBlock>, Option<Arc<OoxmlElement>>) {
    walk_story_blocks_for_mode(
        part_id,
        container,
        MarkupViewMode::NoMarkup,
        &MarkupFilter::default(),
    )
}

/// Walks a block container recursively using the requested [`MarkupViewMode`] and [`MarkupFilter`],
/// resolving `<w:subDoc>` `External` target paths from `pkg` without performing filesystem I/O.
#[must_use]
pub fn walk_story_blocks_with_package_for_mode(
    pkg: &OoxmlPackage,
    part_id: &PartId,
    container: &OoxmlElement,
    mode: MarkupViewMode,
    filter: &MarkupFilter,
) -> (Vec<StoryBlock>, Option<Arc<OoxmlElement>>) {
    let scope = MceScope::from_part_and_container(pkg.part(part_id), container);
    let (mut blocks, trailing) =
        walk_story_blocks_with_scope_for_mode(part_id, container, mode, filter, &scope);
    for blk in &mut blocks {
        if let StoryBlock::SubDocument {
            rel_id,
            target_path,
            ..
        } = blk
            && let Some(rel) = pkg.relationships().find_by_id(Some(part_id), rel_id)
            && rel.rel_type == REL_TYPE_SUBDOCUMENT
            && rel.target_mode == TargetMode::External
        {
            target_path.clone_from(&rel.raw_target);
        }
    }
    (blocks, trailing)
}

/// Walks a block container recursively using the requested [`MarkupViewMode`] and [`MarkupFilter`].
#[must_use]
pub fn walk_story_blocks_for_mode(
    part_id: &PartId,
    container: &OoxmlElement,
    mode: MarkupViewMode,
    filter: &MarkupFilter,
) -> (Vec<StoryBlock>, Option<Arc<OoxmlElement>>) {
    let scope = MceScope::from_part_and_container(None, container);
    walk_story_blocks_with_scope_for_mode(part_id, container, mode, filter, &scope)
}

/// Walks a block container recursively using an explicit ancestor [`MceScope`].
#[must_use]
pub fn walk_story_blocks_with_scope_for_mode(
    part_id: &PartId,
    container: &OoxmlElement,
    mode: MarkupViewMode,
    filter: &MarkupFilter,
    scope: &MceScope,
) -> (Vec<StoryBlock>, Option<Arc<OoxmlElement>>) {
    let mut blocks = Vec::new();
    let mut trailing_sect_pr = None;
    let mut active_sdts = Vec::new();
    let mut pending_bm_starts = Vec::new();
    let mut pending_bm_ends = Vec::new();
    let mut ctx = BlockWalkCtx {
        part_id,
        mode,
        filter,
        mce: MceContext::standard(),
        active_sdts: &mut active_sdts,
        blocks: &mut blocks,
        trailing_sect_pr: &mut trailing_sect_pr,
        pending_bm_starts: &mut pending_bm_starts,
        pending_bm_ends: &mut pending_bm_ends,
    };
    ctx.walk_children(&container.children, 0, None, false, scope);
    if !pending_bm_ends.is_empty()
        && let Some(StoryBlock::Paragraph(last_p)) = blocks
            .iter_mut()
            .rev()
            .find(|b| matches!(b, StoryBlock::Paragraph(_)))
    {
        last_p.trailing_block_bookmark_ends.extend(pending_bm_ends);
    }
    (blocks, trailing_sect_pr)
}

/// Walks blocks inside a `<w:tc>` table cell (used by Task 6).
#[must_use]
pub fn walk_table_cell_blocks(part_id: &PartId, cell: &OoxmlElement) -> Vec<StoryBlock> {
    walk_story_blocks(part_id, cell).0
}

/// Walks blocks inside a `<w:tc>` table cell using the requested [`MarkupViewMode`]
/// and an explicit parent [`MceScope`] (including `<w:document>`/`<w:body>`/wrapper declarations).
#[must_use]
pub fn walk_table_cell_blocks_with_scope_for_mode(
    part_id: &PartId,
    cell: &OoxmlElement,
    mode: MarkupViewMode,
    filter: &MarkupFilter,
    scope: &MceScope,
) -> Vec<StoryBlock> {
    walk_story_blocks_with_scope_for_mode(part_id, cell, mode, filter, scope).0
}

/// Walks blocks inside a `<w:tc>` table cell using the requested [`MarkupViewMode`].
#[must_use]
pub fn walk_table_cell_blocks_for_mode(
    part_id: &PartId,
    cell: &OoxmlElement,
    mode: MarkupViewMode,
    filter: &MarkupFilter,
) -> Vec<StoryBlock> {
    walk_story_blocks_for_mode(part_id, cell, mode, filter).0
}

pub(super) fn find_sect_pr_child(p_pr: Option<&OoxmlElement>) -> Option<Arc<OoxmlElement>> {
    p_pr?
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|c| c.is_wml("sectPr"))
        .cloned()
}

pub(super) fn build_story_paragraph(
    part_id: &PartId,
    elem: &Arc<OoxmlElement>,
    active_sdts: &[SdtMetadata],
    mode: MarkupViewMode,
    enclosing_block_rev: Option<(RevisionKind, Option<String>)>,
    block_allow_del_text: bool,
    mce_scope: MceScope,
) -> StoryParagraph {
    let p_pr = elem
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|c| c.kind == NodeKind::ParagraphProperties || c.is_wml("pPr"))
        .cloned();
    let effective_p_pr = effective_p_pr_for_mode(p_pr.as_deref(), mode);
    let sect_pr =
        find_sect_pr_child(effective_p_pr).or_else(|| find_sect_pr_child(p_pr.as_deref()));
    StoryParagraph {
        part_id: part_id.clone(),
        element: Arc::clone(elem),
        p_pr,
        sect_pr,
        enclosing_sdts: active_sdts.to_vec(),
        enclosing_block_rev,
        block_allow_del_text,
        leading_block_bookmarks: Vec::new(),
        trailing_block_bookmark_ends: Vec::new(),
        mce_scope,
    }
}

pub(crate) fn block_revision_kind(elem: &OoxmlElement) -> Option<RevisionKind> {
    match elem.kind {
        NodeKind::RevisionInsert => Some(RevisionKind::Insertion),
        NodeKind::RevisionMoveTo => Some(RevisionKind::MoveTo),
        NodeKind::RevisionDelete => Some(RevisionKind::Deletion),
        NodeKind::RevisionMoveFrom => Some(RevisionKind::MoveFrom),
        NodeKind::Generic if elem.namespace == XmlNamespace::Wml => {
            match elem.local_name.as_ref() {
                "ins" => Some(RevisionKind::Insertion),
                "moveTo" => Some(RevisionKind::MoveTo),
                "del" => Some(RevisionKind::Deletion),
                "moveFrom" => Some(RevisionKind::MoveFrom),
                _ => None,
            }
        }
        _ => None,
    }
}

pub(crate) fn elem_author_opt(elem: &OoxmlElement) -> Option<&str> {
    elem.wml_attr("author")
        .or_else(|| elem.attr(&XmlNamespace::None, "author"))
}

pub(super) fn elem_wml_id_opt(elem: &OoxmlElement) -> Option<&str> {
    elem.wml_attr("id")
        .or_else(|| elem.attr(&XmlNamespace::None, "id"))
}

pub(crate) fn rev_author_visible(elem: &OoxmlElement, filter: &MarkupFilter) -> bool {
    filter.is_author_visible(elem_author_opt(elem).unwrap_or(""))
}

pub(super) fn is_transparent_block_wrapper(elem: &OoxmlElement) -> bool {
    elem.namespace == XmlNamespace::Wml
        && matches!(
            elem.local_name.as_ref(),
            "ins" | "moveTo" | "customXml" | "smartTag" | "sdt" | "sdtContent"
        )
}

pub(super) fn find_sdt_content(sdt: &OoxmlElement) -> Option<&OoxmlElement> {
    sdt.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|c| c.kind == NodeKind::ContentControlContent || c.is_wml("sdtContent"))
        .map(Arc::as_ref)
}

/// Parses `<w:sdtPr>` metadata from a `NodeKind::ContentControl` element.
#[must_use]
pub fn parse_sdt_metadata(sdt: &OoxmlElement) -> Option<SdtMetadata> {
    let form_props = parse_sdt_form_props(sdt);
    let is_form_eligible = is_form_eligible_sdt(sdt);
    let sdt_pr = sdt
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|c| c.kind == NodeKind::ContentControlProperties || c.is_wml("sdtPr"));
    let Some(pr) = sdt_pr else {
        return Some(SdtMetadata {
            node_id: sdt.id,
            alias: None,
            tag: None,
            showing_placeholder: form_props.showing_placeholder,
            kind: SdtKind::RichText,
            form_props,
            is_form_eligible,
            block_full_text: None,
            block_has_picture: false,
        });
    };

    let alias = find_wml_val(pr, "alias").map(Arc::from);
    let tag = find_wml_val(pr, "tag").map(Arc::from);
    let showing_placeholder = pr
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .any(|c| c.is_wml("showingPlcHdr") && c.wml_attr("val").is_none_or(on_off_is_true));
    let kind = classify_sdt_kind(pr, sdt);

    Some(SdtMetadata {
        node_id: sdt.id,
        alias,
        tag,
        showing_placeholder,
        kind,
        form_props,
        is_form_eligible,
        block_full_text: None,
        block_has_picture: false,
    })
}

pub(super) fn classify_sdt_kind(pr: &OoxmlElement, sdt: &OoxmlElement) -> SdtKind {
    for child in &pr.children {
        let Some(ce) = child.as_element() else {
            continue;
        };
        match ce.kind {
            NodeKind::ContentControlCheckbox => return parse_sdt_checkbox(ce),
            NodeKind::ContentControlDate => return parse_sdt_date(ce),
            NodeKind::ContentControlDropDownList => return parse_sdt_dropdown(ce, sdt, false),
            NodeKind::ContentControlComboBox => return parse_sdt_dropdown(ce, sdt, true),
            NodeKind::ContentControlPicture => return SdtKind::Picture,
            NodeKind::ContentControlText => return SdtKind::PlainText,
            _ if ce.is_w14("checkbox") => return parse_sdt_checkbox(ce),
            _ if ce.is_wml("date") => return parse_sdt_date(ce),
            _ if ce.is_wml("dropDownList") => return parse_sdt_dropdown(ce, sdt, false),
            _ if ce.is_wml("comboBox") => return parse_sdt_dropdown(ce, sdt, true),
            _ if ce.is_wml("picture") => return SdtKind::Picture,
            _ if ce.is_wml("text") => return SdtKind::PlainText,
            _ if ce.is_wml("group") => return SdtKind::Group,
            _ if ce.is_wml("equation") => return SdtKind::Equation,
            _ if ce.is_wml("citation") => return SdtKind::Citation,
            _ if ce.is_wml("bibliography") => return SdtKind::Bibliography,
            _ if ce.is_wml("docPartObj") => return SdtKind::DocPartObj,
            _ if ce.is_wml("docPartList") => return SdtKind::DocPartList,
            _ if ce.namespace == XmlNamespace::W15
                && ce.local_name.as_ref() == "repeatingSection" =>
            {
                return SdtKind::RepeatingSection;
            }
            _ if ce.namespace == XmlNamespace::W15
                && ce.local_name.as_ref() == "repeatingSectionItem" =>
            {
                return SdtKind::RepeatingSectionItem;
            }
            _ => {}
        }
    }
    SdtKind::RichText
}

pub(super) fn parse_sdt_checkbox(checkbox: &OoxmlElement) -> SdtKind {
    let checked = checkbox
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.kind == NodeKind::ContentControlChecked || e.is_w14("checked"))
        .and_then(|e| {
            e.attr(&XmlNamespace::W14, "val")
                .or_else(|| e.attr(&XmlNamespace::None, "val"))
        })
        .is_some_and(on_off_is_true);

    let target_kind = if checked {
        NodeKind::ContentControlCheckedState
    } else {
        NodeKind::ContentControlUncheckedState
    };
    let target_local = if checked {
        "checkedState"
    } else {
        "uncheckedState"
    };
    let glyph = checkbox
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.kind == target_kind || e.is_w14(target_local))
        .and_then(|e| {
            e.attr(&XmlNamespace::W14, "val")
                .or_else(|| e.attr(&XmlNamespace::None, "val"))
        })
        .and_then(|hex| u32::from_str_radix(hex.trim(), 16).ok())
        .and_then(char::from_u32)
        .unwrap_or(if checked { '\u{2612}' } else { '\u{2610}' });

    SdtKind::Checkbox { checked, glyph }
}

pub(super) fn parse_sdt_date(date_elem: &OoxmlElement) -> SdtKind {
    let full_date = date_elem
        .wml_attr("fullDate")
        .or_else(|| date_elem.attr(&XmlNamespace::None, "fullDate"))
        .map(str::to_owned);
    let format = date_elem
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.kind == NodeKind::ContentControlDateFormat || e.is_wml("dateFormat"))
        .and_then(|e| e.wml_attr("val"))
        .map(str::to_owned);
    SdtKind::Date { full_date, format }
}

pub(super) fn parse_sdt_dropdown(
    list_elem: &OoxmlElement,
    sdt: &OoxmlElement,
    combo_box: bool,
) -> SdtKind {
    let raw_content = find_sdt_content(sdt)
        .map(|c| {
            let mce = MceContext::standard();
            let scope = MceScope::from_part_and_container(None, c);
            collect_plain_text_shallow(c, MarkupViewMode::NoMarkup, false, &mce, &scope)
        })
        .unwrap_or_default();
    let mut matched_display: Option<String> = None;
    let mut items = Vec::new();
    for child in &list_elem.children {
        let Some(item) = child.as_element() else {
            continue;
        };
        if item.kind != NodeKind::ContentControlListItem && !item.is_wml("listItem") {
            continue;
        }
        let display = item.wml_attr("displayText");
        let value = item.wml_attr("value");
        items.push((
            display.unwrap_or("").to_owned(),
            value.or(display).unwrap_or("").to_owned(),
        ));
        if matched_display.is_none()
            && (display == Some(raw_content.as_str()) || value == Some(raw_content.as_str()))
        {
            matched_display = display.or(value).map(str::to_owned);
        }
    }
    let display_text = matched_display.or_else(|| (!raw_content.is_empty()).then_some(raw_content));
    SdtKind::Dropdown {
        combo_box,
        display_text,
        items,
    }
}

pub(super) fn collect_block_sdt_plain_text(
    content: &OoxmlElement,
    mode: MarkupViewMode,
    allow_del_text: bool,
    mce: &MceContext,
    scope: &MceScope,
) -> String {
    let mut scan = SdtTextScan {
        mce,
        mode,
        found_para: false,
        out: String::new(),
    };
    scan.walk_block(content, 0, allow_del_text, scope);
    if scan.found_para {
        scan.out
    } else {
        collect_plain_text_shallow(content, mode, allow_del_text, mce, scope)
    }
}

pub(super) fn collect_plain_text_shallow(
    elem: &OoxmlElement,
    mode: MarkupViewMode,
    allow_del_text: bool,
    mce: &MceContext,
    scope: &MceScope,
) -> String {
    let mut scan = PlainTextScan {
        mce,
        mode,
        out: String::new(),
    };
    scan.walk(elem, 0, allow_del_text, scope);
    scan.out
}

pub(super) fn sdt_content_has_drawing(
    elem: &OoxmlElement,
    mce: &MceContext,
    scope: &MceScope,
    depth: usize,
) -> bool {
    if depth > MAX_INLINE_DEPTH {
        return false;
    }
    if matches!(
        elem.kind,
        NodeKind::Drawing
            | NodeKind::InlineDrawing
            | NodeKind::AnchoredDrawing
            | NodeKind::PictureBlip
    ) || elem.is_wml("drawing")
    {
        return true;
    }
    let logical = mce.logical_children(&elem.children, scope, depth, MAX_INLINE_DEPTH);
    logical.iter(scope).any(|item| {
        item.node.as_element().is_some_and(|c| {
            let next_scope = item.scope.push_element(c);
            sdt_content_has_drawing(c, mce, next_scope.as_ref(), depth + 1)
        })
    })
}

pub(super) fn compute_sdt_validation_error(meta: &SdtMetadata, eff_val: &str) -> Option<String> {
    if !meta.is_form_eligible || (!meta.form_props.required && meta.form_props.validation.is_none())
    {
        return None;
    }
    let rule = meta
        .form_props
        .validation
        .as_ref()
        .unwrap_or(&FormValidationRule::None);
    validate_form_field_value(rule, meta.form_props.required, eff_val).err()
}

pub(super) fn simple_sdt_control_kind(kind: &SdtKind) -> &'static str {
    match kind {
        SdtKind::PlainText => "plainText",
        SdtKind::RichText => "richText",
        SdtKind::Group => "group",
        SdtKind::Equation => "equation",
        SdtKind::Citation => "citation",
        SdtKind::Bibliography => "bibliography",
        SdtKind::DocPartObj => "docPartObj",
        SdtKind::DocPartList => "docPartList",
        SdtKind::RepeatingSection => "repeatingSection",
        SdtKind::RepeatingSectionItem => "repeatingSectionItem",
        SdtKind::Checkbox { .. } => "checkbox",
        SdtKind::Date { .. } => "date",
        SdtKind::Dropdown {
            combo_box: true, ..
        } => "comboBox",
        SdtKind::Dropdown {
            combo_box: false, ..
        } => "dropDownList",
        SdtKind::Picture => "picture",
    }
}

pub(super) fn parse_legacy_ff_data(fld_char: &OoxmlElement) -> Option<LegacyFormField> {
    let ff_data = fld_char
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|c| c.is_wml("ffData"))?;
    let name = find_wml_val(ff_data, "name").map(Arc::from);
    let enabled = ff_data
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|c| c.is_wml("enabled"))
        .and_then(|c| c.wml_attr("val"))
        .is_none_or(on_off_is_true);

    for child in &ff_data.children {
        let Some(ce) = child.as_element() else {
            continue;
        };
        if ce.is_wml("checkBox") {
            let checked_val =
                find_wml_child(ce, "checked").map(|c| c.wml_attr("val").is_none_or(on_off_is_true));
            let default_val =
                find_wml_child(ce, "default").map(|c| c.wml_attr("val").is_none_or(on_off_is_true));
            let checked = checked_val.or(default_val).unwrap_or(false);
            return Some(LegacyFormField {
                fld_char_id: fld_char.id,
                name,
                enabled,
                kind: LegacyFormKind::CheckBox { checked },
            });
        }
        if ce.is_wml("ddList") {
            return Some(parse_legacy_dropdown(fld_char.id, name, enabled, ce));
        }
        if ce.is_wml("textInput") {
            let default_text = find_wml_val(ce, "default").unwrap_or("").to_owned();
            return Some(LegacyFormField {
                fld_char_id: fld_char.id,
                name,
                enabled,
                kind: LegacyFormKind::TextInput { default_text },
            });
        }
    }
    None
}

pub(super) fn parse_legacy_dropdown(
    fld_char_id: NodeId,
    name: Option<Arc<str>>,
    enabled: bool,
    dd: &OoxmlElement,
) -> LegacyFormField {
    let entries: Vec<&str> = dd
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .filter(|e| e.is_wml("listEntry"))
        .filter_map(|e| e.wml_attr("val"))
        .collect();
    let idx = find_wml_val(dd, "result")
        .or_else(|| find_wml_val(dd, "default"))
        .and_then(|v| v.trim().parse::<usize>().ok())
        .unwrap_or(0);
    let selected = entries.get(idx).map(|s| (*s).to_owned());
    LegacyFormField {
        fld_char_id,
        name,
        enabled,
        kind: LegacyFormKind::DropDown { selected },
    }
}
