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

mod encrypted_pdf_encrypted;
mod fallback_dos_bombs;
mod tagged;
