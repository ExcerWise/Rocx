//! OpenDocument Text (`.odt`) exporter turning canonical OOXML packages into `.odt` archives.

mod drawings;
mod lists;
mod sections;
mod story;
mod styles;
mod tables;
mod xml;

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

use rocx_contracts::PartId;
use rocx_layout::PackageMetadata;
use rocx_store::{MceScope, OoxmlPackage, WarningCollector, read_tracking_settings};

use crate::limits::{MAX_FODT_BYTES, MAX_ODT_BYTES};
use crate::odt::export::drawings::MediaRegistry;
use crate::odt::export::lists::{ListStreamShared, NumberingCatalog};
use crate::odt::export::sections::{
    build_line_numbering_cfg_xml, export_master_styles_xml, read_even_and_odd_headers,
    split_body_sections,
};
use crate::odt::export::story::{
    CommentCatalog, NotesCatalog, RevisionCollector, StoryCtx, emit_story_block_slice,
};
use crate::odt::export::styles::{
    ExportStyleCatalog, ExportStyleScope, OdfTextStyleSpec, odf_common_xmlns_attrs,
    resolve_wml_color_from_elem,
};
use crate::odt::export::xml::{
    child_elements, collect_element_text, esc_attr, esc_text, find_wml_child,
};
use crate::odt::package::{
    ODF_DC_NS, ODF_META_NS, ODF_OFFICE_NS, ODT_MIME, OdtWriteEntry, write_odt_zip,
};
use crate::odt::units::ooxml_color_to_odf;
use crate::{ExportArtifact, ExportContext, ExportOptions, FormatId, IoError};

const ODT_MANIFEST_RDF: &str = concat!(
    r#"<?xml version="1.0" encoding="utf-8"?>"#,
    r#"<rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">"#,
    r#"<rdf:Description rdf:about="styles.xml"><rdf:type rdf:resource="http://docs.oasis-open.org/ns/office/1.2/meta/odf#StylesFile"/></rdf:Description>"#,
    r#"<rdf:Description rdf:about=""><ns0:hasPart xmlns:ns0="http://docs.oasis-open.org/ns/office/1.2/meta/pkg#" rdf:resource="styles.xml"/></rdf:Description>"#,
    r#"<rdf:Description rdf:about="content.xml"><rdf:type rdf:resource="http://docs.oasis-open.org/ns/office/1.2/meta/odf#ContentFile"/></rdf:Description>"#,
    r#"<rdf:Description rdf:about=""><ns0:hasPart xmlns:ns0="http://docs.oasis-open.org/ns/office/1.2/meta/pkg#" rdf:resource="content.xml"/></rdf:Description>"#,
    r#"<rdf:Description rdf:about=""><rdf:type rdf:resource="http://docs.oasis-open.org/ns/office/1.2/meta/pkg#Document"/></rdf:Description>"#,
    r#"</rdf:RDF>"#,
);

struct RenderedOdfParts {
    meta_inner_xml: String,
    office_styles_xml: String,
    master_styles_xml: String,
    tracked_changes_xml: String,
    body_xml: String,
    styles: ExportStyleCatalog,
    media: MediaRegistry,
    warnings: Vec<rocx_contracts::ImportWarning>,
}

/// Encodes the canonical OOXML package in `ctx` into OpenDocument Text (`.odt`) bytes.
///
/// # Errors
///
/// Returns [`IoError::Cancelled`] on cooperative cancellation, [`IoError::LimitExceeded`] when
/// media/style/size bounds are exceeded, or [`IoError::Odt`] when the source document part is
/// missing or serialization fails.
pub fn export_document_to_odt(
    ctx: &ExportContext<'_>,
    opts: &ExportOptions,
) -> Result<ExportArtifact, IoError> {
    let mut rendered = render_odf_document(ctx, opts, false)?;

    let mut auto_styles_xml = String::new();
    rendered
        .styles
        .styles_auto
        .write_automatic_styles_xml(&mut auto_styles_xml, &mut WarningCollector::new(0))?;
    let mut styles_fonts_xml = String::new();
    ExportStyleCatalog::write_font_face_decls_xml(
        &rendered.styles.styles_fonts,
        &mut styles_fonts_xml,
        &mut WarningCollector::new(0),
    )?;
    let xmlns = odf_common_xmlns_attrs();
    let meta_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?><office:document-meta xmlns:office="{ODF_OFFICE_NS}" xmlns:meta="{ODF_META_NS}" xmlns:dc="{ODF_DC_NS}" office:version="1.2">{}</office:document-meta>"#,
        rendered.meta_inner_xml
    );
    let settings_xml = build_settings_xml();
    let styles_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?><office:document-styles {xmlns} office:version="1.2">{styles_fonts_xml}{}{auto_styles_xml}{}</office:document-styles>"#,
        rendered.office_styles_xml, rendered.master_styles_xml
    );
    let content_xml = build_content_xml(
        &rendered.styles,
        &rendered.tracked_changes_xml,
        &rendered.body_xml,
        &mut WarningCollector::new(0),
    )?;

    let mut entries = vec![
        OdtWriteEntry {
            path: "meta.xml",
            bytes: meta_xml.as_bytes(),
            media_type: "text/xml",
        },
        OdtWriteEntry {
            path: "settings.xml",
            bytes: settings_xml.as_bytes(),
            media_type: "text/xml",
        },
        OdtWriteEntry {
            path: "styles.xml",
            bytes: styles_xml.as_bytes(),
            media_type: "text/xml",
        },
        OdtWriteEntry {
            path: "content.xml",
            bytes: content_xml.as_bytes(),
            media_type: "text/xml",
        },
        OdtWriteEntry {
            path: "manifest.rdf",
            bytes: ODT_MANIFEST_RDF.as_bytes(),
            media_type: "application/rdf+xml",
        },
    ];
    entries.extend(rendered.media.to_zip_entries());

    let bytes = write_odt_zip(&entries, &opts.limits, &opts.cancel)?;
    let max_bytes = opts.limits.max_package_bytes.min(MAX_ODT_BYTES);
    if bytes.len() > max_bytes {
        return Err(IoError::LimitExceeded(format!(
            "exported ODT size ({}) exceeds byte budget ({max_bytes})",
            bytes.len()
        )));
    }
    let _ = &mut rendered.warnings;

    Ok(ExportArtifact {
        bytes,
        format: FormatId::Odt,
        warnings: rendered.warnings,
        diagnostics: rocx_contracts::FidelityDiagnostics::new(),
        sidecar_media: Vec::new(),
    })
}

pub(crate) fn export_document_to_fodt_impl(
    ctx: &ExportContext<'_>,
    opts: &ExportOptions,
) -> Result<ExportArtifact, IoError> {
    let mut rendered = render_odf_document(ctx, opts, true)?;
    let mut dummy_warn = WarningCollector::new(0);
    let mut all_fonts = rendered.styles.content_fonts.clone();
    all_fonts.extend(rendered.styles.styles_fonts.iter().cloned());

    let mut fonts_xml = String::new();
    ExportStyleCatalog::write_font_face_decls_xml(&all_fonts, &mut fonts_xml, &mut dummy_warn)?;

    let mut auto_styles_xml = String::new();
    rendered
        .styles
        .content_auto
        .write_automatic_styles_xml(&mut auto_styles_xml, &mut dummy_warn)?;

    let xmlns = odf_common_xmlns_attrs();
    let doc = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<office:document {xmlns} office:version="1.2" office:mimetype="{ODT_MIME}">{}{}<office:scripts/>{fonts_xml}{}{auto_styles_xml}{}<office:body><office:text>{}{}</office:text></office:body></office:document>"#,
        rendered.meta_inner_xml,
        "<office:settings/>",
        rendered.office_styles_xml,
        rendered.master_styles_xml,
        rendered.tracked_changes_xml,
        rendered.body_xml
    );
    let bytes = doc.into_bytes();
    let max_bytes = opts.limits.max_package_bytes.min(MAX_FODT_BYTES);
    if bytes.len() > max_bytes {
        return Err(IoError::LimitExceeded(format!(
            "exported FODT size ({}) exceeds byte budget ({max_bytes})",
            bytes.len()
        )));
    }
    let _ = &mut rendered.styles;

    Ok(ExportArtifact {
        bytes,
        format: FormatId::Fodt,
        warnings: rendered.warnings,
        diagnostics: rocx_contracts::FidelityDiagnostics::new(),
        sidecar_media: Vec::new(),
    })
}

fn render_odf_document(
    ctx: &ExportContext<'_>,
    opts: &ExportOptions,
    flat_xml: bool,
) -> Result<RenderedOdfParts, IoError> {
    opts.cancel.check()?;
    let pkg = ctx.package;
    let doc_part = pkg.main_part_id().clone();
    let doc = pkg
        .part(&doc_part)
        .ok_or_else(|| IoError::Odt("missing required word/document.xml part".to_owned()))?;
    let body = find_wml_child(&doc.root, "body")
        .ok_or_else(|| IoError::Odt("missing <w:body> in word/document.xml".to_owned()))?;

    let mut warnings = WarningCollector::new(opts.limits.max_warnings);
    let metadata = PackageMetadata::from_package(pkg);
    let track_revisions = read_tracking_settings(pkg).track_revisions;
    let even_and_odd = read_even_and_odd_headers(pkg);

    let mut styles = ExportStyleCatalog::from_package(pkg);
    styles.flat_xml = flat_xml;
    let mut numbering = NumberingCatalog::from_package(pkg, &styles.theme);
    let comments = CommentCatalog::from_package(pkg);
    let notes = NotesCatalog::from_package(pkg);
    let mut media = MediaRegistry::default();
    media.flat_xml = flat_xml;
    let mut list_shared = ListStreamShared::default();
    let mut revisions = RevisionCollector::default();

    let page_background_odf = find_wml_child(&doc.root, "background")
        .and_then(|bg| resolve_wml_color_from_elem(bg, "color", &styles.theme))
        .and_then(|c| ooxml_color_to_odf(&c))
        .filter(|odf| odf != "transparent");

    let sections = split_body_sections(
        pkg,
        &doc_part,
        body,
        &styles.theme,
        page_background_odf.as_deref(),
        &mut warnings,
    );
    styles.set_line_numbering_xml(build_line_numbering_cfg_xml(&sections));

    let mce_scope = MceScope::from_part_body(pkg.part(&doc_part));
    let mut story_ctx = StoryCtx {
        pkg,
        owner_part: doc_part,
        mce_scope,
        styles: &mut styles,
        numbering: &mut numbering,
        media: &mut media,
        list_shared: &mut list_shared,
        comments: &comments,
        notes: &notes,
        revisions: &mut revisions,
        emitted_comments: BTreeSet::new(),
        emitted_comment_ends: BTreeSet::new(),
        unanchored_root_comments: Vec::new(),
        bookmarks_by_id: BTreeMap::new(),
        pending_master_page: None,
        pending_page_number: None,
        cell_overrides: None,
        para_text_spec: OdfTextStyleSpec::default(),
        table_depth: 0,
        table_seq: 0,
        note_depth: 0,
        cancel: &opts.cancel,
        warnings: &mut warnings,
    };

    let master_styles_xml = export_master_styles_xml(&sections, even_and_odd, &mut story_ctx)?;

    story_ctx.prepare_unanchored_comments(body);
    let mut body_xml = String::new();
    for (idx, sec) in sections.iter().enumerate() {
        opts.cancel.check()?;
        story_ctx.pending_master_page = if idx > 0 {
            Some(sec.spec.master_page_name.clone())
        } else {
            None
        };
        story_ctx.pending_page_number = sec.spec.page_num_start;
        emit_story_block_slice(
            &sec.blocks,
            &mut body_xml,
            ExportStyleScope::Content,
            &mut story_ctx,
        )?;
        flush_trailing_section_break(&mut body_xml, &mut story_ctx)?;
    }
    if body_xml.is_empty() {
        body_xml.push_str(r#"<text:p text:style-name="Standard"/>"#);
    }

    let mut tracked_changes_xml = String::new();
    story_ctx.revisions.write_tracked_changes_xml(
        &mut tracked_changes_xml,
        track_revisions,
        story_ctx.warnings,
    )?;
    drop(story_ctx);

    let core_lang = read_core_language(pkg);
    let meta_inner_xml = build_meta_inner_xml(&metadata, core_lang.as_deref(), &mut warnings)?;

    let mut list_styles_xml = String::new();
    if flat_xml {
        numbering.write_list_styles_xml(
            &mut list_styles_xml,
            &mut styles.content_fonts,
            &mut styles.content_auto,
            &mut warnings,
        )?;
    } else {
        numbering.write_list_styles_xml(
            &mut list_styles_xml,
            &mut styles.styles_fonts,
            &mut styles.styles_auto,
            &mut warnings,
        )?;
    }
    let mut office_styles_xml = String::new();
    styles.write_office_styles_xml(&mut office_styles_xml, &list_styles_xml, &mut warnings)?;

    Ok(RenderedOdfParts {
        meta_inner_xml,
        office_styles_xml,
        master_styles_xml,
        tracked_changes_xml,
        body_xml,
        styles,
        media,
        warnings: warnings.into_warnings(),
    })
}

fn flush_trailing_section_break(
    body_xml: &mut String,
    ctx: &mut StoryCtx<'_>,
) -> Result<(), IoError> {
    if ctx.pending_master_page.is_none() && ctx.pending_page_number.is_none() {
        return Ok(());
    }
    let (mp, pg) = ctx.take_pending_section_attrs();
    let inner = match pg {
        Some(n) => format!(r#"<style:paragraph-properties style:page-number="{n}"/>"#),
        None => String::new(),
    };
    let (auto, _) = ctx.styles.auto_scope_mut(ExportStyleScope::Content);
    let sname = auto.register(
        "paragraph",
        "P",
        Some("Standard"),
        mp.as_deref(),
        None,
        inner,
    )?;
    let esc_st = esc_attr(&sname, ctx.warnings)?;
    let _ = write!(body_xml, r#"<text:p text:style-name="{esc_st}"/>"#);
    Ok(())
}

fn read_core_language(pkg: &OoxmlPackage) -> Option<String> {
    let core_id = PartId::new("docProps/core.xml").ok()?;
    let part = pkg.part(&core_id)?;
    for child in child_elements(&part.root) {
        if child.namespace.as_str() == ODF_DC_NS && child.local_name.as_ref() == "language" {
            let txt = collect_element_text(child);
            let trimmed = txt.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_owned());
            }
        }
    }
    None
}

fn build_meta_inner_xml(
    meta: &PackageMetadata,
    language: Option<&str>,
    warnings: &mut WarningCollector,
) -> Result<String, IoError> {
    let mut out = String::from("<office:meta><meta:generator>Rocx</meta:generator>");
    if let Some(title) = meta.title.as_deref().filter(|s| !s.is_empty()) {
        let esc = esc_text(title, warnings)?;
        let _ = write!(out, "<dc:title>{esc}</dc:title>");
    }
    if let Some(desc) = meta.comments.as_deref().filter(|s| !s.is_empty()) {
        let esc = esc_text(desc, warnings)?;
        let _ = write!(out, "<dc:description>{esc}</dc:description>");
    }
    if let Some(subj) = meta.subject.as_deref().filter(|s| !s.is_empty()) {
        let esc = esc_text(subj, warnings)?;
        let _ = write!(out, "<dc:subject>{esc}</dc:subject>");
    }
    if let Some(lang) = language.filter(|s| !s.is_empty()) {
        let esc = esc_text(lang, warnings)?;
        let _ = write!(out, "<dc:language>{esc}</dc:language>");
    }
    let creator = meta
        .author
        .as_deref()
        .filter(|s| !s.is_empty())
        .or_else(|| meta.last_saved_by.as_deref().filter(|s| !s.is_empty()));
    if let Some(author) = creator {
        let esc = esc_text(author, warnings)?;
        let _ = write!(out, "<dc:creator>{esc}</dc:creator>");
        let _ = write!(out, "<meta:initial-creator>{esc}</meta:initial-creator>");
    }
    if let Some(kw) = meta.keywords.as_deref().filter(|s| !s.is_empty()) {
        for part in kw.split([',', ';']) {
            let trimmed = part.trim();
            if !trimmed.is_empty() {
                let esc = esc_text(trimmed, warnings)?;
                let _ = write!(out, "<meta:keyword>{esc}</meta:keyword>");
            }
        }
    }
    if let Some(created) = meta.created.as_deref().filter(|s| !s.is_empty()) {
        let esc = esc_text(created, warnings)?;
        let _ = write!(out, "<meta:creation-date>{esc}</meta:creation-date>");
    }
    if let Some(modified) = meta.modified.as_deref().filter(|s| !s.is_empty()) {
        let esc = esc_text(modified, warnings)?;
        let _ = write!(out, "<dc:date>{esc}</dc:date>");
    }
    out.push_str("</office:meta>");
    Ok(out)
}

fn build_settings_xml() -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?><office:document-settings xmlns:office="{ODF_OFFICE_NS}" office:version="1.2"><office:settings/></office:document-settings>"#
    )
}

fn build_content_xml(
    styles: &ExportStyleCatalog,
    tracked_changes_xml: &str,
    body_xml: &str,
    warnings: &mut WarningCollector,
) -> Result<String, IoError> {
    let mut fonts_xml = String::new();
    ExportStyleCatalog::write_font_face_decls_xml(&styles.content_fonts, &mut fonts_xml, warnings)?;

    let mut auto_styles_xml = String::new();
    styles
        .content_auto
        .write_automatic_styles_xml(&mut auto_styles_xml, warnings)?;

    let xmlns = odf_common_xmlns_attrs();
    Ok(format!(
        r#"<?xml version="1.0" encoding="UTF-8"?><office:document-content {xmlns} office:version="1.2"><office:scripts/>{fonts_xml}{auto_styles_xml}<office:body><office:text>{tracked_changes_xml}{body_xml}</office:text></office:body></office:document-content>"#
    ))
}

#[cfg(test)]
mod tests {
    use std::io::Write as _;

    use rocx_contracts::{ImportWarningKind, ResourceLimits};
    use rocx_store::{CONTENT_TYPE_COMMENTS_EXTENDED, OoxmlPackage, list_comments};

    use super::*;
    use crate::odt::import::import_odt_to_package;
    use crate::odt::package::sniff_odt_zip_magic;
    use crate::{CancellationToken, ImportOptions};

    fn minimal_2x2_png() -> Vec<u8> {
        let mut buf = Vec::new();
        let img = image::RgbaImage::from_pixel(2, 2, image::Rgba([255, 0, 0, 255]));
        image::DynamicImage::ImageRgba8(img)
            .write_to(&mut std::io::Cursor::new(&mut buf), image::ImageFormat::Png)
            .expect("png encode");
        buf
    }

    fn build_test_package(
        xml_parts: &[(&str, &str)],
        doc_rels: &str,
        raw_media: &[(&str, &[u8])],
    ) -> OoxmlPackage {
        let mut has_core = false;
        let mut content_types = String::from(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">
  <Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>
  <Default Extension="xml" ContentType="application/xml"/>
  <Default Extension="png" ContentType="image/png"/>
  <Default Extension="svg" ContentType="image/svg+xml"/>
  <Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/>
"#,
        );
        for &(path, _) in xml_parts {
            if path == "docProps/core.xml" {
                has_core = true;
            }
            let ct = match path {
                "word/styles.xml" => {
                    "application/vnd.openxmlformats-officedocument.wordprocessingml.styles+xml"
                }
                "word/settings.xml" => {
                    "application/vnd.openxmlformats-officedocument.wordprocessingml.settings+xml"
                }
                "word/theme/theme1.xml" => {
                    "application/vnd.openxmlformats-officedocument.theme+xml"
                }
                "word/numbering.xml" => {
                    "application/vnd.openxmlformats-officedocument.wordprocessingml.numbering+xml"
                }
                "word/footnotes.xml" => {
                    "application/vnd.openxmlformats-officedocument.wordprocessingml.footnotes+xml"
                }
                "word/endnotes.xml" => {
                    "application/vnd.openxmlformats-officedocument.wordprocessingml.endnotes+xml"
                }
                "word/comments.xml" => {
                    "application/vnd.openxmlformats-officedocument.wordprocessingml.comments+xml"
                }
                "word/commentsExtended.xml" => CONTENT_TYPE_COMMENTS_EXTENDED,
                "docProps/core.xml" => "application/vnd.openxmlformats-package.core-properties+xml",
                p if p.starts_with("word/header") => {
                    "application/vnd.openxmlformats-officedocument.wordprocessingml.header+xml"
                }
                p if p.starts_with("word/footer") => {
                    "application/vnd.openxmlformats-officedocument.wordprocessingml.footer+xml"
                }
                _ => continue,
            };
            let _ = write!(
                content_types,
                r#"  <Override PartName="/{path}" ContentType="{ct}"/>"#
            );
        }
        content_types.push_str("</Types>");

        let core_rel = if has_core {
            r#"<Relationship Id="rIdCore" Type="http://schemas.openxmlformats.org/package/2006/relationships/metadata/core-properties" Target="docProps/core.xml"/>"#
        } else {
            ""
        };
        let root_rels = format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rIdDoc" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/>
  {core_rel}
</Relationships>"#
        );

        let mut buf = std::io::Cursor::new(Vec::new());
        {
            let mut zw = zip::ZipWriter::new(&mut buf);
            let opts = zip::write::SimpleFileOptions::default();
            zw.start_file("[Content_Types].xml", opts).expect("ct");
            zw.write_all(content_types.as_bytes()).expect("ct write");
            zw.start_file("_rels/.rels", opts).expect("root rels");
            zw.write_all(root_rels.as_bytes()).expect("rels write");
            let rels_bytes = if doc_rels.trim().is_empty() {
                r#"<?xml version="1.0" encoding="UTF-8"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"/>"#
            } else {
                doc_rels
            };
            zw.start_file("word/_rels/document.xml.rels", opts)
                .expect("doc rels");
            zw.write_all(rels_bytes.as_bytes()).expect("doc rels write");
            for &(path, xml) in xml_parts {
                zw.start_file(path, opts).expect("part");
                zw.write_all(xml.as_bytes()).expect("part write");
            }
            for &(path, bytes) in raw_media {
                zw.start_file(path, opts).expect("media");
                zw.write_all(bytes).expect("media write");
            }
            zw.finish().expect("finish zip");
        }
        let (pkg, _warnings) =
            OoxmlPackage::from_bytes(&buf.into_inner(), &ResourceLimits::DEFAULT)
                .expect("load pkg");
        pkg
    }

    #[test]
    fn xml_helpers_sanitize_and_escape_cleanly() {
        let mut warnings = WarningCollector::new(64);
        let clean = xml::esc_text("A & B < C\u{0007}D", &mut warnings).expect("esc");
        assert_eq!(clean, "A &amp; B &lt; CD");
        assert!(!warnings.into_warnings().is_empty());

        let nc = xml::sanitize_odf_ncname("123 My Style!", "S");
        assert!(nc.starts_with("S_123"));
    }

    #[test]
    fn encode_odf_whitespace_preserves_leading_trailing_and_multi_spaces() {
        let mut w = WarningCollector::new(64);
        let mut out = String::new();
        story::write_odf_text_with_ws("  Hello   World  ", &mut out, &mut w).expect("ws");
        assert_eq!(
            out,
            r#"<text:s text:c="2"/>Hello <text:s text:c="2"/>World<text:s text:c="2"/>"#
        );

        let mut single = String::new();
        story::write_odf_text_with_ws("Normal prose", &mut single, &mut w).expect("ws");
        assert_eq!(single, "Normal prose");

        let mut after_ctrl = String::new();
        story::write_odf_text_with_ws("A\t B\n C", &mut after_ctrl, &mut w).expect("ws");
        assert_eq!(
            after_ctrl,
            "A<text:tab/><text:s/>B<text:line-break/><text:s/>C"
        );
    }

    #[test]
    fn export_respects_cancellation_and_missing_document_part() {
        let pkg = OoxmlPackage::new_blank();
        let cancel = CancellationToken::new();
        cancel.cancel();
        let err = export_document_to_odt(
            &ExportContext {
                package: &pkg,
                layout: None,
                fonts: None,
            },
            &ExportOptions {
                cancel,
                ..ExportOptions::default()
            },
        )
        .expect_err("cancelled");
        assert!(matches!(err, IoError::Cancelled));

        let bare = build_test_package(
            &[(
                "word/document.xml",
                r#"<?xml version="1.0" encoding="UTF-8"?><w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"/>"#,
            )],
            "",
            &[],
        );
        let err2 = export_document_to_odt(
            &ExportContext {
                package: &bare,
                layout: None,
                fonts: None,
            },
            &ExportOptions::default(),
        )
        .expect_err("missing w:body");
        assert!(matches!(err2, IoError::Odt(_)));
    }

    #[test]
    fn export_theme_colors_fonts_table_grid_and_revisions() {
        let theme_xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<a:theme xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" name="Office">
  <a:themeElements>
    <a:clrScheme name="Custom">
      <a:dk1><a:sysClr val="windowText" lastClr="000000"/></a:dk1>
      <a:lt1><a:srgbClr val="FFFFFF"/></a:lt1>
      <a:dk2><a:srgbClr val="1F497D"/></a:dk2>
      <a:lt2><a:srgbClr val="EEECE1"/></a:lt2>
      <a:accent1><a:srgbClr val="4F81BD"/></a:accent1>
      <a:accent2><a:srgbClr val="C0504D"/></a:accent2>
      <a:accent3><a:srgbClr val="9BBB59"/></a:accent3>
      <a:accent4><a:srgbClr val="8064A2"/></a:accent4>
      <a:accent5><a:srgbClr val="4BACC6"/></a:accent5>
      <a:accent6><a:srgbClr val="F79646"/></a:accent6>
      <a:hlink><a:srgbClr val="0000FF"/></a:hlink>
      <a:folHlink><a:srgbClr val="800080"/></a:folHlink>
    </a:clrScheme>
    <a:fontScheme name="CustomFonts">
      <a:majorFont><a:latin typeface="Cambria"/></a:majorFont>
      <a:minorFont><a:latin typeface="Calibri"/></a:minorFont>
    </a:fontScheme>
  </a:themeElements>
</a:theme>"#;

        let styles_xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<w:styles xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
  <w:docDefaults><w:rPrDefault><w:rPr><w:rFonts w:asciiTheme="minorHAnsi"/><w:sz w:val="22"/></w:rPr></w:rPrDefault></w:docDefaults>
  <w:style w:type="paragraph" w:styleId="Heading1"><w:name w:val="heading 1"/><w:pPr><w:outlineLvl w:val="0"/></w:pPr><w:rPr><w:rFonts w:asciiTheme="majorHAnsi"/><w:b/><w:sz w:val="32"/></w:rPr></w:style>
  <w:style w:type="table" w:styleId="CustomBand">
    <w:name w:val="Custom Band"/>
    <w:tblStylePr w:type="firstRow">
      <w:rPr><w:b/><w:color w:val="FFFFFF"/></w:rPr>
      <w:tcPr><w:shd w:val="clear" w:fill="1F497D"/></w:tcPr>
    </w:tblStylePr>
  </w:style>
</w:styles>"#;

        let doc_xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">
  <w:body>
    <w:p><w:pPr><w:pStyle w:val="Heading1"/><w:pPrChange w:id="1" w:author="Bob" w:date="2026-01-01T00:00:00Z"><w:pPr/></w:pPrChange></w:pPr><w:r><w:t>Theme Heading</w:t></w:r></w:p>
    <w:p><w:r><w:rPr><w:color w:themeColor="accent1"/><w:highlight w:val="yellow"/><w:rPrChange w:id="2" w:author="Alice" w:date="2026-01-01T00:00:00Z"><w:rPr/></w:rPrChange></w:rPr><w:t>Colored</w:t></w:r><w:ins w:author="Alice" w:date="2026-01-01T00:00:00Z"><w:r><w:t> Added</w:t></w:r></w:ins><w:del w:author="Bob" w:date="2026-01-02T00:00:00Z"><w:r><w:delText> Gone</w:delText></w:r></w:del></w:p>
    <w:p><w:moveFrom w:author="Carl" w:date="2026-01-03T00:00:00Z"><w:r><w:t>MovedOld</w:t></w:r></w:moveFrom><w:moveTo w:author="Carl" w:date="2026-01-03T00:00:00Z"><w:r><w:t>MovedNew</w:t></w:r></w:moveTo></w:p>
    <w:tbl>
      <w:tblPr><w:tblStyle w:val="TableGrid"/><w:tblLook w:firstRow="1"/></w:tblPr>
      <w:tblGrid><w:gridCol w:w="2880"/><w:gridCol w:w="2880"/></w:tblGrid>
      <w:tr><w:trPr><w:tblHeader/></w:trPr><w:tc><w:tcPr><w:gridSpan w:val="2"/></w:tcPr><w:p><w:r><w:t>SpanHdr</w:t></w:r></w:p></w:tc></w:tr>
      <w:tr><w:tc><w:tcPr><w:vMerge w:val="restart"/></w:tcPr><w:p><w:r><w:t>VTop</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>R1C2</w:t></w:r></w:p></w:tc></w:tr>
      <w:tr><w:tc><w:tcPr><w:vMerge/></w:tcPr><w:p/></w:tc><w:tc><w:p><w:r><w:t>R2C2</w:t></w:r></w:p></w:tc></w:tr>
    </w:tbl>
    <w:sectPr><w:pgSz w:w="12240" w:h="15840"/></w:sectPr>
  </w:body>
</w:document>"#;

        let doc_rels = r#"<?xml version="1.0" encoding="UTF-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rIdTheme" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/theme" Target="theme/theme1.xml"/>
  <Relationship Id="rIdStyles" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles" Target="styles.xml"/>
</Relationships>"#;
        let pkg = build_test_package(
            &[
                ("word/theme/theme1.xml", theme_xml),
                ("word/styles.xml", styles_xml),
                ("word/document.xml", doc_xml),
            ],
            doc_rels,
            &[],
        );

        let artifact = export_document_to_odt(
            &ExportContext {
                package: &pkg,
                layout: None,
                fonts: None,
            },
            &ExportOptions::default(),
        )
        .expect("odt export");
        assert!(sniff_odt_zip_magic(&artifact.bytes));
        assert!(
            artifact
                .warnings
                .iter()
                .any(|w| w.message.contains("moveFrom"))
        );
        assert!(
            artifact
                .warnings
                .iter()
                .any(|w| w.message.contains("moveTo"))
        );

        let imported = import_odt_to_package(&artifact.bytes, &ImportOptions::default())
            .expect("reimport odt");
        assert_eq!(imported.format, FormatId::Odt);
        let re_doc = imported.package.main_part();
        let re_bytes = rocx_store::serialize_ooxml_part(re_doc).expect("xml");
        let re_xml = String::from_utf8_lossy(&re_bytes);
        assert!(re_xml.contains("Theme Heading"));
        assert!(re_xml.contains("4F81BD"));
        assert!(re_xml.contains("Added"));
        assert!(re_xml.contains("Gone"));
        assert!(re_xml.contains("MovedNew"));
        assert!(re_xml.contains("SpanHdr"));
        assert!(re_xml.contains("w:gridSpan w:val=\"2\""));
        assert!(re_xml.contains("w:vMerge"));
    }

    #[test]
    fn export_drawings_svg_crop_rot_opacity_and_external_link_loss() {
        let png = minimal_2x2_png();
        let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" width="100pt" height="50pt"><rect width="100" height="50"/></svg>"#;
        let doc_xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"
  xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"
  xmlns:wp="http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing"
  xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"
  xmlns:pic="http://schemas.openxmlformats.org/drawingml/2006/picture"
  xmlns:asvg="http://schemas.microsoft.com/office/drawing/2016/SVG/main">
  <w:body>
    <w:p>
      <w:r>
        <w:drawing>
          <wp:inline>
            <wp:extent cx="914400" cy="457200"/>
            <wp:docPr id="1" name="VecImg" title="T" descr="D"/>
            <a:graphic>
              <a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/picture">
                <pic:pic>
                  <pic:nvPicPr><pic:cNvPr id="1" name="VecImg"/></pic:nvPicPr>
                  <pic:blipFill>
                    <a:blip r:embed="rIdPng">
                      <a:alphaModFix amt="50000"/>
                      <a:extLst><a:ext uri="{96DAC541-7B7A-43D3-8B79-37D633B846F1}"><asvg:svgBlip r:embed="rIdSvg"/></a:ext></a:extLst>
                    </a:blip>
                    <a:srcRect l="10000" t="20000" r="10000" b="20000"/>
                  </pic:blipFill>
                  <pic:spPr><a:xfrm rot="5400000"/></pic:spPr>
                </pic:pic>
              </a:graphicData>
            </a:graphic>
          </wp:inline>
        </w:drawing>
      </w:r>
      <w:r>
        <w:drawing>
          <wp:inline>
            <wp:extent cx="914400" cy="914400"/>
            <a:graphic>
              <a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/picture">
                <pic:pic>
                  <pic:blipFill><a:blip r:link="rIdExtImg"/></pic:blipFill>
                </pic:pic>
              </a:graphicData>
            </a:graphic>
          </wp:inline>
        </w:drawing>
      </w:r>
    </w:p>
    <w:sectPr/>
  </w:body>
</w:document>"#;

        let rels = r#"<?xml version="1.0" encoding="UTF-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rIdPng" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/image" Target="media/image1.png"/>
  <Relationship Id="rIdSvg" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/image" Target="media/image2.svg"/>
  <Relationship Id="rIdExtImg" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/image" Target="https://example.com/secret.png" TargetMode="External"/>
</Relationships>"#;
        let pkg = build_test_package(
            &[("word/document.xml", doc_xml)],
            rels,
            &[
                ("word/media/image1.png", &png),
                ("word/media/image2.svg", svg),
            ],
        );

        let artifact = export_document_to_odt(
            &ExportContext {
                package: &pkg,
                layout: None,
                fonts: None,
            },
            &ExportOptions::default(),
        )
        .expect("export drawings");

        assert!(
            artifact
                .warnings
                .iter()
                .any(|w| w.message.contains("external linked image"))
        );

        let archive = zip::ZipArchive::new(std::io::Cursor::new(&artifact.bytes)).expect("zip");
        let mut has_svg = false;
        let mut has_png = false;
        for i in 0..archive.len() {
            let name = archive
                .name_for_index(i)
                .and_then(Result::ok)
                .unwrap_or_default();
            if name.ends_with(".svg") {
                has_svg = true;
            }
            if name.ends_with(".png") {
                has_png = true;
            }
        }
        assert!(has_svg && has_png);

        let re = import_odt_to_package(
            &artifact.bytes,
            &ImportOptions {
                limits: ResourceLimits::DEFAULT,
                ..ImportOptions::default()
            },
        )
        .expect("reimport");
        assert!(re.package.external_targets().is_empty());
    }

    #[test]
    fn export_threaded_comments_lists_notes_sections_and_fields() {
        let num_xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<w:numbering xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
  <w:abstractNum w:abstractNumId="1">
    <w:lvl w:ilvl="0"><w:start w:val="1"/><w:numFmt w:val="decimal"/><w:lvlText w:val="%1."/></w:lvl>
    <w:lvl w:ilvl="1"><w:start w:val="1"/><w:numFmt w:val="bullet"/><w:lvlText w:val="•"/></w:lvl>
  </w:abstractNum>
  <w:num w:numId="10"><w:abstractNumId w:val="1"/></w:num>
</w:numbering>"#;

        let fn_xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<w:footnotes xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
  <w:footnote w:id="-1" w:type="separator"><w:p/></w:footnote>
  <w:footnote w:id="1"><w:p><w:r><w:footnoteRef/></w:r><w:r><w:t xml:space="preserve"> Footnote note</w:t></w:r></w:p></w:footnote>
</w:footnotes>"#;

        let en_xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<w:endnotes xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
  <w:endnote w:id="-1" w:type="separator"><w:p/></w:endnote>
  <w:endnote w:id="1"><w:p><w:r><w:endnoteRef/></w:r><w:r><w:t xml:space="preserve"> Endnote note</w:t></w:r></w:p></w:endnote>
</w:endnotes>"#;

        let cmt_xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<w:comments xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main" xmlns:w14="http://schemas.microsoft.com/office/word/2010/wordml">
  <w:comment w:id="1" w:author="Alice" w:initials="AL" w:date="2026-01-01T10:00:00Z"><w:p w14:paraId="00000010"><w:r><w:t>Root note</w:t></w:r></w:p></w:comment>
  <w:comment w:id="2" w:author="Bob" w:initials="BO" w:date="2026-01-01T11:00:00Z"><w:p w14:paraId="00000011"><w:r><w:t>Reply text</w:t></w:r></w:p></w:comment>
</w:comments>"#;

        let cmt_ext_xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<w15:commentsEx xmlns:w15="http://schemas.microsoft.com/office/word/2012/wordml">
  <w15:commentEx w15:paraId="00000010" w15:done="1"/>
  <w15:commentEx w15:paraId="00000011" w15:paraIdParent="00000010" w15:done="0"/>
</w15:commentsEx>"#;

        let settings_xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<w:settings xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:evenAndOddHeaders/><w:trackRevisions/></w:settings>"#;

        let core_xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<cp:coreProperties xmlns:cp="http://schemas.openxmlformats.org/package/2006/metadata/core-properties" xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:title>Export Title</dc:title><dc:creator>Spec Author</dc:creator><cp:keywords>alpha, beta</cp:keywords></cp:coreProperties>"#;

        let hdr_xml = r#"<?xml version="1.0" encoding="UTF-8"?><w:hdr xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:p><w:r><w:t>DefaultHdr</w:t></w:r></w:p></w:hdr>"#;

        let doc_xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">
  <w:body>
    <w:p><w:pPr><w:numPr><w:ilvl w:val="0"/><w:numId w:val="10"/></w:numPr></w:pPr><w:commentRangeStart w:id="1"/><w:r><w:t>Item 1</w:t></w:r><w:commentRangeEnd w:id="1"/><w:r><w:commentReference w:id="1"/></w:r></w:p>
    <w:p><w:pPr><w:numPr><w:ilvl w:val="1"/><w:numId w:val="10"/></w:numPr></w:pPr><w:r><w:t>Sub</w:t><w:footnoteReference w:id="1"/><w:endnoteReference w:id="1"/></w:r></w:p>
    <w:p><w:fldSimple w:instr=" PAGE "><w:r><w:t>1</w:t></w:r></w:fldSimple><w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText> NUMPAGES </w:instrText></w:r><w:r><w:fldChar w:fldCharType="separate"/></w:r><w:r><w:t>2</w:t></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r><w:hyperlink r:id="rUnsafe"><w:r><w:t>Click</w:t></w:r></w:hyperlink></w:p>
    <w:sectPr><w:headerReference w:type="default" r:id="rHdr"/><w:pgSz w:w="12240" w:h="15840"/></w:sectPr>
  </w:body>
</w:document>"#;

        let rels = r#"<?xml version="1.0" encoding="UTF-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rNum" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/numbering" Target="numbering.xml"/>
  <Relationship Id="rFn" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/footnotes" Target="footnotes.xml"/>
  <Relationship Id="rEn" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/endnotes" Target="endnotes.xml"/>
  <Relationship Id="rCmt" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/comments" Target="comments.xml"/>
  <Relationship Id="rCmtEx" Type="http://schemas.microsoft.com/office/2011/relationships/commentsExtended" Target="commentsExtended.xml"/>
  <Relationship Id="rSet" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/settings" Target="settings.xml"/>
  <Relationship Id="rHdr" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/header" Target="header1.xml"/>
  <Relationship Id="rUnsafe" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/hyperlink" Target="javascript:alert(1)" TargetMode="External"/>
</Relationships>"#;

        let pkg = build_test_package(
            &[
                ("word/document.xml", doc_xml),
                ("word/numbering.xml", num_xml),
                ("word/footnotes.xml", fn_xml),
                ("word/endnotes.xml", en_xml),
                ("word/comments.xml", cmt_xml),
                ("word/commentsExtended.xml", cmt_ext_xml),
                ("word/settings.xml", settings_xml),
                ("word/header1.xml", hdr_xml),
                ("docProps/core.xml", core_xml),
            ],
            rels,
            &[],
        );

        let artifact = export_document_to_odt(
            &ExportContext {
                package: &pkg,
                layout: None,
                fonts: None,
            },
            &ExportOptions::default(),
        )
        .expect("export");
        assert!(
            artifact
                .warnings
                .iter()
                .any(|w| w.message.contains("hyperlink"))
        );

        let re =
            import_odt_to_package(&artifact.bytes, &ImportOptions::default()).expect("reimport");
        let re_cmts = list_comments(&re.package);
        assert_eq!(re_cmts.len(), 2);
        assert!(re_cmts.iter().any(|c| c.parent_comment_id.is_some()));
        assert!(re_cmts.iter().any(|c| c.done));
        let re_meta = PackageMetadata::from_package(&re.package);
        assert_eq!(re_meta.title.as_deref(), Some("Export Title"));
        assert_eq!(re_meta.author.as_deref(), Some("Spec Author"));
    }

    #[test]
    fn export_covers_multisection_hf_conditional_table_altcontent_fields_and_limits() {
        let png = minimal_2x2_png();
        let styles_xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<w:styles xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
  <w:style w:type="table" w:styleId="BandedTbl">
    <w:name w:val="Banded Tbl"/>
    <w:tblPr><w:tblBorders><w:top w:val="single" w:sz="4" w:color="000000"/><w:insideH w:val="single" w:sz="4" w:color="CCCCCC"/></w:tblBorders></w:tblPr>
    <w:tblStylePr w:type="firstRow">
      <w:rPr><w:b/><w:color w:val="FFFFFF"/></w:rPr>
      <w:tcPr><w:shd w:val="clear" w:fill="1F497D"/></w:tcPr>
    </w:tblStylePr>
    <w:tblStylePr w:type="band1Horz">
      <w:tcPr><w:shd w:val="clear" w:fill="F2F2F2"/></w:tcPr>
    </w:tblStylePr>
  </w:style>
</w:styles>"#;

        let hdr_def = r#"<?xml version="1.0" encoding="UTF-8"?><w:hdr xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:p><w:r><w:t>SecDefHdr</w:t></w:r></w:p></w:hdr>"#;
        let hdr_first = r#"<?xml version="1.0" encoding="UTF-8"?><w:hdr xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:p><w:r><w:t>SecFirstHdr</w:t></w:r></w:p></w:hdr>"#;
        let hdr_even = r#"<?xml version="1.0" encoding="UTF-8"?><w:hdr xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:p><w:r><w:t>SecEvenHdr</w:t></w:r></w:p></w:hdr>"#;
        let settings_xml = r#"<?xml version="1.0" encoding="UTF-8"?><w:settings xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:evenAndOddHeaders/><w:defaultTabStop w:val="720"/></w:settings>"#;

        let doc_xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"
  xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"
  xmlns:mc="http://schemas.openxmlformats.org/markup-compatibility/2006"
  xmlns:wps="http://schemas.microsoft.com/office/word/2010/wordprocessingShape"
  xmlns:v="urn:schemas-microsoft-com:vml">
  <w:body>
    <w:p>
      <w:pPr><w:sectPr><w:titlePg/><w:headerReference w:type="default" r:id="rHDef"/><w:headerReference w:type="first" r:id="rHFst"/><w:headerReference w:type="even" r:id="rHEvn"/><w:pgSz w:w="12240" w:h="15840"/><w:pgNumType w:start="3" w:fmt="decimal"/><w:cols w:num="2" w:space="720" w:sep="1"/></w:sectPr></w:pPr>
      <w:bookmarkStart w:id="0" w:name="SecStart"/>
      <w:r><w:t>Sec1Para</w:t><w:sym w:font="Wingdings" w:char="F0FC"/><w:br w:type="page"/><w:t>AfterBr</w:t></w:r>
      <w:bookmarkEnd w:id="0"/>
    </w:p>
    <w:p>
      <w:r>
        <mc:AlternateContent>
          <mc:Choice Requires="wps"><w:t/></mc:Choice>
          <mc:Fallback><w:pict><v:shape><v:imagedata r:id="rImg1"/></v:shape></w:pict></mc:Fallback>
        </mc:AlternateContent>
      </w:r>
      <w:r><w:fldChar w:fldCharType="begin"/></w:r>
      <w:r><w:instrText> HYPERLINK "https://example.com/docs" </w:instrText></w:r>
      <w:r><w:fldChar w:fldCharType="separate"/></w:r>
      <w:r><w:t>Docs</w:t></w:r>
      <w:r><w:fldChar w:fldCharType="end"/></w:r>
      <w:fldSimple w:instr=" TOC \o &quot;1-3&quot; "><w:r><w:t>CachedTOC</w:t></w:r></w:fldSimple>
      <w:fldSimple w:instr=" REF SecStart "><w:r><w:t>RefTxt</w:t></w:r></w:fldSimple>
      <w:fldSimple w:instr=" AUTHOR "><w:r><w:t>A</w:t></w:r></w:fldSimple>
    </w:p>
    <w:tbl>
      <w:tblPr><w:tblStyle w:val="BandedTbl"/><w:tblLook w:firstRow="1" w:noHBand="0"/></w:tblPr>
      <w:tblGrid><w:gridCol w:w="3000"/></w:tblGrid>
      <w:tr><w:tc><w:p><w:r><w:t>HdrCell</w:t></w:r></w:p></w:tc></w:tr>
      <w:tr><w:tc><w:tbl><w:tblGrid><w:gridCol w:w="1200"/></w:tblGrid><w:tr><w:tc><w:p><w:r><w:t>NestedCell</w:t></w:r></w:p></w:tc></w:tr></w:tbl></w:tc></w:tr>
    </w:tbl>
    <w:sectPr><w:pgSz w:w="15840" w:h="12240" w:orient="landscape"/></w:sectPr>
  </w:body>
</w:document>"#;

        let rels = r#"<?xml version="1.0" encoding="UTF-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rSty" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles" Target="styles.xml"/>
  <Relationship Id="rSet" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/settings" Target="settings.xml"/>
  <Relationship Id="rHDef" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/header" Target="header1.xml"/>
  <Relationship Id="rHFst" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/header" Target="header2.xml"/>
  <Relationship Id="rHEvn" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/header" Target="header3.xml"/>
  <Relationship Id="rImg1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/image" Target="media/image1.png"/>
</Relationships>"#;

        let pkg = build_test_package(
            &[
                ("word/document.xml", doc_xml),
                ("word/styles.xml", styles_xml),
                ("word/settings.xml", settings_xml),
                ("word/header1.xml", hdr_def),
                ("word/header2.xml", hdr_first),
                ("word/header3.xml", hdr_even),
            ],
            rels,
            &[("word/media/image1.png", &png)],
        );

        let artifact = export_document_to_odt(
            &ExportContext {
                package: &pkg,
                layout: None,
                fonts: None,
            },
            &ExportOptions::default(),
        )
        .expect("export rich features");
        assert!(artifact.warnings.iter().any(|w| w.message.contains("TOC")));

        let re =
            import_odt_to_package(&artifact.bytes, &ImportOptions::default()).expect("reimport");
        let re_xml = String::from_utf8_lossy(
            &rocx_store::serialize_ooxml_part(re.package.main_part()).expect("ser"),
        )
        .into_owned();
        assert!(re_xml.contains("Sec1Para"));
        assert!(re_xml.contains("AfterBr"));
        assert!(re_xml.contains("Docs"));
        assert!(
            re.package
                .external_targets()
                .iter()
                .any(|e| e.raw_target == "https://example.com/docs")
        );
        assert!(re_xml.contains("NestedCell"));

        let tight = ExportOptions {
            limits: ResourceLimits {
                max_package_bytes: 100,
                ..ResourceLimits::DEFAULT
            },
            ..ExportOptions::default()
        };
        let err = export_document_to_odt(
            &ExportContext {
                package: &pkg,
                layout: None,
                fonts: None,
            },
            &tight,
        )
        .expect_err("byte budget");
        assert!(matches!(err, IoError::LimitExceeded(_)));
    }

    fn read_odt_xml_entry(bytes: &[u8], entry: &str) -> String {
        let mut archive = zip::ZipArchive::new(std::io::Cursor::new(bytes)).expect("open odt zip");
        let mut f = archive.by_name(entry).expect("missing odt entry");
        let mut out = String::new();
        std::io::Read::read_to_string(&mut f, &mut out).expect("utf8 xml");
        out
    }

    fn cell_style_props_for_text<'a>(content_xml: &'a str, cell_text: &str) -> &'a str {
        let cell_pos = content_xml
            .find(cell_text)
            .expect("cell text present in content.xml");
        let before = &content_xml[..cell_pos];
        let td_start = before
            .rfind("<table:table-cell ")
            .expect("table:table-cell opening tag");
        let tag = &before[td_start..];
        let attr = r#"table:style-name=""#;
        let s_start = tag.find(attr).expect("table:style-name") + attr.len();
        let s_end = tag[s_start..].find('"').expect("closing quote") + s_start;
        let style_name = &tag[s_start..s_end];
        let style_pat = format!(r#"<style:style style:name="{style_name}""#);
        let st_pos = content_xml.find(&style_pat).expect("cell style def");
        let st_end = content_xml[st_pos..]
            .find("</style:style>")
            .expect("closing style:style")
            + st_pos;
        &content_xml[st_pos..st_end]
    }

    #[test]
    fn table_borders_outer_box_conditional_and_none_precedence() {
        let styles_xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<w:styles xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
  <w:style w:type="table" w:styleId="WholeTbl">
    <w:name w:val="Whole Tbl"/>
    <w:tblStylePr w:type="wholeTable">
      <w:tblPr><w:tblBorders><w:top w:val="single" w:sz="6" w:color="123456"/><w:left w:val="single" w:sz="6" w:color="123456"/><w:bottom w:val="single" w:sz="6" w:color="123456"/><w:right w:val="single" w:sz="6" w:color="123456"/><w:insideH w:val="single" w:sz="6" w:color="123456"/><w:insideV w:val="single" w:sz="6" w:color="123456"/></w:tblBorders></w:tblPr>
    </w:tblStylePr>
  </w:style>
  <w:style w:type="table" w:styleId="CondFirstRow">
    <w:name w:val="Cond First Row"/>
    <w:tblPr><w:tblBorders><w:insideH w:val="single" w:sz="4" w:color="CCCCCC"/></w:tblBorders></w:tblPr>
    <w:tblStylePr w:type="firstRow">
      <w:tcPr><w:tcBorders><w:bottom w:val="single" w:sz="8" w:color="FF0000"/></w:tcBorders></w:tcPr>
    </w:tblStylePr>
  </w:style>
</w:styles>"#;

        let doc_xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
  <w:body>
    <w:tbl>
      <w:tblPr><w:tblBorders><w:top w:val="single" w:sz="8" w:color="112233"/><w:left w:val="single" w:sz="8" w:color="112233"/><w:bottom w:val="single" w:sz="8" w:color="112233"/><w:right w:val="single" w:sz="8" w:color="112233"/></w:tblBorders></w:tblPr>
      <w:tblGrid><w:gridCol w:w="2000"/><w:gridCol w:w="2000"/></w:tblGrid>
      <w:tr><w:tc><w:p><w:r><w:t>BoxTL</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>BoxTR</w:t></w:r></w:p></w:tc></w:tr>
      <w:tr><w:tc><w:p><w:r><w:t>BoxBL</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>BoxBR</w:t></w:r></w:p></w:tc></w:tr>
    </w:tbl>
    <w:tbl>
      <w:tblPr><w:tblStyle w:val="CondFirstRow"/><w:tblLook w:firstRow="1"/></w:tblPr>
      <w:tblGrid><w:gridCol w:w="2000"/></w:tblGrid>
      <w:tr><w:tc><w:p><w:r><w:t>FirstRowCell</w:t></w:r></w:p></w:tc></w:tr>
      <w:tr><w:tc><w:p><w:r><w:t>SecondRowCell</w:t></w:r></w:p></w:tc></w:tr>
    </w:tbl>
    <w:tbl>
      <w:tblPr><w:tblStyle w:val="WholeTbl"/><w:tblBorders><w:top w:val="none"/><w:left w:val="none"/><w:bottom w:val="none"/><w:right w:val="none"/><w:insideH w:val="none"/><w:insideV w:val="none"/></w:tblBorders></w:tblPr>
      <w:tblGrid><w:gridCol w:w="2000"/></w:tblGrid>
      <w:tr><w:tc><w:p><w:r><w:t>ClearedCell</w:t></w:r></w:p></w:tc></w:tr>
    </w:tbl>
    <w:sectPr><w:pgSz w:w="12240" w:h="15840"/></w:sectPr>
  </w:body>
</w:document>"#;

        let rels = r#"<?xml version="1.0" encoding="UTF-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rSty" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles" Target="styles.xml"/>
</Relationships>"#;
        let pkg = build_test_package(
            &[
                ("word/document.xml", doc_xml),
                ("word/styles.xml", styles_xml),
            ],
            rels,
            &[],
        );
        let art = export_document_to_odt(
            &ExportContext {
                package: &pkg,
                layout: None,
                fonts: None,
            },
            &ExportOptions::default(),
        )
        .expect("export table borders");
        let content = read_odt_xml_entry(&art.bytes, "content.xml");

        let tl = cell_style_props_for_text(&content, "BoxTL");
        assert!(tl.contains(r##"fo:border-top="1pt solid #112233""##));
        assert!(tl.contains(r##"fo:border-left="1pt solid #112233""##));
        assert!(!tl.contains("fo:border-bottom="));
        assert!(!tl.contains("fo:border-right="));

        let br = cell_style_props_for_text(&content, "BoxBR");
        assert!(br.contains(r##"fo:border-bottom="1pt solid #112233""##));
        assert!(br.contains(r##"fo:border-right="1pt solid #112233""##));
        assert!(!br.contains("fo:border-top="));
        assert!(!br.contains("fo:border-left="));

        let r1 = cell_style_props_for_text(&content, "FirstRowCell");
        assert!(r1.contains(r##"fo:border-bottom="1pt solid #ff0000""##));
        let r2 = cell_style_props_for_text(&content, "SecondRowCell");
        assert!(r2.contains(r##"fo:border-top="0.5pt solid #cccccc""##));

        let cleared = cell_style_props_for_text(&content, "ClearedCell");
        assert!(!cleared.contains("#123456"));
    }

    #[test]
    fn table_multicolumn_vmerge_and_based_on_table_grid() {
        let styles_xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<w:styles xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
  <w:style w:type="table" w:styleId="GridChild">
    <w:name w:val="Grid Child"/>
    <w:basedOn w:val="TableGrid"/>
  </w:style>
</w:styles>"#;

        let doc_xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
  <w:body>
    <w:tbl>
      <w:tblPr><w:tblStyle w:val="GridChild"/></w:tblPr>
      <w:tblGrid><w:gridCol w:w="1500"/><w:gridCol w:w="1500"/><w:gridCol w:w="1500"/></w:tblGrid>
      <w:tr><w:tc><w:tcPr><w:gridSpan w:val="2"/><w:vMerge w:val="restart"/></w:tcPr><w:p><w:r><w:t>WideVert</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>Side0</w:t></w:r></w:p></w:tc></w:tr>
      <w:tr><w:tc><w:tcPr><w:gridSpan w:val="2"/><w:vMerge/></w:tcPr><w:p/></w:tc><w:tc><w:p><w:r><w:t>Side1</w:t></w:r></w:p></w:tc></w:tr>
      <w:tr><w:tc><w:tcPr><w:gridSpan w:val="2"/><w:vMerge/></w:tcPr><w:p/></w:tc><w:tc><w:p><w:r><w:t>Side2</w:t></w:r></w:p></w:tc></w:tr>
    </w:tbl>
    <w:sectPr><w:pgSz w:w="12240" w:h="15840"/></w:sectPr>
  </w:body>
</w:document>"#;

        let rels = r#"<?xml version="1.0" encoding="UTF-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rSty" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles" Target="styles.xml"/>
</Relationships>"#;
        let pkg = build_test_package(
            &[
                ("word/document.xml", doc_xml),
                ("word/styles.xml", styles_xml),
            ],
            rels,
            &[],
        );
        let art = export_document_to_odt(
            &ExportContext {
                package: &pkg,
                layout: None,
                fonts: None,
            },
            &ExportOptions::default(),
        )
        .expect("export multicol vmerge");
        let content = read_odt_xml_entry(&art.bytes, "content.xml");
        assert!(content.contains(r#"table:number-columns-spanned="2""#));
        assert!(content.contains(r#"table:number-rows-spanned="3""#));
        assert!(!content.contains(r#"table:number-rows-spanned="5""#));
        let side1 = cell_style_props_for_text(&content, "Side1");
        assert!(side1.contains("0.5pt solid #000000"));
    }

    #[test]
    fn mixed_run_ordering_and_styled_page_break() {
        let fn_xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<w:footnotes xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
  <w:footnote w:id="1"><w:p><w:r><w:t>FnBody</w:t></w:r></w:p></w:footnote>
</w:footnotes>"#;
        let doc_xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
  <w:body>
    <w:p>
      <w:r>
        <w:rPr><w:b/><w:color w:val="CC0000"/></w:rPr>
        <w:t>Sub</w:t>
        <w:footnoteReference w:id="1"/>
        <w:t>Mid</w:t>
        <w:br w:type="page"/>
        <w:t>AfterBr</w:t>
      </w:r>
    </w:p>
    <w:sectPr><w:pgSz w:w="12240" w:h="15840"/></w:sectPr>
  </w:body>
</w:document>"#;
        let rels = r#"<?xml version="1.0" encoding="UTF-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rFn" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/footnotes" Target="footnotes.xml"/>
</Relationships>"#;
        let pkg = build_test_package(
            &[
                ("word/document.xml", doc_xml),
                ("word/footnotes.xml", fn_xml),
            ],
            rels,
            &[],
        );
        let art = export_document_to_odt(
            &ExportContext {
                package: &pkg,
                layout: None,
                fonts: None,
            },
            &ExportOptions::default(),
        )
        .expect("export mixed run");
        let content = read_odt_xml_entry(&art.bytes, "content.xml");
        let sub_pos = content.find("Sub</text:span>").expect("styled Sub span");
        let note_pos = content.find("<text:note ").expect("note");
        let mid_pos = content.find("Mid</text:span>").expect("styled Mid span");
        let after_pos = content
            .find("AfterBr</text:span>")
            .expect("styled AfterBr span");
        assert!(sub_pos < note_pos && note_pos < mid_pos && mid_pos < after_pos);
    }

    #[test]
    fn bookmarks_omml_loss_warnings_and_list_scope_isolation() {
        let png = minimal_2x2_png();
        let num_xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<w:numbering xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
  <w:abstractNum w:abstractNumId="1"><w:lvl w:ilvl="0"><w:start w:val="1"/><w:numFmt w:val="decimal"/><w:lvlText w:val="%1."/></w:lvl></w:abstractNum>
  <w:num w:numId="1"><w:abstractNumId w:val="1"/></w:num>
</w:numbering>"#;
        let hdr_xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<w:hdr xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
  <w:p><w:pPr><w:numPr><w:ilvl w:val="0"/><w:numId w:val="1"/></w:numPr></w:pPr><w:r><w:t>HdrList</w:t></w:r></w:p>
</w:hdr>"#;
        let doc_xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"
  xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"
  xmlns:wp="http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing"
  xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"
  xmlns:pic="http://schemas.openxmlformats.org/drawingml/2006/picture"
  xmlns:m="http://schemas.openxmlformats.org/officeDocument/2006/math">
  <w:body>
    <w:p><w:pPr><w:numPr><w:ilvl w:val="0"/><w:numId w:val="1"/></w:numPr></w:pPr><w:r><w:t>BodyList</w:t></w:r></w:p>
    <w:p>
      <w:bookmarkStart w:id="7" w:name="123 My Mark"/>
      <w:r><w:t>Target</w:t></w:r>
      <w:bookmarkEnd w:id="7"/>
      <w:hyperlink w:anchor="123 My Mark"><w:r><w:t>LinkA</w:t></w:r></w:hyperlink>
      <w:fldSimple w:instr=" REF &quot;123 My Mark&quot; "><w:r><w:t>RefA</w:t></w:r></w:fldSimple>
      <w:r><w:fldChar w:fldCharType="begin"/></w:r>
      <w:r><w:instrText> HYPERLINK \l "123 My Mark" </w:instrText></w:r>
      <w:r><w:fldChar w:fldCharType="separate"/></w:r>
      <w:r><w:t>LinkB</w:t></w:r>
      <w:r><w:fldChar w:fldCharType="end"/></w:r>
    </w:p>
    <m:oMathPara><m:oMath><m:r><m:t>E=mc2</m:t></m:r></m:oMath></m:oMathPara>
    <w:p>
      <w:pPr><w:rPr><w:moveFrom w:id="1" w:author="Ann" w:date="2026-01-01T00:00:00Z"/></w:rPr></w:pPr>
      <w:r>
        <w:drawing>
          <wp:anchor behindDoc="0">
            <wp:positionH relativeFrom="column"><wp:posOffset>0</wp:posOffset></wp:positionH>
            <wp:positionV relativeFrom="paragraph"><wp:posOffset>0</wp:posOffset></wp:positionV>
            <wp:extent cx="914400" cy="914400"/>
            <wp:wrapTight wrapText="bothSides"><wp:wrapPolygon><wp:start x="0" y="0"/></wp:wrapPolygon></wp:wrapTight>
            <wp:docPr id="1" name="PolyPic"/>
            <a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/picture">
              <pic:pic>
                <pic:nvPicPr><pic:cNvPr id="1" name="PolyPic"/><pic:cNvPicPr/></pic:nvPicPr>
                <pic:blipFill><a:blip r:embed="rImg"/></pic:blipFill>
                <pic:spPr><a:xfrm flipH="true"><a:off x="0" y="0"/><a:ext cx="914400" cy="914400"/></a:xfrm></pic:spPr>
              </pic:pic>
            </a:graphicData></a:graphic>
          </wp:anchor>
        </w:drawing>
      </w:r>
    </w:p>
    <w:sectPr><w:headerReference w:type="default" r:id="rHdr"/><w:pgSz w:w="12240" w:h="15840"/></w:sectPr>
  </w:body>
</w:document>"#;
        let rels = r#"<?xml version="1.0" encoding="UTF-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rNum" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/numbering" Target="numbering.xml"/>
  <Relationship Id="rHdr" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/header" Target="header1.xml"/>
  <Relationship Id="rImg" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/image" Target="media/img.png"/>
</Relationships>"#;
        let pkg = build_test_package(
            &[
                ("word/document.xml", doc_xml),
                ("word/numbering.xml", num_xml),
                ("word/header1.xml", hdr_xml),
            ],
            rels,
            &[("word/media/img.png", &png)],
        );
        let art = export_document_to_odt(
            &ExportContext {
                package: &pkg,
                layout: None,
                fonts: None,
            },
            &ExportOptions::default(),
        )
        .expect("export bookmarks omml warnings");

        let content = read_odt_xml_entry(&art.bytes, "content.xml");
        let norm_bm = "123 My Mark";
        assert!(content.contains(&format!(r#"<text:bookmark-start text:name="{norm_bm}"/>"#)));
        assert!(content.contains(&format!(r#"<text:bookmark-end text:name="{norm_bm}"/>"#)));
        assert!(content.contains(&format!(
            r#"<text:bookmark-ref text:reference-format="text" text:ref-name="{norm_bm}">"#
        )));
        assert_eq!(
            content
                .matches(&format!(r##"xlink:href="#{norm_bm}""##))
                .count(),
            2
        );
        assert!(content.contains("<text:p>E=mc2</text:p>"));
        assert!(!content.contains("text:continue-list="));

        for needle in [
            "block OMML math expression",
            "tracked paragraph mark",
            "flipH/flipV",
            "wp:wrapPolygon",
        ] {
            assert!(
                art.warnings
                    .iter()
                    .any(|w| w.kind == ImportWarningKind::Loss && w.message.contains(needle)),
                "expected Loss warning containing `{needle}`, got: {:?}",
                art.warnings
            );
        }
    }

    fn assert_exported_odf_m20_features(odt_bytes: &[u8]) {
        let styles_odt = read_odt_xml_entry(odt_bytes, "styles.xml");
        let content_odt = read_odt_xml_entry(odt_bytes, "content.xml");
        assert!(content_odt.contains("<style:drop-cap"), "{content_odt}");
        assert!(content_odt.contains("Lorem ipsum"), "{content_odt}");
        assert!(
            styles_odt.contains(r##"fo:border-top="1.5pt solid #112233""##),
            "{styles_odt}"
        );
        assert!(
            styles_odt.contains(r##"fo:background-color="#fff8dc""##),
            "{styles_odt}"
        );
        assert!(
            styles_odt.contains("<text:linenumbering-configuration"),
            "{styles_odt}"
        );
        assert!(
            content_odt.contains(r#"text:number-lines="false""#),
            "{content_odt}"
        );
        assert!(
            styles_odt.contains(r#"fo:hyphenate="true""#),
            "{styles_odt}"
        );
        assert!(
            content_odt.contains(r#"fo:hyphenate="false""#),
            "{content_odt}"
        );
    }

    fn assert_reimported_m20_features(pkg: &rocx_store::OoxmlPackage) {
        use rocx_contracts::{DropCapMode, DropCapSpec, LineNumberRestart, LineNumberingSpec};
        use rocx_store::{
            read_drop_cap_spec, read_hyphenation_settings, read_section_line_numbering,
        };

        let re_doc_xml = String::from_utf8(
            rocx_store::serialize_ooxml_part(pkg.main_part()).expect("serialize"),
        )
        .expect("utf8");
        let re_settings_id = rocx_store::settings_part_id(pkg).expect("settings part id");
        let re_settings_xml = String::from_utf8(
            rocx_store::serialize_ooxml_part(pkg.part(&re_settings_id).expect("settings part"))
                .expect("serialize settings"),
        )
        .expect("utf8 settings");

        let body = pkg
            .main_part()
            .root
            .children
            .iter()
            .filter_map(rocx_store::OoxmlNode::as_element)
            .find(|e| e.is_wml("body"))
            .expect("body");
        let first_p = body
            .children
            .iter()
            .filter_map(rocx_store::OoxmlNode::as_element)
            .find(|e| e.is_wml("p"))
            .expect("first para");
        assert_eq!(
            read_drop_cap_spec(first_p),
            Some(DropCapSpec {
                mode: DropCapMode::Dropped,
                lines: 3,
                distance_twips: 144,
                char_count: 1,
                font_family: Some("Georgia".to_owned()),
            })
        );

        let re_sect_pr = body
            .children
            .iter()
            .filter_map(rocx_store::OoxmlNode::as_element)
            .find(|e| e.is_wml("sectPr"))
            .expect("sectPr");
        let re_pg_borders = re_sect_pr
            .children
            .iter()
            .filter_map(rocx_store::OoxmlNode::as_element)
            .find(|e| e.is_wml("pgBorders"))
            .expect("pgBorders");
        for edge in ["top", "left", "bottom", "right"] {
            let edge_el = re_pg_borders
                .children
                .iter()
                .filter_map(rocx_store::OoxmlNode::as_element)
                .find(|e| e.is_wml(edge))
                .expect("border edge");
            assert_eq!(edge_el.wml_attr("val"), Some("single"));
            assert_eq!(edge_el.wml_attr("sz"), Some("12"));
            assert_eq!(edge_el.wml_attr("space"), Some("24"));
            assert_eq!(edge_el.wml_attr("color"), Some("112233"));
        }

        assert!(
            re_doc_xml.contains(r#"<w:background w:color="FFF8DC"/>"#),
            "{re_doc_xml}"
        );
        assert!(
            re_settings_xml.contains("<w:displayBackgroundShape/>"),
            "{re_settings_xml}"
        );
        assert_eq!(
            read_section_line_numbering(pkg, None),
            Some(LineNumberingSpec {
                count_by: 5,
                start: 1,
                distance_twips: Some(360),
                restart: LineNumberRestart::NewPage,
            })
        );
        assert!(
            re_doc_xml.contains("<w:suppressLineNumbers/>"),
            "{re_doc_xml}"
        );

        let hyph = read_hyphenation_settings(pkg);
        assert!(hyph.auto_hyphenation);
        assert_eq!(hyph.consecutive_hyphen_limit, 3);
        assert_eq!(hyph.min_leading_chars, 3);
        assert_eq!(hyph.min_trailing_chars, 3);
        assert_eq!(
            hyph.validate(),
            Ok(()),
            "reimported HyphenationSettings must validate: {hyph:?}"
        );
        assert!(
            re_doc_xml.contains("<w:suppressAutoHyphens/>"),
            "{re_doc_xml}"
        );
    }

    #[test]
    fn odt_round_trips_drop_caps_page_borders_background_line_numbers_and_hyphenation() {
        use rocx_contracts::HyphenationSettings;
        use rocx_store::validate_package_invariants;

        use crate::odt::OdtCodec;
        use crate::odt::loss::inspect_odt_save_loss;
        use crate::{DocumentExporter, DocumentImporter};

        let _ = HyphenationSettings::default();
        let settings_xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<w:settings xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
  <w:displayBackgroundShape/>
  <w:autoHyphenation/>
  <w:consecutiveHyphenLimit w:val="3"/>
  <w:hyphenationZone w:val="360"/>
  <w:compat>
    <w:compatSetting w:name="rocxHyphenationMinLeadingChars" w:uri="https://github.com/Hefaistos68/rocx" w:val="3"/>
    <w:compatSetting w:name="rocxHyphenationMinTrailingChars" w:uri="https://github.com/Hefaistos68/rocx" w:val="3"/>
  </w:compat>
</w:settings>"#;

        let doc_xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
  <w:background w:color="FFF8DC"/>
  <w:body>
    <w:p>
      <w:pPr>
        <w:framePr w:dropCap="drop" w:lines="3" w:hSpace="144" w:wrap="around" w:vAnchor="text" w:hAnchor="text"/>
      </w:pPr>
      <w:r>
        <w:rPr><w:rFonts w:ascii="Georgia" w:hAnsi="Georgia" w:cs="Georgia"/></w:rPr>
        <w:t>L</w:t>
      </w:r>
    </w:p>
    <w:p>
      <w:r><w:t>orem ipsum dolor sit amet, consectetur adipiscing elit, sed do eiusmod tempor incididunt.</w:t></w:r>
    </w:p>
    <w:p>
      <w:pPr>
        <w:suppressLineNumbers/>
        <w:suppressAutoHyphens/>
      </w:pPr>
      <w:r><w:t>Suppressed internationalization paragraph without line numbers.</w:t></w:r>
    </w:p>
    <w:sectPr>
      <w:pgSz w:w="12240" w:h="15840"/>
      <w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440" w:header="720" w:footer="720" w:gutter="0"/>
      <w:pgBorders w:zOrder="front" w:display="allPages" w:offsetFrom="page">
        <w:top w:val="single" w:sz="12" w:space="24" w:color="112233"/>
        <w:left w:val="single" w:sz="12" w:space="24" w:color="112233"/>
        <w:bottom w:val="single" w:sz="12" w:space="24" w:color="112233"/>
        <w:right w:val="single" w:sz="12" w:space="24" w:color="112233"/>
      </w:pgBorders>
      <w:lnNumType w:countBy="5" w:start="1" w:distance="360" w:restart="newPage"/>
    </w:sectPr>
  </w:body>
</w:document>"#;

        let rels = r#"<?xml version="1.0" encoding="UTF-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rSet" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/settings" Target="settings.xml"/>
</Relationships>"#;

        let pkg = build_test_package(
            &[
                ("word/document.xml", doc_xml),
                ("word/settings.xml", settings_xml),
            ],
            rels,
            &[],
        );

        let loss = inspect_odt_save_loss(&pkg);
        assert!(
            loss.categories.is_empty(),
            "expected no ODT save loss categories, got: {:?}",
            loss.categories
        );

        let exported = DocumentExporter::export(
            &OdtCodec,
            &ExportContext {
                package: &pkg,
                layout: None,
                fonts: None,
            },
            &ExportOptions::default(),
        )
        .expect("export to odt");
        assert_exported_odf_m20_features(&exported.bytes);

        let reimported =
            DocumentImporter::import(&OdtCodec, &exported.bytes, &ImportOptions::default())
                .expect("reimport odt");
        validate_package_invariants(&reimported.package).expect("valid reimported package");
        assert_reimported_m20_features(&reimported.package);
    }

    #[test]
    fn export_warns_on_in_margin_drop_cap_and_exports_standalone_drop_cap() {
        use crate::DocumentExporter;
        use crate::odt::OdtCodec;

        let doc_xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
  <w:body>
    <w:p>
      <w:pPr>
        <w:framePr w:dropCap="margin" w:lines="2" w:hSpace="72" w:wrap="around" w:vAnchor="text" w:hAnchor="text"/>
      </w:pPr>
      <w:r><w:t>M</w:t></w:r>
    </w:p>
    <w:sectPr>
      <w:pgSz w:w="12240" w:h="15840"/>
      <w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440" w:header="720" w:footer="720" w:gutter="0"/>
    </w:sectPr>
  </w:body>
</w:document>"#;

        let rels = r#"<?xml version="1.0" encoding="UTF-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"/>"#;
        let pkg = build_test_package(&[("word/document.xml", doc_xml)], rels, &[]);
        let exported = DocumentExporter::export(
            &OdtCodec,
            &ExportContext {
                package: &pkg,
                layout: None,
                fonts: None,
            },
            &ExportOptions::default(),
        )
        .expect("export in-margin drop cap");
        assert!(
            exported
                .warnings
                .iter()
                .any(|w| w.message.contains("in margin")),
            "expected in-margin warning: {:?}",
            exported.warnings
        );
        let content_odt = read_odt_xml_entry(&exported.bytes, "content.xml");
        assert!(content_odt.contains("<style:drop-cap"), "{content_odt}");
    }

    #[test]
    fn export_roundtrips_standalone_break_after_page_and_narrow_grid_cols() {
        let doc_xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
  <w:body>
    <w:p><w:r><w:t>ParaBeforeBreak</w:t></w:r></w:p>
    <w:p><w:r><w:br w:type="page"/></w:r></w:p>
    <w:tbl>
      <w:tblGrid><w:gridCol w:w="23"/><w:gridCol w:w="2000"/></w:tblGrid>
      <w:tr><w:tc><w:p><w:r><w:t>Thin</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>Wide</w:t></w:r></w:p></w:tc></w:tr>
    </w:tbl>
    <w:p><w:r><w:br w:type="page"/></w:r></w:p>
    <w:p><w:r><w:t>AfterTable</w:t></w:r></w:p>
    <w:p><w:r><w:br w:type="page"/></w:r></w:p>
    <w:p><w:r><w:br w:type="page"/></w:r></w:p>
    <w:tbl>
      <w:tblGrid><w:gridCol w:w="2000"/></w:tblGrid>
      <w:tr><w:tc><w:p><w:r><w:t>BeforeTbl</w:t></w:r></w:p></w:tc></w:tr>
    </w:tbl>
    <w:sectPr><w:pgSz w:w="12240" w:h="15840"/></w:sectPr>
  </w:body>
</w:document>"#;
        let rels = r#"<?xml version="1.0" encoding="UTF-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"/>"#;
        let pkg = build_test_package(&[("word/document.xml", doc_xml)], rels, &[]);
        let exported = export_document_to_odt(
            &ExportContext {
                package: &pkg,
                layout: None,
                fonts: None,
            },
            &ExportOptions::default(),
        )
        .expect("export");
        let content_odt = read_odt_xml_entry(&exported.bytes, "content.xml");
        assert!(
            content_odt.contains(r#"fo:break-after="page""#),
            "{content_odt}"
        );
        assert!(
            content_odt.contains(r#"fo:break-before="page""#),
            "{content_odt}"
        );

        let reloaded =
            import_odt_to_package(&exported.bytes, &ImportOptions::default()).expect("reload");
        let d1 = rocx_store::semantic_digest(&pkg);
        let d2 = rocx_store::semantic_digest(&reloaded.package);
        assert_eq!(
            d1.stories[0].paragraphs.len(),
            d2.stories[0].paragraphs.len()
        );
        let doc_reloaded = format!("{:?}", reloaded.package.main_part().root);
        assert!(doc_reloaded.contains(r#"value: "23""#), "{doc_reloaded}");
        for p in &d2.stories[0].paragraphs {
            assert!(
                !p.paragraph_properties
                    .iter()
                    .any(|pr| pr == "pageBreakBefore"),
                "unexpected pageBreakBefore: {:?}",
                p.paragraph_properties
            );
        }
    }

    #[test]
    fn export_preserves_drop_cap_bookmarks_break_before_and_transparent_cell_shd() {
        let png = minimal_2x2_png();
        let doc_xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"
            xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"
            xmlns:wp="http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing"
            xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"
            xmlns:pic="http://schemas.openxmlformats.org/drawingml/2006/picture">
  <w:body>
    <w:p>
      <w:pPr>
        <w:pageBreakBefore/>
        <w:framePr w:dropCap="drop" w:lines="3" w:hSpace="0" w:wrap="around" w:vAnchor="text" w:hAnchor="text"/>
      </w:pPr>
      <w:bookmarkStart w:id="1" w:name="DcMark"/>
      <w:r><w:t>D</w:t></w:r>
    </w:p>
    <w:p>
      <w:pPr><w:pStyle w:val="Heading1"/></w:pPr>
      <w:bookmarkEnd w:id="1"/>
    </w:p>
    <w:tbl>
      <w:tblGrid><w:gridCol w:w="2000"/></w:tblGrid>
      <w:tr>
        <w:tc>
          <w:tcPr><w:shd w:val="clear" w:fill="auto"/></w:tcPr>
          <w:p><w:r><w:t>Cell</w:t></w:r></w:p>
        </w:tc>
      </w:tr>
    </w:tbl>
    <w:p>
      <w:r>
        <w:drawing>
          <wp:anchor behindDoc="0" locked="0" layoutInCell="1" allowOverlap="1" relativeHeight="0">
            <wp:simplePos x="0" y="0"/>
            <wp:positionH relativeFrom="page"><wp:posOffset>0</wp:posOffset></wp:positionH>
            <wp:positionV relativeFrom="column"><wp:posOffset>0</wp:posOffset></wp:positionV>
            <wp:extent cx="914400" cy="914400"/>
            <wp:wrapNone/>
            <wp:docPr id="1" name="Pic1"/>
            <a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/picture"><pic:pic><pic:nvPicPr><pic:cNvPr id="0" name="p"/><pic:cNvPicPr/></pic:nvPicPr><pic:blipFill><a:blip r:embed="rImg1"/><a:stretch><a:fillRect/></a:stretch></pic:blipFill><pic:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="914400" cy="914400"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></pic:spPr></pic:pic></a:graphicData></a:graphic>
          </wp:anchor>
        </w:drawing>
      </w:r>
    </w:p>
    <w:sectPr><w:pgSz w:w="12240" w:h="15840"/></w:sectPr>
  </w:body>
</w:document>"#;
        let rels = r#"<?xml version="1.0" encoding="UTF-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rImg1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/image" Target="media/image1.png"/>
</Relationships>"#;
        let pkg = build_test_package(
            &[("word/document.xml", doc_xml)],
            rels,
            &[("word/media/image1.png", &png)],
        );
        let exported = export_document_to_odt(
            &ExportContext {
                package: &pkg,
                layout: None,
                fonts: None,
            },
            &ExportOptions::default(),
        )
        .expect("export");
        let content_odt = read_odt_xml_entry(&exported.bytes, "content.xml");
        assert!(
            content_odt.contains(r#"fo:background-color="transparent""#),
            "{content_odt}"
        );
        assert!(
            !content_odt.contains(r#"text:anchor-type="page""#),
            "mixed column/page anchor must not become page-anchored: {content_odt}"
        );
        assert!(
            !content_odt.contains(r#"table:align="margins""#),
            "unexpected synthetic table:align: {content_odt}"
        );
        let reloaded =
            import_odt_to_package(&exported.bytes, &ImportOptions::default()).expect("reload");
        let d_re = rocx_store::semantic_digest(&reloaded.package);
        let doc_paras = &d_re
            .stories
            .iter()
            .find(|s| s.part_name == "word/document.xml")
            .expect("doc story")
            .paragraphs;
        assert!(
            doc_paras[0]
                .paragraph_properties
                .iter()
                .any(|p| p == "pageBreakBefore"),
            "lost pageBreakBefore on drop cap frame: {:?}",
            doc_paras[0].paragraph_properties
        );
        let raw_doc = format!("{:?}", reloaded.package.main_part().root);
        assert!(raw_doc.contains("DcMark"), "lost drop-cap bookmark");
    }

    #[test]
    fn export_preserves_split_revisions_note_styles_and_shared_list_overrides() {
        let fn_xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<w:footnotes xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
  <w:footnote w:id="1"><w:p><w:r><w:footnoteRef/></w:r><w:r><w:t xml:space="preserve"> Note</w:t></w:r></w:p></w:footnote>
</w:footnotes>"#;
        let num_xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<w:numbering xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
  <w:abstractNum w:abstractNumId="1">
    <w:lvl w:ilvl="0"><w:start w:val="1"/><w:numFmt w:val="decimal"/><w:lvlText w:val="%1."/></w:lvl>
  </w:abstractNum>
  <w:num w:numId="1"><w:abstractNumId w:val="1"/></w:num>
  <w:num w:numId="2"><w:abstractNumId w:val="1"/><w:lvlOverride w:ilvl="0"><w:startOverride w:val="5"/></w:lvlOverride></w:num>
</w:numbering>"#;
        let doc_xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
  <w:body>
    <w:p>
      <w:ins w:id="10" w:author="Ada" w:date="2026-01-01T00:00:00Z"><w:r><w:t>A</w:t></w:r></w:ins>
      <w:r><w:t>B</w:t></w:r>
      <w:ins w:id="10" w:author="Ada" w:date="2026-01-01T00:00:00Z"><w:r><w:t>C</w:t></w:r></w:ins>
      <w:r><w:rPr><w:b/></w:rPr><w:footnoteReference w:id="1"/></w:r>
    </w:p>
    <w:p><w:pPr><w:numPr><w:ilvl w:val="0"/><w:numId w:val="1"/></w:numPr></w:pPr><w:r><w:t>One</w:t></w:r></w:p>
    <w:p><w:pPr><w:numPr><w:ilvl w:val="0"/><w:numId w:val="2"/></w:numPr></w:pPr><w:r><w:t>Five</w:t></w:r></w:p>
    <w:sectPr><w:pgSz w:w="12240" w:h="15840"/></w:sectPr>
  </w:body>
</w:document>"#;
        let rels = r#"<?xml version="1.0" encoding="UTF-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rFn" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/footnotes" Target="footnotes.xml"/>
  <Relationship Id="rNum" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/numbering" Target="numbering.xml"/>
</Relationships>"#;
        let pkg = build_test_package(
            &[
                ("word/document.xml", doc_xml),
                ("word/footnotes.xml", fn_xml),
                ("word/numbering.xml", num_xml),
            ],
            rels,
            &[],
        );
        let exported = export_document_to_odt(
            &ExportContext {
                package: &pkg,
                layout: None,
                fonts: None,
            },
            &ExportOptions::default(),
        )
        .expect("export");
        let content_odt = read_odt_xml_entry(&exported.bytes, "content.xml");
        assert_eq!(content_odt.matches("<text:changed-region ").count(), 1);
        assert_eq!(content_odt.matches("<text:list ").count(), 1);
        assert!(content_odt.contains(r#"text:start-value="5""#));
        let reloaded =
            import_odt_to_package(&exported.bytes, &ImportOptions::default()).expect("reload");
        let fn_raw = format!(
            "{:?}",
            reloaded
                .package
                .parts()
                .get(&rocx_contracts::PartId::new("word/footnotes.xml".to_owned()).unwrap())
                .expect("footnotes")
                .root
        );
        assert!(
            !fn_raw.contains("  Note"),
            "expected single spacer trim: {fn_raw}"
        );
    }

    #[test]
    fn export_includes_manifest_rdf_and_preserves_empty_doc_defaults() {
        let styles_xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<w:styles xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
  <w:docDefaults><w:rPrDefault><w:rPr/></w:rPrDefault><w:pPrDefault><w:pPr/></w:pPrDefault></w:docDefaults>
</w:styles>"#;
        let doc_xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
  <w:body><w:p><w:r><w:t>Body</w:t></w:r></w:p><w:sectPr><w:pgSz w:w="12240" w:h="15840"/></w:sectPr></w:body>
</w:document>"#;
        let rels = r#"<?xml version="1.0" encoding="UTF-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rSty" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles" Target="styles.xml"/>
</Relationships>"#;
        let pkg = build_test_package(
            &[("word/document.xml", doc_xml), ("word/styles.xml", styles_xml)],
            rels,
            &[],
        );
        let exported = export_document_to_odt(
            &ExportContext {
                package: &pkg,
                layout: None,
                fonts: None,
            },
            &ExportOptions::default(),
        )
        .expect("export");
        let manifest_rdf = read_odt_xml_entry(&exported.bytes, "manifest.rdf");
        assert!(manifest_rdf.contains("ContentFile"), "{manifest_rdf}");
        assert!(manifest_rdf.contains("StylesFile"), "{manifest_rdf}");
        let manifest_xml = read_odt_xml_entry(&exported.bytes, "META-INF/manifest.xml");
        assert!(
            manifest_xml.contains(r#"manifest:full-path="manifest.rdf""#),
            "{manifest_xml}"
        );
        assert!(
            manifest_xml.contains(r#"manifest:media-type="application/rdf+xml""#),
            "{manifest_xml}"
        );
        let odt_styles = read_odt_xml_entry(&exported.bytes, "styles.xml");
        assert!(
            !odt_styles.contains(r#"fo:line-height="107.9"#),
            "unexpected synthetic line-height: {odt_styles}"
        );
    }
}
