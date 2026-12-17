use super::*;

pub(super) fn is_default_markdown_tbl_borders(borders: &OoxmlElement) -> bool {
    borders
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .all(|edge| {
            let val_ok = edge.wml_attr("val") == Some("single");
            let sz_ok = matches!(edge.wml_attr("sz"), None | Some("4"));
            let color_ok = matches!(edge.wml_attr("color").map(str::trim), None | Some("auto"))
                || edge.wml_attr("color").is_some_and(|c| {
                    c.eq_ignore_ascii_case("CCCCCC")
                        || c.eq_ignore_ascii_case("BFBFBF")
                        || c.eq_ignore_ascii_case("D9D9D9")
                });
            val_ok && sz_ok && color_ok
        })
}

pub(super) fn inspect_table_pr(tbl_pr: &OoxmlElement, state: &mut LossScanState) {
    for child in &tbl_pr.children {
        let Some(ce) = child.as_element() else {
            continue;
        };
        if ce.namespace != XmlNamespace::Wml {
            continue;
        }
        match ce.local_name.as_ref() {
            "tblStyle" => {
                if let Some(val) = ce.wml_attr("val")
                    && !val.eq_ignore_ascii_case("TableNormal")
                    && !val.eq_ignore_ascii_case("TableGrid")
                {
                    state.cats.insert(MarkdownLossCategory::CustomStyles);
                }
            }
            "tblBorders" if !is_default_markdown_tbl_borders(ce) => {
                state.cats.insert(MarkdownLossCategory::TableFormatting);
            }
            "shd" if has_meaningful_fill(ce) => {
                state.cats.insert(MarkdownLossCategory::TableFormatting);
            }
            "jc" => {
                if !matches!(
                    ce.wml_attr("val").map(str::trim),
                    None | Some("left" | "start")
                ) {
                    state.cats.insert(MarkdownLossCategory::TableFormatting);
                }
            }
            "tblPrChange" => {
                state
                    .cats
                    .insert(MarkdownLossCategory::ReviewAndAnnotations);
            }
            _ => {}
        }
    }
}

pub(super) fn inspect_table_row(
    row: &OoxmlElement,
    table_depth: usize,
    scope: &MceScope,
    state: &mut LossScanState,
) {
    let mut has_tbl_header = false;
    if let Some(tr_pr) = find_wml_child(row, "trPr") {
        has_tbl_header = find_wml_child(tr_pr, "tblHeader").is_some();
        if find_wml_child(tr_pr, "del").is_some()
            || find_wml_child(tr_pr, "ins").is_some()
            || find_wml_child(tr_pr, "trPrChange").is_some()
        {
            state
                .cats
                .insert(MarkdownLossCategory::ReviewAndAnnotations);
        }
    }
    let logical = state
        .mce
        .logical_children(&row.children, scope, 0, MAX_WALK_DEPTH);
    for item in logical.iter(scope) {
        let Some(cell_el) = item.node.as_element() else {
            continue;
        };
        if cell_el.kind == NodeKind::TableCell || cell_el.is_wml("tc") {
            let cell_scope = item.scope.push_element(cell_el);
            inspect_table_cell(
                cell_el,
                has_tbl_header,
                table_depth,
                cell_scope.as_ref(),
                state,
            );
        }
    }
}

pub(super) fn inspect_table_cell(
    cell: &OoxmlElement,
    has_tbl_header: bool,
    table_depth: usize,
    scope: &MceScope,
    state: &mut LossScanState,
) {
    if let Some(tc_pr) = find_wml_child(cell, "tcPr") {
        inspect_cell_tcpr(tc_pr, has_tbl_header, state);
    }
    inspect_block_children(&cell.children, 0, true, table_depth + 1, scope, state);
}

pub(super) fn inspect_cell_tcpr(
    tc_pr: &OoxmlElement,
    has_tbl_header: bool,
    state: &mut LossScanState,
) {
    for child in &tc_pr.children {
        let Some(ce) = child.as_element() else {
            continue;
        };
        if ce.namespace != XmlNamespace::Wml {
            continue;
        }
        match ce.local_name.as_ref() {
            "gridSpan" => {
                if ce
                    .wml_attr("val")
                    .and_then(|v| v.trim().parse::<u32>().ok())
                    .is_some_and(|n| n > 1)
                {
                    state.cats.insert(MarkdownLossCategory::TableFormatting);
                }
            }
            "vMerge" | "tcBorders" => {
                state.cats.insert(MarkdownLossCategory::TableFormatting);
            }
            "vAlign" => {
                if !matches!(ce.wml_attr("val").map(str::trim), None | Some("top")) {
                    state.cats.insert(MarkdownLossCategory::TableFormatting);
                }
            }
            "shd" => {
                let fill = ce.wml_attr("fill").map(str::trim).unwrap_or("");
                let header_default = has_tbl_header && fill.eq_ignore_ascii_case("F2F2F2");
                if !header_default && has_meaningful_fill(ce) {
                    state.cats.insert(MarkdownLossCategory::TableFormatting);
                }
            }
            "tcPrChange" => {
                state
                    .cats
                    .insert(MarkdownLossCategory::ReviewAndAnnotations);
            }
            _ => {}
        }
    }
}

pub(super) fn resolve_heading_level(
    p_pr: Option<&OoxmlElement>,
    chain: &[&StyleDefinition],
) -> Option<u8> {
    if let Some(val) = p_pr.and_then(|p| find_wml_val(p, "outlineLvl"))
        && let Ok(lvl) = val.trim().parse::<u8>()
    {
        return outline_lvl_to_heading(lvl);
    }

    for def in chain {
        if let Some(prop) = def.p_pr.iter().find(|p| p.local_name == "outlineLvl")
            && let Some(val) = prop.attributes.get("val")
            && let Ok(lvl) = val.trim().parse::<u8>()
        {
            return outline_lvl_to_heading(lvl);
        }
    }

    for def in chain {
        if let Some(lvl) = heading_level_from_style_label(&def.style_id)
            .or_else(|| heading_level_from_style_label(&def.name))
        {
            return Some(lvl);
        }
    }
    None
}

pub(super) fn outline_lvl_to_heading(lvl: u8) -> Option<u8> {
    if lvl >= 9 {
        None
    } else {
        Some((lvl + 1).min(6))
    }
}

pub(super) fn heading_level_from_style_label(label: &str) -> Option<u8> {
    let norm = label.trim().to_ascii_lowercase();
    let suffix = norm
        .strip_prefix("heading")
        .map(str::trim)
        .filter(|s| !s.is_empty())?;
    let n = suffix.parse::<u8>().ok()?;
    (1..=6).contains(&n).then_some(n)
}

pub(super) fn is_quote_style_name(def: &StyleDefinition) -> bool {
    matches!(
        def.style_id.trim().to_ascii_lowercase().as_str(),
        "quote" | "blockquote" | "intensequote" | "intense quote"
    ) || matches!(
        def.name.trim().to_ascii_lowercase().as_str(),
        "quote" | "blockquote" | "intense quote"
    )
}

pub(super) fn is_code_block_style_name(def: &StyleDefinition) -> bool {
    matches!(
        def.style_id.trim().to_ascii_lowercase().as_str(),
        "codeblock" | "code block" | "verbatim" | "preformatted" | "sourcecode"
    ) || matches!(
        def.name.trim().to_ascii_lowercase().as_str(),
        "codeblock" | "code block" | "verbatim" | "preformatted" | "source code"
    )
}

pub(super) fn is_inline_code_style_name(def: &StyleDefinition) -> bool {
    matches!(
        def.style_id.trim().to_ascii_lowercase().as_str(),
        "code" | "inlinecode" | "codechar" | "verbatim" | "htmlcode" | "htmlpre"
    ) || matches!(
        def.name.trim().to_ascii_lowercase().as_str(),
        "code" | "inline code" | "code char" | "verbatim" | "html code"
    )
}

pub(super) fn resolve_paragraph_num_pr(
    p_pr: Option<&OoxmlElement>,
    chain: &[&StyleDefinition],
) -> Option<(String, u8)> {
    if let Some(pr) = p_pr
        && let Some(num_pr_el) = find_wml_child(pr, "numPr")
    {
        return parse_num_pr_element(num_pr_el);
    }

    for def in chain {
        if let Some((num_id, ilvl)) = parse_num_pr_from_props(&def.p_pr) {
            if num_id == "0" {
                return None;
            }
            return Some((num_id, ilvl));
        }
    }
    None
}

pub(super) fn parse_num_pr_element(num_pr: &OoxmlElement) -> Option<(String, u8)> {
    let num_id = find_wml_val(num_pr, "numId")?.trim();
    if num_id.is_empty() || num_id == "0" {
        return None;
    }
    let ilvl = find_wml_val(num_pr, "ilvl")
        .and_then(|v| v.trim().parse::<u8>().ok())
        .unwrap_or(0)
        .min(MAX_LIST_LEVEL);
    Some((num_id.to_owned(), ilvl))
}

pub(super) fn parse_num_pr_from_props(props: &[OoxmlProperty]) -> Option<(String, u8)> {
    let num_id = props
        .iter()
        .find(|p| p.local_name == "numId")
        .and_then(|p| p.attributes.get("val"))
        .map(|s| s.trim())?;
    if num_id.is_empty() {
        return None;
    }
    let ilvl = props
        .iter()
        .find(|p| p.local_name == "ilvl")
        .and_then(|p| p.attributes.get("val"))
        .and_then(|v| v.trim().parse::<u8>().ok())
        .unwrap_or(0)
        .min(MAX_LIST_LEVEL);
    Some((num_id.to_owned(), ilvl))
}

pub(super) fn has_visible_bottom_border(p_pr: &OoxmlElement) -> bool {
    let Some(pbdr) = find_wml_child(p_pr, "pBdr") else {
        return false;
    };
    let Some(bottom) = find_wml_child(pbdr, "bottom") else {
        return false;
    };
    !matches!(bottom.wml_attr("val"), None | Some("none") | Some("nil"))
}

pub(super) fn apply_ooxml_props_to_run(props: &[OoxmlProperty], flags: &mut RunFlags) {
    for prop in props {
        let val = prop.attributes.get("val").map(String::as_str);
        match prop.local_name.as_str() {
            "b" => flags.bold = on_off_opt(val),
            "i" => flags.italic = on_off_opt(val),
            "strike" | "dstrike" => flags.strike = on_off_opt(val),
            "vanish" => flags.vanish = on_off_opt(val),
            "rFonts"
                if prop.attributes.iter().any(|(k, v)| {
                    matches!(k.as_str(), "ascii" | "hAnsi" | "cs") && is_mono_font(v)
                }) =>
            {
                flags.code = true;
            }
            _ => {}
        }
    }
}

pub(super) fn apply_rpr_element_to_run(r_pr: &OoxmlElement, flags: &mut RunFlags) {
    for child in &r_pr.children {
        let Some(ce) = child.as_element() else {
            continue;
        };
        if ce.namespace != XmlNamespace::Wml {
            continue;
        }
        let val = ce.wml_attr("val");
        match ce.local_name.as_ref() {
            "b" => flags.bold = on_off_opt(val),
            "i" => flags.italic = on_off_opt(val),
            "strike" | "dstrike" => flags.strike = on_off_opt(val),
            "vanish" => flags.vanish = on_off_opt(val),
            "rFonts" => {
                let mono = ["ascii", "hAnsi", "cs"]
                    .into_iter()
                    .filter_map(|attr| ce.wml_attr(attr))
                    .any(is_mono_font);
                if mono {
                    flags.code = true;
                }
            }
            _ => {}
        }
    }
}

pub(super) fn on_off_opt(val: Option<&str>) -> bool {
    match val {
        None => true,
        Some(v) => !matches!(v.trim(), "0" | "false" | "off"),
    }
}

pub(super) fn is_mono_font(name: &str) -> bool {
    matches!(
        name.trim().to_ascii_lowercase().as_str(),
        "courier new"
            | "courier"
            | "consolas"
            | "dejavu sans mono"
            | "liberation mono"
            | "menlo"
            | "monaco"
            | "fira code"
            | "fira mono"
            | "jetbrains mono"
            | "source code pro"
            | "roboto mono"
            | "sf mono"
            | "sfmono-regular"
            | "inconsolata"
            | "ubuntu mono"
            | "lucida console"
            | "andale mono"
            | "cascadia code"
            | "cascadia mono"
            | "noto sans mono"
            | "monospace"
    )
}

pub(super) fn parse_lvl_def(lvl_el: &OoxmlElement) -> Option<(u8, NumLevelDef)> {
    let ilvl = lvl_el
        .wml_attr("ilvl")
        .and_then(|v| v.trim().parse::<u8>().ok())
        .filter(|&v| v <= MAX_LIST_LEVEL)?;
    let start = find_wml_val(lvl_el, "start")
        .and_then(|v| v.trim().parse::<u32>().ok())
        .unwrap_or(1);
    let format =
        find_wml_val(lvl_el, "numFmt").map_or(ListFormat::Bullet, ListFormat::from_num_fmt);
    Some((ilvl, NumLevelDef { start, format }))
}

pub(super) fn sanitize_media_prefix(raw: &str) -> String {
    let normalized = raw.replace('\\', "/");
    let parts: Vec<&str> = normalized
        .split('/')
        .map(str::trim)
        .filter(|seg| {
            !seg.is_empty()
                && *seg != "."
                && *seg != ".."
                && !matches!(*seg, "__proto__" | "constructor" | "prototype")
                && !seg.chars().any(char::is_control)
        })
        .collect();
    parts.join("/")
}

/// Encodes `bytes` as an RFC 2397 base64 `data:` URI with the given media type.
pub(super) fn build_data_uri(mime_type: &str, bytes: &[u8]) -> String {
    format!("data:{mime_type};base64,{}", BASE64_STANDARD.encode(bytes))
}

pub(super) fn classify_media_type(
    pkg: &OoxmlPackage,
    part_id: &PartId,
    bytes: &[u8],
) -> Option<(&'static str, &'static str)> {
    let ext = part_id
        .as_str()
        .rsplit_once('.')
        .map(|(_, e)| e.to_ascii_lowercase());
    match ext.as_deref() {
        Some("png") => return Some(("png", "image/png")),
        Some("jpg" | "jpeg") => return Some(("jpeg", "image/jpeg")),
        Some("gif") => return Some(("gif", "image/gif")),
        Some("webp") => return Some(("webp", "image/webp")),
        Some("jxl") => return Some(("jxl", "image/jxl")),
        Some("bmp") => return Some(("bmp", "image/bmp")),
        Some("svg") => return Some(("svg", "image/svg+xml")),
        Some("wmf" | "emf" | "tif" | "tiff") => return None,
        _ => {}
    }

    if let Some(ct) = pkg.content_types().resolve(part_id.as_str()) {
        let lower = ct.to_ascii_lowercase();
        if lower.starts_with("image/png") {
            return Some(("png", "image/png"));
        }
        if lower.starts_with("image/jpeg") {
            return Some(("jpeg", "image/jpeg"));
        }
        if lower.starts_with("image/gif") {
            return Some(("gif", "image/gif"));
        }
        if lower.starts_with("image/webp") {
            return Some(("webp", "image/webp"));
        }
        if lower.starts_with("image/jxl") {
            return Some(("jxl", "image/jxl"));
        }
        if lower.starts_with("image/bmp") {
            return Some(("bmp", "image/bmp"));
        }
        if lower.starts_with("image/svg+xml") {
            return Some(("svg", "image/svg+xml"));
        }
    }

    if bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]) {
        Some(("png", "image/png"))
    } else if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        Some(("jpeg", "image/jpeg"))
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        Some(("gif", "image/gif"))
    } else if bytes.len() >= 12 && bytes.starts_with(b"RIFF") && &bytes[8..12] == b"WEBP" {
        Some(("webp", "image/webp"))
    } else if bytes.starts_with(&[0xFF, 0x0A])
        || bytes.starts_with(&[
            0x00, 0x00, 0x00, 0x0C, b'J', b'X', b'L', b' ', 0x0D, 0x0A, 0x87, 0x0A,
        ])
    {
        Some(("jxl", "image/jxl"))
    } else {
        None
    }
}

pub(super) fn compute_sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(64);
    for b in digest {
        let _ = write!(out, "{b:02x}");
    }
    out
}

pub(super) fn index_note_descendants(
    elem: &OoxmlElement,
    part_key: &str,
    owner: (bool, i32),
    depth: usize,
    out: &mut BTreeMap<(String, NodeId), (bool, i32)>,
) {
    if depth > MAX_WALK_DEPTH {
        return;
    }
    if matches!(elem.kind, NodeKind::Paragraph | NodeKind::Table) {
        out.insert((part_key.to_owned(), elem.id), owner);
    }
    for child in &elem.children {
        if let Some(ce) = child.as_element() {
            index_note_descendants(ce, part_key, owner, depth + 1, out);
        }
    }
}

pub(super) fn attach_hyperlink_to_atom(atom: &mut InlineAtom<'_>, url: &str) {
    match atom {
        InlineAtom::Text { hyperlink, .. }
        | InlineAtom::Tab { hyperlink, .. }
        | InlineAtom::Break { hyperlink, .. }
        | InlineAtom::Drawing { hyperlink, .. }
        | InlineAtom::Math { hyperlink, .. }
        | InlineAtom::NoteRef { hyperlink, .. }
        | InlineAtom::PageField { hyperlink, .. } => {
            if hyperlink.is_none() {
                *hyperlink = Some(url.to_owned());
            }
        }
    }
}

pub(super) fn collect_plain_text_from_atoms(atoms: &[InlineAtom<'_>]) -> String {
    let mut out = String::new();
    for atom in atoms {
        if let InlineAtom::Text { text, .. } = atom {
            out.push_str(text);
        }
    }
    out
}

pub(super) fn parse_dynamic_page_field(instr: &str) -> Option<DynamicPageField> {
    let keyword = instr.split_whitespace().next()?;
    if keyword.eq_ignore_ascii_case("PAGE") {
        Some(DynamicPageField::Page)
    } else if keyword.eq_ignore_ascii_case("NUMPAGES") {
        Some(DynamicPageField::NumPages)
    } else if keyword.eq_ignore_ascii_case("SECTION") {
        Some(DynamicPageField::Section)
    } else if keyword.eq_ignore_ascii_case("SECTIONPAGES") {
        Some(DynamicPageField::SectionPages)
    } else {
        None
    }
}

pub(super) fn parse_first_field_arg(rest: &str) -> Option<String> {
    let trimmed = rest.trim_start();
    if let Some(after_quote) = trimmed.strip_prefix('"') {
        let end = after_quote.find('"')?;
        return Some(after_quote[..end].to_owned());
    }
    let token = trimmed.split_whitespace().next()?;
    (!token.starts_with('\\')).then(|| token.to_owned())
}

pub(super) fn sanitize_anchor_fragment(raw: &str) -> Option<String> {
    let cleaned: String = raw
        .trim()
        .chars()
        .filter(|c| !c.is_control() && !c.is_whitespace())
        .collect();
    (!cleaned.is_empty()).then(|| format!("#{cleaned}"))
}

pub(super) fn strip_ascii_prefix_ignore_case<'a>(input: &'a str, prefix: &str) -> Option<&'a str> {
    let head = input.get(..prefix.len())?;
    head.eq_ignore_ascii_case(prefix)
        .then_some(&input[prefix.len()..])
}

pub(super) fn decode_symbol_char(ce: &OoxmlElement) -> char {
    let raw_char = ce
        .wml_attr("char")
        .and_then(|hex| u32::from_str_radix(hex.trim(), 16).ok())
        .and_then(char::from_u32)
        .unwrap_or('(');
    if let Some(enc) = ce.wml_attr("font").and_then(detect_symbol_encoding) {
        remap_symbol_char(enc, raw_char)
    } else {
        raw_char
    }
}

pub(super) fn is_skipped_revision_or_marker(elem: &OoxmlElement) -> bool {
    matches!(
        elem.kind,
        NodeKind::ParagraphProperties
            | NodeKind::RunProperties
            | NodeKind::RevisionDelete
            | NodeKind::RevisionMoveFrom
            | NodeKind::DeletedText
            | NodeKind::BookmarkStart
            | NodeKind::BookmarkEnd
            | NodeKind::CommentReference
    ) || elem.kind.is_range_marker_kind()
        || (elem.kind == NodeKind::Generic
            && elem.namespace == XmlNamespace::Wml
            && matches!(
                elem.local_name.as_ref(),
                "del" | "moveFrom" | "delText" | "delInstrText"
            ))
}

pub(super) fn is_skipped_in_final(elem: &OoxmlElement) -> bool {
    is_skipped_revision_or_marker(elem)
        || matches!(elem.kind, NodeKind::InstrText | NodeKind::FldChar)
        || (elem.kind == NodeKind::Generic
            && elem.namespace == XmlNamespace::Wml
            && matches!(elem.local_name.as_ref(), "instrText" | "fldChar"))
}

pub(super) fn find_sdt_content(sdt: &OoxmlElement) -> Option<&OoxmlElement> {
    sdt.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|c| c.kind == NodeKind::ContentControlContent || c.is_wml("sdtContent"))
        .map(Arc::as_ref)
}

pub(super) fn is_omml_elem(el: &OoxmlElement) -> bool {
    el.namespace == XmlNamespace::Omml && matches!(el.local_name.as_ref(), "oMath" | "oMathPara")
}

pub(super) fn zero_width_in_fragment(pos: u32, frag_start: u32, frag_end: u32) -> bool {
    if frag_start == frag_end {
        pos == frag_start
    } else {
        pos >= frag_start && pos < frag_end
    }
}

pub(super) fn slice_atoms_by_utf16<'a>(
    atoms: Vec<InlineAtom<'a>>,
    frag_start: u32,
    frag_end: u32,
    placed_math_ids: Option<&BTreeSet<NodeId>>,
) -> Vec<InlineAtom<'a>> {
    if frag_start == 0 && frag_end == u32::MAX {
        return atoms;
    }
    let mut out = Vec::new();
    for atom in atoms {
        let (a_start, a_end) = atom.utf16_range();
        if let InlineAtom::Math { elem, .. } = &atom {
            let keep = match placed_math_ids {
                Some(ids) => ids.contains(&elem.id),
                None => zero_width_in_fragment(a_start, frag_start, frag_end),
            };
            if keep {
                out.push(atom);
            }
            continue;
        }
        if a_end <= frag_start || a_start >= frag_end {
            continue;
        }
        match atom {
            InlineAtom::Text {
                text,
                utf16_start,
                utf16_len,
                flags,
                hyperlink,
            } => {
                let ov_start = utf16_start.max(frag_start);
                let ov_end = utf16_start.saturating_add(utf16_len).min(frag_end);
                if ov_start < ov_end {
                    let sliced =
                        slice_str_utf16(&text, ov_start - utf16_start, ov_end - utf16_start);
                    if !sliced.is_empty() {
                        let new_len = sliced.encode_utf16().count() as u32;
                        out.push(InlineAtom::Text {
                            text: sliced,
                            utf16_start: ov_start,
                            utf16_len: new_len,
                            flags,
                            hyperlink,
                        });
                    }
                }
            }
            other => out.push(other),
        }
    }
    out
}

pub(super) fn slice_str_utf16(s: &str, u16_start: u32, u16_end: u32) -> String {
    let mut pos_u16 = 0u32;
    let mut byte_start = None;
    let mut byte_end = s.len();
    for (byte_idx, ch) in s.char_indices() {
        if byte_start.is_none() && pos_u16 >= u16_start {
            byte_start = Some(byte_idx);
        }
        if pos_u16 >= u16_end {
            byte_end = byte_idx;
            break;
        }
        pos_u16 = pos_u16.saturating_add(ch.len_utf16() as u32);
    }
    let start_idx = byte_start.unwrap_or(s.len()).min(byte_end);
    s[start_idx..byte_end].to_owned()
}

pub(super) fn render_inline_atoms(
    session: &mut ExportSession<'_>,
    atoms: &[InlineAtom<'_>],
    mut rctx: InlineRenderContext<'_>,
) -> Result<String, IoError> {
    let mut segments: Vec<StyledSegment> = Vec::new();
    for atom in atoms {
        session.cancel().check()?;
        atom_to_segments(session, atom, &mut rctx, &mut segments)?;
    }
    let coalesced = coalesce_segments(segments);
    let rendered = emit_segments(&coalesced, session.md_opts().escape_markdown, rctx.mode);
    Ok(rendered)
}

pub(super) fn push_text_segment(
    out: &mut Vec<StyledSegment>,
    text: String,
    flags: RunFlags,
    hyperlink: Option<String>,
) {
    if text.is_empty() {
        return;
    }
    out.push(StyledSegment {
        payload: SegmentPayload::Text {
            text,
            bold: flags.bold,
            italic: flags.italic,
            strike: flags.strike,
            code: flags.code,
        },
        hyperlink,
    });
}
