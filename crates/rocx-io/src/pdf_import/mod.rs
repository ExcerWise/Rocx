//! Pure-Rust structural PDF importer backed by `hayro-syntax` and `hayro-interpret` (no OCR).

pub mod collector;
pub mod docx_builder;
pub mod structure;
pub mod tables;
pub mod text_decode;

use std::collections::{BTreeSet, VecDeque};
use std::sync::Arc;

use hayro_syntax::object::dict::keys::{ENCRYPT, PAGES, PREV, ROOT, SIZE, TYPE, XREF_STM};
use hayro_syntax::object::{Dict, FromBytes, Name};
use hayro_syntax::{LoadPdfError, Pdf};
use rocx_contracts::{EngineError, ImportWarning, ImportWarningKind};

use crate::limits::{MAX_PDF_BYTES, MAX_PDF_IMAGES, MAX_PDF_PAGES};
use crate::pdf_import::collector::extract_pdf_pages_with_dropped_images;
use crate::pdf_import::docx_builder::build_docx_from_structure;
use crate::pdf_import::structure::reconstruct_document;
use crate::{CancellationToken, DocumentImporter, FormatId, ImportOptions, ImportResult, IoError};

const PDF_HEADER_SEARCH_LIMIT: usize = 1024;
const MAX_XREF_CHAIN_HOPS: usize = 256;
const MAX_CLASSIC_XREF_SCAN_BYTES: usize = 1_048_576;
const MAX_FALLBACK_DICT_BYTES: usize = 1_048_576;
const MAX_FALLBACK_DICT_FAILURES: usize = 512;
const MAX_FAILED_FALLBACK_DICT_TOTAL_BYTES: usize = 32 * 1024 * 1024;
const FALLBACK_CANCEL_STRIDE_BYTES: usize = 16_384;
const MAX_HAYRO_OBJECT_NESTING: usize = 512;
const MAX_FALLBACK_PROBE_BYTES: usize = 240 * 1024 * 1024;
const MAX_FALLBACK_NESTED_OBJ_PROBE_BYTES: usize = 64 * 1024 * 1024;
const MAX_FALLBACK_NEST_STEPS: usize = 32_000_000;
const MIN_FALLBACK_LITERAL_WORK_BYTES: usize = 32 * 1024 * 1024;
const MAX_FALLBACK_LITERAL_WORK_BYTES: usize = 256 * 1024 * 1024;
const MAX_ACTIVE_LITERAL_TRIGGERS: usize = 8_192;
const WRONG_PASSWORD_PROBE_A: &str = "__rust_docx_probe_wrong_password_a_8a3f__";
const WRONG_PASSWORD_PROBE_B: &str = "__rust_docx_probe_wrong_password_b_c719__";

/// Built-in pure-Rust structural PDF importer (text, headings, images; no OCR).
#[derive(Debug, Clone, Copy, Default)]
pub struct PdfImporter;

impl DocumentImporter for PdfImporter {
    fn format(&self) -> FormatId {
        FormatId::Pdf
    }

    fn is_lossy(&self) -> bool {
        true
    }

    fn import(&self, bytes: &[u8], opts: &ImportOptions) -> Result<ImportResult, IoError> {
        import_pdf_to_docx(bytes, opts)
    }
}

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
    // before entering `hayro_syntax::Pdf::new`.
    guard_fallback_dos(bytes, &opts.cancel)?;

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

    let (extracted_pages, dropped_images) = extract_pdf_pages_with_dropped_images(&pdf, opts)?;
    opts.cancel.check()?;

    let structured = reconstruct_document(&extracted_pages, &opts.cancel)?;
    let mut result = build_docx_from_structure(&structured, opts)?;
    if dropped_images > 0 && result.warnings.len() < opts.limits.max_warnings {
        result.warnings.push(ImportWarning {
            kind: ImportWarningKind::Loss,
            part: None,
            message: format!(
                "omitted {dropped_images} image(s) after reaching MAX_PDF_IMAGES ({MAX_PDF_IMAGES})"
            ),
        });
    }
    if !has_valid_eof(bytes) && result.warnings.len() < opts.limits.max_warnings {
        result.warnings.push(ImportWarning {
            kind: ImportWarningKind::Repair,
            part: None,
            message: "repaired truncated PDF missing %%EOF trailer marker".to_owned(),
        });
    }
    Ok(result)
}

fn probe_wrong_passwords(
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum XrefEncryptCheck {
    Encrypted,
    CleanChain { root_obj: u32, root_gen: i32 },
    Unverified,
}

fn preflight_pdf_bytes(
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

fn has_valid_eof(bytes: &[u8]) -> bool {
    let Some(last_eof) = rfind_subslice(bytes, b"%%EOF") else {
        return false;
    };
    !rfind_subslice(bytes, b"startxref").is_some_and(|last_startxref| last_startxref > last_eof)
}

fn push_xref_candidate(queue: &mut Vec<usize>, pos: usize, header_offset: usize) {
    queue.push(pos);
    if header_offset > 0 {
        queue.push(pos.saturating_add(header_offset));
    }
}

#[derive(Debug, Clone, Copy)]
struct ClassicSubsection<'a> {
    start: u32,
    count: u32,
    entries: &'a [u8],
}

fn check_xref_chain_for_encrypt(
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

fn queue_trailer_refs(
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

fn parse_strict_classic_xref_hop(slice: &[u8]) -> Option<(Vec<ClassicSubsection<'_>>, Dict<'_>)> {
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

fn parse_ws_delimited_u32(slice: &[u8]) -> Option<(u32, &[u8])> {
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

fn is_valid_20byte_xref_entry(chunk: &[u8; 20]) -> bool {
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

fn verify_classic_catalog_in_tables(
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

fn catalog_dict_at_offset(bytes: &[u8], off: usize, root_obj: u32, root_gen: i32) -> bool {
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

fn skip_pdf_ws_only(mut slice: &[u8]) -> &[u8] {
    while let Some(&b) = slice.first() {
        if is_pdf_ws_byte(b) {
            slice = &slice[1..];
        } else {
            break;
        }
    }
    slice
}

fn parse_classic_trailer_bounded(slice: &[u8]) -> Option<Dict<'_>> {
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

fn skip_object_id_prefix(slice: &[u8]) -> Option<&[u8]> {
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

fn parse_xref_stream_dict_after_id(after_id: &[u8]) -> Option<Dict<'_>> {
    let after = skip_pdf_ws_and_comments(after_id);
    if !after.starts_with(b"<<") {
        return None;
    }
    let dict = Dict::from_bytes(after)?;
    (dict.get::<Name<'_>>(TYPE).as_deref() == Some(b"XRef")).then_some(dict)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ContainerKind {
    Dict,
    Array,
}

#[derive(Debug, Clone, Copy)]
struct ContainerFrame {
    kind: ContainerKind,
    start_pos: usize,
    lit_bytes: usize,
    saw_objstm: bool,
    from_obj_header: bool,
}

#[derive(Debug, Clone, Copy)]
struct LitTrigger {
    start_pos: usize,
    entry_depth: usize,
    in_container: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct NumTokenState {
    leading_minus: bool,
    saw_dot: bool,
    saw_digits: bool,
    saw_nonzero_int: bool,
    saw_trailing_minus: bool,
}

impl NumTokenState {
    fn start(b: u8) -> Option<Self> {
        match b {
            b'0' => Some(Self {
                leading_minus: false,
                saw_dot: false,
                saw_digits: true,
                saw_nonzero_int: false,
                saw_trailing_minus: false,
            }),
            b'1'..=b'9' => Some(Self {
                leading_minus: false,
                saw_dot: false,
                saw_digits: true,
                saw_nonzero_int: true,
                saw_trailing_minus: false,
            }),
            b'.' => Some(Self {
                leading_minus: false,
                saw_dot: true,
                saw_digits: false,
                saw_nonzero_int: false,
                saw_trailing_minus: false,
            }),
            b'-' => Some(Self {
                leading_minus: true,
                saw_dot: false,
                saw_digits: false,
                saw_nonzero_int: false,
                saw_trailing_minus: false,
            }),
            b'+' => Some(Self {
                leading_minus: false,
                saw_dot: false,
                saw_digits: false,
                saw_nonzero_int: false,
                saw_trailing_minus: false,
            }),
            _ => None,
        }
    }

    fn push_byte(self, b: u8) -> Option<Self> {
        match b {
            b'0'..=b'9' => {
                let nonzero_int = self.saw_nonzero_int
                    || (!self.saw_dot && !self.saw_trailing_minus && b != b'0');
                Some(Self {
                    saw_digits: true,
                    saw_nonzero_int: nonzero_int,
                    ..self
                })
            }
            b'.' if !self.saw_dot && !self.saw_trailing_minus => Some(Self {
                saw_dot: true,
                ..self
            }),
            b'-' if self.saw_digits => Some(Self {
                saw_trailing_minus: true,
                ..self
            }),
            _ => None,
        }
    }

    const fn is_complete(self) -> bool {
        self.saw_digits || self.leading_minus || self.saw_dot
    }

    const fn can_be_obj(self) -> bool {
        self.is_complete() && !(self.leading_minus && self.saw_nonzero_int)
    }

    const fn allows_immediate_obj_tag(self) -> bool {
        !self.saw_digits && (self.leading_minus || self.saw_dot)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ObjHeaderStage {
    None,
    InObjDigits(NumTokenState),
    AfterObjSpace,
    InGenDigits(NumTokenState),
    AfterGenSpace { can_shift: bool },
}

struct FallbackDosGuard<'a> {
    bytes: &'a [u8],
    cancel: &'a CancellationToken,
    lit_limit: usize,
    next_cancel: usize,
    open_containers: VecDeque<ContainerFrame>,
    active_obj_frames: usize,
    in_lit_containers: VecDeque<ContainerFrame>,
    active_lit_obj_frames: usize,
    lit_triggers: Vec<LitTrigger>,
    active_objstm_starts: Vec<usize>,
    pending_objstm_dict_end: Option<usize>,
    paren_depth: usize,
    escaped: bool,
    lit_from_string_trigger: bool,
    lit_entered_container: bool,
    lit_saw_ws: bool,
    in_comment: bool,
    comment_line_armed: bool,
    comment_obj_stage: ObjHeaderStage,
    comment_pending_obj: bool,
    lit_comment: bool,
    lit_comment_armed: bool,
    lit_comment_obj_stage: ObjHeaderStage,
    lit_comment_pending_obj: bool,
    comment_lit_triggers: usize,
    lit_comment_lit_triggers: usize,
    container_comment_triggers: Vec<usize>,
    top_comment_triggers: Vec<usize>,
    lit_comment_triggers: Vec<usize>,
    comment_run_active: bool,
    comment_run_start: usize,
    comment_run_triggers: usize,
    comment_run_offset_sum: usize,
    obj_stage: ObjHeaderStage,
    pending_obj: bool,
    inner_trigger_armed: bool,
    probe_bytes: usize,
    nested_obj_probe_bytes: usize,
    nest_steps: usize,
    literal_work_bytes: usize,
}

impl<'a> FallbackDosGuard<'a> {
    fn new(bytes: &'a [u8], cancel: &'a CancellationToken) -> Self {
        let lit_limit = bytes.len().saturating_mul(2).clamp(
            MIN_FALLBACK_LITERAL_WORK_BYTES,
            MAX_FALLBACK_LITERAL_WORK_BYTES,
        );
        Self {
            bytes,
            cancel,
            lit_limit,
            next_cancel: 0,
            open_containers: VecDeque::new(),
            active_obj_frames: 0,
            in_lit_containers: VecDeque::new(),
            active_lit_obj_frames: 0,
            lit_triggers: Vec::new(),
            active_objstm_starts: Vec::new(),
            pending_objstm_dict_end: None,
            paren_depth: 0,
            escaped: false,
            lit_from_string_trigger: false,
            lit_entered_container: false,
            lit_saw_ws: false,
            in_comment: false,
            comment_line_armed: false,
            comment_obj_stage: ObjHeaderStage::None,
            comment_pending_obj: false,
            lit_comment: false,
            lit_comment_armed: false,
            lit_comment_obj_stage: ObjHeaderStage::None,
            lit_comment_pending_obj: false,
            comment_lit_triggers: 0,
            lit_comment_lit_triggers: 0,
            container_comment_triggers: Vec::new(),
            top_comment_triggers: Vec::new(),
            lit_comment_triggers: Vec::new(),
            comment_run_active: false,
            comment_run_start: 0,
            comment_run_triggers: 0,
            comment_run_offset_sum: 0,
            obj_stage: ObjHeaderStage::None,
            pending_obj: false,
            inner_trigger_armed: false,
            probe_bytes: 0,
            nested_obj_probe_bytes: 0,
            nest_steps: 0,
            literal_work_bytes: 0,
        }
    }

    fn run(mut self) -> Result<(), IoError> {
        let mut i = 0_usize;
        while i < self.bytes.len() {
            if i >= self.next_cancel {
                self.cancel.check()?;
                self.next_cancel = i.saturating_add(FALLBACK_CANCEL_STRIDE_BYTES);
            }
            let step = if self.paren_depth > 0 {
                self.step_in_literal(i)?
            } else if self.in_comment {
                self.step_in_comment(i)?
            } else {
                self.step_normal(i)?
            };
            i = i.saturating_add(step.max(1));
        }
        self.finish()
    }

    fn step_in_literal(&mut self, i: usize) -> Result<usize, IoError> {
        let b = self.bytes[i];
        if is_comment_break(b) {
            self.reset_lit_comment();
        }
        if !self.lit_comment && is_pdf_ws_byte(b) {
            self.lit_saw_ws = true;
        }
        if self.escaped {
            self.escaped = false;
            if self.lit_comment {
                return Ok(1);
            }
            return self.track_trigger_tokens_in_literal(i, b);
        }
        match b {
            b'\\' => {
                self.escaped = true;
                if !self.lit_comment {
                    self.obj_stage = ObjHeaderStage::None;
                    self.pending_obj = false;
                    self.pending_objstm_dict_end = None;
                }
                Ok(1)
            }
            b'(' => self.handle_open_paren_in_literal(i),
            b')' => {
                let was_lit_comment = self.lit_comment;
                self.close_literal_paren(i)?;
                if !was_lit_comment {
                    self.obj_stage = ObjHeaderStage::None;
                    self.pending_obj = false;
                    self.pending_objstm_dict_end = None;
                }
                Ok(1)
            }
            _ if self.lit_comment => self.step_in_lit_comment(i, b),
            b'%' => {
                Self::advance_obj_stage_on(
                    &mut self.obj_stage,
                    &mut self.pending_obj,
                    self.bytes,
                    i,
                    b,
                    true,
                );
                self.lit_comment = true;
                self.lit_comment_armed = false;
                self.lit_comment_obj_stage = ObjHeaderStage::None;
                self.lit_comment_pending_obj = false;
                Ok(1)
            }
            _ => self.track_trigger_tokens_in_literal(i, b),
        }
    }

    fn reset_lit_comment(&mut self) {
        self.lit_comment = false;
        self.lit_comment_armed = false;
        self.lit_comment_obj_stage = ObjHeaderStage::None;
        self.lit_comment_pending_obj = false;
    }

    fn handle_open_paren_in_literal(&mut self, i: usize) -> Result<usize, IoError> {
        if self.lit_comment {
            if self.lit_comment_armed {
                self.lit_comment_armed = false;
                self.lit_comment_lit_triggers = self.lit_comment_lit_triggers.saturating_add(1);
                if self.lit_comment_lit_triggers > MAX_ACTIVE_LITERAL_TRIGGERS {
                    return Err(IoError::LimitExceeded(
                        "PDF fallback literal comment trigger density exceeds cap".to_owned(),
                    ));
                }
            }
            self.paren_depth = self.paren_depth.saturating_add(1);
            return Ok(1);
        }
        if self.inner_trigger_armed || self.pending_obj || !self.in_lit_containers.is_empty() {
            self.push_lit_trigger(i, self.paren_depth.saturating_add(1), false)?;
            self.inner_trigger_armed = false;
            self.pending_obj = false;
        }
        self.paren_depth = self.paren_depth.saturating_add(1);
        self.pending_objstm_dict_end = None;
        self.obj_stage = ObjHeaderStage::None;
        Ok(1)
    }

    fn step_in_lit_comment(&mut self, i: usize, b: u8) -> Result<usize, IoError> {
        if !self.active_objstm_starts.is_empty() && self.bytes[i..].starts_with(b"endstream") {
            self.drain_objstm_starts(i)?;
        }
        if self.bytes[i..].starts_with(b"<<") {
            if i > 0 && is_pdf_ws_byte(self.bytes[i - 1]) {
                self.record_lit_comment_deferred_trigger(i)?;
                self.lit_comment_armed = true;
            }
            self.lit_comment_obj_stage = ObjHeaderStage::None;
            self.lit_comment_pending_obj = false;
            return Ok(2);
        }
        let step = Self::advance_obj_stage_on(
            &mut self.lit_comment_obj_stage,
            &mut self.lit_comment_pending_obj,
            self.bytes,
            i,
            b,
            false,
        );
        if self.lit_comment_pending_obj {
            self.record_lit_comment_deferred_trigger(i)?;
            self.lit_comment_armed = true;
            self.lit_comment_pending_obj = false;
        }
        Ok(step)
    }

    fn can_start_dict_at(&self, i: usize, in_container: bool) -> bool {
        in_container
            || self.pending_obj
            || i == 0
            || is_pdf_ws_byte(self.bytes[i - 1])
            || self.bytes[..i].ends_with(b"obj")
            || self.bytes[..i].ends_with(b">>")
    }

    fn track_trigger_tokens_in_literal(&mut self, i: usize, b: u8) -> Result<usize, IoError> {
        if self.bytes[i..].starts_with(b"<<") {
            let from_obj = self.pending_obj;
            let allowed = self.can_start_dict_at(i, !self.in_lit_containers.is_empty());
            self.pending_obj = false;
            self.pending_objstm_dict_end = None;
            self.obj_stage = ObjHeaderStage::None;
            if allowed {
                self.inner_trigger_armed = true;
                self.push_in_lit_container(i, ContainerKind::Dict, from_obj)?;
            }
            return Ok(2);
        }
        if self.bytes[i..].starts_with(b">>") {
            self.pending_obj = false;
            self.pending_objstm_dict_end = None;
            self.obj_stage = ObjHeaderStage::None;
            self.pop_in_lit_container(i, ContainerKind::Dict)?;
            if self.in_lit_containers.is_empty() {
                self.inner_trigger_armed = false;
            }
            return Ok(2);
        }
        if b == b'[' {
            let from_obj = self.pending_obj;
            if !self.in_lit_containers.is_empty() || from_obj {
                self.inner_trigger_armed = true;
                self.push_in_lit_container(i, ContainerKind::Array, from_obj)?;
            }
            self.pending_obj = false;
            self.pending_objstm_dict_end = None;
            self.obj_stage = ObjHeaderStage::None;
            return Ok(1);
        }
        if b == b']' {
            self.pending_obj = false;
            self.pending_objstm_dict_end = None;
            self.obj_stage = ObjHeaderStage::None;
            self.pop_in_lit_container(i, ContainerKind::Array)?;
            if self.in_lit_containers.is_empty() {
                self.inner_trigger_armed = false;
            }
            return Ok(1);
        }
        if b == b'>' && !self.in_lit_containers.is_empty() {
            self.pending_obj = false;
            self.pending_objstm_dict_end = None;
            self.obj_stage = ObjHeaderStage::None;
            self.drain_in_lit_containers(i)?;
            return Ok(1);
        }
        if b == b'<' && !self.in_lit_containers.is_empty() {
            self.pending_obj = false;
            self.pending_objstm_dict_end = None;
            self.obj_stage = ObjHeaderStage::None;
            return self.handle_hex_in_lit_container(i);
        }
        if b == b'/'
            && let Some(frame) = self.in_lit_containers.back_mut()
            && is_pdf_objstm_name(&self.bytes[i..])
        {
            frame.saw_objstm = true;
        }
        self.check_objstm_stream_keywords(i, b)?;
        let was_pending = self.pending_obj;
        let step = Self::advance_obj_stage_on(
            &mut self.obj_stage,
            &mut self.pending_obj,
            self.bytes,
            i,
            b,
            true,
        );
        if was_pending && !is_pdf_ws_byte(b) {
            self.pending_obj = false;
        }
        Ok(step)
    }

    fn push_in_lit_container(
        &mut self,
        i: usize,
        kind: ContainerKind,
        from_obj_header: bool,
    ) -> Result<(), IoError> {
        self.in_lit_containers.push_back(ContainerFrame {
            kind,
            start_pos: i,
            lit_bytes: 0,
            saw_objstm: false,
            from_obj_header,
        });
        if from_obj_header {
            self.active_lit_obj_frames = self.active_lit_obj_frames.saturating_add(1);
        }
        if self.in_lit_containers.len() > MAX_HAYRO_OBJECT_NESTING
            && let Some(oldest) = self.in_lit_containers.pop_front()
        {
            if oldest.from_obj_header {
                self.active_lit_obj_frames = self.active_lit_obj_frames.saturating_sub(1);
                if self.active_lit_obj_frames > 0 {
                    self.add_nested_obj_probe_bytes(i.saturating_sub(oldest.start_pos))?;
                }
            }
            self.add_probe_bytes(i - oldest.start_pos, MAX_HAYRO_OBJECT_NESTING)?;
        }
        Ok(())
    }

    fn pop_in_lit_container(&mut self, i: usize, expected: ContainerKind) -> Result<(), IoError> {
        let Some(top) = self.in_lit_containers.back().copied() else {
            return Ok(());
        };
        if top.kind == expected {
            let _ = self.in_lit_containers.pop_back();
            if top.from_obj_header {
                self.active_lit_obj_frames = self.active_lit_obj_frames.saturating_sub(1);
                let span = i.saturating_sub(top.start_pos).saturating_add(1);
                let depth_step = self.in_lit_containers.len().saturating_add(1);
                self.add_probe_bytes(span, depth_step)?;
                if self.active_lit_obj_frames > 0 {
                    self.add_nested_obj_probe_bytes(span)?;
                }
            }
            if expected == ContainerKind::Dict && top.saw_objstm {
                self.pending_objstm_dict_end = Some(top.start_pos);
            }
            return Ok(());
        }
        self.drain_in_lit_containers(i)
    }

    fn drain_in_lit_containers(&mut self, i: usize) -> Result<(), IoError> {
        self.drain_in_lit_containers_inner(i, false)
    }

    fn drain_in_lit_containers_inner(
        &mut self,
        i: usize,
        record_comment: bool,
    ) -> Result<(), IoError> {
        while let Some(frame) = self.in_lit_containers.pop_front() {
            if frame.from_obj_header {
                self.active_lit_obj_frames = self.active_lit_obj_frames.saturating_sub(1);
                if self.active_lit_obj_frames > 0 {
                    self.add_nested_obj_probe_bytes(i.saturating_sub(frame.start_pos))?;
                }
            }
            let depth_rem = self.in_lit_containers.len().saturating_add(1);
            self.add_probe_bytes(i.saturating_sub(frame.start_pos), depth_rem)?;
            if record_comment {
                self.check_deferred_comment_trigger_cap()?;
                self.container_comment_triggers.push(frame.start_pos);
            }
        }
        self.inner_trigger_armed = false;
        Ok(())
    }

    fn step_in_comment(&mut self, i: usize) -> Result<usize, IoError> {
        let b = self.bytes[i];
        if is_comment_break(b) {
            self.in_comment = false;
            self.comment_line_armed = false;
            self.comment_obj_stage = ObjHeaderStage::None;
            self.comment_pending_obj = false;
            return Ok(1);
        }
        if !self.active_objstm_starts.is_empty() && self.bytes[i..].starts_with(b"endstream") {
            self.drain_objstm_starts(i)?;
        }
        if self.bytes[i..].starts_with(b"<<") {
            if i > 0 && is_pdf_ws_byte(self.bytes[i - 1]) {
                self.record_comment_trigger(i)?;
                self.record_in_comment_deferred_trigger(i)?;
                self.comment_line_armed = true;
            }
            self.comment_obj_stage = ObjHeaderStage::None;
            self.comment_pending_obj = false;
            return Ok(2);
        }
        if b == b'(' && self.comment_line_armed {
            self.comment_line_armed = false;
            self.comment_lit_triggers = self.comment_lit_triggers.saturating_add(1);
            if self.comment_lit_triggers > MAX_ACTIVE_LITERAL_TRIGGERS {
                return Err(IoError::LimitExceeded(
                    "PDF fallback comment literal trigger density exceeds cap".to_owned(),
                ));
            }
            return Ok(1);
        }
        let step = Self::advance_obj_stage_on(
            &mut self.comment_obj_stage,
            &mut self.comment_pending_obj,
            self.bytes,
            i,
            b,
            false,
        );
        if self.comment_pending_obj {
            self.record_comment_trigger(i)?;
            self.record_in_comment_deferred_trigger(i)?;
            self.comment_line_armed = true;
            self.comment_pending_obj = false;
        }
        Ok(step)
    }

    fn check_deferred_comment_trigger_cap(&self) -> Result<(), IoError> {
        let total = self
            .container_comment_triggers
            .len()
            .saturating_add(self.top_comment_triggers.len())
            .saturating_add(self.lit_comment_triggers.len());
        if total >= MAX_ACTIVE_LITERAL_TRIGGERS {
            return Err(IoError::LimitExceeded(
                "PDF fallback comment trigger count exceeds cap".to_owned(),
            ));
        }
        Ok(())
    }

    fn record_in_comment_deferred_trigger(&mut self, i: usize) -> Result<(), IoError> {
        self.check_deferred_comment_trigger_cap()?;
        if self.open_containers.is_empty() {
            self.top_comment_triggers.push(i);
        } else {
            self.container_comment_triggers.push(i);
        }
        Ok(())
    }

    fn record_lit_comment_deferred_trigger(&mut self, i: usize) -> Result<(), IoError> {
        self.check_deferred_comment_trigger_cap()?;
        self.lit_comment_triggers.push(i);
        Ok(())
    }

    fn step_normal(&mut self, i: usize) -> Result<usize, IoError> {
        let b = self.bytes[i];
        if !is_pdf_ws_byte(b) && b != b'%' && self.comment_run_active {
            self.check_comment_run_budget(i)?;
            self.comment_run_active = false;
            self.comment_run_triggers = 0;
            self.comment_run_offset_sum = 0;
        }
        if b == b'%' {
            if !self.comment_run_active {
                self.comment_run_active = true;
                self.comment_run_start = i;
                self.comment_run_triggers = 0;
                self.comment_run_offset_sum = 0;
            }
            Self::advance_obj_stage_on(
                &mut self.obj_stage,
                &mut self.pending_obj,
                self.bytes,
                i,
                b,
                true,
            );
            self.in_comment = true;
            self.comment_line_armed = false;
            self.comment_obj_stage = ObjHeaderStage::None;
            self.comment_pending_obj = false;
            return Ok(1);
        }
        if self.bytes[i..].starts_with(b"<<") {
            let from_obj = self.pending_obj;
            let allowed = self.can_start_dict_at(i, !self.open_containers.is_empty());
            self.pending_obj = false;
            self.pending_objstm_dict_end = None;
            self.obj_stage = ObjHeaderStage::None;
            if allowed {
                if self.comment_run_active && i > 0 && is_pdf_ws_byte(self.bytes[i - 1]) {
                    self.record_comment_trigger(i)?;
                }
                self.push_container(i, ContainerKind::Dict, from_obj)?;
            }
            return Ok(2);
        }
        if self.bytes[i..].starts_with(b">>") {
            self.pending_obj = false;
            self.pending_objstm_dict_end = None;
            self.obj_stage = ObjHeaderStage::None;
            self.pop_container(i, ContainerKind::Dict)?;
            return Ok(2);
        }
        self.step_normal_atom(i, b)
    }

    fn step_normal_atom(&mut self, i: usize, b: u8) -> Result<usize, IoError> {
        if b == b'(' {
            let enter_container = !self.open_containers.is_empty();
            let from_string_trigger = enter_container || self.pending_obj;
            if !from_string_trigger {
                self.pending_obj = false;
                self.pending_objstm_dict_end = None;
                self.obj_stage = ObjHeaderStage::None;
                return Ok(1);
            }
            self.push_lit_trigger(i, 1, enter_container)?;
            self.paren_depth = 1;
            self.lit_from_string_trigger = true;
            self.lit_entered_container = enter_container;
            self.lit_saw_ws = false;
            self.reset_lit_comment();
            self.pending_obj = false;
            self.pending_objstm_dict_end = None;
            self.obj_stage = ObjHeaderStage::None;
            return Ok(1);
        }
        if b == b'[' {
            let from_obj = self.pending_obj;
            if !self.open_containers.is_empty() || from_obj {
                self.push_container(i, ContainerKind::Array, from_obj)?;
            }
            self.pending_obj = false;
            self.pending_objstm_dict_end = None;
            self.obj_stage = ObjHeaderStage::None;
            return Ok(1);
        }
        if b == b']' {
            self.pending_obj = false;
            self.pending_objstm_dict_end = None;
            self.obj_stage = ObjHeaderStage::None;
            self.pop_container(i, ContainerKind::Array)?;
            return Ok(1);
        }
        if matches!(b, b')' | b'>' | b'{' | b'}') {
            self.pending_obj = false;
            self.pending_objstm_dict_end = None;
            self.obj_stage = ObjHeaderStage::None;
            self.abort_all_containers(i)?;
            return Ok(1);
        }
        if b == b'<' && !self.open_containers.is_empty() {
            self.pending_obj = false;
            self.pending_objstm_dict_end = None;
            self.obj_stage = ObjHeaderStage::None;
            return self.handle_hex_in_container(i);
        }
        self.step_normal_word(i, b)
    }

    fn step_normal_word(&mut self, i: usize, b: u8) -> Result<usize, IoError> {
        if b == b'/'
            && let Some(frame) = self.open_containers.back_mut()
            && is_pdf_objstm_name(&self.bytes[i..])
        {
            frame.saw_objstm = true;
        }
        self.check_objstm_stream_keywords(i, b)?;
        let was_pending = self.pending_obj;
        let step = Self::advance_obj_stage_on(
            &mut self.obj_stage,
            &mut self.pending_obj,
            self.bytes,
            i,
            b,
            true,
        );
        if was_pending && !is_pdf_ws_byte(b) {
            self.pending_obj = false;
        }
        if self.pending_obj && self.comment_run_active {
            self.record_comment_trigger(i)?;
        }
        Ok(step)
    }

    fn check_objstm_stream_keywords(&mut self, i: usize, b: u8) -> Result<(), IoError> {
        if self.pending_objstm_dict_end.is_some() && !is_pdf_ws_byte(b) {
            let start = self.pending_objstm_dict_end.take();
            if self.bytes[i..].starts_with(b"stream")
                && let Some(dict_pos) = start
            {
                self.active_objstm_starts.push(dict_pos);
                if self.active_objstm_starts.len() > MAX_ACTIVE_LITERAL_TRIGGERS {
                    return Err(IoError::LimitExceeded(
                        "PDF fallback ObjStm stream count exceeds cap".to_owned(),
                    ));
                }
            }
        }
        if !self.active_objstm_starts.is_empty() && self.bytes[i..].starts_with(b"endstream") {
            self.drain_objstm_starts(i)?;
        }
        Ok(())
    }

    fn drain_objstm_starts(&mut self, i: usize) -> Result<(), IoError> {
        let mut work = 0_usize;
        for start in self.active_objstm_starts.drain(..) {
            work = work.saturating_add(i.saturating_sub(start));
        }
        self.add_literal_work(work)
    }

    fn scan_hex_end(&mut self, i: usize) -> Result<Result<usize, usize>, IoError> {
        let mut pos = i + 1;
        while pos < self.bytes.len() {
            if pos >= self.next_cancel {
                self.cancel.check()?;
                self.next_cancel = pos.saturating_add(FALLBACK_CANCEL_STRIDE_BYTES);
            }
            let ch = self.bytes[pos];
            if ch == b'>' {
                return Ok(Ok(pos + 1 - i));
            }
            if !ch.is_ascii_hexdigit() && !is_pdf_ws_byte(ch) {
                return Ok(Err(pos));
            }
            pos += 1;
        }
        Ok(Err(pos))
    }

    fn handle_hex_in_container(&mut self, i: usize) -> Result<usize, IoError> {
        match self.scan_hex_end(i)? {
            Ok(step) => Ok(step),
            Err(fail_pos) => {
                self.abort_all_containers(fail_pos)?;
                Ok(1)
            }
        }
    }

    fn handle_hex_in_lit_container(&mut self, i: usize) -> Result<usize, IoError> {
        match self.scan_hex_end(i)? {
            Ok(step) => Ok(step),
            Err(fail_pos) => {
                self.drain_in_lit_containers(fail_pos)?;
                Ok(1)
            }
        }
    }

    fn advance_obj_stage_on(
        stage: &mut ObjHeaderStage,
        pending_obj: &mut bool,
        bytes: &[u8],
        i: usize,
        b: u8,
        allow_comment_ws: bool,
    ) -> usize {
        let obj_tag_ready = match *stage {
            ObjHeaderStage::AfterGenSpace { .. } => true,
            ObjHeaderStage::InGenDigits(num) => num.allows_immediate_obj_tag(),
            _ => false,
        };
        if obj_tag_ready && bytes[i..].starts_with(b"obj") {
            *pending_obj = true;
            *stage = ObjHeaderStage::None;
            return 3;
        }
        if is_pdf_ws_byte(b) || (allow_comment_ws && b == b'%') {
            *stage = match *stage {
                ObjHeaderStage::InObjDigits(num) if num.can_be_obj() => {
                    ObjHeaderStage::AfterObjSpace
                }
                ObjHeaderStage::AfterObjSpace => ObjHeaderStage::AfterObjSpace,
                ObjHeaderStage::InGenDigits(num) if num.is_complete() => {
                    ObjHeaderStage::AfterGenSpace {
                        can_shift: num.can_be_obj(),
                    }
                }
                ObjHeaderStage::AfterGenSpace { can_shift } => {
                    ObjHeaderStage::AfterGenSpace { can_shift }
                }
                _ => ObjHeaderStage::None,
            };
            return 1;
        }
        *stage = match *stage {
            ObjHeaderStage::None => {
                let prev_ok =
                    i == 0 || is_pdf_delim_or_ws(bytes[i - 1]) || bytes[..i].ends_with(b"obj");
                if prev_ok && let Some(num) = NumTokenState::start(b) {
                    ObjHeaderStage::InObjDigits(num)
                } else {
                    ObjHeaderStage::None
                }
            }
            ObjHeaderStage::InObjDigits(num) => num
                .push_byte(b)
                .map_or(ObjHeaderStage::None, ObjHeaderStage::InObjDigits),
            ObjHeaderStage::AfterObjSpace | ObjHeaderStage::AfterGenSpace { can_shift: true } => {
                NumTokenState::start(b).map_or(ObjHeaderStage::None, ObjHeaderStage::InGenDigits)
            }
            ObjHeaderStage::InGenDigits(num) => num
                .push_byte(b)
                .map_or(ObjHeaderStage::None, ObjHeaderStage::InGenDigits),
            ObjHeaderStage::AfterGenSpace { can_shift: false } => {
                NumTokenState::start(b).map_or(ObjHeaderStage::None, ObjHeaderStage::InObjDigits)
            }
        };
        1
    }

    fn push_container(
        &mut self,
        i: usize,
        kind: ContainerKind,
        from_obj_header: bool,
    ) -> Result<(), IoError> {
        self.push_container_frame(
            i,
            ContainerFrame {
                kind,
                start_pos: i,
                lit_bytes: 0,
                saw_objstm: false,
                from_obj_header,
            },
        )
    }

    fn push_container_frame(&mut self, i: usize, frame: ContainerFrame) -> Result<(), IoError> {
        self.open_containers.push_back(frame);
        if frame.from_obj_header {
            self.active_obj_frames = self.active_obj_frames.saturating_add(1);
        }
        if self.open_containers.len() > MAX_HAYRO_OBJECT_NESTING
            && let Some(oldest) = self.open_containers.pop_front()
        {
            if oldest.from_obj_header {
                self.active_obj_frames = self.active_obj_frames.saturating_sub(1);
                if self.active_obj_frames > 0 {
                    self.add_nested_obj_probe_bytes(i.saturating_sub(oldest.start_pos))?;
                }
            }
            self.add_probe_bytes(i.saturating_sub(oldest.start_pos), MAX_HAYRO_OBJECT_NESTING)?;
            self.add_literal_work(oldest.lit_bytes)?;
        }
        Ok(())
    }

    fn pop_container(&mut self, i: usize, expected: ContainerKind) -> Result<(), IoError> {
        let Some(top) = self.open_containers.back().copied() else {
            return Ok(());
        };
        if top.kind != expected {
            return self.abort_all_containers(i);
        }
        let _ = self.open_containers.pop_back();
        if top.from_obj_header {
            self.active_obj_frames = self.active_obj_frames.saturating_sub(1);
            let span = i.saturating_sub(top.start_pos).saturating_add(1);
            let depth_step = self.open_containers.len().saturating_add(1);
            self.add_probe_bytes(span, depth_step)?;
            if self.active_obj_frames > 0 {
                self.add_nested_obj_probe_bytes(span)?;
            }
        }
        if expected == ContainerKind::Dict && top.saw_objstm {
            self.pending_objstm_dict_end = Some(top.start_pos);
        }
        if let Some(parent) = self.open_containers.back_mut() {
            parent.lit_bytes = parent.lit_bytes.saturating_add(top.lit_bytes);
        } else {
            self.add_literal_work(top.lit_bytes)?;
            self.comment_lit_triggers = 0;
            if expected == ContainerKind::Dict {
                self.container_comment_triggers.clear();
            }
            for pos in std::mem::take(&mut self.top_comment_triggers) {
                self.add_literal_work(i.saturating_sub(pos))?;
            }
        }
        Ok(())
    }

    fn abort_all_containers(&mut self, i: usize) -> Result<(), IoError> {
        while let Some(frame) = self.open_containers.pop_front() {
            if frame.from_obj_header {
                self.active_obj_frames = self.active_obj_frames.saturating_sub(1);
                if self.active_obj_frames > 0 {
                    self.add_nested_obj_probe_bytes(i.saturating_sub(frame.start_pos))?;
                }
            }
            let depth_rem = self.open_containers.len().saturating_add(1);
            self.add_probe_bytes(i.saturating_sub(frame.start_pos), depth_rem)?;
            self.add_literal_work(frame.lit_bytes)?;
        }
        for pos in std::mem::take(&mut self.container_comment_triggers) {
            self.add_literal_work(i.saturating_sub(pos))?;
        }
        for pos in std::mem::take(&mut self.top_comment_triggers) {
            self.add_literal_work(i.saturating_sub(pos))?;
        }
        Ok(())
    }

    fn push_lit_trigger(
        &mut self,
        start_pos: usize,
        entry_depth: usize,
        in_container: bool,
    ) -> Result<(), IoError> {
        if self.lit_triggers.len() >= MAX_ACTIVE_LITERAL_TRIGGERS {
            return Err(IoError::LimitExceeded(
                "PDF fallback literal-string trigger nesting exceeds cap".to_owned(),
            ));
        }
        self.lit_triggers.push(LitTrigger {
            start_pos,
            entry_depth,
            in_container,
        });
        Ok(())
    }

    fn close_literal_paren(&mut self, i: usize) -> Result<(), IoError> {
        let depth = self.paren_depth;
        while let Some(top) = self.lit_triggers.last().copied() {
            if top.entry_depth < depth {
                break;
            }
            let _ = self.lit_triggers.pop();
            let span = i.saturating_sub(top.start_pos).saturating_add(1);
            if top.in_container
                && let Some(frame) = self.open_containers.back_mut()
            {
                frame.lit_bytes = frame.lit_bytes.saturating_add(span);
            } else {
                self.add_literal_work(span)?;
            }
        }
        self.paren_depth -= 1;
        if self.paren_depth == 0 {
            self.escaped = false;
            self.inner_trigger_armed = false;
            self.migrate_lit_comment_on_close(i)?;
            self.lit_comment_lit_triggers = 0;
            self.lit_from_string_trigger = false;
            self.lit_entered_container = false;
            self.lit_saw_ws = false;
            self.reset_lit_comment();
        }
        Ok(())
    }

    fn migrate_lit_comment_on_close(&mut self, i: usize) -> Result<(), IoError> {
        let has_top_level_comment_carry = self.lit_comment
            && (!self.lit_from_string_trigger
                || (!self.lit_entered_container
                    && self.lit_saw_ws
                    && (!self.in_lit_containers.is_empty()
                        || self.obj_stage != ObjHeaderStage::None
                        || self.pending_obj
                        || !self.lit_comment_triggers.is_empty()
                        || self.lit_comment_armed)));
        if has_top_level_comment_carry {
            self.in_comment = true;
            self.comment_line_armed = self.lit_comment_armed;
            self.comment_obj_stage = self.lit_comment_obj_stage;
            self.comment_pending_obj = self.lit_comment_pending_obj;
            self.comment_lit_triggers = self
                .comment_lit_triggers
                .saturating_add(self.lit_comment_lit_triggers);
            if self.comment_lit_triggers > MAX_ACTIVE_LITERAL_TRIGGERS {
                return Err(IoError::LimitExceeded(
                    "PDF fallback comment literal trigger density exceeds cap".to_owned(),
                ));
            }
            self.move_lit_comment_triggers_to_comment();
            while let Some(frame) = self.in_lit_containers.pop_front() {
                if frame.from_obj_header {
                    self.active_lit_obj_frames = self.active_lit_obj_frames.saturating_sub(1);
                }
                self.push_container_frame(i, frame)?;
            }
            return Ok(());
        }
        if self.lit_comment && !self.open_containers.is_empty() {
            self.drain_in_lit_containers_inner(i, true)?;
            self.move_lit_comment_triggers_to_comment();
            return Ok(());
        }
        self.drain_in_lit_containers(i)?;
        for pos in std::mem::take(&mut self.lit_comment_triggers) {
            self.add_literal_work(i.saturating_sub(pos))?;
        }
        Ok(())
    }

    fn move_lit_comment_triggers_to_comment(&mut self) {
        let dest = if self.open_containers.is_empty() {
            &mut self.top_comment_triggers
        } else {
            &mut self.container_comment_triggers
        };
        dest.append(&mut self.lit_comment_triggers);
    }

    fn record_comment_trigger(&mut self, i: usize) -> Result<(), IoError> {
        if !self.comment_run_active {
            return Ok(());
        }
        self.comment_run_triggers = self.comment_run_triggers.saturating_add(1);
        self.comment_run_offset_sum = self
            .comment_run_offset_sum
            .saturating_add(i.saturating_sub(self.comment_run_start));
        self.check_comment_run_budget(i)
    }

    fn check_comment_run_budget(&self, end: usize) -> Result<(), IoError> {
        if self.comment_run_triggers == 0 {
            return Ok(());
        }
        let span = end.saturating_sub(self.comment_run_start);
        let total = self
            .comment_run_triggers
            .saturating_mul(span)
            .saturating_sub(self.comment_run_offset_sum);
        if self.literal_work_bytes.saturating_add(total) > self.lit_limit {
            return Err(IoError::LimitExceeded(
                "PDF fallback comment-run scan exceeds CPU budget".to_owned(),
            ));
        }
        Ok(())
    }

    fn add_probe_bytes(&mut self, amount: usize, depth_steps: usize) -> Result<(), IoError> {
        self.probe_bytes = self.probe_bytes.saturating_add(amount);
        self.nest_steps = self.nest_steps.saturating_add(depth_steps);
        if self.probe_bytes > MAX_FALLBACK_PROBE_BYTES || self.nest_steps > MAX_FALLBACK_NEST_STEPS
        {
            return Err(IoError::LimitExceeded(
                "PDF fallback dictionary nesting scan exceeds CPU budget".to_owned(),
            ));
        }
        Ok(())
    }

    fn add_nested_obj_probe_bytes(&mut self, amount: usize) -> Result<(), IoError> {
        self.nested_obj_probe_bytes = self.nested_obj_probe_bytes.saturating_add(amount);
        if self.nested_obj_probe_bytes > MAX_FALLBACK_NESTED_OBJ_PROBE_BYTES {
            return Err(IoError::LimitExceeded(
                "PDF fallback nested indirect object container scan exceeds CPU budget".to_owned(),
            ));
        }
        Ok(())
    }

    fn add_literal_work(&mut self, amount: usize) -> Result<(), IoError> {
        self.literal_work_bytes = self.literal_work_bytes.saturating_add(amount);
        if self.literal_work_bytes > self.lit_limit {
            return Err(IoError::LimitExceeded(
                "PDF fallback literal-string scan exceeds CPU budget".to_owned(),
            ));
        }
        Ok(())
    }

    fn finish(mut self) -> Result<(), IoError> {
        let len = self.bytes.len();
        if self.comment_run_active {
            self.check_comment_run_budget(len)?;
        }
        self.abort_all_containers(len)?;
        self.drain_in_lit_containers(len)?;
        for pos in std::mem::take(&mut self.lit_comment_triggers) {
            self.add_literal_work(len.saturating_sub(pos))?;
        }
        for trig in std::mem::take(&mut self.lit_triggers) {
            self.add_literal_work(len.saturating_sub(trig.start_pos))?;
        }
        self.drain_objstm_starts(len)?;
        Ok(())
    }
}

const fn is_comment_break(b: u8) -> bool {
    matches!(b, b'\n' | b'\r')
}

const fn decode_ascii_hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn is_pdf_objstm_name(slice: &[u8]) -> bool {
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

fn guard_fallback_dos(bytes: &[u8], cancel: &CancellationToken) -> Result<(), IoError> {
    FallbackDosGuard::new(bytes, cancel).run()
}

fn is_encrypted_trailer_or_xref_dict(dict: &Dict<'_>) -> bool {
    dict.contains_key(ENCRYPT)
        && (dict.contains_key(ROOT) || dict.get::<Name<'_>>(TYPE).as_deref() == Some(b"XRef"))
}

fn scan_fallback_trailers_for_encrypt(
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

fn find_next_trailer_or_obj(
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

fn preceded_by_indirect_obj_header(prefix: &[u8]) -> bool {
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

const fn is_pdf_ws_byte(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\r' | b'\n' | b'\x0C' | 0)
}

const fn is_pdf_regular_char(b: u8) -> bool {
    !is_pdf_delim_or_ws(b)
}

fn find_next_encrypt_hint(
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

fn find_next_dict_close(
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

fn find_last_startxref_offset(bytes: &[u8]) -> Option<usize> {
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

fn skip_pdf_ws_and_comments(mut slice: &[u8]) -> &[u8] {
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

const fn is_pdf_delim_or_ws(b: u8) -> bool {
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

fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

fn rfind_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).rposition(|w| w == needle)
}

#[cfg(test)]
mod tests;
