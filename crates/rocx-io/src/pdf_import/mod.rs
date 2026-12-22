//! Pure-Rust structural PDF importer backed by `hayro-syntax` and `hayro-interpret` (no OCR).

pub mod collector;
pub mod docx_builder;
pub mod structure;
pub mod tables;
mod tagged;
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
use crate::pdf_import::structure::reconstruct_with_marks;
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

mod track_trigger_tokens;

mod xref_chain_encrypt;
pub use self::xref_chain_encrypt::import_pdf_to_docx;
#[cfg(test)]
use self::xref_chain_encrypt::{
    guard_fallback_dos, preceded_by_indirect_obj_header, preflight_pdf_bytes, rfind_subslice,
    scan_fallback_trailers_for_encrypt,
};
use self::xref_chain_encrypt::{
    is_comment_break, is_pdf_delim_or_ws, is_pdf_objstm_name, is_pdf_ws_byte,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum XrefEncryptCheck {
    Encrypted,
    CleanChain { root_obj: u32, root_gen: i32 },
    Unverified,
}

#[derive(Debug, Clone, Copy)]
struct ClassicSubsection<'a> {
    start: u32,
    count: u32,
    entries: &'a [u8],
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

#[cfg(test)]
mod tests;
