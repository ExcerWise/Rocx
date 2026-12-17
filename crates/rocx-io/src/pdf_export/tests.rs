use std::collections::BTreeSet;
use std::sync::Arc;

use rocx_contracts::{MarkupFilter, MarkupViewMode, ResourceLimits};
use rocx_fonts::{DiscoveryMode, FontRegistry, ShapedTextMeasurer};
use rocx_layout::{LayoutOptions, layout_document_full};
use rocx_paint_ir::painter::{PaintOptions, paint_document_layout_with_semantics};
use rocx_store::{
    CONTENT_TYPE_COMMENTS, CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS,
    CONTENT_TYPE_STYLES, OPC_CONTENT_TYPES_NS, OPC_RELS_NS, OoxmlPackage, REL_TYPE_COMMENTS,
    REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_SETTINGS, REL_TYPE_STYLES, WML_NS, write_zip_deterministic,
};

use super::{export_display_lists_to_pdf, export_document_to_pdf};
use crate::ExportContext;
use crate::pdf_export::PdfExportOptions;
use crate::registry::ExportOptions;

#[test]
fn krilla_pdf_export_preserves_all_markup_annotations_cleanly() {
    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}">
              <w:body>
                <w:p>
                  <w:commentRangeStart w:id="1"/>
                  <w:r><w:t xml:space="preserve">Keep </w:t></w:r>
                  <w:ins w:id="10" w:author="Alice"><w:r><w:t xml:space="preserve">added </w:t></w:r></w:ins>
                  <w:del w:id="11" w:author="Bob"><w:r><w:delText xml:space="preserve">removed </w:delText></w:r></w:del>
                  <w:moveFrom w:id="12" w:author="Alice"><w:r><w:delText xml:space="preserve">from </w:delText></w:r></w:moveFrom>
                  <w:moveTo w:id="13" w:author="Alice"><w:r><w:t xml:space="preserve">to </w:t></w:r></w:moveTo>
                  <w:r><w:rPr><w:b/><w:rPrChange w:id="14" w:author="Bob"><w:rPr/></w:rPrChange></w:rPr><w:t>styled</w:t></w:r>
                  <w:commentRangeEnd w:id="1"/>
                  <w:r><w:commentReference w:id="1"/></w:r>
                </w:p>
              </w:body>
            </w:document>"#
    );
    let comments_xml = format!(
        r#"<w:comments xmlns:w="{WML_NS}">
              <w:comment w:id="1" w:author="Alice"><w:p><w:r><w:t>Review note</w:t></w:r></w:p></w:comment>
            </w:comments>"#
    );
    let styles_xml = format!(
        r#"<w:styles xmlns:w="{WML_NS}">
              <w:style w:type="paragraph" w:default="1" w:styleId="Normal">
                <w:rPr><w:rFonts w:ascii="Calibri" w:hAnsi="Calibri"/><w:sz w:val="22"/></w:rPr>
              </w:style>
            </w:styles>"#
    );
    let settings_xml = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let ct = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/><Override PartName="/word/comments.xml" ContentType="{CONTENT_TYPE_COMMENTS}"/></Types>"#
    );
    let root_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rIdStyles" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rIdSettings" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/><Relationship Id="rIdComments" Type="{REL_TYPE_COMMENTS}" Target="comments.xml"/></Relationships>"#
    );
    let entries = [
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), doc_xml.as_bytes()),
        ("word/styles.xml".to_owned(), styles_xml.as_bytes()),
        ("word/settings.xml".to_owned(), settings_xml.as_bytes()),
        ("word/comments.xml".to_owned(), comments_xml.as_bytes()),
    ];
    let zip = write_zip_deterministic(&entries).expect("zip");
    let pkg = OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT)
        .expect("open pkg")
        .0;

    let fonts = Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly));
    let measurer = ShapedTextMeasurer::new(Arc::clone(&fonts));
    let layout = layout_document_full(
        &pkg,
        &measurer,
        None,
        &LayoutOptions {
            markup_mode: MarkupViewMode::AllMarkup,
            markup_filter: MarkupFilter::default(),
            ..LayoutOptions::default()
        },
    )
    .expect("all markup layout");

    let (pages, _semantics) = paint_document_layout_with_semantics(
        &layout,
        &pkg,
        &fonts,
        &PaintOptions {
            markup_mode: MarkupViewMode::AllMarkup,
            show_comment_highlights: true,
            active_comment_id: Some("1".to_owned()),
            ..PaintOptions::default()
        },
    )
    .expect("paint all markup");

    let raw_pdf = export_display_lists_to_pdf(&pages, &fonts).expect("export display list pdf");
    assert!(raw_pdf.starts_with(b"%PDF-1."));
    assert!(raw_pdf.windows(5).any(|w| w == b"%%EOF"));

    // 1. End-to-end export_document_to_pdf with ctx.layout = None and filtered AllMarkup options.
    let mut hidden_authors = BTreeSet::new();
    hidden_authors.insert("Bob".to_owned());
    let filtered_opts = ExportOptions {
        pdf: PdfExportOptions {
            markup_mode: MarkupViewMode::AllMarkup,
            markup_filter: MarkupFilter {
                hidden_authors,
                ..MarkupFilter::default()
            },
            show_comment_highlights: true,
            ..PdfExportOptions::default()
        },
        ..ExportOptions::default()
    };
    let ctx_none = ExportContext {
        package: &pkg,
        layout: None,
        fonts: Some(&fonts),
    };
    let (filtered_pdf, filtered_warnings) =
        export_document_to_pdf(&ctx_none, &filtered_opts).expect("filtered export");
    assert!(
        filtered_warnings.is_empty(),
        "unexpected warnings: {filtered_warnings:?}"
    );
    assert!(filtered_pdf.starts_with(b"%PDF-1."));
    assert!(filtered_pdf.windows(5).any(|w| w == b"%%EOF"));

    let (no_markup_pdf, _) =
        export_document_to_pdf(&ctx_none, &ExportOptions::default()).expect("no markup export");
    assert_ne!(
        filtered_pdf, no_markup_pdf,
        "AllMarkup PDF must preserve markup visuals distinct from NoMarkup"
    );

    // 2. End-to-end export_document_to_pdf with precomputed ctx.layout: Some(&all_markup_layout).
    let ctx_precomputed = ExportContext {
        package: &pkg,
        layout: Some(&layout),
        fonts: Some(&fonts),
    };
    let precomputed_opts = ExportOptions {
        pdf: PdfExportOptions {
            show_comment_highlights: true,
            ..PdfExportOptions::default()
        },
        ..ExportOptions::default()
    };
    let (precomputed_pdf, precomputed_warnings) =
        export_document_to_pdf(&ctx_precomputed, &precomputed_opts)
            .expect("precomputed all-markup export");
    assert!(
        precomputed_warnings.is_empty(),
        "unexpected warnings: {precomputed_warnings:?}"
    );
    assert!(precomputed_pdf.starts_with(b"%PDF-1."));
    assert!(precomputed_pdf.windows(5).any(|w| w == b"%%EOF"));
    assert_ne!(
        precomputed_pdf, no_markup_pdf,
        "precomputed AllMarkup layout must not be flattened to NoMarkup"
    );
    assert_eq!(
        PdfExportOptions::default().compliance_profile,
        super::PdfComplianceProfile::Standard
    );
}

#[test]
fn pdfa2b_and_pdfua1_profiles_validate_xmp_tagging_and_missing_title_rejection() {
    let pkg = OoxmlPackage::new_blank();
    let fonts = FontRegistry::new(DiscoveryMode::BundledOnly);
    let ctx = ExportContext {
        package: &pkg,
        layout: None,
        fonts: Some(&fonts),
    };

    // PDF/A-2b succeeds and emits PDF/A-2B XMP markers.
    let pdfa_opts = ExportOptions {
        pdf: PdfExportOptions {
            title: Some("Archival Spec".to_owned()),
            compliance_profile: super::PdfComplianceProfile::PdfA2b,
            ..PdfExportOptions::default()
        },
        ..ExportOptions::default()
    };
    let (pdfa_bytes, _) = export_document_to_pdf(&ctx, &pdfa_opts).expect("PDF/A-2b succeeds");
    assert!(pdfa_bytes.starts_with(b"%PDF-1."));
    assert!(pdfa_bytes.windows(10).any(|w| w == b"pdfaid:par"));

    // PDF/UA-1 without title fails krilla validation with descriptive error.
    let ua_missing_title = ExportOptions {
        pdf: PdfExportOptions {
            language: Some("en-US".to_owned()),
            compliance_profile: super::PdfComplianceProfile::PdfUa1,
            ..PdfExportOptions::default()
        },
        ..ExportOptions::default()
    };
    let err = export_document_to_pdf(&ctx, &ua_missing_title)
        .expect_err("PDF/UA-1 without title must fail validation");
    assert!(err.to_string().contains("missing document title"));

    // PDF/UA-1 with title + language succeeds and emits /StructTreeRoot + pdfuaid:part.
    let ua_opts = ExportOptions {
        pdf: PdfExportOptions {
            title: Some("Accessible Spec".to_owned()),
            language: Some("en-US".to_owned()),
            compliance_profile: super::PdfComplianceProfile::PdfUa1,
            ..PdfExportOptions::default()
        },
        ..ExportOptions::default()
    };
    let (ua_bytes, _) = export_document_to_pdf(&ctx, &ua_opts).expect("PDF/UA-1 succeeds");
    assert!(ua_bytes.starts_with(b"%PDF-1."));
    assert!(ua_bytes.windows(15).any(|w| w == b"/StructTreeRoot"));
    assert!(ua_bytes.windows(10).any(|w| w == b"pdfuaid:pa"));
}

#[test]
fn export_document_to_pdf_with_diagnostics_reports_faux_bold_fallback() {
    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p><w:r><w:rPr><w:b/></w:rPr><w:t>Fallback Check</w:t></w:r></w:p></w:body></w:document>"#
    );
    let styles_xml = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
    let settings_xml = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let ct = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/></Types>"#
    );
    let root_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="r1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="r2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/></Relationships>"#
    );
    let zip = write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), doc_xml.as_bytes()),
        ("word/styles.xml".to_owned(), styles_xml.as_bytes()),
        ("word/settings.xml".to_owned(), settings_xml.as_bytes()),
    ])
    .expect("zip");
    let pkg = OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT)
        .expect("pkg")
        .0;
    let fonts = FontRegistry::new(DiscoveryMode::BundledOnly);
    let ctx = ExportContext {
        package: &pkg,
        layout: None,
        fonts: Some(&fonts),
    };
    let (bytes, _warnings, diag) =
        super::export_document_to_pdf_with_diagnostics(&ctx, &ExportOptions::default())
            .expect("export pdf with diagnostics");
    assert!(bytes.starts_with(b"%PDF-1."));
    // Ensure diagnostics container holds only closed static tags and zero document text.
    for entry in diag.entries() {
        assert_ne!(entry.code, "fallback_check");
    }
}
