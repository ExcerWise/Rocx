use super::*;

/// Decodes UTF-8 HTML5/XHTML `bytes` into a validated canonical [`ImportResult`].
///
/// # Errors
///
/// Returns [`IoError::Cancelled`], [`IoError::LimitExceeded`], [`IoError::Html`], or
/// [`IoError::Store`].
pub fn import_html_to_package(bytes: &[u8], opts: &ImportOptions) -> Result<ImportResult, IoError> {
    opts.cancel.check()?;
    let mut warnings = WarningCollector::new(opts.limits.max_warnings);
    let ast = parse_xhtml_fragment(
        bytes,
        &opts.limits,
        &opts.cancel,
        &mut warnings,
        &mut |_| Ok(None),
    )?;
    opts.cancel.check()?;

    let zip_bytes = build_ooxml_zip_from_html_ast(&ast)?;
    opts.cancel.check()?;

    let (package, pkg_warnings) = match OoxmlPackage::from_bytes(&zip_bytes, &opts.limits) {
        Ok(ok) => ok,
        Err(StoreError::Contract(EngineError::ResourceLimitExceeded(msg))) => {
            return Err(IoError::LimitExceeded(msg));
        }
        Err(err) => return Err(IoError::Store(err)),
    };
    for w in pkg_warnings {
        warnings.push(w);
    }

    Ok(ImportResult {
        package,
        format: FormatId::Html,
        warnings: warnings.into_warnings(),
        lossy_source: true,
    })
}

/// Exports the canonical package in `ctx` into self-contained HTML5 bytes.
///
/// # Errors
///
/// Returns [`IoError::Cancelled`], [`IoError::LimitExceeded`], or [`IoError::Html`].
pub fn export_document_to_html(
    ctx: &ExportContext<'_>,
    opts: &ExportOptions,
) -> Result<ExportArtifact, IoError> {
    opts.cancel.check()?;
    let mut warnings = WarningCollector::new(opts.limits.max_warnings);
    let bundle = export_package_to_html_bundle(ctx.package, false, &opts.cancel, &mut warnings)?;

    let html = render_standalone_html5(&bundle)?;
    let bytes = html.into_bytes();
    check_html_size_limit(bytes.len(), &opts.limits)?;

    Ok(ExportArtifact {
        bytes,
        format: FormatId::Html,
        warnings: warnings.into_warnings(),
        diagnostics: rocx_contracts::FidelityDiagnostics::new(),
        sidecar_media: Vec::new(),
    })
}

pub(crate) fn parse_xhtml_fragment(
    bytes: &[u8],
    limits: &ResourceLimits,
    cancel: &CancellationToken,
    warnings: &mut WarningCollector,
    resolve_relative_image: &mut dyn FnMut(&str) -> Result<Option<HtmlResolvedImage>, IoError>,
) -> Result<HtmlDocAst, IoError> {
    let mut budget = HtmlParseBudget::default();
    parse_xhtml_fragment_with_budget(
        bytes,
        limits,
        &mut budget,
        cancel,
        warnings,
        resolve_relative_image,
    )
}

pub(crate) fn parse_xhtml_fragment_with_budget(
    bytes: &[u8],
    limits: &ResourceLimits,
    budget: &mut HtmlParseBudget,
    cancel: &CancellationToken,
    warnings: &mut WarningCollector,
    resolve_relative_image: &mut dyn FnMut(&str) -> Result<Option<HtmlResolvedImage>, IoError>,
) -> Result<HtmlDocAst, IoError> {
    cancel.check()?;
    check_html_size_limit(bytes.len(), limits)?;
    budget.raw_bytes = budget.raw_bytes.saturating_add(bytes.len());
    if budget.raw_bytes > limits.max_package_bytes {
        return Err(IoError::LimitExceeded(format!(
            "aggregate HTML size {} bytes exceeds max_package_bytes {}",
            budget.raw_bytes, limits.max_package_bytes
        )));
    }

    let decoded = decode_html_bytes(bytes, warnings);
    let text = decoded.as_ref();
    let char_count = text.chars().count();
    budget.text_chars = budget.text_chars.saturating_add(char_count);
    if budget.text_chars > limits.max_text_chars {
        return Err(IoError::LimitExceeded(format!(
            "HTML text length {} chars exceeds max_text_chars {}",
            budget.text_chars, limits.max_text_chars
        )));
    }

    let root = build_dom_tree(text, limits, &mut budget.nodes, cancel, warnings)?;
    cancel.check()?;

    convert_dom_to_ast(
        &root,
        limits,
        budget,
        cancel,
        warnings,
        resolve_relative_image,
    )
}

/// Returns `true` when `bytes` is valid UTF-8, carries a UTF-8/UTF-16 BOM or BOM-less UTF-16
/// pattern, declares an HTML/XML charset in a bounded prefix, or decodes plausibly as HTML.
#[must_use]
pub(crate) fn is_plausible_html_bytes(bytes: &[u8]) -> bool {
    if Encoding::for_bom(bytes).is_some()
        || crate::txt::sniff_utf16_without_bom(bytes).is_some()
        || std::str::from_utf8(bytes).is_ok()
    {
        return true;
    }
    let meta_prefix = &bytes[..bytes.len().min(HTML_META_PRESCAN_BYTES)];
    if extract_html_meta_charset(meta_prefix).is_some() {
        return true;
    }
    let prefix = &bytes[..bytes.len().min(HTML_CHARSET_DETECT_BYTES)];
    let enc = crate::txt::detect_legacy_encoding_from_prefix(bytes);
    let (decoded, had_errors) = enc.decode_without_bom_handling(prefix);
    let has_ascii_text = prefix
        .iter()
        .any(|&b| matches!(b, 0x09 | 0x0A | 0x0D | 0x20..=0x7E));
    decoded.contains('<') || (!had_errors && has_ascii_text)
}

pub(super) fn decode_html_bytes<'a>(
    bytes: &'a [u8],
    warnings: &mut WarningCollector,
) -> Cow<'a, str> {
    if let Some((enc, _)) = Encoding::for_bom(bytes) {
        let (decoded, _, had_errors) = enc.decode(bytes);
        if enc != encoding_rs::UTF_8 || had_errors {
            push_html_warning(
                warnings,
                ImportWarningKind::Repair,
                format!("decoded {} HTML input via BOM", enc.name()),
            );
        }
        return decoded;
    }
    if let Some(le) = crate::txt::sniff_utf16_without_bom(bytes) {
        let enc = if le {
            encoding_rs::UTF_16LE
        } else {
            encoding_rs::UTF_16BE
        };
        let (decoded, _) = enc.decode_without_bom_handling(bytes);
        push_html_warning(
            warnings,
            ImportWarningKind::Repair,
            format!("decoded {} HTML input without BOM", enc.name()),
        );
        return decoded;
    }
    if let Ok(utf8) = std::str::from_utf8(bytes) {
        return Cow::Borrowed(utf8.strip_prefix('\u{FEFF}').unwrap_or(utf8));
    }
    let meta_prefix = &bytes[..bytes.len().min(HTML_META_PRESCAN_BYTES)];
    let detect_prefix = &bytes[..bytes.len().min(HTML_CHARSET_DETECT_BYTES)];
    let enc = match extract_html_meta_charset(meta_prefix) {
        Some(declared) if declared == encoding_rs::UTF_8 => {
            if utf8_looks_misleading(detect_prefix) {
                crate::txt::detect_legacy_encoding_from_prefix(bytes)
            } else {
                declared
            }
        }
        Some(declared) => declared,
        None => crate::txt::detect_legacy_encoding_from_prefix(bytes),
    };
    let (decoded, had_errors) = enc.decode_without_bom_handling(bytes);
    let msg = if had_errors {
        format!(
            "decoded {} HTML input with replacement characters",
            enc.name()
        )
    } else {
        format!("decoded legacy {} HTML input to UTF-8", enc.name())
    };
    push_html_warning(warnings, ImportWarningKind::Repair, msg);
    decoded
}

pub(super) fn utf8_looks_misleading(prefix: &[u8]) -> bool {
    let non_ascii = prefix.iter().filter(|&&b| b >= 0x80).count();
    if non_ascii == 0 {
        return false;
    }
    let (decoded, had_errors) = encoding_rs::UTF_8.decode_without_bom_handling(prefix);
    if !had_errors {
        return false;
    }
    let replacements = decoded.chars().filter(|&c| c == '\u{FFFD}').count();
    replacements.saturating_mul(4) > non_ascii
}

pub(super) fn extract_html_meta_charset(prefix: &[u8]) -> Option<&'static Encoding> {
    let mut i = 0usize;
    while i < prefix.len() {
        if prefix[i..].starts_with(b"<?xml")
            && let Some(end) = prefix[i..].iter().position(|&b| b == b'>')
        {
            if let Some(enc) = find_charset_attr_in_tag(&prefix[i..i + end], b"encoding") {
                return Some(enc);
            }
            i += end + 1;
            continue;
        }
        if prefix[i] == b'<'
            && prefix
                .get(i + 1..i + 5)
                .is_some_and(|w| w.eq_ignore_ascii_case(b"meta"))
            && prefix
                .get(i + 5)
                .is_some_and(|b| b.is_ascii_whitespace() || *b == b'/')
            && let Some(end) = prefix[i..].iter().position(|&b| b == b'>')
        {
            let tag = &prefix[i..i + end];
            if let Some(enc) =
                find_charset_attr_in_tag(tag, b"charset").or_else(|| find_content_type_charset(tag))
            {
                return Some(enc);
            }
            i += end + 1;
            continue;
        }
        i += 1;
    }
    None
}

pub(super) fn find_charset_attr_in_tag(tag: &[u8], key: &[u8]) -> Option<&'static Encoding> {
    let mut i = 0usize;
    while i + key.len() < tag.len() {
        if tag[i..i + key.len()].eq_ignore_ascii_case(key)
            && (i == 0 || !tag[i - 1].is_ascii_alphanumeric())
        {
            let mut j = i + key.len();
            while j < tag.len() && tag[j].is_ascii_whitespace() {
                j += 1;
            }
            if tag.get(j) == Some(&b'=') {
                j += 1;
                while j < tag.len() && tag[j].is_ascii_whitespace() {
                    j += 1;
                }
                let val = read_attr_value_slice(&tag[j..]);
                if let Some(enc) = Encoding::for_label(val) {
                    return Some(enc);
                }
            }
        }
        i += 1;
    }
    None
}

pub(super) fn find_content_type_charset(tag: &[u8]) -> Option<&'static Encoding> {
    let mut i = 0usize;
    while i + 7 < tag.len() {
        if tag[i..i + 7].eq_ignore_ascii_case(b"charset") {
            let mut j = i + 7;
            while j < tag.len() && tag[j].is_ascii_whitespace() {
                j += 1;
            }
            if tag.get(j) == Some(&b'=') {
                j += 1;
                while j < tag.len() && tag[j].is_ascii_whitespace() {
                    j += 1;
                }
                let val = read_charset_token(&tag[j..]);
                if let Some(enc) = Encoding::for_label(val) {
                    return Some(enc);
                }
            }
        }
        i += 1;
    }
    None
}

pub(super) fn read_attr_value_slice(slice: &[u8]) -> &[u8] {
    if let Some(&q @ (b'"' | b'\'')) = slice.first() {
        let rest = &slice[1..];
        let end = rest.iter().position(|&b| b == q).unwrap_or(rest.len());
        return rest[..end].trim_ascii();
    }
    let end = slice
        .iter()
        .position(|b| b.is_ascii_whitespace() || *b == b'>' || *b == b'/')
        .unwrap_or(slice.len());
    slice[..end].trim_ascii()
}

pub(super) fn read_charset_token(slice: &[u8]) -> &[u8] {
    let s = if let Some(&q @ (b'"' | b'\'')) = slice.first() {
        let rest = &slice[1..];
        let end = rest.iter().position(|&b| b == q).unwrap_or(rest.len());
        &rest[..end]
    } else {
        slice
    };
    let end = s
        .iter()
        .position(|&b| b.is_ascii_whitespace() || matches!(b, b';' | b'"' | b'\'' | b'>' | b'/'))
        .unwrap_or(s.len());
    s[..end].trim_ascii()
}

pub(super) fn check_html_size_limit(len: usize, limits: &ResourceLimits) -> Result<(), IoError> {
    let cap = MAX_HTML_BYTES
        .min(limits.max_part_bytes)
        .min(limits.max_package_bytes);
    if len > cap {
        return Err(IoError::LimitExceeded(format!(
            "HTML size {len} bytes exceeds limit {cap}"
        )));
    }
    Ok(())
}

pub(super) fn push_html_warning(
    warnings: &mut WarningCollector,
    kind: ImportWarningKind,
    msg: impl Into<String>,
) {
    warnings.push(ImportWarning {
        kind,
        part: Some("word/document.xml".to_owned()),
        message: msg.into(),
    });
}

pub(super) fn find_ascii_case_insensitive(haystack: &str, needle: &str) -> Option<usize> {
    let h = haystack.as_bytes();
    let n = needle.as_bytes();
    if n.is_empty() || h.len() < n.len() {
        return None;
    }
    h.windows(n.len()).position(|w| w.eq_ignore_ascii_case(n))
}

pub(super) fn push_decoded_entity(out: &mut String, ent: DecodedEntity) {
    match ent {
        DecodedEntity::Char(c) => out.push(c),
        DecodedEntity::Str(s) => out.push_str(s),
    }
}

pub(super) fn decode_single_entity(name: &str) -> Option<DecodedEntity> {
    if let Some(num) = name.strip_prefix('#') {
        let code = if let Some(hex) = num.strip_prefix('x').or_else(|| num.strip_prefix('X')) {
            u32::from_str_radix(hex, 16).ok()?
        } else {
            num.parse::<u32>().ok()?
        };
        if code == 0 || code > 0x10_FFFF {
            return Some(DecodedEntity::Char('\u{FFFD}'));
        }
        return Some(DecodedEntity::Char(
            char::from_u32(code).unwrap_or('\u{FFFD}'),
        ));
    }
    let s = match name {
        "amp" => "&",
        "lt" => "<",
        "gt" => ">",
        "quot" => "\"",
        "apos" => "'",
        "nbsp" => "\u{00A0}",
        "ndash" => "\u{2013}",
        "mdash" => "\u{2014}",
        "lsquo" => "\u{2018}",
        "rsquo" => "\u{2019}",
        "ldquo" => "\u{201C}",
        "rdquo" => "\u{201D}",
        "hellip" => "\u{2026}",
        "copy" => "\u{00A9}",
        "reg" => "\u{00AE}",
        "trade" => "\u{2122}",
        "bull" => "\u{2022}",
        "middot" => "\u{00B7}",
        "deg" => "\u{00B0}",
        "times" => "\u{00D7}",
        "divide" => "\u{00F7}",
        "plusmn" => "\u{00B1}",
        "laquo" => "\u{00AB}",
        "raquo" => "\u{00BB}",
        "sect" => "\u{00A7}",
        "para" => "\u{00B6}",
        "euro" => "\u{20AC}",
        "pound" => "\u{00A3}",
        "yen" => "\u{00A5}",
        "cent" => "\u{00A2}",
        "larr" => "\u{2190}",
        "uarr" => "\u{2191}",
        "rarr" => "\u{2192}",
        "darr" => "\u{2193}",
        "harr" => "\u{2194}",
        "le" => "\u{2264}",
        "ge" => "\u{2265}",
        "ne" => "\u{2260}",
        "asymp" => "\u{2248}",
        _ => return None,
    };
    Some(DecodedEntity::Str(s))
}

pub(super) fn decode_html_entities(raw: &str) -> String {
    if !raw.contains('&') {
        return raw.to_owned();
    }
    let mut out = String::with_capacity(raw.len());
    let mut rest = raw;
    while let Some(amp) = rest.find('&') {
        out.push_str(&rest[..amp]);
        rest = &rest[amp..];
        let search_len = rest.len().min(34);
        if let Some(semi) = rest.as_bytes()[..search_len]
            .iter()
            .position(|&b| b == b';')
            && semi > 1
            && semi <= 32
            && let Some(ent) = decode_single_entity(&rest[1..semi])
        {
            push_decoded_entity(&mut out, ent);
            rest = &rest[semi + 1..];
            continue;
        }
        out.push('&');
        rest = &rest[1..];
    }
    out.push_str(rest);
    out
}

pub(super) fn build_dom_tree(
    src: &str,
    limits: &ResourceLimits,
    node_count: &mut usize,
    cancel: &CancellationToken,
    warnings: &mut WarningCollector,
) -> Result<DomElem, IoError> {
    let max_nodes = MAX_HTML_NODES.min(limits.max_xml_nodes);
    let max_depth = MAX_HTML_DEPTH.min(limits.max_xml_depth).max(1);
    let mut tokenizer = HtmlTokenizer::new(src);
    let mut stack: Vec<DomElem> = vec![DomElem {
        tag: "__root__".to_owned(),
        attrs: BTreeMap::new(),
        children: Vec::new(),
    }];

    while let Some(tok) = tokenizer.next_token() {
        cancel.check()?;
        match tok {
            HtmlToken::StartTag {
                name,
                attrs,
                self_closing,
            } => {
                if name == "script" || name == "style" {
                    if name == "script" {
                        push_html_warning(
                            warnings,
                            ImportWarningKind::Loss,
                            "stripped disallowed <script> element",
                        );
                    }
                    continue;
                }
                charge_dom_node(node_count, max_nodes)?;
                apply_implicit_closes(&mut stack, &name);
                if stack.len() > max_depth {
                    return Err(IoError::LimitExceeded(format!(
                        "HTML nesting depth {} exceeds limit {max_depth}",
                        stack.len()
                    )));
                }
                let sanitized_attrs = sanitize_tag_attrs(&name, attrs, warnings);
                let is_void = self_closing || is_html_void_element(&name);
                let elem = DomElem {
                    tag: name,
                    attrs: sanitized_attrs,
                    children: Vec::new(),
                };
                if is_void {
                    if let Some(parent) = stack.last_mut() {
                        parent.children.push(DomNode::Element(elem));
                    }
                } else {
                    stack.push(elem);
                }
            }
            HtmlToken::EndTag { name } => {
                if !matches!(name.as_str(), "script" | "style") {
                    pop_matching_tag(&mut stack, &name);
                }
            }
            HtmlToken::Text(text) | HtmlToken::Cdata(text) => {
                if text.is_empty() {
                    continue;
                }
                charge_dom_node(node_count, max_nodes)?;
                if let Some(parent) = stack.last_mut() {
                    parent.children.push(DomNode::Text(text));
                }
            }
        }
    }

    while stack.len() > 1 {
        if let Some(elem) = stack.pop()
            && let Some(parent) = stack.last_mut()
        {
            parent.children.push(DomNode::Element(elem));
        }
    }
    Ok(stack.pop().unwrap_or_else(|| DomElem {
        tag: "__root__".to_owned(),
        attrs: BTreeMap::new(),
        children: Vec::new(),
    }))
}

pub(super) fn charge_dom_node(count: &mut usize, max_nodes: usize) -> Result<(), IoError> {
    *count = count.saturating_add(1);
    if *count > max_nodes {
        return Err(IoError::LimitExceeded(format!(
            "HTML DOM node count {} exceeds limit {max_nodes}",
            *count
        )));
    }
    Ok(())
}

pub(super) fn sanitize_tag_attrs(
    tag: &str,
    attrs: BTreeMap<String, String>,
    warnings: &mut WarningCollector,
) -> BTreeMap<String, String> {
    let mut clean = BTreeMap::new();
    for (k, v) in attrs {
        if is_event_handler_attr(&k) || matches!(k.as_str(), "srcdoc" | "formaction") {
            push_html_warning(
                warnings,
                ImportWarningKind::Loss,
                format!("stripped unsafe `{k}` attribute on <{tag}>"),
            );
            continue;
        }
        clean.insert(k, v);
    }
    clean
}

pub(super) fn is_event_handler_attr(name: &str) -> bool {
    name.len() >= 3 && name.starts_with("on")
}

pub(super) fn is_html_void_element(tag: &str) -> bool {
    matches!(
        tag,
        "area"
            | "base"
            | "br"
            | "col"
            | "embed"
            | "hr"
            | "img"
            | "input"
            | "link"
            | "meta"
            | "param"
            | "source"
            | "track"
            | "wbr"
    )
}

pub(super) fn is_heading_tag(tag: &str) -> bool {
    matches!(tag, "h1" | "h2" | "h3" | "h4" | "h5" | "h6")
}

pub(super) fn apply_implicit_closes(stack: &mut Vec<DomElem>, next_tag: &str) {
    let closes_p = matches!(
        next_tag,
        "p" | "h1"
            | "h2"
            | "h3"
            | "h4"
            | "h5"
            | "h6"
            | "ul"
            | "ol"
            | "dl"
            | "dt"
            | "dd"
            | "blockquote"
            | "pre"
            | "hr"
            | "table"
            | "div"
            | "section"
            | "article"
            | "aside"
            | "header"
            | "footer"
    );
    if closes_p {
        pop_until_any(
            stack,
            &["p"],
            &[
                "body",
                "div",
                "section",
                "article",
                "aside",
                "header",
                "footer",
                "blockquote",
                "td",
                "th",
                "li",
                "table",
                "dt",
                "dd",
            ],
        );
    }
    if next_tag == "a" {
        pop_until_any(stack, &["a"], &["td", "th", "table", "body"]);
    }
    if is_heading_tag(next_tag) && stack.last().is_some_and(|e| is_heading_tag(&e.tag)) {
        pop_one_into_parent(stack);
    }
    if next_tag == "li" {
        pop_until_any(stack, &["li"], &["ul", "ol"]);
    } else if matches!(next_tag, "dt" | "dd") {
        pop_until_any(stack, &["dt", "dd"], &["dl"]);
    } else if next_tag == "option" {
        pop_until_any(stack, &["option"], &["select", "optgroup"]);
    } else if next_tag == "optgroup" {
        pop_until_any(stack, &["option", "optgroup"], &["select"]);
    } else if matches!(next_tag, "td" | "th") {
        pop_until_any(stack, &["td", "th"], &["tr", "table"]);
    } else if next_tag == "tr" {
        pop_until_any(stack, &["tr"], &["thead", "tbody", "tfoot", "table"]);
    } else if matches!(next_tag, "thead" | "tbody" | "tfoot") {
        pop_until_any(stack, &["thead", "tbody", "tfoot"], &["table"]);
    }
}

pub(super) fn pop_until_any(stack: &mut Vec<DomElem>, targets: &[&str], barriers: &[&str]) {
    let Some(idx) = stack
        .iter()
        .rposition(|e| targets.contains(&e.tag.as_str()) || barriers.contains(&e.tag.as_str()))
    else {
        return;
    };
    if idx == 0 || barriers.contains(&stack[idx].tag.as_str()) {
        return;
    }
    while stack.len() > idx {
        pop_one_into_parent(stack);
    }
}

pub(super) fn pop_matching_tag(stack: &mut Vec<DomElem>, target: &str) {
    let stop_at_table = target != "table";
    for idx in (1..stack.len()).rev() {
        if stack[idx].tag == target {
            while stack.len() > idx {
                pop_one_into_parent(stack);
            }
            return;
        }
        if stop_at_table && stack[idx].tag == "table" {
            return;
        }
    }
}

pub(super) fn pop_one_into_parent(stack: &mut Vec<DomElem>) {
    if stack.len() <= 1 {
        return;
    }
    if let Some(elem) = stack.pop()
        && let Some(parent) = stack.last_mut()
    {
        parent.children.push(DomNode::Element(elem));
    }
}
