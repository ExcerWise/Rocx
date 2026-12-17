use std::collections::BTreeMap;
use std::io::Cursor;
use std::sync::Arc;

use rocx_contracts::{ImportWarningKind, PartId, ResourceLimits};
use rocx_store::{
    CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS, CONTENT_TYPE_STYLES,
    NodeKind, OPC_CONTENT_TYPES_NS, OPC_RELS_NS, OoxmlElement, OoxmlNode, OoxmlPackage,
    REL_TYPE_IMAGE, REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_SETTINGS, REL_TYPE_STYLES, WML_NS,
    diff_semantic_digests, project_final_paragraph_text, semantic_digest, write_zip_deterministic,
};
use sha2::{Digest, Sha256};

use super::import_pdf_to_docx;
use crate::limits::{MAX_PDF_BYTES, MAX_PDF_PAGES};
use crate::{
    CancellationToken, ExportContext, ExportOptions, FormatId, ImportOptions, IoError,
    export_document_to_pdf,
};

const R_NS: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const WP_NS: &str = "http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing";
const A_NS: &str = "http://schemas.openxmlformats.org/drawingml/2006/main";
const PIC_NS: &str = "http://schemas.openxmlformats.org/drawingml/2006/picture";

fn build_minimal_pdf(objects: &[String], root_obj: usize, extra_trailer: &str) -> Vec<u8> {
    let mut pdf = Vec::from(b"%PDF-1.7\n%\xE2\xE3\xCF\xD3\n".as_slice());
    let mut offsets = Vec::with_capacity(objects.len());
    for (idx, body) in objects.iter().enumerate() {
        offsets.push(pdf.len());
        let obj_num = idx + 1;
        let entry = format!("{obj_num} 0 obj\n{body}\nendobj\n");
        pdf.extend_from_slice(entry.as_bytes());
    }
    let xref_pos = pdf.len();
    let total = objects.len() + 1;
    pdf.extend_from_slice(format!("xref\n0 {total}\n0000000000 65535 f \r\n").as_bytes());
    for off in offsets {
        pdf.extend_from_slice(format!("{off:010} 00000 n \r\n").as_bytes());
    }
    pdf.extend_from_slice(
            format!(
                "trailer\n<< /Size {total} /Root {root_obj} 0 R {extra_trailer}>>\nstartxref\n{xref_pos}\n%%EOF\n"
            )
            .as_bytes(),
        );
    pdf
}

fn hex_encode(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        use std::fmt::Write as _;
        let _ = write!(out, "{b:02X}");
    }
    out
}

fn collect_kind<'a>(root: &'a OoxmlElement, kind: NodeKind, out: &mut Vec<&'a OoxmlElement>) {
    if root.kind == kind {
        out.push(root);
    }
    for child in &root.children {
        if let OoxmlNode::Element(el) = child {
            collect_kind(el, kind, out);
        }
    }
}

fn collect_elements<'a>(root: &'a OoxmlElement, local: &str, out: &mut Vec<&'a OoxmlElement>) {
    if root.local_name.as_ref() == local {
        out.push(root);
    }
    for child in &root.children {
        if let OoxmlNode::Element(el) = child {
            collect_elements(el, local, out);
        }
    }
}

fn paragraph_style_id(p: &OoxmlElement) -> Option<&str> {
    p.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("pPr"))
        .and_then(|ppr| {
            ppr.children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .find(|e| e.is_wml("pStyle"))
        })
        .and_then(|ps| ps.wml_attr("val"))
}

fn build_sample_png_bytes() -> Vec<u8> {
    let mut img = image::RgbaImage::new(16, 12);
    for y in 0..12 {
        for x in 0..16 {
            let px = if (x + y) % 2 == 0 {
                [20, 110, 200, 255]
            } else {
                [220, 80, 40, 255]
            };
            img.put_pixel(x, y, image::Rgba(px));
        }
    }
    let mut out = Vec::new();
    img.write_to(&mut Cursor::new(&mut out), image::ImageFormat::Png)
        .expect("encode png");
    out
}

fn build_test_docx_with_headings_runs_and_png(png_bytes: &[u8]) -> OoxmlPackage {
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}">
                <w:style w:type="paragraph" w:default="1" w:styleId="Normal">
                    <w:name w:val="Normal"/>
                    <w:pPr><w:spacing w:after="80" w:line="240" w:lineRule="auto"/></w:pPr>
                    <w:rPr><w:rFonts w:ascii="Calibri" w:hAnsi="Calibri"/><w:sz w:val="22"/></w:rPr>
                </w:style>
                <w:style w:type="paragraph" w:styleId="Heading1">
                    <w:name w:val="heading 1"/>
                    <w:basedOn w:val="Normal"/>
                    <w:pPr><w:outlineLvl w:val="0"/><w:spacing w:before="160" w:after="80"/></w:pPr>
                    <w:rPr><w:b/><w:sz w:val="36"/></w:rPr>
                </w:style>
                <w:style w:type="paragraph" w:styleId="Heading2">
                    <w:name w:val="heading 2"/>
                    <w:basedOn w:val="Normal"/>
                    <w:pPr><w:outlineLvl w:val="1"/><w:spacing w:before="120" w:after="60"/></w:pPr>
                    <w:rPr><w:b/><w:sz w:val="28"/></w:rPr>
                </w:style>
            </w:styles>"#
    );
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:r="{R_NS}" xmlns:wp="{WP_NS}" xmlns:a="{A_NS}" xmlns:pic="{PIC_NS}">
                <w:body>
                    <w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:t>Primary Report Title</w:t></w:r></w:p>
                    <w:p><w:pPr><w:pStyle w:val="Heading2"/></w:pPr><w:r><w:t>Executive Overview</w:t></w:r></w:p>
                    <w:p>
                        <w:r><w:t xml:space="preserve">Regular intro with </w:t></w:r>
                        <w:r><w:rPr><w:b/></w:rPr><w:t>bold phrase</w:t></w:r>
                        <w:r><w:t xml:space="preserve">, </w:t></w:r>
                        <w:r><w:rPr><w:i/></w:rPr><w:t>italic clause</w:t></w:r>
                        <w:r><w:t xml:space="preserve">, and </w:t></w:r>
                        <w:r><w:rPr><w:color w:val="B22222"/></w:rPr><w:t>crimson highlight</w:t></w:r>
                        <w:r><w:t xml:space="preserve">.</w:t></w:r>
                    </w:p>
                    <w:p>
                        <w:r>
                            <w:drawing>
                                <wp:inline distT="0" distB="0" distL="0" distR="0">
                                    <wp:extent cx="457200" cy="342900"/>
                                    <wp:docPr id="1" name="SamplePng"/>
                                    <a:graphic>
                                        <a:graphicData uri="{PIC_NS}">
                                            <pic:pic>
                                                <pic:nvPicPr><pic:cNvPr id="1" name="SamplePng"/><pic:cNvPicPr/></pic:nvPicPr>
                                                <pic:blipFill><a:blip r:embed="rIdImg1"/><a:stretch><a:fillRect/></a:stretch></pic:blipFill>
                                                <pic:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="457200" cy="342900"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></pic:spPr>
                                            </pic:pic>
                                        </a:graphicData>
                                    </a:graphic>
                                </wp:inline>
                            </w:drawing>
                        </w:r>
                    </w:p>
                    <w:p><w:r><w:t>Closing normal paragraph following the embedded raster graphic.</w:t></w:r></w:p>
                </w:body>
            </w:document>"#
    );
    let ct = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Default Extension="png" ContentType="image/png"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/></Types>"#
    );
    let root_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/><Relationship Id="rIdImg1" Type="{REL_TYPE_IMAGE}" Target="media/image1.png"/></Relationships>"#
    );

    let mut parts: BTreeMap<String, Vec<u8>> = BTreeMap::new();
    parts.insert("[Content_Types].xml".to_owned(), ct.into_bytes());
    parts.insert("_rels/.rels".to_owned(), root_rels.into_bytes());
    parts.insert(
        "word/_rels/document.xml.rels".to_owned(),
        doc_rels.into_bytes(),
    );
    parts.insert("word/document.xml".to_owned(), doc_xml.into_bytes());
    parts.insert("word/styles.xml".to_owned(), styles.into_bytes());
    parts.insert("word/settings.xml".to_owned(), settings.into_bytes());
    parts.insert("word/media/image1.png".to_owned(), png_bytes.to_vec());

    let borrowed: Vec<(String, &[u8])> = parts
        .iter()
        .map(|(k, v)| (k.clone(), v.as_slice()))
        .collect();
    let zip = write_zip_deterministic(&borrowed).expect("zip");
    OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT)
        .expect("open pkg")
        .0
}

#[test]
fn rejects_encrypted_pdf_with_encrypted_document_unsupported() {
    // 1) User-password protected PDF -> LoadPdfError::Decryption(PasswordProtected).
    let user_pwd_pdf = build_minimal_pdf(
        &[
            "<< /Type /Catalog /Pages 2 0 R >>".to_owned(),
            "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_owned(),
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] >>".to_owned(),
            format!(
                "<< /Filter /Standard /V 2 /R 3 /Length 128 /P -4 /O <{}> /U <{}> >>",
                "AA".repeat(32),
                "BB".repeat(32)
            ),
        ],
        1,
        "/Encrypt 4 0 R /ID [<0123456789ABCDEF> <0123456789ABCDEF>] ",
    );
    let err = import_pdf_to_docx(&user_pwd_pdf, &ImportOptions::default())
        .expect_err("user-password PDF must be rejected");
    assert!(err.is_encrypted_document(), "got {err:?}");

    // 2) Owner-password-only PDF (empty user password): hayro-syntax decrypts with "",
    //    so the R8 trust boundary must inspect the trailer /Encrypt entry explicitly.
    let salt = [0_u8; 8];
    let u_hash: [u8; 32] = Sha256::digest(salt).into();
    let mut u_entry = Vec::with_capacity(48);
    u_entry.extend_from_slice(&u_hash);
    u_entry.extend_from_slice(&salt);
    u_entry.extend_from_slice(&salt);
    let zero32 = hex_encode(&[0_u8; 32]);
    let zero48 = hex_encode(&[0_u8; 48]);
    let u_hex = hex_encode(&u_entry);
    let owner_only_pdf = build_minimal_pdf(
        &[
            "<< /Type /Catalog /Pages 2 0 R >>".to_owned(),
            "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_owned(),
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] >>".to_owned(),
            format!(
                "<< /Filter /Standard /V 5 /R 5 /Length 256 /P -4 /O <{zero48}> /OE <{zero32}> /U <{u_hex}> /UE <{zero32}> /CF << /StdCF << /CFM /AESV3 /Length 32 >> >> /StmF /StdCF /StrF /StdCF >>"
            ),
        ],
        1,
        "/Encrypt 4 0 R /ID [<0011223344556677> <0011223344556677>] ",
    );
    assert!(
        hayro_syntax::Pdf::new(Arc::new(owner_only_pdf.clone())).is_ok(),
        "fixture must validate hayro-syntax empty-password decryption path"
    );
    let owner_err = import_pdf_to_docx(&owner_only_pdf, &ImportOptions::default())
        .expect_err("owner-only /Encrypt PDF must still be rejected");
    assert!(owner_err.is_encrypted_document(), "got {owner_err:?}");

    // 3) Leading-byte-shifted PDF 1.5+ /Type /XRef stream with owner-only /Encrypt
    //    (without any `trailer` keyword), tested with both shifted and fallback startxref.
    let encrypt_obj = format!(
        "<< /Filter /Standard /V 5 /R 5 /Length 256 /P -4 /O <{zero48}> /OE <{zero32}> /U <{u_hex}> /UE <{zero32}> /CF << /StdCF << /CFM /AESV3 /Length 32 >> >> /StmF /StdCF /StrF /StdCF >>"
    );
    for force_fallback in [false, true] {
        let xref_stream_pdf = build_shifted_xref_stream_pdf(
            b"LEADING_GARBAGE_BYTES_",
            &[
                "<< /Type /Catalog /Pages 2 0 R >>",
                "<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] >>",
                &encrypt_obj,
            ],
            force_fallback,
        );
        assert!(
            hayro_syntax::Pdf::new(Arc::new(xref_stream_pdf.clone())).is_ok(),
            "fixture must validate hayro-syntax fallback/empty-password decryption path (force_fallback={force_fallback})"
        );
        let err = import_pdf_to_docx(&xref_stream_pdf, &ImportOptions::default())
            .expect_err("leading-shifted /Type /XRef encrypted PDF must be rejected");
        assert!(err.is_encrypted_document(), "got {err:?}");
    }

    // 4) Hex-escaped `/Encryp#74` inside a fallback /Type /XRef stream.
    let escaped_encrypt_pdf = build_shifted_xref_stream_pdf_with_name(
        b"PAD_",
        &[
            "<< /Type /Catalog /Pages 2 0 R >>",
            "<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] >>",
            &encrypt_obj,
        ],
        "/Encryp#74",
        true,
    );
    assert!(
        hayro_syntax::Pdf::new(Arc::new(escaped_encrypt_pdf.clone())).is_ok(),
        "fixture must validate hayro-syntax hex-escaped /Encryp#74 fallback decryption"
    );
    let escaped_err = import_pdf_to_docx(&escaped_encrypt_pdf, &ImportOptions::default())
        .expect_err("hex-escaped /Encryp#74 in fallback /XRef must be rejected");
    assert!(escaped_err.is_encrypted_document(), "got {escaped_err:?}");
}

#[test]
fn fallback_encrypt_scan_is_linear_on_hostile_comment_sequences_and_honors_cancel() {
    // Construct > 600 KiB valid PDF whose stream contains dense `<<%`, `<<%\n`, and `<<%>>`
    // patterns that would trigger quadratic O(N * 64 KiB) rescanning under naive `<<` probing.
    let mut hostile_payload = Vec::with_capacity(640 * 1024);
    for _ in 0..70_000 {
        hostile_payload.extend_from_slice(b"<<%");
    }
    for _ in 0..50_000 {
        hostile_payload.extend_from_slice(b"<<%\n");
    }
    for _ in 0..50_000 {
        hostile_payload.extend_from_slice(b"<<%>>");
    }
    let stream_header = format!("<< /Length {} >>\nstream\n", hostile_payload.len());
    let mut stream_obj = stream_header.into_bytes();
    stream_obj.extend_from_slice(&hostile_payload);
    stream_obj.extend_from_slice(b"\nendstream");

    let mut pdf = Vec::from(b"%PDF-1.7\n".as_slice());
    let obj_bodies: Vec<&[u8]> = vec![
        b"<< /Type /Catalog /Pages 2 0 R >>",
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Contents 4 0 R >>",
        &stream_obj,
    ];
    let mut offsets = Vec::with_capacity(obj_bodies.len());
    for (idx, body) in obj_bodies.iter().enumerate() {
        offsets.push(pdf.len());
        pdf.extend_from_slice(format!("{} 0 obj\n", idx + 1).as_bytes());
        pdf.extend_from_slice(body);
        pdf.extend_from_slice(b"\nendobj\n");
    }
    let xref_pos = pdf.len();
    pdf.extend_from_slice(b"xref\n0 5\n0000000000 65535 f \r\n");
    for off in offsets {
        pdf.extend_from_slice(format!("{off:010} 00000 n \r\n").as_bytes());
    }
    pdf.extend_from_slice(
        format!("trailer\n<< /Size 5 /Root 1 0 R >>\nstartxref\n{xref_pos}\n%%EOF\n").as_bytes(),
    );

    let started = std::time::Instant::now();
    let res = import_pdf_to_docx(&pdf, &ImportOptions::default())
        .expect("hostile <<% comment payload in valid unencrypted PDF must finish linearly");
    let elapsed = started.elapsed();
    assert!(
        elapsed < std::time::Duration::from_secs(2),
        "fallback encrypt scan took too long: {elapsed:?}"
    );
    assert!(res.lossy_source);

    // Verify periodic cancellation check inside `scan_fallback_trailers_for_encrypt` even on < 20 KiB input.
    let small_pdf = build_minimal_pdf(
        &[
            "<< /Type /Catalog /Pages 2 0 R >>".to_owned(),
            "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_owned(),
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] >>".to_owned(),
        ],
        1,
        "",
    );
    let cancel = CancellationToken::new();
    cancel.cancel();
    let err = super::scan_fallback_trailers_for_encrypt(&small_pdf, &cancel)
        .expect_err("cancelled fallback encrypt scan must return Cancelled immediately");
    assert_eq!(err, IoError::Cancelled);
}

#[test]
fn hostile_literal_escapes_and_deep_nested_dicts_finish_linearly() {
    // 1) >= 512 KiB of `(\` inside `<< ... >>` wrapped in `1 0 obj << ... >>`, both as valid PDF and via fallback scan.
    let mut backslash_payload = Vec::with_capacity(600 * 1024);
    backslash_payload.extend_from_slice(b"1 0 obj << ");
    for _ in 0..270_000 {
        backslash_payload.extend_from_slice(b"(\\");
    }
    backslash_payload.extend_from_slice(b" >> endobj\n");
    let started = std::time::Instant::now();
    let found =
        super::scan_fallback_trailers_for_encrypt(&backslash_payload, &CancellationToken::new())
            .expect("unencrypted hostile literal backslash stream must succeed");
    assert!(!found);
    assert!(
        started.elapsed() < std::time::Duration::from_secs(1),
        "backslash scan stalled: {:?}",
        started.elapsed()
    );

    // 2) 255-deep nested `<< ... >>` blocks repeated across ~260 KiB inside `obj << ... >>` with `#` escapes.
    let mut nested_block = String::from("99 0 obj ");
    for _ in 0..255 {
        nested_block.push_str("<< /#41 ");
    }
    nested_block.push('1');
    for _ in 0..255 {
        nested_block.push_str(" >>");
    }
    nested_block.push_str(" endobj\n");
    let repeat_count = (260 * 1024) / nested_block.len() + 1;
    let mut deep_payload = Vec::with_capacity(repeat_count * nested_block.len());
    for _ in 0..repeat_count {
        deep_payload.extend_from_slice(nested_block.as_bytes());
    }
    let started_deep = std::time::Instant::now();
    let found_deep =
        super::scan_fallback_trailers_for_encrypt(&deep_payload, &CancellationToken::new())
            .expect("255-deep nested dicts must finish linearly");
    assert!(!found_deep);
    assert!(
        started_deep.elapsed() < std::time::Duration::from_secs(1),
        "255-deep scan stalled: {:?}",
        started_deep.elapsed()
    );

    // 3) Full `import_pdf_to_docx` on an Invalid PDF packed with > 512 KiB of `1 0 obj << (\` finishes cleanly.
    let mut invalid_hostile = Vec::from(b"%PDF-1.7\n".as_slice());
    invalid_hostile.extend_from_slice(&backslash_payload);
    invalid_hostile.extend_from_slice(b"%%EOF\n");
    let started_inv = std::time::Instant::now();
    let inv_res = import_pdf_to_docx(&invalid_hostile, &ImportOptions::default());
    assert!(matches!(inv_res, Err(IoError::PdfImport(_))));
    assert!(
        started_inv.elapsed() < std::time::Duration::from_secs(1),
        "invalid hostile fallback stalled: {:?}",
        started_inv.elapsed()
    );
}

#[test]
fn rejects_encrypted_fallback_with_adversarial_prefix_comments_and_oversized_strings() {
    let mut ctx_salt = [0_u8; 8];
    ctx_salt.copy_from_slice(b"SALTSALT");
    let mut u_hash = [0_u8; 32];
    u_hash.copy_from_slice(&Sha256::digest(ctx_salt));
    let mut u_entry = Vec::with_capacity(48);
    u_entry.extend_from_slice(&u_hash);
    u_entry.extend_from_slice(&ctx_salt);
    u_entry.extend_from_slice(&ctx_salt);
    let zero32 = hex_encode(&[0_u8; 32]);
    let zero48 = hex_encode(&[0_u8; 48]);
    let u_hex = hex_encode(&u_entry);
    let encrypt_obj = format!(
        "<< /Filter /Standard /V 5 /R 5 /Length 256 /P -4 /O <{zero48}> /OE <{zero32}> /U <{u_hex}> /UE <{zero32}> /CF << /StdCF << /CFM /AESV3 /Length 32 >> >> /StmF /StdCF /StrF /StdCF >>"
    );

    // Case A: unclosed `<<(` in preceding comment/stream + `% endstream >>` inside /XRef dict.
    let mut pdf_a = build_shifted_xref_stream_pdf_with_extra(
        b"% <<(\n",
        &[
            "<< /Type /Catalog /Pages 2 0 R >>",
            "<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] >>",
            &encrypt_obj,
        ],
        "% ignore endstream >> comment before real encrypt\n",
        true,
    );
    // Append balancing `)` inside trailing comment after /XRef to also ensure pre-trailer unclosed `<<(` never skips /XRef.
    pdf_a.extend_from_slice(b"% )\n");
    assert!(hayro_syntax::Pdf::new(Arc::new(pdf_a.clone())).is_ok());
    let err_a = import_pdf_to_docx(&pdf_a, &ImportOptions::default())
        .expect_err("encrypted PDF preceded by <<( and % endstream >> must fail");
    assert!(err_a.is_encrypted_document(), "got {err_a:?}");

    // Case B: > 2_048-byte literal string containing `>>` before `/Encrypt` inside fallback /XRef.
    let big_literal = format!("/ExtraLit ({}>>) ", "A".repeat(2_500));
    let pdf_b = build_shifted_xref_stream_pdf_with_extra(
        b"PAD_",
        &[
            "<< /Type /Catalog /Pages 2 0 R >>",
            "<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] >>",
            &encrypt_obj,
        ],
        &big_literal,
        true,
    );
    assert!(hayro_syntax::Pdf::new(Arc::new(pdf_b.clone())).is_ok());
    let err_b = import_pdf_to_docx(&pdf_b, &ImportOptions::default())
        .expect_err("encrypted fallback PDF with >2KB literal string >> must fail");
    assert!(err_b.is_encrypted_document(), "got {err_b:?}");

    // Case C: > 2_048-byte hex string without spaces (`>>>` at close) before/around `/Encrypt`.
    let big_hex = format!("/BigHex <{}> ", "0123456789ABCDEF".repeat(160));
    let mut pdf_c = build_shifted_xref_stream_pdf_with_extra(
        b"PAD_",
        &[
            "<< /Type /Catalog /Pages 2 0 R >>",
            "<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] >>",
            &encrypt_obj,
        ],
        &big_hex,
        true,
    );
    // Also test direct `>>>` hex-string-immediately-before-dict-close case in `fallback_encrypt_scan`.
    let trailer_triple_gt = format!(
        "%PDF-1.7\n1 0 obj << /Length 0 >>\nstream\nendstream\nendobj\ntrailer << /Root 1 0 R /Encrypt 4 0 R /TailHex <{}>>>\n%%EOF\n",
        "0123456789ABCDEF".repeat(160)
    );
    assert!(
        super::scan_fallback_trailers_for_encrypt(
            trailer_triple_gt.as_bytes(),
            &CancellationToken::new(),
        )
        .expect("scan triple gt")
    );
    let _ = &mut pdf_c;
    assert!(hayro_syntax::Pdf::new(Arc::new(pdf_c.clone())).is_ok());
    let err_c = import_pdf_to_docx(&pdf_c, &ImportOptions::default())
        .expect_err("encrypted fallback PDF with >2KB hex string must fail");
    assert!(err_c.is_encrypted_document(), "got {err_c:?}");
}

fn build_shifted_xref_stream_pdf_with_extra(
    leading_junk: &[u8],
    objects: &[&str],
    extra_xref_entry: &str,
    force_fallback_startxref: bool,
) -> Vec<u8> {
    let mut inner = Vec::from(b"%PDF-1.5\n".as_slice());
    let mut offsets = Vec::with_capacity(objects.len());
    for (idx, body) in objects.iter().enumerate() {
        offsets.push(u16::try_from(inner.len()).expect("small fixture offset"));
        let num = idx + 1;
        inner.extend_from_slice(format!("{num} 0 obj\n{body}\nendobj\n").as_bytes());
    }
    let xref_obj_num = objects.len() + 1;
    let xref_rel_offset = inner.len();
    offsets.push(u16::try_from(xref_rel_offset).expect("small fixture offset"));

    let total = offsets.len() + 1;
    let mut raw_entries = Vec::with_capacity(total * 4);
    raw_entries.extend_from_slice(&[0, 0, 0, 0]);
    for off in &offsets {
        let [hi, lo] = off.to_be_bytes();
        raw_entries.extend_from_slice(&[1, hi, lo, 0]);
    }

    let stream_header = format!(
        "{xref_obj_num} 0 obj\n<< /Type /XRef /Size {total} /W [1 2 1] /Root 1 0 R {extra_xref_entry}/Encrypt 4 0 R /ID [<0011223344556677> <0011223344556677>] /Length {} >>\nstream\n",
        raw_entries.len()
    );
    inner.extend_from_slice(stream_header.as_bytes());
    inner.extend_from_slice(&raw_entries);
    inner.extend_from_slice(b"\nendstream\nendobj\n");

    let startxref_val = if force_fallback_startxref {
        999_999
    } else {
        xref_rel_offset
    };
    inner.extend_from_slice(format!("startxref\n{startxref_val}\n%%EOF\n").as_bytes());

    let mut out = Vec::with_capacity(leading_junk.len() + inner.len());
    out.extend_from_slice(leading_junk);
    out.extend_from_slice(&inner);
    out
}

fn build_shifted_xref_stream_pdf(
    leading_junk: &[u8],
    objects: &[&str],
    force_fallback_startxref: bool,
) -> Vec<u8> {
    build_shifted_xref_stream_pdf_with_name(
        leading_junk,
        objects,
        "/Encrypt",
        force_fallback_startxref,
    )
}

fn build_shifted_xref_stream_pdf_with_name(
    leading_junk: &[u8],
    objects: &[&str],
    encrypt_key_name: &str,
    force_fallback_startxref: bool,
) -> Vec<u8> {
    let mut inner = Vec::from(b"%PDF-1.5\n".as_slice());
    let mut offsets = Vec::with_capacity(objects.len());
    for (idx, body) in objects.iter().enumerate() {
        offsets.push(u16::try_from(inner.len()).expect("small fixture offset"));
        let num = idx + 1;
        inner.extend_from_slice(format!("{num} 0 obj\n{body}\nendobj\n").as_bytes());
    }
    let xref_obj_num = objects.len() + 1;
    let xref_rel_offset = inner.len();
    offsets.push(u16::try_from(xref_rel_offset).expect("small fixture offset"));

    let total = offsets.len() + 1;
    let mut raw_entries = Vec::with_capacity(total * 4);
    // Free entry 0 + in-use entries 1..=xref_obj_num (W = [1 2 1]).
    raw_entries.extend_from_slice(&[0, 0, 0, 0]);
    for off in &offsets {
        let [hi, lo] = off.to_be_bytes();
        raw_entries.extend_from_slice(&[1, hi, lo, 0]);
    }

    let stream_header = format!(
        "{xref_obj_num} 0 obj\n<< /Type /XRef /Size {total} /W [1 2 1] /Root 1 0 R {encrypt_key_name} 4 0 R /ID [<0011223344556677> <0011223344556677>] /Length {} >>\nstream\n",
        raw_entries.len()
    );
    inner.extend_from_slice(stream_header.as_bytes());
    inner.extend_from_slice(&raw_entries);
    inner.extend_from_slice(b"\nendstream\nendobj\n");

    let startxref_val = if force_fallback_startxref {
        999_999
    } else {
        xref_rel_offset
    };
    inner.extend_from_slice(format!("startxref\n{startxref_val}\n%%EOF\n").as_bytes());

    let mut out = Vec::with_capacity(leading_junk.len() + inner.len());
    out.extend_from_slice(leading_junk);
    out.extend_from_slice(&inner);
    out
}

#[test]
fn rejects_non_pdf_or_oversized_pdf_cleanly() {
    let bad_header = b"not a pdf document at all";
    assert!(matches!(
        import_pdf_to_docx(bad_header, &ImportOptions::default()),
        Err(IoError::PdfImport(_))
    ));

    let truncated = b"%PDF-1.7\n1 0 obj\n<< /Type /Catalog";
    assert!(matches!(
        import_pdf_to_docx(truncated, &ImportOptions::default()),
        Err(IoError::PdfImport(_))
    ));

    // Exceeds MAX_PDF_BYTES.
    let oversized = vec![b' '; MAX_PDF_BYTES + 1];
    assert!(matches!(
        import_pdf_to_docx(&oversized, &ImportOptions::default()),
        Err(IoError::LimitExceeded(_))
    ));

    // Exceeds MAX_PDF_PAGES.
    let mut objects = vec!["<< /Type /Catalog /Pages 2 0 R >>".to_owned()];
    let page_count = MAX_PDF_PAGES + 1;
    let kids: String = (0..page_count)
        .map(|i| format!("{} 0 R", i + 3))
        .collect::<Vec<_>>()
        .join(" ");
    objects.push(format!(
        "<< /Type /Pages /Kids [{kids}] /Count {page_count} >>"
    ));
    for _ in 0..page_count {
        objects.push("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] >>".to_owned());
    }
    let too_many_pages_pdf = build_minimal_pdf(&objects, 1, "");
    assert!(matches!(
        import_pdf_to_docx(&too_many_pages_pdf, &ImportOptions::default()),
        Err(IoError::LimitExceeded(_))
    ));

    // Cancellation honored cleanly.
    let token = CancellationToken::new();
    token.cancel();
    let valid_pdf = build_minimal_pdf(
        &[
            "<< /Type /Catalog /Pages 2 0 R >>".to_owned(),
            "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_owned(),
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] >>".to_owned(),
        ],
        1,
        "",
    );
    assert_eq!(
        import_pdf_to_docx(
            &valid_pdf,
            &ImportOptions {
                cancel: token,
                ..ImportOptions::default()
            },
        )
        .expect_err("cancelled import"),
        IoError::Cancelled
    );
}

#[test]
fn imports_exported_pdf_recovering_headings_runs_and_embedded_png() {
    let png_bytes = build_sample_png_bytes();
    let src_pkg = build_test_docx_with_headings_runs_and_png(&png_bytes);
    let export_ctx = ExportContext {
        package: &src_pkg,
        layout: None,
        fonts: None,
    };
    let (pdf_bytes, export_warnings) =
        export_document_to_pdf(&export_ctx, &ExportOptions::default()).expect("export pdf");
    assert!(export_warnings.is_empty(), "warnings: {export_warnings:?}");

    let imported =
        import_pdf_to_docx(&pdf_bytes, &ImportOptions::default()).expect("import exported pdf");
    assert_eq!(imported.format, FormatId::Pdf);
    assert!(imported.lossy_source);
    imported
        .package
        .validate_invariants()
        .expect("imported package valid");

    let saved = imported.package.to_bytes().expect("save docx");
    let (reopened, reopen_warnings) =
        OoxmlPackage::from_bytes(&saved, &ResourceLimits::DEFAULT).expect("reopen docx");
    assert!(reopen_warnings.is_empty());
    assert!(
        diff_semantic_digests(
            &semantic_digest(&imported.package),
            &semantic_digest(&reopened)
        )
        .is_empty()
    );

    let doc_root = &imported.package.main_part().root;
    let mut paragraphs = Vec::new();
    collect_kind(doc_root, NodeKind::Paragraph, &mut paragraphs);

    let h1_found = paragraphs.iter().any(|p| {
        paragraph_style_id(p) == Some("Heading1")
            && project_final_paragraph_text(p).contains("Primary Report Title")
    });
    let h2_found = paragraphs.iter().any(|p| {
        paragraph_style_id(p) == Some("Heading2")
            && project_final_paragraph_text(p).contains("Executive Overview")
    });
    assert!(h1_found, "expected recovered Heading1");
    assert!(h2_found, "expected recovered Heading2");

    let mut bolds = Vec::new();
    let mut italics = Vec::new();
    let mut colors = Vec::new();
    collect_elements(doc_root, "b", &mut bolds);
    collect_elements(doc_root, "i", &mut italics);
    collect_elements(doc_root, "color", &mut colors);
    assert!(!bolds.is_empty(), "expected recovered bold run");
    assert!(!italics.is_empty(), "expected recovered italic run");
    assert!(
        colors.iter().any(|c| c.wml_attr("val") == Some("B22222")),
        "expected recovered B22222 color run, got {colors:?}"
    );

    let media_part_id = PartId::new("word/media/pdf_img_001.png").unwrap();
    let extracted_png = imported
        .package
        .raw_part(&media_part_id)
        .expect("expected word/media/pdf_img_001.png");
    let decoded = image::load_from_memory(extracted_png).expect("valid PNG");
    assert_eq!(decoded.width(), 16);
    assert_eq!(decoded.height(), 12);
}

#[test]
fn scanned_image_only_pdf_preserves_image_and_emits_no_ocr_loss_warning() {
    // 4x3 RGB image XObject with zero text operators on the page.
    let mut raw_rgb = Vec::with_capacity(4 * 3 * 3);
    for idx in 0..12_u8 {
        raw_rgb.extend_from_slice(&[idx * 20, 120, 255 - idx * 15]);
    }
    let img_stream = format!(
        "<< /Type /XObject /Subtype /Image /Width 4 /Height 3 /ColorSpace /DeviceRGB /BitsPerComponent 8 /Length {} >>\nstream\n{}\nendstream",
        raw_rgb.len(),
        String::from_utf8_lossy(&raw_rgb)
    );
    // Note: build raw byte stream safely since raw_rgb may exceed 127.
    let mut pdf = Vec::from(b"%PDF-1.7\n%\xE2\xE3\xCF\xD3\n".as_slice());
    let mut offsets = Vec::new();
    let mut push_obj = |body: &[u8]| {
        offsets.push(pdf.len());
        let num = offsets.len();
        pdf.extend_from_slice(format!("{num} 0 obj\n").as_bytes());
        pdf.extend_from_slice(body);
        pdf.extend_from_slice(b"\nendobj\n");
    };
    push_obj(b"<< /Type /Catalog /Pages 2 0 R >>");
    push_obj(b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>");
    push_obj(
            b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << /XObject << /Im1 4 0 R >> >> /Contents 5 0 R >>",
        );
    let mut img_obj = format!(
            "<< /Type /XObject /Subtype /Image /Width 4 /Height 3 /ColorSpace /DeviceRGB /BitsPerComponent 8 /Length {} >>\nstream\n",
            raw_rgb.len()
        )
        .into_bytes();
    img_obj.extend_from_slice(&raw_rgb);
    img_obj.extend_from_slice(b"\nendstream");
    push_obj(&img_obj);
    let content = b"q 200 0 0 150 72 500 cm /Im1 Do Q";
    let content_obj = format!(
        "<< /Length {} >>\nstream\n{}\nendstream",
        content.len(),
        std::str::from_utf8(content).unwrap()
    );
    push_obj(content_obj.as_bytes());
    let _ = img_stream;

    let xref_pos = pdf.len();
    let total = offsets.len() + 1;
    pdf.extend_from_slice(format!("xref\n0 {total}\n0000000000 65535 f \r\n").as_bytes());
    for off in offsets {
        pdf.extend_from_slice(format!("{off:010} 00000 n \r\n").as_bytes());
    }
    pdf.extend_from_slice(
        format!("trailer\n<< /Size {total} /Root 1 0 R >>\nstartxref\n{xref_pos}\n%%EOF\n")
            .as_bytes(),
    );

    let imported = import_pdf_to_docx(&pdf, &ImportOptions::default()).expect("import scanned pdf");
    assert!(imported.lossy_source);
    imported
        .package
        .validate_invariants()
        .expect("valid package");

    let media_part_id = PartId::new("word/media/pdf_img_001.png").unwrap();
    let extracted_png = imported
        .package
        .raw_part(&media_part_id)
        .expect("expected embedded image");
    let decoded = image::load_from_memory(extracted_png).expect("valid PNG");
    assert_eq!(decoded.width(), 4);
    assert_eq!(decoded.height(), 3);

    assert!(
        imported.warnings.iter().any(|w| {
            w.kind == ImportWarningKind::Loss
                && w.message.contains("OCR")
                && w.message.to_ascii_lowercase().contains("disabled")
        }),
        "expected explicit no-OCR Loss warning, got {:?}",
        imported.warnings
    );
}

fn build_strict_20byte_pdf(objects: &[String], root_obj: usize, extra_trailer: &str) -> Vec<u8> {
    let mut pdf = Vec::from(b"%PDF-1.7\n%\xE2\xE3\xCF\xD3\n".as_slice());
    let mut offsets = Vec::with_capacity(objects.len());
    for (idx, body) in objects.iter().enumerate() {
        offsets.push(pdf.len());
        let obj_num = idx + 1;
        pdf.extend_from_slice(format!("{obj_num} 0 obj\n{body}\nendobj\n").as_bytes());
    }
    let xref_pos = pdf.len();
    let total = objects.len() + 1;
    // Exact 20-byte PDF xref entries: 10 digits + SP + 5 digits + SP + (f|n) + SP + LF.
    pdf.extend_from_slice(format!("xref\n0 {total}\n0000000000 65535 f \n").as_bytes());
    for off in offsets {
        pdf.extend_from_slice(format!("{off:010} 00000 n \n").as_bytes());
    }
    pdf.extend_from_slice(
            format!(
                "trailer\n<< /Size {total} /Root {root_obj} 0 R {extra_trailer}>>\nstartxref\n{xref_pos}\n%%EOF\n"
            )
            .as_bytes(),
        );
    pdf
}

fn build_strict_20byte_pdf_with_raw_xref(
    objects: &[String],
    xref_section: &str,
    root_obj: usize,
) -> Vec<u8> {
    let mut pdf = Vec::from(b"%PDF-1.7\n".as_slice());
    for (idx, body) in objects.iter().enumerate() {
        let obj_num = idx + 1;
        pdf.extend_from_slice(format!("{obj_num} 0 obj\n{body}\nendobj\n").as_bytes());
    }
    let xref_pos = pdf.len();
    let total = objects.len() + 1;
    pdf.extend_from_slice(xref_section.as_bytes());
    pdf.extend_from_slice(
        format!(
            "trailer\n<< /Size {total} /Root {root_obj} 0 R >>\nstartxref\n{xref_pos}\n%%EOF\n"
        )
        .as_bytes(),
    );
    pdf
}

fn build_r5_encrypt_dict_with_owner_password(owner_pw: &[u8]) -> String {
    let u_salt = [0x11_u8; 8];
    let u_hash: [u8; 32] = Sha256::digest(u_salt).into();
    let mut u_entry = Vec::with_capacity(48);
    u_entry.extend_from_slice(&u_hash);
    u_entry.extend_from_slice(&u_salt);
    u_entry.extend_from_slice(&u_salt);

    let o_salt = [0x22_u8; 8];
    let mut o_hash_input = Vec::with_capacity(owner_pw.len() + 8 + 48);
    o_hash_input.extend_from_slice(&owner_pw[..owner_pw.len().min(127)]);
    o_hash_input.extend_from_slice(&o_salt);
    o_hash_input.extend_from_slice(&u_entry);
    let o_hash: [u8; 32] = Sha256::digest(&o_hash_input).into();
    let mut o_entry = Vec::with_capacity(48);
    o_entry.extend_from_slice(&o_hash);
    o_entry.extend_from_slice(&o_salt);
    o_entry.extend_from_slice(&o_salt);

    let zero32 = hex_encode(&[0_u8; 32]);
    let o_hex = hex_encode(&o_entry);
    let u_hex = hex_encode(&u_entry);
    format!(
        "<< /Filter /Standard /V 5 /R 5 /Length 256 /P -4 /O <{o_hex}> /OE <{zero32}> /U <{u_hex}> /UE <{zero32}> /CF << /StdCF << /CFM /AESV3 /Length 32 >> >> /StmF /StdCF /StrF /StdCF >>"
    )
}

fn wrap_decoy_xref_with_fallback_encrypt(
    decoy_objects: &[String],
    encrypt_obj_body: &str,
    xref_section: &str,
    trailer_dict_body: &str,
) -> Vec<u8> {
    let mut pdf = Vec::from(b"%PDF-1.7\n".as_slice());
    for (idx, body) in decoy_objects.iter().enumerate() {
        let num = idx + 1;
        pdf.extend_from_slice(format!("{num} 0 obj\n{body}\nendobj\n").as_bytes());
    }
    let enc_num = decoy_objects.len() + 1;
    pdf.extend_from_slice(format!("{enc_num} 0 obj\n{encrypt_obj_body}\nendobj\n").as_bytes());
    let xref_pos = pdf.len();
    pdf.extend_from_slice(xref_section.as_bytes());
    pdf.extend_from_slice(format!("trailer\n{trailer_dict_body}\n").as_bytes());
    // Place encrypted dict AFTER decoy `trailer` so `hayro::fallback` selects it last.
    pdf.extend_from_slice(
        format!(
            "<< /Root 1 0 R /Encrypt {enc_num} 0 R /ID [<0011223344556677> <0011223344556677>] >>\n"
        )
        .as_bytes(),
    );
    pdf.extend_from_slice(format!("startxref\n{xref_pos}\n%%EOF\n").as_bytes());
    pdf
}

fn assert_decoy_triggers_hayro_empty_pw_fallback(pdf: &[u8]) {
    assert!(
        hayro_syntax::Pdf::new(Arc::new(pdf.to_vec())).is_ok(),
        "fixture must open in hayro with empty password"
    );
    assert!(
        hayro_syntax::Pdf::new_with_password(Arc::new(pdf.to_vec()), "wrong-password").is_err(),
        "fixture must trigger hayro::fallback encrypted path (not unencrypted decoy)"
    );
}

#[test]
fn rejects_decoy_clean_trailer_with_malformed_xref_and_fallback_encrypt() {
    let encrypt_obj = build_r5_encrypt_dict_with_owner_password(b"secret-owner");
    let base_objects = vec![
        "<< /Type /Catalog /Pages 2 0 R >>".to_owned(),
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_owned(),
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] >>".to_owned(),
    ];

    // Compute offsets of 1..=3 in `%PDF-1.7\n` layout.
    let mut prefix = Vec::from(b"%PDF-1.7\n".as_slice());
    let mut offsets = Vec::new();
    for (idx, body) in base_objects.iter().enumerate() {
        offsets.push(prefix.len());
        prefix.extend_from_slice(format!("{} 0 obj\n{body}\nendobj\n", idx + 1).as_bytes());
    }

    // Case (a1): 21-byte classic xref entries (` \r\n`) + decoy clean trailer.
    let xref_21 = format!(
        "xref\n0 4\n0000000000 65535 f \r\n{:010} 00000 n \r\n{:010} 00000 n \r\n{:010} 00000 n \r\n",
        offsets[0], offsets[1], offsets[2]
    );
    let pdf_21 = wrap_decoy_xref_with_fallback_encrypt(
        &base_objects,
        &encrypt_obj,
        &xref_21,
        "<< /Size 4 /Root 1 0 R >>",
    );
    assert_decoy_triggers_hayro_empty_pw_fallback(&pdf_21);
    let err_21 = import_pdf_to_docx(&pdf_21, &ImportOptions::default())
        .expect_err("21-byte decoy xref must not bypass R8 via fallback");
    assert!(err_21.is_encrypted_document(), "case a1 got {err_21:?}");

    // Case (a2): 19-byte `\n` entries + `%` comment between xref table and trailer.
    let xref_comment = format!(
        "xref\n0 4\n0000000000 65535 f\n{:010} 00000 n\n{:010} 00000 n\n{:010} 00000 n\n% comment before trailer\n",
        offsets[0], offsets[1], offsets[2]
    );
    let pdf_comment = wrap_decoy_xref_with_fallback_encrypt(
        &base_objects,
        &encrypt_obj,
        &xref_comment,
        "<< /Size 4 /Root 1 0 R >>",
    );
    assert_decoy_triggers_hayro_empty_pw_fallback(&pdf_comment);
    let err_comment = import_pdf_to_docx(&pdf_comment, &ImportOptions::default())
        .expect_err("19-byte/comment decoy xref must not bypass R8 via fallback");
    assert!(
        err_comment.is_encrypted_document(),
        "case a2 got {err_comment:?}"
    );

    // Case (b): exact 20-byte entry for root_obj (obj 1) followed by malformed entry after root_obj.
    let xref_bad_after_root = format!(
        "xref\n0 4\n0000000000 65535 f \n{:010} 00000 n \nBAD_ENTRY_00000 n \n{:010} 00000 n \n",
        offsets[0], offsets[2]
    );
    let pdf_bad_after_root = wrap_decoy_xref_with_fallback_encrypt(
        &base_objects,
        &encrypt_obj,
        &xref_bad_after_root,
        "<< /Size 4 /Root 1 0 R >>",
    );
    assert_decoy_triggers_hayro_empty_pw_fallback(&pdf_bad_after_root);
    let err_bad_after = import_pdf_to_docx(&pdf_bad_after_root, &ImportOptions::default())
        .expect_err("malformed entry after root_obj must not bypass R8");
    assert!(
        err_bad_after.is_encrypted_document(),
        "case b got {err_bad_after:?}"
    );

    // Case (c): negative `/Prev -1` in exact 20-byte decoy xref.
    let xref_20 = format!(
        "xref\n0 4\n0000000000 65535 f \n{:010} 00000 n \n{:010} 00000 n \n{:010} 00000 n \n",
        offsets[0], offsets[1], offsets[2]
    );
    let pdf_neg_prev = wrap_decoy_xref_with_fallback_encrypt(
        &base_objects,
        &encrypt_obj,
        &xref_20,
        "<< /Size 4 /Root 1 0 R /Prev -1 >>",
    );
    assert_decoy_triggers_hayro_empty_pw_fallback(&pdf_neg_prev);
    let err_neg_prev = import_pdf_to_docx(&pdf_neg_prev, &ImportOptions::default())
        .expect_err("negative /Prev decoy xref must not bypass R8");
    assert!(
        err_neg_prev.is_encrypted_document(),
        "case c got {err_neg_prev:?}"
    );

    // Case (d): primary trailer lacks `/Root` and chains via `/Prev` to older clean xref with `/Root`.
    let mut pdf_prev_root = prefix.clone();
    pdf_prev_root.extend_from_slice(format!("4 0 obj\n{encrypt_obj}\nendobj\n").as_bytes());
    let prev_xref_pos = pdf_prev_root.len();
    pdf_prev_root.extend_from_slice(xref_20.as_bytes());
    pdf_prev_root.extend_from_slice(b"trailer\n<< /Size 4 /Root 1 0 R >>\n");
    let main_xref_pos = pdf_prev_root.len();
    pdf_prev_root.extend_from_slice(xref_20.as_bytes());
    pdf_prev_root
        .extend_from_slice(format!("trailer\n<< /Size 4 /Prev {prev_xref_pos} >>\n").as_bytes());
    pdf_prev_root.extend_from_slice(
        b"<< /Root 1 0 R /Encrypt 4 0 R /ID [<0011223344556677> <0011223344556677>] >>\n",
    );
    pdf_prev_root.extend_from_slice(format!("startxref\n{main_xref_pos}\n%%EOF\n").as_bytes());
    assert_decoy_triggers_hayro_empty_pw_fallback(&pdf_prev_root);
    let err_prev_root = import_pdf_to_docx(&pdf_prev_root, &ImportOptions::default())
        .expect_err("primary trailer lacking /Root must not return CleanChain");
    assert!(
        err_prev_root.is_encrypted_document(),
        "case d got {err_prev_root:?}"
    );

    // Case (e): circular /Prev loop + non-delimited `startxref 100foo`.
    let mut pdf_cycle = prefix.clone();
    pdf_cycle.extend_from_slice(format!("4 0 obj\n{encrypt_obj}\nendobj\n").as_bytes());
    let cycle_xref_pos = pdf_cycle.len();
    pdf_cycle.extend_from_slice(xref_20.as_bytes());
    pdf_cycle.extend_from_slice(
        format!("trailer\n<< /Size 4 /Root 1 0 R /Prev {cycle_xref_pos} >>\n").as_bytes(),
    );
    pdf_cycle.extend_from_slice(
        b"<< /Root 1 0 R /Encrypt 4 0 R /ID [<0011223344556677> <0011223344556677>] >>\n",
    );
    pdf_cycle.extend_from_slice(format!("startxref\n{cycle_xref_pos}\n%%EOF\n").as_bytes());
    assert_decoy_triggers_hayro_empty_pw_fallback(&pdf_cycle);
    let err_cycle = import_pdf_to_docx(&pdf_cycle, &ImportOptions::default())
        .expect_err("circular /Prev must not return CleanChain");
    assert!(
        err_cycle.is_encrypted_document(),
        "case e cycle got {err_cycle:?}"
    );

    let mut pdf_bad_startxref = wrap_decoy_xref_with_fallback_encrypt(
        &base_objects,
        &encrypt_obj,
        &xref_20,
        "<< /Size 4 /Root 1 0 R >>",
    );
    if let Some(sx_rel) = super::rfind_subslice(&pdf_bad_startxref, b"startxref\n") {
        let eof_pos = super::rfind_subslice(&pdf_bad_startxref, b"%%EOF").unwrap();
        let mut patched = pdf_bad_startxref[..sx_rel].to_vec();
        let xref_off = super::rfind_subslice(&pdf_bad_startxref, b"xref\n0 4").expect("xref pos");
        patched.extend_from_slice(format!("startxref\n{xref_off}foo\n").as_bytes());
        patched.extend_from_slice(&pdf_bad_startxref[eof_pos..]);
        pdf_bad_startxref = patched;
    }
    assert_decoy_triggers_hayro_empty_pw_fallback(&pdf_bad_startxref);
    let err_bad_sx = import_pdf_to_docx(&pdf_bad_startxref, &ImportOptions::default())
        .expect_err("non-delimited startxref must not return CleanChain");
    assert!(
        err_bad_sx.is_encrypted_document(),
        "case e bad startxref got {err_bad_sx:?}"
    );

    // Case (f): leading space before `1 0 obj` at xref offset returns Unverified (not CleanChain),
    // direct `/Pages <<>>` at catalog offset triggers fallback & rejects encrypted PDF,
    // and broken `/Type /XRef` in `/Prev` triggers fallback & rejects encrypted PDF.
    let xref_ws_root = format!(
        "xref\n0 4\n0000000000 65535 f \n{:010} 00000 n \n{:010} 00000 n \n{:010} 00000 n \n",
        offsets[0] - 1,
        offsets[1],
        offsets[2]
    );
    let pdf_ws_root = build_strict_20byte_pdf_with_raw_xref(&base_objects, &xref_ws_root, 1);
    assert_eq!(
        super::preflight_pdf_bytes(&pdf_ws_root, &CancellationToken::new())
            .expect("preflight ws root"),
        super::XrefEncryptCheck::Unverified
    );

    let mut pdf_direct_pages = Vec::from(b"%PDF-1.7\n".as_slice());
    let bad_root_off = pdf_direct_pages.len();
    pdf_direct_pages
        .extend_from_slice(b"1 0 obj\n<< /Type /Catalog /Pages << /Count 0 >> >>\nendobj\n");
    let pages_off = pdf_direct_pages.len();
    pdf_direct_pages
        .extend_from_slice(b"2 0 obj\n<< /Type /Pages /Kids [3 0 R] /Count 1 >>\nendobj\n");
    let page_off = pdf_direct_pages.len();
    pdf_direct_pages.extend_from_slice(
        b"3 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] >>\nendobj\n",
    );
    let enc_off = pdf_direct_pages.len();
    pdf_direct_pages.extend_from_slice(format!("4 0 obj\n{encrypt_obj}\nendobj\n").as_bytes());
    // Second 1 0 obj with valid `/Pages 2 0 R` picked up when `hayro::fallback` repairs.
    pdf_direct_pages.extend_from_slice(b"1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n");
    let direct_xref_pos = pdf_direct_pages.len();
    pdf_direct_pages.extend_from_slice(
            format!(
                "xref\n0 5\n0000000000 65535 f \n{bad_root_off:010} 00000 n \n{pages_off:010} 00000 n \n{page_off:010} 00000 n \n{enc_off:010} 00000 n \ntrailer\n<< /Size 5 /Root 1 0 R >>\n"
            )
            .as_bytes(),
        );
    pdf_direct_pages.extend_from_slice(
        b"<< /Root 1 0 R /Encrypt 4 0 R /ID [<0011223344556677> <0011223344556677>] >>\n",
    );
    pdf_direct_pages.extend_from_slice(format!("startxref\n{direct_xref_pos}\n%%EOF\n").as_bytes());
    assert_decoy_triggers_hayro_empty_pw_fallback(&pdf_direct_pages);
    let err_direct_pages = import_pdf_to_docx(&pdf_direct_pages, &ImportOptions::default())
        .expect_err("direct /Pages dict at catalog offset must not return CleanChain");
    assert!(
        err_direct_pages.is_encrypted_document(),
        "case f direct pages got {err_direct_pages:?}"
    );

    let mut pdf_broken_xrefstm = prefix.clone();
    pdf_broken_xrefstm.extend_from_slice(format!("4 0 obj\n{encrypt_obj}\nendobj\n").as_bytes());
    let bad_stm_pos = pdf_broken_xrefstm.len();
    pdf_broken_xrefstm.extend_from_slice(
        b"5 0 obj\n<< /Type /XRef /Size 2 /W [0 0 0] /Length 0 >>\nstream\n\nendstream\nendobj\n",
    );
    let main_stm_xref = pdf_broken_xrefstm.len();
    pdf_broken_xrefstm.extend_from_slice(xref_20.as_bytes());
    pdf_broken_xrefstm.extend_from_slice(
        format!("trailer\n<< /Size 4 /Root 1 0 R /Prev {bad_stm_pos} >>\n").as_bytes(),
    );
    pdf_broken_xrefstm.extend_from_slice(
        b"<< /Root 1 0 R /Encrypt 4 0 R /ID [<0011223344556677> <0011223344556677>] >>\n",
    );
    pdf_broken_xrefstm.extend_from_slice(format!("startxref\n{main_stm_xref}\n%%EOF\n").as_bytes());
    assert_decoy_triggers_hayro_empty_pw_fallback(&pdf_broken_xrefstm);
    let err_broken_stm = import_pdf_to_docx(&pdf_broken_xrefstm, &ImportOptions::default())
        .expect_err("broken /Type /XRef in /Prev must not return CleanChain");
    assert!(
        err_broken_stm.is_encrypted_document(),
        "case f broken xref stream got {err_broken_stm:?}"
    );

    // Positive check: strict 20-byte unencrypted classic PDF returns CleanChain and imports cleanly.
    let strict_clean = build_strict_20byte_pdf(&base_objects, 1, "");
    let cancel = CancellationToken::new();
    assert_eq!(
        super::preflight_pdf_bytes(&strict_clean, &cancel).expect("strict clean preflight"),
        super::XrefEncryptCheck::CleanChain {
            root_obj: 1,
            root_gen: 0
        }
    );
    assert!(import_pdf_to_docx(&strict_clean, &ImportOptions::default()).is_ok());
}

#[test]
fn rejects_r5_owner_password_colliding_with_primary_probe() {
    let encrypt_obj =
        build_r5_encrypt_dict_with_owner_password(super::WRONG_PASSWORD_PROBE_A.as_bytes());
    let pdf = build_shifted_xref_stream_pdf(
        b"PAD_",
        &[
            "<< /Type /Catalog /Pages 2 0 R >>",
            "<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] >>",
            &encrypt_obj,
        ],
        true,
    );
    assert!(
        hayro_syntax::Pdf::new(Arc::new(pdf.clone())).is_ok(),
        "empty user password must succeed in hayro fallback"
    );
    assert!(
        hayro_syntax::Pdf::new_with_password(Arc::new(pdf.clone()), super::WRONG_PASSWORD_PROBE_A)
            .is_ok(),
        "owner password equal to primary probe must succeed on single-probe hayro"
    );
    let err = import_pdf_to_docx(&pdf, &ImportOptions::default())
        .expect_err("dual probe must still reject R5 PDF matching primary probe");
    assert!(err.is_encrypted_document(), "got {err:?}");
}

#[test]
fn rejects_invalid_encrypted_pdf_beyond_512_malformed_dicts_and_honors_cancel() {
    let mut invalid_encrypted = Vec::from(b"%PDF-1.7\n".as_slice());
    for idx in 1..=512_usize {
        invalid_encrypted
            .extend_from_slice(format!("{idx} 0 obj << <ZZ> # >> endobj\n").as_bytes());
    }
    invalid_encrypted.extend_from_slice(
            b"trailer << /Root 1 0 R /Encrypt 4 0 R /ID [<0011223344556677> <0011223344556677>] >>\n%%EOF\n",
        );
    let err = import_pdf_to_docx(&invalid_encrypted, &ImportOptions::default()).expect_err(
        "Invalid encrypted PDF after 512 broken dicts must never fall back to PdfImport",
    );
    assert!(
        err.is_encrypted_document() || matches!(err, IoError::LimitExceeded(_)),
        "expected EncryptedDocumentUnsupported or LimitExceeded, got {err:?}"
    );

    // Verify cancel check triggers even when 512 broken dicts start inside first < 16 KiB
    // and each extends ~200 KiB ahead before `# } >>`.
    let mut dense_overlap = Vec::with_capacity(512 * 16 + 220_000);
    for idx in 1..=512_usize {
        dense_overlap.extend_from_slice(format!("{idx} 0 obj << ").as_bytes());
    }
    dense_overlap.extend(std::iter::repeat_n(b' ', 200_000));
    dense_overlap.extend_from_slice(b"# } >>\n");
    let cancel = CancellationToken::new();
    cancel.cancel();
    let cancel_err = super::scan_fallback_trailers_for_encrypt(&dense_overlap, &cancel)
        .expect_err("cancelled scan must abort before Dict::from_bytes loops");
    assert_eq!(cancel_err, IoError::Cancelled);

    // Without cancel, dense overlapping failures still trip LimitExceeded quickly (< 1s).
    let started = std::time::Instant::now();
    let dense_err =
        super::scan_fallback_trailers_for_encrypt(&dense_overlap, &CancellationToken::new())
            .expect_err("dense overlapping broken dicts must hit budget limit");
    assert!(matches!(dense_err, IoError::LimitExceeded(_)));
    assert!(started.elapsed() < std::time::Duration::from_secs(1));
}

#[test]
fn preceded_by_indirect_obj_header_requires_delimiter_beyond_32_bytes() {
    let mut non_delimited = vec![b'x'; 40];
    non_delimited.extend_from_slice(b"foobar1 0 ");
    assert!(!super::preceded_by_indirect_obj_header(&non_delimited));

    let mut bracket_delimited = vec![b'x'; 40];
    bracket_delimited.extend_from_slice(b"[1 0 ");
    assert!(super::preceded_by_indirect_obj_header(&bracket_delimited));
}

#[test]
fn rejects_fallback_dos_bombs_within_budget() {
    let patterns: &[(&str, &[u8])] = &[
        ("unclosed_dict_lit", b"<< (\n"),
        ("obj_dict_lit", b"1 0 obj << (\n"),
        ("obj_bare_lit", b"1 0 obj (\n"),
        ("obj_array_nest", b"1 0 obj [\n"),
        ("obj_array_closed_then_lit", b"1 0 obj [ (h) (\n"),
        ("deep_comment_dict", b"<<%\n"),
        ("comment_run_dicts", b"% <<\n"),
        ("comment_lit_dicts", b"1 % << (\n"),
        ("interleaved_comment_dicts", b"<<\n1 % <<\n"),
    ];
    for (name, pattern) in patterns {
        let mut payload = Vec::from(b"%PDF-1.7\n".as_slice());
        let target = 520 * 1024;
        while payload.len() < target {
            payload.extend_from_slice(pattern);
        }
        payload.extend_from_slice(b"\n%%EOF\n");

        let started = std::time::Instant::now();
        let err = import_pdf_to_docx(&payload, &ImportOptions::default())
            .expect_err("fallback DoS bomb must be rejected");
        let elapsed = started.elapsed();
        assert!(
            matches!(err, IoError::LimitExceeded(_)),
            "{name}: expected LimitExceeded, got {err:?}"
        );
        assert!(
            elapsed < std::time::Duration::from_secs(1),
            "{name}: took too long ({elapsed:?})"
        );
    }

    // Also verify fallback-repaired Ok(pdf) containing >= 512 KiB `<< (\n` is stopped rapidly.
    let mut ok_fallback_bomb = Vec::from(
            b"%PDF-1.7\n1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj\n2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj\n3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] >> endobj\n".as_slice(),
        );
    let target = ok_fallback_bomb.len() + 520 * 1024;
    while ok_fallback_bomb.len() < target {
        ok_fallback_bomb.extend_from_slice(b"<< (\n");
    }
    ok_fallback_bomb.extend_from_slice(b"\nstartxref\n999999\n%%EOF\n");
    let started_ok = std::time::Instant::now();
    let err_ok = import_pdf_to_docx(&ok_fallback_bomb, &ImportOptions::default())
        .expect_err("fallback-repaired DoS bomb must return LimitExceeded");
    assert!(
        matches!(err_ok, IoError::LimitExceeded(_)),
        "expected LimitExceeded, got {err_ok:?}"
    );
    assert!(
        started_ok.elapsed() < std::time::Duration::from_secs(1),
        "fallback-repaired DoS stalled: {:?}",
        started_ok.elapsed()
    );

    let cancelled = CancellationToken::new();
    cancelled.cancel();
    assert_eq!(
        super::guard_fallback_dos(b"%PDF-1.7\n<< (\n", &cancelled)
            .expect_err("cancelled guard_fallback_dos must return Cancelled"),
        IoError::Cancelled
    );
}

#[test]
fn rejects_fallback_dos_comment_array_and_objstm_bypasses() {
    let assert_bomb_rejected = |name: &str, payload: &[u8]| {
        assert!(
            payload.len() >= 512 * 1024,
            "{name}: payload must be >= 512 KiB (got {})",
            payload.len()
        );
        let started = std::time::Instant::now();
        let err = import_pdf_to_docx(payload, &ImportOptions::default())
            .expect_err("fallback DoS bomb must be rejected");
        let elapsed = started.elapsed();
        assert!(
            matches!(err, IoError::LimitExceeded(_)),
            "{name}: expected LimitExceeded, got {err:?}"
        );
        assert!(
            elapsed < std::time::Duration::from_secs(1),
            "{name}: took too long ({elapsed:?})"
        );
    };

    let make_repeated = |prefix: &[u8], pattern: &[u8]| -> Vec<u8> {
        let mut payload = Vec::from(prefix);
        let target = 520 * 1024;
        while payload.len() < target {
            payload.extend_from_slice(pattern);
        }
        payload.extend_from_slice(b"\n%%EOF\n");
        payload
    };

    let padded_objstm = format!(
        "<< /Type /ObjSt#6D /Length 999999 >> % {}\nstream\n",
        "x".repeat(160)
    );
    let repeated_cases: Vec<(&str, &[u8], &[u8])> = vec![
        ("comment_split_obj_num", b"%PDF-1.7\n", b"1 % x\n 0 obj (\n"),
        ("comment_split_obj_gen", b"%PDF-1.7\n", b"1 0 % x\n obj (\n"),
        (
            "comment_split_obj_digits",
            b"%PDF-1.7\n",
            b"1 % 99\n 0 % 88\n obj (\n",
        ),
        (
            "comment_split_obj_to_array",
            b"%PDF-1.7\n",
            b"1 0 obj % x\n[\n",
        ),
        (
            "comment_split_obj_to_dict_lit",
            b"%PDF-1.7\n",
            b"1 0 obj % x\n<< (\n",
        ),
        (
            "lit_wrapped_comment_split_obj_num",
            b"%PDF-1.7\n(\n",
            b"1 % x\n 0 obj (\n",
        ),
        (
            "lit_wrapped_comment_split_obj_gen",
            b"%PDF-1.7\n(\n",
            b"1 0 % x\n obj (\n",
        ),
        (
            "lit_wrapped_comment_to_array",
            b"%PDF-1.7\n(\n",
            b"1 0 obj % x\n[\n",
        ),
        (
            "objstm_comment_gap",
            b"%PDF-1.7\n",
            b"<< /Type /ObjStm /Length 999999 >> % x\nstream\n",
        ),
        (
            "objstm_hex_escape_upper",
            b"%PDF-1.7\n",
            b"<< /Type /ObjSt#6D /Length 999999 >> stream\n",
        ),
        (
            "objstm_hex_escape_lower_comment",
            b"%PDF-1.7\n",
            b"<< /Type /ObjSt#6d /Length 999999 >> % x\nstream\n",
        ),
        (
            "objstm_padded_budget",
            b"%PDF-1.7\n",
            padded_objstm.as_bytes(),
        ),
        (
            "objstm_inside_unclosed_obj_array",
            b"%PDF-1.7\n1 0 obj [\n",
            b"<< /Type /ObjSt#6D /Length 999999 >> % x\nstream\n",
        ),
        (
            "objstm_inside_unclosed_literal",
            b"%PDF-1.7\n(\n",
            b"<< /Type /ObjSt#6D /Length 999999 >> % x\nstream\n",
        ),
    ];
    for (name, prefix, pattern) in repeated_cases {
        let payload = make_repeated(prefix, pattern);
        assert_bomb_rejected(name, &payload);
    }

    // Balanced `1 0 obj [ ... ]` nesting (depth 511 <= MAX_HAYRO_OBJECT_NESTING).
    let build_balanced_obj_array = |prefix: &[u8], open: &str| -> Vec<u8> {
        let mut payload = Vec::from(prefix);
        for _ in 0..511 {
            payload.extend_from_slice(open.as_bytes());
        }
        for _ in 0..260_000 {
            payload.extend_from_slice(b"1 ");
        }
        for _ in 0..511 {
            payload.extend_from_slice(b" ]");
        }
        payload.extend_from_slice(b"\n%%EOF\n");
        payload
    };
    assert_bomb_rejected(
        "balanced_nested_obj_array_511",
        &build_balanced_obj_array(b"%PDF-1.7\n", "1 0 obj [ "),
    );
    assert_bomb_rejected(
        "balanced_nested_comment_obj_array_511",
        &build_balanced_obj_array(b"%PDF-1.7\n", "1 0 obj % x\n[ "),
    );
    assert_bomb_rejected(
        "lit_wrapped_balanced_nested_obj_array_511",
        &build_balanced_obj_array(b"%PDF-1.7\n(\n", "1 0 obj [ "),
    );

    // Top-level `% 1 0 obj` run preceding a large closed `<< ... >>` dictionary.
    let mut comment_obj_before_dict = Vec::from(b"%PDF-1.7\n".as_slice());
    for _ in 0..5_000 {
        comment_obj_before_dict.extend_from_slice(b"% 1 0 obj\n");
    }
    comment_obj_before_dict.extend_from_slice(b"<< ");
    comment_obj_before_dict.extend(std::iter::repeat_n(b' ', 520_000));
    comment_obj_before_dict.extend_from_slice(b" >>\n%%EOF\n");
    assert_bomb_rejected("comment_obj_before_large_dict", &comment_obj_before_dict);
}

#[test]
fn allows_disjoint_literal_dict_markers_and_comment_split_valid_pdf() {
    // Disjoint balanced `( << )` sequences must drain when `)` returns paren_depth to 0
    // rather than accumulating across the whole file.
    let mut disjoint = Vec::from(b"%PDF-1.7\n".as_slice());
    for _ in 0..1_000 {
        disjoint.extend_from_slice(b"( << ) ");
        disjoint.extend(std::iter::repeat_n(b' ', 520));
    }
    disjoint.extend_from_slice(b"\n%%EOF\n");
    let cancel = CancellationToken::new();
    let mut guard = super::FallbackDosGuard::new(&disjoint, &cancel);
    let mut i = 0_usize;
    while i < disjoint.len() {
        let step = if guard.paren_depth > 0 {
            guard.step_in_literal(i).expect("step_in_literal")
        } else if guard.in_comment {
            guard.step_in_comment(i).expect("step_in_comment")
        } else {
            guard.step_normal(i).expect("step_normal")
        };
        i = i.saturating_add(step.max(1));
    }
    assert!(
        guard.in_lit_containers.is_empty(),
        "in_lit_containers must be empty after balanced literals"
    );
    assert!(
        guard.probe_bytes < 16 * 1024,
        "disjoint literal << probes leaked across literals: {}",
        guard.probe_bytes
    );

    // Valid unencrypted PDF using comment-split object headers and closed ObjStm with % comment.
    let mut pdf = Vec::from(b"%PDF-1.7\n".as_slice());
    let o1 = pdf.len();
    pdf.extend_from_slice(
        b"1 % c1\n 0 % c2\n obj % c3\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n",
    );
    let o2 = pdf.len();
    pdf.extend_from_slice(b"2 0 obj\n<< /Type /Pages /Kids [3 0 R] /Count 1 >>\nendobj\n");
    let o3 = pdf.len();
    pdf.extend_from_slice(
        b"3 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] >>\nendobj\n",
    );
    let o4 = pdf.len();
    pdf.extend_from_slice(
            b"4 0 obj\n<< /Type /ObjSt#6D /N 0 /First 0 /Length 0 >> % c4\nstream\n\nendstream\nendobj\n",
        );
    let xref_pos = pdf.len();
    pdf.extend_from_slice(
            format!(
                "xref\n0 5\n0000000000 65535 f \r\n{o1:010} 00000 n \r\n{o2:010} 00000 n \r\n{o3:010} 00000 n \r\n{o4:010} 00000 n \r\ntrailer\n<< /Size 5 /Root 1 0 R >>\nstartxref\n{xref_pos}\n%%EOF\n"
            )
            .as_bytes(),
        );
    let imported = import_pdf_to_docx(&pdf, &ImportOptions::default())
        .expect("valid PDF with comments and closed ObjStm must import cleanly");
    assert!(imported.lossy_source);
}

#[test]
fn rejects_fallback_dos_lit_comment_number_shift_and_hex_literal_bypasses() {
    let assert_bomb_rejected = |name: &str, prefix: &[u8], pattern: &[u8]| {
        let mut payload = Vec::from(prefix);
        let target = 520 * 1024;
        while payload.len() < target {
            payload.extend_from_slice(pattern);
        }
        payload.extend_from_slice(b"\n%%EOF\n");
        let started = std::time::Instant::now();
        let err = import_pdf_to_docx(&payload, &ImportOptions::default())
            .expect_err("fallback DoS bomb must be rejected");
        let elapsed = started.elapsed();
        assert!(
            matches!(err, IoError::LimitExceeded(_)),
            "{name}: expected LimitExceeded, got {err:?}"
        );
        assert!(
            elapsed < std::time::Duration::from_secs(1),
            "{name}: took too long ({elapsed:?})"
        );
    };

    let cases: &[(&str, &[u8], &[u8])] = &[
        // Finding 1: closing `)` inside `lit_comment`
        (
            "lit_comment_close_paren_nl",
            b"%PDF-1.7\n",
            b"( 1 % )\n 0 obj [\n",
        ),
        (
            "lit_comment_close_paren_cr",
            b"%PDF-1.7\n",
            b"( 1 % )\r 0 obj [\n",
        ),
        (
            "lit_comment_close_paren_pad_nl",
            b"%PDF-1.7\n",
            b"( 1 % ) pad\n 0 obj [\n",
        ),
        (
            "lit_comment_inner_parens_pad_nl",
            b"%PDF-1.7\n",
            b"( 1 % ( ) pad\n 0 obj [\n",
        ),
        (
            "lit_comment_pending_obj_close_paren",
            b"%PDF-1.7\n",
            b"( 1 0 obj % )\n [\n",
        ),
        (
            "lit_comment_nested_close_paren_pad_nl",
            b"%PDF-1.7\n",
            b"( ( 1 % ) pad\n 0 obj [\n",
        ),
        (
            "obj_lit_comment_close_paren_pad_nl",
            b"%PDF-1.7\n",
            b"1 0 obj ( 1 % ) pad\n 0 obj [\n",
        ),
        ("lit_comment_close_dict", b"%PDF-1.7\n", b"( << % )\n"),
        (
            "dict_lit_comment_close_dict",
            b"%PDF-1.7\n<< ",
            b"( << % )\n",
        ),
        // Finding 2: ObjHeaderStage decimals, trailing-minus, signs, and bare zero tokens
        ("obj_shift_decimal", b"%PDF-1.7\n", b"1 2.5 0 obj (\n"),
        ("obj_leading_dot", b"%PDF-1.7\n", b".5 0 obj (\n"),
        ("obj_trailing_minus", b"%PDF-1.7\n", b"2- 0 obj (\n"),
        ("obj_shift_trailing_minus", b"%PDF-1.7\n", b"1 2- 0 obj (\n"),
        ("obj_shift_multi_minus", b"%PDF-1.7\n", b"1 2-9- 0 obj (\n"),
        ("obj_plus_neg_zero", b"%PDF-1.7\n", b"+2 -0 0 obj (\n"),
        ("obj_shift_dot_gen", b"%PDF-1.7\n", b"1 2 .5 obj (\n"),
        ("obj_shift_neg_gen", b"%PDF-1.7\n", b"1 2 -1 obj (\n"),
        ("obj_shift_bare_minus_gen", b"%PDF-1.7\n", b"1 2 -obj (\n"),
        (
            "obj_adjacent_neg_zero",
            b"%PDF-1.7\n",
            b"1 0 obj-0 0 obj (\n",
        ),
        // Finding 3: `<hex>` inside literal containers + `<>>>` ObjStm
        (
            "lit_objstm_hex_triple_gt",
            b"%PDF-1.7\n",
            b"(\n1 0 obj << /Type /ObjStm /H <>>> stream\n",
        ),
        (
            "top_objstm_hex_triple_gt",
            b"%PDF-1.7\n",
            b"1 0 obj << /Type /ObjStm /H <>>> stream\n",
        ),
    ];

    for (name, prefix, pattern) in cases {
        assert_bomb_rejected(name, prefix, pattern);
    }

    // Direct guard checks: `<00>` clears `pending_objstm_dict_end`, invalid `<ZZ` preserves
    // `paren_depth`, and non-shiftable / invalid numbers (`-1`, `+`, `2.5.6`, `2-9.5`) do not shift.
    let cancel = CancellationToken::new();
    fn run_guard<'a>(
        input: &'a [u8],
        cancel: &'a CancellationToken,
    ) -> super::FallbackDosGuard<'a> {
        let mut guard = super::FallbackDosGuard::new(input, cancel);
        let mut i = 0_usize;
        while i < input.len() {
            let step = if guard.paren_depth > 0 {
                guard.step_in_literal(i).expect("step_in_literal")
            } else if guard.in_comment {
                guard.step_in_comment(i).expect("step_in_comment")
            } else {
                guard.step_normal(i).expect("step_normal")
            };
            i = i.saturating_add(step.max(1));
        }
        guard
    }

    for non_objstm_stream in [
        b"1 0 obj << /Type /ObjStm >> <00> stream".as_slice(),
        b"1 0 obj [ << /Type /ObjStm >> <00> stream ]".as_slice(),
        b"(\n1 0 obj [ << /Type /ObjStm >> <00> stream ]\n)".as_slice(),
    ] {
        let guard = run_guard(non_objstm_stream, &cancel);
        assert!(
            guard.pending_objstm_dict_end.is_none(),
            "stale pending_objstm_dict_end on {:?}",
            String::from_utf8_lossy(non_objstm_stream)
        );
        assert!(
            guard.active_objstm_starts.is_empty(),
            "false active_objstm_starts on {:?}",
            String::from_utf8_lossy(non_objstm_stream)
        );
    }

    let bad_hex_in_lit = run_guard(b"(\n1 0 obj << /Type /ObjStm /H <ZZ>> stream\n)", &cancel);
    assert_eq!(bad_hex_in_lit.paren_depth, 0);
    assert!(bad_hex_in_lit.in_lit_containers.is_empty());
    assert!(bad_hex_in_lit.active_objstm_starts.is_empty());

    for non_trigger in [
        b"1 -1 0 obj (".as_slice(),
        b"1 + 0 obj (".as_slice(),
        b"1 2.5.6 0 obj (".as_slice(),
        b"1 2-9.5 0 obj (".as_slice(),
    ] {
        let guard = run_guard(non_trigger, &cancel);
        assert!(
            guard.lit_triggers.is_empty(),
            "unexpected lit_trigger on {:?}",
            String::from_utf8_lossy(non_trigger)
        );
    }

    // Single-line valid PDF objects with `%` inside string literals must not leak `in_comment`.
    let single_line_literals = b"1 0 obj (50% off) endobj ".repeat(9_000);
    let single_line_guard = run_guard(&single_line_literals, &cancel);
    assert!(!single_line_guard.in_comment);
    assert_eq!(single_line_guard.comment_lit_triggers, 0);
    super::guard_fallback_dos(&single_line_literals, &cancel)
        .expect("9000 single-line literal strings with % must pass guard");

    // Valid PDF (including forced fallback repair) with `%` inside string literals and ObjStm hex attr.
    let mut valid_pdf = Vec::from(b"%PDF-1.7\n".as_slice());
    let o1 = valid_pdf.len();
    valid_pdf.extend_from_slice(
        b"1 0 obj\n<< /Title (50% off / 1 % ) /Type /Catalog /Pages 2 0 R >>\nendobj\n",
    );
    let o2 = valid_pdf.len();
    valid_pdf.extend_from_slice(b"2 0 obj\n<< /Type /Pages /Kids [3 0 R] /Count 1 >>\nendobj\n");
    let o3 = valid_pdf.len();
    valid_pdf.extend_from_slice(
        b"3 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] >>\nendobj\n",
    );
    let o4 = valid_pdf.len();
    valid_pdf.extend_from_slice(b"4 0 obj\n(50% off)\nendobj\n");
    let o5 = valid_pdf.len();
    valid_pdf.extend_from_slice(
            b"5 0 obj\n<< /Type /ObjStm /H <00> /N 0 /First 0 /Length 0 >>\nstream\n\nendstream\nendobj\n",
        );
    let xref_pos = valid_pdf.len();
    let mut fallback_valid_pdf = valid_pdf.clone();
    fallback_valid_pdf
        .extend_from_slice(b"trailer\n<< /Size 6 /Root 1 0 R >>\nstartxref\n999999\n%%EOF\n");
    valid_pdf.extend_from_slice(
            format!(
                "xref\n0 6\n0000000000 65535 f \r\n{o1:010} 00000 n \r\n{o2:010} 00000 n \r\n{o3:010} 00000 n \r\n{o4:010} 00000 n \r\n{o5:010} 00000 n \r\ntrailer\n<< /Size 6 /Root 1 0 R >>\nstartxref\n{xref_pos}\n%%EOF\n"
            )
            .as_bytes(),
        );
    for pdf_bytes in [&valid_pdf, &fallback_valid_pdf] {
        let imported = import_pdf_to_docx(pdf_bytes, &ImportOptions::default())
            .expect("valid PDF with % in string literals and hex ObjStm must import cleanly");
        assert!(imported.lossy_source);
    }
}

#[test]
fn allows_binary_streams_with_unbalanced_parens_and_non_token_dict_markers() {
    let cancel = CancellationToken::new();
    // Simulated compressed stream with unbalanced `(`, non-boundary `<<`, and closed `<< ( >>`.
    let mut payload = Vec::from(b"%PDF-1.7\n1 0 obj << /Length 400000 >>\nstream\n".as_slice());
    for k in 0..8_000 {
        payload.extend_from_slice(b"abc<<def(ghi");
        if k % 17 == 0 {
            payload.extend_from_slice(b" << (xyz) > ");
        }
        if k % 31 == 0 {
            payload.extend_from_slice(b" ( << ) ");
        }
    }
    payload.extend_from_slice(b"\nendstream\nendobj\n%%EOF\n");
    super::guard_fallback_dos(&payload, &cancel)
        .expect("binary stream noise must not trigger fallback literal-string false positive");
}

#[test]
fn repairs_recoverable_pdf_missing_eof_with_repair_warning() {
    let pdf_no_eof = b"%PDF-1.4\n1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj\n\
            2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj\n\
            3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << /Font << /F1 << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> >> >> /Contents 4 0 R >> endobj\n\
            4 0 obj << /Length 44 >>\nstream\nBT /F1 12 Tf 72 720 Td (Repaired) Tj ET\nendstream\nendobj\n\
            trailer << /Size 5 /Root 1 0 R >>";
    let res = import_pdf_to_docx(pdf_no_eof, &ImportOptions::default())
        .expect("recoverable PDF missing %%EOF must load via repair");
    assert!(
        res.warnings
            .iter()
            .any(|w| w.kind == rocx_contracts::ImportWarningKind::Repair),
        "expected Repair warning, got {:?}",
        res.warnings
    );
}
