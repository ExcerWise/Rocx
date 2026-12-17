use super::{
    Arc, BTreeMap, BookmarkPageLocation, CollectedIndexEntry, CompiledIndexEntry,
    CompiledIndexGroup, CompiledIndexPageRef, IndexSpec, InlineToken, RawIndexNode,
    ResolvedInlinePiece, ResolvedRunStyle, split_xe_levels,
};

pub(super) fn first_resolved_token_style(tokens: &[InlineToken]) -> Option<ResolvedRunStyle> {
    tokens.iter().find_map(|tok| match tok {
        InlineToken::Text { style, .. }
        | InlineToken::Tab { style, .. }
        | InlineToken::PositionalTab { style, .. }
        | InlineToken::Symbol { style, .. } => Some(style.clone()),
        _ => None,
    })
}

pub(super) fn first_token_hyperlink(tokens: &[InlineToken]) -> Option<Arc<str>> {
    tokens.iter().find_map(|tok| match tok {
        InlineToken::Text { hyperlink, .. } => hyperlink.clone(),
        _ => None,
    })
}

pub(super) fn update_range_from_token(
    tok: &InlineToken,
    start: &mut Option<u32>,
    end: &mut Option<u32>,
) {
    let (s, l) = match tok {
        InlineToken::Text {
            utf16_start,
            utf16_len,
            ..
        } => (*utf16_start, *utf16_len),
        InlineToken::Tab { utf16_start, .. }
        | InlineToken::PositionalTab { utf16_start, .. }
        | InlineToken::Break { utf16_start, .. }
        | InlineToken::SoftHyphen { utf16_start, .. }
        | InlineToken::Drawing { utf16_start, .. }
        | InlineToken::EmbeddedObject { utf16_start, .. }
        | InlineToken::NoteSeparator { utf16_start, .. }
        | InlineToken::Symbol { utf16_start, .. } => (*utf16_start, 1),
        InlineToken::NoteReference {
            utf16_start,
            utf16_len,
            ..
        } => (*utf16_start, *utf16_len),
        InlineToken::FldSimple {
            utf16_start,
            cached_utf16_len,
            ..
        } => (*utf16_start, *cached_utf16_len),
        _ => return,
    };
    *start = Some(start.map_or(s, |prev| prev.min(s)));
    *end = Some(end.map_or(s + l, |prev| prev.max(s + l)));
}

pub(super) fn push_piece_as_token_range(
    piece: &ResolvedInlinePiece,
    start: &mut Option<u32>,
    end: &mut Option<u32>,
) {
    let (s, l) = match piece {
        ResolvedInlinePiece::Text {
            utf16_start,
            utf16_len,
            ..
        }
        | ResolvedInlinePiece::Hidden {
            utf16_start,
            utf16_len,
            ..
        }
        | ResolvedInlinePiece::Tab {
            utf16_start,
            utf16_len,
            ..
        }
        | ResolvedInlinePiece::Break {
            utf16_start,
            utf16_len,
            ..
        }
        | ResolvedInlinePiece::SoftHyphen {
            utf16_start,
            utf16_len,
            ..
        }
        | ResolvedInlinePiece::Drawing {
            utf16_start,
            utf16_len,
            ..
        }
        | ResolvedInlinePiece::AttachmentCard {
            utf16_start,
            utf16_len,
            ..
        }
        | ResolvedInlinePiece::Ruby {
            utf16_start,
            utf16_len,
            ..
        }
        | ResolvedInlinePiece::Math {
            utf16_start,
            utf16_len,
            ..
        }
        | ResolvedInlinePiece::NoteReference {
            utf16_start,
            utf16_len,
            ..
        }
        | ResolvedInlinePiece::NoteSeparator {
            utf16_start,
            utf16_len,
            ..
        }
        | ResolvedInlinePiece::BidiControl {
            utf16_start,
            utf16_len,
            ..
        }
        | ResolvedInlinePiece::Barcode {
            utf16_start,
            utf16_len,
            ..
        } => (*utf16_start, *utf16_len),
    };
    *start = Some(start.map_or(s, |prev| prev.min(s)));
    *end = Some(end.map_or(s + l, |prev| prev.max(s + l)));
}

pub(super) fn index_entry_matches_type(entry: &CollectedIndexEntry, spec: &IndexSpec) -> bool {
    let want = spec
        .entry_type
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let have = entry
        .entry_type
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    match (want, have) {
        (Some(w), Some(h)) => w.eq_ignore_ascii_case(h),
        (None, None) => true,
        _ => false,
    }
}

pub(super) fn resolve_entry_levels(
    entry: &CollectedIndexEntry,
) -> Option<(String, Option<String>, Option<String>)> {
    let (main, mut sub, mut sub_sub) = if entry.main_entry.trim().is_empty() {
        if entry.text.trim().is_empty() {
            return None;
        }
        split_xe_levels(&entry.text)
    } else {
        (
            entry.main_entry.clone(),
            entry.sub_entry.clone().filter(|s| !s.trim().is_empty()),
            entry.sub_sub_entry.clone().filter(|s| !s.trim().is_empty()),
        )
    };
    if main.trim().is_empty() {
        return None;
    }
    if sub.is_none() && sub_sub.is_some() {
        sub = sub_sub.take();
    }
    Some((main, sub, sub_sub))
}

pub(super) fn index_group_heading(main_entry: &str) -> String {
    let Some(ch) = main_entry.trim_start().chars().next() else {
        return "#".to_owned();
    };
    if ch.is_ascii_alphabetic() {
        ch.to_ascii_uppercase().to_string()
    } else if ch.is_alphabetic() {
        ch.to_uppercase().to_string()
    } else {
        "#".to_owned()
    }
}

pub(super) fn record_page_into_raw_node(
    node: &mut RawIndexNode,
    page_index: usize,
    page_display: &str,
    bold: bool,
    italic: bool,
) {
    let trimmed = page_display.trim();
    if let Ok(num) = trimmed.parse::<u32>() {
        let flags = node.numeric_pages.entry(num).or_insert((false, false));
        flags.0 |= bold;
        flags.1 |= italic;
    } else if !trimmed.is_empty() {
        let flags = node
            .non_numeric_pages
            .entry((page_index, trimmed.to_owned()))
            .or_insert((false, false));
        flags.0 |= bold;
        flags.1 |= italic;
    }
}

pub(super) fn record_entry_occurrence(
    node: &mut RawIndexNode,
    entry: &CollectedIndexEntry,
    bookmarks: &BTreeMap<String, BookmarkPageLocation>,
) {
    if let Some(ref xref) = entry.cross_ref_text
        && !xref.trim().is_empty()
    {
        node.cross_refs.insert(xref.trim().to_owned());
        return;
    }
    if let Some(ref bm_name) = entry.range_bookmark
        && let Some(bm) = bookmarks.get(bm_name)
    {
        let start_d = bm.display_page_number.trim();
        let end_d = bm.end_display_page_number.trim();
        if bm.end_page_index > bm.page_index && !end_d.is_empty() && end_d != start_d {
            let flags = node
                .range_refs
                .entry((bm.page_index, start_d.to_owned(), end_d.to_owned()))
                .or_insert((false, false));
            flags.0 |= entry.bold_page;
            flags.1 |= entry.italic_page;
            return;
        }
        record_page_into_raw_node(
            node,
            bm.page_index,
            start_d,
            entry.bold_page,
            entry.italic_page,
        );
        return;
    }
    record_page_into_raw_node(
        node,
        entry.page_index,
        &entry.page_number,
        entry.bold_page,
        entry.italic_page,
    );
}

pub(super) fn sort_key_for_page_str(s: &str, fallback_idx: usize) -> (u8, u32, usize) {
    if let Ok(num) = s.trim().parse::<u32>() {
        (1, num, fallback_idx)
    } else {
        (0, 0, fallback_idx)
    }
}

pub(super) fn push_collapsed_numeric_refs(
    numeric_pages: &BTreeMap<u32, (bool, bool)>,
    out: &mut Vec<((u8, u32, usize), CompiledIndexPageRef)>,
) {
    let nums: Vec<(u32, bool, bool)> = numeric_pages
        .iter()
        .map(|(&n, &(b, i))| (n, b, i))
        .collect();
    let mut idx = 0usize;
    while idx < nums.len() {
        let (start_n, bold, italic) = nums[idx];
        let mut end_idx = idx;
        while end_idx + 1 < nums.len() {
            let (next_n, nb, ni) = nums[end_idx + 1];
            if next_n == nums[end_idx].0 + 1 && nb == bold && ni == italic {
                end_idx += 1;
            } else {
                break;
            }
        }
        let end_n = nums[end_idx].0;
        if end_n.saturating_sub(start_n) >= 2 {
            out.push((
                (1, start_n, 0),
                CompiledIndexPageRef {
                    text: format!("{start_n}\u{2013}{end_n}"),
                    bold,
                    italic,
                },
            ));
        } else {
            for &(n, b, it) in &nums[idx..=end_idx] {
                out.push((
                    (1, n, 0),
                    CompiledIndexPageRef {
                        text: n.to_string(),
                        bold: b,
                        italic: it,
                    },
                ));
            }
        }
        idx = end_idx + 1;
    }
}

pub(super) fn compile_raw_node(node: RawIndexNode, level: u8) -> CompiledIndexEntry {
    let mut sorted_refs: Vec<((u8, u32, usize), CompiledIndexPageRef)> = Vec::new();
    push_collapsed_numeric_refs(&node.numeric_pages, &mut sorted_refs);
    for ((page_idx, disp), (bold, italic)) in &node.non_numeric_pages {
        sorted_refs.push((
            (0, 0, *page_idx),
            CompiledIndexPageRef {
                text: disp.clone(),
                bold: *bold,
                italic: *italic,
            },
        ));
    }
    for ((start_idx, start_d, end_d), (bold, italic)) in &node.range_refs {
        sorted_refs.push((
            sort_key_for_page_str(start_d, *start_idx),
            CompiledIndexPageRef {
                text: format!("{start_d}\u{2013}{end_d}"),
                bold: *bold,
                italic: *italic,
            },
        ));
    }
    sorted_refs.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.text.cmp(&b.1.text)));

    let page_refs: Vec<CompiledIndexPageRef> = sorted_refs.into_iter().map(|(_, r)| r).collect();
    let pages_text = page_refs
        .iter()
        .map(|r| r.text.as_str())
        .collect::<Vec<_>>()
        .join(", ");
    let bold_page = page_refs.iter().any(|r| r.bold);
    let italic_page = page_refs.iter().any(|r| r.italic);
    let cross_ref_text = if node.cross_refs.is_empty() {
        None
    } else {
        Some(node.cross_refs.into_iter().collect::<Vec<_>>().join("; "))
    };
    let sub_entries = node
        .children
        .into_values()
        .map(|child| compile_raw_node(child, (level + 1).min(3)))
        .collect();

    CompiledIndexEntry {
        level,
        text: node.label,
        page_refs,
        pages_text,
        cross_ref_text,
        bold_page,
        italic_page,
        sub_entries,
    }
}

/// Compiles collected `XE` entries into deterministic alphabetical groups (`#`, `A`..`Z`),
/// splitting colon subentries up to 3 levels, deduplicating pages, collapsing 3+ consecutive
/// integer pages into `start–end` ranges, and resolving `\r` bookmark page ranges.
#[must_use]
pub fn build_alphabetical_index_entries(
    entries: &[CollectedIndexEntry],
    spec: &IndexSpec,
    bookmarks: &BTreeMap<String, BookmarkPageLocation>,
) -> Vec<CompiledIndexGroup> {
    let mut groups: BTreeMap<String, BTreeMap<(String, String), RawIndexNode>> = BTreeMap::new();
    for entry in entries {
        if !index_entry_matches_type(entry, spec) {
            continue;
        }
        let Some((main, sub, sub_sub)) = resolve_entry_levels(entry) else {
            continue;
        };
        let heading = index_group_heading(&main);
        let group_map = groups.entry(heading).or_default();
        let main_node = group_map
            .entry((main.to_lowercase(), main.clone()))
            .or_insert_with(|| RawIndexNode {
                label: main,
                ..RawIndexNode::default()
            });
        let target = if let Some(s) = sub {
            let sub_node = main_node
                .children
                .entry((s.to_lowercase(), s.clone()))
                .or_insert_with(|| RawIndexNode {
                    label: s,
                    ..RawIndexNode::default()
                });
            if let Some(ss) = sub_sub {
                sub_node
                    .children
                    .entry((ss.to_lowercase(), ss.clone()))
                    .or_insert_with(|| RawIndexNode {
                        label: ss,
                        ..RawIndexNode::default()
                    })
            } else {
                sub_node
            }
        } else {
            main_node
        };
        record_entry_occurrence(target, entry, bookmarks);
    }

    groups
        .into_iter()
        .map(|(heading, entries_map)| CompiledIndexGroup {
            heading,
            entries: entries_map
                .into_values()
                .map(|node| compile_raw_node(node, 1))
                .collect(),
        })
        .collect()
}

pub(super) fn format_single_index_entry_text(
    entry: &CompiledIndexEntry,
    separator: &str,
) -> String {
    let sep = if separator.is_empty() {
        ", "
    } else {
        separator
    };
    match (
        !entry.pages_text.is_empty(),
        entry.cross_ref_text.as_deref(),
    ) {
        (true, Some(xref)) => format!("{}{sep}{}; {xref}", entry.text, entry.pages_text),
        (true, None) => format!("{}{sep}{}", entry.text, entry.pages_text),
        (false, Some(xref)) => format!("{}{sep}{xref}", entry.text),
        (false, None) => entry.text.clone(),
    }
}

pub(super) fn push_run_in_parts(
    entry: &CompiledIndexEntry,
    separator: &str,
    parts: &mut Vec<String>,
) {
    parts.push(format_single_index_entry_text(entry, separator));
    for sub in &entry.sub_entries {
        push_run_in_parts(sub, separator, parts);
    }
}

pub(super) fn push_indented_paragraphs(
    entry: &CompiledIndexEntry,
    separator: &str,
    out: &mut Vec<rocx_store::CompiledIndexParagraph>,
) {
    let style_id = match entry.level {
        1 => "Index1",
        2 => "Index2",
        _ => "Index3",
    };
    out.push(rocx_store::CompiledIndexParagraph {
        text: format_single_index_entry_text(entry, separator),
        style_id: style_id.to_owned(),
        is_heading: false,
    });
    for sub in &entry.sub_entries {
        push_indented_paragraphs(sub, separator, out);
    }
}

/// Converts compiled alphabetical index groups into OOXML paragraph payloads (`IndexHeading`/`Index1..3`).
#[must_use]
pub fn format_index_paragraphs(
    groups: &[CompiledIndexGroup],
    spec: &IndexSpec,
) -> Vec<rocx_store::CompiledIndexParagraph> {
    let mut out = Vec::new();
    for group in groups {
        if let Some(ref tmpl) = spec.heading_template {
            let heading_text = if tmpl.is_empty() {
                String::new()
            } else if tmpl == "a" && group.heading.chars().all(char::is_alphabetic) {
                group.heading.to_lowercase()
            } else {
                group.heading.clone()
            };
            out.push(rocx_store::CompiledIndexParagraph {
                text: heading_text,
                style_id: "IndexHeading".to_owned(),
                is_heading: true,
            });
        }
        for main in &group.entries {
            if spec.run_in {
                let mut parts = Vec::new();
                push_run_in_parts(main, &spec.separator, &mut parts);
                out.push(rocx_store::CompiledIndexParagraph {
                    text: parts.join("; "),
                    style_id: "Index1".to_owned(),
                    is_heading: false,
                });
            } else {
                push_indented_paragraphs(main, &spec.separator, &mut out);
            }
        }
    }
    out
}
