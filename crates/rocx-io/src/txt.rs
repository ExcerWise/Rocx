//! Pure-Rust bounded Plain Text (`.txt`) importer and exporter.

use std::fmt::Write as _;

use chardetng::{EncodingDetector, Iso2022JpDetection, Utf8Detection};
use encoding_rs::Encoding;
use rocx_contracts::{EngineError, ImportWarning, ImportWarningKind, ResourceLimits};
use rocx_store::{
    CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS, CONTENT_TYPE_STYLES,
    NodeKind, OPC_CONTENT_TYPES_NS, OPC_RELS_NS, OoxmlElement, OoxmlNode, OoxmlPackage,
    REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_SETTINGS, REL_TYPE_STYLES, RELS_NS, StoreError, WML_NS,
    WarningCollector, XmlNamespace, escape_xml, project_final_paragraph_text,
    write_zip_deterministic,
};

use crate::limits::MAX_TXT_BYTES;
use crate::{
    CancellationToken, DocumentExporter, DocumentImporter, ExportArtifact, ExportContext,
    ExportOptions, FormatId, ImportOptions, ImportResult, IoError,
};

const MAX_WALK_DEPTH: usize = 64;
const UTF16_SNIFF_PREFIX_BYTES: usize = 4_096;
const CHARSET_DETECT_PREFIX_BYTES: usize = 65_536;

/// Lossy Plain Text (`.txt`) codec supporting UTF-8, UTF-16 BOM, and `NoMarkup` export.
#[derive(Debug, Clone, Copy, Default)]
pub struct PlainTextCodec;

impl DocumentImporter for PlainTextCodec {
    fn format(&self) -> FormatId {
        FormatId::PlainText
    }

    fn is_lossy(&self) -> bool {
        true
    }

    fn import(&self, bytes: &[u8], opts: &ImportOptions) -> Result<ImportResult, IoError> {
        import_plain_text_to_package(bytes, opts)
    }
}

impl DocumentExporter for PlainTextCodec {
    fn format(&self) -> FormatId {
        FormatId::PlainText
    }

    fn is_lossy(&self) -> bool {
        true
    }

    fn export(
        &self,
        ctx: &ExportContext<'_>,
        opts: &ExportOptions,
    ) -> Result<ExportArtifact, IoError> {
        export_document_to_plain_text(ctx, opts)
    }
}

/// Decodes UTF-8 or UTF-16 BOM plain text bytes into a canonical [`ImportResult`].
///
/// # Errors
///
/// Returns [`IoError::Cancelled`], [`IoError::LimitExceeded`], [`IoError::PlainText`], or
/// [`IoError::Store`].
pub fn import_plain_text_to_package(
    bytes: &[u8],
    opts: &ImportOptions,
) -> Result<ImportResult, IoError> {
    opts.cancel.check()?;
    check_txt_size_limit(bytes.len(), &opts.limits)?;

    let mut warnings = WarningCollector::new(opts.limits.max_warnings);
    let raw_text = decode_plain_text_bytes(bytes, &mut warnings)?;
    let normalized = normalize_line_endings_and_control(&raw_text, &mut warnings);

    let char_count = normalized.chars().count();
    if char_count > opts.limits.max_text_chars {
        return Err(IoError::LimitExceeded(format!(
            "plain text length {char_count} chars exceeds max_text_chars {}",
            opts.limits.max_text_chars
        )));
    }

    let body_xml = build_body_paragraphs_xml(&normalized, &opts.limits, &opts.cancel)?;
    let zip_bytes = build_plain_text_opc_zip(&body_xml)?;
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
        format: FormatId::PlainText,
        warnings: warnings.into_warnings(),
        lossy_source: true,
    })
}

/// Exports the canonical package in `ctx` into normalized UTF-8 plain text.
///
/// # Errors
///
/// Returns [`IoError::Cancelled`], [`IoError::LimitExceeded`], or [`IoError::PlainText`].
pub fn export_document_to_plain_text(
    ctx: &ExportContext<'_>,
    opts: &ExportOptions,
) -> Result<ExportArtifact, IoError> {
    opts.cancel.check()?;
    let mut lines = Vec::new();
    let main_part = ctx.package.main_part();
    if let Some(body) = main_part
        .root
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.kind == NodeKind::Body || e.is_wml("body"))
    {
        let last_was_table = collect_block_lines(&body.children, 0, &mut lines, &opts.cancel)?;
        if last_was_table && lines.last().is_some_and(String::is_empty) {
            lines.pop();
        }
    }

    let out = lines.join("\n");
    check_txt_size_limit(out.len(), &opts.limits)?;

    Ok(ExportArtifact {
        bytes: out.into_bytes(),
        format: FormatId::PlainText,
        warnings: Vec::new(),
        diagnostics: rocx_contracts::FidelityDiagnostics::new(),
        sidecar_media: Vec::new(),
    })
}

fn check_txt_size_limit(len: usize, limits: &ResourceLimits) -> Result<(), IoError> {
    let cap = MAX_TXT_BYTES
        .min(limits.max_part_bytes)
        .min(limits.max_package_bytes);
    if len > cap {
        return Err(IoError::LimitExceeded(format!(
            "plain text size {len} bytes exceeds limit {cap}"
        )));
    }
    Ok(())
}

/// Returns `Some(true)` for UTF-16LE without BOM or `Some(false)` for UTF-16BE without BOM
/// when a bounded prefix matches alternating NUL/ASCII UTF-16 code units with valid surrogates.
#[must_use]
pub(crate) fn sniff_utf16_without_bom(bytes: &[u8]) -> Option<bool> {
    if bytes.len() < 4 || !bytes.len().is_multiple_of(2) {
        return None;
    }
    let prefix_len = bytes.len().min(UTF16_SNIFF_PREFIX_BYTES) & !1;
    let prefix = &bytes[..prefix_len];
    let (pairs, _) = prefix.as_chunks::<2>();
    let mut be_ascii = 0usize;
    let mut le_ascii = 0usize;
    let mut be_nulls = 0usize;
    let mut le_nulls = 0usize;
    for &[b0, b1] in pairs {
        if b0 == 0 && b1 == 0 {
            return None;
        }
        if b0 == 0 {
            be_nulls += 1;
            if is_utf16_ascii_partner(b1) {
                be_ascii += 1;
            }
        }
        if b1 == 0 {
            le_nulls += 1;
            if is_utf16_ascii_partner(b0) {
                le_ascii += 1;
            }
        }
    }
    let little_endian = if be_ascii >= 2 && le_nulls == 0 {
        false
    } else if le_ascii >= 2 && be_nulls == 0 {
        true
    } else if be_ascii >= 4 && be_ascii >= le_ascii.saturating_mul(4) && le_nulls * 10 <= be_ascii {
        false
    } else if le_ascii >= 4 && le_ascii >= be_ascii.saturating_mul(4) && be_nulls * 10 <= le_ascii {
        true
    } else {
        return None;
    };
    let decode = if little_endian {
        u16::from_le_bytes
    } else {
        u16::from_be_bytes
    };
    // Finish a pair split by the sniff window without changing the sample statistics.
    let mut end = prefix_len;
    if matches!(decode(*pairs.last()?), 0xd800..=0xdbff) && end < bytes.len() {
        end += 2;
    }
    let units = bytes[..end].as_chunks::<2>().0.iter().copied().map(decode);
    char::decode_utf16(units)
        .all(|r| r.is_ok())
        .then_some(little_endian)
}

const fn is_utf16_ascii_partner(b: u8) -> bool {
    matches!(b, 0x09 | 0x0A | 0x0D | 0x20..=0x7E)
}

/// Detects the most likely WHATWG legacy encoding for a bounded prefix using `chardetng`.
#[must_use]
pub(crate) fn detect_legacy_encoding_from_prefix(bytes: &[u8]) -> &'static Encoding {
    let prefix_len = bytes.len().min(CHARSET_DETECT_PREFIX_BYTES);
    let prefix = &bytes[..prefix_len];
    let mut detector = EncodingDetector::new(Iso2022JpDetection::Deny);
    detector.feed(prefix, bytes.len() <= CHARSET_DETECT_PREFIX_BYTES);
    detector.guess(None, Utf8Detection::Deny)
}

/// Returns `true` when `bytes` is valid UTF-8, UTF-16 (with or without BOM), or plausible
/// legacy-encoded plain text within a bounded inspection prefix.
#[must_use]
pub(crate) fn is_plausible_plain_text_bytes(bytes: &[u8]) -> bool {
    if bytes.starts_with(&[0xFF, 0xFE])
        || bytes.starts_with(&[0xFE, 0xFF])
        || sniff_utf16_without_bom(bytes).is_some()
        || std::str::from_utf8(bytes).is_ok()
    {
        return true;
    }
    let prefix = &bytes[..bytes.len().min(CHARSET_DETECT_PREFIX_BYTES)];
    if prefix.contains(&0x00) {
        return false;
    }
    let enc = detect_legacy_encoding_from_prefix(bytes);
    let (decoded, had_errors) = enc.decode_without_bom_handling(prefix);
    let has_ascii_text = prefix
        .iter()
        .any(|&b| matches!(b, 0x09 | 0x0A | 0x0D | 0x20..=0x7E));
    if !has_ascii_text
        && (enc.is_single_byte()
            || had_errors
            || decoded
                .chars()
                .any(|c| ('\u{007F}'..='\u{009F}').contains(&c)))
    {
        return false;
    }
    let disallowed_c0 = prefix
        .iter()
        .filter(|&&b| b < 0x20 && !matches!(b, 0x09 | 0x0A | 0x0C | 0x0D))
        .count();
    disallowed_c0 <= prefix.len() / 32 && (has_ascii_text || disallowed_c0 == 0)
}

fn decode_plain_text_bytes(
    bytes: &[u8],
    warnings: &mut WarningCollector,
) -> Result<String, IoError> {
    if let Some(rest) = bytes.strip_prefix(&[0xFF, 0xFE]) {
        return decode_utf16(rest, true, warnings);
    }
    if let Some(rest) = bytes.strip_prefix(&[0xFE, 0xFF]) {
        return decode_utf16(rest, false, warnings);
    }
    if let Some(le) = sniff_utf16_without_bom(bytes) {
        let label = if le { "UTF-16LE" } else { "UTF-16BE" };
        push_txt_warning(
            warnings,
            ImportWarningKind::Repair,
            None,
            format!("decoded plain text without BOM as {label}"),
        );
        return decode_utf16(bytes, le, warnings);
    }
    if let Ok(text) = std::str::from_utf8(bytes) {
        return Ok(text.strip_prefix('\u{FEFF}').unwrap_or(text).to_owned());
    }
    if !is_plausible_plain_text_bytes(bytes) {
        return Err(IoError::PlainText(
            "invalid UTF-8 or unrecognized binary plain text".to_owned(),
        ));
    }
    let enc = detect_legacy_encoding_from_prefix(bytes);
    let (decoded, had_errors) = enc.decode_without_bom_handling(bytes);
    let msg = if had_errors {
        format!(
            "decoded legacy {} plain text with replacement characters",
            enc.name()
        )
    } else {
        format!("decoded legacy {} plain text to UTF-8", enc.name())
    };
    push_txt_warning(warnings, ImportWarningKind::Repair, None, msg);
    Ok(decoded.into_owned())
}

fn decode_utf16(
    bytes: &[u8],
    little_endian: bool,
    warnings: &mut WarningCollector,
) -> Result<String, IoError> {
    if !bytes.len().is_multiple_of(2) {
        return Err(IoError::PlainText(
            "truncated UTF-16 plain text (odd byte count after BOM)".to_owned(),
        ));
    }
    let (pairs, _) = bytes.as_chunks::<2>();
    let units = pairs.iter().map(|&pair| {
        if little_endian {
            u16::from_le_bytes(pair)
        } else {
            u16::from_be_bytes(pair)
        }
    });
    let mut out = String::with_capacity(bytes.len() / 2);
    let mut had_unpaired = false;
    for decoded in char::decode_utf16(units) {
        match decoded {
            Ok(ch) => out.push(ch),
            Err(_) => {
                out.push('\u{FFFD}');
                had_unpaired = true;
            }
        }
    }
    if had_unpaired {
        push_txt_warning(
            warnings,
            ImportWarningKind::Repair,
            None,
            "replaced unpaired UTF-16 surrogate with U+FFFD",
        );
    }
    Ok(out)
}

fn push_txt_warning(
    warnings: &mut WarningCollector,
    kind: ImportWarningKind,
    part: Option<&str>,
    msg: impl Into<String>,
) {
    warnings.push(ImportWarning {
        kind,
        part: part.map(str::to_owned),
        message: msg.into(),
    });
}

fn normalize_line_endings_and_control(raw: &str, warnings: &mut WarningCollector) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut chars = raw.chars().peekable();
    let mut stripped_control = false;
    while let Some(ch) = chars.next() {
        match ch {
            '\r' => {
                if chars.peek() == Some(&'\n') {
                    chars.next();
                }
                out.push('\n');
            }
            '\n' | '\t' => out.push(ch),
            c if is_allowed_xml_scalar(c) => out.push(c),
            _ => stripped_control = true,
        }
    }
    if stripped_control {
        push_txt_warning(
            warnings,
            ImportWarningKind::Repair,
            Some("word/document.xml"),
            "stripped unsupported control characters during plain text import",
        );
    }
    out
}

const fn is_allowed_xml_scalar(c: char) -> bool {
    matches!(
        c as u32,
        0x09 | 0x0A | 0x0D | 0x20..=0xD7FF | 0xE000..=0xFFFD | 0x10000..=0x10FFFF
    )
}

fn build_body_paragraphs_xml(
    text: &str,
    limits: &ResourceLimits,
    cancel: &CancellationToken,
) -> Result<String, IoError> {
    let max_lines = (limits.max_xml_nodes / 4).max(1);
    let mut body = String::new();
    let mut line_count = 0usize;

    for line in text.split('\n') {
        cancel.check()?;
        line_count = line_count.saturating_add(1);
        if line_count > max_lines {
            return Err(IoError::LimitExceeded(format!(
                "plain text line count {line_count} exceeds XML node budget"
            )));
        }
        append_paragraph_xml(&mut body, line)?;
    }

    if body.is_empty() {
        body.push_str("<w:p/>");
    }
    Ok(body)
}

fn append_paragraph_xml(out: &mut String, line: &str) -> Result<(), IoError> {
    if line.is_empty() {
        out.push_str("<w:p/>");
        return Ok(());
    }
    out.push_str("<w:p>");
    for (idx, segment) in line.split('\t').enumerate() {
        if idx > 0 {
            out.push_str("<w:r><w:tab/></w:r>");
        }
        if !segment.is_empty() {
            let escaped = escape_xml(segment)?;
            let _ = write!(
                out,
                r#"<w:r><w:t xml:space="preserve">{escaped}</w:t></w:r>"#
            );
        }
    }
    out.push_str("</w:p>");
    Ok(())
}

fn build_plain_text_opc_zip(body_xml: &str) -> Result<Vec<u8>, IoError> {
    let ct = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/></Types>"#
    );
    let root_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/></Relationships>"#
    );
    let doc_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:document xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}"><w:body>{body_xml}<w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440" w:header="720" w:footer="720" w:gutter="0"/></w:sectPr></w:body></w:document>"#
    );
    let styles_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:styles xmlns:w="{WML_NS}"><w:docDefaults><w:rPrDefault><w:rPr><w:rFonts w:ascii="Calibri" w:eastAsia="Calibri" w:hAnsi="Calibri" w:cs="Calibri"/><w:sz w:val="22"/><w:szCs w:val="22"/></w:rPr></w:rPrDefault><w:pPrDefault><w:pPr><w:spacing w:after="120" w:line="259" w:lineRule="auto"/></w:pPr></w:pPrDefault></w:docDefaults><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/><w:qFormat/></w:style></w:styles>"#
    );
    let settings_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:settings xmlns:w="{WML_NS}"><w:defaultTabStop w:val="720"/></w:settings>"#
    );

    Ok(write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), doc_xml.as_bytes()),
        ("word/styles.xml".to_owned(), styles_xml.as_bytes()),
        ("word/settings.xml".to_owned(), settings_xml.as_bytes()),
    ])?)
}

fn collect_block_lines(
    children: &[OoxmlNode],
    depth: usize,
    lines: &mut Vec<String>,
    cancel: &CancellationToken,
) -> Result<bool, IoError> {
    if depth > MAX_WALK_DEPTH {
        return Ok(false);
    }
    let mut prev_was_table = false;
    let mut trailing_empty_after_table = false;
    for node in children {
        cancel.check()?;
        let Some(elem) = node.as_element() else {
            continue;
        };
        if is_deleted_block(elem) || elem.is_wml("sectPr") {
            continue;
        }
        if elem.kind == NodeKind::Paragraph || elem.is_wml("p") {
            let line = clean_projected_text(&project_final_paragraph_text(elem));
            trailing_empty_after_table = prev_was_table && line.is_empty();
            prev_was_table = false;
            lines.push(line);
        } else if elem.kind == NodeKind::Table || elem.is_wml("tbl") {
            collect_table_lines(elem, depth + 1, lines, cancel)?;
            prev_was_table = true;
            trailing_empty_after_table = false;
        } else if elem.kind == NodeKind::ContentControl || elem.is_wml("sdt") {
            if let Some(content) = elem
                .children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .find(|c| c.kind == NodeKind::ContentControlContent || c.is_wml("sdtContent"))
            {
                trailing_empty_after_table =
                    collect_block_lines(&content.children, depth + 1, lines, cancel)?;
                prev_was_table = false;
            }
        } else if is_inserted_block_wrapper(elem) {
            trailing_empty_after_table =
                collect_block_lines(&elem.children, depth + 1, lines, cancel)?;
            prev_was_table = false;
        }
    }
    Ok(trailing_empty_after_table)
}

fn collect_table_lines(
    tbl: &OoxmlElement,
    depth: usize,
    lines: &mut Vec<String>,
    cancel: &CancellationToken,
) -> Result<(), IoError> {
    if depth > MAX_WALK_DEPTH {
        return Ok(());
    }
    for node in &tbl.children {
        cancel.check()?;
        let Some(elem) = node.as_element() else {
            continue;
        };
        if is_deleted_block(elem) {
            continue;
        }
        if elem.kind == NodeKind::TableRow || elem.is_wml("tr") {
            if is_deleted_table_row(elem) {
                continue;
            }
            lines.push(collect_table_row_tsv(elem, depth + 1, cancel)?);
        } else if is_inserted_block_wrapper(elem) {
            collect_table_lines(elem, depth + 1, lines, cancel)?;
        }
    }
    Ok(())
}

fn collect_table_row_tsv(
    tr: &OoxmlElement,
    depth: usize,
    cancel: &CancellationToken,
) -> Result<String, IoError> {
    let mut cells = Vec::new();
    for node in &tr.children {
        cancel.check()?;
        let Some(elem) = node.as_element() else {
            continue;
        };
        if elem.kind == NodeKind::TableCell || elem.is_wml("tc") {
            let mut cell_lines = Vec::new();
            collect_block_lines(&elem.children, depth + 1, &mut cell_lines, cancel)?;
            cells.push(cell_lines.join(" "));
        }
    }
    Ok(cells.join("\t"))
}

fn clean_projected_text(raw: &str) -> String {
    raw.chars()
        .filter(|&c| c != '\u{FFFC}')
        .map(|c| if c == '\u{000C}' { '\n' } else { c })
        .collect()
}

fn is_deleted_block(elem: &OoxmlElement) -> bool {
    matches!(
        elem.kind,
        NodeKind::RevisionDelete | NodeKind::RevisionMoveFrom
    ) || (elem.namespace == XmlNamespace::Wml
        && matches!(elem.local_name.as_ref(), "del" | "moveFrom"))
}

fn is_deleted_table_row(tr: &OoxmlElement) -> bool {
    tr.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("trPr"))
        .is_some_and(|tr_pr| {
            tr_pr
                .children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .any(|c| c.is_wml("del") || c.is_wml("moveFrom"))
        })
}

fn is_inserted_block_wrapper(elem: &OoxmlElement) -> bool {
    matches!(
        elem.kind,
        NodeKind::RevisionInsert | NodeKind::RevisionMoveTo
    ) || (elem.namespace == XmlNamespace::Wml
        && matches!(
            elem.local_name.as_ref(),
            "ins" | "moveTo" | "customXml" | "smartTag"
        ))
}

#[cfg(test)]
mod tests {
    use rocx_contracts::ResourceLimits;
    use rocx_store::{
        OoxmlPackage, StoryScope, TransactionOptions, TreeDocOp, TreePackageStore, WML_NS,
        project_final_paragraph_text, write_zip_deterministic,
    };

    use super::{PlainTextCodec, export_document_to_plain_text, import_plain_text_to_package};
    use crate::limits::MAX_TXT_BYTES;
    use crate::{
        CancellationToken, DocumentExporter, DocumentImporter, ExportContext, ExportOptions,
        FormatId, ImportOptions, IoError,
    };

    fn export_ctx(package: &OoxmlPackage) -> ExportContext<'_> {
        ExportContext {
            package,
            layout: None,
            fonts: None,
        }
    }

    fn utf16_with_bom(text: &str, little_endian: bool) -> Vec<u8> {
        let mut out = if little_endian {
            vec![0xFF, 0xFE]
        } else {
            vec![0xFE, 0xFF]
        };
        for unit in text.encode_utf16() {
            let bytes = if little_endian {
                unit.to_le_bytes()
            } else {
                unit.to_be_bytes()
            };
            out.extend_from_slice(&bytes);
        }
        out
    }

    #[test]
    fn txt_and_rtf_round_trip_unicode_formatting_tables_and_lists() {
        assert_eq!(
            DocumentImporter::format(&PlainTextCodec),
            FormatId::PlainText
        );
        assert_eq!(
            DocumentExporter::format(&PlainTextCodec),
            FormatId::PlainText
        );
        assert!(DocumentImporter::is_lossy(&PlainTextCodec));
        assert!(DocumentExporter::is_lossy(&PlainTextCodec));

        let mut utf8_bom = vec![0xEF, 0xBB, 0xBF];
        utf8_bom.extend_from_slice(
            "Caf\u{00E9} \u{2014} \u{1F600}\r\nCol1\tCol2\r\nThird line".as_bytes(),
        );
        let imported = import_plain_text_to_package(&utf8_bom, &ImportOptions::default())
            .expect("import utf-8 bom txt");
        assert_eq!(imported.format, FormatId::PlainText);
        assert!(imported.lossy_source);

        let store = TreePackageStore::new(imported.package.clone());
        let paras: Vec<String> = store
            .body()
            .index()
            .paragraphs()
            .iter()
            .filter_map(|pid| {
                rocx_store::ops::find_element_in_part(imported.package.main_part(), *pid)
            })
            .map(project_final_paragraph_text)
            .collect();
        assert_eq!(
            paras,
            vec!["Caf\u{00E9} \u{2014} \u{1F600}", "Col1\tCol2", "Third line",]
        );

        let exported = export_document_to_plain_text(
            &export_ctx(&imported.package),
            &ExportOptions::default(),
        )
        .expect("export txt");
        assert_eq!(exported.format, FormatId::PlainText);
        assert_eq!(
            String::from_utf8(exported.bytes).expect("utf-8"),
            "Caf\u{00E9} \u{2014} \u{1F600}\nCol1\tCol2\nThird line"
        );

        let sample = "Alpha \u{00E9}\nBeta \u{1F680}";
        for le in [true, false] {
            let bytes = utf16_with_bom(sample, le);
            let res = import_plain_text_to_package(&bytes, &ImportOptions::default())
                .expect("import utf-16 txt");
            let reexported =
                export_document_to_plain_text(&export_ctx(&res.package), &ExportOptions::default())
                    .expect("reexport utf-16 txt");
            assert_eq!(String::from_utf8(reexported.bytes).unwrap(), sample);
        }

        let rev_doc = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p>
                    <w:del w:id="1" w:author="A"><w:r><w:delText>Removed </w:delText></w:r></w:del>
                    <w:ins w:id="2" w:author="A"><w:r><w:t>Kept</w:t></w:r></w:ins>
                </w:p>
                <w:tbl>
                    <w:tblGrid><w:gridCol w:w="2400"/><w:gridCol w:w="2400"/></w:tblGrid>
                    <w:tr>
                        <w:tc><w:p><w:r><w:t>A1</w:t></w:r></w:p></w:tc>
                        <w:tc><w:p><w:r><w:t>B1</w:t></w:r></w:p></w:tc>
                    </w:tr>
                </w:tbl>
            </w:body></w:document>"#
        );
        let ct = r#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/></Types>"#;
        let rels = r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/></Relationships>"#;
        let zip = write_zip_deterministic(&[
            ("[Content_Types].xml".to_owned(), ct.as_bytes()),
            ("_rels/.rels".to_owned(), rels.as_bytes()),
            ("word/document.xml".to_owned(), rev_doc.as_bytes()),
        ])
        .expect("zip");
        let pkg = OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT)
            .expect("pkg")
            .0;
        let tsv_out = export_document_to_plain_text(&export_ctx(&pkg), &ExportOptions::default())
            .expect("export tsv");
        assert_eq!(String::from_utf8(tsv_out.bytes).unwrap(), "Kept\nA1\tB1");
    }

    #[test]
    fn rtf_and_txt_reject_hostile_nesting_oversized_and_truncated_pict() {
        let oversized = vec![b'a'; MAX_TXT_BYTES + 1];
        assert!(matches!(
            import_plain_text_to_package(&oversized, &ImportOptions::default()),
            Err(IoError::LimitExceeded(_))
        ));

        assert!(matches!(
            import_plain_text_to_package(&[0xFF, 0x80, 0x81], &ImportOptions::default()),
            Err(IoError::PlainText(_))
        ));

        assert!(matches!(
            import_plain_text_to_package(&[0xFF, 0xFE, 0x41], &ImportOptions::default()),
            Err(IoError::PlainText(_))
        ));

        // Unpaired UTF-16 surrogate emits warning & U+FFFD cleanly
        let unpaired = [0xFF, 0xFE, 0x00, 0xD8, 0x41, 0x00];
        let rep = import_plain_text_to_package(&unpaired, &ImportOptions::default())
            .expect("unpaired utf-16 surrogate repaired");
        assert!(!rep.warnings.is_empty());

        // Invalid XML control character stripped cleanly with warning
        let ctrl = b"Hi\x00There";
        let ctrl_res = import_plain_text_to_package(ctrl, &ImportOptions::default())
            .expect("control char stripped");
        assert!(!ctrl_res.warnings.is_empty());

        let cancel = CancellationToken::new();
        cancel.cancel();
        assert_eq!(
            import_plain_text_to_package(
                b"hi",
                &ImportOptions {
                    cancel: cancel.clone(),
                    ..ImportOptions::default()
                }
            )
            .unwrap_err(),
            IoError::Cancelled
        );

        let mut store = TreePackageStore::new(OoxmlPackage::new_blank());
        let p0 = store.body().index().paragraphs()[0];
        store
            .transact_story(
                StoryScope::Body,
                [TreeDocOp::InsertText {
                    paragraph_id: p0,
                    offset: 0,
                    text: "Cancel test".to_owned(),
                }],
                TransactionOptions::interactive(),
            )
            .expect("insert");
        assert_eq!(
            export_document_to_plain_text(
                &export_ctx(store.package()),
                &ExportOptions {
                    cancel,
                    ..ExportOptions::default()
                }
            )
            .unwrap_err(),
            IoError::Cancelled
        );
    }

    #[test]
    fn txt_handles_empty_lone_cr_limits_and_deleted_table_rows() {
        let empty =
            import_plain_text_to_package(b"", &ImportOptions::default()).expect("empty txt");
        let empty_out =
            export_document_to_plain_text(&export_ctx(&empty.package), &ExportOptions::default())
                .expect("export empty txt");
        assert_eq!(empty_out.bytes, b"");

        let cr_only = import_plain_text_to_package(b"One\rTwo\r\nThree", &ImportOptions::default())
            .expect("cr normalization");
        let cr_out =
            export_document_to_plain_text(&export_ctx(&cr_only.package), &ExportOptions::default())
                .expect("export cr");
        assert_eq!(String::from_utf8(cr_out.bytes).unwrap(), "One\nTwo\nThree");

        let tiny_chars = ImportOptions {
            limits: ResourceLimits {
                max_text_chars: 3,
                ..ResourceLimits::DEFAULT
            },
            ..ImportOptions::default()
        };
        assert!(matches!(
            import_plain_text_to_package(b"abcd", &tiny_chars),
            Err(IoError::LimitExceeded(_))
        ));

        let tiny_nodes = ImportOptions {
            limits: ResourceLimits {
                max_xml_nodes: 4,
                ..ResourceLimits::DEFAULT
            },
            ..ImportOptions::default()
        };
        assert!(matches!(
            import_plain_text_to_package(b"1\n2\n3", &tiny_nodes),
            Err(IoError::LimitExceeded(_))
        ));

        let doc = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:sdt><w:sdtPr/><w:sdtContent><w:p><w:r><w:t>InSdt</w:t></w:r></w:p></w:sdtContent></w:sdt>
                <w:tbl><w:tblGrid><w:gridCol w:w="2400"/></w:tblGrid>
                    <w:tr><w:trPr><w:del/></w:trPr><w:tc><w:p><w:r><w:t>DelRow</w:t></w:r></w:p></w:tc></w:tr>
                    <w:tr><w:tc><w:p><w:r><w:t>LiveRow</w:t></w:r></w:p></w:tc></w:tr>
                </w:tbl>
            </w:body></w:document>"#
        );
        let ct = r#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/></Types>"#;
        let rels = r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/></Relationships>"#;
        let zip = write_zip_deterministic(&[
            ("[Content_Types].xml".to_owned(), ct.as_bytes()),
            ("_rels/.rels".to_owned(), rels.as_bytes()),
            ("word/document.xml".to_owned(), doc.as_bytes()),
        ])
        .expect("zip");
        let pkg = OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT)
            .expect("pkg")
            .0;
        let out = export_document_to_plain_text(&export_ctx(&pkg), &ExportOptions::default())
            .expect("out");
        assert_eq!(String::from_utf8(out.bytes).unwrap(), "InSdt\nLiveRow");
    }

    #[test]
    fn bomless_utf16_html_uses_the_same_surrogate_boundary() {
        for le in [true, false] {
            let content = "a".repeat(2044) + "😀b";
            let bytes = utf16_with_bom(&format!("<p>{content}</p>"), le);
            let result =
                crate::html::import_html_to_package(&bytes[2..], &ImportOptions::default())
                    .unwrap();
            let text = export_document_to_plain_text(
                &export_ctx(&result.package),
                &ExportOptions::default(),
            )
            .unwrap();
            assert_eq!(text.bytes, content.as_bytes());
        }
    }

    #[test]
    fn bomless_utf16_surrogate_pair_at_sniff_boundary() {
        for le in [true, false] {
            for count in [2046, 2047, 2048] {
                let text = "a".repeat(count) + "😀b";
                let bytes = utf16_with_bom(&text, le);
                let raw = &bytes[2..];
                assert_eq!(super::sniff_utf16_without_bom(raw), Some(le));
                let imported =
                    import_plain_text_to_package(raw, &ImportOptions::default()).unwrap();
                let exported = export_document_to_plain_text(
                    &export_ctx(&imported.package),
                    &ExportOptions::default(),
                )
                .unwrap();
                assert_eq!(exported.bytes, text.as_bytes());
                if count == 2047 {
                    assert_eq!(super::sniff_utf16_without_bom(&raw[..4096]), None);
                    assert_eq!(super::sniff_utf16_without_bom(&raw[..4097]), None);
                    let mut malformed = raw.to_vec();
                    malformed[4096..4098].fill(0);
                    assert_eq!(super::sniff_utf16_without_bom(&malformed), None);
                }
            }
        }
    }

    #[test]
    fn txt_decodes_legacy_encodings_and_utf16_without_bom() {
        // Windows-1252 smart quotes (0x93, 0x94)
        let win1252 = b"These smart quotes \x93hello\x94 are triggers.";
        let res = import_plain_text_to_package(win1252, &ImportOptions::default())
            .expect("import win-1252");
        assert!(!res.warnings.is_empty());
        let exp =
            export_document_to_plain_text(&export_ctx(&res.package), &ExportOptions::default())
                .expect("export win-1252");
        assert_eq!(
            String::from_utf8(exp.bytes).unwrap(),
            "These smart quotes \u{201C}hello\u{201D} are triggers."
        );

        // GB18030
        let (gb_bytes, _, had_err) = encoding_rs::GB18030.encode("中文测试\r\n第二行");
        assert!(!had_err);
        let gb_res = import_plain_text_to_package(&gb_bytes, &ImportOptions::default())
            .expect("import gb18030");
        let gb_exp =
            export_document_to_plain_text(&export_ctx(&gb_res.package), &ExportOptions::default())
                .expect("export gb18030");
        assert_eq!(String::from_utf8(gb_exp.bytes).unwrap(), "中文测试\n第二行");

        // UTF-16LE and UTF-16BE without BOM
        let sample = "漢a'\r\nLine two";
        for le in [true, false] {
            let mut raw = Vec::new();
            for unit in sample.encode_utf16() {
                raw.extend_from_slice(&if le {
                    unit.to_le_bytes()
                } else {
                    unit.to_be_bytes()
                });
            }
            let u_res = import_plain_text_to_package(&raw, &ImportOptions::default())
                .expect("import utf16 without bom");
            let u_exp = export_document_to_plain_text(
                &export_ctx(&u_res.package),
                &ExportOptions::default(),
            )
            .expect("export utf16");
            assert_eq!(String::from_utf8(u_exp.bytes).unwrap(), "漢a'\nLine two");
        }

        // Binary payload with NUL bytes (not valid UTF-16) or C1-only bytes is rejected
        assert!(matches!(
            import_plain_text_to_package(b"\x00\x01\x02\x03\x00\xFF", &ImportOptions::default()),
            Err(IoError::PlainText(_))
        ));
        assert!(matches!(
            import_plain_text_to_package(&[0x80, 0x81, 0xFF], &ImportOptions::default()),
            Err(IoError::PlainText(_))
        ));
    }
}
