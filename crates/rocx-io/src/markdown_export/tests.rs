use std::fmt::Write as _;
use std::sync::Arc;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use rocx_contracts::{ImportWarningKind, ResourceLimits};
use rocx_fonts::{DiscoveryMode, FontRegistry, ShapedTextMeasurer};
use rocx_layout::{LayoutOptions, layout_document_full};
use rocx_store::{
    CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_ENDNOTES, CONTENT_TYPE_FOOTER, CONTENT_TYPE_FOOTNOTES,
    CONTENT_TYPE_HEADER, CONTENT_TYPE_NUMBERING, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS,
    CONTENT_TYPE_STYLES, DRAWINGML_NS, MC_NS, OMML_NS, OPC_CONTENT_TYPES_NS, OPC_RELS_NS,
    OoxmlPackage, PIC_NS, REL_TYPE_ENDNOTES, REL_TYPE_FOOTER, REL_TYPE_FOOTNOTES, REL_TYPE_HEADER,
    REL_TYPE_HYPERLINK, REL_TYPE_IMAGE, REL_TYPE_NUMBERING, REL_TYPE_OFFICE_DOCUMENT,
    REL_TYPE_SETTINGS, REL_TYPE_STYLES, RELS_NS, VML_NS, WML_NS, WP_NS, WPS_NS,
    write_zip_deterministic,
};
use sha2::{Digest, Sha256};

use super::{
    InlineAtom, MAX_INLINE_DEPTH, MarkdownExportOptions, MarkdownExportOutput, MarkdownExporter,
    MarkdownLossCategory, export_document_to_markdown, inspect_markdown_save_loss,
    slice_atoms_by_utf16,
};
use crate::{
    CancellationToken, CodecCapabilities, DocumentExporter, ExportContext, ExportOptions, FormatId,
    FormatRegistry, ImportOptions, IoError, import_markdown_to_package,
};

const TINY_PNG_BYTES: &[u8] = &[
    0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44, 0x52,
    0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1F, 0x15, 0xC4,
    0x89, 0x00, 0x00, 0x00, 0x0A, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9C, 0x63, 0x00, 0x01, 0x00, 0x00,
    0x05, 0x00, 0x01, 0x0D, 0x0A, 0x2D, 0xB4, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE,
    0x42, 0x60, 0x82,
];

fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(64);
    for b in digest {
        let _ = write!(out, "{b:02x}");
    }
    out
}

struct ExtraPart<'a> {
    path: &'a str,
    content_type: &'a str,
    bytes: &'a [u8],
}

fn build_custom_package(
    doc_xml: &str,
    styles_xml: &str,
    numbering_xml: Option<&str>,
    doc_rels_extra: &str,
    extra_parts: &[ExtraPart<'_>],
) -> OoxmlPackage {
    let mut ct = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Default Extension="png" ContentType="image/png"/><Default Extension="svg" ContentType="image/svg+xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/>"#
    );
    let mut doc_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/>"#
    );

    let mut owned: Vec<(String, Vec<u8>)> = Vec::new();
    if let Some(num) = numbering_xml {
        let _ = write!(
            ct,
            r#"<Override PartName="/word/numbering.xml" ContentType="{CONTENT_TYPE_NUMBERING}"/>"#
        );
        let _ = write!(
            doc_rels,
            r#"<Relationship Id="rId3" Type="{REL_TYPE_NUMBERING}" Target="numbering.xml"/>"#
        );
        owned.push(("word/numbering.xml".to_owned(), num.as_bytes().to_vec()));
    }
    for part in extra_parts {
        if !part.content_type.is_empty() {
            let _ = write!(
                ct,
                r#"<Override PartName="/{}" ContentType="{}"/>"#,
                part.path, part.content_type
            );
        }
        owned.push((part.path.to_owned(), part.bytes.to_vec()));
    }
    ct.push_str("</Types>");
    doc_rels.push_str(doc_rels_extra);
    doc_rels.push_str("</Relationships>");

    let root_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let settings_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:settings xmlns:w="{WML_NS}"><w:defaultTabStop w:val="720"/></w:settings>"#
    );

    owned.push(("[Content_Types].xml".to_owned(), ct.into_bytes()));
    owned.push(("_rels/.rels".to_owned(), root_rels.into_bytes()));
    owned.push((
        "word/_rels/document.xml.rels".to_owned(),
        doc_rels.into_bytes(),
    ));
    owned.push(("word/document.xml".to_owned(), doc_xml.as_bytes().to_vec()));
    owned.push(("word/styles.xml".to_owned(), styles_xml.as_bytes().to_vec()));
    owned.push(("word/settings.xml".to_owned(), settings_xml.into_bytes()));

    let borrowed: Vec<(String, &[u8])> = owned
        .iter()
        .map(|(p, b)| (p.clone(), b.as_slice()))
        .collect();
    let zip = write_zip_deterministic(&borrowed).expect("zip");
    OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT)
        .expect("open package")
        .0
}

fn assert_logical_markdown_assertions(out: &MarkdownExportOutput) {
    let expected_snippets = [
        "# Main Title",
        "## Sub Title",
        "**bold**",
        "*ital*",
        "~~old~~",
        "`fn()`",
        "kept",
        "[Safe](https://example.org/ok)",
        "Unsafe",
        "- Bullet A",
        "  - Bullet Nested",
        "1. First",
        "   1. SubFirst",
        "2. Second",
        r"| Col \| One | Col Two |",
        "| --- | ---: |",
        "| Line 1<br>Line 2 | 42 |",
        "![Sample Diagram](media/img-001.png)",
        "[^1]",
        "[^1]: Footnote explanation.",
        "Shape text",
        "x+y",
    ];
    for snippet in expected_snippets {
        assert!(
            out.markdown.contains(snippet),
            "missing `{snippet}` in:\n{}",
            out.markdown
        );
    }
    for forbidden in ["deleted", "hidden", "javascript:"] {
        assert!(!out.markdown.contains(forbidden));
    }

    assert_eq!(out.media.len(), 1);
    assert_eq!(out.media[0].path, "media/img-001.png");
    assert_eq!(out.media[0].mime_type, "image/png");
    assert_eq!(out.media[0].bytes.as_ref(), TINY_PNG_BYTES);
    assert_eq!(out.media[0].sha256_hex, sha256_hex(TINY_PNG_BYTES));

    let loss_count = out
        .warnings
        .iter()
        .filter(|w| w.kind == ImportWarningKind::Loss)
        .count();
    assert!(
        loss_count >= 3,
        "expected Loss warnings for unsafe URL, vector shape, and OMML, got {:?}",
        out.warnings
    );
}

mod exports_logical_markdown;
mod inspect_markdown_save;
mod omml_split_paragraph;
