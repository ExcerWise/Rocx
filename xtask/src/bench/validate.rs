//! Identical structural validation applied to both Microsoft Word and Rocx outputs.

use std::fs;
use std::io::Cursor;
use std::path::Path;
use std::sync::Arc;

use hayro_syntax::Pdf;
use zip::ZipArchive;

/// Validates serialized `.docx` bytes (non-empty ZIP containing `word/document.xml`).
pub fn validate_docx_bytes(bytes: &[u8]) -> Result<(), String> {
    if bytes.is_empty() {
        return Err("output docx is empty".to_owned());
    }
    let mut archive = ZipArchive::new(Cursor::new(bytes))
        .map_err(|err| format!("invalid docx zip archive: {err}"))?;
    let mut found_main = false;
    for idx in 0..archive.len() {
        let entry = archive
            .by_index(idx)
            .map_err(|err| format!("corrupt zip entry {idx}: {err}"))?;
        if let Ok(name) = entry.name()
            && name.eq_ignore_ascii_case("word/document.xml")
        {
            found_main = true;
            break;
        }
    }
    if !found_main {
        return Err("docx missing word/document.xml".to_owned());
    }
    Ok(())
}

/// Validates a `.docx` file on disk and returns its byte size.
pub fn validate_docx_file(path: &Path) -> Result<u64, String> {
    let bytes = fs::read(path).map_err(|err| format!("read output docx: {err}"))?;
    validate_docx_bytes(&bytes)?;
    Ok(bytes.len() as u64)
}

/// Validates serialized `.pdf` bytes (`%PDF-` header + `hayro-syntax` parseable + `> 0` pages).
pub fn validate_pdf_bytes(bytes: &[u8]) -> Result<usize, String> {
    if bytes.is_empty() {
        return Err("output pdf is empty".to_owned());
    }
    if !bytes.starts_with(b"%PDF-") {
        return Err("output pdf missing %PDF- header".to_owned());
    }
    let pdf = Pdf::new(Arc::new(bytes.to_vec()))
        .map_err(|err| format!("invalid pdf structure: {err:?}"))?;
    let pages = pdf.pages().len();
    if pages == 0 {
        return Err("output pdf has zero pages".to_owned());
    }
    Ok(pages)
}

/// Validates a `.pdf` file on disk and returns `(size_bytes, page_count)`.
pub fn validate_pdf_file(path: &Path) -> Result<(u64, usize), String> {
    let bytes = fs::read(path).map_err(|err| format!("read output pdf: {err}"))?;
    let pages = validate_pdf_bytes(&bytes)?;
    Ok((bytes.len() as u64, pages))
}
