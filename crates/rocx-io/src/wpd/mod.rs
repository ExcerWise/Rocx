//! Pure-Rust bounded WordPerfect (`.wpd`, WP 5.x and 6/7/8/9/X) importer.

pub mod builder;
pub mod charset;
pub mod wp5;
pub mod wp6;

use rocx_contracts::EngineError;
use rocx_store::WarningCollector;

use crate::limits::MAX_WPD_BYTES;
use crate::wpd::builder::build_ooxml_from_wpd;
use crate::wpd::wp5::parse_wp5;
use crate::wpd::wp6::parse_wp6;
use crate::{DocumentImporter, FormatId, ImportOptions, ImportResult, IoError};

const WPD_MAGIC: &[u8; 4] = b"\xFFWPC";

/// Lossy WordPerfect (`.wpd`) importer supporting WP 5.x and 6/7/8/9/X documents.
#[derive(Debug, Clone, Copy, Default)]
pub struct WpdImporter;

impl DocumentImporter for WpdImporter {
    fn format(&self) -> FormatId {
        FormatId::Wpd
    }

    fn is_lossy(&self) -> bool {
        true
    }

    fn import(&self, bytes: &[u8], opts: &ImportOptions) -> Result<ImportResult, IoError> {
        import_wpd_to_package(bytes, opts)
    }
}

/// Returns `true` when `bytes` begins with the WordPerfect (`\xFFWPC` + product=1 + type=10) header.
#[must_use]
pub fn sniff_wpd_magic(bytes: &[u8]) -> bool {
    bytes.len() >= 16 && &bytes[0..4] == WPD_MAGIC && bytes[8] == 1 && bytes[9] == 10
}

/// Decodes WordPerfect (`.wpd`) `bytes` into a canonical [`ImportResult`].
///
/// # Errors
///
/// Returns [`IoError::Cancelled`], [`IoError::InvalidInput`], [`IoError::LimitExceeded`],
/// [`IoError::Engine`] (`EncryptedDocumentUnsupported`), [`IoError::UnsupportedFormat`], or
/// [`IoError::Wpd`].
pub fn import_wpd_to_package(bytes: &[u8], opts: &ImportOptions) -> Result<ImportResult, IoError> {
    opts.cancel.check()?;
    if bytes.is_empty() {
        return Err(IoError::InvalidInput(
            "WordPerfect input bytes are empty".to_owned(),
        ));
    }
    let cap = opts.limits.max_package_bytes.min(MAX_WPD_BYTES);
    if bytes.len() > cap {
        return Err(IoError::LimitExceeded(format!(
            "WordPerfect input size {} exceeds cap {cap}",
            bytes.len()
        )));
    }
    if bytes.len() < 16 || &bytes[0..4] != WPD_MAGIC {
        return Err(IoError::UnsupportedFormat(
            "missing WordPerfect \\xFFWPC header".to_owned(),
        ));
    }
    if bytes[8] != 1 || bytes[9] != 10 {
        return Err(IoError::UnsupportedFormat(format!(
            "unsupported WordPerfect product/file type ({}, {})",
            bytes[8], bytes[9]
        )));
    }
    let encryption_key = u16::from_le_bytes([bytes[12], bytes[13]]);
    if encryption_key != 0 {
        return Err(IoError::Engine(EngineError::EncryptedDocumentUnsupported));
    }

    let doc_offset = usize::try_from(u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]))
        .map_err(|_| IoError::Wpd("WordPerfect document offset overflow".to_owned()))?;
    if doc_offset < 16 || doc_offset > bytes.len() {
        return Err(IoError::Wpd(format!(
            "WordPerfect document offset {doc_offset} out of bounds ({})",
            bytes.len()
        )));
    }

    let major = bytes[10];
    let ast = match major {
        0 => parse_wp5(bytes, doc_offset)?,
        2 => parse_wp6(bytes, doc_offset)?,
        other => {
            return Err(IoError::UnsupportedFormat(format!(
                "unsupported WordPerfect major version {other}"
            )));
        }
    };

    let mut warnings = WarningCollector::new(opts.limits.max_warnings);
    let package = build_ooxml_from_wpd(&ast, &opts.limits, &mut warnings)?;

    Ok(ImportResult {
        package,
        format: FormatId::Wpd,
        warnings: warnings.into_warnings(),
        lossy_source: true,
    })
}

#[cfg(test)]
mod tests {
    use rocx_contracts::ResourceLimits;
    use rocx_store::{OoxmlElement, OoxmlNode, read_core_properties};

    use super::{WpdImporter, import_wpd_to_package, sniff_wpd_magic};
    use crate::{CancellationToken, DocumentImporter, FormatId, ImportOptions, IoError};

    fn collect_text(el: &OoxmlElement) -> String {
        let mut out = String::new();
        for ch in &el.children {
            match ch {
                OoxmlNode::Text(t) => out.push_str(&t.value),
                OoxmlNode::Element(ce) => out.push_str(&collect_text(ce)),
            }
        }
        out
    }

    fn build_wp6_fixture(encrypted: bool) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(b"\xFFWPC");
        let doc_offset_pos = out.len();
        out.extend_from_slice(&0u32.to_le_bytes()); // placeholder
        out.push(1); // WordPerfect product
        out.push(10); // WP document
        out.push(2); // major 2 (WP6+)
        out.push(1); // minor
        out.extend_from_slice(&(if encrypted { 0x1234u16 } else { 0u16 }).to_le_bytes());
        out.extend_from_slice(&2u16.to_le_bytes()); // 2 prefix packets

        // Packet 0 index + Packet 1 index (14 bytes each)
        let summary_payload = {
            let mut p = Vec::new();
            let title = b"WP Title";
            p.extend_from_slice(&2u16.to_le_bytes());
            p.extend_from_slice(&((4 + title.len()) as u16).to_le_bytes());
            p.extend_from_slice(title);
            p
        };
        let note_payload = b"Footnote Body".to_vec();
        let pkt0_off = 16 + 2 * 14;
        let pkt1_off = pkt0_off + summary_payload.len();
        let doc_off = pkt1_off + note_payload.len();

        out.extend_from_slice(&[0x13, 0, 0, 0, 0, 0]);
        out.extend_from_slice(&(summary_payload.len() as u32).to_le_bytes());
        out.extend_from_slice(&(pkt0_off as u32).to_le_bytes());

        out.extend_from_slice(&[0x11, 0, 0, 0, 0, 0]);
        out.extend_from_slice(&(note_payload.len() as u32).to_le_bytes());
        out.extend_from_slice(&(pkt1_off as u32).to_le_bytes());

        out[doc_offset_pos..doc_offset_pos + 4].copy_from_slice(&(doc_off as u32).to_le_bytes());
        out.extend_from_slice(&summary_payload);
        out.extend_from_slice(&note_payload);

        // Body stream: Bold "Hello" + em-dash (charset 4, char 34) + Center para + Footnote ref + Table
        out.extend_from_slice(&[0xF2, 12, 0]); // bold on
        out.extend_from_slice(b"Hello");
        out.extend_from_slice(&[0xF3, 12, 0]); // bold off
        out.extend_from_slice(&[0xF0, 34, 4, 0]); // em-dash
        out.extend_from_slice(b"World");
        out.push(0xCC); // hard return

        // Center alignment (group 0xD3, subgroup 5, size 11)
        out.extend_from_slice(&[0xD3, 5, 11, 0, 0, 0, 0, 0, 0, 0, 2]);
        out.extend_from_slice(b"Centered");
        // Footnote link (group 0xD7, subgroup 0, size 8, num_pids=1, pid=1)
        out.extend_from_slice(&[0xD7, 0, 8, 0, 0, 1, 1, 0]);
        out.push(0xCC);

        // Table def (group 0xE3, subgroup 0, size 16, 2 cols)
        out.extend_from_slice(&[0xE3, 0, 16, 0, 0, 0, 0, 0, 0, 0, 2, 0]);
        out.extend_from_slice(&2000u16.to_le_bytes());
        out.extend_from_slice(&2000u16.to_le_bytes());
        out.extend_from_slice(b"C1");
        out.extend_from_slice(&[0xD0, 16, 4, 0]); // next cell
        out.extend_from_slice(b"C2");
        out.extend_from_slice(&[0xD0, 20, 4, 0]); // end table
        out
    }

    #[test]
    fn imports_wp6_document_with_formatting_charsets_tables_notes_and_metadata() {
        let bytes = build_wp6_fixture(false);
        assert!(sniff_wpd_magic(&bytes));

        let imp = WpdImporter;
        assert_eq!(imp.format(), FormatId::Wpd);
        assert!(imp.is_lossy());

        let res = imp
            .import(&bytes, &ImportOptions::default())
            .expect("import wp6");
        assert_eq!(res.format, FormatId::Wpd);
        assert!(res.lossy_source);

        let body = collect_text(&res.package.main_part().root);
        assert!(body.contains("Hello\u{2014}World"));
        assert!(body.contains("Centered"));
        assert!(body.contains("C1"));
        assert!(body.contains("C2"));

        let core = read_core_properties(&res.package);
        assert_eq!(core.title.as_deref(), Some("WP Title"));
        let ftn = res
            .package
            .parts()
            .iter()
            .find(|(id, _)| id.as_str() == "word/footnotes.xml")
            .expect("footnotes.xml");
        assert!(collect_text(&ftn.1.root).contains("Footnote Body"));
    }

    #[test]
    fn imports_wp5_and_rejects_encrypted_bad_size_and_malformed_groups() {
        let mut wp5 = Vec::new();
        wp5.extend_from_slice(b"\xFFWPC");
        wp5.extend_from_slice(&16u32.to_le_bytes());
        wp5.extend_from_slice(&[1, 10, 0, 0, 0, 0, 0, 0]); // major 0 = WP5
        wp5.extend_from_slice(&[0xC3, 8, 0]); // italic on
        wp5.extend_from_slice(b"WP5 Text");
        wp5.extend_from_slice(&[0xC4, 8, 0]); // italic off
        wp5.push(0x0A);
        // Malformed zero-size variable group must terminate cleanly without infinite loop
        wp5.extend_from_slice(&[0xD0, 5, 0, 0]);

        let res = import_wpd_to_package(&wp5, &ImportOptions::default()).expect("wp5");
        assert!(collect_text(&res.package.main_part().root).contains("WP5 Text"));

        let enc = build_wp6_fixture(true);
        assert!(
            import_wpd_to_package(&enc, &ImportOptions::default())
                .unwrap_err()
                .is_encrypted_document()
        );
        assert!(matches!(
            import_wpd_to_package(b"", &ImportOptions::default()),
            Err(IoError::InvalidInput(_))
        ));
        assert!(matches!(
            import_wpd_to_package(b"not-wpd-at-all-1234", &ImportOptions::default()),
            Err(IoError::UnsupportedFormat(_))
        ));

        let tiny = ResourceLimits {
            max_package_bytes: 24,
            ..ResourceLimits::DEFAULT
        };
        assert!(matches!(
            import_wpd_to_package(
                &wp5,
                &ImportOptions {
                    limits: tiny,
                    ..ImportOptions::default()
                }
            ),
            Err(IoError::LimitExceeded(_))
        ));

        let cancel = CancellationToken::new();
        cancel.cancel();
        assert_eq!(
            import_wpd_to_package(
                &wp5,
                &ImportOptions {
                    cancel,
                    ..ImportOptions::default()
                }
            )
            .unwrap_err(),
            IoError::Cancelled
        );
    }
}
