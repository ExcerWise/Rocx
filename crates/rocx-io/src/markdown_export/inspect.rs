use super::{
    LossScanState, MAX_WALK_DEPTH, MarkdownLossCategory, MarkdownSaveInspection, MceScope,
    NodeKind, OoxmlElement, OoxmlNode, OoxmlPackage, REL_TYPE_ENDNOTES, REL_TYPE_FOOTNOTES,
    XmlNamespace, find_related_or_fallback_part, find_sdt_content, find_wml_child, find_wml_val,
    has_visible_bottom_border, heading_level_from_style_label, inspect_table_pr, inspect_table_row,
    is_mono_font, is_omml_elem, is_transparent_block_wrapper, parse_num_pr_element, part_name_key,
};

/// Inspects `pkg` before saving as Markdown to report unsupported styles and formatting.
#[must_use]
pub fn inspect_markdown_save_loss(pkg: &OoxmlPackage) -> MarkdownSaveInspection {
    let mut state = LossScanState::default();
    inspect_package_metadata(pkg, &mut state);

    let main_part = pkg.main_part();
    if let Some(body) = main_part
        .root
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.kind == NodeKind::Body || e.is_wml("body"))
    {
        let scope = MceScope::from_part_and_container(Some(main_part), body);
        inspect_block_children(&body.children, 0, false, 0, &scope, &mut state);
    }

    inspect_notes_parts(pkg, &mut state);

    if state.sect_pr_count > 1 {
        state
            .cats
            .insert(MarkdownLossCategory::PageLayoutAndHeaders);
    }

    MarkdownSaveInspection {
        categories: state.cats.into_iter().collect(),
    }
}

pub(super) fn inspect_package_metadata(pkg: &OoxmlPackage, state: &mut LossScanState) {
    if find_wml_child(&pkg.main_part().root, "background").is_some() {
        state
            .cats
            .insert(MarkdownLossCategory::PageLayoutAndHeaders);
    }

    for (part_id, part) in pkg.parts() {
        let key = part_name_key(part_id.as_str());
        if (key == "word/comments.xml" || key.ends_with("/comments.xml"))
            && element_has_wml_descendant(&part.root, "comment", 0)
        {
            state
                .cats
                .insert(MarkdownLossCategory::ReviewAndAnnotations);
        }
        if (key.contains("header") || key.contains("footer"))
            && key.ends_with(".xml")
            && header_footer_has_content(&part.root, 0)
        {
            state
                .cats
                .insert(MarkdownLossCategory::PageLayoutAndHeaders);
        }
    }
}

pub(super) fn element_has_wml_descendant(elem: &OoxmlElement, local: &str, depth: usize) -> bool {
    if depth > MAX_WALK_DEPTH {
        return false;
    }
    for child in &elem.children {
        let Some(ce) = child.as_element() else {
            continue;
        };
        if ce.is_wml(local) || element_has_wml_descendant(ce, local, depth + 1) {
            return true;
        }
    }
    false
}

pub(super) fn header_footer_has_content(elem: &OoxmlElement, depth: usize) -> bool {
    if depth > MAX_WALK_DEPTH {
        return false;
    }
    if elem.is_wml("drawing") || elem.is_wml("pict") || is_omml_elem(elem) {
        return true;
    }
    for child in &elem.children {
        match child {
            OoxmlNode::Text(txt) if !elem.is_wml("instrText") && !txt.value.trim().is_empty() => {
                if elem.is_wml("t") {
                    return true;
                }
            }
            OoxmlNode::Element(ce) if header_footer_has_content(ce, depth + 1) => return true,
            _ => {}
        }
    }
    false
}

pub(super) fn inspect_notes_parts(pkg: &OoxmlPackage, state: &mut LossScanState) {
    for (rel_type, fallback, item_name) in [
        (REL_TYPE_FOOTNOTES, "word/footnotes.xml", "footnote"),
        (REL_TYPE_ENDNOTES, "word/endnotes.xml", "endnote"),
    ] {
        let Some(part) = find_related_or_fallback_part(pkg, rel_type, fallback) else {
            continue;
        };
        for child in &part.root.children {
            let Some(el) = child.as_element() else {
                continue;
            };
            if !el.is_wml(item_name) {
                continue;
            }
            let id = el.wml_attr("id").and_then(|s| s.trim().parse::<i32>().ok());
            let ntype = el.wml_attr("type").map(str::trim);
            if id.is_none_or(|v| v <= 0)
                || matches!(
                    ntype,
                    Some("separator" | "continuationSeparator" | "continuationNotice")
                )
            {
                continue;
            }
            let note_scope = MceScope::from_part_and_container(Some(part), el);
            inspect_block_children(&el.children, 0, false, 0, &note_scope, state);
        }
    }
}

pub(super) fn is_tracked_revision_elem(elem: &OoxmlElement) -> bool {
    matches!(
        elem.kind,
        NodeKind::RevisionDelete
            | NodeKind::RevisionMoveFrom
            | NodeKind::RevisionInsert
            | NodeKind::RevisionMoveTo
            | NodeKind::DeletedText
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
                | "trPrChange"
                | "tcPrChange"
                | "sectPrChange"
        ))
}

pub(super) fn inspect_block_children(
    children: &[OoxmlNode],
    depth: usize,
    in_table_cell: bool,
    table_depth: usize,
    scope: &MceScope,
    state: &mut LossScanState,
) {
    if depth > MAX_WALK_DEPTH {
        return;
    }
    let logical = state
        .mce
        .logical_children(children, scope, depth, MAX_WALK_DEPTH);
    for item in logical.iter(scope) {
        let Some(elem) = item.node.as_element() else {
            continue;
        };
        let child_scope = item.scope.push_element(elem);
        if is_tracked_revision_elem(elem) {
            state
                .cats
                .insert(MarkdownLossCategory::ReviewAndAnnotations);
            if elem.is_wml("ins")
                || elem.is_wml("moveTo")
                || matches!(
                    elem.kind,
                    NodeKind::RevisionInsert | NodeKind::RevisionMoveTo
                )
            {
                inspect_block_children(
                    &elem.children,
                    depth + 1,
                    in_table_cell,
                    table_depth,
                    child_scope.as_ref(),
                    state,
                );
            }
            continue;
        }
        if elem.is_wml("sectPr") {
            state.sect_pr_count = state.sect_pr_count.saturating_add(1);
            inspect_sect_pr(elem, state);
            continue;
        }
        if elem.is_wml("bookmarkStart") {
            if elem.wml_attr("name") != Some("_GoBack") {
                state
                    .cats
                    .insert(MarkdownLossCategory::ReviewAndAnnotations);
            }
            continue;
        }
        if is_omml_elem(elem) {
            state.cats.insert(MarkdownLossCategory::RichObjects);
            continue;
        }
        if elem.is_wml("drawing") || elem.is_wml("pict") {
            state.cats.insert(MarkdownLossCategory::RichObjects);
            continue;
        }
        match elem.kind {
            NodeKind::Paragraph => {
                inspect_paragraph(elem, in_table_cell, child_scope.as_ref(), state);
            }
            NodeKind::Table => {
                inspect_table(elem, table_depth, child_scope.as_ref(), state);
            }
            NodeKind::ContentControl => {
                if let Some(content) = find_sdt_content(elem) {
                    let c_scope = child_scope.push_element(content);
                    inspect_block_children(
                        &content.children,
                        depth + 1,
                        in_table_cell,
                        table_depth,
                        c_scope.as_ref(),
                        state,
                    );
                }
            }
            NodeKind::Generic if is_transparent_block_wrapper(elem) => {
                inspect_block_children(
                    &elem.children,
                    depth + 1,
                    in_table_cell,
                    table_depth,
                    child_scope.as_ref(),
                    state,
                );
            }
            _ => {}
        }
    }
}

pub(super) fn inspect_sect_pr(sect: &OoxmlElement, state: &mut LossScanState) {
    for child in &sect.children {
        let Some(ce) = child.as_element() else {
            continue;
        };
        if ce.namespace != XmlNamespace::Wml {
            continue;
        }
        match ce.local_name.as_ref() {
            "pgSz" => {
                let orient_bad = ce.wml_attr("orient") == Some("landscape");
                let w_bad = ce.wml_attr("w").is_some_and(|w| w.trim() != "12240");
                let h_bad = ce.wml_attr("h").is_some_and(|h| h.trim() != "15840");
                if orient_bad || w_bad || h_bad {
                    state
                        .cats
                        .insert(MarkdownLossCategory::PageLayoutAndHeaders);
                }
            }
            "pgMar" => {
                let non_default = ["top", "right", "bottom", "left"]
                    .into_iter()
                    .any(|attr| ce.wml_attr(attr).is_some_and(|v| v.trim() != "1440"));
                if non_default {
                    state
                        .cats
                        .insert(MarkdownLossCategory::PageLayoutAndHeaders);
                }
            }
            "cols" => {
                if ce
                    .wml_attr("num")
                    .and_then(|v| v.trim().parse::<u32>().ok())
                    .is_some_and(|n| n > 1)
                {
                    state
                        .cats
                        .insert(MarkdownLossCategory::PageLayoutAndHeaders);
                }
            }
            "pgBorders" | "titlePg" | "bidi" => {
                state
                    .cats
                    .insert(MarkdownLossCategory::PageLayoutAndHeaders);
            }
            "sectPrChange" => {
                state
                    .cats
                    .insert(MarkdownLossCategory::ReviewAndAnnotations);
            }
            _ => {}
        }
    }
}

pub(super) fn inspect_paragraph(
    para: &OoxmlElement,
    in_table_cell: bool,
    scope: &MceScope,
    state: &mut LossScanState,
) {
    if let Some(p_pr) = find_wml_child(para, "pPr") {
        inspect_paragraph_ppr(p_pr, para, in_table_cell, state);
    }
    inspect_inline_children(&para.children, 0, scope, state);
}

pub(super) fn paragraph_has_visible_content(para: &OoxmlElement) -> bool {
    para.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .any(|el| {
            !el.is_wml("pPr")
                && !el.is_wml("bookmarkStart")
                && !el.is_wml("bookmarkEnd")
                && !el.is_wml("proofErr")
        })
}

pub(super) fn is_allowed_markdown_pstyle(style_val: &str) -> bool {
    matches!(
        style_val.trim().to_ascii_lowercase().as_str(),
        "normal"
            | "heading1"
            | "heading2"
            | "heading3"
            | "heading4"
            | "heading5"
            | "heading6"
            | "heading 1"
            | "heading 2"
            | "heading 3"
            | "heading 4"
            | "heading 5"
            | "heading 6"
            | "quote"
            | "blockquote"
            | "intensequote"
            | "intense quote"
            | "codeblock"
            | "code block"
            | "verbatim"
            | "preformatted"
            | "sourcecode"
            | "source code"
            | "listparagraph"
            | "list paragraph"
            | "footnotetext"
            | "footnote text"
            | "endnotetext"
            | "endnote text"
    )
}

pub(super) fn has_non_zero_attr(elem: &OoxmlElement, attr_name: &str) -> bool {
    elem.wml_attr(attr_name)
        .is_some_and(|v| !v.trim().is_empty() && v.trim() != "0")
}

pub(super) fn inspect_paragraph_ind(
    ind: &OoxmlElement,
    is_heading: bool,
    state: &mut LossScanState,
) {
    let non_left_set = ["right", "start", "end", "firstLine", "hanging"]
        .into_iter()
        .any(|attr| has_non_zero_attr(ind, attr));
    if non_left_set || (!is_heading && has_non_zero_attr(ind, "left")) {
        state.cats.insert(MarkdownLossCategory::ParagraphFormatting);
    }
}

pub(super) fn inspect_paragraph_pbdr(
    pbdr: &OoxmlElement,
    is_heading: bool,
    state: &mut LossScanState,
) {
    let has_unsupported = pbdr
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .any(|edge| {
            let visible = !matches!(edge.wml_attr("val"), None | Some("none") | Some("nil"));
            visible && !(is_heading && edge.is_wml("left"))
        });
    if has_unsupported {
        state.cats.insert(MarkdownLossCategory::ParagraphFormatting);
    }
}

pub(super) fn has_meaningful_fill(elem: &OoxmlElement) -> bool {
    elem.wml_attr("fill")
        .map(str::trim)
        .is_some_and(|fill| !fill.is_empty() && !matches!(fill, "auto" | "none" | "nil"))
}

pub(super) fn inspect_paragraph_ppr(
    p_pr: &OoxmlElement,
    para: &OoxmlElement,
    in_table_cell: bool,
    state: &mut LossScanState,
) {
    let is_hr = !paragraph_has_visible_content(para) && has_visible_bottom_border(p_pr);
    let has_num_pr = parse_num_pr_element_opt(p_pr);
    let p_style = find_wml_val(p_pr, "pStyle").map(|s| s.trim().to_ascii_lowercase());
    let is_quote_or_code = p_style.as_deref().is_some_and(|s| {
        matches!(
            s,
            "quote"
                | "blockquote"
                | "intensequote"
                | "intense quote"
                | "codeblock"
                | "code block"
                | "verbatim"
                | "preformatted"
                | "sourcecode"
                | "source code"
        )
    });
    let is_heading = p_style
        .as_deref()
        .is_some_and(|s| heading_level_from_style_label(s).is_some())
        || find_wml_val(p_pr, "outlineLvl")
            .and_then(|v| v.trim().parse::<u8>().ok())
            .is_some_and(|lvl| lvl < 6);

    for child in &p_pr.children {
        let Some(ce) = child.as_element() else {
            continue;
        };
        if ce.namespace != XmlNamespace::Wml {
            continue;
        }
        match ce.local_name.as_ref() {
            "pStyle" => {
                if let Some(val) = ce.wml_attr("val")
                    && !is_allowed_markdown_pstyle(val)
                {
                    state.cats.insert(MarkdownLossCategory::CustomStyles);
                }
            }
            "jc" => {
                let cell_align_ok = in_table_cell
                    && matches!(
                        ce.wml_attr("val").map(str::trim),
                        Some("left" | "center" | "right" | "start" | "end")
                    );
                if !cell_align_ok {
                    state.cats.insert(MarkdownLossCategory::ParagraphFormatting);
                }
            }
            "ind" if !is_hr && !has_num_pr && !is_quote_or_code => {
                inspect_paragraph_ind(ce, is_heading, state);
            }
            "spacing" if !is_hr => {
                state.cats.insert(MarkdownLossCategory::ParagraphFormatting);
            }
            "tabs" | "pageBreakBefore" | "keepNext" | "keepLines" | "bidi" => {
                state.cats.insert(MarkdownLossCategory::ParagraphFormatting);
            }
            "pBdr" if !is_hr => inspect_paragraph_pbdr(ce, is_heading, state),
            "shd" if has_meaningful_fill(ce) => {
                state
                    .cats
                    .insert(MarkdownLossCategory::ColorsAndHighlighting);
            }
            "sectPr" => {
                state.sect_pr_count = state.sect_pr_count.saturating_add(1);
                inspect_sect_pr(ce, state);
            }
            "pPrChange" => {
                state
                    .cats
                    .insert(MarkdownLossCategory::ReviewAndAnnotations);
            }
            _ => {}
        }
    }
}

pub(super) fn parse_num_pr_element_opt(p_pr: &OoxmlElement) -> bool {
    find_wml_child(p_pr, "numPr")
        .and_then(|el| parse_num_pr_element(el))
        .is_some()
}

pub(super) fn inspect_inline_children(
    children: &[OoxmlNode],
    depth: usize,
    scope: &MceScope,
    state: &mut LossScanState,
) {
    if depth > MAX_WALK_DEPTH {
        return;
    }
    let logical = state
        .mce
        .logical_children(children, scope, depth, MAX_WALK_DEPTH);
    for item in logical.iter(scope) {
        let Some(elem) = item.node.as_element() else {
            continue;
        };
        let child_scope = item.scope.push_element(elem);
        if is_tracked_revision_elem(elem) {
            state
                .cats
                .insert(MarkdownLossCategory::ReviewAndAnnotations);
            if elem.is_wml("ins")
                || elem.is_wml("moveTo")
                || matches!(
                    elem.kind,
                    NodeKind::RevisionInsert | NodeKind::RevisionMoveTo
                )
            {
                inspect_inline_children(&elem.children, depth + 1, child_scope.as_ref(), state);
            }
            continue;
        }
        if elem.is_wml("pPr") {
            continue;
        }
        if elem.is_wml("bookmarkStart") {
            if elem.wml_attr("name") != Some("_GoBack") {
                state
                    .cats
                    .insert(MarkdownLossCategory::ReviewAndAnnotations);
            }
            continue;
        }
        if elem.is_wml("commentRangeStart")
            || elem.is_wml("commentRangeEnd")
            || elem.is_wml("commentReference")
        {
            state
                .cats
                .insert(MarkdownLossCategory::ReviewAndAnnotations);
            continue;
        }
        if elem.is_wml("drawing") || elem.is_wml("pict") || is_omml_elem(elem) {
            state.cats.insert(MarkdownLossCategory::RichObjects);
            continue;
        }
        if elem.is_wml("r") {
            inspect_run(elem, state);
            continue;
        }
        if elem.is_wml("hyperlink") || elem.is_wml("fldSimple") {
            inspect_inline_children(&elem.children, depth + 1, child_scope.as_ref(), state);
            continue;
        }
        if elem.kind == NodeKind::ContentControl {
            if let Some(content) = find_sdt_content(elem) {
                let c_scope = child_scope.push_element(content);
                inspect_inline_children(&content.children, depth + 1, c_scope.as_ref(), state);
            }
            continue;
        }
        if is_transparent_block_wrapper(elem) {
            inspect_inline_children(&elem.children, depth + 1, child_scope.as_ref(), state);
        }
    }
}

pub(super) fn is_allowed_markdown_rstyle(style_val: &str) -> bool {
    matches!(
        style_val.trim().to_ascii_lowercase().as_str(),
        "hyperlink"
            | "footnotereference"
            | "footnote reference"
            | "endnotereference"
            | "endnote reference"
            | "code"
            | "inlinecode"
            | "codechar"
            | "verbatim"
            | "htmlcode"
            | "htmlpre"
    )
}

pub(super) fn inspect_run(run: &OoxmlElement, state: &mut LossScanState) {
    let r_pr = find_wml_child(run, "rPr");
    let is_code_style = r_pr
        .and_then(|pr| find_wml_val(pr, "rStyle"))
        .is_some_and(|val| {
            matches!(
                val.trim().to_ascii_lowercase().as_str(),
                "code" | "inlinecode" | "codechar" | "verbatim" | "htmlcode" | "htmlpre"
            )
        });
    let has_mono_font = r_pr
        .and_then(|pr| find_wml_child(pr, "rFonts"))
        .is_some_and(|rf| {
            ["ascii", "hAnsi", "cs"]
                .into_iter()
                .filter_map(|attr| rf.wml_attr(attr))
                .any(is_mono_font)
        });
    let is_code_run = is_code_style || has_mono_font;

    let mut has_t = false;
    let mut has_note_ref = false;
    for child in &run.children {
        let Some(ce) = child.as_element() else {
            continue;
        };
        if is_tracked_revision_elem(ce) {
            state
                .cats
                .insert(MarkdownLossCategory::ReviewAndAnnotations);
        } else if ce.is_wml("drawing") || ce.is_wml("pict") || is_omml_elem(ce) {
            state.cats.insert(MarkdownLossCategory::RichObjects);
        } else if ce.is_wml("commentReference") {
            state
                .cats
                .insert(MarkdownLossCategory::ReviewAndAnnotations);
        } else if ce.is_wml("br")
            && matches!(ce.wml_attr("type").map(str::trim), Some("page" | "column"))
        {
            state.cats.insert(MarkdownLossCategory::ParagraphFormatting);
        } else if ce.is_wml("t") {
            has_t = true;
        } else if ce.is_wml("footnoteReference")
            || ce.is_wml("footnoteRef")
            || ce.is_wml("endnoteReference")
            || ce.is_wml("endnoteRef")
        {
            has_note_ref = true;
        }
    }

    if let Some(pr) = r_pr {
        let is_note_ref_only = has_note_ref && !has_t;
        inspect_run_rpr(pr, is_code_run, is_note_ref_only, state);
    }
}

pub(super) fn inspect_run_rpr(
    r_pr: &OoxmlElement,
    is_code_run: bool,
    is_note_ref_only: bool,
    state: &mut LossScanState,
) {
    for child in &r_pr.children {
        let Some(ce) = child.as_element() else {
            continue;
        };
        if ce.namespace != XmlNamespace::Wml {
            continue;
        }
        let val = ce.wml_attr("val").map(str::trim);
        match ce.local_name.as_ref() {
            "b" | "bCs" | "i" | "iCs" | "strike" | "dstrike" | "lang" | "noProof" => {}
            "rStyle" => {
                if let Some(v) = val
                    && !is_allowed_markdown_rstyle(v)
                {
                    state.cats.insert(MarkdownLossCategory::CustomStyles);
                }
            }
            "rFonts" => {
                let mono = ["ascii", "hAnsi", "cs"]
                    .into_iter()
                    .filter_map(|attr| ce.wml_attr(attr))
                    .any(is_mono_font);
                if !mono {
                    state.cats.insert(MarkdownLossCategory::FontsAndSizes);
                }
            }
            "sz" | "szCs" => {
                state.cats.insert(MarkdownLossCategory::FontsAndSizes);
            }
            "color" => {
                if val.is_some_and(|v| !v.eq_ignore_ascii_case("auto")) {
                    state
                        .cats
                        .insert(MarkdownLossCategory::ColorsAndHighlighting);
                }
            }
            "highlight" => {
                if val.is_some_and(|v| !v.eq_ignore_ascii_case("none")) {
                    state
                        .cats
                        .insert(MarkdownLossCategory::ColorsAndHighlighting);
                }
            }
            "shd" => {
                let fill = ce.wml_attr("fill").map(str::trim).unwrap_or("");
                let code_bg = is_code_run && fill.eq_ignore_ascii_case("F2F2F2");
                if !code_bg && has_meaningful_fill(ce) {
                    state
                        .cats
                        .insert(MarkdownLossCategory::ColorsAndHighlighting);
                }
            }
            "u" => {
                if val.is_some_and(|v| !v.eq_ignore_ascii_case("none")) {
                    state.cats.insert(MarkdownLossCategory::CharacterFormatting);
                }
            }
            "vertAlign" => {
                if !is_note_ref_only && val.is_some_and(|v| !v.eq_ignore_ascii_case("baseline")) {
                    state.cats.insert(MarkdownLossCategory::CharacterFormatting);
                }
            }
            "caps" | "smallCaps" | "emboss" | "imprint" | "shadow" | "outline" | "vanish"
            | "spacing" | "w" | "position" | "kern" => {
                state.cats.insert(MarkdownLossCategory::CharacterFormatting);
            }
            "rPrChange" => {
                state
                    .cats
                    .insert(MarkdownLossCategory::ReviewAndAnnotations);
            }
            _ => {}
        }
    }
}

pub(super) fn inspect_table(
    tbl: &OoxmlElement,
    table_depth: usize,
    scope: &MceScope,
    state: &mut LossScanState,
) {
    if table_depth > 0 {
        state.cats.insert(MarkdownLossCategory::TableFormatting);
    }
    if let Some(tbl_pr) = find_wml_child(tbl, "tblPr") {
        inspect_table_pr(tbl_pr, state);
    }
    let logical = state
        .mce
        .logical_children(&tbl.children, scope, 0, MAX_WALK_DEPTH);
    for item in logical.iter(scope) {
        let Some(row_el) = item.node.as_element() else {
            continue;
        };
        if is_tracked_revision_elem(row_el) {
            state
                .cats
                .insert(MarkdownLossCategory::ReviewAndAnnotations);
            continue;
        }
        if row_el.kind == NodeKind::TableRow || row_el.is_wml("tr") {
            let row_scope = item.scope.push_element(row_el);
            inspect_table_row(row_el, table_depth, row_scope.as_ref(), state);
        }
    }
}
