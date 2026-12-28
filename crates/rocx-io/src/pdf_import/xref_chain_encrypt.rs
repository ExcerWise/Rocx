use super::{
    Arc, BTreeSet, CancellationToken, ClassicSubsection, Dict, ENCRYPT, EngineError,
    FALLBACK_CANCEL_STRIDE_BYTES, FallbackDosGuard, FromBytes, ImportOptions, ImportResult,
    ImportWarning, ImportWarningKind, IoError, LoadPdfError, MAX_CLASSIC_XREF_SCAN_BYTES,
    MAX_FAILED_FALLBACK_DICT_TOTAL_BYTES, MAX_FALLBACK_DICT_BYTES, MAX_FALLBACK_DICT_FAILURES,
    MAX_PDF_BYTES, MAX_PDF_IMAGES, MAX_PDF_PAGES, MAX_XREF_CHAIN_HOPS, Name, PAGES,
    PDF_HEADER_SEARCH_LIMIT, PREV, Pdf, ROOT, SIZE, TYPE, WRONG_PASSWORD_PROBE_A,
    WRONG_PASSWORD_PROBE_B, XREF_STM, XrefEncryptCheck, extract_pdf_pages_with_dropped_images,
    reconstruct_with_marks,
};

/// Decodes PDF `bytes` structurally into a canonical OOXML package without OCR.
///
/// # Errors
///
/// Returns [`IoError::Engine`] with `EncryptedDocumentUnsupported` for encrypted PDFs,
/// [`IoError::Cancelled`] on cancellation, [`IoError::LimitExceeded`] when any resource
/// cap is exceeded, or [`IoError::PdfImport`] / [`IoError::Store`] on invalid structures.
pub fn import_pdf_to_docx(bytes: &[u8], opts: &ImportOptions) -> Result<ImportResult, IoError> {
    opts.cancel.check()?;
    let xref_status = preflight_pdf_bytes(bytes, &opts.cancel)?;
    if matches!(xref_status, XrefEncryptCheck::Encrypted) {
        return Err(IoError::Engine(EngineError::EncryptedDocumentUnsupported));
    }

    // Always pre-guard against `hayro::fallback` / `XRef::repair` O(N^2) and 512x CPU DoS
    // before entering `hayro_syntax::Pdf::new`, except when strict preflight verified a clean
    // classic xref chain whose root catalog `hayro::root_xref` loads directly without fallback.
    if !matches!(xref_status, XrefEncryptCheck::CleanChain { .. }) {
        guard_fallback_dos(bytes, &opts.cancel)?;
    }

    let pdf_data = Arc::new(bytes.to_vec());
    let pdf = match Pdf::new(Arc::clone(&pdf_data)) {
        Ok(pdf) => pdf,
        Err(LoadPdfError::Decryption(_)) => {
            return Err(IoError::Engine(EngineError::EncryptedDocumentUnsupported));
        }
        Err(LoadPdfError::Invalid) => {
            if scan_fallback_trailers_for_encrypt(bytes, &opts.cancel)? {
                return Err(IoError::Engine(EngineError::EncryptedDocumentUnsupported));
            }
            return Err(IoError::PdfImport(
                "invalid or corrupted PDF container".to_owned(),
            ));
        }
    };

    opts.cancel.check()?;
    let clean_matches = matches!(
        xref_status,
        XrefEncryptCheck::CleanChain { root_obj, root_gen }
            if pdf.xref().root_id().obj_number == root_obj
                && pdf.xref().root_id().gen_number == root_gen
    );
    if !clean_matches {
        probe_wrong_passwords(&pdf_data, &opts.cancel)?;
    }

    opts.cancel.check()?;
    let page_count = pdf.pages().len();
    if page_count == 0 {
        return Err(IoError::PdfImport("PDF contains zero pages".to_owned()));
    }
    if page_count > MAX_PDF_PAGES {
        return Err(IoError::LimitExceeded(format!(
            "PDF page count {page_count} exceeds MAX_PDF_PAGES {MAX_PDF_PAGES}"
        )));
    }

    let (extracted_pages, dropped_images, mut marks) =
        extract_pdf_pages_with_dropped_images(&pdf, opts)?;
    opts.cancel.check()?;

    let mut structured = reconstruct_with_marks(&extracted_pages, &opts.cancel, &mut marks)?;
    if let Some(blocks) = super::tagged::read_blocks(&pdf, extracted_pages, marks, &opts.cancel) {
        super::tagged::apply_reading_order(&mut structured, blocks);
    }
    let valid_eof = has_valid_eof(bytes);
    drop(pdf);
    drop(pdf_data);
    let mut result = super::docx_builder::build_docx_from_owned_structure(structured, opts)?;
    if dropped_images > 0 && result.warnings.len() < opts.limits.max_warnings {
        result.warnings.push(ImportWarning {
            kind: ImportWarningKind::Loss,
            part: None,
            message: format!(
                "omitted {dropped_images} image(s) after reaching MAX_PDF_IMAGES ({MAX_PDF_IMAGES})"
            ),
        });
    }
    if !valid_eof && result.warnings.len() < opts.limits.max_warnings {
        result.warnings.push(ImportWarning {
            kind: ImportWarningKind::Repair,
            part: None,
            message: "repaired truncated PDF missing %%EOF trailer marker".to_owned(),
        });
    }
    Ok(result)
}

pub(super) fn probe_wrong_passwords(
    pdf_data: &Arc<Vec<u8>>,
    cancel: &CancellationToken,
) -> Result<(), IoError> {
    for password in [WRONG_PASSWORD_PROBE_A, WRONG_PASSWORD_PROBE_B] {
        cancel.check()?;
        if Pdf::new_with_password(Arc::clone(pdf_data), password).is_err() {
            return Err(IoError::Engine(EngineError::EncryptedDocumentUnsupported));
        }
    }
    Ok(())
}

pub(super) fn preflight_pdf_bytes(
    bytes: &[u8],
    cancel: &CancellationToken,
) -> Result<XrefEncryptCheck, IoError> {
    if bytes.len() > MAX_PDF_BYTES {
        return Err(IoError::LimitExceeded(format!(
            "PDF input size {} bytes exceeds MAX_PDF_BYTES {MAX_PDF_BYTES}",
            bytes.len()
        )));
    }

    let header_slice = &bytes[..bytes.len().min(PDF_HEADER_SEARCH_LIMIT)];
    let Some(header_offset) = find_subslice(header_slice, b"%PDF-") else {
        return Err(IoError::PdfImport(
            "missing %PDF- header within leading 1024 bytes".to_owned(),
        ));
    };

    let eof_valid = has_valid_eof(bytes);

    if let Some(start_pos) = find_last_startxref_offset(bytes) {
        let checked = check_xref_chain_for_encrypt(bytes, start_pos, header_offset, cancel)?;
        if matches!(checked, XrefEncryptCheck::Encrypted) {
            return Ok(XrefEncryptCheck::Encrypted);
        }
        if eof_valid {
            return Ok(checked);
        }
    }

    Ok(XrefEncryptCheck::Unverified)
}

pub(super) fn has_valid_eof(bytes: &[u8]) -> bool {
    let Some(last_eof) = rfind_subslice(bytes, b"%%EOF") else {
        return false;
    };
    !rfind_subslice(bytes, b"startxref").is_some_and(|last_startxref| last_startxref > last_eof)
}

pub(super) fn push_xref_candidate(queue: &mut Vec<usize>, pos: usize, header_offset: usize) {
    queue.push(pos);
    if header_offset > 0 {
        queue.push(pos.saturating_add(header_offset));
    }
}

pub(super) fn check_xref_chain_for_encrypt(
    bytes: &[u8],
    first_pos: usize,
    header_offset: usize,
    cancel: &CancellationToken,
) -> Result<XrefEncryptCheck, IoError> {
    let mut visited = BTreeSet::new();
    let mut queue = Vec::new();
    push_xref_candidate(&mut queue, first_pos, header_offset);

    let mut clean_hops = 0_usize;
    let mut broken_hop = false;
    let mut strict_tables: Vec<Vec<ClassicSubsection<'_>>> = Vec::new();
    let mut primary_root: Option<(u32, i32)> = None;

    while let Some(pos) = queue.pop() {
        cancel.check()?;
        if visited.len() >= MAX_XREF_CHAIN_HOPS {
            broken_hop = true;
            continue;
        }
        if !visited.insert(pos) {
            broken_hop = true;
            continue;
        }
        let Some(slice) = bytes.get(pos..) else {
            broken_hop = true;
            continue;
        };
        let trimmed = skip_pdf_ws_and_comments(slice);
        let is_primary = pos == first_pos && header_offset == 0;

        if let Some(after_id) = skip_object_id_prefix(trimmed) {
            broken_hop = true;
            if let Some(dict) = parse_xref_stream_dict_after_id(after_id) {
                if dict.contains_key(ENCRYPT) {
                    return Ok(XrefEncryptCheck::Encrypted);
                }
                if let Some(prev) = dict.get::<i32>(PREV)
                    && let Ok(prev_pos) = usize::try_from(prev)
                {
                    push_xref_candidate(&mut queue, prev_pos, header_offset);
                }
            }
            continue;
        }

        let Some((subsections, dict)) = parse_strict_classic_xref_hop(trimmed) else {
            broken_hop = true;
            if let Some(dict) = parse_classic_trailer_bounded(trimmed) {
                if dict.contains_key(ENCRYPT) {
                    return Ok(XrefEncryptCheck::Encrypted);
                }
                queue_trailer_refs(&dict, &mut queue, header_offset, &mut broken_hop);
            }
            continue;
        };

        if dict.contains_key(ENCRYPT) {
            return Ok(XrefEncryptCheck::Encrypted);
        }
        clean_hops = clean_hops.saturating_add(1);
        if is_primary {
            if dict.contains_key(SIZE)
                && let Some(root_ref) = dict.get_ref(ROOT)
            {
                primary_root = Some((root_ref.obj_number, root_ref.gen_number));
            } else {
                broken_hop = true;
            }
        }
        strict_tables.push(subsections);
        queue_trailer_refs(&dict, &mut queue, header_offset, &mut broken_hop);
    }

    if header_offset == 0
        && !broken_hop
        && clean_hops > 0
        && let Some((root_obj, root_gen)) = primary_root
        && verify_classic_catalog_in_tables(bytes, &strict_tables, root_obj, root_gen)
    {
        return Ok(XrefEncryptCheck::CleanChain { root_obj, root_gen });
    }

    Ok(XrefEncryptCheck::Unverified)
}

pub(super) fn queue_trailer_refs(
    dict: &Dict<'_>,
    queue: &mut Vec<usize>,
    header_offset: usize,
    broken_hop: &mut bool,
) {
    if dict.contains_key(PREV) {
        if let Some(prev) = dict.get::<i32>(PREV)
            && let Ok(prev_pos) = usize::try_from(prev)
        {
            push_xref_candidate(queue, prev_pos, header_offset);
        } else {
            *broken_hop = true;
        }
    }
    if dict.contains_key(XREF_STM) {
        *broken_hop = true;
        if let Some(stm) = dict.get::<i32>(XREF_STM)
            && let Ok(stm_pos) = usize::try_from(stm)
        {
            push_xref_candidate(queue, stm_pos, header_offset);
        }
    }
}

pub(super) fn parse_strict_classic_xref_hop(
    slice: &[u8],
) -> Option<(Vec<ClassicSubsection<'_>>, Dict<'_>)> {
    let mut rem = slice.strip_prefix(b"xref")?;
    rem = skip_pdf_ws_only(rem);
    let mut subsections = Vec::new();

    while rem.first().is_some_and(u8::is_ascii_digit) {
        let (start, after_start) = parse_ws_delimited_u32(rem)?;
        let after_ws1 = skip_pdf_ws_only(after_start);
        let (count, after_count) = parse_ws_delimited_u32(after_ws1)?;
        let _ = start.checked_add(count)?;
        let after_ws2 = skip_pdf_ws_only(after_count);
        let table_bytes = usize::try_from(count).ok()?.checked_mul(20)?;
        if table_bytes > after_ws2.len() {
            return None;
        }
        let entries = &after_ws2[..table_bytes];
        for chunk in entries.as_chunks::<20>().0 {
            if !is_valid_20byte_xref_entry(chunk) {
                return None;
            }
        }
        subsections.push(ClassicSubsection {
            start,
            count,
            entries,
        });
        rem = skip_pdf_ws_only(&after_ws2[table_bytes..]);
    }

    let after_trailer = rem.strip_prefix(b"trailer")?;
    let after_ws = skip_pdf_ws_only(after_trailer);
    if !after_ws.starts_with(b"<<") {
        return None;
    }
    let dict = Dict::from_bytes(after_ws)?;
    Some((subsections, dict))
}

pub(super) fn parse_ws_delimited_u32(slice: &[u8]) -> Option<(u32, &[u8])> {
    let digits_len = slice.iter().take_while(|b| b.is_ascii_digit()).count();
    if digits_len == 0 {
        return None;
    }
    let next = slice.get(digits_len).copied()?;
    if !is_pdf_ws_byte(next) {
        return None;
    }
    let val = std::str::from_utf8(&slice[..digits_len])
        .ok()?
        .parse::<u32>()
        .ok()?;
    Some((val, &slice[digits_len..]))
}

pub(super) fn is_valid_20byte_xref_entry(chunk: &[u8; 20]) -> bool {
    if chunk[10] != b' ' || chunk[16] != b' ' {
        return false;
    }
    if !matches!(chunk[17], b'n' | b'f') {
        return false;
    }
    if !matches!(
        (chunk[18], chunk[19]),
        (b' ', b'\n') | (b' ', b'\r') | (b'\r', b'\n')
    ) {
        return false;
    }
    let off_ok = std::str::from_utf8(&chunk[..10])
        .ok()
        .is_some_and(|s| s.bytes().all(|b| b.is_ascii_digit()) && s.parse::<u32>().is_ok());
    let gen_ok = std::str::from_utf8(&chunk[11..16])
        .ok()
        .is_some_and(|s| s.bytes().all(|b| b.is_ascii_digit()) && s.parse::<i32>().is_ok());
    off_ok && gen_ok
}

pub(super) fn verify_classic_catalog_in_tables(
    bytes: &[u8],
    tables: &[Vec<ClassicSubsection<'_>>],
    root_obj: u32,
    root_gen: i32,
) -> bool {
    // `tables` was collected newest -> oldest; the newest `n` entry wins in hayro's xref map.
    for subsections in tables {
        for sub in subsections.iter().rev() {
            let Some(end) = sub.start.checked_add(sub.count) else {
                return false;
            };
            if root_obj < sub.start || root_obj >= end {
                continue;
            }
            let rel_idx = (root_obj - sub.start) as usize;
            let chunk = &sub.entries[rel_idx * 20..(rel_idx + 1) * 20];
            if chunk[17] != b'n' {
                continue;
            }
            let Ok(off) = std::str::from_utf8(&chunk[..10])
                .unwrap_or("")
                .parse::<usize>()
            else {
                return false;
            };
            let Ok(gen_n) = std::str::from_utf8(&chunk[11..16])
                .unwrap_or("")
                .parse::<i32>()
            else {
                return false;
            };
            return gen_n == root_gen && catalog_dict_at_offset(bytes, off, root_obj, root_gen);
        }
    }
    false
}

pub(super) fn catalog_dict_at_offset(
    bytes: &[u8],
    off: usize,
    root_obj: u32,
    root_gen: i32,
) -> bool {
    let Some(slice) = bytes.get(off..) else {
        return false;
    };
    let prefix = format!("{root_obj} {root_gen} obj");
    let Some(after_prefix) = slice.strip_prefix(prefix.as_bytes()) else {
        return false;
    };
    let after = skip_pdf_ws_and_comments(after_prefix);
    after.starts_with(b"<<")
        && Dict::from_bytes(after).is_some_and(|dict| dict.get_ref(PAGES).is_some())
}

pub(super) fn skip_pdf_ws_only(mut slice: &[u8]) -> &[u8] {
    while let Some(&b) = slice.first() {
        if is_pdf_ws_byte(b) {
            slice = &slice[1..];
        } else {
            break;
        }
    }
    slice
}

pub(super) fn parse_classic_trailer_bounded(slice: &[u8]) -> Option<Dict<'_>> {
    let window = &slice[..slice.len().min(MAX_CLASSIC_XREF_SCAN_BYTES)];
    let mut pos = 0_usize;
    while let Some(rel) = find_subslice(&window[pos..], b"trailer") {
        let kw_pos = pos + rel;
        let preceded_ok = kw_pos == 0 || is_pdf_delim_or_ws(window[kw_pos - 1]);
        let after = skip_pdf_ws_and_comments(&window[kw_pos + 7..]);
        if preceded_ok && after.starts_with(b"<<") {
            return Dict::from_bytes(after);
        }
        pos = kw_pos + 7;
    }
    None
}

pub(super) fn skip_object_id_prefix(slice: &[u8]) -> Option<&[u8]> {
    let obj_digits = slice.iter().take_while(|b| b.is_ascii_digit()).count();
    if obj_digits == 0 {
        return None;
    }
    let obj_str = std::str::from_utf8(&slice[..obj_digits]).ok()?;
    let _ = obj_str.parse::<u32>().ok()?;
    let after_obj = skip_pdf_ws_and_comments(&slice[obj_digits..]);
    let sign = usize::from(after_obj.first().is_some_and(|&b| b == b'+' || b == b'-'));
    let gen_digits = after_obj[sign..]
        .iter()
        .take_while(|b| b.is_ascii_digit())
        .count();
    if gen_digits == 0 {
        return None;
    }
    let gen_str = std::str::from_utf8(&after_obj[..sign + gen_digits]).ok()?;
    let _ = gen_str.parse::<i32>().ok()?;
    let after_gen = skip_pdf_ws_and_comments(&after_obj[sign + gen_digits..]);
    after_gen.strip_prefix(b"obj")
}

pub(super) fn parse_xref_stream_dict_after_id(after_id: &[u8]) -> Option<Dict<'_>> {
    let after = skip_pdf_ws_and_comments(after_id);
    if !after.starts_with(b"<<") {
        return None;
    }
    let dict = Dict::from_bytes(after)?;
    (dict.get::<Name<'_>>(TYPE).as_deref() == Some(b"XRef")).then_some(dict)
}

pub(super) const fn is_comment_break(b: u8) -> bool {
    matches!(b, b'\n' | b'\r')
}

pub(super) const fn decode_ascii_hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

pub(super) fn is_pdf_objstm_name(slice: &[u8]) -> bool {
    if slice.first().copied() != Some(b'/') {
        return false;
    }
    let mut decoded = [0_u8; 6];
    let mut out_len = 0_usize;
    let mut idx = 1_usize;
    while idx < slice.len() {
        let b = slice[idx];
        if is_pdf_delim_or_ws(b) {
            break;
        }
        let ch = if b == b'#'
            && idx + 2 < slice.len()
            && let (Some(hi), Some(lo)) = (
                decode_ascii_hex_nibble(slice[idx + 1]),
                decode_ascii_hex_nibble(slice[idx + 2]),
            ) {
            idx += 3;
            (hi << 4) | lo
        } else {
            idx += 1;
            b
        };
        if out_len >= decoded.len() {
            return false;
        }
        decoded[out_len] = ch;
        out_len += 1;
    }
    out_len == decoded.len() && &decoded == b"ObjStm"
}

pub(super) fn guard_fallback_dos(bytes: &[u8], cancel: &CancellationToken) -> Result<(), IoError> {
    FallbackDosGuard::new(bytes, cancel).run()
}

pub(super) fn is_encrypted_trailer_or_xref_dict(dict: &Dict<'_>) -> bool {
    dict.contains_key(ENCRYPT)
        && (dict.contains_key(ROOT) || dict.get::<Name<'_>>(TYPE).as_deref() == Some(b"XRef"))
}

pub(super) fn scan_fallback_trailers_for_encrypt(
    bytes: &[u8],
    cancel: &CancellationToken,
) -> Result<bool, IoError> {
    let mut pos = 0_usize;
    let mut next_cancel_check = 0_usize;
    let mut next_hint = find_next_encrypt_hint(bytes, 0, cancel, &mut next_cancel_check)?;
    let mut next_close = find_next_dict_close(bytes, 0, cancel, &mut next_cancel_check)?;
    let mut failed_dicts = 0_usize;
    let mut failed_dict_bytes = 0_usize;

    while pos < bytes.len() {
        let Some(kw_end) = find_next_trailer_or_obj(bytes, pos, cancel, &mut next_cancel_check)?
        else {
            break;
        };

        let after = skip_pdf_ws_and_comments(&bytes[kw_end..]);
        let dict_start = bytes.len() - after.len();
        pos = dict_start.max(kw_end);

        if !after.starts_with(b"<<") {
            continue;
        }

        let end = bytes
            .len()
            .min(dict_start.saturating_add(MAX_FALLBACK_DICT_BYTES));

        if let Some(h) = next_hint
            && h < dict_start
        {
            next_hint = find_next_encrypt_hint(bytes, dict_start, cancel, &mut next_cancel_check)?;
        }
        if let Some(c) = next_close
            && c < dict_start
        {
            next_close = find_next_dict_close(bytes, dict_start, cancel, &mut next_cancel_check)?;
        }

        let has_hint_in_window = next_hint.is_some_and(|h| h < end);
        let has_close_in_window = next_close.is_some_and(|c| c < end);
        if !has_hint_in_window || !has_close_in_window {
            pos = dict_start + 2;
            continue;
        }

        cancel.check()?;
        if let Some(dict) = Dict::from_bytes(&bytes[dict_start..end]) {
            if is_encrypted_trailer_or_xref_dict(&dict) {
                return Ok(true);
            }
            pos = dict_start.saturating_add(dict.data().len().max(2));
        } else {
            failed_dicts = failed_dicts.saturating_add(1);
            failed_dict_bytes = failed_dict_bytes.saturating_add(end - dict_start);
            if failed_dicts >= MAX_FALLBACK_DICT_FAILURES
                || failed_dict_bytes > MAX_FAILED_FALLBACK_DICT_TOTAL_BYTES
            {
                return Err(IoError::LimitExceeded(
                    "PDF fallback trailer scan exceeded malformed dictionary budget".to_owned(),
                ));
            }
            let after_open = skip_pdf_ws_and_comments(&bytes[dict_start + 2..]);
            let after_open_pos = bytes.len() - after_open.len();
            pos = after_open_pos.max(dict_start + 2);
        }
    }

    Ok(false)
}

pub(super) fn find_next_trailer_or_obj(
    bytes: &[u8],
    start: usize,
    cancel: &CancellationToken,
    next_cancel_check: &mut usize,
) -> Result<Option<usize>, IoError> {
    let mut i = start;
    while i < bytes.len() {
        if i >= *next_cancel_check {
            cancel.check()?;
            *next_cancel_check = i.saturating_add(FALLBACK_CANCEL_STRIDE_BYTES);
        }
        match bytes[i] {
            b't' if bytes[i..].starts_with(b"trailer")
                && (i == 0 || is_pdf_delim_or_ws(bytes[i - 1])) =>
            {
                return Ok(Some(i + 7));
            }
            b'o' if bytes[i..].starts_with(b"obj")
                && preceded_by_indirect_obj_header(&bytes[..i]) =>
            {
                return Ok(Some(i + 3));
            }
            _ => {
                i += 1;
            }
        }
    }
    Ok(None)
}

pub(super) fn preceded_by_indirect_obj_header(prefix: &[u8]) -> bool {
    let mut idx = prefix.len();
    let ws1_end = idx;
    while idx > 0 && is_pdf_ws_byte(prefix[idx - 1]) {
        idx -= 1;
    }
    if idx == ws1_end {
        return false;
    }
    let gen_end = idx;
    while idx > 0 && prefix[idx - 1].is_ascii_digit() {
        idx -= 1;
    }
    if idx == gen_end || gen_end - idx > 16 {
        return false;
    }
    let ws2_end = idx;
    while idx > 0 && is_pdf_ws_byte(prefix[idx - 1]) {
        idx -= 1;
    }
    if idx == ws2_end {
        return false;
    }
    let obj_end = idx;
    while idx > 0 && prefix[idx - 1].is_ascii_digit() {
        idx -= 1;
    }
    if idx == obj_end || obj_end - idx > 16 {
        return false;
    }
    idx == 0 || is_pdf_delim_or_ws(prefix[idx - 1])
}

pub(super) const fn is_pdf_ws_byte(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\r' | b'\n' | b'\x0C' | 0)
}

pub(super) const fn is_pdf_regular_char(b: u8) -> bool {
    !is_pdf_delim_or_ws(b)
}

pub(super) fn find_next_encrypt_hint(
    bytes: &[u8],
    start: usize,
    cancel: &CancellationToken,
    next_cancel_check: &mut usize,
) -> Result<Option<usize>, IoError> {
    let mut i = start;
    while i < bytes.len() {
        if i >= *next_cancel_check {
            cancel.check()?;
            *next_cancel_check = i.saturating_add(FALLBACK_CANCEL_STRIDE_BYTES);
        }
        if bytes[i] == b'#' {
            return Ok(Some(i));
        }
        if bytes[i] == b'E' && bytes[i..].starts_with(b"Encrypt") {
            return Ok(Some(i));
        }
        i += 1;
    }
    Ok(None)
}

pub(super) fn find_next_dict_close(
    bytes: &[u8],
    start: usize,
    cancel: &CancellationToken,
    next_cancel_check: &mut usize,
) -> Result<Option<usize>, IoError> {
    let mut i = start;
    while i + 1 < bytes.len() {
        if i >= *next_cancel_check {
            cancel.check()?;
            *next_cancel_check = i.saturating_add(FALLBACK_CANCEL_STRIDE_BYTES);
        }
        if bytes[i] == b'>' && bytes[i + 1] == b'>' {
            return Ok(Some(i));
        }
        i += 1;
    }
    Ok(None)
}

pub(super) fn find_last_startxref_offset(bytes: &[u8]) -> Option<usize> {
    let pos = rfind_subslice(bytes, b"startxref")?;
    let tail = skip_pdf_ws_and_comments(&bytes[pos + 9..]);
    let digits_len = tail.iter().take_while(|b| b.is_ascii_digit()).count();
    if digits_len == 0 {
        return None;
    }
    if tail
        .get(digits_len)
        .is_some_and(|&b| is_pdf_regular_char(b))
    {
        return None;
    }
    let val = std::str::from_utf8(&tail[..digits_len])
        .ok()?
        .parse::<i32>()
        .ok()?;
    usize::try_from(val).ok()
}

pub(super) fn skip_pdf_ws_and_comments(mut slice: &[u8]) -> &[u8] {
    loop {
        while let Some(&b) = slice.first() {
            if is_pdf_ws_byte(b) {
                slice = &slice[1..];
            } else {
                break;
            }
        }
        if slice.first() == Some(&b'%') {
            if let Some(eol) = slice.iter().position(|&b| b == b'\n' || b == b'\r') {
                slice = &slice[eol..];
            } else {
                return &[];
            }
        } else {
            return slice;
        }
    }
}

pub(super) const fn is_pdf_delim_or_ws(b: u8) -> bool {
    matches!(
        b,
        b' ' | b'\t'
            | b'\r'
            | b'\n'
            | b'\x0C'
            | 0
            | b'('
            | b')'
            | b'<'
            | b'>'
            | b'['
            | b']'
            | b'{'
            | b'}'
            | b'/'
            | b'%'
    )
}

pub(super) use crate::shared::{find_subslice, rfind_subslice};
