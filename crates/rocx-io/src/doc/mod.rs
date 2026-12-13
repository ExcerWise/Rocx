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
mod tests {
    use rocx_contracts::ResourceLimits;
    use rocx_store::{OoxmlElement, OoxmlNode, read_core_properties};

    use super::{DocImporter, import_doc_to_package, sniff_doc_ole2_magic};
    use crate::{CancellationToken, DocumentImporter, FormatId, ImportOptions, IoError};

    fn build_synthetic_cfb(streams: &[(&str, &[u8])]) -> Vec<u8> {
        const SEC: usize = 512;
        const ENDOFCHAIN: u32 = 0xFFFF_FFFE;
        const FREESECT: u32 = 0xFFFF_FFFF;
        const FATSECT: u32 = 0xFFFF_FFFD;

        let mut data_sectors: Vec<u8> = Vec::new();
        let mut fat_entries: Vec<u32> = Vec::new();
        let mut dir_entries: Vec<([u8; 128], u32, u32)> = Vec::new();

        let alloc_stream = |payload: &[u8],
                            data_sectors: &mut Vec<u8>,
                            fat_entries: &mut Vec<u32>|
         -> (u32, u32) {
            if payload.is_empty() {
                return (ENDOFCHAIN, 0);
            }
            let num_sec = payload.len().div_ceil(SEC);
            let start = fat_entries.len() as u32;
            for i in 0..num_sec {
                let s_idx = start + i as u32;
                let next = if i + 1 == num_sec {
                    ENDOFCHAIN
                } else {
                    s_idx + 1
                };
                fat_entries.push(next);
                let chunk_start = i * SEC;
                let chunk_end = (chunk_start + SEC).min(payload.len());
                let mut sec_buf = vec![0u8; SEC];
                let slice = &payload[chunk_start..chunk_end];
                sec_buf[..slice.len()].copy_from_slice(slice);
                data_sectors.extend_from_slice(&sec_buf);
            }
            (start, payload.len() as u32)
        };

        let mut root = [0u8; 128];
        let root_name = "Root Entry";
        for (i, ch) in root_name.encode_utf16().enumerate() {
            root[i * 2..i * 2 + 2].copy_from_slice(&ch.to_le_bytes());
        }
        root[64..66].copy_from_slice(&(((root_name.len() + 1) * 2) as u16).to_le_bytes());
        root[66] = 5;
        root[116..120].copy_from_slice(&ENDOFCHAIN.to_le_bytes());
        dir_entries.push((root, ENDOFCHAIN, 0));

        for (name, payload) in streams {
            let (start, size) = alloc_stream(payload, &mut data_sectors, &mut fat_entries);
            let mut raw = [0u8; 128];
            let units: Vec<u16> = name.encode_utf16().collect();
            for (i, u) in units.iter().enumerate() {
                raw[i * 2..i * 2 + 2].copy_from_slice(&u.to_le_bytes());
            }
            raw[64..66].copy_from_slice(&(((units.len() + 1) * 2) as u16).to_le_bytes());
            raw[66] = 2;
            raw[116..120].copy_from_slice(&start.to_le_bytes());
            raw[120..124].copy_from_slice(&size.to_le_bytes());
            dir_entries.push((raw, start, size));
        }

        let dir_bytes: Vec<u8> = dir_entries.iter().flat_map(|(r, _, _)| *r).collect();
        let (dir_start, _) = alloc_stream(&dir_bytes, &mut data_sectors, &mut fat_entries);

        // One or more FAT sectors at the end of allocated sectors.
        let fat_sector_idx = fat_entries.len() as u32;
        fat_entries.push(FATSECT);
        while !fat_entries.len().is_multiple_of(128) {
            fat_entries.push(FREESECT);
        }
        for e in &fat_entries {
            data_sectors.extend_from_slice(&e.to_le_bytes());
        }

        let mut hdr = vec![0u8; SEC];
        hdr[0..8].copy_from_slice(&[0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1]);
        hdr[0x18..0x1A].copy_from_slice(&0x003Eu16.to_le_bytes());
        hdr[0x1A..0x1C].copy_from_slice(&3u16.to_le_bytes());
        hdr[0x1C..0x1E].copy_from_slice(&0xFFFEu16.to_le_bytes());
        hdr[0x1E..0x20].copy_from_slice(&9u16.to_le_bytes());
        hdr[0x20..0x22].copy_from_slice(&6u16.to_le_bytes());
        hdr[0x2C..0x30].copy_from_slice(&1u32.to_le_bytes());
        hdr[0x30..0x34].copy_from_slice(&dir_start.to_le_bytes());
        hdr[0x38..0x3C].copy_from_slice(&0u32.to_le_bytes());
        hdr[0x3C..0x40].copy_from_slice(&ENDOFCHAIN.to_le_bytes());
        hdr[0x44..0x48].copy_from_slice(&ENDOFCHAIN.to_le_bytes());
        hdr[0x4C..0x50].copy_from_slice(&fat_sector_idx.to_le_bytes());
        for i in 1..109 {
            hdr[0x4C + i * 4..0x50 + i * 4].copy_from_slice(&FREESECT.to_le_bytes());
        }

        hdr.extend_from_slice(&data_sectors);
        hdr
    }

    fn build_ww8_doc_fixture(encrypted: bool) -> Vec<u8> {
        let text_cp1252 = b"Hello Word\rSecond Line\r";
        let utf16_text = "Café \u{2014} 日本語\r";
        let utf16_bytes: Vec<u8> = utf16_text
            .encode_utf16()
            .flat_map(|u| u.to_le_bytes())
            .collect();

        let fc_text1 = 1024u32;
        let fc_text2 = 1536u32;
        let mut word_doc = vec![0u8; 4096];
        word_doc[fc_text1 as usize..fc_text1 as usize + text_cp1252.len()]
            .copy_from_slice(text_cp1252);
        word_doc[fc_text2 as usize..fc_text2 as usize + utf16_bytes.len()]
            .copy_from_slice(&utf16_bytes);

        // Chpx FKP on page 4 (offset 2048): bold on "Hello" (fc_text1..fc_text1+5)
        let fkp_off = 2048usize;
        word_doc[fkp_off + 511] = 1;
        word_doc[fkp_off..fkp_off + 4].copy_from_slice(&fc_text1.to_le_bytes());
        word_doc[fkp_off + 4..fkp_off + 8].copy_from_slice(&(fc_text1 + 5).to_le_bytes());
        word_doc[fkp_off + 8] = 16; // offset 32 in page
        word_doc[fkp_off + 32] = 3; // cb = 3 bytes
        word_doc[fkp_off + 33..fkp_off + 35].copy_from_slice(&0x0835u16.to_le_bytes());
        word_doc[fkp_off + 35] = 1; // bold = true

        // Papx FKP on page 5 (offset 2560): centered alignment on second line
        let pfkp_off = 2560usize;
        word_doc[pfkp_off + 511] = 1;
        word_doc[pfkp_off..pfkp_off + 4].copy_from_slice(&(fc_text1 + 11).to_le_bytes());
        word_doc[pfkp_off + 4..pfkp_off + 8]
            .copy_from_slice(&(fc_text1 + text_cp1252.len() as u32).to_le_bytes());
        word_doc[pfkp_off + 8] = 16; // offset 32
        word_doc[pfkp_off + 32] = 3; // cb=3 -> 2*3 = 6 bytes total
        word_doc[pfkp_off + 33..pfkp_off + 35].copy_from_slice(&0u16.to_le_bytes()); // istd 0
        word_doc[pfkp_off + 35..pfkp_off + 37].copy_from_slice(&0x2403u16.to_le_bytes()); // sprmPJc
        word_doc[pfkp_off + 37] = 1; // center

        // Build 1Table: Clx + PlcfbteChpx + PlcfbtePapx
        let mut table = Vec::new();
        let clx_fc = 0u32;
        table.push(0x02); // Pcdt
        let pcdt_len = 4 + 2 * 12;
        table.extend_from_slice(&(pcdt_len as u32).to_le_bytes());
        let cp1 = text_cp1252.len() as u32;
        let cp2 = cp1 + utf16_text.encode_utf16().count() as u32;
        table.extend_from_slice(&0u32.to_le_bytes());
        table.extend_from_slice(&cp1.to_le_bytes());
        table.extend_from_slice(&cp2.to_le_bytes());
        // Piece 0: compressed
        table.extend_from_slice(&0u16.to_le_bytes());
        table.extend_from_slice(&((fc_text1 * 2) | 0x4000_0000).to_le_bytes());
        table.extend_from_slice(&0u16.to_le_bytes());
        // Piece 1: UTF-16LE
        table.extend_from_slice(&0u16.to_le_bytes());
        table.extend_from_slice(&fc_text2.to_le_bytes());
        table.extend_from_slice(&0u16.to_le_bytes());
        let clx_lcb = table.len() as u32;

        let chpx_fc = table.len() as u32;
        table.extend_from_slice(&fc_text1.to_le_bytes());
        table.extend_from_slice(&(fc_text1 + 5).to_le_bytes());
        table.extend_from_slice(&4u32.to_le_bytes()); // page 4
        let chpx_lcb = table.len() as u32 - chpx_fc;

        let papx_fc = table.len() as u32;
        table.extend_from_slice(&(fc_text1 + 11).to_le_bytes());
        table.extend_from_slice(&(fc_text1 + text_cp1252.len() as u32).to_le_bytes());
        table.extend_from_slice(&5u32.to_le_bytes()); // page 5
        let papx_lcb = table.len() as u32 - papx_fc;

        // FIB Base + FibRgW97 + FibRgLw97 + FibRgFcLcb97
        word_doc[0..2].copy_from_slice(&0xA5ECu16.to_le_bytes());
        word_doc[2..4].copy_from_slice(&0x00C1u16.to_le_bytes());
        let flags: u16 = if encrypted { 0x0300 } else { 0x0200 };
        word_doc[0x0A..0x0C].copy_from_slice(&flags.to_le_bytes());
        word_doc[0x20..0x22].copy_from_slice(&14u16.to_le_bytes());
        let rg_lw = 0x22 + 28;
        word_doc[rg_lw..rg_lw + 2].copy_from_slice(&22u16.to_le_bytes());
        word_doc[rg_lw + 2 + 12..rg_lw + 2 + 16].copy_from_slice(&cp2.to_le_bytes());
        let rg_fc = rg_lw + 2 + 88;
        word_doc[rg_fc..rg_fc + 2].copy_from_slice(&93u16.to_le_bytes());
        let fc_base = rg_fc + 2;
        let write_fc = |buf: &mut [u8], idx: usize, fc: u32, lcb: u32| {
            buf[fc_base + idx * 8..fc_base + idx * 8 + 4].copy_from_slice(&fc.to_le_bytes());
            buf[fc_base + idx * 8 + 4..fc_base + idx * 8 + 8].copy_from_slice(&lcb.to_le_bytes());
        };
        write_fc(&mut word_doc, 12, chpx_fc, chpx_lcb);
        write_fc(&mut word_doc, 13, papx_fc, papx_lcb);
        write_fc(&mut word_doc, 33, clx_fc, clx_lcb);

        // Minimal SummaryInformation stream with Title "DocTitle"
        let mut sum = vec![0u8; 128];
        sum[0..2].copy_from_slice(&0xFFFEu16.to_le_bytes());
        sum[24..28].copy_from_slice(&1u32.to_le_bytes());
        sum[44..48].copy_from_slice(&48u32.to_le_bytes());
        sum[48..52].copy_from_slice(&80u32.to_le_bytes());
        sum[52..56].copy_from_slice(&1u32.to_le_bytes()); // 1 prop
        sum[56..60].copy_from_slice(&2u32.to_le_bytes()); // PID 2 = Title
        sum[60..64].copy_from_slice(&20u32.to_le_bytes()); // offset 20 from sec start (68)
        sum[68..72].copy_from_slice(&30u32.to_le_bytes()); // VT_LPSTR
        sum[72..76].copy_from_slice(&9u32.to_le_bytes());
        sum[76..85].copy_from_slice(b"DocTitle\0");

        build_synthetic_cfb(&[
            ("WordDocument", &word_doc),
            ("1Table", &table),
            ("\u{0005}SummaryInformation", &sum),
        ])
    }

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

    #[test]
    fn imports_synthetic_ww8_doc_with_formatting_unicode_and_metadata() {
        let doc_bytes = build_ww8_doc_fixture(false);
        assert!(sniff_doc_ole2_magic(&doc_bytes));

        let imp = DocImporter;
        assert_eq!(imp.format(), FormatId::Doc);
        assert!(imp.is_lossy());

        let res = imp
            .import(&doc_bytes, &ImportOptions::default())
            .expect("import synthetic ww8 doc");
        assert_eq!(res.format, FormatId::Doc);
        assert!(res.lossy_source);

        let body_text = collect_text(&res.package.main_part().root);
        assert!(body_text.contains("Hello Word"));
        assert!(body_text.contains("Second Line"));
        assert!(body_text.contains("Café — 日本語"));

        let core = read_core_properties(&res.package);
        assert_eq!(core.title.as_deref(), Some("DocTitle"));
    }

    #[test]
    fn rejects_encrypted_empty_oversized_cancelled_and_non_word_ole2() {
        let encrypted = build_ww8_doc_fixture(true);
        let err = import_doc_to_package(&encrypted, &ImportOptions::default()).unwrap_err();
        assert!(err.is_encrypted_document());

        let ooxml_enc =
            build_synthetic_cfb(&[("EncryptionInfo", b"enc"), ("EncryptedPackage", b"pkg")]);
        let err = import_doc_to_package(&ooxml_enc, &ImportOptions::default()).unwrap_err();
        assert!(err.is_encrypted_document());

        let xls = build_synthetic_cfb(&[("Workbook", b"abc")]);
        assert!(!sniff_doc_ole2_magic(&xls));
        assert!(matches!(
            import_doc_to_package(&xls, &ImportOptions::default()),
            Err(IoError::UnsupportedFormat(_))
        ));

        assert!(matches!(
            import_doc_to_package(b"", &ImportOptions::default()),
            Err(IoError::InvalidInput(_))
        ));

        let tiny = ResourceLimits {
            max_package_bytes: 32,
            ..ResourceLimits::DEFAULT
        };
        assert!(matches!(
            import_doc_to_package(
                &build_ww8_doc_fixture(false),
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
            import_doc_to_package(
                b"",
                &ImportOptions {
                    cancel,
                    ..ImportOptions::default()
                }
            )
            .unwrap_err(),
            IoError::Cancelled
        );
    }

    #[test]
    fn imports_ww6_fallback_and_rejects_cyclic_fat() {
        let mut word_doc = vec![0u8; 512];
        word_doc[0..2].copy_from_slice(&0xA5DCu16.to_le_bytes());
        word_doc[2..4].copy_from_slice(&0x0065u16.to_le_bytes());
        let msg = b"Legacy Word 6\r";
        word_doc[0x100..0x100 + msg.len()].copy_from_slice(msg);
        word_doc[0x18..0x1C].copy_from_slice(&0x100u32.to_le_bytes());
        word_doc[0x1C..0x20].copy_from_slice(&(0x100 + msg.len() as u32).to_le_bytes());
        let ww6 = build_synthetic_cfb(&[("WordDocument", &word_doc)]);
        let res = import_doc_to_package(&ww6, &ImportOptions::default()).expect("ww6");
        assert!(collect_text(&res.package.main_part().root).contains("Legacy Word 6"));

        let mut cyclic = build_ww8_doc_fixture(false);
        // Point directory sector chain back onto itself inside FAT (sector 0 -> sector 0).
        let fat_off = cyclic.len() - 512;
        cyclic[fat_off..fat_off + 4].copy_from_slice(&0u32.to_le_bytes());
        assert!(matches!(
            import_doc_to_package(&cyclic, &ImportOptions::default()),
            Err(IoError::Doc(_))
        ));
    }
}
