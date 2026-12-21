use super::{
    BarcodeSpec, BarcodeSymbology, CollectedTaField, DEFAULT_BARCODE_HEIGHT_EMU,
    DEFAULT_BARCODE_WIDTH_EMU, DEFAULT_LINEAR_BARCODE_HEIGHT_EMU, DEFAULT_LINEAR_BARCODE_WIDTH_EMU,
    FieldKind, FieldToken, MAX_FIELD_TOKENS, NumberFormat, OoxmlElement, OoxmlNode, OoxmlPackage,
    PackageMetadata, PartId, QrErrorCorrection, REL_TYPE_ATTACHED_TEMPLATE, REL_TYPE_SETTINGS,
    RawXmlElement, RawXmlNode, ResourceLimits, ToaSpec, XmlNamespace, is_valid_compare_op,
    parse_ec_level_str, parse_field_instruction, parse_general_switches, read_xml_bounded,
    settings_part_id, split_embedded_compare_op,
};

pub(super) fn sanitize_template_target(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.chars().any(char::is_control) {
        return None;
    }
    let lower = trimmed.to_ascii_lowercase();
    if lower.starts_with("javascript:")
        || lower.starts_with("vbscript:")
        || lower.starts_with("data:")
        || trimmed.starts_with("\\\\")
        || trimmed.starts_with("//")
    {
        return None;
    }
    let cleaned = if lower.starts_with("file:///") {
        &trimmed[8..]
    } else if lower.starts_with("file://") {
        return None;
    } else {
        trimmed
    };
    (!cleaned.is_empty()).then(|| cleaned.to_owned())
}

pub(super) fn extract_attached_template_target(pkg: &OoxmlPackage) -> Option<String> {
    let pid = settings_part_id(pkg)
        .or_else(|| {
            pkg.relationships()
                .find_by_type(Some(pkg.main_part_id()), REL_TYPE_SETTINGS)
                .and_then(|r| r.resolved_target.clone())
        })
        .or_else(|| PartId::new("word/settings.xml").ok())?;

    let rel_id = if let Some(part) = pkg.part(&pid) {
        part.root
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.is_wml("attachedTemplate") || e.local_name.as_ref() == "attachedTemplate")
            .and_then(|e| {
                e.attr(&XmlNamespace::Rels, "id")
                    .or_else(|| e.attr(&XmlNamespace::None, "id"))
                    .map(str::to_owned)
            })
    } else if let Some(raw_bytes) = pkg.raw_part(&pid)
        && let Ok(root) = read_xml_bounded(raw_bytes, &ResourceLimits::DEFAULT)
    {
        root.children
            .iter()
            .filter_map(|n| match n {
                RawXmlNode::Element(e) => Some(e),
                RawXmlNode::Text(_) => None,
            })
            .find(|e| e.local_name.as_ref() == "attachedTemplate")
            .and_then(|e| {
                e.attributes
                    .iter()
                    .find(|a| a.local_name.as_ref() == "id")
                    .map(|a| a.value.to_string())
            })
    } else {
        None
    }?;

    let rel = pkg.relationships().find_by_id(Some(&pid), &rel_id)?;
    if rel.rel_type != REL_TYPE_ATTACHED_TEMPLATE && !rel.rel_type.is_empty() {
        return None;
    }
    sanitize_template_target(&rel.raw_target)
}

pub(super) fn find_modeled_doc_prop_part<'a>(
    pkg: &'a OoxmlPackage,
    path: &str,
) -> Option<&'a rocx_store::OoxmlPart> {
    if let Ok(id) = PartId::new(path)
        && let Some(part) = pkg.part(&id)
    {
        return Some(part);
    }
    pkg.parts()
        .iter()
        .find(|(k, _)| k.as_str().eq_ignore_ascii_case(path))
        .map(|(_, p)| p)
}

pub(super) fn find_raw_doc_prop_bytes<'a>(pkg: &'a OoxmlPackage, path: &str) -> Option<&'a [u8]> {
    if let Ok(id) = PartId::new(path)
        && let Some(bytes) = pkg.raw_part(&id)
    {
        return Some(bytes);
    }
    pkg.raw_parts()
        .iter()
        .find(|(k, _)| k.as_str().eq_ignore_ascii_case(path))
        .map(|(_, v)| v.as_slice())
}

pub(super) fn extract_core_properties_ooxml(root: &OoxmlElement, meta: &mut PackageMetadata) {
    for node in &root.children {
        let Some(elem) = node.as_element() else {
            continue;
        };
        let val = collect_ooxml_text(elem).trim().to_owned();
        match elem.local_name.as_ref() {
            "title" => meta.title = Some(val),
            "creator" => meta.author = Some(val),
            "subject" => meta.subject = Some(val),
            "keywords" => meta.keywords = Some(val),
            "lastModifiedBy" => meta.last_saved_by = Some(val),
            "description" => meta.comments = Some(val),
            "created" if !val.is_empty() => meta.created = Some(val),
            "modified" if !val.is_empty() => meta.modified = Some(val),
            "lastPrinted" if !val.is_empty() => meta.last_printed = Some(val),
            "revision" if !val.is_empty() => meta.revision = Some(val),
            _ => {}
        }
    }
}

pub(super) fn extract_app_properties_ooxml(root: &OoxmlElement, meta: &mut PackageMetadata) {
    for node in &root.children {
        let Some(elem) = node.as_element() else {
            continue;
        };
        let val = collect_ooxml_text(elem).trim().to_owned();
        if val.is_empty() {
            continue;
        }
        let key = elem.local_name.to_ascii_lowercase();
        if !matches!(key.as_str(), "__proto__" | "constructor" | "prototype") {
            meta.custom_properties.entry(key).or_insert(val);
        }
    }
}

pub(super) fn extract_custom_properties_ooxml(root: &OoxmlElement, meta: &mut PackageMetadata) {
    for node in &root.children {
        let Some(prop) = node.as_element() else {
            continue;
        };
        if prop.local_name.as_ref() != "property" {
            continue;
        }
        let Some(name) = prop
            .attributes
            .iter()
            .find(|a| a.local_name.as_ref() == "name" && a.namespace == XmlNamespace::None)
            .map(|a| a.value.trim().to_ascii_lowercase())
        else {
            continue;
        };
        if name.is_empty() || matches!(name.as_str(), "__proto__" | "constructor" | "prototype") {
            continue;
        }
        let val = collect_ooxml_text(prop).trim().to_owned();
        if !val.is_empty() {
            meta.custom_properties.insert(name, val);
        }
    }
}

pub(super) fn collect_ooxml_text(elem: &OoxmlElement) -> String {
    let mut out = String::new();
    for node in &elem.children {
        match node {
            OoxmlNode::Text(t) => out.push_str(&t.value),
            OoxmlNode::Element(e) => out.push_str(&collect_ooxml_text(e)),
        }
    }
    out
}

pub(super) fn extract_core_properties(root: &RawXmlElement, meta: &mut PackageMetadata) {
    for node in &root.children {
        let RawXmlNode::Element(elem) = node else {
            continue;
        };
        let val = collect_raw_text(elem).trim().to_owned();
        match elem.local_name.as_ref() {
            "title" => meta.title = Some(val),
            "creator" => meta.author = Some(val),
            "subject" => meta.subject = Some(val),
            "keywords" => meta.keywords = Some(val),
            "lastModifiedBy" => meta.last_saved_by = Some(val),
            "description" => meta.comments = Some(val),
            "created" if !val.is_empty() => meta.created = Some(val),
            "modified" if !val.is_empty() => meta.modified = Some(val),
            "lastPrinted" if !val.is_empty() => meta.last_printed = Some(val),
            "revision" if !val.is_empty() => meta.revision = Some(val),
            _ => {}
        }
    }
}

pub(super) fn extract_app_properties(root: &RawXmlElement, meta: &mut PackageMetadata) {
    for node in &root.children {
        let RawXmlNode::Element(elem) = node else {
            continue;
        };
        let val = collect_raw_text(elem).trim().to_owned();
        if val.is_empty() {
            continue;
        }
        let key = elem.local_name.to_ascii_lowercase();
        if !matches!(key.as_str(), "__proto__" | "constructor" | "prototype") {
            meta.custom_properties.entry(key).or_insert(val);
        }
    }
}

pub(super) fn extract_custom_properties(root: &RawXmlElement, meta: &mut PackageMetadata) {
    for node in &root.children {
        let RawXmlNode::Element(prop) = node else {
            continue;
        };
        if prop.local_name.as_ref() != "property" {
            continue;
        }
        let Some(name) = prop
            .attributes
            .iter()
            .find(|a| a.local_name.as_ref() == "name" && a.namespace == XmlNamespace::None)
            .map(|a| a.value.trim().to_ascii_lowercase())
        else {
            continue;
        };
        if name.is_empty() || matches!(name.as_str(), "__proto__" | "constructor" | "prototype") {
            continue;
        }
        let val = collect_raw_text(prop).trim().to_owned();
        if !val.is_empty() {
            meta.custom_properties.insert(name, val);
        }
    }
}

pub(super) fn collect_raw_text(elem: &RawXmlElement) -> String {
    let mut out = String::new();
    for node in &elem.children {
        match node {
            RawXmlNode::Text(t) => out.push_str(t),
            RawXmlNode::Element(e) => out.push_str(&collect_raw_text(e)),
        }
    }
    out
}

pub(super) fn scan_quoted_field_token(
    chars: &mut std::iter::Peekable<std::str::Chars<'_>>,
) -> Option<FieldToken> {
    chars.next();
    let mut value = String::new();
    let mut raw_quoted = String::new();
    let mut closed = false;
    while let Some(c) = chars.next() {
        if c == '"' {
            closed = true;
            break;
        }
        if c == '\\'
            && let Some(&next) = chars.peek()
            && matches!(next, '"' | '\\')
        {
            chars.next();
            value.push(next);
            raw_quoted.push('\\');
            raw_quoted.push(next);
            continue;
        }
        value.push(c);
        raw_quoted.push(c);
    }
    closed.then_some(FieldToken {
        value,
        raw_quoted,
        was_quoted: true,
    })
}

pub(super) fn tokenize_field_args(input: &str) -> Option<Vec<String>> {
    tokenize_field_args_raw(input).map(|v| v.into_iter().map(|t| t.value).collect())
}

pub(super) fn tokenize_field_args_raw(input: &str) -> Option<Vec<FieldToken>> {
    let mut tokens = Vec::new();
    let mut chars = input.chars().peekable();
    while let Some(&ch) = chars.peek() {
        if ch.is_whitespace() {
            chars.next();
            continue;
        }
        if tokens.len() >= MAX_FIELD_TOKENS {
            break;
        }
        if ch == '"' {
            tokens.push(scan_quoted_field_token(&mut chars)?);
        } else {
            let mut buf = String::new();
            while let Some(&c) = chars.peek() {
                if c.is_whitespace() || (c == '\\' && !buf.is_empty()) {
                    break;
                }
                buf.push(c);
                chars.next();
                if buf.starts_with('\\') && buf.len() == 2 {
                    break;
                }
            }
            tokens.push(FieldToken {
                raw_quoted: buf.clone(),
                value: buf,
                was_quoted: false,
            });
        }
    }
    Some(tokens)
}

pub(super) fn first_positional_arg(field_kw: &str, args: &[String]) -> Option<String> {
    rocx_store::first_field_positional_arg(field_kw, args)
}

pub(super) fn takes_switch_value(field_kw: &str, sw: &str) -> bool {
    rocx_store::field_switch_takes_value(field_kw, sw)
}

pub(super) fn has_switch_flag(args: &[String], flag: &str) -> bool {
    args.iter().any(|t| t.eq_ignore_ascii_case(flag))
}

pub(super) fn extract_switch_arg(args: &[String], flag: &str) -> Option<String> {
    let mut i = 0usize;
    while i < args.len() {
        if args[i].eq_ignore_ascii_case(flag) {
            return args.get(i + 1).cloned();
        }
        i += 1;
    }
    None
}

pub(super) fn parse_num_format_switches(args: &[String]) -> (Option<NumberFormat>, Option<String>) {
    let sw = parse_general_switches(args);
    (sw.number_format, sw.picture_num)
}

pub(super) fn strip_trailing_eq_preserve_switches(rest: &str) -> &str {
    let trimmed = rest.trim();
    for pat in [r"\* MERGEFORMAT", r"\* CHARFORMAT"] {
        if let Some(split_at) = trimmed.len().checked_sub(pat.len())
            && trimmed.is_char_boundary(split_at)
            && trimmed[split_at..].eq_ignore_ascii_case(pat)
        {
            return trimmed[..split_at].trim_end();
        }
    }
    trimmed
}

pub(super) fn collect_positional_tokens_before_switches(
    field_kw: &str,
    raw_args: &[FieldToken],
) -> Vec<(String, bool)> {
    let mut out = Vec::new();
    let mut idx = 0usize;
    while idx < raw_args.len() {
        let tok = &raw_args[idx];
        if !tok.was_quoted && tok.value.starts_with('\\') {
            idx += if takes_switch_value(field_kw, &tok.value) {
                2
            } else {
                1
            };
            continue;
        }
        out.push((tok.value.clone(), tok.was_quoted));
        idx += 1;
    }
    out
}

pub(super) fn split_if_compare_args(raw_args: &[FieldToken]) -> Vec<String> {
    let pos = collect_positional_tokens_before_switches("IF", raw_args);
    let mut out = Vec::with_capacity(pos.len() + 2);
    for (idx, (val, was_quoted)) in pos.into_iter().enumerate() {
        if !was_quoted
            && idx < 2
            && out.len() < 3
            && let Some((lhs, op, rhs)) = split_embedded_compare_op(&val)
        {
            if !lhs.is_empty() {
                out.push(lhs);
            }
            out.push(op);
            if !rhs.is_empty() {
                out.push(rhs);
            }
            continue;
        }
        out.push(val);
    }
    out
}

pub(super) fn parse_if_field(raw_args: &[FieldToken]) -> FieldKind {
    let args = split_if_compare_args(raw_args);
    if args.len() < 3 || !is_valid_compare_op(&args[1]) {
        return FieldKind::Inert;
    }
    FieldKind::If {
        expr1: args[0].clone(),
        op: args[1].clone(),
        expr2: args[2].clone(),
        true_text: args.get(3).cloned().unwrap_or_default(),
        false_text: args.get(4).cloned().unwrap_or_default(),
    }
}

pub(super) fn parse_compare_field(raw_args: &[FieldToken]) -> FieldKind {
    let args = split_if_compare_args(raw_args);
    if args.len() < 3 || !is_valid_compare_op(&args[1]) {
        return FieldKind::Inert;
    }
    FieldKind::Compare {
        expr1: args[0].clone(),
        op: args[1].clone(),
        expr2: args[2].clone(),
    }
}

pub(super) fn parse_mail_merge_cond_field(raw_args: &[FieldToken], is_next_if: bool) -> FieldKind {
    let args = split_if_compare_args(raw_args);
    if args.len() < 3 || !is_valid_compare_op(&args[1]) {
        return FieldKind::Inert;
    }
    let expr1 = args[0].clone();
    let op = args[1].clone();
    let expr2 = args[2].clone();
    if is_next_if {
        FieldKind::NextIf { expr1, op, expr2 }
    } else {
        FieldKind::SkipIf { expr1, op, expr2 }
    }
}

pub(super) fn parse_set_field(args: &[String]) -> FieldKind {
    let mut pos = Vec::new();
    let mut idx = 0usize;
    while idx < args.len() {
        if args[idx].starts_with('\\') {
            idx += if takes_switch_value("SET", &args[idx]) {
                2
            } else {
                1
            };
            continue;
        }
        pos.push(args[idx].as_str());
        idx += 1;
    }
    let Some(&bookmark) = pos.first() else {
        return FieldKind::Inert;
    };
    if bookmark.trim().is_empty() {
        return FieldKind::Inert;
    }
    let value = if pos.len() > 1 {
        pos[1..].join(" ")
    } else {
        String::new()
    };
    FieldKind::Set {
        bookmark: bookmark.trim().to_owned(),
        value,
    }
}

pub(super) fn parse_quote_field(args: &[String]) -> FieldKind {
    let mut parts = Vec::new();
    let mut idx = 0usize;
    while idx < args.len() {
        if args[idx].starts_with('\\') {
            idx += if takes_switch_value("QUOTE", &args[idx]) {
                2
            } else {
                1
            };
            continue;
        }
        parts.push(args[idx].as_str());
        idx += 1;
    }
    if parts.is_empty() {
        FieldKind::Inert
    } else {
        FieldKind::Quote {
            text: parts.join(" "),
        }
    }
}

pub(super) fn parse_ta_field(args: &[String]) -> FieldKind {
    let long_citation = extract_switch_arg(args, "\\l")
        .or_else(|| first_positional_arg("TA", args))
        .unwrap_or_default();
    let short_citation = extract_switch_arg(args, "\\s").filter(|s| !s.trim().is_empty());
    if long_citation.trim().is_empty() && short_citation.is_none() {
        return FieldKind::Inert;
    }
    let category = extract_switch_arg(args, "\\c")
        .and_then(|v| v.trim().parse::<u8>().ok())
        .unwrap_or(1)
        .clamp(1, 16);
    FieldKind::Ta(CollectedTaField {
        long_citation,
        short_citation,
        category,
        bold_page: has_switch_flag(args, "\\b"),
        italic_page: has_switch_flag(args, "\\i"),
        range_bookmark: extract_switch_arg(args, "\\r").filter(|s| !s.trim().is_empty()),
    })
}

/// Parses a `TOA` (Table of Authorities) field instruction into a [`ToaSpec`].
#[must_use]
pub fn parse_toa_spec(raw: &str) -> Option<ToaSpec> {
    match parse_field_instruction(raw) {
        FieldKind::Toa(spec) => Some(spec),
        _ => None,
    }
}

pub(super) fn parse_listnum_field(args: &[String]) -> FieldKind {
    let name = first_positional_arg("LISTNUM", args)
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "NumberDefault".to_owned());
    let level = extract_switch_arg(args, "\\l")
        .and_then(|v| v.trim().parse::<u8>().ok())
        .map(|l| l.clamp(1, 9));
    let start_at = extract_switch_arg(args, "\\s").and_then(|v| v.trim().parse::<u32>().ok());
    FieldKind::ListNum {
        name,
        level,
        start_at,
    }
}

pub(super) fn decode_cp1252_byte(b: u8) -> char {
    const HIGH: [char; 32] = [
        '\u{20AC}', '\u{FFFD}', '\u{201A}', '\u{0192}', '\u{201E}', '\u{2026}', '\u{2020}',
        '\u{2021}', '\u{02C6}', '\u{2030}', '\u{0160}', '\u{2039}', '\u{0152}', '\u{FFFD}',
        '\u{017D}', '\u{FFFD}', '\u{FFFD}', '\u{2018}', '\u{2019}', '\u{201C}', '\u{201D}',
        '\u{2022}', '\u{2013}', '\u{2014}', '\u{02DC}', '\u{2122}', '\u{0161}', '\u{203A}',
        '\u{0153}', '\u{FFFD}', '\u{017E}', '\u{0178}',
    ];
    if (0x80..=0x9F).contains(&b) {
        HIGH[usize::from(b - 0x80)]
    } else {
        char::from(b)
    }
}

pub(super) fn parse_symbol_field(args: &[String]) -> FieldKind {
    let Some(raw_num) = first_positional_arg("SYMBOL", args) else {
        return FieldKind::Inert;
    };
    let num_str = raw_num.trim();
    let code = if let Some(hex) = num_str
        .strip_prefix("0x")
        .or_else(|| num_str.strip_prefix("0X"))
    {
        u32::from_str_radix(hex, 16).ok()
    } else {
        num_str.parse::<u32>().ok()
    };
    let Some(code) = code else {
        return FieldKind::Inert;
    };
    let font_family = extract_switch_arg(args, "\\f")
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty() && s.len() <= 128 && !s.chars().any(char::is_control));
    let font_size_pt = extract_switch_arg(args, "\\s")
        .and_then(|s| s.trim().parse::<f32>().ok())
        .filter(|pt| pt.is_finite() && *pt >= 1.0 && *pt <= 1638.0);
    let force_ansi = has_switch_flag(args, "\\a");
    let force_unicode = has_switch_flag(args, "\\u");

    let glyph = if !force_unicode && code <= 255 {
        if let Some(ref fam) = font_family
            && let Some(enc) = rocx_fonts::detect_symbol_encoding(fam)
        {
            rocx_fonts::remap_symbol_char(enc, char::from(code as u8))
        } else if force_ansi {
            decode_cp1252_byte(code as u8)
        } else {
            char::from_u32(code).unwrap_or('\u{FFFD}')
        }
    } else {
        let Some(c) = char::from_u32(code) else {
            return FieldKind::Inert;
        };
        c
    };
    if glyph.is_control() && glyph != '\t' {
        return FieldKind::Inert;
    }
    FieldKind::Symbol {
        glyph,
        font_family,
        font_size_pt,
    }
}

pub(super) fn normalize_barcode_switch_color(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    let stripped = trimmed
        .strip_prefix("0x")
        .or_else(|| trimmed.strip_prefix("0X"))
        .or_else(|| trimmed.strip_prefix('#'))
        .unwrap_or(trimmed);
    rocx_store::normalize_hex_rgb(stripped).ok()
}

pub(super) fn parse_display_barcode_field(kw: &str, args: &[String]) -> FieldKind {
    let mut positional = Vec::new();
    let mut idx = 0usize;
    while idx < args.len() {
        let tok = &args[idx];
        if tok.starts_with('\\') {
            idx += if takes_switch_value(kw, tok) { 2 } else { 1 };
            continue;
        }
        positional.push(tok.as_str());
        idx += 1;
    }
    let Some(&raw_payload) = positional.first() else {
        return FieldKind::Inert;
    };
    let type_token =
        positional
            .get(1)
            .copied()
            .unwrap_or(if kw == "BARCODE" { "CODE128" } else { "" });
    let upper_type = type_token.trim().to_ascii_uppercase();
    let (symbology, payload) = match upper_type.as_str() {
        "QR" | "QRCODE" => (BarcodeSymbology::QrCode, raw_payload.to_owned()),
        "CODE128" | "C128" => (BarcodeSymbology::Code128, raw_payload.to_owned()),
        "CODE39" | "C39" => (BarcodeSymbology::Code39, raw_payload.to_owned()),
        "EAN13" | "JAN13" => (BarcodeSymbology::Ean13, raw_payload.to_owned()),
        "UPCA"
            if matches!(raw_payload.len(), 11 | 12)
                && raw_payload.bytes().all(|b| b.is_ascii_digit()) =>
        {
            (BarcodeSymbology::Ean13, format!("0{raw_payload}"))
        }
        "UPCA" => return FieldKind::Inert,
        _ => return FieldKind::Inert,
    };

    let ec_level = extract_switch_arg(args, "\\q")
        .and_then(|s| parse_ec_level_str(&s))
        .unwrap_or(QrErrorCorrection::M);
    let fg_hex = extract_switch_arg(args, "\\f")
        .and_then(|s| normalize_barcode_switch_color(&s))
        .unwrap_or_else(|| "000000".to_owned());
    let bg_hex = extract_switch_arg(args, "\\b")
        .and_then(|s| normalize_barcode_switch_color(&s))
        .or_else(|| Some("FFFFFF".to_owned()));
    let show_human_text = has_switch_flag(args, "\\t");
    let scale_pct = extract_switch_arg(args, "\\s")
        .and_then(|s| s.trim().parse::<i64>().ok())
        .unwrap_or(100)
        .clamp(10, 500);
    let (base_w, base_h) = if symbology == BarcodeSymbology::QrCode {
        (DEFAULT_BARCODE_WIDTH_EMU, DEFAULT_BARCODE_HEIGHT_EMU)
    } else {
        (
            DEFAULT_LINEAR_BARCODE_WIDTH_EMU,
            DEFAULT_LINEAR_BARCODE_HEIGHT_EMU,
        )
    };
    let explicit_h_emu = extract_switch_arg(args, "\\h")
        .and_then(|s| s.trim().parse::<i64>().ok())
        .map(|twips| twips.saturating_mul(635).clamp(127_000, 9_144_000));
    let width_emu = (base_w * scale_pct / 100).clamp(127_000, 9_144_000);
    let height_emu =
        explicit_h_emu.unwrap_or_else(|| (base_h * scale_pct / 100).clamp(127_000, 9_144_000));

    let spec = BarcodeSpec {
        symbology,
        payload,
        ec_level,
        fg_hex,
        bg_hex,
        show_human_text,
        width_emu,
        height_emu,
    };
    if spec.validate().is_err() {
        return FieldKind::Inert;
    }
    FieldKind::DisplayBarcode(spec)
}

pub(super) fn parse_citation_field(args: &[String]) -> FieldKind {
    let Some(tag) = first_positional_arg("CITATION", args) else {
        return FieldKind::Inert;
    };
    let tag = tag.trim().to_owned();
    if tag.is_empty() {
        return FieldKind::Inert;
    }
    let pages = extract_switch_arg(args, "\\p")
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty());
    FieldKind::Citation {
        tag,
        pages,
        suppress_author: has_switch_flag(args, "\\n"),
        suppress_year: has_switch_flag(args, "\\y"),
        suppress_title: has_switch_flag(args, "\\t"),
    }
}

pub(super) fn parse_seq_field(args: &[String]) -> FieldKind {
    let Some(ident) = first_positional_arg("SEQ", args) else {
        return FieldKind::Inert;
    };
    let (format, picture) = parse_num_format_switches(args);
    let repeat_current = has_switch_flag(args, "\\c");
    let hide = has_switch_flag(args, "\\h");
    let reset_to = extract_switch_arg(args, "\\r").and_then(|v| v.trim().parse::<u32>().ok());
    FieldKind::Seq {
        identifier: ident.to_ascii_uppercase(),
        repeat_current,
        reset_to,
        hide,
        format,
        picture,
    }
}
