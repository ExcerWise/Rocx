use super::{
    Arc, AuthorColorIndex, BTreeMap, BTreeSet, HalfPoints, InlineInheritedState, InlineToken,
    InlineWalkContext, InlineWalkSource, MarkupFilter, MarkupViewMode, MarkupWalkOptions,
    MceContext, MceScope, NodeKind, OoxmlElement, OoxmlNode, OoxmlPackage, ParaBookmarkRefScan,
    PartId, REL_TYPE_HYPERLINK, ResolvedParagraphStyle, ResolvedRunStyle, RevisionDecoration,
    RubyAlign, StoryParagraph, StyleCascade, TargetMode, WalkedParagraph, XmlNamespace,
    block_revision_kind, detect_symbol_encoding, elem_author_opt, last_wml_child,
    remap_symbol_char, rev_author_visible, sanitize_hyperlink_url,
};

/// Walks a paragraph element using final-markup semantics (`NoMarkup`).
#[must_use]
pub fn walk_paragraph_inlines(
    pkg: &OoxmlPackage,
    part_id: &PartId,
    cascade: &StyleCascade,
    para_style: &ResolvedParagraphStyle,
    paragraph: &OoxmlElement,
) -> WalkedParagraph {
    let default_filter = MarkupFilter::default();
    let mut no_comments = Vec::new();
    walk_paragraph_inlines_for_mode(
        pkg,
        part_id,
        cascade,
        para_style,
        paragraph,
        MarkupWalkOptions::no_markup(&default_filter),
        &mut no_comments,
    )
}

/// Walks a paragraph element using the ancestor [`MceScope`] preserved on [`StoryParagraph`].
#[must_use]
pub fn walk_paragraph_inlines_for_story(
    pkg: &OoxmlPackage,
    cascade: &StyleCascade,
    para_style: &ResolvedParagraphStyle,
    story: &StoryParagraph,
    markup: MarkupWalkOptions<'_>,
    open_comments: &mut Vec<String>,
) -> WalkedParagraph {
    walk_paragraph_inlines_inner(
        pkg,
        cascade,
        para_style,
        InlineWalkSource {
            part_id: &story.part_id,
            paragraph: &story.element,
            para_scope: &story.mce_scope,
        },
        markup,
        open_comments,
    )
}

/// Walks a paragraph element aligned 1:1 with `rocx_store::project_paragraph_for_markup_mode`.
#[must_use]
pub fn walk_paragraph_inlines_for_mode(
    pkg: &OoxmlPackage,
    part_id: &PartId,
    cascade: &StyleCascade,
    para_style: &ResolvedParagraphStyle,
    paragraph: &OoxmlElement,
    markup: MarkupWalkOptions<'_>,
    open_comments: &mut Vec<String>,
) -> WalkedParagraph {
    let para_scope = MceScope::from_part_and_container(pkg.part(part_id), paragraph);
    walk_paragraph_inlines_inner(
        pkg,
        cascade,
        para_style,
        InlineWalkSource {
            part_id,
            paragraph,
            para_scope: &para_scope,
        },
        markup,
        open_comments,
    )
}

pub(super) fn walk_paragraph_inlines_inner(
    pkg: &OoxmlPackage,
    cascade: &StyleCascade,
    para_style: &ResolvedParagraphStyle,
    source: InlineWalkSource<'_>,
    markup: MarkupWalkOptions<'_>,
    open_comments: &mut Vec<String>,
) -> WalkedParagraph {
    let part_id = source.part_id;
    let paragraph = source.paragraph;
    let collect_comments = matches!(
        markup.mode,
        MarkupViewMode::AllMarkup | MarkupViewMode::SimpleMarkup
    ) && markup.filter.show_comments;
    let collect_changes = matches!(
        markup.mode,
        MarkupViewMode::AllMarkup | MarkupViewMode::SimpleMarkup
    );

    let mut para_comment_starts = BTreeMap::new();
    if collect_comments {
        for cid in open_comments.iter() {
            para_comment_starts.insert(cid.clone(), (0, false));
        }
    }

    let (block_rev_dec, ppr_change_author) = detect_ppr_and_block_change_author(paragraph, &markup);

    let mut ctx = InlineWalkContext {
        multiline_text: last_wml_child(paragraph, "pPr")
            .and_then(|props| last_wml_child(props, "pStyle"))
            .is_some_and(|style| style.wml_attr("val") == Some("RocxTextBlock")),
        pkg,
        part_id,
        cascade,
        default_run_style: &para_style.default_run_style,
        mode: markup.mode,
        filter: markup.filter,
        catalog: markup.catalog,
        mce: MceContext::standard(),
        collect_comments,
        collect_changes,
        open_comments,
        para_comment_starts,
        point_comment_refs: Vec::new(),
        comment_spans: Vec::new(),
        change_markers: Vec::new(),
        tokens: Vec::new(),
        utf16_cursor: 0,
        sdt_controls: Vec::new(),
        open_bookmarks: BTreeMap::new(),
        id_to_bookmark_name: BTreeMap::new(),
        bookmark_spans: Vec::new(),
        bookmark_start_ids: Vec::new(),
        bookmark_end_ids: Vec::new(),
    };
    ctx.walk_children(
        &paragraph.children,
        0,
        InlineInheritedState {
            hyperlink: None,
            bidi_dir: None,
            active_rev: block_rev_dec,
            allow_del_text: markup.block_allow_del_text,
        },
        source.para_scope,
    );

    if collect_comments {
        ctx.finalize_paragraph_comments();
    }

    // Close any unclosed bookmarks cleanly at paragraph end.
    let end_utf16 = ctx.utf16_cursor;
    for (id, start) in ctx.open_bookmarks {
        if let Some(name) = ctx.id_to_bookmark_name.get(&id) {
            ctx.bookmark_spans.push((name.clone(), start, end_utf16));
        }
    }

    WalkedParagraph {
        tokens: ctx.tokens,
        total_utf16_len: ctx.utf16_cursor,
        sdt_controls: ctx.sdt_controls,
        bookmark_spans: ctx.bookmark_spans,
        bookmark_start_ids: ctx.bookmark_start_ids,
        bookmark_end_ids: ctx.bookmark_end_ids,
        comment_spans: ctx.comment_spans,
        change_markers: ctx.change_markers,
        ppr_change_author,
    }
}

pub(super) fn detect_ppr_and_block_change_author(
    paragraph: &OoxmlElement,
    markup: &MarkupWalkOptions<'_>,
) -> (Option<RevisionDecoration>, Option<AuthorColorIndex>) {
    if !matches!(
        markup.mode,
        MarkupViewMode::AllMarkup | MarkupViewMode::SimpleMarkup
    ) {
        return (None, None);
    }
    let author_color = |author: &str| {
        markup
            .catalog
            .map_or(AuthorColorIndex(0), |c| c.color_for_author(author))
    };

    let mut block_dec = None;
    let mut ppr_author = None;
    if let Some((kind, author_opt)) = markup.enclosing_block_rev
        && markup.filter.show_insertions_deletions
        && author_opt.is_none_or(|a| markup.filter.is_author_visible(a))
    {
        let color = author_color(author_opt.unwrap_or(""));
        ppr_author = Some(color);
        if markup.mode == MarkupViewMode::AllMarkup {
            block_dec = Some(RevisionDecoration {
                kind,
                author_color: color,
            });
        }
    }

    if let Some(ppr) = find_wml_child(paragraph, "pPr") {
        if markup.filter.show_formatting
            && let Some(chg) = last_wml_child(ppr, "pPrChange")
            && rev_author_visible(chg, markup.filter)
        {
            ppr_author.get_or_insert_with(|| author_color(elem_author_opt(chg).unwrap_or("")));
        }
        if let Some(mark_rpr) = find_wml_child(ppr, "rPr") {
            detect_mark_rpr_change_author(mark_rpr, markup, &author_color, &mut ppr_author);
        }
    }

    (block_dec, ppr_author)
}

pub(super) fn detect_mark_rpr_change_author(
    mark_rpr: &OoxmlElement,
    markup: &MarkupWalkOptions<'_>,
    author_color: &impl Fn(&str) -> AuthorColorIndex,
    ppr_author: &mut Option<AuthorColorIndex>,
) {
    if markup.filter.show_formatting
        && let Some(chg) = last_wml_child(mark_rpr, "rPrChange")
        && rev_author_visible(chg, markup.filter)
    {
        ppr_author.get_or_insert_with(|| author_color(elem_author_opt(chg).unwrap_or("")));
    }
    if !markup.filter.show_insertions_deletions {
        return;
    }
    for child in &mark_rpr.children {
        if let Some(ce) = child.as_element()
            && block_revision_kind(ce).is_some()
            && rev_author_visible(ce, markup.filter)
        {
            ppr_author.get_or_insert_with(|| author_color(elem_author_opt(ce).unwrap_or("")));
            break;
        }
    }
}

/// Scans a `<w:p>` element for bookmark definitions and `REF` targets matching `mode` and `filter`.
pub(crate) fn scan_paragraph_bookmarks_and_refs_for_mode(
    paragraph: &OoxmlElement,
    mode: MarkupViewMode,
    filter: &MarkupFilter,
) -> (Vec<String>, BTreeSet<String>) {
    let scope = MceScope::from_part_and_container(None, paragraph);
    let mut scan = ParaBookmarkRefScan {
        mode,
        filter,
        mce: MceContext::standard(),
        bookmarks: Vec::new(),
        ref_targets: BTreeSet::new(),
        field_stack: crate::fields::RefFieldInstrStack::new(),
    };
    scan.walk_children(&paragraph.children, 0, false, &scope);
    scan.field_stack.finish(&mut scan.ref_targets);
    (scan.bookmarks, scan.ref_targets)
}

pub(super) fn first_token_style(tokens: &[InlineToken]) -> Option<ResolvedRunStyle> {
    tokens.iter().find_map(|tok| match tok {
        InlineToken::Text { style, .. }
        | InlineToken::Tab { style, .. }
        | InlineToken::PositionalTab { style, .. }
        | InlineToken::Break { style, .. }
        | InlineToken::SoftHyphen { style, .. }
        | InlineToken::Symbol { style, .. } => Some(style.clone()),
        _ => None,
    })
}

pub(super) fn decode_symbol_elem(ce: &OoxmlElement, font_family: Option<&str>) -> char {
    let raw_char = ce
        .wml_attr("char")
        .and_then(|hex| u32::from_str_radix(hex.trim(), 16).ok())
        .and_then(char::from_u32)
        .unwrap_or('(');
    if let Some(enc) = font_family.and_then(detect_symbol_encoding) {
        remap_symbol_char(enc, raw_char)
    } else {
        raw_char
    }
}

pub(super) fn parse_ruby_pr_elem(
    ruby_pr: &OoxmlElement,
    align: &mut RubyAlign,
    hps_pt: &mut Option<f32>,
    hps_raise_pt: &mut Option<f32>,
    hps_base_pt: &mut Option<f32>,
    lid: &mut Option<Arc<str>>,
) {
    for child in &ruby_pr.children {
        let Some(ce) = child.as_element() else {
            continue;
        };
        if ce.namespace != XmlNamespace::Wml {
            continue;
        }
        let Some(val) = ce.wml_attr("val") else {
            continue;
        };
        match ce.local_name.as_ref() {
            "rubyAlign" => {
                if let Some(parsed) = RubyAlign::from_wml(val) {
                    *align = parsed;
                }
            }
            "hps" => {
                if let Ok(hp) = val.trim().parse::<u32>()
                    && hp > 0
                {
                    *hps_pt = Some(HalfPoints(hp.min(3276)).to_points().value() as f32);
                }
            }
            "hpsRaise" => {
                if let Ok(hp) = val.trim().parse::<u32>() {
                    *hps_raise_pt = Some(HalfPoints(hp.min(3276)).to_points().value() as f32);
                }
            }
            "hpsBaseText" => {
                if let Ok(hp) = val.trim().parse::<u32>()
                    && hp > 0
                {
                    *hps_base_pt = Some(HalfPoints(hp.min(3276)).to_points().value() as f32);
                }
            }
            "lid" if !val.trim().is_empty() => {
                *lid = Some(Arc::from(val.trim()));
            }
            _ => {}
        }
    }
}

pub(super) fn resolve_hyperlink_target(
    pkg: &OoxmlPackage,
    part_id: &PartId,
    elem: &OoxmlElement,
) -> Option<Arc<str>> {
    if let Some(anchor) = elem.wml_attr("anchor").filter(|s| !s.trim().is_empty()) {
        return Some(Arc::from(format!("#{anchor}")));
    }
    let rel_id = elem.attr(&XmlNamespace::Rels, "id")?;
    for rel in pkg.relationships().for_owner(Some(part_id)) {
        if rel.id == rel_id && rel.rel_type == REL_TYPE_HYPERLINK {
            if rel.target_mode == TargetMode::External {
                return sanitize_hyperlink_url(&rel.raw_target).map(|u| Arc::from(u.as_str()));
            }
            if let Some(resolved) = &rel.resolved_target {
                return Some(Arc::from(resolved.as_str()));
            }
        }
    }
    None
}

pub(super) fn is_skipped_non_revision_inline(elem: &OoxmlElement) -> bool {
    matches!(
        elem.kind,
        NodeKind::ParagraphProperties | NodeKind::RunProperties | NodeKind::CommentReference
    ) || elem.kind.is_range_marker_kind()
}

pub(super) fn is_skipped_non_revision_run_child(elem: &OoxmlElement) -> bool {
    matches!(
        elem.kind,
        NodeKind::RunProperties | NodeKind::CommentReference
    ) || elem.kind.is_range_marker_kind()
}

pub(super) fn find_wml_child<'a>(elem: &'a OoxmlElement, local: &str) -> Option<&'a OoxmlElement> {
    elem.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|c| c.is_wml(local))
        .map(Arc::as_ref)
}

pub(super) fn find_wml_val<'a>(elem: &'a OoxmlElement, local: &str) -> Option<&'a str> {
    find_wml_child(elem, local).and_then(|c| c.wml_attr("val"))
}

pub(super) fn on_off_is_true(raw: &str) -> bool {
    !matches!(raw.trim(), "0" | "false" | "off")
}

/// Returns `true` for Unicode bidirectional formatting control characters (`ALM`, `LRM`, `RLM`,
/// embeddings, overrides, and isolates).
pub(crate) const fn is_bidi_control_char(ch: char) -> bool {
    matches!(
        ch,
        '\u{061C}' | '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}'
    )
}

pub(super) fn pict_has_absolute_shape(pict: &OoxmlElement) -> bool {
    pict.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .filter(|el| {
            matches!(
                el.local_name.as_ref(),
                "shape"
                    | "rect"
                    | "roundrect"
                    | "oval"
                    | "line"
                    | "polyline"
                    | "arc"
                    | "curve"
                    | "group"
            )
        })
        .any(|shape| {
            shape
                .attributes
                .iter()
                .find(|a| a.local_name.as_ref() == "style")
                .is_some_and(|a| {
                    a.value.split(';').any(|decl| {
                        decl.split_once(':').is_some_and(|(k, v)| {
                            k.trim().eq_ignore_ascii_case("position")
                                && v.trim().eq_ignore_ascii_case("absolute")
                        })
                    })
                })
        })
}
