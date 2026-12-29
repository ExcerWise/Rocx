#![forbid(unsafe_code)]

#[path = "../../rocx-paint-ir/tests/common/m18_corpus.rs"]
mod m18_corpus;
#[path = "../../rocx-paint-ir/tests/common/m2_corpus.rs"]
mod m2_corpus;

mod pdf_export {
    use std::collections::BTreeMap;
    use std::io::{Cursor, Read};
    use std::sync::Arc;

    use rocx_contracts::{ImportWarningKind, ResourceLimits};
    use rocx_fonts::{DiscoveryMode, FontRegistry, ShapedTextMeasurer};
    use rocx_io::{
        CancellationToken, CodecCapabilities, ExportContext, ExportOptions, FormatId,
        FormatRegistry, IoError, PdfExportOptions, export_display_lists_to_pdf,
        export_document_to_pdf,
    };
    use rocx_layout::{LayoutOptions, layout_document_full};
    use rocx_paint_ir::painter::{PaintOptions, paint_document_layout};
    use rocx_paint_ir::{DisplayCommand, PageDisplayList, PositionedGlyph, Rgba8, kurbo};
    use rocx_store::{
        CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS, CONTENT_TYPE_STYLES,
        OPC_CONTENT_TYPES_NS, OPC_RELS_NS, OoxmlPackage, REL_TYPE_HYPERLINK,
        REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_SETTINGS, REL_TYPE_STYLES, WML_NS,
        write_zip_deterministic,
    };

    use super::{m2_corpus, m18_corpus};

    const R_NS: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
    const WP_NS: &str = "http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing";
    const A_NS: &str = "http://schemas.openxmlformats.org/drawingml/2006/main";
    const WPS_NS: &str = "http://schemas.microsoft.com/office/word/2010/wordprocessingShape";
    const CORE_CT: &str = "application/vnd.openxmlformats-package.core-properties+xml";
    const CORE_REL: &str =
        "http://schemas.openxmlformats.org/package/2006/relationships/metadata/core-properties";
    const CP_NS: &str = "http://schemas.openxmlformats.org/package/2006/metadata/core-properties";
    const DC_NS: &str = "http://purl.org/dc/elements/1.1/";
    const DCTERMS_NS: &str = "http://purl.org/dc/terms/";

    fn build_docx_package(
        doc_xml: &str,
        styles_xml: Option<&str>,
        core_xml: Option<&str>,
    ) -> OoxmlPackage {
        let default_styles = format!(
            r#"<w:styles xmlns:w="{WML_NS}">
                <w:style w:type="paragraph" w:default="1" w:styleId="Normal">
                    <w:name w:val="Normal"/>
                    <w:pPr><w:spacing w:after="0" w:line="240" w:lineRule="auto"/></w:pPr>
                    <w:rPr><w:rFonts w:ascii="Calibri" w:hAnsi="Calibri"/><w:sz w:val="22"/></w:rPr>
                </w:style>
                <w:style w:type="paragraph" w:styleId="Heading1">
                    <w:name w:val="heading 1"/>
                    <w:basedOn w:val="Normal"/>
                    <w:pPr><w:outlineLvl w:val="0"/></w:pPr>
                    <w:rPr><w:b/><w:sz w:val="32"/></w:rPr>
                </w:style>
                <w:style w:type="paragraph" w:styleId="Heading2">
                    <w:name w:val="heading 2"/>
                    <w:basedOn w:val="Normal"/>
                    <w:pPr><w:outlineLvl w:val="1"/></w:pPr>
                    <w:rPr><w:b/><w:sz w:val="26"/></w:rPr>
                </w:style>
            </w:styles>"#
        );
        let styles = styles_xml.unwrap_or(&default_styles);
        let settings_xml = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
        let core_override = if core_xml.is_some() {
            format!(r#"<Override PartName="/docProps/core.xml" ContentType="{CORE_CT}"/>"#)
        } else {
            String::new()
        };
        let core_rel = if core_xml.is_some() {
            format!(r#"<Relationship Id="rIdCore" Type="{CORE_REL}" Target="docProps/core.xml"/>"#)
        } else {
            String::new()
        };
        let ct = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/>{core_override}</Types>"#
        );
        let root_rels = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/>{core_rel}</Relationships>"#
        );
        let doc_rels = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rIdStyles" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rIdSettings" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/><Relationship Id="rIdLink" Type="{REL_TYPE_HYPERLINK}" Target="https://example.org/spec" TargetMode="External"/><Relationship Id="rIdBad" Type="{REL_TYPE_HYPERLINK}" Target="javascript:alert(1)" TargetMode="External"/></Relationships>"#
        );

        let mut parts: BTreeMap<String, Vec<u8>> = BTreeMap::new();
        parts.insert("[Content_Types].xml".to_owned(), ct.into_bytes());
        parts.insert("_rels/.rels".to_owned(), root_rels.into_bytes());
        parts.insert(
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.into_bytes(),
        );
        parts.insert("word/document.xml".to_owned(), doc_xml.as_bytes().to_vec());
        parts.insert("word/styles.xml".to_owned(), styles.as_bytes().to_vec());
        parts.insert("word/settings.xml".to_owned(), settings_xml.into_bytes());
        if let Some(core) = core_xml {
            parts.insert("docProps/core.xml".to_owned(), core.as_bytes().to_vec());
        }

        let borrowed: Vec<(String, &[u8])> = parts
            .iter()
            .map(|(k, v)| (k.clone(), v.as_slice()))
            .collect();
        let zip = write_zip_deterministic(&borrowed).expect("zip");
        OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT)
            .expect("open pkg")
            .0
    }

    fn adler32(data: &[u8]) -> u32 {
        let mut s1 = 1_u32;
        let mut s2 = 0_u32;
        for &b in data {
            s1 = (s1 + u32::from(b)) % 65_521;
            s2 = (s2 + s1) % 65_521;
        }
        (s2 << 16) | s1
    }

    fn crc32(data: &[u8]) -> u32 {
        let mut crc = 0xFFFF_FFFF_u32;
        for &b in data {
            crc ^= u32::from(b);
            for _ in 0..8 {
                let mask = (crc & 1).wrapping_neg();
                crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
            }
        }
        !crc
    }

    fn wrap_raw_deflate_as_zip(deflate: &[u8], crc: u32, uncomp_len: u32) -> Vec<u8> {
        let comp_len = deflate.len() as u32;
        let name = b"s";
        let mut out = Vec::with_capacity(90 + deflate.len());
        // Local file header
        out.extend_from_slice(&0x0403_4B50_u32.to_le_bytes());
        out.extend_from_slice(&20_u16.to_le_bytes());
        out.extend_from_slice(&0_u16.to_le_bytes());
        out.extend_from_slice(&8_u16.to_le_bytes());
        out.extend_from_slice(&0_u32.to_le_bytes());
        out.extend_from_slice(&crc.to_le_bytes());
        out.extend_from_slice(&comp_len.to_le_bytes());
        out.extend_from_slice(&uncomp_len.to_le_bytes());
        out.extend_from_slice(&(name.len() as u16).to_le_bytes());
        out.extend_from_slice(&0_u16.to_le_bytes());
        out.extend_from_slice(name);
        out.extend_from_slice(deflate);

        let cd_offset = out.len() as u32;
        // Central directory header
        out.extend_from_slice(&0x0201_4B50_u32.to_le_bytes());
        out.extend_from_slice(&20_u16.to_le_bytes());
        out.extend_from_slice(&20_u16.to_le_bytes());
        out.extend_from_slice(&0_u16.to_le_bytes());
        out.extend_from_slice(&8_u16.to_le_bytes());
        out.extend_from_slice(&0_u32.to_le_bytes());
        out.extend_from_slice(&crc.to_le_bytes());
        out.extend_from_slice(&comp_len.to_le_bytes());
        out.extend_from_slice(&uncomp_len.to_le_bytes());
        out.extend_from_slice(&(name.len() as u16).to_le_bytes());
        out.extend_from_slice(&0_u16.to_le_bytes());
        out.extend_from_slice(&0_u16.to_le_bytes());
        out.extend_from_slice(&0_u16.to_le_bytes());
        out.extend_from_slice(&0_u16.to_le_bytes());
        out.extend_from_slice(&0_u32.to_le_bytes());
        out.extend_from_slice(&0_u32.to_le_bytes());
        out.extend_from_slice(name);

        let cd_size = (out.len() as u32) - cd_offset;
        // End of central directory
        out.extend_from_slice(&0x0605_4B50_u32.to_le_bytes());
        out.extend_from_slice(&0_u16.to_le_bytes());
        out.extend_from_slice(&0_u16.to_le_bytes());
        out.extend_from_slice(&1_u16.to_le_bytes());
        out.extend_from_slice(&1_u16.to_le_bytes());
        out.extend_from_slice(&cd_size.to_le_bytes());
        out.extend_from_slice(&cd_offset.to_le_bytes());
        out.extend_from_slice(&0_u16.to_le_bytes());
        out
    }

    fn inflate_zlib_stream(zlib: &[u8]) -> Option<Vec<u8>> {
        if zlib.len() < 6 || (zlib[0] & 0x0F) != 8 {
            return None;
        }
        let header_len = if (zlib[1] & 0x20) != 0 { 6 } else { 2 };
        if zlib.len() < header_len + 4 {
            return None;
        }
        let expected_adler = u32::from_be_bytes([
            zlib[zlib.len() - 4],
            zlib[zlib.len() - 3],
            zlib[zlib.len() - 2],
            zlib[zlib.len() - 1],
        ]);
        let deflate = &zlib[header_len..zlib.len() - 4];

        // Pass 1: stream out decompressed bytes until deflate EOF.
        let wrapper1 = wrap_raw_deflate_as_zip(deflate, 0, u32::MAX);
        let mut archive1 = zip::ZipArchive::new(Cursor::new(wrapper1)).ok()?;
        let mut file1 = archive1.by_index(0).ok()?;
        let mut decoded = Vec::new();
        let mut buf = [0_u8; 4096];
        loop {
            match file1.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => decoded.extend_from_slice(&buf[..n]),
                Err(_) => break,
            }
        }
        if adler32(&decoded) != expected_adler {
            return None;
        }
        // Pass 2: verify exact CRC and length with zip reader.
        let wrapper2 = wrap_raw_deflate_as_zip(deflate, crc32(&decoded), decoded.len() as u32);
        let mut archive2 = zip::ZipArchive::new(Cursor::new(wrapper2)).ok()?;
        let mut file2 = archive2.by_index(0).ok()?;
        let mut verified = Vec::with_capacity(decoded.len());
        file2.read_to_end(&mut verified).ok()?;
        Some(verified)
    }

    fn extract_flate_text_streams(pdf_bytes: &[u8]) -> Vec<String> {
        let mut streams = Vec::new();
        let mut pos = 0;
        while let Some(stream_kw) = pdf_bytes[pos..]
            .windows(6)
            .position(|w| w == b"stream")
            .map(|rel| pos + rel)
        {
            let before = &pdf_bytes[pos..stream_kw];
            let valid_prefix =
                stream_kw == 0 || matches!(pdf_bytes[stream_kw - 1], b'\n' | b'\r' | b'>' | b' ');
            let mut data_start = stream_kw + 6;
            let has_eol = if pdf_bytes.get(data_start) == Some(&b'\r')
                && pdf_bytes.get(data_start + 1) == Some(&b'\n')
            {
                data_start += 2;
                true
            } else if pdf_bytes.get(data_start) == Some(&b'\n') {
                data_start += 1;
                true
            } else {
                false
            };
            if !valid_prefix || !has_eol {
                pos = stream_kw + 6;
                continue;
            }
            let Some(endstream) = pdf_bytes[data_start..]
                .windows(9)
                .position(|w| w == b"endstream")
                .map(|rel| data_start + rel)
            else {
                break;
            };
            let dict_start = before
                .windows(2)
                .rposition(|w| w == b"<<")
                .map_or(pos, |rel| pos + rel);
            let dict = &pdf_bytes[dict_start..stream_kw];

            let mut data_end = endstream;
            while data_end > data_start && matches!(pdf_bytes[data_end - 1], b'\n' | b'\r') {
                data_end -= 1;
            }
            let is_image = dict.windows(6).any(|w| w == b"/Image");
            let is_font_program = dict.windows(8).any(|w| w == b"/Length1");
            let is_flate = dict.windows(12).any(|w| w == b"/FlateDecode");
            let payload = &pdf_bytes[data_start..data_end];
            if !is_image && !is_font_program {
                let raw = if is_flate {
                    inflate_zlib_stream(payload)
                } else {
                    Some(payload.to_vec())
                };
                if let Some(bytes) = raw
                    && let Ok(text) = String::from_utf8(bytes)
                {
                    streams.push(text);
                }
            }
            pos = endstream + 9;
        }
        streams
    }

    fn parse_tounicode_cmap(streams: &[String]) -> BTreeMap<u16, String> {
        let mut map = BTreeMap::new();
        for s in streams {
            if !s.contains("begincmap") {
                continue;
            }
            let mut in_bfchar = false;
            let mut in_bfrange = false;
            for raw_line in s.lines() {
                let line = raw_line.trim();
                if line.ends_with("beginbfchar") {
                    in_bfchar = true;
                    continue;
                }
                if line == "endbfchar" {
                    in_bfchar = false;
                    continue;
                }
                if line.ends_with("beginbfrange") {
                    in_bfrange = true;
                    continue;
                }
                if line == "endbfrange" {
                    in_bfrange = false;
                    continue;
                }
                if in_bfchar {
                    let parts: Vec<&str> = line.split_whitespace().collect();
                    if parts.len() >= 2
                        && let (Some(cid), Some(uni)) =
                            (decode_hex_u16(parts[0]), decode_hex_utf16be(parts[1]))
                    {
                        map.insert(cid, uni);
                    }
                } else if in_bfrange {
                    let parts: Vec<&str> = line.split_whitespace().collect();
                    if parts.len() >= 3
                        && let (Some(lo), Some(hi), Some(base)) = (
                            decode_hex_u16(parts[0]),
                            decode_hex_u16(parts[1]),
                            decode_hex_u16(parts[2]),
                        )
                    {
                        for (offset, cid) in (lo..=hi).enumerate() {
                            if let Some(ch) = char::from_u32(u32::from(base) + offset as u32) {
                                map.insert(cid, ch.to_string());
                            }
                        }
                    }
                }
            }
        }
        map
    }

    fn decode_hex_u16(tok: &str) -> Option<u16> {
        let hex = tok.strip_prefix('<')?.strip_suffix('>')?;
        u16::from_str_radix(hex, 16).ok()
    }

    fn decode_hex_utf16be(tok: &str) -> Option<String> {
        let hex = tok.strip_prefix('<')?.strip_suffix('>')?;
        if hex.len() % 4 != 0 || hex.is_empty() {
            return None;
        }
        let mut units = Vec::with_capacity(hex.len() / 4);
        for chunk in hex.as_bytes().as_chunks::<4>().0 {
            let s = std::str::from_utf8(chunk).ok()?;
            units.push(u16::from_str_radix(s, 16).ok()?);
        }
        String::from_utf16(&units).ok()
    }

    fn decode_pdf_literal_bytes(bytes: &[u8], start: usize) -> Option<(Vec<u8>, usize)> {
        let mut out = Vec::new();
        let mut i = start + 1;
        let mut depth = 1usize;
        while i < bytes.len() {
            let b = bytes[i];
            if b == b'\\' && i + 1 < bytes.len() {
                i += 1;
                let esc = bytes[i];
                match esc {
                    b'n' => out.push(b'\n'),
                    b'r' => out.push(b'\r'),
                    b't' => out.push(b'\t'),
                    b'b' => out.push(0x08),
                    b'f' => out.push(0x0c),
                    b'(' | b')' | b'\\' => out.push(esc),
                    b'\r' => {
                        if bytes.get(i + 1) == Some(&b'\n') {
                            i += 1;
                        }
                    }
                    b'\n' => {}
                    b'0'..=b'7' => {
                        let mut val = esc - b'0';
                        for _ in 0..2 {
                            if let Some(&nxt) = bytes.get(i + 1)
                                && (b'0'..=b'7').contains(&nxt)
                            {
                                val = val.wrapping_mul(8).wrapping_add(nxt - b'0');
                                i += 1;
                            } else {
                                break;
                            }
                        }
                        out.push(val);
                    }
                    other => out.push(other),
                }
                i += 1;
                continue;
            }
            if b == b'(' {
                depth += 1;
                out.push(b);
                i += 1;
                continue;
            }
            if b == b')' {
                depth -= 1;
                i += 1;
                if depth == 0 {
                    return Some((out, i));
                }
                out.push(b);
                continue;
            }
            out.push(b);
            i += 1;
        }
        None
    }

    fn extract_pdf_text_via_cmaps(pdf_bytes: &[u8]) -> String {
        let streams = extract_flate_text_streams(pdf_bytes);
        let cmap = parse_tounicode_cmap(&streams);
        let mut extracted = String::new();
        for s in &streams {
            if s.contains("begincmap") || !s.contains("BT") {
                continue;
            }
            let bytes = s.as_bytes();
            let mut i = 0;
            while i < bytes.len() {
                if bytes[i] == b'(' {
                    if let Some((raw, next_i)) = decode_pdf_literal_bytes(bytes, i) {
                        for pair in raw.as_chunks::<2>().0 {
                            let cid = u16::from_be_bytes(*pair);
                            if let Some(uni) = cmap.get(&cid) {
                                extracted.push_str(uni);
                            }
                        }
                        i = next_i;
                        continue;
                    }
                } else if bytes[i] == b'<'
                    && bytes.get(i + 1) != Some(&b'<')
                    && let Some(end) = bytes[i + 1..].iter().position(|&b| b == b'>')
                {
                    let hex_slice = std::str::from_utf8(&bytes[i + 1..i + 1 + end]).unwrap_or("");
                    if hex_slice.len().is_multiple_of(4)
                        && hex_slice.bytes().all(|b| b.is_ascii_hexdigit())
                    {
                        for quad in hex_slice.as_bytes().as_chunks::<4>().0 {
                            if let Ok(qstr) = std::str::from_utf8(quad)
                                && let Ok(cid) = u16::from_str_radix(qstr, 16)
                                && let Some(uni) = cmap.get(&cid)
                            {
                                extracted.push_str(uni);
                            }
                        }
                    }
                    i += end + 2;
                    continue;
                }
                i += 1;
            }
        }
        extracted
    }

    fn corrupt_sfnt_table_bytes(ttf: &[u8], tag: [u8; 4]) -> Vec<u8> {
        let mut out = ttf.to_vec();
        if out.len() < 12 {
            return out;
        }
        let num_tables = usize::from(u16::from_be_bytes([out[4], out[5]]));
        for idx in 0..num_tables {
            let off = 12 + idx * 16;
            if off + 16 <= out.len() && out[off..off + 4] == tag {
                let tbl_off =
                    u32::from_be_bytes([out[off + 8], out[off + 9], out[off + 10], out[off + 11]])
                        as usize;
                let tbl_len = u32::from_be_bytes([
                    out[off + 12],
                    out[off + 13],
                    out[off + 14],
                    out[off + 15],
                ]) as usize;
                if let Some(slice) = out.get_mut(tbl_off..tbl_off.saturating_add(tbl_len)) {
                    slice.fill(0xFF);
                }
                break;
            }
        }
        out
    }

    #[test]
    fn krilla_subsetting_shrinks_pdf_and_preserves_searchable_text() {
        let doc_xml = format!(
            r#"<w:document xmlns:w="{WML_NS}">
              <w:body>
                <w:p><w:r><w:t>Hello Searchable Unicode Word Caf&#x00E9;</w:t></w:r></w:p>
              </w:body>
            </w:document>"#
        );
        let pkg = build_docx_package(&doc_xml, None, None);
        let fonts = FontRegistry::new(DiscoveryMode::BundledOnly);
        let measurer =
            ShapedTextMeasurer::new(Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly)));
        let layout =
            layout_document_full(&pkg, &measurer, None, &LayoutOptions::default()).expect("layout");
        let ctx = ExportContext {
            package: &pkg,
            layout: Some(&layout),
            fonts: Some(&fonts),
        };
        let (pdf_bytes, warnings) =
            export_document_to_pdf(&ctx, &ExportOptions::default()).expect("export pdf");
        assert!(warnings.is_empty(), "unexpected warnings: {warnings:?}");
        assert!(pdf_bytes.starts_with(b"%PDF-1."));
        assert!(pdf_bytes.windows(5).any(|w| w == b"%%EOF"));

        let ascii = String::from_utf8_lossy(&pdf_bytes);
        assert!(
            ascii.contains("/Subtype /Type0") || ascii.contains("/Subtype/Type0"),
            "expected Type0 font"
        );
        assert!(ascii.contains("/CIDFontType"), "expected CIDFont");
        assert!(ascii.contains("/ToUnicode"), "expected ToUnicode CMap");

        let extracted = extract_pdf_text_via_cmaps(&pdf_bytes);
        assert!(
            extracted.contains("Searchable") && extracted.contains("Café"),
            "extracted text missing expected Unicode words: {extracted:?}"
        );

        // Full M2 corpus: CID subsetting must shrink output well below 600 KiB vs ~2.48 MiB outline PDF.
        let corpus_bytes = m2_corpus::build_m2_corpus_docx_bytes();
        let corpus_pkg = OoxmlPackage::from_bytes(&corpus_bytes, &ResourceLimits::DEFAULT)
            .expect("open m2 corpus")
            .0;
        let corpus_layout =
            layout_document_full(&corpus_pkg, &measurer, None, &LayoutOptions::default())
                .expect("layout corpus");
        let corpus_painted = paint_document_layout(
            &corpus_layout,
            &corpus_pkg,
            &fonts,
            &PaintOptions::default(),
        )
        .expect("paint corpus");
        let outlined_pdf =
            export_display_lists_to_pdf(&corpus_painted, &fonts).expect("outline pdf");
        let corpus_ctx = ExportContext {
            package: &corpus_pkg,
            layout: Some(&corpus_layout),
            fonts: Some(&fonts),
        };
        let (subset_pdf, _) =
            export_document_to_pdf(&corpus_ctx, &ExportOptions::default()).expect("subset pdf");
        assert!(
            subset_pdf.len() < 600 * 1024,
            "CID subsetted M2 corpus PDF should be < 600 KiB, got {} bytes",
            subset_pdf.len()
        );
        assert!(
            subset_pdf.len() * 3 < outlined_pdf.len(),
            "subset PDF ({}) should be dramatically smaller than outlined PDF ({})",
            subset_pdf.len(),
            outlined_pdf.len()
        );
    }

    #[test]
    fn faux_bold_and_italic_render_without_dropping_synthesis() {
        let mut fonts = FontRegistry::new(DiscoveryMode::BundledOnly);
        let default_key = fonts
            .resolve(&rocx_fonts::FontResolveQuery {
                family: "Carlito",
                weight: rocx_fonts::FontWeight::NORMAL,
                italic: false,
                fallback_chain: &[],
            })
            .expect("default bundled font")
            .key;
        let (regular_data, face_idx) = fonts.face_data(default_key).expect("font bytes");
        let regular_bytes = (*regular_data.into_shared_bytes()).as_ref().to_vec();
        fonts
            .register_font_bytes(Some("FauxSynthOnly"), regular_bytes, face_idx)
            .expect("register faux-only family");

        let make_doc = |bold_italic: bool| {
            let rpr = if bold_italic {
                r#"<w:rPr><w:rFonts w:ascii="FauxSynthOnly" w:hAnsi="FauxSynthOnly"/><w:b/><w:i/><w:sz w:val="28"/></w:rPr>"#
            } else {
                r#"<w:rPr><w:rFonts w:ascii="FauxSynthOnly" w:hAnsi="FauxSynthOnly"/><w:sz w:val="28"/></w:rPr>"#
            };
            let xml = format!(
                r#"<w:document xmlns:w="{WML_NS}">
                  <w:body><w:p><w:r>{rpr}<w:t>Synthesized Faux Style</w:t></w:r></w:p></w:body>
                </w:document>"#
            );
            build_docx_package(&xml, None, None)
        };

        let fonts_arc = Arc::new(fonts);
        let measurer = ShapedTextMeasurer::new(Arc::clone(&fonts_arc));

        let plain_pkg = make_doc(false);
        let plain_layout =
            layout_document_full(&plain_pkg, &measurer, None, &LayoutOptions::default())
                .expect("plain layout");
        let styled_pkg = make_doc(true);
        let styled_layout =
            layout_document_full(&styled_pkg, &measurer, None, &LayoutOptions::default())
                .expect("styled layout");

        let (plain_pdf, _) = export_document_to_pdf(
            &ExportContext {
                package: &plain_pkg,
                layout: Some(&plain_layout),
                fonts: Some(fonts_arc.as_ref()),
            },
            &ExportOptions::default(),
        )
        .expect("export plain");
        let (styled_pdf, _) = export_document_to_pdf(
            &ExportContext {
                package: &styled_pkg,
                layout: Some(&styled_layout),
                fonts: Some(fonts_arc.as_ref()),
            },
            &ExportOptions::default(),
        )
        .expect("export styled");

        assert!(styled_pdf.starts_with(b"%PDF-1."));
        assert!(styled_pdf.windows(5).any(|w| w == b"%%EOF"));
        assert_ne!(
            plain_pdf, styled_pdf,
            "faux bold + italic synthesis must produce visually/geometrically distinct PDF output"
        );
    }

    #[test]
    fn unsubsettable_font_falls_back_to_outlines_bounded() {
        let mut fonts = FontRegistry::new(DiscoveryMode::BundledOnly);
        let default_key = fonts
            .resolve(&rocx_fonts::FontResolveQuery {
                family: "Carlito",
                weight: rocx_fonts::FontWeight::NORMAL,
                italic: false,
                fallback_chain: &[],
            })
            .expect("default bundled font")
            .key;
        let (regular_data, face_idx) = fonts.face_data(default_key).expect("font bytes");
        let raw_bytes = (*regular_data.into_shared_bytes()).as_ref().to_vec();
        let broken_subset_ttf = corrupt_sfnt_table_bytes(&raw_bytes, *b"loca");
        fonts
            .register_font_bytes(Some("BrokenSubsetFont"), broken_subset_ttf, face_idx)
            .expect("register modified font");

        let doc_xml = format!(
            r#"<w:document xmlns:w="{WML_NS}">
              <w:body>
                <w:p><w:r><w:rPr><w:rFonts w:ascii="BrokenSubsetFont" w:hAnsi="BrokenSubsetFont"/><w:sz w:val="24"/></w:rPr><w:t>Fallback</w:t></w:r></w:p>
              </w:body>
            </w:document>"#
        );
        let pkg = build_docx_package(&doc_xml, None, None);
        let fonts_arc = Arc::new(fonts);
        let measurer = ShapedTextMeasurer::new(Arc::clone(&fonts_arc));
        let layout =
            layout_document_full(&pkg, &measurer, None, &LayoutOptions::default()).expect("layout");
        let ctx = ExportContext {
            package: &pkg,
            layout: Some(&layout),
            fonts: Some(fonts_arc.as_ref()),
        };

        // With retry budget > 0, krilla's KrillaError::Font triggers bounded outline fallback + Loss warning.
        let (pdf_bytes, warnings) =
            export_document_to_pdf(&ctx, &ExportOptions::default()).expect("fallback succeeds");
        assert!(pdf_bytes.starts_with(b"%PDF-1."));
        assert!(pdf_bytes.windows(5).any(|w| w == b"%%EOF"));
        assert!(
            warnings
                .iter()
                .any(|w| w.kind == ImportWarningKind::Loss && w.message.contains("outline")),
            "expected ImportWarningKind::Loss about outline fallback, got: {warnings:?}"
        );

        // With retry budget = 0, unsubsettable font must return PdfExport error.
        let mut zero_retry_opts = ExportOptions::default();
        zero_retry_opts.pdf.max_font_outline_retries = 0;
        assert!(matches!(
            export_document_to_pdf(&ctx, &zero_retry_opts),
            Err(IoError::PdfExport(_))
        ));
    }

    #[test]
    fn emits_metadata_links_toc_outline_and_structure_tags() {
        let core_xml = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
            <cp:coreProperties xmlns:cp="{CP_NS}" xmlns:dc="{DC_NS}" xmlns:dcterms="{DCTERMS_NS}">
              <dc:title>Quarterly Report</dc:title>
              <dc:creator>Ada Lovelace</dc:creator>
              <dc:subject>Engineering Review</dc:subject>
              <cp:keywords>rust, docx, pdf</cp:keywords>
              <dc:description>Summary description</dc:description>
            </cp:coreProperties>"#
        );
        let doc_xml = format!(
            r#"<w:document xmlns:w="{WML_NS}" xmlns:r="{R_NS}" xmlns:wp="{WP_NS}" xmlns:a="{A_NS}" xmlns:wps="{WPS_NS}">
              <w:body>
                <w:p>
                  <w:pPr><w:pStyle w:val="Heading1"/></w:pPr>
                  <w:bookmarkStart w:id="0" w:name="anchor_one"/>
                  <w:r><w:t>Chapter One</w:t></w:r>
                  <w:bookmarkEnd w:id="0"/>
                </w:p>
                <w:p>
                  <w:pPr><w:pStyle w:val="Heading2"/></w:pPr>
                  <w:r><w:t>Section Two</w:t></w:r>
                </w:p>
                <w:p>
                  <w:r><w:t>Visit </w:t></w:r>
                  <w:hyperlink r:id="rIdLink"><w:r><w:t>Spec</w:t></w:r></w:hyperlink>
                  <w:r><w:t> or jump </w:t></w:r>
                  <w:hyperlink w:anchor="anchor_one"><w:r><w:t>Top</w:t></w:r></w:hyperlink>
                  <w:hyperlink r:id="rIdBad"><w:r><w:t>Blocked</w:t></w:r></w:hyperlink>
                </w:p>
                <w:tbl>
                  <w:tblGrid><w:gridCol w:w="3000"/><w:gridCol w:w="3000"/></w:tblGrid>
                  <w:tr>
                    <w:trPr><w:tblHeader/></w:trPr>
                    <w:tc><w:p><w:r><w:t>Header</w:t></w:r></w:p></w:tc>
                    <w:tc><w:p><w:r><w:t>Metric</w:t></w:r></w:p></w:tc>
                  </w:tr>
                  <w:tr>
                    <w:tc><w:p><w:r><w:t>Latency</w:t></w:r></w:p></w:tc>
                    <w:tc><w:p><w:r><w:t>4ms</w:t></w:r></w:p></w:tc>
                  </w:tr>
                </w:tbl>
                <w:p>
                  <w:r>
                    <w:drawing>
                      <wp:inline>
                        <wp:extent cx="457200" cy="457200"/>
                        <wp:docPr id="1" name="Shape" descr="Pipeline Chart"/>
                        <a:graphic><a:graphicData uri="{WPS_NS}"><wps:wsp><wps:cNvSpPr/><wps:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="457200" cy="457200"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom><a:solidFill><a:srgbClr val="336699"/></a:solidFill></wps:spPr></wps:wsp></a:graphicData></a:graphic>
                      </wp:inline>
                    </w:drawing>
                  </w:r>
                </w:p>
              </w:body>
            </w:document>"#
        );

        let pkg = build_docx_package(&doc_xml, None, Some(&core_xml));
        let fonts = FontRegistry::new(DiscoveryMode::BundledOnly);
        let measurer =
            ShapedTextMeasurer::new(Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly)));
        let layout =
            layout_document_full(&pkg, &measurer, None, &LayoutOptions::default()).expect("layout");
        let ctx = ExportContext {
            package: &pkg,
            layout: Some(&layout),
            fonts: Some(&fonts),
        };
        let (pdf_bytes, _) =
            export_document_to_pdf(&ctx, &ExportOptions::default()).expect("export");
        let ascii = String::from_utf8_lossy(&pdf_bytes);

        assert!(ascii.contains("/Title") && ascii.contains("Quarterly Report"));
        assert!(ascii.contains("Ada Lovelace"));
        assert!(
            ascii.contains("/URI (https://example.org/spec)")
                || ascii.contains("/URI(https://example.org/spec)")
        );
        assert!(
            !ascii.contains("javascript:alert"),
            "javascript link must be sanitized away"
        );
        assert!(ascii.contains("/Outlines"), "expected /Outlines in PDF");
        assert!(
            ascii.contains("/StructTreeRoot"),
            "expected /StructTreeRoot in tagged PDF"
        );
        assert!(ascii.contains("/H1"), "expected H1 structure tag");
        assert!(ascii.contains("/H2"), "expected H2 structure tag");
        assert!(ascii.contains("/Table"), "expected Table structure tag");
        assert!(ascii.contains("/Figure"), "expected Figure structure tag");
        assert!(ascii.contains("/Link"), "expected Link structure tag");

        // Explicit PdfExportOptions override core.xml metadata.
        let override_opts = ExportOptions {
            pdf: PdfExportOptions {
                title: Some("Overridden PDF Title".to_owned()),
                language: Some("en-US".to_owned()),
                ..PdfExportOptions::default()
            },
            ..ExportOptions::default()
        };
        let (overridden_bytes, _) =
            export_document_to_pdf(&ctx, &override_opts).expect("export override");
        let overridden_ascii = String::from_utf8_lossy(&overridden_bytes);
        assert!(overridden_ascii.contains("Overridden PDF Title"));
    }

    #[test]
    fn honors_cancellation_and_exports_via_builtin_registry() {
        let doc_xml = format!(
            r#"<w:document xmlns:w="{WML_NS}">
              <w:body><w:p><w:r><w:t>Registry Check</w:t></w:r></w:p></w:body>
            </w:document>"#
        );
        let pkg = build_docx_package(&doc_xml, None, None);
        let ctx = ExportContext {
            package: &pkg,
            layout: None,
            fonts: None,
        };

        let registry = FormatRegistry::with_builtin_codecs();
        assert_eq!(
            registry.capabilities(&FormatId::Pdf),
            CodecCapabilities {
                can_import: true,
                can_export: true,
                lossy_import: true,
                lossy_export: true,
            }
        );

        let artifact = registry
            .export_bytes(&FormatId::Pdf, &ctx, &ExportOptions::default())
            .expect("export via builtin registry");
        assert_eq!(artifact.format, FormatId::Pdf);
        assert!(artifact.bytes.starts_with(b"%PDF-1."));
        assert!(artifact.bytes.windows(5).any(|w| w == b"%%EOF"));

        let cancelled = CancellationToken::new();
        cancelled.cancel();
        let cancel_opts = ExportOptions {
            cancel: cancelled,
            ..ExportOptions::default()
        };
        assert!(matches!(
            registry.export_bytes(&FormatId::Pdf, &ctx, &cancel_opts),
            Err(IoError::Cancelled)
        ));

        // Direct empty display-list rejection still returns IoError::PdfExport cleanly.
        let empty_lists: Vec<PageDisplayList> = Vec::new();
        let fonts = FontRegistry::new(DiscoveryMode::BundledOnly);
        assert!(matches!(
            export_display_lists_to_pdf(&empty_lists, &fonts),
            Err(IoError::PdfExport(_))
        ));

        let mut tiny = PageDisplayList::new(0, 200.0, 200.0).unwrap();
        tiny.push(DisplayCommand::FillRect {
            rect: kurbo::Rect::new(0.0, 0.0, 10.0, 10.0),
            color: Rgba8::BLACK,
        });
        tiny.push(DisplayCommand::DrawGlyphRun {
            font_key: 1,
            size_pt: 12.0,
            color: Rgba8::BLACK,
            glyphs: vec![PositionedGlyph {
                glyph_id: 1,
                x: 10.0,
                y: 20.0,
            }],
        });
        let raw = export_display_lists_to_pdf(&[tiny], &fonts).expect("raw display list pdf");
        assert!(raw.starts_with(b"%PDF-1."));
    }

    #[test]
    fn decodes_core_xml_entities_cdata_and_propagates_language_to_tag_tree() {
        let core_xml = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
            <cp:coreProperties xmlns:cp="{CP_NS}" xmlns:dc="{DC_NS}" xmlns:dcterms="{DCTERMS_NS}">
              <dc:title>R&amp;D &#x00E9;dition <![CDATA[<2026>]]></dc:title>
              <dc:creator>Ada &amp; Grace</dc:creator>
              <dc:language>  fr-FR  </dc:language>
            </cp:coreProperties>"#
        );
        let doc_xml = format!(
            r#"<w:document xmlns:w="{WML_NS}">
              <w:body><w:p><w:r><w:t>Bonjour</w:t></w:r></w:p></w:body>
            </w:document>"#
        );
        let pkg = build_docx_package(&doc_xml, None, Some(&core_xml));
        let ctx = ExportContext {
            package: &pkg,
            layout: None,
            fonts: None,
        };
        let (pdf_bytes, _) =
            export_document_to_pdf(&ctx, &ExportOptions::default()).expect("export");
        let text = String::from_utf8_lossy(&pdf_bytes);
        // Language must appear BOTH on Document Catalog and on Document root StructElem.
        let lang_count =
            text.matches("/Lang(fr-FR)").count() + text.matches("/Lang (fr-FR)").count();
        assert!(
            lang_count >= 2,
            "expected /Lang(fr-FR) on both Catalog and TagTree Document node, found {lang_count}"
        );
        assert!(
            text.contains("Ada &amp; Grace") || text.contains("Ada & Grace"),
            "expected decoded &amp; in PDF author metadata"
        );
        assert!(
            text.contains("R&amp;D édition &lt;2026&gt;")
                || text.contains("R&D édition <2026>")
                || (text.contains("R&amp;D")
                    && text.contains("édition")
                    && text.contains("&lt;2026&gt;")),
            "expected full decoded title (entities + CDATA) in PDF metadata"
        );
    }

    #[test]
    fn export_using_ctx_fonts_without_layout_preserves_custom_font_keys() {
        let mut fonts = FontRegistry::new(DiscoveryMode::BundledOnly);
        let mono_key = fonts
            .resolve(&rocx_fonts::FontResolveQuery {
                family: "Liberation Mono",
                weight: rocx_fonts::FontWeight::NORMAL,
                italic: false,
                fallback_chain: &[],
            })
            .expect("Liberation Mono")
            .key;
        let (data, face_idx) = fonts.face_data(mono_key).expect("mono data");
        let bytes = (*data.into_shared_bytes()).as_ref().to_vec();
        fonts
            .register_font_bytes(Some("UniqueMonoBrand"), bytes, face_idx)
            .expect("register custom family");

        let doc_xml = format!(
            r#"<w:document xmlns:w="{WML_NS}">
              <w:body>
                <w:p><w:r><w:rPr><w:rFonts w:ascii="UniqueMonoBrand" w:hAnsi="UniqueMonoBrand"/><w:sz w:val="24"/></w:rPr><w:t>CustomCtxPayload</w:t></w:r></w:p>
              </w:body>
            </w:document>"#
        );
        let pkg = build_docx_package(&doc_xml, None, None);
        let ctx = ExportContext {
            package: &pkg,
            layout: None,
            fonts: Some(&fonts),
        };
        let (pdf_bytes, warnings) =
            export_document_to_pdf(&ctx, &ExportOptions::default()).expect("export with ctx.fonts");
        assert!(warnings.is_empty(), "unexpected warnings: {warnings:?}");
        let ascii = String::from_utf8_lossy(&pdf_bytes);
        assert!(
            ascii.contains("/Subtype/Type0") || ascii.contains("/Subtype /Type0"),
            "expected CID subset embedding for custom font in ctx.fonts"
        );
        assert!(
            ascii.contains("LiberationMono"),
            "layout must resolve UniqueMonoBrand via ctx.fonts instead of falling back to Carlito"
        );
        let extracted = extract_pdf_text_via_cmaps(&pdf_bytes);
        assert!(
            extracted.contains("CustomCtxPayload"),
            "expected CustomCtxPayload in extracted PDF text, got: {extracted:?}"
        );
    }

    #[test]
    fn pdf_export_emits_valid_acroform_widgets_and_keeps_non_form_pdfs_identical() {
        use hayro_syntax::Pdf;
        use hayro_syntax::object::{Array, Dict, Name};
        use rocx_store::W14_NS;

        // 1) Plain non-form .docx produces byte-identical PDFs for interactive_forms: true vs false.
        let plain_doc = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p><w:r><w:t>Plain document without form fields.</w:t></w:r></w:p>
            </w:body></w:document>"#
        );
        let plain_pkg = build_docx_package(&plain_doc, None, None);
        let plain_ctx = ExportContext {
            package: &plain_pkg,
            layout: None,
            fonts: None,
        };
        let opts_on = ExportOptions {
            pdf: PdfExportOptions {
                interactive_forms: true,
                ..PdfExportOptions::default()
            },
            ..ExportOptions::default()
        };
        let opts_off = ExportOptions {
            pdf: PdfExportOptions {
                interactive_forms: false,
                ..PdfExportOptions::default()
            },
            ..ExportOptions::default()
        };
        let (plain_pdf_on, _) = export_document_to_pdf(&plain_ctx, &opts_on).expect("plain on");
        let (plain_pdf_off, _) = export_document_to_pdf(&plain_ctx, &opts_off).expect("plain off");
        assert_eq!(
            plain_pdf_on, plain_pdf_off,
            "non-form PDFs must have 0-byte difference when interactive_forms is toggled"
        );
        assert!(PdfExportOptions::default().interactive_forms);

        // 2) Form .docx with body + table-cell SDTs produces valid /AcroForm and /Widget annotations.
        let form_doc = format!(
            r#"<w:document xmlns:w="{WML_NS}" xmlns:w14="{W14_NS}">
              <w:body>
                <w:p>
                  <w:r><w:t xml:space="preserve">Name: </w:t></w:r>
                  <w:sdt>
                    <w:sdtPr><w:alias w:val="FullName"/><w:tag w:val="name"/><w:tabIndex w:val="1"/><w:text/></w:sdtPr>
                    <w:sdtContent><w:r><w:t>Ada Lovelace</w:t></w:r></w:sdtContent>
                  </w:sdt>
                </w:p>
                <w:tbl>
                  <w:tr>
                    <w:tc>
                      <w:p>
                        <w:sdt>
                          <w:sdtPr>
                            <w:alias w:val="Accept"/>
                            <w:tabIndex w:val="2"/>
                            <w14:checkbox><w14:checked w14:val="1"/></w14:checkbox>
                          </w:sdtPr>
                          <w:sdtContent><w:r><w:t>☒</w:t></w:r></w:sdtContent>
                        </w:sdt>
                      </w:p>
                    </w:tc>
                    <w:tc>
                      <w:p>
                        <w:sdt>
                          <w:sdtPr>
                            <w:alias w:val="Plan"/>
                            <w:tabIndex w:val="3"/>
                            <w:dropDownList>
                              <w:listItem w:displayText="Starter" w:value="starter"/>
                              <w:listItem w:displayText="Pro" w:value="pro"/>
                            </w:dropDownList>
                          </w:sdtPr>
                          <w:sdtContent><w:r><w:t>Pro</w:t></w:r></w:sdtContent>
                        </w:sdt>
                      </w:p>
                    </w:tc>
                  </w:tr>
                </w:tbl>
              </w:body>
            </w:document>"#
        );
        let form_pkg = build_docx_package(&form_doc, None, None);
        let form_ctx = ExportContext {
            package: &form_pkg,
            layout: None,
            fonts: None,
        };
        let (form_pdf, _) = export_document_to_pdf(&form_ctx, &opts_on).expect("form pdf on");
        let parsed = Pdf::new(Arc::new(form_pdf)).expect("hayro-syntax parses incremental PDF");
        let catalog: Dict<'_> = parsed
            .xref()
            .get(parsed.xref().root_id())
            .expect("Catalog dict");
        let acroform: Dict<'_> = catalog.get(b"AcroForm").expect("/AcroForm dictionary");
        assert_eq!(acroform.get::<bool>(b"NeedAppearances"), Some(true));
        let fields: Array<'_> = acroform.get(b"Fields").expect("/Fields array");
        assert_eq!(fields.raw_iter().count(), 3);

        let page0 = &parsed.pages()[0];
        let annots: Array<'_> = page0.raw().get(b"Annots").expect("page /Annots");
        let mut fts = Vec::new();
        for annot in annots.iter::<Dict<'_>>() {
            if annot.get::<Name<'_>>(b"Subtype").as_deref() == Some(b"Widget") {
                let ft = annot
                    .get::<Name<'_>>(b"FT")
                    .map(|n| n.as_str().to_owned())
                    .unwrap_or_default();
                if ft == "Ch" {
                    let opts: Array<'_> = annot.get(b"Opt").expect("/Ch widget has /Opt");
                    assert_eq!(opts.raw_iter().count(), 2);
                }
                fts.push(ft);
            }
        }
        assert!(fts.contains(&"Tx".to_owned()));
        assert!(fts.contains(&"Btn".to_owned()));
        assert!(fts.contains(&"Ch".to_owned()));
    }

    #[test]
    fn pdf_export_acroform_handles_multipage_links_combobox_date_locked_and_coordinates() {
        use hayro_syntax::Pdf;
        use hayro_syntax::object::{Array, Dict, Name, ObjRef};
        use rocx_store::W14_NS;

        let doc_xml = format!(
            r#"<w:document xmlns:w="{WML_NS}" xmlns:w14="{W14_NS}" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">
              <w:body>
                <w:p>
                  <w:bookmarkStart w:id="0" w:name="top"/><w:bookmarkEnd w:id="0"/>
                  <w:hyperlink w:anchor="top"><w:r><w:t>Bookmark </w:t></w:r></w:hyperlink>
                  <w:sdt>
                    <w:sdtPr>
                      <w:alias w:val="LockedField"/>
                      <w:lock w:val="contentLocked"/>
                      <w:tabIndex w:val="1"/>
                      <w:text/>
                    </w:sdtPr>
                    <w:sdtContent><w:r><w:t>Café</w:t></w:r></w:sdtContent>
                  </w:sdt>
                </w:p>
                <w:p><w:r><w:br w:type="page"/></w:r></w:p>
                <w:p>
                  <w:sdt>
                    <w:sdtPr>
                      <w:alias w:val="Combo"/>
                      <w:tabIndex w:val="2"/>
                      <w:comboBox>
                        <w:listItem w:displayText="Alpha" w:value="alpha"/>
                      </w:comboBox>
                    </w:sdtPr>
                    <w:sdtContent><w:r><w:t>Alpha</w:t></w:r></w:sdtContent>
                  </w:sdt>
                  <w:r><w:t xml:space="preserve"> </w:t></w:r>
                  <w:sdt>
                    <w:sdtPr>
                      <w:alias w:val="Due"/>
                      <w:tabIndex w:val="3"/>
                      <w:date w:fullDate="2026-11-27T00:00:00Z"><w:dateFormat w:val="yyyy-MM-dd"/></w:date>
                    </w:sdtPr>
                    <w:sdtContent><w:r><w:t>2026-11-27</w:t></w:r></w:sdtContent>
                  </w:sdt>
                </w:p>
              </w:body>
            </w:document>"#
        );
        let pkg = build_docx_package(&doc_xml, None, None);
        let ctx = ExportContext {
            package: &pkg,
            layout: None,
            fonts: None,
        };
        let opts = ExportOptions::default();
        let (bytes, _) = export_document_to_pdf(&ctx, &opts).expect("multipage form pdf");
        let parsed = Pdf::new(Arc::new(bytes.clone())).expect("parse multipage form pdf");
        assert_eq!(parsed.pages().len(), 2);

        let catalog: Dict<'_> = parsed.xref().get(parsed.xref().root_id()).expect("catalog");
        let acroform: Dict<'_> = catalog.get(b"AcroForm").expect("acroform");
        let fields: Array<'_> = acroform.get(b"Fields").expect("fields");
        assert_eq!(fields.raw_iter().count(), 3);

        // Verify page 1 preserves existing /Link alongside /Widget and valid PDF coords.
        let p0_annots: Array<'_> = parsed.pages()[0].raw().get(b"Annots").expect("p0 annots");
        let mut p0_links = 0usize;
        let mut p0_widgets = 0usize;
        for a in p0_annots.iter::<Dict<'_>>() {
            match a.get::<Name<'_>>(b"Subtype").as_deref() {
                Some(b"Link") => p0_links += 1,
                Some(b"Widget") => {
                    p0_widgets += 1;
                    assert_eq!(a.get::<u32>(b"Ff"), Some(1));
                    let rect: hayro_syntax::object::Rect = a.get(b"Rect").expect("widget rect");
                    assert!(rect.x0 >= 0.0 && rect.x1 > rect.x0 && rect.x1 <= 612.0);
                    assert!(rect.y0 >= 0.0 && rect.y1 > rect.y0 && rect.y1 <= 792.0);
                    let _ = ObjRef::new(1, 0);
                }
                _ => {}
            }
        }
        assert_eq!(p0_links, 1);
        assert_eq!(p0_widgets, 1);

        // Verify page 2 has ComboBox (/Ff = 393216) and Date (/FT /Tx).
        let p1_annots: Array<'_> = parsed.pages()[1].raw().get(b"Annots").expect("p1 annots");
        let mut saw_combo = false;
        let mut saw_date_tx = false;
        for a in p1_annots.iter::<Dict<'_>>() {
            if a.get::<Name<'_>>(b"Subtype").as_deref() == Some(b"Widget") {
                match a.get::<Name<'_>>(b"FT").as_deref() {
                    Some(b"Ch") => {
                        assert_eq!(a.get::<u32>(b"Ff"), Some((1 << 17) | (1 << 18)));
                        saw_combo = true;
                    }
                    Some(b"Tx") => {
                        saw_date_tx = true;
                    }
                    _ => {}
                }
            }
        }
        assert!(saw_combo && saw_date_tx);

        // Disabling interactive_forms omits /AcroForm even when forms exist.
        let opts_off = ExportOptions {
            pdf: PdfExportOptions {
                interactive_forms: false,
                ..PdfExportOptions::default()
            },
            ..ExportOptions::default()
        };
        let (no_form_bytes, _) = export_document_to_pdf(&ctx, &opts_off).expect("no form pdf");
        let parsed_off = Pdf::new(Arc::new(no_form_bytes)).expect("parse disabled");
        let cat_off: Dict<'_> = parsed_off.xref().get(parsed_off.xref().root_id()).unwrap();
        assert!(!cat_off.contains_key(b"AcroForm"));
    }

    #[test]
    fn pdf_export_acroform_covers_headers_footers_notes_choice_export_values_and_multiline_block_sdts()
     {
        use hayro_syntax::Pdf;
        use hayro_syntax::object::{Array, Dict, Name, String as PdfStr};
        use rocx_store::{
            CONTENT_TYPE_ENDNOTES, CONTENT_TYPE_FOOTER, CONTENT_TYPE_FOOTNOTES,
            CONTENT_TYPE_HEADER, REL_TYPE_ENDNOTES, REL_TYPE_FOOTER, REL_TYPE_FOOTNOTES,
            REL_TYPE_HEADER, W14_NS,
        };

        let hdr_xml = format!(
            r#"<w:hdr xmlns:w="{WML_NS}">
              <w:p>
                <w:sdt>
                  <w:sdtPr><w:tag w:val="hdr_field"/><w:text/></w:sdtPr>
                  <w:sdtContent><w:r><w:t>HeaderText</w:t></w:r></w:sdtContent>
                </w:sdt>
              </w:p>
            </w:hdr>"#
        );
        let ftr_xml = format!(
            r#"<w:ftr xmlns:w="{WML_NS}" xmlns:w14="{W14_NS}">
              <w:p>
                <w:sdt>
                  <w:sdtPr>
                    <w:tag w:val="ftr_chk"/>
                    <w14:checkbox><w14:checked w14:val="1"/></w14:checkbox>
                  </w:sdtPr>
                  <w:sdtContent><w:r><w:t>☒</w:t></w:r></w:sdtContent>
                </w:sdt>
              </w:p>
            </w:ftr>"#
        );
        let footnotes_xml = format!(
            r#"<w:footnotes xmlns:w="{WML_NS}">
              <w:footnote w:type="separator" w:id="-1"><w:p><w:r><w:separator/></w:r></w:p></w:footnote>
              <w:footnote w:id="1">
                <w:p>
                  <w:r><w:footnoteRef/></w:r>
                  <w:sdt>
                    <w:sdtPr><w:tag w:val="fn_field"/><w:text/></w:sdtPr>
                    <w:sdtContent><w:r><w:t>FnVal</w:t></w:r></w:sdtContent>
                  </w:sdt>
                </w:p>
              </w:footnote>
            </w:footnotes>"#
        );
        let endnotes_xml = format!(
            r#"<w:endnotes xmlns:w="{WML_NS}">
              <w:endnote w:type="separator" w:id="-1"><w:p><w:r><w:separator/></w:r></w:p></w:endnote>
              <w:endnote w:id="1">
                <w:p>
                  <w:r><w:endnoteRef/></w:r>
                  <w:sdt>
                    <w:sdtPr><w:tag w:val="en_field"/><w:text/></w:sdtPr>
                    <w:sdtContent><w:r><w:t>EnVal</w:t></w:r></w:sdtContent>
                  </w:sdt>
                </w:p>
              </w:endnote>
            </w:endnotes>"#
        );
        let doc_xml = format!(
            r#"<w:document xmlns:w="{WML_NS}" xmlns:r="{R_NS}">
              <w:body>
                <w:p>
                  <w:r><w:t>Page one </w:t></w:r>
                  <w:r><w:footnoteReference w:id="1"/></w:r>
                  <w:sdt>
                    <w:sdtPr>
                      <w:tag w:val="plan_tier"/>
                      <w:dropDownList>
                        <w:listItem w:displayText="Starter" w:value="starter"/>
                        <w:listItem w:displayText="Pro" w:value="pro"/>
                      </w:dropDownList>
                    </w:sdtPr>
                    <w:sdtContent><w:r><w:t>Pro</w:t></w:r></w:sdtContent>
                  </w:sdt>
                  <w:sdt>
                    <w:sdtPr>
                      <w:tag w:val="custom_combo"/>
                      <w:comboBox>
                        <w:listItem w:displayText="Gold" w:value="gold"/>
                      </w:comboBox>
                    </w:sdtPr>
                    <w:sdtContent><w:r><w:t>Platinum</w:t></w:r></w:sdtContent>
                  </w:sdt>
                </w:p>
                <w:sdt>
                  <w:sdtPr><w:tag w:val="notes_block"/></w:sdtPr>
                  <w:sdtContent>
                    <w:p><w:r><w:t>Line A</w:t></w:r></w:p>
                    <w:p><w:r><w:t>Line B</w:t></w:r></w:p>
                  </w:sdtContent>
                </w:sdt>
                <w:sdt>
                  <w:sdtPr><w:tag w:val="second_only_block"/></w:sdtPr>
                  <w:sdtContent>
                    <w:p/>
                    <w:p><w:r><w:t>Only B</w:t></w:r></w:p>
                  </w:sdtContent>
                </w:sdt>
                <w:p><w:r><w:br w:type="page"/><w:t>Page two </w:t></w:r><w:r><w:endnoteReference w:id="1"/></w:r></w:p>
                <w:sectPr>
                  <w:headerReference w:type="default" r:id="rIdHdr"/>
                  <w:footerReference w:type="default" r:id="rIdFtr"/>
                  <w:pgSz w:w="12240" w:h="15840"/>
                  <w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/>
                </w:sectPr>
              </w:body>
            </w:document>"#
        );
        let styles_xml = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
        let settings_xml = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
        let ct = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/><Override PartName="/word/header1.xml" ContentType="{CONTENT_TYPE_HEADER}"/><Override PartName="/word/footer1.xml" ContentType="{CONTENT_TYPE_FOOTER}"/><Override PartName="/word/footnotes.xml" ContentType="{CONTENT_TYPE_FOOTNOTES}"/><Override PartName="/word/endnotes.xml" ContentType="{CONTENT_TYPE_ENDNOTES}"/></Types>"#
        );
        let root_rels = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
        );
        let doc_rels = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rIdStyles" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rIdSettings" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/><Relationship Id="rIdHdr" Type="{REL_TYPE_HEADER}" Target="header1.xml"/><Relationship Id="rIdFtr" Type="{REL_TYPE_FOOTER}" Target="footer1.xml"/><Relationship Id="rIdFn" Type="{REL_TYPE_FOOTNOTES}" Target="footnotes.xml"/><Relationship Id="rIdEn" Type="{REL_TYPE_ENDNOTES}" Target="endnotes.xml"/></Relationships>"#
        );
        let parts = [
            ("[Content_Types].xml".to_owned(), ct.as_bytes()),
            ("_rels/.rels".to_owned(), root_rels.as_bytes()),
            (
                "word/_rels/document.xml.rels".to_owned(),
                doc_rels.as_bytes(),
            ),
            ("word/document.xml".to_owned(), doc_xml.as_bytes()),
            ("word/styles.xml".to_owned(), styles_xml.as_bytes()),
            ("word/settings.xml".to_owned(), settings_xml.as_bytes()),
            ("word/header1.xml".to_owned(), hdr_xml.as_bytes()),
            ("word/footer1.xml".to_owned(), ftr_xml.as_bytes()),
            ("word/footnotes.xml".to_owned(), footnotes_xml.as_bytes()),
            ("word/endnotes.xml".to_owned(), endnotes_xml.as_bytes()),
        ];
        let zip = write_zip_deterministic(&parts).expect("zip");
        let (pkg, _) = OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT).expect("open");

        let ctx = ExportContext {
            package: &pkg,
            layout: None,
            fonts: None,
        };
        let (pdf_bytes, _) =
            export_document_to_pdf(&ctx, &ExportOptions::default()).expect("export");
        let parsed = Pdf::new(Arc::new(pdf_bytes)).expect("parse pdf");
        assert_eq!(parsed.pages().len(), 2);

        struct ParsedWidget {
            page: usize,
            ff: Option<u32>,
            ft: Option<String>,
            v: Option<String>,
        }

        fn collect_widgets_by_prefix(
            parsed: &Pdf,
        ) -> (Vec<String>, BTreeMap<String, Vec<ParsedWidget>>) {
            let mut all_names = Vec::new();
            let mut by_prefix: BTreeMap<String, Vec<ParsedWidget>> = BTreeMap::new();
            for (p_idx, page) in parsed.pages().iter().enumerate() {
                let annots: Array<'_> = page.raw().get(b"Annots").expect("page annots");
                for a in annots.iter::<Dict<'_>>() {
                    if a.get::<Name<'_>>(b"Subtype").as_deref() != Some(b"Widget") {
                        continue;
                    }
                    let t = a
                        .get::<PdfStr<'_>>(b"T")
                        .map(|s| String::from_utf8_lossy(&s).into_owned())
                        .expect("widget /T");
                    let ft = a.get::<Name<'_>>(b"FT").map(|n| n.as_str().to_owned());
                    let ff = a.get::<u32>(b"Ff");
                    let v = a
                        .get::<PdfStr<'_>>(b"V")
                        .map(|s| String::from_utf8_lossy(&s).into_owned());
                    all_names.push(t.clone());
                    let key = if t.starts_with("hdr_field") {
                        "hdr_field"
                    } else if t.starts_with("ftr_chk") {
                        "ftr_chk"
                    } else {
                        t.as_str()
                    };
                    by_prefix
                        .entry(key.to_owned())
                        .or_default()
                        .push(ParsedWidget {
                            page: p_idx,
                            ff,
                            ft,
                            v,
                        });
                }
            }
            (all_names, by_prefix)
        }

        let (all_names, by_prefix) = collect_widgets_by_prefix(&parsed);

        // All /T field names must be unique across pages.
        let unique: std::collections::BTreeSet<_> = all_names.iter().cloned().collect();
        assert_eq!(
            unique.len(),
            all_names.len(),
            "duplicate /T names: {all_names:?}"
        );

        // Header & footer widgets emitted on both pages (page 0 and page 1).
        assert_eq!(by_prefix["hdr_field"].len(), 2);
        assert_eq!(by_prefix["hdr_field"][0].page, 0);
        assert_eq!(by_prefix["hdr_field"][1].page, 1);
        assert_eq!(by_prefix["hdr_field"][0].v.as_deref(), Some("HeaderText"));

        assert_eq!(by_prefix["ftr_chk"].len(), 2);
        assert_eq!(by_prefix["ftr_chk"][0].ft.as_deref(), Some("Btn"));

        // Footnote (page 0) and endnote (page 1) widgets emitted.
        assert_eq!(by_prefix["fn_field"].len(), 1);
        assert_eq!(by_prefix["fn_field"][0].page, 0);
        assert_eq!(by_prefix["fn_field"][0].v.as_deref(), Some("FnVal"));

        assert_eq!(by_prefix["en_field"].len(), 1);
        assert_eq!(by_prefix["en_field"][0].page, 1);
        assert_eq!(by_prefix["en_field"][0].v.as_deref(), Some("EnVal"));

        // Choice /V stores export value ("pro") when /Opt uses [export, display], and falls back
        // to custom comboBox display value ("Platinum") when unmatched.
        assert_eq!(by_prefix["plan_tier"][0].ft.as_deref(), Some("Ch"));
        assert_eq!(by_prefix["plan_tier"][0].v.as_deref(), Some("pro"));
        assert_eq!(by_prefix["custom_combo"][0].ft.as_deref(), Some("Ch"));
        assert_eq!(by_prefix["custom_combo"][0].v.as_deref(), Some("Platinum"));

        // Multi-paragraph short-line RichText block SDTs emit multiline /Tx (/Ff & 4096 != 0)
        // with full concatenated text and without duplicating single-nonempty-paragraph value.
        let notes = &by_prefix["notes_block"][0];
        assert_eq!(notes.ft.as_deref(), Some("Tx"));
        assert_ne!(
            notes.ff.unwrap_or(0) & 4096,
            0,
            "notes_block must have Multiline flag"
        );
        assert_eq!(notes.v.as_deref(), Some("Line A\nLine B"));

        let second_only = &by_prefix["second_only_block"][0];
        assert_eq!(second_only.ft.as_deref(), Some("Tx"));
        assert_ne!(
            second_only.ff.unwrap_or(0) & 4096,
            0,
            "second_only_block must upgrade to Multiline when paragraphs merge"
        );
        assert_eq!(second_only.v.as_deref(), Some("Only B"));
    }

    struct M18WidgetStats {
        widget_count: usize,
        fts: std::collections::BTreeSet<String>,
        saw_email_val: bool,
        saw_plan_opt: bool,
        saw_due_date: bool,
    }

    fn inspect_m18_acroform_widgets(parsed: &hayro_syntax::Pdf) -> M18WidgetStats {
        use std::collections::BTreeSet;

        use hayro_syntax::object::{Array, Dict};

        let mut widget_names = BTreeSet::new();
        let mut stats = M18WidgetStats {
            widget_count: 0,
            fts: BTreeSet::new(),
            saw_email_val: false,
            saw_plan_opt: false,
            saw_due_date: false,
        };
        for page in parsed.pages().iter() {
            let Some(annots) = page.raw().get::<Array<'_>>(b"Annots") else {
                continue;
            };
            for annot in annots.iter::<Dict<'_>>() {
                record_m18_widget(&annot, &mut widget_names, &mut stats);
            }
        }
        stats
    }

    fn record_m18_widget(
        annot: &hayro_syntax::object::Dict<'_>,
        widget_names: &mut std::collections::BTreeSet<String>,
        stats: &mut M18WidgetStats,
    ) {
        use hayro_syntax::object::{Array, Name, String as PdfStr};

        if annot.get::<Name<'_>>(b"Subtype").as_deref() != Some(b"Widget") {
            return;
        }
        stats.widget_count += 1;
        let t = annot
            .get::<PdfStr<'_>>(b"T")
            .map(|s: PdfStr<'_>| String::from_utf8_lossy(&s).into_owned())
            .expect("widget /T");
        assert!(widget_names.insert(t.clone()), "duplicate widget /T `{t}`");
        let ft = annot
            .get::<Name<'_>>(b"FT")
            .map(|n| n.as_str().to_owned())
            .expect("widget /FT");
        if ft == "Ch" {
            let opts: Array<'_> = annot.get(b"Opt").expect("/Ch widget has /Opt");
            if opts.raw_iter().count() >= 2 && t.contains("plan") {
                stats.saw_plan_opt = true;
            }
        }
        if let Some(v) = annot
            .get::<PdfStr<'_>>(b"V")
            .map(|s: PdfStr<'_>| String::from_utf8_lossy(&s).into_owned())
        {
            if v == "ada@lovelace.org" {
                stats.saw_email_val = true;
            }
            if v == "2026-11-27" {
                stats.saw_due_date = true;
            }
        }
        let rect: hayro_syntax::object::Rect = annot.get(b"Rect").expect("widget /Rect");
        assert!(rect.x1 > rect.x0 && rect.y1 > rect.y0);
        stats.fts.insert(ft);
    }

    #[test]
    fn m18_all_constructs_pdf_export_determinism_and_acroform_verification() {
        use hayro_syntax::Pdf;
        use hayro_syntax::object::{Array, Dict};

        let docx_bytes = m18_corpus::build_m18_corpus_docx_bytes(true);
        let (pkg, _) = OoxmlPackage::from_bytes(&docx_bytes, &ResourceLimits::DEFAULT)
            .expect("open m18 corpus docx");
        let fonts_a = FontRegistry::new(DiscoveryMode::BundledOnly);
        let fonts_b = FontRegistry::new(DiscoveryMode::BundledOnly);

        let (pdf_a, warnings_a) = export_document_to_pdf(
            &ExportContext {
                package: &pkg,
                layout: None,
                fonts: Some(&fonts_a),
            },
            &ExportOptions::default(),
        )
        .expect("export m18 corpus pdf A");
        let (pdf_b, warnings_b) = export_document_to_pdf(
            &ExportContext {
                package: &pkg,
                layout: None,
                fonts: Some(&fonts_b),
            },
            &ExportOptions::default(),
        )
        .expect("export m18 corpus pdf B");
        assert!(warnings_a.is_empty(), "warnings A: {warnings_a:?}");
        assert!(warnings_b.is_empty(), "warnings B: {warnings_b:?}");
        assert!(pdf_a.starts_with(b"%PDF-1."));
        assert!(pdf_a.windows(5).any(|w| w == b"%%EOF"));
        assert_eq!(
            pdf_a, pdf_b,
            "M18 corpus PDF export must be byte-for-byte deterministic with BundledOnly fonts"
        );

        let parsed = Pdf::new(Arc::new(pdf_a.clone())).expect("hayro-syntax parses M18 PDF");
        assert!(
            parsed.pages().len() >= 2,
            "M18 PDF must span >= 2 pages, got {}",
            parsed.pages().len()
        );

        let catalog: Dict<'_> = parsed
            .xref()
            .get(parsed.xref().root_id())
            .expect("PDF catalog");
        let acroform: Dict<'_> = catalog.get(b"AcroForm").expect("/AcroForm dictionary");
        assert_eq!(acroform.get::<bool>(b"NeedAppearances"), Some(true));
        let fields: Array<'_> = acroform.get(b"Fields").expect("/AcroForm /Fields");
        assert!(
            fields.raw_iter().count() >= 8,
            "expected body + table + header/footer + footnote/endnote AcroForm fields"
        );

        let stats = inspect_m18_acroform_widgets(&parsed);
        assert!(stats.widget_count >= 8);
        assert!(stats.fts.contains("Tx"));
        assert!(stats.fts.contains("Btn"));
        assert!(stats.fts.contains("Ch"));
        assert!(stats.saw_email_val, "expected email /V in AcroForm");
        assert!(
            stats.saw_plan_opt,
            "expected table dropdown /Opt in AcroForm"
        );
        assert!(stats.saw_due_date, "expected page 2 date /V in AcroForm");
    }

    #[test]
    fn pdf_export_isolates_white_paper_from_interactive_visual_aids() {
        let wml = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
  <w:body>
    <w:p><w:r><w:t>Clean PDF Isolation Body</w:t></w:r></w:p>
    <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440" w:header="720" w:footer="720" w:gutter="0"/></w:sectPr>
  </w:body>
</w:document>"#;
        let pkg = build_docx_package(wml, None, None);
        let fonts = FontRegistry::new(DiscoveryMode::BundledOnly);

        let (pdf_a, warnings_a) = export_document_to_pdf(
            &ExportContext {
                package: &pkg,
                layout: None,
                fonts: Some(&fonts),
            },
            &ExportOptions::default(),
        )
        .expect("export pdf A");
        let (pdf_b, warnings_b) = export_document_to_pdf(
            &ExportContext {
                package: &pkg,
                layout: None,
                fonts: Some(&fonts),
            },
            &ExportOptions::default(),
        )
        .expect("export pdf B");
        assert!(warnings_a.is_empty());
        assert!(warnings_b.is_empty());
        assert_eq!(pdf_a, pdf_b);
        assert!(pdf_a.starts_with(b"%PDF-1."));
        let streams = extract_flate_text_streams(&pdf_a);
        assert!(
            streams.iter().any(|s| !s.is_empty()),
            "exported PDF must contain content streams"
        );
        // Ensure no dark-canvas full-page dark background rectangle (`0.11` / `0.07` RGB fill) leaks into PDF.
        for stream in &streams {
            assert!(
                !stream.contains("0.07 0.07 0.07 rg") && !stream.contains("0.118 0.118 0.118 rg"),
                "dark canvas background leaked into PDF stream: {stream}"
            );
        }
    }

    #[test]
    fn pdf_export_renders_diagonal_cell_borders_and_table_summary_metadata() {
        let wml = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
  <w:body>
    <w:tbl>
      <w:tblPr>
        <w:tblW w:w="6000" w:type="dxa"/>
        <w:tblLayout w:type="fixed"/>
        <w:tblCaption w:val="Audit Matrix"/>
        <w:tblDescription w:val="Cross-reference diagonal cells"/>
      </w:tblPr>
      <w:tblGrid><w:gridCol w:w="3000"/><w:gridCol w:w="3000"/></w:tblGrid>
      <w:tr>
        <w:trPr><w:trHeight w:val="720" w:hRule="exact"/></w:trPr>
        <w:tc>
          <w:tcPr>
            <w:tcBorders>
              <w:tl2br w:val="single" w:sz="8" w:color="CC0000"/>
              <w:tr2bl w:val="double" w:sz="12" w:color="0000CC"/>
            </w:tcBorders>
          </w:tcPr>
          <w:p><w:r><w:t>DiagA</w:t></w:r></w:p>
        </w:tc>
        <w:tc>
          <w:tcPr>
            <w:tcBorders>
              <w:tl2br w:val="dashed" w:sz="8" w:color="008800"/>
            </w:tcBorders>
          </w:tcPr>
          <w:p><w:r><w:t>DiagB</w:t></w:r></w:p>
        </w:tc>
      </w:tr>
    </w:tbl>
    <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
  </w:body>
</w:document>"#;
        let pkg = build_docx_package(wml, None, None);
        let fonts = FontRegistry::new(DiscoveryMode::BundledOnly);
        let (pdf_bytes, warnings) = export_document_to_pdf(
            &ExportContext {
                package: &pkg,
                layout: None,
                fonts: Some(&fonts),
            },
            &ExportOptions {
                pdf: PdfExportOptions {
                    include_tags: true,
                    ..PdfExportOptions::default()
                },
                ..ExportOptions::default()
            },
        )
        .expect("export pdf with diagonal borders");
        assert!(warnings.is_empty());

        let streams = extract_flate_text_streams(&pdf_bytes);
        let joined = streams.join("\n");
        let tokens: Vec<&str> = joined.split_whitespace().collect();
        // Dashed diagonal stroke emits dash operator `d`, line-to `l`, and stroke `S`.
        assert!(
            tokens.contains(&"d") && tokens.contains(&"l") && tokens.contains(&"S"),
            "expected diagonal vector stroke operators in PDF stream: {joined}"
        );
        // Red (CC0000 => 0.8 0 0 RG), blue (0000CC => 0 0 0.8 RG).
        assert!(
            joined.contains("0.8 0 0 RG") || joined.contains("0.8 0 0 rg"),
            "expected red diagonal stroke color in PDF stream: {joined}"
        );
        assert!(
            joined.contains("0 0 0.8 RG") || joined.contains("0 0 0.8 rg"),
            "expected blue diagonal stroke color in PDF stream: {joined}"
        );

        // Tagged PDF structure tree carries Table /Summary metadata from tblCaption + tblDescription.
        let pdf_lossy = String::from_utf8_lossy(&pdf_bytes);
        assert!(
            pdf_lossy.contains("Audit Matrix: Cross-reference diagonal cells"),
            "expected table summary attribute in tagged PDF"
        );
    }

    #[test]
    fn pdf_export_renders_btlr_table_cell_and_tbrl_vertical_section_cleanly() {
        let wml = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
  <w:body>
    <w:p><w:r><w:t>縦書見出し ABC</w:t></w:r></w:p>
    <w:tbl>
      <w:tblGrid><w:gridCol w:w="720"/><w:gridCol w:w="2880"/></w:tblGrid>
      <w:tr>
        <w:tc>
          <w:tcPr><w:textDirection w:val="btLr"/></w:tcPr>
          <w:p><w:r><w:rPr><w:u w:val="single"/></w:rPr><w:t>Quarter 1 Header</w:t></w:r></w:p>
        </w:tc>
        <w:tc>
          <w:tcPr><w:textDirection w:val="tbRlV"/></w:tcPr>
          <w:p><w:r><w:t>RightRotated</w:t></w:r></w:p>
        </w:tc>
      </w:tr>
    </w:tbl>
    <w:sectPr>
      <w:pgSz w:w="7200" w:h="7200"/>
      <w:pgMar w:top="720" w:right="720" w:bottom="720" w:left="720"/>
      <w:textDirection w:val="tbRl"/>
    </w:sectPr>
  </w:body>
</w:document>"#;
        let pkg = build_docx_package(wml, None, None);
        let fonts_a = FontRegistry::new(DiscoveryMode::BundledOnly);
        let fonts_b = FontRegistry::new(DiscoveryMode::BundledOnly);
        let opts = ExportOptions {
            pdf: PdfExportOptions {
                include_tags: true,
                ..PdfExportOptions::default()
            },
            ..ExportOptions::default()
        };
        let (pdf_a, warnings_a) = export_document_to_pdf(
            &ExportContext {
                package: &pkg,
                layout: None,
                fonts: Some(&fonts_a),
            },
            &opts,
        )
        .expect("export vertical PDF A");
        let (pdf_b, warnings_b) = export_document_to_pdf(
            &ExportContext {
                package: &pkg,
                layout: None,
                fonts: Some(&fonts_b),
            },
            &opts,
        )
        .expect("export vertical PDF B");
        assert!(warnings_a.is_empty(), "warnings A: {warnings_a:?}");
        assert!(warnings_b.is_empty(), "warnings B: {warnings_b:?}");
        assert!(pdf_a.starts_with(b"%PDF-1."));
        assert!(pdf_a.windows(5).any(|w| w == b"%%EOF"));
        assert_eq!(pdf_a, pdf_b, "vertical PDF export must be deterministic");

        let streams = extract_flate_text_streams(&pdf_a);
        let joined = streams.join("\n");
        let tokens: Vec<&str> = joined.split_whitespace().collect();
        // Rotated `btLr`/`tbRlV` runs push 90-deg transforms (`cm`) and emit text (`Tj`/`TJ`) or vector paths.
        assert!(
            tokens.contains(&"cm"),
            "expected transformation matrix `cm` in rotated vertical PDF stream"
        );
        assert!(
            tokens.contains(&"BT") && tokens.contains(&"ET"),
            "expected text objects in vertical PDF stream"
        );
    }

    fn build_cjk_lrtbv_test_sfnt() -> Vec<u8> {
        let u16be = |out: &mut Vec<u8>, v: u16| out.extend_from_slice(&v.to_be_bytes());
        let i16be = |out: &mut Vec<u8>, v: i16| out.extend_from_slice(&v.to_be_bytes());
        let u32be = |out: &mut Vec<u8>, v: u32| out.extend_from_slice(&v.to_be_bytes());

        let mut head = Vec::new();
        u16be(&mut head, 1);
        u16be(&mut head, 0);
        u32be(&mut head, 0x0001_0000);
        u32be(&mut head, 0);
        u32be(&mut head, 0x5F0F_3CF5);
        u16be(&mut head, 0x000B);
        u16be(&mut head, 1000);
        head.extend_from_slice(&[0u8; 16]);
        i16be(&mut head, 0);
        i16be(&mut head, 0);
        i16be(&mut head, 700);
        i16be(&mut head, 700);
        u16be(&mut head, 0);
        u16be(&mut head, 8);
        i16be(&mut head, 2);
        i16be(&mut head, 0);
        i16be(&mut head, 0);

        let mut hhea = Vec::new();
        u16be(&mut hhea, 1);
        u16be(&mut hhea, 0);
        i16be(&mut hhea, 800);
        i16be(&mut hhea, -200);
        i16be(&mut hhea, 0);
        u16be(&mut hhea, 1000);
        i16be(&mut hhea, 0);
        i16be(&mut hhea, 0);
        i16be(&mut hhea, 700);
        i16be(&mut hhea, 1);
        hhea.extend_from_slice(&[0u8; 14]);
        u16be(&mut hhea, 4);

        let mut hmtx = Vec::new();
        for _ in 0..4 {
            u16be(&mut hmtx, 1000);
            i16be(&mut hmtx, 50);
        }

        let mut os2 = vec![0u8; 78];
        os2[0..2].copy_from_slice(&4u16.to_be_bytes());
        os2[2..4].copy_from_slice(&500i16.to_be_bytes());
        os2[4..6].copy_from_slice(&400u16.to_be_bytes());
        os2[6..8].copy_from_slice(&5u16.to_be_bytes());
        os2[62..64].copy_from_slice(&0x00C0u16.to_be_bytes());
        os2[68..70].copy_from_slice(&800i16.to_be_bytes());
        os2[70..72].copy_from_slice(&(-200i16).to_be_bytes());
        os2[74..76].copy_from_slice(&800u16.to_be_bytes());
        os2[76..78].copy_from_slice(&200u16.to_be_bytes());

        let mut maxp = Vec::new();
        u32be(&mut maxp, 0x0001_0000);
        u16be(&mut maxp, 4);
        u16be(&mut maxp, 4);
        u16be(&mut maxp, 1);
        maxp.resize(32, 0);

        // Map U+4E00 ('一') -> GID 1, U+4E01.. -> continuous? Map U+4E00..4E00 (1), U+4E8C ('二', 2), U+4E09 ('三', 3)
        // Sort codepoints ascending: 0x4E00->1, 0x4E09->3, 0x4E8C->2, 0xFFFF->0
        let mut cmap = Vec::new();
        u16be(&mut cmap, 0);
        u16be(&mut cmap, 1);
        u16be(&mut cmap, 3);
        u16be(&mut cmap, 1);
        u32be(&mut cmap, 12);
        u16be(&mut cmap, 4);
        u16be(&mut cmap, 48);
        u16be(&mut cmap, 0);
        u16be(&mut cmap, 8); // segCountX2 = 4*2
        u16be(&mut cmap, 8);
        u16be(&mut cmap, 2);
        u16be(&mut cmap, 0);
        for e in [0x4E00u16, 0x4E09, 0x4E8C, 0xFFFF] {
            u16be(&mut cmap, e);
        }
        u16be(&mut cmap, 0);
        for s in [0x4E00u16, 0x4E09, 0x4E8C, 0xFFFF] {
            u16be(&mut cmap, s);
        }
        i16be(&mut cmap, 1i16 - 0x4E00i16);
        i16be(&mut cmap, 3i16 - 0x4E09i16);
        i16be(&mut cmap, 2i16 - 0x4E8Ci16);
        u16be(&mut cmap, 1);
        for _ in 0..4 {
            u16be(&mut cmap, 0);
        }

        let mut box_glyph = Vec::new();
        i16be(&mut box_glyph, 1);
        i16be(&mut box_glyph, 50);
        i16be(&mut box_glyph, 0);
        i16be(&mut box_glyph, 700);
        i16be(&mut box_glyph, 700);
        u16be(&mut box_glyph, 3);
        u16be(&mut box_glyph, 0);
        box_glyph.extend_from_slice(&[0x01, 0x01, 0x01, 0x01]);
        for (dx, dy) in [(50i16, 650i16), (0, -650), (0, 700), (-650, 0)] {
            i16be(&mut box_glyph, dx);
            let _ = dy;
        }
        // Build simple 4-point contour properly: x deltas then y deltas
        box_glyph.clear();
        i16be(&mut box_glyph, 1);
        i16be(&mut box_glyph, 50);
        i16be(&mut box_glyph, 0);
        i16be(&mut box_glyph, 700);
        i16be(&mut box_glyph, 700);
        u16be(&mut box_glyph, 3);
        u16be(&mut box_glyph, 0);
        box_glyph.extend_from_slice(&[0x01, 0x01, 0x01, 0x01]);
        for dx in [50i16, 650, 0, -650] {
            i16be(&mut box_glyph, dx);
        }
        for dy in [0i16, 0, 700, 0] {
            i16be(&mut box_glyph, dy);
        }
        while box_glyph.len() % 4 != 0 {
            box_glyph.push(0);
        }
        let g_words = (box_glyph.len() / 2) as u16;
        let mut glyf = Vec::new();
        let mut loca = Vec::new();
        u16be(&mut loca, 0);
        u16be(&mut loca, 0);
        for idx in 1u16..=3 {
            glyf.extend_from_slice(&box_glyph);
            u16be(&mut loca, g_words * idx);
        }

        let mut name = Vec::new();
        let mut storage = Vec::new();
        let mut records = Vec::new();
        for (id, s) in [(1u16, "TestCjkLrtbv"), (2u16, "Regular")] {
            let off = storage.len() as u16;
            for u in s.encode_utf16() {
                u16be(&mut storage, u);
            }
            let len = storage.len() as u16 - off;
            records.push((id, len, off));
        }
        u16be(&mut name, 0);
        u16be(&mut name, records.len() as u16);
        u16be(&mut name, (6 + records.len() * 12) as u16);
        for (id, len, off) in records {
            u16be(&mut name, 3);
            u16be(&mut name, 1);
            u16be(&mut name, 0x0409);
            u16be(&mut name, id);
            u16be(&mut name, len);
            u16be(&mut name, off);
        }
        name.extend_from_slice(&storage);

        let mut post = Vec::new();
        u32be(&mut post, 0x0003_0000);
        post.resize(32, 0);

        let tables: Vec<(&[u8; 4], Vec<u8>)> = vec![
            (b"OS/2", os2),
            (b"cmap", cmap),
            (b"glyf", glyf),
            (b"head", head),
            (b"hhea", hhea),
            (b"hmtx", hmtx),
            (b"loca", loca),
            (b"maxp", maxp),
            (b"name", name),
            (b"post", post),
        ];
        let mut out = Vec::new();
        u32be(&mut out, 0x0001_0000);
        u16be(&mut out, tables.len() as u16);
        u16be(&mut out, 128);
        u16be(&mut out, 3);
        u16be(&mut out, 32);
        let mut offset = 12 + tables.len() * 16;
        let mut payload = Vec::new();
        for (tag, mut data) in tables {
            let len = data.len() as u32;
            while data.len() % 4 != 0 {
                data.push(0);
            }
            out.extend_from_slice(tag);
            u32be(&mut out, 0);
            u32be(&mut out, offset as u32);
            u32be(&mut out, len);
            offset += data.len();
            payload.extend_from_slice(&data);
        }
        out.extend_from_slice(&payload);
        out
    }

    #[test]
    fn pdf_export_embeds_multi_glyph_lrtbv_cid_text_without_outline_fallback() {
        let wml = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
  <w:body>
    <w:p>
      <w:pPr><w:textDirection w:val="lrTbV"/></w:pPr>
      <w:r><w:rPr><w:rFonts w:ascii="TestCjkLrtbv" w:eastAsia="TestCjkLrtbv"/></w:rPr><w:t>一二三</w:t></w:r>
    </w:p>
    <w:sectPr><w:pgSz w:w="7200" w:h="7200"/><w:pgMar w:top="720" w:right="720" w:bottom="720" w:left="720"/></w:sectPr>
  </w:body>
</w:document>"#;
        let pkg = build_docx_package(wml, None, None);
        let mut fonts = FontRegistry::new(DiscoveryMode::BundledOnly);
        fonts
            .register_font_bytes(None, build_cjk_lrtbv_test_sfnt(), 0)
            .expect("register CJK test font");
        let opts = ExportOptions {
            pdf: PdfExportOptions {
                include_tags: true,
                ..PdfExportOptions::default()
            },
            ..ExportOptions::default()
        };
        let (pdf_bytes, warnings) = export_document_to_pdf(
            &ExportContext {
                package: &pkg,
                layout: None,
                fonts: Some(&fonts),
            },
            &opts,
        )
        .expect("export lrTbV CID PDF");
        assert!(
            warnings.is_empty(),
            "multi-glyph lrTbV must embed cleanly as CID without fallback warnings: {warnings:?}"
        );
        assert!(pdf_bytes.starts_with(b"%PDF-1."));
        let streams = extract_flate_text_streams(&pdf_bytes);
        let joined = streams.join("\n");
        let cm_count = joined.split_whitespace().filter(|t| *t == "cm").count();
        let bt_count = joined.split_whitespace().filter(|t| *t == "BT").count();
        assert!(
            cm_count >= 3,
            "expected >=3 per-glyph cm transforms, got {cm_count}"
        );
        assert!(
            bt_count >= 3,
            "expected >=3 CID text blocks, got {bt_count}"
        );
    }

    #[test]
    fn ruby_and_emphasis_marks_export_to_valid_pdf_with_vector_marks() {
        let doc_xml = format!(
            r#"<w:document xmlns:w="{WML_NS}">
              <w:body>
                <w:p>
                  <w:r>
                    <w:ruby>
                      <w:rubyPr><w:rubyAlign w:val="center"/><w:hps w:val="10"/><w:hpsRaise w:val="18"/><w:hpsBaseText w:val="20"/><w:lid w:val="ja-JP"/></w:rubyPr>
                      <w:rt><w:r><w:t>rubytxt</w:t></w:r></w:rt>
                      <w:rubyBase><w:r><w:t>basetxt</w:t></w:r></w:rubyBase>
                    </w:ruby>
                  </w:r>
                  <w:r><w:rPr><w:em w:val="circle"/></w:rPr><w:t>MarkWord</w:t></w:r>
                </w:p>
              </w:body>
            </w:document>"#
        );
        let pkg = build_docx_package(&doc_xml, None, None);
        let fonts = FontRegistry::new(DiscoveryMode::BundledOnly);
        let measurer =
            ShapedTextMeasurer::new(Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly)));
        let layout =
            layout_document_full(&pkg, &measurer, None, &LayoutOptions::default()).expect("layout");
        let (pdf_bytes, warnings) = export_document_to_pdf(
            &ExportContext {
                package: &pkg,
                layout: Some(&layout),
                fonts: Some(&fonts),
            },
            &ExportOptions::default(),
        )
        .expect("export ruby+em pdf");
        assert!(warnings.is_empty(), "unexpected warnings: {warnings:?}");
        assert!(pdf_bytes.starts_with(b"%PDF-1."));
        assert!(pdf_bytes.windows(5).any(|w| w == b"%%EOF"));
        let extracted = extract_pdf_text_via_cmaps(&pdf_bytes);
        assert!(
            extracted.contains("basetxt"),
            "missing ruby base in PDF: {extracted:?}"
        );
        assert!(
            extracted.contains("rubytxt"),
            "missing ruby rt in PDF: {extracted:?}"
        );
        assert!(
            extracted.contains("MarkWord"),
            "missing emphasis text in PDF: {extracted:?}"
        );
    }

    #[test]
    fn pdf_text_extraction_preserves_runs_following_ruby_in_all_markup_and_no_markup() {
        let doc_xml = format!(
            r#"<w:document xmlns:w="{WML_NS}">
              <w:body>
                <w:p>
                  <w:r><w:t>LeadWord </w:t></w:r>
                  <w:ins w:id="1" w:author="Alice">
                    <w:r>
                      <w:ruby>
                        <w:rubyPr><w:rubyAlign w:val="center"/><w:hps w:val="10"/><w:hpsRaise w:val="18"/><w:hpsBaseText w:val="20"/><w:lid w:val="ja-JP"/></w:rubyPr>
                        <w:rt><w:r><w:t>rubytxt</w:t></w:r></w:rt>
                        <w:rubyBase><w:r><w:t>basetxt</w:t></w:r></w:rubyBase>
                      </w:ruby>
                    </w:r>
                  </w:ins>
                  <w:r><w:t> AfterRubyTail</w:t></w:r>
                </w:p>
              </w:body>
            </w:document>"#
        );
        let pkg = build_docx_package(&doc_xml, None, None);
        let fonts = FontRegistry::new(DiscoveryMode::BundledOnly);
        let measurer =
            ShapedTextMeasurer::new(Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly)));
        for mode in [
            rocx_contracts::MarkupViewMode::NoMarkup,
            rocx_contracts::MarkupViewMode::AllMarkup,
        ] {
            let layout = layout_document_full(
                &pkg,
                &measurer,
                None,
                &LayoutOptions {
                    markup_mode: mode,
                    ..LayoutOptions::default()
                },
            )
            .expect("layout");
            let (pdf_bytes, warnings) = export_document_to_pdf(
                &ExportContext {
                    package: &pkg,
                    layout: Some(&layout),
                    fonts: Some(&fonts),
                },
                &ExportOptions::default(),
            )
            .expect("export pdf");
            assert!(warnings.is_empty(), "unexpected warnings: {warnings:?}");
            let extracted = extract_pdf_text_via_cmaps(&pdf_bytes);
            assert!(
                extracted.contains("LeadWord"),
                "missing LeadWord in {mode:?}: {extracted:?}"
            );
            assert!(
                extracted.contains("basetxt"),
                "missing ruby base in {mode:?}: {extracted:?}"
            );
            assert!(
                extracted.contains("AfterRubyTail"),
                "missing AfterRubyTail after ruby in {mode:?}: {extracted:?}"
            );
        }
    }

    #[test]
    fn pdf_export_preserves_searchability_for_outlined_gradient_and_wordart_text() {
        let w14_ns = rocx_store::W14_NS;
        let doc_xml = format!(
            r#"<w:document xmlns:w="{WML_NS}" xmlns:w14="{w14_ns}" xmlns:wp="{WP_NS}" xmlns:a="{A_NS}" xmlns:wps="{WPS_NS}">
              <w:body>
                <w:p>
                  <w:r><w:rPr><w:outline/></w:rPr><w:t>LegacyOutlineWord </w:t></w:r>
                  <w:r><w:rPr>
                    <w14:glow w14:rad="50800"><w14:srgbClr w14:val="FFCC00"/></w14:glow>
                    <w14:textFill><w14:gradFill>
                      <w14:gsLst>
                        <w14:gs w14:pos="0"><w14:srgbClr w14:val="FF0000"/></w14:gs>
                        <w14:gs w14:pos="100000"><w14:srgbClr w14:val="0000FF"/></w14:gs>
                      </w14:gsLst>
                      <w14:lin w14:ang="0"/>
                    </w14:gradFill></w14:textFill>
                  </w:rPr><w:t>GradientFillWord</w:t></w:r>
                </w:p>
                <w:p><w:r><w:drawing><wp:inline>
                  <wp:extent cx="3657600" cy="1097280"/>
                  <a:graphic><a:graphicData uri="{WPS_NS}">
                    <wps:wsp>
                      <wps:spPr><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></wps:spPr>
                      <wps:txbx><w:txbxContent><w:p><w:r>
                        <w:rPr><w:sz w:val="36"/><w14:textOutline w14:w="12700"><w14:solidFill><w14:srgbClr w14:val="224488"/></w14:solidFill></w14:textOutline></w:rPr>
                        <w:t>ArchWordArt</w:t>
                      </w:r></w:p></w:txbxContent></wps:txbx>
                      <wps:bodyPr><a:prstTxWarp prst="textArchUp"><a:avLst/></a:prstTxWarp></wps:bodyPr>
                    </wps:wsp>
                  </a:graphicData></a:graphic>
                </wp:inline></w:drawing></w:r></w:p>
                <w:p><w:r><w:drawing><wp:inline>
                  <wp:extent cx="1463040" cy="1828800"/>
                  <a:graphic><a:graphicData uri="{WPS_NS}">
                    <wps:wsp>
                      <wps:spPr><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></wps:spPr>
                      <wps:txbx><w:txbxContent><w:p><w:r>
                        <w:rPr><w:sz w:val="36"/></w:rPr>
                        <w:t>VertWordArt</w:t>
                      </w:r></w:p></w:txbxContent></wps:txbx>
                      <wps:bodyPr vert="vert270"><a:prstTxWarp prst="textWave1"><a:avLst/></a:prstTxWarp></wps:bodyPr>
                    </wps:wsp>
                  </a:graphicData></a:graphic>
                </wp:inline></w:drawing></w:r></w:p>
              </w:body>
            </w:document>"#
        );
        let pkg = build_docx_package(&doc_xml, None, None);
        let fonts = FontRegistry::new(DiscoveryMode::BundledOnly);
        let measurer =
            ShapedTextMeasurer::new(Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly)));
        let layout =
            layout_document_full(&pkg, &measurer, None, &LayoutOptions::default()).expect("layout");
        let (pdf_bytes, warnings) = export_document_to_pdf(
            &ExportContext {
                package: &pkg,
                layout: Some(&layout),
                fonts: Some(&fonts),
            },
            &ExportOptions::default(),
        )
        .expect("export styled pdf");
        assert!(warnings.is_empty(), "unexpected warnings: {warnings:?}");
        assert!(pdf_bytes.starts_with(b"%PDF-1."));
        assert!(pdf_bytes.windows(5).any(|w| w == b"%%EOF"));

        // Standard stroked glyphs remain searchable via ToUnicode CMap.
        let extracted = extract_pdf_text_via_cmaps(&pdf_bytes);
        assert!(
            extracted.contains("LegacyOutlineWord"),
            "missing stroked outline word in PDF CMap extraction: {extracted:?}"
        );

        // Path-outlined gradient fill & warped WordArt paths carry /ActualText in content streams.
        let streams = extract_flate_text_streams(&pdf_bytes);
        let joined = streams.join("\n");
        assert!(
            joined.contains("ActualText"),
            "expected /ActualText marked content tag for path-outlined WordArt/gradient text"
        );
        assert!(
            joined.contains("GradientFillWord") || extracted.contains("GradientFillWord"),
            "missing GradientFillWord in PDF ActualText/CMap"
        );
        assert!(
            joined.contains("ArchWordArt"),
            "missing ArchWordArt in PDF ActualText"
        );
        assert!(
            joined.contains("VertWordArt"),
            "missing VertWordArt in PDF ActualText"
        );
    }

    #[test]
    fn pdf_export_renders_smartart_drawing_xml_node_images_and_new_families() {
        use rocx_contracts::{SmartArtColorPalette, SmartArtLayoutKind};
        use rocx_store::{
            CONTENT_TYPE_DIAGRAM_DATA, CONTENT_TYPE_DIAGRAM_DRAWING, DGM_NS, DSP_NS, PIC_NS,
            REL_TYPE_DIAGRAM_DATA, REL_TYPE_DIAGRAM_DRAWING, REL_TYPE_IMAGE, SmartArtNode,
            SmartArtNodeRole, SmartArtSpec, TreeDocOp, TreeDocumentStore,
        };

        let png_2x2: Vec<u8> = vec![
            0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48,
            0x44, 0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00,
            0x00, 0x1F, 0x15, 0xC4, 0x89, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x44, 0x41, 0x54, 0x78,
            0x9C, 0x63, 0xF8, 0xCF, 0xC0, 0xF0, 0x1F, 0x00, 0x05, 0x00, 0x01, 0xFF, 0x89, 0x99,
            0x3D, 0x1D, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
        ];
        let ct = format!(
            r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}">
                <Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/>
                <Default Extension="xml" ContentType="application/xml"/>
                <Default Extension="png" ContentType="image/png"/>
                <Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/>
                <Override PartName="/word/diagrams/data1.xml" ContentType="{CONTENT_TYPE_DIAGRAM_DATA}"/>
                <Override PartName="/word/diagrams/drawing1.xml" ContentType="{CONTENT_TYPE_DIAGRAM_DRAWING}"/>
            </Types>"#
        );
        let root_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
        );
        let doc_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rIdDm" Type="{REL_TYPE_DIAGRAM_DATA}" Target="diagrams/data1.xml"/></Relationships>"#
        );
        let data_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rIdDrw" Type="{REL_TYPE_DIAGRAM_DRAWING}" Target="drawing1.xml"/></Relationships>"#
        );
        let drw_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rIdNodePic" Type="{REL_TYPE_IMAGE}" Target="../media/node_pdf.png"/></Relationships>"#
        );
        let doc_xml = format!(
            r#"<w:document xmlns:w="{WML_NS}" xmlns:r="{R_NS}" xmlns:wp="{WP_NS}" xmlns:a="{A_NS}" xmlns:dgm="{DGM_NS}">
                <w:body>
                    <w:p><w:r><w:drawing><wp:inline distT="0" distB="0" distL="0" distR="0">
                        <wp:extent cx="2743200" cy="1371600"/>
                        <wp:docPr id="1" name="SmartArtPdf"/>
                        <a:graphic><a:graphicData uri="{DGM_NS}"><dgm:relIds r:dm="rIdDm"/></a:graphicData></a:graphic>
                    </wp:inline></w:drawing></w:r></w:p>
                    <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
                </w:body>
            </w:document>"#
        );
        let data_xml = format!(
            r#"<dgm:dataModel xmlns:dgm="{DGM_NS}" xmlns:a="{A_NS}" xmlns:dsp="{DSP_NS}">
                <dgm:ptLst>
                    <dgm:pt modelId="{{0}}" type="doc"><dgm:prSet loCatId="list"/></dgm:pt>
                    <dgm:pt modelId="{{1}}" type="node"><dgm:t><a:bodyPr/><a:p><a:r><a:t>NodePhoto</a:t></a:r></a:p></dgm:t></dgm:pt>
                </dgm:ptLst>
                <dgm:cxnLst><dgm:cxn modelId="{{2}}" type="parOf" srcId="{{0}}" destId="{{1}}" srcOrd="0"/></dgm:cxnLst>
                <dgm:extLst><dgm:ext uri="{DSP_NS}"><dsp:dataModelExt relId="rIdDrw"/></dgm:ext></dgm:extLst>
            </dgm:dataModel>"#
        );
        let drawing_xml = format!(
            r#"<dsp:drawing xmlns:dsp="{DSP_NS}" xmlns:a="{A_NS}" xmlns:r="{R_NS}" xmlns:pic="{PIC_NS}">
                <dsp:spTree>
                    <dsp:nvGrpSpPr><dsp:cNvPr id="0" name=""/><dsp:cNvGrpSpPr/></dsp:nvGrpSpPr>
                    <dsp:grpSpPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="2743200" cy="1371600"/><a:chOff x="0" y="0"/><a:chExt cx="2743200" cy="1371600"/></a:xfrm></dsp:grpSpPr>
                    <dsp:sp>
                        <dsp:nvSpPr><dsp:cNvPr id="1" name="Card"/><dsp:cNvSpPr/></dsp:nvSpPr>
                        <dsp:spPr><a:xfrm><a:off x="914400" y="114300"/><a:ext cx="1600200" cy="1143000"/></a:xfrm><a:prstGeom prst="roundRect"><a:avLst/></a:prstGeom><a:solidFill><a:srgbClr val="1D4ED8"/></a:solidFill></dsp:spPr>
                        <dsp:txBody><a:bodyPr anchor="ctr"/><a:lstStyle/><a:p><a:r><a:rPr sz="1100" b="1"><a:solidFill><a:srgbClr val="FFFFFF"/></a:solidFill></a:rPr><a:t>NodePhoto</a:t></a:r></a:p></dsp:txBody>
                    </dsp:sp>
                    <pic:pic>
                        <pic:nvPicPr><pic:cNvPr id="2" name="NodeImg"/><pic:cNvPicPr/></pic:nvPicPr>
                        <pic:blipFill><a:blip r:embed="rIdNodePic"/></pic:blipFill>
                        <pic:spPr><a:xfrm><a:off x="114300" y="228600"/><a:ext cx="685800" cy="685800"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></pic:spPr>
                    </pic:pic>
                </dsp:spTree>
            </dsp:drawing>"#
        );
        let zip_bytes = write_zip_deterministic(&[
            ("[Content_Types].xml".to_owned(), ct.as_bytes()),
            ("_rels/.rels".to_owned(), root_rels.as_bytes()),
            (
                "word/_rels/document.xml.rels".to_owned(),
                doc_rels.as_bytes(),
            ),
            (
                "word/diagrams/_rels/data1.xml.rels".to_owned(),
                data_rels.as_bytes(),
            ),
            (
                "word/diagrams/_rels/drawing1.xml.rels".to_owned(),
                drw_rels.as_bytes(),
            ),
            ("word/document.xml".to_owned(), doc_xml.as_bytes()),
            ("word/diagrams/data1.xml".to_owned(), data_xml.as_bytes()),
            (
                "word/diagrams/drawing1.xml".to_owned(),
                drawing_xml.as_bytes(),
            ),
            ("word/media/node_pdf.png".to_owned(), &png_2x2),
        ])
        .unwrap();
        let (pkg, _) = OoxmlPackage::from_bytes(&zip_bytes, &ResourceLimits::DEFAULT).unwrap();
        let mut store = TreeDocumentStore::new(pkg);
        let p0 = store.index().paragraphs()[0];
        store
            .transact([TreeDocOp::InsertSmartArt {
                paragraph_id: p0,
                offset: 0,
                spec: SmartArtSpec {
                    layout: SmartArtLayoutKind::OrgChart,
                    palette: SmartArtColorPalette::Colorful,
                    width_emu: 3_657_600,
                    height_emu: 1_828_800,
                    nodes: vec![SmartArtNode {
                        id: "ceo".to_owned(),
                        label: "Lead".to_owned(),
                        role: SmartArtNodeRole::Subordinate,
                        children: vec![SmartArtNode {
                            id: "asst".to_owned(),
                            label: "Advisor".to_owned(),
                            role: SmartArtNodeRole::Assistant,
                            children: Vec::new(),
                        }],
                    }],
                },
                anchor: None,
            }])
            .expect("insert orgchart");

        let fonts = FontRegistry::new(DiscoveryMode::BundledOnly);
        let measurer =
            ShapedTextMeasurer::new(Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly)));
        let pkg_snap = store.snapshot();
        let layout = layout_document_full(&pkg_snap, &measurer, None, &LayoutOptions::default())
            .expect("layout");
        let (pdf_bytes, warnings) = export_document_to_pdf(
            &ExportContext {
                package: &pkg_snap,
                layout: Some(&layout),
                fonts: Some(&fonts),
            },
            &ExportOptions::default(),
        )
        .expect("export pdf");
        assert!(warnings.is_empty(), "unexpected warnings: {warnings:?}");
        assert!(pdf_bytes.starts_with(b"%PDF-1."));
        let extracted = extract_pdf_text_via_cmaps(&pdf_bytes);
        assert!(
            extracted.contains("NodePhoto"),
            "missing drawing1 text: {extracted:?}"
        );
        assert!(
            extracted.contains("Advisor"),
            "missing OrgChart text: {extracted:?}"
        );
        let pdf_lossy = String::from_utf8_lossy(&pdf_bytes);
        assert!(
            pdf_lossy.contains("/Subtype/Image") || pdf_lossy.contains("/Subtype /Image"),
            "expected embedded SmartArt node image XObject in PDF"
        );
    }
}
