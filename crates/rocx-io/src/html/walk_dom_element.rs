use super::{
    ActiveHtmlList, AstBuildCtx, CancellationToken, DomElem, DomNode, HtmlBlock, HtmlDocAst,
    HtmlImageAsset, HtmlInline, HtmlLinkTarget, HtmlPara, HtmlParaStyle, HtmlParseBudget,
    HtmlResolvedImage, HtmlRunStyle, ImportWarningKind, IoError, MAX_HTML_DEPTH, MAX_IMAGE_BYTES,
    MAX_WORD_LIST_LEVEL, ResourceLimits, WarningCollector, apply_element_styles,
    charge_or_reuse_media, decode_data_image_uri, escape_xml, escape_xml_attr,
    has_remote_or_unsafe_scheme, is_valid_xml_text, push_html_warning, resolve_image_emu,
    sanitize_hyperlink_url, walk_inline_element, walk_table_element,
};

pub(super) fn convert_dom_to_ast(
    root: &DomElem,
    limits: &ResourceLimits,
    budget: &mut HtmlParseBudget,
    cancel: &CancellationToken,
    warnings: &mut WarningCollector,
    resolve_relative_image: &mut dyn FnMut(&str) -> Result<Option<HtmlResolvedImage>, IoError>,
) -> Result<HtmlDocAst, IoError> {
    let mut ctx = AstBuildCtx::new(limits, budget, cancel, warnings, resolve_relative_image);
    let base_para = HtmlParaStyle::default();
    let base_run = HtmlRunStyle::default();
    walk_dom_children(&root.children, 0, &base_para, &base_run, &mut ctx)?;
    ctx.flush_para();
    Ok(ctx.ast)
}

pub(super) fn walk_dom_children(
    nodes: &[DomNode],
    depth: usize,
    para_style: &HtmlParaStyle,
    run_style: &HtmlRunStyle,
    ctx: &mut AstBuildCtx<'_>,
) -> Result<(), IoError> {
    if depth > MAX_HTML_DEPTH {
        return Ok(());
    }
    for node in nodes {
        ctx.cancel.check()?;
        match node {
            DomNode::Text(text) => {
                emit_dom_text(text, para_style, run_style, ctx);
            }
            DomNode::Element(elem) => {
                walk_dom_element(elem, depth + 1, para_style, run_style, ctx)?;
            }
        }
    }
    Ok(())
}

pub(super) fn emit_dom_text(
    raw: &str,
    para_style: &HtmlParaStyle,
    run_style: &HtmlRunStyle,
    ctx: &mut AstBuildCtx<'_>,
) {
    let clean = strip_invalid_xml_chars(raw);
    if clean.is_empty() {
        return;
    }
    if !ctx.in_pre && clean.trim().is_empty() {
        if let Some(p) = ctx.active_para.as_mut()
            && let Some(HtmlInline::Text { text, .. }) = p.inlines.last_mut()
            && !text.ends_with(' ')
        {
            text.push(' ');
        }
        return;
    }
    ctx.ensure_para(para_style);
    if ctx.in_pre {
        emit_preformatted_text(&clean, para_style, run_style, ctx);
        return;
    }
    let normalized = collapse_html_whitespace(&clean);
    if normalized.is_empty() {
        return;
    }
    if let Some(p) = ctx.active_para.as_mut() {
        let mut to_push = normalized.as_str();
        if p.inlines.is_empty() || ends_with_html_space(&p.inlines) {
            to_push = to_push.trim_start_matches(' ');
        }
        if !to_push.is_empty() {
            let owned = to_push.to_owned();
            push_text_inline(ctx, owned, run_style);
        }
    }
}

pub(super) fn ends_with_html_space(inlines: &[HtmlInline]) -> bool {
    match inlines.last() {
        Some(HtmlInline::Text { text, .. }) => text.ends_with(' '),
        Some(HtmlInline::Break { .. }) => true,
        Some(HtmlInline::Hyperlink { inlines: inner, .. }) => ends_with_html_space(inner),
        _ => false,
    }
}

/// Appends `text` to the active paragraph, extending the previous text inline when it has the
/// same run style so that equally formatted adjacent text always forms a single run (as Word
/// coalesces them), independent of how the HTML source split it into nodes.
pub(super) fn push_text_inline(ctx: &mut AstBuildCtx<'_>, text: String, style: &HtmlRunStyle) {
    let Some(p) = ctx.active_para.as_mut() else {
        return;
    };
    if let Some(HtmlInline::Text {
        text: last,
        style: last_style,
    }) = p.inlines.last_mut()
        && last_style == style
    {
        last.push_str(&text);
        return;
    }
    p.inlines.push(HtmlInline::Text {
        text,
        style: style.clone(),
    });
}

pub(super) fn emit_preformatted_text(
    text: &str,
    para_style: &HtmlParaStyle,
    run_style: &HtmlRunStyle,
    ctx: &mut AstBuildCtx<'_>,
) {
    let mut style = run_style.clone();
    if !para_style.code_block {
        style.monospace = true;
    }
    for (idx, line) in text.split('\n').enumerate() {
        if idx > 0
            && let Some(p) = ctx.active_para.as_mut()
        {
            p.inlines.push(HtmlInline::Break { page: false });
        }
        let clean_line = line.strip_suffix('\r').unwrap_or(line);
        if !clean_line.is_empty() {
            push_text_inline(ctx, clean_line.to_owned(), &style);
        }
    }
}

pub(super) fn collapse_html_whitespace(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut prev_ws = false;
    for ch in s.chars() {
        if ch.is_ascii_whitespace() {
            if !prev_ws {
                out.push(' ');
                prev_ws = true;
            }
        } else {
            out.push(ch);
            prev_ws = false;
        }
    }
    out
}

pub(crate) fn strip_invalid_xml_chars(s: &str) -> String {
    if is_valid_xml_text(s) {
        return s.to_owned();
    }
    s.chars()
        .filter(|&c| {
            matches!(
                c as u32,
                0x09 | 0x0A | 0x0D | 0x20..=0xD7FF | 0xE000..=0xFFFD | 0x10000..=0x10FFFF
            )
        })
        .collect()
}

pub(crate) fn escape_clean_xml(s: &str) -> Result<String, IoError> {
    if is_valid_xml_text(s) {
        Ok(escape_xml(s)?.into_owned())
    } else {
        Ok(escape_xml(&strip_invalid_xml_chars(s))?.into_owned())
    }
}

pub(crate) fn escape_clean_xml_attr(s: &str) -> Result<String, IoError> {
    if is_valid_xml_text(s) {
        Ok(escape_xml_attr(s)?.into_owned())
    } else {
        Ok(escape_xml_attr(&strip_invalid_xml_chars(s))?.into_owned())
    }
}

pub(super) fn walk_dom_element(
    elem: &DomElem,
    depth: usize,
    parent_para: &HtmlParaStyle,
    parent_run: &HtmlRunStyle,
    ctx: &mut AstBuildCtx<'_>,
) -> Result<(), IoError> {
    if depth > MAX_HTML_DEPTH {
        return Ok(());
    }
    if is_disallowed_embed_tag(&elem.tag) {
        push_html_warning(
            ctx.warnings,
            ImportWarningKind::Loss,
            format!("stripped disallowed <{}> element", elem.tag),
        );
        return Ok(());
    }
    match elem.tag.as_str() {
        "head" => extract_head_metadata(elem, ctx),
        "html" => {
            if let Some(lang) = elem
                .attrs
                .get("lang")
                .or_else(|| elem.attrs.get("xml:lang"))
                .map(|s| strip_invalid_xml_chars(s.trim()))
                .filter(|s| !s.is_empty())
            {
                ctx.ast.lang = Some(lang);
            }
            walk_dom_children(&elem.children, depth, parent_para, parent_run, ctx)
        }
        "svg" => walk_svg_images_only(elem, depth, parent_para, ctx),
        "style" | "meta" | "link" | "base" | "title" | "noscript" | "template" | "nav"
            if elem.attrs.get("epub:type").map(String::as_str) == Some("toc") =>
        {
            Ok(())
        }
        "title" => {
            if ctx.ast.title.is_none() {
                let t = collect_dom_text(elem, 0);
                let clean = strip_invalid_xml_chars(t.trim());
                if !clean.is_empty() {
                    ctx.ast.title = Some(clean);
                }
            }
            Ok(())
        }
        "style" | "meta" | "link" | "base" | "noscript" | "template" => Ok(()),
        "section" if is_footnotes_container(elem) => extract_footnotes_section(elem, depth, ctx),
        "aside" if elem.attrs.get("epub:type").map(String::as_str) == Some("footnote") => {
            extract_single_footnote_elem(elem, depth, ctx)
        }
        "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
            walk_heading_element(elem, depth, parent_para, parent_run, ctx)
        }
        "p" | "div" | "section" | "article" | "header" | "footer" | "main" | "body" | "aside" => {
            walk_block_container(elem, depth, parent_para, parent_run, ctx)
        }
        "blockquote" => {
            ctx.flush_para();
            ctx.blockquote_depth = ctx.blockquote_depth.saturating_add(1);
            let res = walk_dom_children(&elem.children, depth, parent_para, parent_run, ctx);
            ctx.flush_para();
            ctx.blockquote_depth = ctx.blockquote_depth.saturating_sub(1);
            res
        }
        "pre" => {
            ctx.flush_para();
            let was_pre = ctx.in_pre;
            ctx.in_pre = true;
            let (mut next_para, next_run) = apply_element_styles(elem, parent_para, parent_run);
            next_para.code_block = true;
            if !has_block_child(&elem.children) {
                ctx.ensure_para(&next_para);
            }
            let res = walk_dom_children(&elem.children, depth, &next_para, &next_run, ctx);
            ctx.flush_para();
            ctx.in_pre = was_pre;
            res
        }
        "br" => {
            ctx.ensure_para(parent_para);
            if let Some(p) = ctx.active_para.as_mut() {
                p.inlines.push(HtmlInline::Break { page: false });
            }
            Ok(())
        }
        "hr" => {
            ctx.flush_para();
            let (mut p_style, _) = apply_element_styles(elem, parent_para, parent_run);
            p_style.code_block = false;
            ctx.push_block(HtmlBlock::Paragraph(HtmlPara {
                style: p_style,
                inlines: Vec::new(),
                is_hr: true,
            }));
            Ok(())
        }
        "ul" | "ol" => walk_list_container(elem, depth, parent_para, parent_run, ctx),
        "li" => walk_list_item(elem, depth, parent_para, parent_run, ctx),
        "table" => walk_table_element(elem, depth, ctx),
        "a" => walk_anchor_element(elem, depth, parent_para, parent_run, ctx),
        "img" => walk_image_element(elem, parent_para, parent_run, ctx),
        _ => walk_inline_element(elem, depth, parent_para, parent_run, ctx),
    }
}

pub(super) fn is_disallowed_embed_tag(tag: &str) -> bool {
    matches!(
        tag,
        "script" | "iframe" | "object" | "embed" | "applet" | "frame" | "frameset"
    )
}

pub(super) fn is_footnotes_container(elem: &DomElem) -> bool {
    elem.attrs
        .get("epub:type")
        .is_some_and(|v| v.split_whitespace().any(|t| t == "footnotes"))
        || elem
            .attrs
            .get("class")
            .is_some_and(|c| c.split_whitespace().any(|t| t == "footnotes"))
}

pub(super) fn extract_head_metadata(
    head: &DomElem,
    ctx: &mut AstBuildCtx<'_>,
) -> Result<(), IoError> {
    for node in &head.children {
        let DomNode::Element(ce) = node else {
            continue;
        };
        if ce.tag == "title" {
            let t = collect_dom_text(ce, 0);
            let clean = strip_invalid_xml_chars(t.trim());
            if !clean.is_empty() && ctx.ast.title.is_none() {
                ctx.ast.title = Some(clean);
            }
        } else if ce.tag == "meta"
            && ce
                .attrs
                .get("name")
                .is_some_and(|n| n.eq_ignore_ascii_case("author"))
            && let Some(content) = ce.attrs.get("content")
        {
            let clean = strip_invalid_xml_chars(content.trim());
            if !clean.is_empty() && ctx.ast.author.is_none() {
                ctx.ast.author = Some(clean);
            }
        }
    }
    Ok(())
}

pub(super) fn collect_dom_text(elem: &DomElem, depth: usize) -> String {
    if depth > 32 {
        return String::new();
    }
    let mut out = String::new();
    for node in &elem.children {
        match node {
            DomNode::Text(t) => out.push_str(t),
            DomNode::Element(ce) => out.push_str(&collect_dom_text(ce, depth + 1)),
        }
    }
    out
}

pub(super) fn walk_svg_images_only(
    elem: &DomElem,
    depth: usize,
    parent_para: &HtmlParaStyle,
    ctx: &mut AstBuildCtx<'_>,
) -> Result<(), IoError> {
    if depth > MAX_HTML_DEPTH {
        return Ok(());
    }
    for child in &elem.children {
        let DomNode::Element(ce) = child else {
            continue;
        };
        if ce.tag == "script" {
            push_html_warning(
                ctx.warnings,
                ImportWarningKind::Loss,
                "stripped disallowed <script> inside <svg>",
            );
            continue;
        }
        if ce.tag == "image" {
            walk_image_element(ce, parent_para, &HtmlRunStyle::default(), ctx)?;
        } else {
            walk_svg_images_only(ce, depth + 1, parent_para, ctx)?;
        }
    }
    Ok(())
}

pub(super) fn walk_heading_element(
    elem: &DomElem,
    depth: usize,
    parent_para: &HtmlParaStyle,
    parent_run: &HtmlRunStyle,
    ctx: &mut AstBuildCtx<'_>,
) -> Result<(), IoError> {
    ctx.flush_para();
    let lvl = elem
        .tag
        .as_bytes()
        .get(1)
        .and_then(|b| b.checked_sub(b'1'))
        .unwrap_or(0)
        .min(5);
    let (mut p_style, r_style) = apply_element_styles(elem, parent_para, parent_run);
    p_style.outline_lvl = Some(lvl);
    ctx.ensure_para(&p_style);
    walk_dom_children(&elem.children, depth, &p_style, &r_style, ctx)?;
    ctx.flush_para();
    Ok(())
}

pub(super) fn walk_block_container(
    elem: &DomElem,
    depth: usize,
    parent_para: &HtmlParaStyle,
    parent_run: &HtmlRunStyle,
    ctx: &mut AstBuildCtx<'_>,
) -> Result<(), IoError> {
    let is_para = elem.tag == "p";
    let (p_style, r_style) = apply_element_styles(elem, parent_para, parent_run);
    if is_para || has_block_child(&elem.children) {
        ctx.flush_para();
        if is_para {
            ctx.ensure_para(&p_style);
        }
        walk_dom_children(&elem.children, depth, &p_style, &r_style, ctx)?;
        ctx.flush_para();
    } else {
        walk_dom_children(&elem.children, depth, &p_style, &r_style, ctx)?;
    }
    Ok(())
}

pub(super) fn has_block_child(nodes: &[DomNode]) -> bool {
    nodes.iter().any(|n| match n {
        DomNode::Element(ce) => matches!(
            ce.tag.as_str(),
            "p" | "div"
                | "h1"
                | "h2"
                | "h3"
                | "h4"
                | "h5"
                | "h6"
                | "ul"
                | "ol"
                | "table"
                | "blockquote"
                | "pre"
                | "hr"
                | "section"
                | "article"
        ),
        DomNode::Text(_) => false,
    })
}

pub(super) fn walk_list_container(
    elem: &DomElem,
    depth: usize,
    parent_para: &HtmlParaStyle,
    parent_run: &HtmlRunStyle,
    ctx: &mut AstBuildCtx<'_>,
) -> Result<(), IoError> {
    ctx.flush_para();
    let ordered = elem.tag == "ol";
    let start = elem
        .attrs
        .get("start")
        .and_then(|s| s.trim().parse::<u32>().ok())
        .filter(|&v| v > 0)
        .unwrap_or(1);
    let level = u8::try_from(ctx.list_stack.len())
        .unwrap_or(MAX_WORD_LIST_LEVEL)
        .min(MAX_WORD_LIST_LEVEL);
    ctx.list_stack.push(ActiveHtmlList {
        num_id: None,
        ordered,
        start,
        level,
    });
    let res = walk_dom_children(&elem.children, depth, parent_para, parent_run, ctx);
    ctx.flush_para();
    ctx.list_stack.pop();
    res
}

pub(super) fn walk_list_item(
    elem: &DomElem,
    depth: usize,
    parent_para: &HtmlParaStyle,
    parent_run: &HtmlRunStyle,
    ctx: &mut AstBuildCtx<'_>,
) -> Result<(), IoError> {
    ctx.flush_para();
    ctx.pending_list_marker = ctx.list_stack.len().checked_sub(1);
    let (p_style, r_style) = apply_element_styles(elem, parent_para, parent_run);
    walk_dom_children(&elem.children, depth, &p_style, &r_style, ctx)?;
    ctx.flush_para();
    ctx.pending_list_marker = None;
    Ok(())
}

pub(super) fn extract_footnotes_section(
    elem: &DomElem,
    depth: usize,
    ctx: &mut AstBuildCtx<'_>,
) -> Result<(), IoError> {
    ctx.flush_para();
    for child in &elem.children {
        let DomNode::Element(ce) = child else {
            continue;
        };
        if ce.tag == "ol" || ce.tag == "ul" {
            for li_node in &ce.children {
                if let DomNode::Element(li) = li_node
                    && li.tag == "li"
                {
                    extract_single_footnote_elem(li, depth + 1, ctx)?;
                }
            }
        } else if matches!(ce.tag.as_str(), "aside" | "p" | "div") {
            extract_single_footnote_elem(ce, depth + 1, ctx)?;
        }
    }
    Ok(())
}

pub(super) fn extract_single_footnote_elem(
    elem: &DomElem,
    depth: usize,
    ctx: &mut AstBuildCtx<'_>,
) -> Result<(), IoError> {
    let Some(raw_id) = elem.attrs.get("id").map(|s| s.trim().to_owned()) else {
        return Ok(());
    };
    if raw_id.is_empty() {
        return Ok(());
    }
    let fn_id = ctx.alloc_footnote_id(&raw_id);
    ctx.flush_para();
    let prev = ctx.active_footnote_id.replace(fn_id);
    ctx.active_footnote_paras.clear();
    let base_p = HtmlParaStyle::default();
    let base_r = HtmlRunStyle::default();
    walk_dom_children(&elem.children, depth + 1, &base_p, &base_r, ctx)?;
    ctx.flush_para();
    let mut paras = std::mem::take(&mut ctx.active_footnote_paras);
    strip_footnote_backlinks(&mut paras);
    if paras.is_empty() {
        paras.push(HtmlPara::default());
    }
    ctx.ast.footnotes.insert(fn_id, paras);
    ctx.active_footnote_id = prev;
    Ok(())
}

pub(super) fn strip_footnote_backlinks(paras: &mut [HtmlPara]) {
    let Some(last) = paras.last_mut() else {
        return;
    };
    if let Some(HtmlInline::Hyperlink { inlines, .. }) = last.inlines.last()
        && inlines.len() == 1
        && matches!(&inlines[0], HtmlInline::Text { text, .. } if text.trim() == "\u{21A9}")
    {
        last.inlines.pop();
    }
    if let Some(HtmlInline::Text { text, .. }) = last.inlines.last_mut() {
        let trimmed = text.trim_end();
        if trimmed.is_empty() {
            last.inlines.pop();
        } else if trimmed.len() != text.len() {
            *text = trimmed.to_owned();
        }
    }
}

pub(super) fn walk_anchor_element(
    elem: &DomElem,
    depth: usize,
    parent_para: &HtmlParaStyle,
    parent_run: &HtmlRunStyle,
    ctx: &mut AstBuildCtx<'_>,
) -> Result<(), IoError> {
    let (_, mut r_style) = apply_element_styles(elem, parent_para, parent_run);
    let raw_href = elem.attrs.get("href").map(String::as_str).unwrap_or("");
    let trimmed = raw_href.trim();
    if let Some(frag) = trimmed.strip_prefix('#') {
        if let Some(fn_id) = try_match_footnote_anchor(frag, ctx) {
            ctx.ensure_para(parent_para);
            if let Some(p) = ctx.active_para.as_mut() {
                p.inlines.push(HtmlInline::FootnoteRef { id: fn_id });
            }
            return Ok(());
        }
        if is_safe_fragment_id(frag) {
            return collect_hyperlink_children(
                elem,
                depth,
                HtmlLinkTarget::Anchor(frag.to_owned()),
                parent_para,
                &mut r_style,
                ctx,
            );
        }
    }
    if trimmed.is_empty() {
        return walk_dom_children(&elem.children, depth, parent_para, &r_style, ctx);
    }
    if let Some(safe_url) = sanitize_hyperlink_url(trimmed) {
        return collect_hyperlink_children(
            elem,
            depth,
            HtmlLinkTarget::External(safe_url),
            parent_para,
            &mut r_style,
            ctx,
        );
    }
    if !is_relative_non_script_href(trimmed) {
        push_html_warning(
            ctx.warnings,
            ImportWarningKind::Loss,
            "dropped unsafe hyperlink URL",
        );
    }
    walk_dom_children(&elem.children, depth, parent_para, &r_style, ctx)
}

pub(super) fn try_match_footnote_anchor(frag: &str, ctx: &mut AstBuildCtx<'_>) -> Option<i32> {
    if frag.starts_with("fn-") || frag.starts_with("fn_") {
        return Some(ctx.alloc_footnote_id(frag));
    }
    None
}

pub(super) fn is_safe_fragment_id(frag: &str) -> bool {
    !frag.is_empty()
        && frag.len() <= 128
        && frag
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
}

pub(super) fn is_relative_non_script_href(href: &str) -> bool {
    let no_ctrl: String = href.chars().filter(|c| !c.is_control()).collect();
    let lower = no_ctrl.trim().to_ascii_lowercase();
    !lower.contains(':') && !lower.starts_with("//")
}

pub(super) fn collect_hyperlink_children(
    elem: &DomElem,
    depth: usize,
    target: HtmlLinkTarget,
    parent_para: &HtmlParaStyle,
    r_style: &mut HtmlRunStyle,
    ctx: &mut AstBuildCtx<'_>,
) -> Result<(), IoError> {
    ctx.ensure_para(parent_para);
    if r_style.color_hex.is_none() {
        r_style.color_hex = Some("0563C1".to_owned());
    }
    r_style.underline = true;
    let saved = ctx.active_para.take();
    ctx.active_para = Some(HtmlPara::default());
    walk_dom_children(&elem.children, depth, parent_para, r_style, ctx)?;
    let collected = ctx
        .active_para
        .take()
        .map(|p| p.inlines)
        .unwrap_or_default();
    ctx.active_para = saved;
    if !collected.is_empty()
        && let Some(p) = ctx.active_para.as_mut()
    {
        p.inlines.push(HtmlInline::Hyperlink {
            target,
            inlines: collected,
        });
    }
    Ok(())
}

pub(super) fn walk_image_element(
    elem: &DomElem,
    parent_para: &HtmlParaStyle,
    parent_run: &HtmlRunStyle,
    ctx: &mut AstBuildCtx<'_>,
) -> Result<(), IoError> {
    ctx.ensure_para(parent_para);
    let src = elem
        .attrs
        .get("src")
        .or_else(|| elem.attrs.get("xlink:href"))
        .or_else(|| elem.attrs.get("href"))
        .map(String::as_str)
        .unwrap_or("")
        .trim();
    let alt = elem
        .attrs
        .get("alt")
        .map(|s| strip_invalid_xml_chars(s.trim()))
        .unwrap_or_default();

    if let Some(asset) = try_resolve_image(elem, src, &alt, ctx)? {
        if let Some(p) = ctx.active_para.as_mut() {
            p.inlines.push(HtmlInline::Image(asset));
        }
        return Ok(());
    }

    push_html_warning(
        ctx.warnings,
        ImportWarningKind::Loss,
        "blocked or omitted remote/unsupported image reference",
    );
    let collapsed_alt = collapse_html_whitespace(&alt);
    let fallback = if collapsed_alt.is_empty() {
        "[image]".to_owned()
    } else {
        collapsed_alt
    };
    // The alt text stands in for the image, so it keeps the formatting (e.g. link styling) of
    // the surrounding inline content.
    push_text_inline(ctx, fallback, parent_run);
    Ok(())
}

pub(super) fn try_resolve_image(
    elem: &DomElem,
    src: &str,
    alt: &str,
    ctx: &mut AstBuildCtx<'_>,
) -> Result<Option<HtmlImageAsset>, IoError> {
    if src.is_empty() {
        return Ok(None);
    }
    let resolved = if src.len() >= 5 && src[..5].eq_ignore_ascii_case("data:") {
        decode_data_image_uri(src, ctx.limits)?
    } else if has_remote_or_unsafe_scheme(src) {
        None
    } else {
        (ctx.resolve_image)(src)?
    };
    let Some(img) = resolved else {
        return Ok(None);
    };
    if img.bytes.is_empty() || img.bytes.len() > MAX_IMAGE_BYTES {
        return Ok(None);
    }
    let Some((shared_bytes, width_px, height_px)) =
        charge_or_reuse_media(img.digest, img.bytes, ctx)
    else {
        return Ok(None);
    };
    let (cx_emu, cy_emu) = resolve_image_emu(elem, width_px, height_px);
    Ok(Some(HtmlImageAsset {
        ext: img.ext,
        mime: img.mime,
        bytes: shared_bytes,
        digest: img.digest,
        cx_emu,
        cy_emu,
        alt: alt.to_owned(),
    }))
}
