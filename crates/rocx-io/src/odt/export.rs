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
        zotero_seq: 0,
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
    let mut meta_inner_xml = build_meta_inner_xml(&metadata, core_lang.as_deref(), &mut warnings)?;
    if let Some(close_pos) = meta_inner_xml.rfind("</office:meta>") {
        let mut zotero_meta = String::new();
        crate::odt::zotero::append_zotero_user_defined_meta(pkg, &mut zotero_meta)?;
        meta_inner_xml.insert_str(close_pos, &zotero_meta);
    }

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
mod tests;
