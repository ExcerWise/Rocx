//! Pure-Rust bounded Microsoft Word binary (`.doc` WW8/WW6) importer.

pub mod builder;
pub mod cfb;
pub mod fib;
pub mod media;
pub mod sprm;
pub mod text;

pub(crate) use cfb::ole2_first_dir_has_stream;
pub use cfb::sniff_doc_ole2_magic;

use rocx_contracts::ImportWarningKind;
use rocx_store::WarningCollector;

use crate::doc::builder::{DocBuildInput, build_ooxml_from_doc};
use crate::doc::cfb::{CfbFile, map_encrypted_container_err};
use crate::doc::fib::WordFib;
use crate::doc::media::parse_summary_information;
use crate::doc::sprm::DocFormattingCatalog;
use crate::doc::text::DocTextStream;
use crate::limits::MAX_DOC_BYTES;
use crate::{DocumentImporter, FormatId, ImportOptions, ImportResult, IoError};

/// Lossy Microsoft Word binary (`.doc`, Word 97-2003 / 6.0-95) importer.
#[derive(Debug, Clone, Copy, Default)]
pub struct DocImporter;

impl DocumentImporter for DocImporter {
    fn format(&self) -> FormatId {
        FormatId::Doc
    }

    fn is_lossy(&self) -> bool {
        true
    }

    fn import(&self, bytes: &[u8], opts: &ImportOptions) -> Result<ImportResult, IoError> {
        import_doc_to_package(bytes, opts)
    }
}

/// Decodes binary Word (`.doc`) `bytes` into a canonical [`ImportResult`].
///
/// # Errors
///
/// Returns [`IoError::Cancelled`] on cancellation, [`IoError::InvalidInput`] on empty input,
/// [`IoError::LimitExceeded`] when container or table bounds are exceeded,
/// [`IoError::Engine`] with `EncryptedDocumentUnsupported` for password-protected `.doc` or
/// encrypted OOXML wrappers, [`IoError::UnsupportedFormat`] for non-Word CFB containers, or
/// [`IoError::Doc`] on malformed binary structures.
pub fn import_doc_to_package(bytes: &[u8], opts: &ImportOptions) -> Result<ImportResult, IoError> {
    opts.cancel.check()?;
    if bytes.is_empty() {
        return Err(IoError::InvalidInput(
            "binary DOC input bytes are empty".to_owned(),
        ));
    }

    let cfb = CfbFile::parse(bytes, &opts.limits, &opts.cancel)?;
    if cfb.is_encrypted_ooxml_wrapper() {
        return Err(map_encrypted_container_err());
    }
    let cap = opts.limits.max_package_bytes.min(MAX_DOC_BYTES);
    let Some(word_doc) = cfb.read_stream("WordDocument", cap, &opts.cancel)? else {
        return Err(IoError::UnsupportedFormat(
            "OLE2 container does not contain a WordDocument stream".to_owned(),
        ));
    };

    let fib = WordFib::parse(&word_doc)?;
    let table_bytes = cfb
        .read_stream(fib.table_stream_name, cap, &opts.cancel)?
        .unwrap_or_default();
    let data_bytes = cfb
        .read_stream("Data", cap, &opts.cancel)?
        .unwrap_or_default();
    let summary_bytes = cfb
        .read_stream("\u{0005}SummaryInformation", cap, &opts.cancel)?
        .unwrap_or_default();

    let mut warnings = WarningCollector::new(opts.limits.max_warnings);
    if fib.f_complex {
        warnings.push(rocx_contracts::ImportWarning {
            kind: ImportWarningKind::Repair,
            part: Some("WordDocument".to_owned()),
            message: "fast-saved (.doc fComplex) document imported via piece table".to_owned(),
        });
    }

    let text = DocTextStream::extract(&word_doc, &table_bytes, &fib)?;
    let fmt = DocFormattingCatalog::parse(&word_doc, &table_bytes, &data_bytes, &fib)?;
    let meta = parse_summary_information(&summary_bytes);
    let package = build_ooxml_from_doc(
        &DocBuildInput {
            fib: &fib,
            table: &table_bytes,
            data_stream: &data_bytes,
            text: &text,
            fmt: &fmt,
            meta: &meta,
            limits: &opts.limits,
            cancel: &opts.cancel,
        },
        &mut warnings,
    )?;

    Ok(ImportResult {
        package,
        format: FormatId::Doc,
        warnings: warnings.into_warnings(),
        lossy_source: true,
    })
}

#[cfg(test)]
mod tests;
