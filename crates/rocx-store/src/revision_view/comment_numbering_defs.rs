use super::{
    BTreeMap, CommentExtThread, CommentExtensibleData, CommentListKind, CommentListMarker,
    CommentMention, CommentNumberingLevelMap, CommentReaction, CommentRichParagraph,
    CommentRichSpan, CommentRunStyle, CommentTaskState, InlineExtractState, MAX_COMMENT_PARAS,
    MAX_COMMENT_REACTIONS, MAX_COMMENT_SCAN_PARTS, MAX_COMMENT_SCAN_VISITED, MAX_COMMENT_SPANS,
    MAX_INLINE_DEPTH, NodeKind, OoxmlElement, OoxmlNode, OoxmlPackage, PartId,
    REL_TYPE_COMMENTS_EXTENDED, REL_TYPE_COMMENTS_EXTENSIBLE, REL_TYPE_COMMENTS_IDS,
    REL_TYPE_HYPERLINK, REL_TYPE_NUMBERING, RichParagraphOut, TargetMode, XmlNamespace,
    attr_by_local, find_comment_sidecar_part, find_related_part, is_mention_element,
    is_skipped_in_final_text, is_transparent_generic_inline, part_name_key, sanitize_hyperlink_url,
};

pub(super) fn read_comments_extended(
    pkg: &OoxmlPackage,
    comments_part_id: &PartId,
) -> BTreeMap<String, CommentExtThread> {
    let ext_part = find_comment_sidecar_part(
        pkg,
        comments_part_id,
        REL_TYPE_COMMENTS_EXTENDED,
        "word/commentsExtended.xml",
    );
    let mut map = BTreeMap::new();
    let Some(part) = ext_part else {
        return map;
    };
    for child in &part.root.children {
        let Some(elem) = child.as_element() else {
            continue;
        };
        if elem.namespace == XmlNamespace::W15
            && elem.local_name.as_ref() == "commentEx"
            && let Some(para_id) = elem.attr(&XmlNamespace::W15, "paraId")
        {
            let parent_para_id = elem
                .attr(&XmlNamespace::W15, "paraIdParent")
                .map(str::to_ascii_uppercase);
            let done = elem
                .attr(&XmlNamespace::W15, "done")
                .is_some_and(|v| matches!(v, "1" | "true" | "on"));
            map.insert(
                para_id.to_ascii_uppercase(),
                CommentExtThread {
                    parent_para_id,
                    done,
                },
            );
        }
    }
    map
}

pub(super) fn read_comments_ids(
    pkg: &OoxmlPackage,
    comments_part_id: &PartId,
) -> BTreeMap<String, (String, Option<String>)> {
    let ids_part = find_comment_sidecar_part(
        pkg,
        comments_part_id,
        REL_TYPE_COMMENTS_IDS,
        "word/commentsIds.xml",
    );
    let mut map = BTreeMap::new();
    let Some(part) = ids_part else {
        return map;
    };
    for child in &part.root.children {
        let Some(elem) = child.as_element() else {
            continue;
        };
        if elem.local_name.as_ref() == "commentId"
            && let (Some(pid), Some(did)) = (
                attr_by_local(elem, "paraId"),
                attr_by_local(elem, "durableId"),
            )
        {
            let parent = attr_by_local(elem, "parentId").map(str::to_ascii_uppercase);
            map.insert(pid.to_ascii_uppercase(), (did.to_ascii_uppercase(), parent));
        }
    }
    map
}

pub(super) fn is_truthy_attr(val: Option<&str>) -> bool {
    val.is_some_and(|v| matches!(v.trim(), "1" | "true" | "on"))
}

pub(super) fn parse_task_from_extensible(elem: &OoxmlElement) -> Option<CommentTaskState> {
    if let Some(task_el) = elem
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|c| c.local_name.as_ref() == "task")
    {
        return Some(CommentTaskState {
            is_task: attr_by_local(task_el, "isTask")
                .is_none_or(|v| !matches!(v.trim(), "0" | "false" | "off")),
            done: is_truthy_attr(attr_by_local(task_el, "done")),
            assignee: attr_by_local(task_el, "assignee").map(str::to_owned),
            assignee_user_id: attr_by_local(task_el, "assigneeUserId")
                .or_else(|| attr_by_local(task_el, "userId"))
                .map(str::to_owned),
            provider_id: attr_by_local(task_el, "providerId").map(str::to_owned),
            title: attr_by_local(task_el, "title").map(str::to_owned),
        });
    }
    let has_task_attr = is_truthy_attr(attr_by_local(elem, "task"))
        || attr_by_local(elem, "taskDone").is_some()
        || attr_by_local(elem, "assignee").is_some();
    if !has_task_attr {
        return None;
    }
    Some(CommentTaskState {
        is_task: true,
        done: is_truthy_attr(attr_by_local(elem, "taskDone")),
        assignee: attr_by_local(elem, "assignee").map(str::to_owned),
        assignee_user_id: attr_by_local(elem, "assigneeUserId").map(str::to_owned),
        provider_id: attr_by_local(elem, "providerId").map(str::to_owned),
        title: attr_by_local(elem, "taskTitle").map(str::to_owned),
    })
}

pub(super) fn parse_reaction_elem(elem: &OoxmlElement) -> Option<CommentReaction> {
    let reaction_type = attr_by_local(elem, "type")
        .or_else(|| attr_by_local(elem, "reactionType"))
        .or_else(|| attr_by_local(elem, "emoji"))?
        .to_owned();
    Some(CommentReaction {
        reaction_type,
        author: attr_by_local(elem, "author").unwrap_or("").to_owned(),
        user_id: attr_by_local(elem, "userId").map(str::to_owned),
        provider_id: attr_by_local(elem, "providerId").map(str::to_owned),
        date_utc: attr_by_local(elem, "dateUtc")
            .or_else(|| attr_by_local(elem, "date"))
            .map(str::to_owned),
    })
}

pub(super) fn collect_extensible_reactions_and_mentions(
    elem: &OoxmlElement,
    data: &mut CommentExtensibleData,
) {
    for child in &elem.children {
        let Some(ce) = child.as_element() else {
            continue;
        };
        let local = ce.local_name.as_ref();
        if local == "reaction" {
            if data.reactions.len() < MAX_COMMENT_REACTIONS
                && let Some(r) = parse_reaction_elem(ce)
            {
                data.reactions.push(r);
            }
        } else if local == "reactions" {
            for inner in &ce.children {
                if data.reactions.len() >= MAX_COMMENT_REACTIONS {
                    break;
                }
                if let Some(re) = inner.as_element()
                    && re.local_name.as_ref() == "reaction"
                    && let Some(r) = parse_reaction_elem(re)
                {
                    data.reactions.push(r);
                }
            }
        } else if local == "mention"
            && data.mentions.len() < MAX_COMMENT_SPANS
            && let Some(display) = attr_by_local(ce, "display")
                .or_else(|| attr_by_local(ce, "label"))
                .or_else(|| attr_by_local(ce, "text"))
        {
            data.mentions.push(CommentMention {
                display: display.to_owned(),
                handle: attr_by_local(ce, "handle")
                    .or_else(|| attr_by_local(ce, "uri"))
                    .or_else(|| attr_by_local(ce, "email"))
                    .map(str::to_owned),
                user_id: attr_by_local(ce, "userId").map(str::to_owned),
                paragraph_index: attr_by_local(ce, "paraIndex")
                    .and_then(|v| v.parse::<usize>().ok())
                    .unwrap_or(0),
                utf16_start: attr_by_local(ce, "utf16Start")
                    .and_then(|v| v.parse::<usize>().ok())
                    .unwrap_or(0),
                utf16_end: attr_by_local(ce, "utf16End")
                    .and_then(|v| v.parse::<usize>().ok())
                    .unwrap_or(0),
            });
        }
    }
}

pub(super) fn read_comments_extensible(
    pkg: &OoxmlPackage,
    comments_part_id: &PartId,
) -> BTreeMap<String, CommentExtensibleData> {
    let cex_part = find_comment_sidecar_part(
        pkg,
        comments_part_id,
        REL_TYPE_COMMENTS_EXTENSIBLE,
        "word/commentsExtensible.xml",
    );
    let mut map = BTreeMap::new();
    let Some(part) = cex_part else {
        return map;
    };
    for child in &part.root.children {
        let Some(elem) = child.as_element() else {
            continue;
        };
        if elem.local_name.as_ref() == "commentExtensible"
            && let Some(did) = attr_by_local(elem, "durableId")
        {
            let mut data = CommentExtensibleData {
                task: parse_task_from_extensible(elem),
                ..CommentExtensibleData::default()
            };
            collect_extensible_reactions_and_mentions(elem, &mut data);
            map.insert(did.to_ascii_uppercase(), data);
        }
    }
    map
}

pub(super) fn resolve_comment_hyperlinks(
    pkg: &OoxmlPackage,
    comments_part_id: &PartId,
) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    for rel in pkg.relationships().for_owner(Some(comments_part_id)) {
        if rel.rel_type == REL_TYPE_HYPERLINK
            && rel.target_mode == TargetMode::External
            && let Some(clean) = sanitize_hyperlink_url(&rel.raw_target)
        {
            map.insert(rel.id.clone(), clean);
        }
    }
    map
}

pub(super) fn read_comment_numbering_defs(pkg: &OoxmlPackage) -> CommentNumberingLevelMap {
    let main_id = pkg.main_part_id();
    let num_part = find_related_part(pkg, Some(main_id), REL_TYPE_NUMBERING, None).or_else(|| {
        PartId::new("word/numbering.xml")
            .ok()
            .and_then(|id| pkg.part(&id))
    });
    let Some(part) = num_part else {
        return BTreeMap::new();
    };
    let mut abs_levels: BTreeMap<String, BTreeMap<u8, (CommentListKind, String)>> = BTreeMap::new();
    for child in &part.root.children {
        let Some(abs) = child.as_element() else {
            continue;
        };
        if !abs.is_wml("abstractNum") {
            continue;
        }
        let Some(abs_id) = abs.wml_attr("abstractNumId") else {
            continue;
        };
        let mut levels = BTreeMap::new();
        for lvl_node in &abs.children {
            let Some(lvl) = lvl_node.as_element().filter(|e| e.is_wml("lvl")) else {
                continue;
            };
            let Some(ilvl) = lvl.wml_attr("ilvl").and_then(|v| v.parse::<u8>().ok()) else {
                continue;
            };
            let num_fmt = lvl
                .children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .find(|e| e.is_wml("numFmt"))
                .and_then(|e| e.wml_attr("val"))
                .unwrap_or("decimal");
            let lvl_text = lvl
                .children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .find(|e| e.is_wml("lvlText"))
                .and_then(|e| e.wml_attr("val"))
                .unwrap_or("%1.")
                .to_owned();
            let kind = if num_fmt == "bullet" {
                CommentListKind::Bullet
            } else {
                CommentListKind::Ordered
            };
            levels.insert(ilvl, (kind, lvl_text));
        }
        abs_levels.insert(abs_id.to_owned(), levels);
    }

    let mut out = BTreeMap::new();
    for child in &part.root.children {
        let Some(num) = child.as_element().filter(|e| e.is_wml("num")) else {
            continue;
        };
        let Some(num_id) = num.wml_attr("numId") else {
            continue;
        };
        let Some(abs_id) = num
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.is_wml("abstractNumId"))
            .and_then(|e| e.wml_attr("val"))
        else {
            continue;
        };
        if let Some(levels) = abs_levels.get(abs_id) {
            out.insert(num_id.to_owned(), levels.clone());
        }
    }
    out
}

pub(super) fn on_off_wml_flag(elem: &OoxmlElement) -> bool {
    elem.wml_attr("val")
        .is_none_or(|v| !matches!(v.trim(), "0" | "false" | "off"))
}

pub(super) fn normalize_comment_hex_color(raw: &str) -> Option<String> {
    let trimmed = raw.trim().strip_prefix('#').unwrap_or(raw.trim());
    if trimmed.eq_ignore_ascii_case("auto") {
        return None;
    }
    (trimmed.len() == 6 && trimmed.bytes().all(|b| b.is_ascii_hexdigit()))
        .then(|| trimmed.to_ascii_uppercase())
}

pub(super) fn parse_comment_run_style(
    run: &OoxmlElement,
    inherited: &CommentRunStyle,
) -> CommentRunStyle {
    let mut style = inherited.clone();
    let Some(rpr) = run
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|c| c.kind == NodeKind::RunProperties || c.is_wml("rPr"))
    else {
        return style;
    };
    for child in &rpr.children {
        let Some(prop) = child.as_element() else {
            continue;
        };
        if prop.namespace != XmlNamespace::Wml {
            continue;
        }
        match prop.local_name.as_ref() {
            "b" => style.bold = on_off_wml_flag(prop),
            "i" => style.italic = on_off_wml_flag(prop),
            "u" => {
                style.underline = prop
                    .wml_attr("val")
                    .is_none_or(|v| !matches!(v.trim(), "none" | "0" | "false" | "off"));
            }
            "color" => {
                if let Some(val) = prop.wml_attr("val") {
                    style.color = normalize_comment_hex_color(val);
                }
            }
            "rFonts" => {
                if let Some(font) = prop.wml_attr("ascii").or_else(|| prop.wml_attr("hAnsi")) {
                    style.font_family = Some(font.to_owned());
                }
            }
            _ => {}
        }
    }
    style
}

pub(super) fn parse_comment_list_marker(
    para: &OoxmlElement,
    numbering: &CommentNumberingLevelMap,
    counters: &mut BTreeMap<(String, u8), u32>,
) -> Option<CommentListMarker> {
    let ppr = para
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|c| c.kind == NodeKind::ParagraphProperties || c.is_wml("pPr"))?;
    let num_pr = ppr
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|c| c.is_wml("numPr"))?;
    let num_id = num_pr
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|c| c.is_wml("numId"))
        .and_then(|c| c.wml_attr("val"))
        .map(str::to_owned);
    if num_id.as_deref() == Some("0") {
        return None;
    }
    let ilvl = num_pr
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|c| c.is_wml("ilvl"))
        .and_then(|c| c.wml_attr("val"))
        .and_then(|v| v.parse::<u8>().ok())
        .unwrap_or(0)
        .min(8);

    let key_num_id = num_id.clone().unwrap_or_default();
    let (kind, lvl_text) = numbering
        .get(&key_num_id)
        .and_then(|m| m.get(&ilvl))
        .cloned()
        .unwrap_or_else(|| (CommentListKind::Bullet, "•".to_owned()));

    let counter = counters.entry((key_num_id, ilvl)).or_insert(0);
    *counter = counter.saturating_add(1);
    let marker_text = match kind {
        CommentListKind::Bullet => {
            if lvl_text.is_empty() || lvl_text.contains('%') {
                "•".to_owned()
            } else {
                lvl_text
            }
        }
        CommentListKind::Ordered => {
            let token = format!("%{}", usize::from(ilvl) + 1);
            if lvl_text.contains(&token) {
                lvl_text.replace(&token, &counter.to_string())
            } else {
                format!("{counter}.")
            }
        }
    };

    Some(CommentListMarker {
        kind,
        ilvl,
        num_id,
        marker_text,
    })
}

pub(super) fn record_mention_if_absent(
    mentions: &mut Vec<CommentMention>,
    mention: CommentMention,
) {
    if mentions.len() >= MAX_COMMENT_SPANS {
        return;
    }
    let exists = mentions.iter().any(|m| {
        m.paragraph_index == mention.paragraph_index
            && m.utf16_start == mention.utf16_start
            && m.utf16_end == mention.utf16_end
            && m.display == mention.display
    });
    if !exists {
        mentions.push(mention);
    }
}

pub(super) fn collect_rich_children(
    elem: &OoxmlElement,
    depth: usize,
    state: &InlineExtractState<'_>,
    out: &mut RichParagraphOut,
) {
    for child in &elem.children {
        if let Some(ce) = child.as_element() {
            collect_rich_inline_elem(ce, depth + 1, state, out);
        }
    }
}

pub(super) fn extract_newly_appended_span_text(
    spans: &[CommentRichSpan],
    before_span_count: usize,
    before_last_len: usize,
) -> String {
    let mut text = String::new();
    if before_span_count > 0
        && let Some(prev) = spans.get(before_span_count - 1)
        && before_last_len < prev.text.len()
    {
        text.push_str(&prev.text[before_last_len..]);
    }
    for s in spans.get(before_span_count..).unwrap_or(&[]) {
        text.push_str(&s.text);
    }
    text
}

pub(super) fn collect_rich_hyperlink_elem(
    elem: &OoxmlElement,
    depth: usize,
    state: &InlineExtractState<'_>,
    out: &mut RichParagraphOut,
) {
    let mut link_state = state.clone();
    if let Some(rid) = elem.attr(&XmlNamespace::Rels, "id") {
        link_state.hyperlink_url = state.hyperlink_map.get(rid).cloned();
    }
    if let Some(anchor) = elem.wml_attr("anchor").filter(|a| !a.is_empty()) {
        link_state.hyperlink_anchor = Some(anchor.to_owned());
    }
    let span_start = out.utf16_cursor;
    let before_span_count = out.spans.len();
    let before_last_len = out.spans.last().map_or(0, |s| s.text.len());
    collect_rich_children(elem, depth, &link_state, out);
    let span_end = out.utf16_cursor;
    let is_mailto = link_state
        .hyperlink_url
        .as_deref()
        .is_some_and(|u| u.to_ascii_lowercase().starts_with("mailto:"));
    if is_mailto && span_end > span_start {
        let display =
            extract_newly_appended_span_text(&out.spans, before_span_count, before_last_len);
        let user_id = link_state
            .hyperlink_url
            .as_deref()
            .and_then(|u| u.get(7..))
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        record_mention_if_absent(
            &mut out.mentions,
            CommentMention {
                display,
                handle: link_state.hyperlink_url.clone(),
                user_id,
                paragraph_index: state.paragraph_index,
                utf16_start: span_start,
                utf16_end: span_end,
            },
        );
    }
}

pub(super) fn collect_rich_mention_elem(
    elem: &OoxmlElement,
    depth: usize,
    state: &InlineExtractState<'_>,
    out: &mut RichParagraphOut,
) {
    let span_start = out.utf16_cursor;
    let before_span_count = out.spans.len();
    let before_last_len = out.spans.last().map_or(0, |s| s.text.len());
    if elem.children.iter().any(|c| c.as_element().is_some()) {
        collect_rich_children(elem, depth, state, out);
    } else if let Some(label) = attr_by_local(elem, "display")
        .or_else(|| attr_by_local(elem, "label"))
        .or_else(|| attr_by_local(elem, "text"))
    {
        out.push_span_text(label, state);
    }
    let span_end = out.utf16_cursor;
    let child_text =
        extract_newly_appended_span_text(&out.spans, before_span_count, before_last_len);
    let display = attr_by_local(elem, "display")
        .or_else(|| attr_by_local(elem, "label"))
        .or_else(|| attr_by_local(elem, "text"))
        .map(str::to_owned)
        .unwrap_or(child_text);
    if !display.is_empty() || span_end > span_start {
        record_mention_if_absent(
            &mut out.mentions,
            CommentMention {
                display,
                handle: attr_by_local(elem, "handle")
                    .or_else(|| attr_by_local(elem, "uri"))
                    .or_else(|| attr_by_local(elem, "email"))
                    .map(str::to_owned),
                user_id: attr_by_local(elem, "userId").map(str::to_owned),
                paragraph_index: state.paragraph_index,
                utf16_start: span_start,
                utf16_end: span_end,
            },
        );
    }
}

pub(super) fn collect_rich_generic_elem(
    elem: &OoxmlElement,
    depth: usize,
    state: &InlineExtractState<'_>,
    out: &mut RichParagraphOut,
) {
    if elem.is_wml("noBreakHyphen") {
        out.push_span_text("\u{2011}", state);
    } else if elem.is_wml("softHyphen") {
        out.push_span_text("\u{00AD}", state);
    } else if elem.is_wml("sym") {
        out.push_span_text("(", state);
    } else if elem.is_wml("ins") || elem.is_wml("moveTo") || is_transparent_generic_inline(elem) {
        collect_rich_children(elem, depth, state, out);
    }
}

pub(super) fn collect_rich_inline_elem(
    elem: &OoxmlElement,
    depth: usize,
    state: &InlineExtractState<'_>,
    out: &mut RichParagraphOut,
) {
    if depth > MAX_INLINE_DEPTH || is_skipped_in_final_text(elem) {
        return;
    }
    if elem.kind == NodeKind::Run || (elem.kind == NodeKind::Generic && elem.is_wml("r")) {
        let mut run_state = state.clone();
        run_state.style = parse_comment_run_style(elem, &state.style);
        collect_rich_children(elem, depth, &run_state, out);
        return;
    }
    if elem.kind == NodeKind::Hyperlink || elem.is_wml("hyperlink") {
        collect_rich_hyperlink_elem(elem, depth, state, out);
        return;
    }
    if is_mention_element(elem) {
        collect_rich_mention_elem(elem, depth, state, out);
        return;
    }

    match elem.kind {
        NodeKind::Text => {
            for child in &elem.children {
                if let Some(t) = child.as_text() {
                    out.push_span_text(&t.value, state);
                }
            }
        }
        NodeKind::Tab => out.push_span_text("\t", state),
        NodeKind::HardBreak => {
            let s = if elem.local_name.as_ref() != "cr" && elem.wml_attr("type") == Some("page") {
                "\u{000C}"
            } else {
                "\n"
            };
            out.push_span_text(s, state);
        }
        NodeKind::Drawing | NodeKind::EmbeddedObject | NodeKind::NoteReference | NodeKind::Ruby => {
            out.push_span_text("\u{FFFC}", state);
        }
        NodeKind::ContentControl => {
            if let Some(content) =
                elem.children
                    .iter()
                    .filter_map(OoxmlNode::as_element)
                    .find(|c| {
                        c.kind == NodeKind::ContentControlContent
                            || (c.kind == NodeKind::Generic && c.is_wml("sdtContent"))
                    })
            {
                collect_rich_children(content, depth, state, out);
            }
        }
        NodeKind::RevisionInsert | NodeKind::RevisionMoveTo | NodeKind::FldSimple => {
            collect_rich_children(elem, depth, state, out);
        }
        NodeKind::Generic => collect_rich_generic_elem(elem, depth, state, out),
        _ => {}
    }
}

pub(super) fn extract_comment_rich_body(
    comment_elem: &OoxmlElement,
    hyperlink_map: &BTreeMap<String, String>,
    numbering: &CommentNumberingLevelMap,
) -> (
    Vec<CommentRichParagraph>,
    Vec<CommentMention>,
    Option<String>,
    String,
) {
    let mut rich_paragraphs = Vec::new();
    let mut mentions = Vec::new();
    let mut plain_lines = Vec::new();
    let mut last_para_id = None;
    let mut list_counters = BTreeMap::new();

    for inner in &comment_elem.children {
        if rich_paragraphs.len() >= MAX_COMMENT_PARAS {
            break;
        }
        let Some(para) = inner.as_element() else {
            continue;
        };
        if para.kind != NodeKind::Paragraph {
            continue;
        }
        let p_idx = rich_paragraphs.len();
        let pid = para
            .attr(&XmlNamespace::W14, "paraId")
            .map(str::to_ascii_uppercase);
        if let Some(ref p) = pid {
            last_para_id = Some(p.clone());
        }
        let list = parse_comment_list_marker(para, numbering, &mut list_counters);
        let state = InlineExtractState {
            style: CommentRunStyle::default(),
            hyperlink_url: None,
            hyperlink_anchor: None,
            paragraph_index: p_idx,
            hyperlink_map,
        };
        let mut out = RichParagraphOut {
            spans: Vec::new(),
            mentions: Vec::new(),
            utf16_cursor: 0,
        };
        for child in &para.children {
            if let Some(ce) = child.as_element() {
                collect_rich_inline_elem(ce, 0, &state, &mut out);
            }
        }
        let para_plain: String = out.spans.iter().map(|s| s.text.as_str()).collect();
        plain_lines.push(para_plain);
        for m in out.mentions {
            record_mention_if_absent(&mut mentions, m);
        }
        rich_paragraphs.push(CommentRichParagraph {
            para_id: pid,
            list,
            spans: out.spans,
        });
    }

    (
        rich_paragraphs,
        mentions,
        last_para_id,
        plain_lines.join("\n"),
    )
}

pub(super) fn scan_comment_anchors_in_node(
    elem: &OoxmlElement,
    part_id: &PartId,
    visited: &mut usize,
    anchors: &mut BTreeMap<String, PartId>,
) {
    if *visited >= MAX_COMMENT_SCAN_VISITED {
        return;
    }
    *visited += 1;
    if matches!(
        elem.kind,
        NodeKind::CommentRangeStart | NodeKind::CommentRangeEnd | NodeKind::CommentReference
    ) && let Some(id) = elem.wml_attr("id")
    {
        anchors
            .entry(id.to_owned())
            .or_insert_with(|| part_id.clone());
    }
    for child in &elem.children {
        if let Some(child_elem) = child.as_element() {
            scan_comment_anchors_in_node(child_elem, part_id, visited, anchors);
            if *visited >= MAX_COMMENT_SCAN_VISITED {
                break;
            }
        }
    }
}

pub(super) fn collect_comment_anchor_parts(
    pkg: &OoxmlPackage,
    comments_part_id: &PartId,
) -> BTreeMap<String, PartId> {
    let mut anchors = BTreeMap::new();
    let mut visited = 0usize;
    let comments_key = part_name_key(comments_part_id.as_str());
    for (part_idx, (part_id, part)) in pkg.parts().iter().enumerate() {
        if part_idx >= MAX_COMMENT_SCAN_PARTS || visited >= MAX_COMMENT_SCAN_VISITED {
            break;
        }
        if part_name_key(part_id.as_str()) == comments_key {
            continue;
        }
        scan_comment_anchors_in_node(&part.root, part_id, &mut visited, &mut anchors);
    }
    anchors
}
