//! Clean-room CommonMark / GFM Markdown exporter for canonical OOXML packages and layouts.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::sync::Arc;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use rocx_contracts::{
    ImportWarning, ImportWarningKind, NodeId, PartId, ResourceLimits, sanitize_hyperlink_url,
};
use rocx_fonts::{detect_symbol_encoding, remap_symbol_char};
use rocx_layout::{
    BlockBox, DocumentLayout, HeaderFooterBox, InlineSpacerKind, PageLayout, ParagraphBox,
    TableBox, TableCellBox,
};
use rocx_store::{
    MAX_STYLE_CHAIN_DEPTH, MceContext, MceScope, NodeKind, OoxmlElement, OoxmlNode, OoxmlPackage,
    OoxmlPart, OoxmlProperty, REL_TYPE_ENDNOTES, REL_TYPE_FOOTNOTES, REL_TYPE_IMAGE,
    REL_TYPE_NUMBERING, StyleDefinition, TargetMode, WarningCollector, XmlNamespace, list_styles,
    part_name_key, resolve_internal_target,
};
use sha2::{Digest, Sha256};

use crate::{
    CancellationToken, DocumentExporter, ExportArtifact, ExportContext, ExportOptions,
    ExportedMedia, FormatId, IoError,
};

const MAX_WALK_DEPTH: usize = 64;
const MAX_INLINE_DEPTH: usize = 32;
const MAX_TABLE_COLS: usize = 63;
const MAX_LIST_LEVEL: u8 = 8;
const ASVG_NS: &str = "http://schemas.microsoft.com/office/drawing/2016/SVG/main";

/// Configuration options for [`export_document_to_markdown`] and [`MarkdownExporter`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MarkdownExportOptions {
    /// Emit per-page projections when [`ExportContext::layout`] is supplied.
    pub include_pages: bool,
    /// Include page headers and footers in [`MarkdownExportOutput::pages`].
    pub include_headers_footers: bool,
    /// Extract referenced raster and SVG media into [`MarkdownExportOutput::media`].
    pub extract_media: bool,
    /// Relative directory prefix joined onto extracted media paths (e.g., `"media"`).
    pub media_dir_prefix: String,
    /// Embed extracted media inline as base64 `data:` URIs so the Markdown file is
    /// self-contained, instead of referencing sidecar files in [`MarkdownExportOutput::media`].
    ///
    /// Defaults to `true` because a byte-only save (`ExportArtifact::bytes`) has no location
    /// to write sidecar files to; relative references would dangle and lose the images.
    pub embed_media_as_data_uri: bool,
    /// Include footnote and endnote references and definitions.
    pub include_footnotes: bool,
    /// Escape literal Markdown syntax characters inside ordinary document text.
    pub escape_markdown: bool,
}

impl Default for MarkdownExportOptions {
    fn default() -> Self {
        Self {
            include_pages: true,
            include_headers_footers: true,
            extract_media: true,
            media_dir_prefix: "media".to_owned(),
            embed_media_as_data_uri: true,
            include_footnotes: true,
            escape_markdown: true,
        }
    }
}

/// Markdown projection for a single laid-out page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MarkdownPage {
    /// One-based page index in the laid-out document.
    pub page_number: usize,
    /// Markdown content for the page body columns and page-placed notes.
    pub markdown: String,
    /// Markdown content for the page header region, if present and enabled.
    pub header_markdown: Option<String>,
    /// Markdown content for the page footer region, if present and enabled.
    pub footer_markdown: Option<String>,
}

/// Complete output produced by [`export_document_to_markdown`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MarkdownExportOutput {
    /// Logical Markdown projection across the document body (excluding headers and footers).
    pub markdown: String,
    /// Per-page Markdown projections when `include_pages` is enabled and layout is provided.
    pub pages: Vec<MarkdownPage>,
    /// Extracted binary media files deduplicated deterministically by package part.
    pub media: Vec<ExportedMedia>,
    /// Non-fatal fidelity diagnostics emitted during export.
    pub warnings: Vec<ImportWarning>,
}

/// Exporter converting a canonical [`OoxmlPackage`] into UTF-8 CommonMark / GFM Markdown.
#[derive(Debug, Clone, Copy, Default)]
pub struct MarkdownExporter;

impl DocumentExporter for MarkdownExporter {
    fn format(&self) -> FormatId {
        FormatId::Markdown
    }

    fn is_lossy(&self) -> bool {
        true
    }

    fn export(
        &self,
        ctx: &ExportContext<'_>,
        opts: &ExportOptions,
    ) -> Result<ExportArtifact, IoError> {
        let output = export_document_to_markdown(ctx, opts)?;
        Ok(ExportArtifact {
            bytes: output.markdown.into_bytes(),
            format: FormatId::Markdown,
            warnings: output.warnings,
            diagnostics: rocx_contracts::FidelityDiagnostics::new(),
            sidecar_media: output.media,
        })
    }
}

/// Exports the document in `ctx` into logical and optional per-page Markdown.
///
/// # Errors
///
/// Returns [`IoError::Cancelled`] when `opts.cancel` is cancelled or [`IoError::LimitExceeded`]
/// if configured resource caps are exceeded.
pub fn export_document_to_markdown(
    ctx: &ExportContext<'_>,
    opts: &ExportOptions,
) -> Result<MarkdownExportOutput, IoError> {
    opts.cancel.check()?;

    let pkg = ctx.package;
    let styles = StyleCatalog::from_package(pkg);
    let numbering = NumberingCatalog::from_package(pkg);
    let notes = NoteCatalog::from_package(pkg);

    let mut session = ExportSession {
        pkg,
        opts,
        styles: &styles,
        numbering: &numbering,
        notes: &notes,
        warnings: WarningCollector::new(opts.limits.max_warnings),
        suppress_warnings: false,
        media: MediaRegistry::new(
            &opts.markdown.media_dir_prefix,
            opts.markdown.embed_media_as_data_uri,
        ),
        note_tracker: NoteTracker::default(),
    };

    let logical_md = export_logical_body(&mut session)?;
    let pages = match (opts.markdown.include_pages, ctx.layout) {
        (true, Some(layout)) => export_layout_pages(&mut session, layout)?,
        _ => Vec::new(),
    };

    Ok(MarkdownExportOutput {
        markdown: logical_md,
        pages,
        media: session.media.into_sorted_media(),
        warnings: session.warnings.into_warnings(),
    })
}

/// High-level formatting or structural category lost when saving a package to Markdown.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum MarkdownLossCategory {
    FontsAndSizes,
    ColorsAndHighlighting,
    CharacterFormatting,
    ParagraphFormatting,
    CustomStyles,
    TableFormatting,
    PageLayoutAndHeaders,
    ReviewAndAnnotations,
    RichObjects,
}

impl MarkdownLossCategory {
    /// Returns a stable camelCase identifier string for IPC/JSON reporting.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::FontsAndSizes => "fontsAndSizes",
            Self::ColorsAndHighlighting => "colorsAndHighlighting",
            Self::CharacterFormatting => "characterFormatting",
            Self::ParagraphFormatting => "paragraphFormatting",
            Self::CustomStyles => "customStyles",
            Self::TableFormatting => "tableFormatting",
            Self::PageLayoutAndHeaders => "pageLayoutAndHeaders",
            Self::ReviewAndAnnotations => "reviewAndAnnotations",
            Self::RichObjects => "richObjects",
        }
    }

    /// Returns the `rocx-i18n` localization key describing this loss category.
    #[must_use]
    pub const fn i18n_key(self) -> &'static str {
        match self {
            Self::FontsAndSizes => "markdownSave.loss.fontsAndSizes",
            Self::ColorsAndHighlighting => "markdownSave.loss.colorsAndHighlighting",
            Self::CharacterFormatting => "markdownSave.loss.characterFormatting",
            Self::ParagraphFormatting => "markdownSave.loss.paragraphFormatting",
            Self::CustomStyles => "markdownSave.loss.customStyles",
            Self::TableFormatting => "markdownSave.loss.tableFormatting",
            Self::PageLayoutAndHeaders => "markdownSave.loss.pageLayoutAndHeaders",
            Self::ReviewAndAnnotations => "markdownSave.loss.reviewAndAnnotations",
            Self::RichObjects => "markdownSave.loss.richObjects",
        }
    }
}

/// Result of scanning an [`OoxmlPackage`] for styles and formatting unsupported by Markdown.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct MarkdownSaveInspection {
    /// Sorted, deduplicated list of formatting categories that saving as Markdown strips.
    pub categories: Vec<MarkdownLossCategory>,
}

impl MarkdownSaveInspection {
    /// Returns `true` when saving to Markdown will strip one or more formatting categories.
    #[must_use]
    pub fn has_unsupported_formatting(&self) -> bool {
        !self.categories.is_empty()
    }
}

#[derive(Default)]
struct LossScanState {
    cats: BTreeSet<MarkdownLossCategory>,
    sect_pr_count: usize,
    mce: MceContext,
}

/// Inspects `pkg` before saving as Markdown to report unsupported styles and formatting.
#[must_use]
pub fn inspect_markdown_save_loss(pkg: &OoxmlPackage) -> MarkdownSaveInspection {
    let mut state = LossScanState::default();
    inspect_package_metadata(pkg, &mut state);

    let main_part = pkg.main_part();
    if let Some(body) = main_part
        .root
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.kind == NodeKind::Body || e.is_wml("body"))
    {
        let scope = MceScope::from_part_and_container(Some(main_part), body);
        inspect_block_children(&body.children, 0, false, 0, &scope, &mut state);
    }

    inspect_notes_parts(pkg, &mut state);

    if state.sect_pr_count > 1 {
        state
            .cats
            .insert(MarkdownLossCategory::PageLayoutAndHeaders);
    }

    MarkdownSaveInspection {
        categories: state.cats.into_iter().collect(),
    }
}

fn inspect_package_metadata(pkg: &OoxmlPackage, state: &mut LossScanState) {
    if find_wml_child(&pkg.main_part().root, "background").is_some() {
        state
            .cats
            .insert(MarkdownLossCategory::PageLayoutAndHeaders);
    }

    for (part_id, part) in pkg.parts() {
        let key = part_name_key(part_id.as_str());
        if (key == "word/comments.xml" || key.ends_with("/comments.xml"))
            && element_has_wml_descendant(&part.root, "comment", 0)
        {
            state
                .cats
                .insert(MarkdownLossCategory::ReviewAndAnnotations);
        }
        if (key.contains("header") || key.contains("footer"))
            && key.ends_with(".xml")
            && header_footer_has_content(&part.root, 0)
        {
            state
                .cats
                .insert(MarkdownLossCategory::PageLayoutAndHeaders);
        }
    }
}

fn element_has_wml_descendant(elem: &OoxmlElement, local: &str, depth: usize) -> bool {
    if depth > MAX_WALK_DEPTH {
        return false;
    }
    for child in &elem.children {
        let Some(ce) = child.as_element() else {
            continue;
        };
        if ce.is_wml(local) || element_has_wml_descendant(ce, local, depth + 1) {
            return true;
        }
    }
    false
}

fn header_footer_has_content(elem: &OoxmlElement, depth: usize) -> bool {
    if depth > MAX_WALK_DEPTH {
        return false;
    }
    if elem.is_wml("drawing") || elem.is_wml("pict") || is_omml_elem(elem) {
        return true;
    }
    for child in &elem.children {
        match child {
            OoxmlNode::Text(txt) if !elem.is_wml("instrText") && !txt.value.trim().is_empty() => {
                if elem.is_wml("t") {
                    return true;
                }
            }
            OoxmlNode::Element(ce) if header_footer_has_content(ce, depth + 1) => return true,
            _ => {}
        }
    }
    false
}

fn inspect_notes_parts(pkg: &OoxmlPackage, state: &mut LossScanState) {
    for (rel_type, fallback, item_name) in [
        (REL_TYPE_FOOTNOTES, "word/footnotes.xml", "footnote"),
        (REL_TYPE_ENDNOTES, "word/endnotes.xml", "endnote"),
    ] {
        let Some(part) = find_related_or_fallback_part(pkg, rel_type, fallback) else {
            continue;
        };
        for child in &part.root.children {
            let Some(el) = child.as_element() else {
                continue;
            };
            if !el.is_wml(item_name) {
                continue;
            }
            let id = el.wml_attr("id").and_then(|s| s.trim().parse::<i32>().ok());
            let ntype = el.wml_attr("type").map(str::trim);
            if id.is_none_or(|v| v <= 0)
                || matches!(
                    ntype,
                    Some("separator" | "continuationSeparator" | "continuationNotice")
                )
            {
                continue;
            }
            let note_scope = MceScope::from_part_and_container(Some(part), el);
            inspect_block_children(&el.children, 0, false, 0, &note_scope, state);
        }
    }
}

fn is_tracked_revision_elem(elem: &OoxmlElement) -> bool {
    matches!(
        elem.kind,
        NodeKind::RevisionDelete
            | NodeKind::RevisionMoveFrom
            | NodeKind::RevisionInsert
            | NodeKind::RevisionMoveTo
            | NodeKind::DeletedText
    ) || (elem.namespace == XmlNamespace::Wml
        && matches!(
            elem.local_name.as_ref(),
            "ins"
                | "del"
                | "moveFrom"
                | "moveTo"
                | "rPrChange"
                | "pPrChange"
                | "tblPrChange"
                | "trPrChange"
                | "tcPrChange"
                | "sectPrChange"
        ))
}

fn inspect_block_children(
    children: &[OoxmlNode],
    depth: usize,
    in_table_cell: bool,
    table_depth: usize,
    scope: &MceScope,
    state: &mut LossScanState,
) {
    if depth > MAX_WALK_DEPTH {
        return;
    }
    let logical = state
        .mce
        .logical_children(children, scope, depth, MAX_WALK_DEPTH);
    for item in logical.iter(scope) {
        let Some(elem) = item.node.as_element() else {
            continue;
        };
        let child_scope = item.scope.push_element(elem);
        if is_tracked_revision_elem(elem) {
            state
                .cats
                .insert(MarkdownLossCategory::ReviewAndAnnotations);
            if elem.is_wml("ins")
                || elem.is_wml("moveTo")
                || matches!(
                    elem.kind,
                    NodeKind::RevisionInsert | NodeKind::RevisionMoveTo
                )
            {
                inspect_block_children(
                    &elem.children,
                    depth + 1,
                    in_table_cell,
                    table_depth,
                    child_scope.as_ref(),
                    state,
                );
            }
            continue;
        }
        if elem.is_wml("sectPr") {
            state.sect_pr_count = state.sect_pr_count.saturating_add(1);
            inspect_sect_pr(elem, state);
            continue;
        }
        if elem.is_wml("bookmarkStart") {
            if elem.wml_attr("name") != Some("_GoBack") {
                state
                    .cats
                    .insert(MarkdownLossCategory::ReviewAndAnnotations);
            }
            continue;
        }
        if is_omml_elem(elem) {
            state.cats.insert(MarkdownLossCategory::RichObjects);
            continue;
        }
        if elem.is_wml("drawing") || elem.is_wml("pict") {
            state.cats.insert(MarkdownLossCategory::RichObjects);
            continue;
        }
        match elem.kind {
            NodeKind::Paragraph => {
                inspect_paragraph(elem, in_table_cell, child_scope.as_ref(), state);
            }
            NodeKind::Table => {
                inspect_table(elem, table_depth, child_scope.as_ref(), state);
            }
            NodeKind::ContentControl => {
                if let Some(content) = find_sdt_content(elem) {
                    let c_scope = child_scope.push_element(content);
                    inspect_block_children(
                        &content.children,
                        depth + 1,
                        in_table_cell,
                        table_depth,
                        c_scope.as_ref(),
                        state,
                    );
                }
            }
            NodeKind::Generic if is_transparent_block_wrapper(elem) => {
                inspect_block_children(
                    &elem.children,
                    depth + 1,
                    in_table_cell,
                    table_depth,
                    child_scope.as_ref(),
                    state,
                );
            }
            _ => {}
        }
    }
}

fn inspect_sect_pr(sect: &OoxmlElement, state: &mut LossScanState) {
    for child in &sect.children {
        let Some(ce) = child.as_element() else {
            continue;
        };
        if ce.namespace != XmlNamespace::Wml {
            continue;
        }
        match ce.local_name.as_ref() {
            "pgSz" => {
                let orient_bad = ce.wml_attr("orient") == Some("landscape");
                let w_bad = ce.wml_attr("w").is_some_and(|w| w.trim() != "12240");
                let h_bad = ce.wml_attr("h").is_some_and(|h| h.trim() != "15840");
                if orient_bad || w_bad || h_bad {
                    state
                        .cats
                        .insert(MarkdownLossCategory::PageLayoutAndHeaders);
                }
            }
            "pgMar" => {
                let non_default = ["top", "right", "bottom", "left"]
                    .into_iter()
                    .any(|attr| ce.wml_attr(attr).is_some_and(|v| v.trim() != "1440"));
                if non_default {
                    state
                        .cats
                        .insert(MarkdownLossCategory::PageLayoutAndHeaders);
                }
            }
            "cols" => {
                if ce
                    .wml_attr("num")
                    .and_then(|v| v.trim().parse::<u32>().ok())
                    .is_some_and(|n| n > 1)
                {
                    state
                        .cats
                        .insert(MarkdownLossCategory::PageLayoutAndHeaders);
                }
            }
            "pgBorders" | "titlePg" | "bidi" => {
                state
                    .cats
                    .insert(MarkdownLossCategory::PageLayoutAndHeaders);
            }
            "sectPrChange" => {
                state
                    .cats
                    .insert(MarkdownLossCategory::ReviewAndAnnotations);
            }
            _ => {}
        }
    }
}

fn inspect_paragraph(
    para: &OoxmlElement,
    in_table_cell: bool,
    scope: &MceScope,
    state: &mut LossScanState,
) {
    if let Some(p_pr) = find_wml_child(para, "pPr") {
        inspect_paragraph_ppr(p_pr, para, in_table_cell, state);
    }
    inspect_inline_children(&para.children, 0, scope, state);
}

fn paragraph_has_visible_content(para: &OoxmlElement) -> bool {
    para.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .any(|el| {
            !el.is_wml("pPr")
                && !el.is_wml("bookmarkStart")
                && !el.is_wml("bookmarkEnd")
                && !el.is_wml("proofErr")
        })
}

fn is_allowed_markdown_pstyle(style_val: &str) -> bool {
    matches!(
        style_val.trim().to_ascii_lowercase().as_str(),
        "normal"
            | "heading1"
            | "heading2"
            | "heading3"
            | "heading4"
            | "heading5"
            | "heading6"
            | "heading 1"
            | "heading 2"
            | "heading 3"
            | "heading 4"
            | "heading 5"
            | "heading 6"
            | "quote"
            | "blockquote"
            | "intensequote"
            | "intense quote"
            | "codeblock"
            | "code block"
            | "verbatim"
            | "preformatted"
            | "sourcecode"
            | "source code"
            | "listparagraph"
            | "list paragraph"
            | "footnotetext"
            | "footnote text"
            | "endnotetext"
            | "endnote text"
    )
}

fn has_non_zero_attr(elem: &OoxmlElement, attr_name: &str) -> bool {
    elem.wml_attr(attr_name)
        .is_some_and(|v| !v.trim().is_empty() && v.trim() != "0")
}

fn inspect_paragraph_ind(ind: &OoxmlElement, is_heading: bool, state: &mut LossScanState) {
    let non_left_set = ["right", "start", "end", "firstLine", "hanging"]
        .into_iter()
        .any(|attr| has_non_zero_attr(ind, attr));
    if non_left_set || (!is_heading && has_non_zero_attr(ind, "left")) {
        state.cats.insert(MarkdownLossCategory::ParagraphFormatting);
    }
}

fn inspect_paragraph_pbdr(pbdr: &OoxmlElement, is_heading: bool, state: &mut LossScanState) {
    let has_unsupported = pbdr
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .any(|edge| {
            let visible = !matches!(edge.wml_attr("val"), None | Some("none") | Some("nil"));
            visible && !(is_heading && edge.is_wml("left"))
        });
    if has_unsupported {
        state.cats.insert(MarkdownLossCategory::ParagraphFormatting);
    }
}

fn has_meaningful_fill(elem: &OoxmlElement) -> bool {
    elem.wml_attr("fill")
        .map(str::trim)
        .is_some_and(|fill| !fill.is_empty() && !matches!(fill, "auto" | "none" | "nil"))
}

fn inspect_paragraph_ppr(
    p_pr: &OoxmlElement,
    para: &OoxmlElement,
    in_table_cell: bool,
    state: &mut LossScanState,
) {
    let is_hr = !paragraph_has_visible_content(para) && has_visible_bottom_border(p_pr);
    let has_num_pr = parse_num_pr_element_opt(p_pr);
    let p_style = find_wml_val(p_pr, "pStyle").map(|s| s.trim().to_ascii_lowercase());
    let is_quote_or_code = p_style.as_deref().is_some_and(|s| {
        matches!(
            s,
            "quote"
                | "blockquote"
                | "intensequote"
                | "intense quote"
                | "codeblock"
                | "code block"
                | "verbatim"
                | "preformatted"
                | "sourcecode"
                | "source code"
        )
    });
    let is_heading = p_style
        .as_deref()
        .is_some_and(|s| heading_level_from_style_label(s).is_some())
        || find_wml_val(p_pr, "outlineLvl")
            .and_then(|v| v.trim().parse::<u8>().ok())
            .is_some_and(|lvl| lvl < 6);

    for child in &p_pr.children {
        let Some(ce) = child.as_element() else {
            continue;
        };
        if ce.namespace != XmlNamespace::Wml {
            continue;
        }
        match ce.local_name.as_ref() {
            "pStyle" => {
                if let Some(val) = ce.wml_attr("val")
                    && !is_allowed_markdown_pstyle(val)
                {
                    state.cats.insert(MarkdownLossCategory::CustomStyles);
                }
            }
            "jc" => {
                let cell_align_ok = in_table_cell
                    && matches!(
                        ce.wml_attr("val").map(str::trim),
                        Some("left" | "center" | "right" | "start" | "end")
                    );
                if !cell_align_ok {
                    state.cats.insert(MarkdownLossCategory::ParagraphFormatting);
                }
            }
            "ind" if !is_hr && !has_num_pr && !is_quote_or_code => {
                inspect_paragraph_ind(ce, is_heading, state);
            }
            "spacing" if !is_hr => {
                state.cats.insert(MarkdownLossCategory::ParagraphFormatting);
            }
            "tabs" | "pageBreakBefore" | "keepNext" | "keepLines" | "bidi" => {
                state.cats.insert(MarkdownLossCategory::ParagraphFormatting);
            }
            "pBdr" if !is_hr => inspect_paragraph_pbdr(ce, is_heading, state),
            "shd" if has_meaningful_fill(ce) => {
                state
                    .cats
                    .insert(MarkdownLossCategory::ColorsAndHighlighting);
            }
            "sectPr" => {
                state.sect_pr_count = state.sect_pr_count.saturating_add(1);
                inspect_sect_pr(ce, state);
            }
            "pPrChange" => {
                state
                    .cats
                    .insert(MarkdownLossCategory::ReviewAndAnnotations);
            }
            _ => {}
        }
    }
}

fn parse_num_pr_element_opt(p_pr: &OoxmlElement) -> bool {
    find_wml_child(p_pr, "numPr")
        .and_then(|el| parse_num_pr_element(el))
        .is_some()
}

fn inspect_inline_children(
    children: &[OoxmlNode],
    depth: usize,
    scope: &MceScope,
    state: &mut LossScanState,
) {
    if depth > MAX_WALK_DEPTH {
        return;
    }
    let logical = state
        .mce
        .logical_children(children, scope, depth, MAX_WALK_DEPTH);
    for item in logical.iter(scope) {
        let Some(elem) = item.node.as_element() else {
            continue;
        };
        let child_scope = item.scope.push_element(elem);
        if is_tracked_revision_elem(elem) {
            state
                .cats
                .insert(MarkdownLossCategory::ReviewAndAnnotations);
            if elem.is_wml("ins")
                || elem.is_wml("moveTo")
                || matches!(
                    elem.kind,
                    NodeKind::RevisionInsert | NodeKind::RevisionMoveTo
                )
            {
                inspect_inline_children(&elem.children, depth + 1, child_scope.as_ref(), state);
            }
            continue;
        }
        if elem.is_wml("pPr") {
            continue;
        }
        if elem.is_wml("bookmarkStart") {
            if elem.wml_attr("name") != Some("_GoBack") {
                state
                    .cats
                    .insert(MarkdownLossCategory::ReviewAndAnnotations);
            }
            continue;
        }
        if elem.is_wml("commentRangeStart")
            || elem.is_wml("commentRangeEnd")
            || elem.is_wml("commentReference")
        {
            state
                .cats
                .insert(MarkdownLossCategory::ReviewAndAnnotations);
            continue;
        }
        if elem.is_wml("drawing") || elem.is_wml("pict") || is_omml_elem(elem) {
            state.cats.insert(MarkdownLossCategory::RichObjects);
            continue;
        }
        if elem.is_wml("r") {
            inspect_run(elem, state);
            continue;
        }
        if elem.is_wml("hyperlink") || elem.is_wml("fldSimple") {
            inspect_inline_children(&elem.children, depth + 1, child_scope.as_ref(), state);
            continue;
        }
        if elem.kind == NodeKind::ContentControl {
            if let Some(content) = find_sdt_content(elem) {
                let c_scope = child_scope.push_element(content);
                inspect_inline_children(&content.children, depth + 1, c_scope.as_ref(), state);
            }
            continue;
        }
        if is_transparent_block_wrapper(elem) {
            inspect_inline_children(&elem.children, depth + 1, child_scope.as_ref(), state);
        }
    }
}

fn is_allowed_markdown_rstyle(style_val: &str) -> bool {
    matches!(
        style_val.trim().to_ascii_lowercase().as_str(),
        "hyperlink"
            | "footnotereference"
            | "footnote reference"
            | "endnotereference"
            | "endnote reference"
            | "code"
            | "inlinecode"
            | "codechar"
            | "verbatim"
            | "htmlcode"
            | "htmlpre"
    )
}

fn inspect_run(run: &OoxmlElement, state: &mut LossScanState) {
    let r_pr = find_wml_child(run, "rPr");
    let is_code_style = r_pr
        .and_then(|pr| find_wml_val(pr, "rStyle"))
        .is_some_and(|val| {
            matches!(
                val.trim().to_ascii_lowercase().as_str(),
                "code" | "inlinecode" | "codechar" | "verbatim" | "htmlcode" | "htmlpre"
            )
        });
    let has_mono_font = r_pr
        .and_then(|pr| find_wml_child(pr, "rFonts"))
        .is_some_and(|rf| {
            ["ascii", "hAnsi", "cs"]
                .into_iter()
                .filter_map(|attr| rf.wml_attr(attr))
                .any(is_mono_font)
        });
    let is_code_run = is_code_style || has_mono_font;

    let mut has_t = false;
    let mut has_note_ref = false;
    for child in &run.children {
        let Some(ce) = child.as_element() else {
            continue;
        };
        if is_tracked_revision_elem(ce) {
            state
                .cats
                .insert(MarkdownLossCategory::ReviewAndAnnotations);
        } else if ce.is_wml("drawing") || ce.is_wml("pict") || is_omml_elem(ce) {
            state.cats.insert(MarkdownLossCategory::RichObjects);
        } else if ce.is_wml("commentReference") {
            state
                .cats
                .insert(MarkdownLossCategory::ReviewAndAnnotations);
        } else if ce.is_wml("br")
            && matches!(ce.wml_attr("type").map(str::trim), Some("page" | "column"))
        {
            state.cats.insert(MarkdownLossCategory::ParagraphFormatting);
        } else if ce.is_wml("t") {
            has_t = true;
        } else if ce.is_wml("footnoteReference")
            || ce.is_wml("footnoteRef")
            || ce.is_wml("endnoteReference")
            || ce.is_wml("endnoteRef")
        {
            has_note_ref = true;
        }
    }

    if let Some(pr) = r_pr {
        let is_note_ref_only = has_note_ref && !has_t;
        inspect_run_rpr(pr, is_code_run, is_note_ref_only, state);
    }
}

fn inspect_run_rpr(
    r_pr: &OoxmlElement,
    is_code_run: bool,
    is_note_ref_only: bool,
    state: &mut LossScanState,
) {
    for child in &r_pr.children {
        let Some(ce) = child.as_element() else {
            continue;
        };
        if ce.namespace != XmlNamespace::Wml {
            continue;
        }
        let val = ce.wml_attr("val").map(str::trim);
        match ce.local_name.as_ref() {
            "b" | "bCs" | "i" | "iCs" | "strike" | "dstrike" | "lang" | "noProof" => {}
            "rStyle" => {
                if let Some(v) = val
                    && !is_allowed_markdown_rstyle(v)
                {
                    state.cats.insert(MarkdownLossCategory::CustomStyles);
                }
            }
            "rFonts" => {
                let mono = ["ascii", "hAnsi", "cs"]
                    .into_iter()
                    .filter_map(|attr| ce.wml_attr(attr))
                    .any(is_mono_font);
                if !mono {
                    state.cats.insert(MarkdownLossCategory::FontsAndSizes);
                }
            }
            "sz" | "szCs" => {
                state.cats.insert(MarkdownLossCategory::FontsAndSizes);
            }
            "color" => {
                if val.is_some_and(|v| !v.eq_ignore_ascii_case("auto")) {
                    state
                        .cats
                        .insert(MarkdownLossCategory::ColorsAndHighlighting);
                }
            }
            "highlight" => {
                if val.is_some_and(|v| !v.eq_ignore_ascii_case("none")) {
                    state
                        .cats
                        .insert(MarkdownLossCategory::ColorsAndHighlighting);
                }
            }
            "shd" => {
                let fill = ce.wml_attr("fill").map(str::trim).unwrap_or("");
                let code_bg = is_code_run && fill.eq_ignore_ascii_case("F2F2F2");
                if !code_bg && has_meaningful_fill(ce) {
                    state
                        .cats
                        .insert(MarkdownLossCategory::ColorsAndHighlighting);
                }
            }
            "u" => {
                if val.is_some_and(|v| !v.eq_ignore_ascii_case("none")) {
                    state.cats.insert(MarkdownLossCategory::CharacterFormatting);
                }
            }
            "vertAlign" => {
                if !is_note_ref_only && val.is_some_and(|v| !v.eq_ignore_ascii_case("baseline")) {
                    state.cats.insert(MarkdownLossCategory::CharacterFormatting);
                }
            }
            "caps" | "smallCaps" | "emboss" | "imprint" | "shadow" | "outline" | "vanish"
            | "spacing" | "w" | "position" | "kern" => {
                state.cats.insert(MarkdownLossCategory::CharacterFormatting);
            }
            "rPrChange" => {
                state
                    .cats
                    .insert(MarkdownLossCategory::ReviewAndAnnotations);
            }
            _ => {}
        }
    }
}

fn inspect_table(
    tbl: &OoxmlElement,
    table_depth: usize,
    scope: &MceScope,
    state: &mut LossScanState,
) {
    if table_depth > 0 {
        state.cats.insert(MarkdownLossCategory::TableFormatting);
    }
    if let Some(tbl_pr) = find_wml_child(tbl, "tblPr") {
        inspect_table_pr(tbl_pr, state);
    }
    let logical = state
        .mce
        .logical_children(&tbl.children, scope, 0, MAX_WALK_DEPTH);
    for item in logical.iter(scope) {
        let Some(row_el) = item.node.as_element() else {
            continue;
        };
        if is_tracked_revision_elem(row_el) {
            state
                .cats
                .insert(MarkdownLossCategory::ReviewAndAnnotations);
            continue;
        }
        if row_el.kind == NodeKind::TableRow || row_el.is_wml("tr") {
            let row_scope = item.scope.push_element(row_el);
            inspect_table_row(row_el, table_depth, row_scope.as_ref(), state);
        }
    }
}

fn is_default_markdown_tbl_borders(borders: &OoxmlElement) -> bool {
    borders
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .all(|edge| {
            let val_ok = edge.wml_attr("val") == Some("single");
            let sz_ok = matches!(edge.wml_attr("sz"), None | Some("4"));
            let color_ok = matches!(edge.wml_attr("color").map(str::trim), None | Some("auto"))
                || edge.wml_attr("color").is_some_and(|c| {
                    c.eq_ignore_ascii_case("CCCCCC")
                        || c.eq_ignore_ascii_case("BFBFBF")
                        || c.eq_ignore_ascii_case("D9D9D9")
                });
            val_ok && sz_ok && color_ok
        })
}

fn inspect_table_pr(tbl_pr: &OoxmlElement, state: &mut LossScanState) {
    for child in &tbl_pr.children {
        let Some(ce) = child.as_element() else {
            continue;
        };
        if ce.namespace != XmlNamespace::Wml {
            continue;
        }
        match ce.local_name.as_ref() {
            "tblStyle" => {
                if let Some(val) = ce.wml_attr("val")
                    && !val.eq_ignore_ascii_case("TableNormal")
                    && !val.eq_ignore_ascii_case("TableGrid")
                {
                    state.cats.insert(MarkdownLossCategory::CustomStyles);
                }
            }
            "tblBorders" if !is_default_markdown_tbl_borders(ce) => {
                state.cats.insert(MarkdownLossCategory::TableFormatting);
            }
            "shd" if has_meaningful_fill(ce) => {
                state.cats.insert(MarkdownLossCategory::TableFormatting);
            }
            "jc" => {
                if !matches!(
                    ce.wml_attr("val").map(str::trim),
                    None | Some("left" | "start")
                ) {
                    state.cats.insert(MarkdownLossCategory::TableFormatting);
                }
            }
            "tblPrChange" => {
                state
                    .cats
                    .insert(MarkdownLossCategory::ReviewAndAnnotations);
            }
            _ => {}
        }
    }
}

fn inspect_table_row(
    row: &OoxmlElement,
    table_depth: usize,
    scope: &MceScope,
    state: &mut LossScanState,
) {
    let mut has_tbl_header = false;
    if let Some(tr_pr) = find_wml_child(row, "trPr") {
        has_tbl_header = find_wml_child(tr_pr, "tblHeader").is_some();
        if find_wml_child(tr_pr, "del").is_some()
            || find_wml_child(tr_pr, "ins").is_some()
            || find_wml_child(tr_pr, "trPrChange").is_some()
        {
            state
                .cats
                .insert(MarkdownLossCategory::ReviewAndAnnotations);
        }
    }
    let logical = state
        .mce
        .logical_children(&row.children, scope, 0, MAX_WALK_DEPTH);
    for item in logical.iter(scope) {
        let Some(cell_el) = item.node.as_element() else {
            continue;
        };
        if cell_el.kind == NodeKind::TableCell || cell_el.is_wml("tc") {
            let cell_scope = item.scope.push_element(cell_el);
            inspect_table_cell(
                cell_el,
                has_tbl_header,
                table_depth,
                cell_scope.as_ref(),
                state,
            );
        }
    }
}

fn inspect_table_cell(
    cell: &OoxmlElement,
    has_tbl_header: bool,
    table_depth: usize,
    scope: &MceScope,
    state: &mut LossScanState,
) {
    if let Some(tc_pr) = find_wml_child(cell, "tcPr") {
        inspect_cell_tcpr(tc_pr, has_tbl_header, state);
    }
    inspect_block_children(&cell.children, 0, true, table_depth + 1, scope, state);
}

fn inspect_cell_tcpr(tc_pr: &OoxmlElement, has_tbl_header: bool, state: &mut LossScanState) {
    for child in &tc_pr.children {
        let Some(ce) = child.as_element() else {
            continue;
        };
        if ce.namespace != XmlNamespace::Wml {
            continue;
        }
        match ce.local_name.as_ref() {
            "gridSpan" => {
                if ce
                    .wml_attr("val")
                    .and_then(|v| v.trim().parse::<u32>().ok())
                    .is_some_and(|n| n > 1)
                {
                    state.cats.insert(MarkdownLossCategory::TableFormatting);
                }
            }
            "vMerge" | "tcBorders" => {
                state.cats.insert(MarkdownLossCategory::TableFormatting);
            }
            "vAlign" => {
                if !matches!(ce.wml_attr("val").map(str::trim), None | Some("top")) {
                    state.cats.insert(MarkdownLossCategory::TableFormatting);
                }
            }
            "shd" => {
                let fill = ce.wml_attr("fill").map(str::trim).unwrap_or("");
                let header_default = has_tbl_header && fill.eq_ignore_ascii_case("F2F2F2");
                if !header_default && has_meaningful_fill(ce) {
                    state.cats.insert(MarkdownLossCategory::TableFormatting);
                }
            }
            "tcPrChange" => {
                state
                    .cats
                    .insert(MarkdownLossCategory::ReviewAndAnnotations);
            }
            _ => {}
        }
    }
}

// ---------------------------------------------------------------------------
// Shared Export Session & Helpers
// ---------------------------------------------------------------------------

struct ExportSession<'a> {
    pkg: &'a OoxmlPackage,
    opts: &'a ExportOptions,
    styles: &'a StyleCatalog,
    numbering: &'a NumberingCatalog,
    notes: &'a NoteCatalog<'a>,
    warnings: WarningCollector,
    suppress_warnings: bool,
    media: MediaRegistry,
    note_tracker: NoteTracker,
}

impl<'a> ExportSession<'a> {
    fn cancel(&self) -> &CancellationToken {
        &self.opts.cancel
    }

    fn limits(&self) -> &ResourceLimits {
        &self.opts.limits
    }

    fn md_opts(&self) -> &MarkdownExportOptions {
        &self.opts.markdown
    }

    fn warn_loss(&mut self, part_id: &PartId, message: impl Into<String>) {
        if self.suppress_warnings {
            return;
        }
        self.warnings.push(ImportWarning {
            kind: ImportWarningKind::Loss,
            part: Some(part_id.as_str().to_owned()),
            message: message.into(),
        });
    }
}

#[derive(Debug, Clone, Copy, Default)]
struct PageFieldValues<'a> {
    display_page_number: u32,
    formatted_page_number: &'a str,
    total_pages: usize,
    section_number: usize,
    section_page_count: usize,
}

// ---------------------------------------------------------------------------
// Style Catalog
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
struct RunFlags {
    bold: bool,
    italic: bool,
    strike: bool,
    code: bool,
    vanish: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum TableColAlign {
    #[default]
    Unspecified,
    Left,
    Center,
    Right,
}

impl TableColAlign {
    fn from_wml(raw: &str) -> Self {
        match raw.trim() {
            "left" | "start" => Self::Left,
            "center" => Self::Center,
            "right" | "end" => Self::Right,
            _ => Self::Unspecified,
        }
    }

    const fn gfm_separator(self) -> &'static str {
        match self {
            Self::Unspecified => "---",
            Self::Left => ":---",
            Self::Center => ":---:",
            Self::Right => "---:",
        }
    }
}

#[derive(Debug, Clone, Default)]
struct ParagraphStyleMeta {
    heading_level: Option<u8>,
    is_quote: bool,
    is_code_block: bool,
    num_pr: Option<(String, u8)>,
    alignment: TableColAlign,
    has_bottom_rule: bool,
    base_run: RunFlags,
}

struct StyleCatalog {
    by_id: BTreeMap<String, StyleDefinition>,
    default_para_id: Option<String>,
}

impl StyleCatalog {
    fn from_package(pkg: &OoxmlPackage) -> Self {
        let mut by_id = BTreeMap::new();
        let mut default_para_id = None;
        for def in list_styles(pkg) {
            if def.is_default
                && def.kind == rocx_store::StyleKind::Paragraph
                && default_para_id.is_none()
            {
                default_para_id = Some(def.style_id.clone());
            }
            by_id.insert(def.style_id.clone(), def);
        }
        Self {
            by_id,
            default_para_id,
        }
    }

    fn resolve_chain(&self, start_id: &str) -> Vec<&StyleDefinition> {
        let mut chain = Vec::new();
        let mut seen = BTreeSet::new();
        let mut cur = Some(start_id.to_owned());
        while let Some(id) = cur {
            if chain.len() >= MAX_STYLE_CHAIN_DEPTH || !seen.insert(id.clone()) {
                break;
            }
            let Some(def) = self.by_id.get(&id) else {
                break;
            };
            cur = def.based_on.clone();
            chain.push(def);
        }
        chain
    }

    fn resolve_paragraph_meta(&self, p_pr: Option<&OoxmlElement>) -> ParagraphStyleMeta {
        let style_id = p_pr
            .and_then(|p| find_wml_val(p, "pStyle"))
            .map(str::to_owned)
            .or_else(|| self.default_para_id.clone());
        let chain = style_id
            .as_deref()
            .map(|id| self.resolve_chain(id))
            .unwrap_or_default();

        let heading_level = resolve_heading_level(p_pr, &chain);
        let is_quote = chain.iter().any(|s| is_quote_style_name(s));
        let is_code_block = chain.iter().any(|s| is_code_block_style_name(s));
        let num_pr = resolve_paragraph_num_pr(p_pr, &chain);
        let alignment = p_pr
            .and_then(|p| find_wml_val(p, "jc"))
            .map_or(TableColAlign::Unspecified, TableColAlign::from_wml);
        let has_bottom_rule = p_pr.is_some_and(has_visible_bottom_border);

        let mut base_run = RunFlags::default();
        for def in chain.iter().rev() {
            apply_ooxml_props_to_run(&def.r_pr, &mut base_run);
        }
        if heading_level.is_some() {
            base_run.bold = false;
        }
        if is_quote {
            base_run.italic = false;
        }

        ParagraphStyleMeta {
            heading_level,
            is_quote,
            is_code_block,
            num_pr,
            alignment,
            has_bottom_rule,
            base_run,
        }
    }

    fn resolve_run_flags(&self, base: &RunFlags, r_pr: Option<&OoxmlElement>) -> RunFlags {
        let mut flags = *base;
        let Some(pr) = r_pr else {
            return flags;
        };
        if let Some(r_style_id) = find_wml_val(pr, "rStyle") {
            let chain = self.resolve_chain(r_style_id);
            let is_code_style = chain.iter().any(|s| is_inline_code_style_name(s));
            for def in chain.iter().rev() {
                apply_ooxml_props_to_run(&def.r_pr, &mut flags);
            }
            if is_code_style {
                flags.code = true;
            }
        }
        apply_rpr_element_to_run(pr, &mut flags);
        flags
    }
}

fn resolve_heading_level(p_pr: Option<&OoxmlElement>, chain: &[&StyleDefinition]) -> Option<u8> {
    if let Some(val) = p_pr.and_then(|p| find_wml_val(p, "outlineLvl"))
        && let Ok(lvl) = val.trim().parse::<u8>()
    {
        return outline_lvl_to_heading(lvl);
    }

    for def in chain {
        if let Some(prop) = def.p_pr.iter().find(|p| p.local_name == "outlineLvl")
            && let Some(val) = prop.attributes.get("val")
            && let Ok(lvl) = val.trim().parse::<u8>()
        {
            return outline_lvl_to_heading(lvl);
        }
    }

    for def in chain {
        if let Some(lvl) = heading_level_from_style_label(&def.style_id)
            .or_else(|| heading_level_from_style_label(&def.name))
        {
            return Some(lvl);
        }
    }
    None
}

fn outline_lvl_to_heading(lvl: u8) -> Option<u8> {
    if lvl >= 9 {
        None
    } else {
        Some((lvl + 1).min(6))
    }
}

fn heading_level_from_style_label(label: &str) -> Option<u8> {
    let norm = label.trim().to_ascii_lowercase();
    let suffix = norm
        .strip_prefix("heading")
        .map(str::trim)
        .filter(|s| !s.is_empty())?;
    let n = suffix.parse::<u8>().ok()?;
    (1..=6).contains(&n).then_some(n)
}

fn is_quote_style_name(def: &StyleDefinition) -> bool {
    matches!(
        def.style_id.trim().to_ascii_lowercase().as_str(),
        "quote" | "blockquote" | "intensequote" | "intense quote"
    ) || matches!(
        def.name.trim().to_ascii_lowercase().as_str(),
        "quote" | "blockquote" | "intense quote"
    )
}

fn is_code_block_style_name(def: &StyleDefinition) -> bool {
    matches!(
        def.style_id.trim().to_ascii_lowercase().as_str(),
        "codeblock" | "code block" | "verbatim" | "preformatted" | "sourcecode"
    ) || matches!(
        def.name.trim().to_ascii_lowercase().as_str(),
        "codeblock" | "code block" | "verbatim" | "preformatted" | "source code"
    )
}

fn is_inline_code_style_name(def: &StyleDefinition) -> bool {
    matches!(
        def.style_id.trim().to_ascii_lowercase().as_str(),
        "code" | "inlinecode" | "codechar" | "verbatim" | "htmlcode" | "htmlpre"
    ) || matches!(
        def.name.trim().to_ascii_lowercase().as_str(),
        "code" | "inline code" | "code char" | "verbatim" | "html code"
    )
}

fn resolve_paragraph_num_pr(
    p_pr: Option<&OoxmlElement>,
    chain: &[&StyleDefinition],
) -> Option<(String, u8)> {
    if let Some(pr) = p_pr
        && let Some(num_pr_el) = find_wml_child(pr, "numPr")
    {
        return parse_num_pr_element(num_pr_el);
    }

    for def in chain {
        if let Some((num_id, ilvl)) = parse_num_pr_from_props(&def.p_pr) {
            if num_id == "0" {
                return None;
            }
            return Some((num_id, ilvl));
        }
    }
    None
}

fn parse_num_pr_element(num_pr: &OoxmlElement) -> Option<(String, u8)> {
    let num_id = find_wml_val(num_pr, "numId")?.trim();
    if num_id.is_empty() || num_id == "0" {
        return None;
    }
    let ilvl = find_wml_val(num_pr, "ilvl")
        .and_then(|v| v.trim().parse::<u8>().ok())
        .unwrap_or(0)
        .min(MAX_LIST_LEVEL);
    Some((num_id.to_owned(), ilvl))
}

fn parse_num_pr_from_props(props: &[OoxmlProperty]) -> Option<(String, u8)> {
    let num_id = props
        .iter()
        .find(|p| p.local_name == "numId")
        .and_then(|p| p.attributes.get("val"))
        .map(|s| s.trim())?;
    if num_id.is_empty() {
        return None;
    }
    let ilvl = props
        .iter()
        .find(|p| p.local_name == "ilvl")
        .and_then(|p| p.attributes.get("val"))
        .and_then(|v| v.trim().parse::<u8>().ok())
        .unwrap_or(0)
        .min(MAX_LIST_LEVEL);
    Some((num_id.to_owned(), ilvl))
}

fn has_visible_bottom_border(p_pr: &OoxmlElement) -> bool {
    let Some(pbdr) = find_wml_child(p_pr, "pBdr") else {
        return false;
    };
    let Some(bottom) = find_wml_child(pbdr, "bottom") else {
        return false;
    };
    !matches!(bottom.wml_attr("val"), None | Some("none") | Some("nil"))
}

fn apply_ooxml_props_to_run(props: &[OoxmlProperty], flags: &mut RunFlags) {
    for prop in props {
        let val = prop.attributes.get("val").map(String::as_str);
        match prop.local_name.as_str() {
            "b" => flags.bold = on_off_opt(val),
            "i" => flags.italic = on_off_opt(val),
            "strike" | "dstrike" => flags.strike = on_off_opt(val),
            "vanish" => flags.vanish = on_off_opt(val),
            "rFonts"
                if prop.attributes.iter().any(|(k, v)| {
                    matches!(k.as_str(), "ascii" | "hAnsi" | "cs") && is_mono_font(v)
                }) =>
            {
                flags.code = true;
            }
            _ => {}
        }
    }
}

fn apply_rpr_element_to_run(r_pr: &OoxmlElement, flags: &mut RunFlags) {
    for child in &r_pr.children {
        let Some(ce) = child.as_element() else {
            continue;
        };
        if ce.namespace != XmlNamespace::Wml {
            continue;
        }
        let val = ce.wml_attr("val");
        match ce.local_name.as_ref() {
            "b" => flags.bold = on_off_opt(val),
            "i" => flags.italic = on_off_opt(val),
            "strike" | "dstrike" => flags.strike = on_off_opt(val),
            "vanish" => flags.vanish = on_off_opt(val),
            "rFonts" => {
                let mono = ["ascii", "hAnsi", "cs"]
                    .into_iter()
                    .filter_map(|attr| ce.wml_attr(attr))
                    .any(is_mono_font);
                if mono {
                    flags.code = true;
                }
            }
            _ => {}
        }
    }
}

fn on_off_opt(val: Option<&str>) -> bool {
    match val {
        None => true,
        Some(v) => !matches!(v.trim(), "0" | "false" | "off"),
    }
}

fn is_mono_font(name: &str) -> bool {
    matches!(
        name.trim().to_ascii_lowercase().as_str(),
        "courier new"
            | "courier"
            | "consolas"
            | "dejavu sans mono"
            | "liberation mono"
            | "menlo"
            | "monaco"
            | "fira code"
            | "fira mono"
            | "jetbrains mono"
            | "source code pro"
            | "roboto mono"
            | "sf mono"
            | "sfmono-regular"
            | "inconsolata"
            | "ubuntu mono"
            | "lucida console"
            | "andale mono"
            | "cascadia code"
            | "cascadia mono"
            | "noto sans mono"
            | "monospace"
    )
}

// ---------------------------------------------------------------------------
// Numbering Catalog & List Counters
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ListFormat {
    Bullet,
    Ordered,
    None,
}

impl ListFormat {
    fn from_num_fmt(raw: &str) -> Self {
        match raw.trim() {
            "bullet" => Self::Bullet,
            "none" => Self::None,
            _ => Self::Ordered,
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct NumLevelDef {
    start: u32,
    format: ListFormat,
}

impl Default for NumLevelDef {
    fn default() -> Self {
        Self {
            start: 1,
            format: ListFormat::Bullet,
        }
    }
}

#[derive(Debug, Clone, Default)]
struct NumLevelOverride {
    start_override: Option<u32>,
    level: Option<NumLevelDef>,
}

#[derive(Debug, Clone, Default)]
struct NumInstanceDef {
    abstract_num_id: String,
    overrides: BTreeMap<u8, NumLevelOverride>,
}

struct NumberingCatalog {
    abstract_nums: BTreeMap<String, BTreeMap<u8, NumLevelDef>>,
    nums: BTreeMap<String, NumInstanceDef>,
}

impl NumberingCatalog {
    fn from_package(pkg: &OoxmlPackage) -> Self {
        let mut catalog = Self {
            abstract_nums: BTreeMap::new(),
            nums: BTreeMap::new(),
        };
        let Some(part) =
            find_related_or_fallback_part(pkg, REL_TYPE_NUMBERING, "word/numbering.xml")
        else {
            return catalog;
        };

        for child in &part.root.children {
            let Some(el) = child.as_element() else {
                continue;
            };
            if el.is_wml("abstractNum") {
                catalog.parse_abstract_num(el);
            } else if el.is_wml("num") {
                catalog.parse_num(el);
            }
        }
        catalog
    }

    fn parse_abstract_num(&mut self, el: &OoxmlElement) {
        let Some(abs_id) = el.wml_attr("abstractNumId").map(str::trim) else {
            return;
        };
        let mut levels = BTreeMap::new();
        for child in &el.children {
            if let Some(lvl_el) = child.as_element()
                && lvl_el.is_wml("lvl")
                && let Some((ilvl, def)) = parse_lvl_def(lvl_el)
            {
                levels.insert(ilvl, def);
            }
        }
        self.abstract_nums.insert(abs_id.to_owned(), levels);
    }

    fn parse_num(&mut self, el: &OoxmlElement) {
        let Some(num_id) = el.wml_attr("numId").map(str::trim) else {
            return;
        };
        let Some(abs_id) = find_wml_val(el, "abstractNumId").map(str::trim) else {
            return;
        };
        let mut overrides = BTreeMap::new();
        for child in &el.children {
            let Some(ov_el) = child.as_element() else {
                continue;
            };
            if !ov_el.is_wml("lvlOverride") {
                continue;
            }
            let Some(ilvl) = ov_el
                .wml_attr("ilvl")
                .and_then(|v| v.trim().parse::<u8>().ok())
                .filter(|&v| v <= MAX_LIST_LEVEL)
            else {
                continue;
            };
            let start_override =
                find_wml_val(ov_el, "startOverride").and_then(|v| v.trim().parse::<u32>().ok());
            let level = find_wml_child(ov_el, "lvl")
                .and_then(|lvl_el| parse_lvl_def(lvl_el).map(|(_, d)| d));
            overrides.insert(
                ilvl,
                NumLevelOverride {
                    start_override,
                    level,
                },
            );
        }
        self.nums.insert(
            num_id.to_owned(),
            NumInstanceDef {
                abstract_num_id: abs_id.to_owned(),
                overrides,
            },
        );
    }

    fn resolve_level(&self, num_id: &str, ilvl: u8) -> NumLevelDef {
        let Some(num) = self.nums.get(num_id) else {
            return NumLevelDef::default();
        };
        let base = self
            .abstract_nums
            .get(&num.abstract_num_id)
            .and_then(|lvls| lvls.get(&ilvl))
            .copied()
            .unwrap_or_default();
        let Some(ov) = num.overrides.get(&ilvl) else {
            return base;
        };
        let mut merged = ov.level.unwrap_or(base);
        if let Some(start) = ov.start_override {
            merged.start = start;
        }
        merged
    }
}

fn parse_lvl_def(lvl_el: &OoxmlElement) -> Option<(u8, NumLevelDef)> {
    let ilvl = lvl_el
        .wml_attr("ilvl")
        .and_then(|v| v.trim().parse::<u8>().ok())
        .filter(|&v| v <= MAX_LIST_LEVEL)?;
    let start = find_wml_val(lvl_el, "start")
        .and_then(|v| v.trim().parse::<u32>().ok())
        .unwrap_or(1);
    let format =
        find_wml_val(lvl_el, "numFmt").map_or(ListFormat::Bullet, ListFormat::from_num_fmt);
    Some((ilvl, NumLevelDef { start, format }))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ListMarker {
    Bullet,
    Ordered(u32),
}

#[derive(Default)]
struct ListCounters {
    counters: BTreeMap<String, [u32; 9]>,
    initialized: BTreeMap<String, [bool; 9]>,
    indent_widths: BTreeMap<String, [usize; 9]>,
}

impl ListCounters {
    fn advance(
        &mut self,
        catalog: &NumberingCatalog,
        num_id: &str,
        ilvl: u8,
    ) -> (ListMarker, usize) {
        let lvl = catalog.resolve_level(num_id, ilvl);
        let idx = usize::from(ilvl.min(MAX_LIST_LEVEL));

        let counts = self.counters.entry(num_id.to_owned()).or_insert([0; 9]);
        let init = self
            .initialized
            .entry(num_id.to_owned())
            .or_insert([false; 9]);
        let widths = self
            .indent_widths
            .entry(num_id.to_owned())
            .or_insert([2; 9]);

        let next_val = if !init[idx] {
            init[idx] = true;
            lvl.start
        } else {
            counts[idx].saturating_add(1)
        };
        counts[idx] = next_val;

        for deeper in (idx + 1)..9 {
            init[deeper] = false;
            counts[deeper] = 0;
        }

        let marker = match lvl.format {
            ListFormat::Bullet | ListFormat::None => {
                widths[idx] = 2;
                ListMarker::Bullet
            }
            ListFormat::Ordered => {
                let marker_len = next_val.to_string().len() + 2;
                widths[idx] = marker_len;
                ListMarker::Ordered(next_val)
            }
        };

        let indent = widths[..idx].iter().sum();
        (marker, indent)
    }
}

// ---------------------------------------------------------------------------
// Media Extraction & SHA-256 Registry
// ---------------------------------------------------------------------------

struct MediaRegistry {
    prefix: String,
    /// Emit media as inline `data:` URIs instead of sidecar files.
    embed: bool,
    by_part_key: BTreeMap<String, String>,
    exported_by_path: BTreeMap<String, ExportedMedia>,
    total_bytes: usize,
    next_index: usize,
}

impl MediaRegistry {
    fn new(raw_prefix: &str, embed: bool) -> Self {
        Self {
            prefix: sanitize_media_prefix(raw_prefix),
            embed,
            by_part_key: BTreeMap::new(),
            exported_by_path: BTreeMap::new(),
            total_bytes: 0,
            next_index: 1,
        }
    }

    fn resolve_image_rel(
        &mut self,
        session_pkg: &OoxmlPackage,
        owner_part: &PartId,
        rel_id: &str,
        extract_media: bool,
        limits: &ResourceLimits,
    ) -> Result<Result<String, &'static str>, IoError> {
        let Some(rel) = session_pkg
            .relationships()
            .find_by_id(Some(owner_part), rel_id)
        else {
            return Ok(Err("image relationship not found"));
        };
        if rel.rel_type != REL_TYPE_IMAGE {
            return Ok(Err("drawing relationship is not an image"));
        }
        if rel.target_mode != TargetMode::Internal {
            return Ok(Err("external image link cannot be extracted"));
        }
        let Some(target) = &rel.resolved_target else {
            return Ok(Err("unresolved internal image target"));
        };

        let key = part_name_key(target.as_str());
        if let Some(existing_path) = self.by_part_key.get(&key) {
            return Ok(Ok(existing_path.clone()));
        }

        if !extract_media {
            return Ok(Err("image omitted because extract_media is false"));
        }

        let Some(bytes) = session_pkg.raw_part(target) else {
            return Ok(Err("referenced image part missing from package"));
        };
        let Some((ext, mime_type)) = classify_media_type(session_pkg, target, bytes) else {
            return Ok(Err("unsupported non-raster/non-SVG image format"));
        };

        if bytes.len() > limits.max_part_bytes {
            return Err(IoError::LimitExceeded(format!(
                "media part `{}` ({} bytes) exceeds max_part_bytes {}",
                target.as_str(),
                bytes.len(),
                limits.max_part_bytes
            )));
        }
        let next_total = self.total_bytes.saturating_add(bytes.len());
        if next_total > limits.max_memory_bytes || next_total > limits.max_package_bytes {
            return Err(IoError::LimitExceeded(format!(
                "extracted media total {next_total} bytes exceeds memory/package limit"
            )));
        }

        self.total_bytes = next_total;
        let reference = if self.embed {
            build_data_uri(mime_type, bytes)
        } else {
            self.register_sidecar(ext, mime_type, bytes)
        };
        self.by_part_key.insert(key, reference.clone());
        Ok(Ok(reference))
    }

    /// Records `bytes` as a sidecar media file and returns its relative output path.
    fn register_sidecar(&mut self, ext: &str, mime_type: &str, bytes: &[u8]) -> String {
        let idx = self.next_index;
        self.next_index = self.next_index.saturating_add(1);
        let file_name = format!("img-{idx:03}.{ext}");
        let rel_path = if self.prefix.is_empty() {
            file_name
        } else {
            format!("{}/{file_name}", self.prefix)
        };

        let sha256_hex = compute_sha256_hex(bytes);
        self.exported_by_path.insert(
            rel_path.clone(),
            ExportedMedia {
                path: rel_path.clone(),
                mime_type: mime_type.to_owned(),
                bytes: Arc::from(bytes),
                sha256_hex,
            },
        );
        rel_path
    }

    fn into_sorted_media(self) -> Vec<ExportedMedia> {
        self.exported_by_path.into_values().collect()
    }
}

fn sanitize_media_prefix(raw: &str) -> String {
    let normalized = raw.replace('\\', "/");
    let parts: Vec<&str> = normalized
        .split('/')
        .map(str::trim)
        .filter(|seg| {
            !seg.is_empty()
                && *seg != "."
                && *seg != ".."
                && !matches!(*seg, "__proto__" | "constructor" | "prototype")
                && !seg.chars().any(char::is_control)
        })
        .collect();
    parts.join("/")
}

/// Encodes `bytes` as an RFC 2397 base64 `data:` URI with the given media type.
fn build_data_uri(mime_type: &str, bytes: &[u8]) -> String {
    format!("data:{mime_type};base64,{}", BASE64_STANDARD.encode(bytes))
}

fn classify_media_type(
    pkg: &OoxmlPackage,
    part_id: &PartId,
    bytes: &[u8],
) -> Option<(&'static str, &'static str)> {
    let ext = part_id
        .as_str()
        .rsplit_once('.')
        .map(|(_, e)| e.to_ascii_lowercase());
    match ext.as_deref() {
        Some("png") => return Some(("png", "image/png")),
        Some("jpg" | "jpeg") => return Some(("jpeg", "image/jpeg")),
        Some("gif") => return Some(("gif", "image/gif")),
        Some("webp") => return Some(("webp", "image/webp")),
        Some("jxl") => return Some(("jxl", "image/jxl")),
        Some("bmp") => return Some(("bmp", "image/bmp")),
        Some("svg") => return Some(("svg", "image/svg+xml")),
        Some("wmf" | "emf" | "tif" | "tiff") => return None,
        _ => {}
    }

    if let Some(ct) = pkg.content_types().resolve(part_id.as_str()) {
        let lower = ct.to_ascii_lowercase();
        if lower.starts_with("image/png") {
            return Some(("png", "image/png"));
        }
        if lower.starts_with("image/jpeg") {
            return Some(("jpeg", "image/jpeg"));
        }
        if lower.starts_with("image/gif") {
            return Some(("gif", "image/gif"));
        }
        if lower.starts_with("image/webp") {
            return Some(("webp", "image/webp"));
        }
        if lower.starts_with("image/jxl") {
            return Some(("jxl", "image/jxl"));
        }
        if lower.starts_with("image/bmp") {
            return Some(("bmp", "image/bmp"));
        }
        if lower.starts_with("image/svg+xml") {
            return Some(("svg", "image/svg+xml"));
        }
    }

    if bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]) {
        Some(("png", "image/png"))
    } else if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        Some(("jpeg", "image/jpeg"))
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        Some(("gif", "image/gif"))
    } else if bytes.len() >= 12 && bytes.starts_with(b"RIFF") && &bytes[8..12] == b"WEBP" {
        Some(("webp", "image/webp"))
    } else if bytes.starts_with(&[0xFF, 0x0A])
        || bytes.starts_with(&[
            0x00, 0x00, 0x00, 0x0C, b'J', b'X', b'L', b' ', 0x0D, 0x0A, 0x87, 0x0A,
        ])
    {
        Some(("jxl", "image/jxl"))
    } else {
        None
    }
}

fn compute_sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(64);
    for b in digest {
        let _ = write!(out, "{b:02x}");
    }
    out
}

// ---------------------------------------------------------------------------
// Footnotes & Endnotes Catalog and Tracker
// ---------------------------------------------------------------------------

struct NoteEntry<'a> {
    part_id: PartId,
    element: &'a OoxmlElement,
}

struct NoteCatalog<'a> {
    footnotes: BTreeMap<i32, NoteEntry<'a>>,
    endnotes: BTreeMap<i32, NoteEntry<'a>>,
    block_owner: BTreeMap<(String, NodeId), (bool, i32)>,
}

impl<'a> NoteCatalog<'a> {
    fn from_package(pkg: &'a OoxmlPackage) -> Self {
        let mut catalog = Self {
            footnotes: BTreeMap::new(),
            endnotes: BTreeMap::new(),
            block_owner: BTreeMap::new(),
        };
        if let Some(part) =
            find_related_or_fallback_part(pkg, REL_TYPE_FOOTNOTES, "word/footnotes.xml")
        {
            catalog.index_part(part, true);
        }
        if let Some(part) =
            find_related_or_fallback_part(pkg, REL_TYPE_ENDNOTES, "word/endnotes.xml")
        {
            catalog.index_part(part, false);
        }
        catalog
    }

    fn index_part(&mut self, part: &'a OoxmlPart, is_footnote: bool) {
        let expected = if is_footnote { "footnote" } else { "endnote" };
        let part_key = part_name_key(part.part_id.as_str());
        for child in &part.root.children {
            let Some(el) = child.as_element() else {
                continue;
            };
            if !el.is_wml(expected) {
                continue;
            }
            let Some(id) = el.wml_attr("id").and_then(|s| s.trim().parse::<i32>().ok()) else {
                continue;
            };
            let ntype = el.wml_attr("type").map(str::trim);
            if id <= 0
                || matches!(
                    ntype,
                    Some("separator" | "continuationSeparator" | "continuationNotice")
                )
            {
                continue;
            }
            index_note_descendants(el, &part_key, (is_footnote, id), 0, &mut self.block_owner);
            let entry = NoteEntry {
                part_id: part.part_id.clone(),
                element: el,
            };
            if is_footnote {
                self.footnotes.insert(id, entry);
            } else {
                self.endnotes.insert(id, entry);
            }
        }
    }

    fn get(&self, is_footnote: bool, id: i32) -> Option<&NoteEntry<'a>> {
        if is_footnote {
            self.footnotes.get(&id)
        } else {
            self.endnotes.get(&id)
        }
    }
}

fn index_note_descendants(
    elem: &OoxmlElement,
    part_key: &str,
    owner: (bool, i32),
    depth: usize,
    out: &mut BTreeMap<(String, NodeId), (bool, i32)>,
) {
    if depth > MAX_WALK_DEPTH {
        return;
    }
    if matches!(elem.kind, NodeKind::Paragraph | NodeKind::Table) {
        out.insert((part_key.to_owned(), elem.id), owner);
    }
    for child in &elem.children {
        if let Some(ce) = child.as_element() {
            index_note_descendants(ce, part_key, owner, depth + 1, out);
        }
    }
}

#[derive(Default)]
struct NoteTracker {
    labels: BTreeMap<(bool, i32), String>,
    order: Vec<(bool, i32)>,
    next_footnote_num: usize,
    next_endnote_num: usize,
}

impl NoteTracker {
    fn register(&mut self, is_footnote: bool, note_id: i32) -> String {
        if let Some(existing) = self.labels.get(&(is_footnote, note_id)) {
            return existing.clone();
        }
        let label = if is_footnote {
            self.next_footnote_num = self.next_footnote_num.saturating_add(1);
            self.next_footnote_num.to_string()
        } else {
            self.next_endnote_num = self.next_endnote_num.saturating_add(1);
            format!("endnote-{}", self.next_endnote_num)
        };
        self.labels.insert((is_footnote, note_id), label.clone());
        self.order.push((is_footnote, note_id));
        label
    }
}

// ---------------------------------------------------------------------------
// Inline Atom Extraction & CommonMark Rendering
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BreakKind {
    Line,
    Page,
    Column,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DynamicPageField {
    Page,
    NumPages,
    Section,
    SectionPages,
}

#[derive(Debug, Clone)]
enum InlineAtom<'a> {
    Text {
        text: String,
        utf16_start: u32,
        utf16_len: u32,
        flags: RunFlags,
        hyperlink: Option<String>,
    },
    Tab {
        utf16_start: u32,
        flags: RunFlags,
        hyperlink: Option<String>,
    },
    Break {
        kind: BreakKind,
        utf16_start: u32,
        hyperlink: Option<String>,
    },
    Drawing {
        elem: &'a OoxmlElement,
        utf16_start: u32,
        hyperlink: Option<String>,
    },
    Math {
        elem: &'a OoxmlElement,
        utf16_start: u32,
        hyperlink: Option<String>,
    },
    NoteRef {
        is_footnote: bool,
        note_id: i32,
        utf16_start: u32,
        hyperlink: Option<String>,
    },
    PageField {
        kind: DynamicPageField,
        fallback_text: String,
        utf16_start: u32,
        utf16_len: u32,
        flags: RunFlags,
        hyperlink: Option<String>,
    },
}

impl<'a> InlineAtom<'a> {
    fn utf16_range(&self) -> (u32, u32) {
        match self {
            Self::Text {
                utf16_start,
                utf16_len,
                ..
            }
            | Self::PageField {
                utf16_start,
                utf16_len,
                ..
            } => (*utf16_start, utf16_start.saturating_add(*utf16_len)),
            Self::Tab { utf16_start, .. }
            | Self::Break { utf16_start, .. }
            | Self::Drawing { utf16_start, .. }
            | Self::NoteRef { utf16_start, .. } => (*utf16_start, utf16_start.saturating_add(1)),
            Self::Math { utf16_start, .. } => (*utf16_start, *utf16_start),
        }
    }
}

struct InlineCollector<'r, 'e> {
    pkg: &'r OoxmlPackage,
    styles: &'r StyleCatalog,
    warnings: &'r mut WarningCollector,
    suppress_warnings: bool,
    part_id: &'r PartId,
    mce: MceContext,
    root_scope: MceScope,
    base_run: RunFlags,
    inside_note: bool,
    utf16_cursor: u32,
    atoms: Vec<InlineAtom<'e>>,
    complex_field_stack: Vec<ComplexFieldState<'e>>,
    strip_leading_note_space: bool,
}

#[derive(Debug, Clone)]
struct ComplexFieldState<'e> {
    in_result: bool,
    instr: String,
    result_atoms: Vec<InlineAtom<'e>>,
}

impl<'r, 'e> InlineCollector<'r, 'e> {
    fn from_session(
        session: &'r mut ExportSession<'_>,
        part_id: &'r PartId,
        base_run: RunFlags,
        inside_note: bool,
    ) -> Self {
        let root_scope = MceScope::from_part_body(session.pkg.part(part_id));
        Self::from_session_in_scope(session, part_id, root_scope, base_run, inside_note)
    }

    fn from_session_in_scope(
        session: &'r mut ExportSession<'_>,
        part_id: &'r PartId,
        root_scope: MceScope,
        base_run: RunFlags,
        inside_note: bool,
    ) -> Self {
        Self {
            pkg: session.pkg,
            styles: session.styles,
            warnings: &mut session.warnings,
            suppress_warnings: session.suppress_warnings,
            part_id,
            mce: MceContext::standard(),
            root_scope,
            base_run,
            inside_note,
            utf16_cursor: 0,
            atoms: Vec::new(),
            complex_field_stack: Vec::new(),
            strip_leading_note_space: false,
        }
    }

    fn push_loss(&mut self, msg: &str) {
        if self.suppress_warnings {
            return;
        }
        self.warnings.push(ImportWarning {
            kind: ImportWarningKind::Loss,
            part: Some(self.part_id.as_str().to_owned()),
            message: msg.to_owned(),
        });
    }

    fn push_atom(&mut self, atom: InlineAtom<'e>) {
        if let Some(field) = self.complex_field_stack.last_mut() {
            if field.in_result {
                field.result_atoms.push(atom);
            }
        } else {
            self.atoms.push(atom);
        }
    }

    fn walk_children(&mut self, children: &'e [OoxmlNode], depth: usize, hyperlink: Option<&str>) {
        let scope = self.root_scope.clone();
        self.walk_children_in_scope(children, depth, hyperlink, &scope);
    }

    fn walk_children_in_scope(
        &mut self,
        children: &'e [OoxmlNode],
        depth: usize,
        hyperlink: Option<&str>,
        scope: &MceScope,
    ) {
        if depth > MAX_INLINE_DEPTH {
            return;
        }
        let logical = self
            .mce
            .logical_children(children, scope, depth, MAX_INLINE_DEPTH);
        for item in logical.iter(scope) {
            let Some(elem) = item.node.as_element() else {
                continue;
            };
            self.walk_element(elem.as_ref(), depth + 1, hyperlink, item.scope);
        }
    }

    fn walk_element(
        &mut self,
        elem: &'e OoxmlElement,
        depth: usize,
        hyperlink: Option<&str>,
        scope: &MceScope,
    ) {
        if depth > MAX_INLINE_DEPTH || is_skipped_in_final(elem) {
            return;
        }
        let child_scope = scope.push_element(elem);
        match elem.kind {
            NodeKind::Run => self.walk_run(elem, depth, hyperlink, child_scope.as_ref()),
            NodeKind::Hyperlink => {
                let resolved = self.resolve_hyperlink_elem(elem);
                let next_link = resolved.as_deref().or(hyperlink);
                self.walk_children_in_scope(
                    &elem.children,
                    depth,
                    next_link,
                    child_scope.as_ref(),
                );
            }
            NodeKind::FldSimple => {
                self.walk_fld_simple(elem, depth, hyperlink, child_scope.as_ref());
            }
            NodeKind::ContentControl => {
                if let Some(content) = find_sdt_content(elem) {
                    let c_scope = child_scope.push_element(content);
                    self.walk_children_in_scope(
                        &content.children,
                        depth,
                        hyperlink,
                        c_scope.as_ref(),
                    );
                }
            }
            NodeKind::RevisionInsert | NodeKind::RevisionMoveTo => {
                self.walk_children_in_scope(
                    &elem.children,
                    depth,
                    hyperlink,
                    child_scope.as_ref(),
                );
            }
            NodeKind::Generic => {
                self.walk_generic(elem, depth, hyperlink, child_scope.as_ref());
            }
            _ => {}
        }
    }

    fn walk_generic(
        &mut self,
        elem: &'e OoxmlElement,
        depth: usize,
        hyperlink: Option<&str>,
        scope: &MceScope,
    ) {
        if is_omml_elem(elem) {
            self.push_atom(InlineAtom::Math {
                elem,
                utf16_start: self.utf16_cursor,
                hyperlink: hyperlink.map(str::to_owned),
            });
            return;
        }
        if elem.is_wml("drawing") {
            let start = self.utf16_cursor;
            self.utf16_cursor = self.utf16_cursor.saturating_add(1);
            self.push_atom(InlineAtom::Drawing {
                elem,
                utf16_start: start,
                hyperlink: hyperlink.map(str::to_owned),
            });
            return;
        }
        if elem.is_wml("r") {
            self.walk_run(elem, depth, hyperlink, scope);
            return;
        }
        if elem.is_wml("fldSimple") {
            self.walk_fld_simple(elem, depth, hyperlink, scope);
            return;
        }
        if elem.is_wml("ins")
            || elem.is_wml("moveTo")
            || (elem.namespace == XmlNamespace::Wml
                && matches!(
                    elem.local_name.as_ref(),
                    "smartTag" | "customXml" | "dir" | "bdo"
                ))
        {
            self.walk_children_in_scope(&elem.children, depth, hyperlink, scope);
        }
    }

    fn walk_fld_simple(
        &mut self,
        elem: &'e OoxmlElement,
        depth: usize,
        hyperlink: Option<&str>,
        scope: &MceScope,
    ) {
        let instr = elem.wml_attr("instr").unwrap_or("");
        if let Some(field_kind) = parse_dynamic_page_field(instr) {
            let start = self.utf16_cursor;
            let mut sub = InlineCollector {
                pkg: self.pkg,
                styles: self.styles,
                warnings: self.warnings,
                suppress_warnings: self.suppress_warnings,
                part_id: self.part_id,
                mce: self.mce.clone(),
                root_scope: scope.clone(),
                base_run: self.base_run,
                inside_note: self.inside_note,
                utf16_cursor: start,
                atoms: Vec::new(),
                complex_field_stack: Vec::new(),
                strip_leading_note_space: false,
            };
            sub.walk_children_in_scope(&elem.children, depth, hyperlink, scope);
            let end = sub.utf16_cursor;
            let fallback_text = collect_plain_text_from_atoms(&sub.atoms);
            self.utf16_cursor = end;
            self.push_atom(InlineAtom::PageField {
                kind: field_kind,
                fallback_text,
                utf16_start: start,
                utf16_len: end.saturating_sub(start),
                flags: self.base_run,
                hyperlink: hyperlink.map(str::to_owned),
            });
            return;
        }
        let field_link = self.extract_field_hyperlink(instr);
        let next_link = field_link.as_deref().or(hyperlink);
        self.walk_children_in_scope(&elem.children, depth, next_link, scope);
    }

    fn walk_run(
        &mut self,
        run: &'e OoxmlElement,
        depth: usize,
        hyperlink: Option<&str>,
        scope: &MceScope,
    ) {
        if depth > MAX_INLINE_DEPTH {
            return;
        }
        let r_pr = find_wml_child(run, "rPr").map(Arc::as_ref);
        let flags = self.styles.resolve_run_flags(&self.base_run, r_pr);
        self.walk_run_children(&run.children, flags, depth, hyperlink, scope);
    }

    fn walk_run_children(
        &mut self,
        children: &'e [OoxmlNode],
        flags: RunFlags,
        depth: usize,
        hyperlink: Option<&str>,
        scope: &MceScope,
    ) {
        if depth > MAX_INLINE_DEPTH {
            return;
        }
        let logical = self
            .mce
            .logical_children(children, scope, depth, MAX_INLINE_DEPTH);
        for item in logical.iter(scope) {
            if let Some(ce) = item.node.as_element() {
                self.walk_run_child(ce.as_ref(), flags, depth + 1, hyperlink, item.scope);
            }
        }
    }

    fn walk_run_child(
        &mut self,
        ce: &'e OoxmlElement,
        flags: RunFlags,
        depth: usize,
        hyperlink: Option<&str>,
        scope: &MceScope,
    ) {
        if depth > MAX_INLINE_DEPTH || is_skipped_revision_or_marker(ce) {
            return;
        }
        let child_scope = scope.push_element(ce);
        match ce.kind {
            NodeKind::RunProperties
            | NodeKind::DeletedText
            | NodeKind::CommentReference
            | NodeKind::RevisionDelete
            | NodeKind::RevisionMoveFrom => {}
            NodeKind::FldChar => self.handle_fld_char(ce),
            NodeKind::InstrText => self.handle_instr_text(ce),
            NodeKind::Text => self.handle_text_elem(ce, flags, hyperlink),
            NodeKind::Tab => self.push_tab_atom(flags, hyperlink),
            NodeKind::HardBreak => self.push_break_atom(ce, flags, hyperlink),
            NodeKind::Drawing => self.push_drawing_atom(ce, flags, hyperlink),
            NodeKind::NoteReference => self.push_note_reference_atom(ce, flags, hyperlink),
            NodeKind::NoteRef => self.mark_note_ref_if_needed(),
            NodeKind::RevisionInsert | NodeKind::RevisionMoveTo => {
                self.walk_run_children(&ce.children, flags, depth, hyperlink, child_scope.as_ref());
            }
            NodeKind::Generic => {
                self.walk_generic_run_child(ce, flags, depth, hyperlink, child_scope.as_ref());
            }
            _ => {}
        }
    }

    fn walk_generic_run_child(
        &mut self,
        ce: &'e OoxmlElement,
        flags: RunFlags,
        depth: usize,
        hyperlink: Option<&str>,
        scope: &MceScope,
    ) {
        if is_omml_elem(ce) {
            if !flags.vanish {
                self.push_atom(InlineAtom::Math {
                    elem: ce,
                    utf16_start: self.utf16_cursor,
                    hyperlink: hyperlink.map(str::to_owned),
                });
            }
            return;
        }
        if ce.namespace != XmlNamespace::Wml {
            return;
        }
        match ce.local_name.as_ref() {
            "t" => self.handle_text_elem(ce, flags, hyperlink),
            "tab" => self.push_tab_atom(flags, hyperlink),
            "br" | "cr" => self.push_break_atom(ce, flags, hyperlink),
            "noBreakHyphen" => self.push_literal_text("\u{2011}", flags, hyperlink),
            "softHyphen" => self.utf16_cursor = self.utf16_cursor.saturating_add(1),
            "sym" => self.push_symbol_atom(ce, flags, hyperlink),
            "fldChar" => self.handle_fld_char(ce),
            "instrText" => self.handle_instr_text(ce),
            "drawing" => self.push_drawing_atom(ce, flags, hyperlink),
            "pict" if !flags.vanish => self.push_atom(InlineAtom::Drawing {
                elem: ce,
                utf16_start: self.utf16_cursor,
                hyperlink: hyperlink.map(str::to_owned),
            }),
            "footnoteReference" | "endnoteReference" => {
                self.push_note_reference_atom(ce, flags, hyperlink);
            }
            "footnoteRef" | "endnoteRef" => self.mark_note_ref_if_needed(),
            "ins" | "moveTo" => self.walk_run_children(&ce.children, flags, depth, hyperlink, scope),
            _ => {}
        }
    }

    fn push_tab_atom(&mut self, flags: RunFlags, hyperlink: Option<&str>) {
        let start = self.utf16_cursor;
        self.utf16_cursor = self.utf16_cursor.saturating_add(1);
        if !flags.vanish {
            self.push_atom(InlineAtom::Tab {
                utf16_start: start,
                flags,
                hyperlink: hyperlink.map(str::to_owned),
            });
        }
    }

    fn push_break_atom(&mut self, ce: &OoxmlElement, flags: RunFlags, hyperlink: Option<&str>) {
        let kind = if ce.local_name.as_ref() != "cr" {
            match ce.wml_attr("type") {
                Some("page") => BreakKind::Page,
                Some("column") => BreakKind::Column,
                _ => BreakKind::Line,
            }
        } else {
            BreakKind::Line
        };
        let start = self.utf16_cursor;
        self.utf16_cursor = self.utf16_cursor.saturating_add(1);
        if !flags.vanish {
            self.push_atom(InlineAtom::Break {
                kind,
                utf16_start: start,
                hyperlink: hyperlink.map(str::to_owned),
            });
        }
    }

    fn push_drawing_atom(
        &mut self,
        ce: &'e OoxmlElement,
        flags: RunFlags,
        hyperlink: Option<&str>,
    ) {
        let start = self.utf16_cursor;
        self.utf16_cursor = self.utf16_cursor.saturating_add(1);
        if !flags.vanish {
            self.push_atom(InlineAtom::Drawing {
                elem: ce,
                utf16_start: start,
                hyperlink: hyperlink.map(str::to_owned),
            });
        }
    }

    fn push_symbol_atom(&mut self, ce: &OoxmlElement, flags: RunFlags, hyperlink: Option<&str>) {
        let start = self.utf16_cursor;
        self.utf16_cursor = self.utf16_cursor.saturating_add(1);
        if !flags.vanish {
            let ch = decode_symbol_char(ce);
            self.push_atom(InlineAtom::Text {
                text: ch.to_string(),
                utf16_start: start,
                utf16_len: 1,
                flags,
                hyperlink: hyperlink.map(str::to_owned),
            });
        }
    }

    fn push_note_reference_atom(
        &mut self,
        ce: &OoxmlElement,
        flags: RunFlags,
        hyperlink: Option<&str>,
    ) {
        let start = self.utf16_cursor;
        self.utf16_cursor = self.utf16_cursor.saturating_add(1);
        if !flags.vanish && !self.inside_note {
            let is_footnote = ce.local_name.as_ref() == "footnoteReference";
            if let Some(note_id) = ce.wml_attr("id").and_then(|v| v.trim().parse::<i32>().ok()) {
                self.push_atom(InlineAtom::NoteRef {
                    is_footnote,
                    note_id,
                    utf16_start: start,
                    hyperlink: hyperlink.map(str::to_owned),
                });
            }
        }
    }

    fn mark_note_ref_if_needed(&mut self) {
        if self.inside_note && self.atoms.is_empty() {
            self.strip_leading_note_space = true;
        }
    }

    fn handle_text_elem(&mut self, elem: &OoxmlElement, flags: RunFlags, hyperlink: Option<&str>) {
        let mut raw = String::new();
        for child in &elem.children {
            if let Some(t) = child.as_text() {
                raw.push_str(&t.value);
            }
        }
        if raw.is_empty() {
            return;
        }
        let u16_len = raw.encode_utf16().count() as u32;
        let start = self.utf16_cursor;
        self.utf16_cursor = start.saturating_add(u16_len);
        if flags.vanish {
            return;
        }
        let text = if self.strip_leading_note_space {
            self.strip_leading_note_space = false;
            raw.strip_prefix(' ').unwrap_or(&raw).to_owned()
        } else {
            raw
        };
        if text.is_empty() {
            return;
        }
        self.push_atom(InlineAtom::Text {
            text,
            utf16_start: start,
            utf16_len: u16_len,
            flags,
            hyperlink: hyperlink.map(str::to_owned),
        });
    }

    fn push_literal_text(&mut self, text: &str, flags: RunFlags, hyperlink: Option<&str>) {
        let u16_len = text.encode_utf16().count() as u32;
        let start = self.utf16_cursor;
        self.utf16_cursor = start.saturating_add(u16_len);
        if !flags.vanish {
            self.push_atom(InlineAtom::Text {
                text: text.to_owned(),
                utf16_start: start,
                utf16_len: u16_len,
                flags,
                hyperlink: hyperlink.map(str::to_owned),
            });
        }
    }

    fn handle_fld_char(&mut self, ce: &OoxmlElement) {
        match ce.wml_attr("fldCharType") {
            Some("begin") => {
                self.complex_field_stack.push(ComplexFieldState {
                    in_result: false,
                    instr: String::new(),
                    result_atoms: Vec::new(),
                });
            }
            Some("separate") => {
                if let Some(top) = self.complex_field_stack.last_mut() {
                    top.in_result = true;
                }
            }
            Some("end") => {
                let Some(done) = self.complex_field_stack.pop() else {
                    return;
                };
                if let Some(kind) = parse_dynamic_page_field(&done.instr) {
                    let start = done
                        .result_atoms
                        .first()
                        .map_or(self.utf16_cursor, |a| a.utf16_range().0);
                    let end = done
                        .result_atoms
                        .last()
                        .map_or(start, |a| a.utf16_range().1);
                    let fallback_text = collect_plain_text_from_atoms(&done.result_atoms);
                    self.push_atom(InlineAtom::PageField {
                        kind,
                        fallback_text,
                        utf16_start: start,
                        utf16_len: end.saturating_sub(start),
                        flags: self.base_run,
                        hyperlink: None,
                    });
                    return;
                }
                let link_override = self.extract_field_hyperlink(&done.instr);
                for mut atom in done.result_atoms {
                    if let Some(ref url) = link_override {
                        attach_hyperlink_to_atom(&mut atom, url);
                    }
                    self.push_atom(atom);
                }
            }
            _ => {}
        }
    }

    fn handle_instr_text(&mut self, ce: &OoxmlElement) {
        let Some(top) = self.complex_field_stack.last_mut() else {
            return;
        };
        if top.in_result {
            return;
        }
        for child in &ce.children {
            if let Some(t) = child.as_text() {
                top.instr.push_str(&t.value);
            }
        }
    }

    fn resolve_hyperlink_elem(&mut self, elem: &OoxmlElement) -> Option<String> {
        if let Some(rel_id) = elem.attr(&XmlNamespace::Rels, "id") {
            let rel = self
                .pkg
                .relationships()
                .find_by_id(Some(self.part_id), rel_id);
            if let Some(rel) = rel {
                if rel.target_mode == TargetMode::External {
                    if let Some(url) = sanitize_hyperlink_url(&rel.raw_target) {
                        return Some(url);
                    }
                    self.push_loss("dropped unsafe or unsupported hyperlink URL");
                    return None;
                }
                if let Some(anchor) = elem.wml_attr("anchor").filter(|a| !a.trim().is_empty()) {
                    return sanitize_anchor_fragment(anchor);
                }
                self.push_loss("internal non-anchor hyperlink target omitted in Markdown");
                return None;
            }
        }
        if let Some(anchor) = elem.wml_attr("anchor").filter(|a| !a.trim().is_empty()) {
            return sanitize_anchor_fragment(anchor);
        }
        None
    }

    fn extract_field_hyperlink(&mut self, instr: &str) -> Option<String> {
        let trimmed = instr.trim();
        let rest = strip_ascii_prefix_ignore_case(trimmed, "HYPERLINK")?;
        if !rest.starts_with(char::is_whitespace) {
            return None;
        }
        let arg = parse_first_field_arg(rest)?;
        if let Some(url) = sanitize_hyperlink_url(&arg) {
            Some(url)
        } else {
            self.push_loss("dropped unsafe or unsupported HYPERLINK field URL");
            None
        }
    }
}

fn attach_hyperlink_to_atom(atom: &mut InlineAtom<'_>, url: &str) {
    match atom {
        InlineAtom::Text { hyperlink, .. }
        | InlineAtom::Tab { hyperlink, .. }
        | InlineAtom::Break { hyperlink, .. }
        | InlineAtom::Drawing { hyperlink, .. }
        | InlineAtom::Math { hyperlink, .. }
        | InlineAtom::NoteRef { hyperlink, .. }
        | InlineAtom::PageField { hyperlink, .. } => {
            if hyperlink.is_none() {
                *hyperlink = Some(url.to_owned());
            }
        }
    }
}

fn collect_plain_text_from_atoms(atoms: &[InlineAtom<'_>]) -> String {
    let mut out = String::new();
    for atom in atoms {
        if let InlineAtom::Text { text, .. } = atom {
            out.push_str(text);
        }
    }
    out
}

fn parse_dynamic_page_field(instr: &str) -> Option<DynamicPageField> {
    let keyword = instr.split_whitespace().next()?;
    if keyword.eq_ignore_ascii_case("PAGE") {
        Some(DynamicPageField::Page)
    } else if keyword.eq_ignore_ascii_case("NUMPAGES") {
        Some(DynamicPageField::NumPages)
    } else if keyword.eq_ignore_ascii_case("SECTION") {
        Some(DynamicPageField::Section)
    } else if keyword.eq_ignore_ascii_case("SECTIONPAGES") {
        Some(DynamicPageField::SectionPages)
    } else {
        None
    }
}

fn parse_first_field_arg(rest: &str) -> Option<String> {
    let trimmed = rest.trim_start();
    if let Some(after_quote) = trimmed.strip_prefix('"') {
        let end = after_quote.find('"')?;
        return Some(after_quote[..end].to_owned());
    }
    let token = trimmed.split_whitespace().next()?;
    (!token.starts_with('\\')).then(|| token.to_owned())
}

fn sanitize_anchor_fragment(raw: &str) -> Option<String> {
    let cleaned: String = raw
        .trim()
        .chars()
        .filter(|c| !c.is_control() && !c.is_whitespace())
        .collect();
    (!cleaned.is_empty()).then(|| format!("#{cleaned}"))
}

fn strip_ascii_prefix_ignore_case<'a>(input: &'a str, prefix: &str) -> Option<&'a str> {
    let head = input.get(..prefix.len())?;
    head.eq_ignore_ascii_case(prefix)
        .then_some(&input[prefix.len()..])
}

fn decode_symbol_char(ce: &OoxmlElement) -> char {
    let raw_char = ce
        .wml_attr("char")
        .and_then(|hex| u32::from_str_radix(hex.trim(), 16).ok())
        .and_then(char::from_u32)
        .unwrap_or('(');
    if let Some(enc) = ce.wml_attr("font").and_then(detect_symbol_encoding) {
        remap_symbol_char(enc, raw_char)
    } else {
        raw_char
    }
}

fn is_skipped_revision_or_marker(elem: &OoxmlElement) -> bool {
    matches!(
        elem.kind,
        NodeKind::ParagraphProperties
            | NodeKind::RunProperties
            | NodeKind::RevisionDelete
            | NodeKind::RevisionMoveFrom
            | NodeKind::DeletedText
            | NodeKind::BookmarkStart
            | NodeKind::BookmarkEnd
            | NodeKind::CommentReference
    ) || elem.kind.is_range_marker_kind()
        || (elem.kind == NodeKind::Generic
            && elem.namespace == XmlNamespace::Wml
            && matches!(
                elem.local_name.as_ref(),
                "del" | "moveFrom" | "delText" | "delInstrText"
            ))
}

fn is_skipped_in_final(elem: &OoxmlElement) -> bool {
    is_skipped_revision_or_marker(elem)
        || matches!(elem.kind, NodeKind::InstrText | NodeKind::FldChar)
        || (elem.kind == NodeKind::Generic
            && elem.namespace == XmlNamespace::Wml
            && matches!(elem.local_name.as_ref(), "instrText" | "fldChar"))
}

fn find_sdt_content(sdt: &OoxmlElement) -> Option<&OoxmlElement> {
    sdt.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|c| c.kind == NodeKind::ContentControlContent || c.is_wml("sdtContent"))
        .map(Arc::as_ref)
}

fn is_omml_elem(el: &OoxmlElement) -> bool {
    el.namespace == XmlNamespace::Omml && matches!(el.local_name.as_ref(), "oMath" | "oMathPara")
}

fn zero_width_in_fragment(pos: u32, frag_start: u32, frag_end: u32) -> bool {
    if frag_start == frag_end {
        pos == frag_start
    } else {
        pos >= frag_start && pos < frag_end
    }
}

fn slice_atoms_by_utf16<'a>(
    atoms: Vec<InlineAtom<'a>>,
    frag_start: u32,
    frag_end: u32,
    placed_math_ids: Option<&BTreeSet<NodeId>>,
) -> Vec<InlineAtom<'a>> {
    if frag_start == 0 && frag_end == u32::MAX {
        return atoms;
    }
    let mut out = Vec::new();
    for atom in atoms {
        let (a_start, a_end) = atom.utf16_range();
        if let InlineAtom::Math { elem, .. } = &atom {
            let keep = match placed_math_ids {
                Some(ids) => ids.contains(&elem.id),
                None => zero_width_in_fragment(a_start, frag_start, frag_end),
            };
            if keep {
                out.push(atom);
            }
            continue;
        }
        if a_end <= frag_start || a_start >= frag_end {
            continue;
        }
        match atom {
            InlineAtom::Text {
                text,
                utf16_start,
                utf16_len,
                flags,
                hyperlink,
            } => {
                let ov_start = utf16_start.max(frag_start);
                let ov_end = utf16_start.saturating_add(utf16_len).min(frag_end);
                if ov_start < ov_end {
                    let sliced =
                        slice_str_utf16(&text, ov_start - utf16_start, ov_end - utf16_start);
                    if !sliced.is_empty() {
                        let new_len = sliced.encode_utf16().count() as u32;
                        out.push(InlineAtom::Text {
                            text: sliced,
                            utf16_start: ov_start,
                            utf16_len: new_len,
                            flags,
                            hyperlink,
                        });
                    }
                }
            }
            other => out.push(other),
        }
    }
    out
}

fn slice_str_utf16(s: &str, u16_start: u32, u16_end: u32) -> String {
    let mut pos_u16 = 0u32;
    let mut byte_start = None;
    let mut byte_end = s.len();
    for (byte_idx, ch) in s.char_indices() {
        if byte_start.is_none() && pos_u16 >= u16_start {
            byte_start = Some(byte_idx);
        }
        if pos_u16 >= u16_end {
            byte_end = byte_idx;
            break;
        }
        pos_u16 = pos_u16.saturating_add(ch.len_utf16() as u32);
    }
    let start_idx = byte_start.unwrap_or(s.len()).min(byte_end);
    s[start_idx..byte_end].to_owned()
}

// ---------------------------------------------------------------------------
// Styled Segment Coalescing & Inline Markdown Emitter
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum InlineRenderMode {
    Normal,
    Heading,
    TableCell,
    CodeBlock,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum SegmentPayload {
    Text {
        text: String,
        bold: bool,
        italic: bool,
        strike: bool,
        code: bool,
    },
    RawMarkdown(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct StyledSegment {
    payload: SegmentPayload,
    hyperlink: Option<String>,
}

struct InlineRenderContext<'a> {
    part_id: &'a PartId,
    mode: InlineRenderMode,
    page_fields: Option<PageFieldValues<'a>>,
    page_note_refs: Option<&'a mut Vec<(bool, i32)>>,
}

fn render_inline_atoms(
    session: &mut ExportSession<'_>,
    atoms: &[InlineAtom<'_>],
    mut rctx: InlineRenderContext<'_>,
) -> Result<String, IoError> {
    let mut segments: Vec<StyledSegment> = Vec::new();
    for atom in atoms {
        session.cancel().check()?;
        atom_to_segments(session, atom, &mut rctx, &mut segments)?;
    }
    let coalesced = coalesce_segments(segments);
    let rendered = emit_segments(&coalesced, session.md_opts().escape_markdown, rctx.mode);
    Ok(rendered)
}

fn atom_to_segments(
    session: &mut ExportSession<'_>,
    atom: &InlineAtom<'_>,
    rctx: &mut InlineRenderContext<'_>,
    out: &mut Vec<StyledSegment>,
) -> Result<(), IoError> {
    match atom {
        InlineAtom::Text {
            text,
            flags,
            hyperlink,
            ..
        } => {
            push_text_segment(out, text.clone(), *flags, hyperlink.clone());
        }
        InlineAtom::Tab {
            flags, hyperlink, ..
        } => {
            let txt = if rctx.mode == InlineRenderMode::CodeBlock {
                "\t"
            } else {
                " "
            };
            push_text_segment(out, txt.to_owned(), *flags, hyperlink.clone());
        }
        InlineAtom::Break {
            kind, hyperlink, ..
        } => {
            let raw = match (rctx.mode, kind) {
                (InlineRenderMode::CodeBlock, _) => "\n".to_owned(),
                (InlineRenderMode::TableCell, _) => "<br>".to_owned(),
                (InlineRenderMode::Heading, _) => " ".to_owned(),
                (InlineRenderMode::Normal, BreakKind::Line) => "  \n".to_owned(),
                (InlineRenderMode::Normal, BreakKind::Page | BreakKind::Column) => {
                    "\n\n".to_owned()
                }
            };
            out.push(StyledSegment {
                payload: SegmentPayload::RawMarkdown(raw),
                hyperlink: hyperlink.clone(),
            });
        }
        InlineAtom::NoteRef {
            is_footnote,
            note_id,
            hyperlink,
            ..
        } => {
            if session.md_opts().include_footnotes {
                let label = session.note_tracker.register(*is_footnote, *note_id);
                if let Some(page_refs) = rctx.page_note_refs.as_deref_mut()
                    && !page_refs.contains(&(*is_footnote, *note_id))
                {
                    page_refs.push((*is_footnote, *note_id));
                }
                out.push(StyledSegment {
                    payload: SegmentPayload::RawMarkdown(format!("[^{label}]")),
                    hyperlink: hyperlink.clone(),
                });
            }
        }
        InlineAtom::PageField {
            kind,
            fallback_text,
            flags,
            hyperlink,
            ..
        } => {
            let text = match rctx.page_fields {
                Some(pf) => match kind {
                    DynamicPageField::Page => {
                        if pf.formatted_page_number.is_empty() {
                            pf.display_page_number.to_string()
                        } else {
                            pf.formatted_page_number.to_owned()
                        }
                    }
                    DynamicPageField::NumPages => pf.total_pages.max(1).to_string(),
                    DynamicPageField::Section => pf.section_number.max(1).to_string(),
                    DynamicPageField::SectionPages => pf.section_page_count.max(1).to_string(),
                },
                None => fallback_text.clone(),
            };
            push_text_segment(out, text, *flags, hyperlink.clone());
        }
        InlineAtom::Drawing {
            elem, hyperlink, ..
        } => {
            let md = render_drawing_element(session, rctx.part_id, elem, rctx.mode)?;
            if !md.is_empty() {
                out.push(StyledSegment {
                    payload: SegmentPayload::RawMarkdown(md),
                    hyperlink: hyperlink.clone(),
                });
            }
        }
        InlineAtom::Math {
            elem, hyperlink, ..
        } => {
            session.warn_loss(
                rctx.part_id,
                "OMML equation converted to linear text fallback",
            );
            let linear = extract_omml_linear_text(elem);
            if !linear.is_empty() {
                let formatted = if rctx.mode == InlineRenderMode::CodeBlock {
                    linear
                } else {
                    wrap_inline_code_for_mode(&linear, rctx.mode == InlineRenderMode::TableCell)
                };
                out.push(StyledSegment {
                    payload: SegmentPayload::RawMarkdown(formatted),
                    hyperlink: hyperlink.clone(),
                });
            }
        }
    }
    Ok(())
}

fn push_text_segment(
    out: &mut Vec<StyledSegment>,
    text: String,
    flags: RunFlags,
    hyperlink: Option<String>,
) {
    if text.is_empty() {
        return;
    }
    out.push(StyledSegment {
        payload: SegmentPayload::Text {
            text,
            bold: flags.bold,
            italic: flags.italic,
            strike: flags.strike,
            code: flags.code,
        },
        hyperlink,
    });
}

fn coalesce_segments(segments: Vec<StyledSegment>) -> Vec<StyledSegment> {
    let mut out: Vec<StyledSegment> = Vec::with_capacity(segments.len());
    for seg in segments {
        if let Some(prev) = out.last_mut()
            && prev.hyperlink == seg.hyperlink
            && let (
                SegmentPayload::Text {
                    text: prev_text,
                    bold: pb,
                    italic: pi,
                    strike: ps,
                    code: pc,
                },
                SegmentPayload::Text {
                    text: cur_text,
                    bold: cb,
                    italic: ci,
                    strike: cs,
                    code: cc,
                },
            ) = (&mut prev.payload, &seg.payload)
            && (*pb, *pi, *ps, *pc) == (*cb, *ci, *cs, *cc)
        {
            prev_text.push_str(cur_text);
            continue;
        }
        out.push(seg);
    }
    out
}

fn emit_segments(segments: &[StyledSegment], escape_md: bool, mode: InlineRenderMode) -> String {
    let mut out = String::new();
    let mut idx = 0;
    while idx < segments.len() {
        if let Some(url) = &segments[idx].hyperlink {
            let mut end = idx + 1;
            while end < segments.len() && segments[end].hyperlink.as_deref() == Some(url.as_str()) {
                end += 1;
            }
            let label = emit_plain_segment_slice(&segments[idx..end], escape_md, mode, true);
            let encoded_url = format_markdown_url(url);
            let _ = write!(out, "[{label}]({encoded_url})");
            idx = end;
        } else {
            let mut end = idx + 1;
            while end < segments.len() && segments[end].hyperlink.is_none() {
                end += 1;
            }
            out.push_str(&emit_plain_segment_slice(
                &segments[idx..end],
                escape_md,
                mode,
                false,
            ));
            idx = end;
        }
    }
    out
}

fn emit_plain_segment_slice(
    segments: &[StyledSegment],
    escape_md: bool,
    mode: InlineRenderMode,
    inside_link: bool,
) -> String {
    let mut out = String::new();
    for seg in segments {
        match &seg.payload {
            SegmentPayload::RawMarkdown(raw) => out.push_str(raw),
            SegmentPayload::Text {
                text,
                bold,
                italic,
                strike,
                code,
            } => {
                if mode == InlineRenderMode::CodeBlock {
                    out.push_str(text);
                } else {
                    let formatted = format_styled_text(
                        text,
                        (*bold, *italic, *strike, *code),
                        escape_md,
                        mode == InlineRenderMode::TableCell,
                        inside_link,
                    );
                    out.push_str(&formatted);
                }
            }
        }
    }
    out
}

fn format_styled_text(
    text: &str,
    style: (bool, bool, bool, bool),
    escape_md: bool,
    in_table_cell: bool,
    inside_link: bool,
) -> String {
    let (bold, italic, strike, code) = style;
    let has_wrapping = bold || italic || strike || code;
    if !has_wrapping {
        return escape_inline_text(text, escape_md, in_table_cell, inside_link);
    }

    let trimmed = text.trim();
    if trimmed.is_empty() {
        return text.to_owned();
    }

    let lead_len = text.len() - text.trim_start().len();
    let trail_start = text.trim_end().len();
    let leading = &text[..lead_len];
    let core = &text[lead_len..trail_start];
    let trailing = &text[trail_start..];

    let mut inner = if code {
        wrap_inline_code_for_mode(core, in_table_cell)
    } else {
        escape_inline_text(core, escape_md, in_table_cell, inside_link)
    };

    if strike {
        inner = format!("~~{inner}~~");
    }
    if italic {
        inner = format!("*{inner}*");
    }
    if bold {
        inner = format!("**{inner}**");
    }

    format!("{leading}{inner}{trailing}")
}

fn wrap_inline_code_for_mode(code: &str, in_table_cell: bool) -> String {
    let wrapped = wrap_inline_code(code);
    if in_table_cell {
        wrapped.replace('|', "\\|")
    } else {
        wrapped
    }
}

fn wrap_inline_code(code: &str) -> String {
    let max_run = max_consecutive_backticks(code);
    let fence = "`".repeat(max_run + 1);
    let needs_pad = code.starts_with('`')
        || code.ends_with('`')
        || (code.starts_with(' ') && code.ends_with(' ') && !code.trim().is_empty());
    if needs_pad {
        format!("{fence} {code} {fence}")
    } else {
        format!("{fence}{code}{fence}")
    }
}

fn max_consecutive_backticks(s: &str) -> usize {
    let mut max_run = 0usize;
    let mut cur = 0usize;
    for ch in s.chars() {
        if ch == '`' {
            cur += 1;
            max_run = max_run.max(cur);
        } else {
            cur = 0;
        }
    }
    max_run
}

fn escape_inline_text(
    text: &str,
    escape_md: bool,
    in_table_cell: bool,
    inside_link: bool,
) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        if ch == '|' && in_table_cell {
            out.push_str("\\|");
            continue;
        }
        if inside_link && matches!(ch, '[' | ']') {
            out.push('\\');
            out.push(ch);
            continue;
        }
        if escape_md && matches!(ch, '\\' | '`' | '*' | '_' | '[' | ']' | '~' | '<') {
            out.push('\\');
            out.push(ch);
            continue;
        }
        out.push(ch);
    }
    out
}

fn escape_line_start_syntax(line: &str) -> String {
    let indent_len = line.bytes().take_while(|&b| b == b' ').count();
    if indent_len > 3 {
        return line.to_owned();
    }
    let indent = &line[..indent_len];
    let rest = &line[indent_len..];
    if let Some(after_hash) = rest.strip_prefix('#')
        && (after_hash.is_empty() || after_hash.starts_with(' ') || after_hash.starts_with('#'))
    {
        return format!("{indent}\\{rest}");
    }
    if rest.starts_with('>') || rest.starts_with("---") || rest.starts_with("===") {
        return format!("{indent}\\{rest}");
    }
    if let Some(after_dash) = rest.strip_prefix("- ") {
        return format!("{indent}\\- {after_dash}");
    }
    if let Some(after_plus) = rest.strip_prefix("+ ") {
        return format!("{indent}\\+ {after_plus}");
    }
    let digits_len = rest.bytes().take_while(u8::is_ascii_digit).count();
    if digits_len > 0 && digits_len <= 9 {
        let tail = &rest[digits_len..];
        if let Some(after_dot) = tail.strip_prefix(". ") {
            return format!("{indent}{}\\. {after_dot}", &rest[..digits_len]);
        }
        if let Some(after_paren) = tail.strip_prefix(") ") {
            return format!("{indent}{}\\) {after_paren}", &rest[..digits_len]);
        }
    }
    line.to_owned()
}

fn format_markdown_url(url: &str) -> String {
    let mut out = String::with_capacity(url.len());
    for ch in url.chars() {
        match ch {
            ' ' => out.push_str("%20"),
            '(' => out.push_str("%28"),
            ')' => out.push_str("%29"),
            _ => out.push(ch),
        }
    }
    out
}

// ---------------------------------------------------------------------------
// Drawings & OMML Fallbacks
// ---------------------------------------------------------------------------

fn render_drawing_element(
    session: &mut ExportSession<'_>,
    part_id: &PartId,
    elem: &OoxmlElement,
    mode: InlineRenderMode,
) -> Result<String, IoError> {
    let alt_opt = extract_drawing_alt_text(elem);
    if let Some(blip) = find_descendant_local(elem, "blip") {
        let svg_rid = find_svg_blip_rel_id(blip);
        let raster_rid = attr_any_ns(blip, "embed");
        let link_rid = attr_any_ns(blip, "link");

        let chosen_rid = svg_rid.as_deref().or(raster_rid);
        if let Some(rel_id) = chosen_rid {
            let extract_media = session.md_opts().extract_media;
            let limits = *session.limits();
            match session.media.resolve_image_rel(
                session.pkg,
                part_id,
                rel_id,
                extract_media,
                &limits,
            )? {
                Ok(media_path) => {
                    let alt_text = alt_opt.as_deref().unwrap_or("");
                    let escaped_alt = escape_inline_text(
                        alt_text,
                        session.md_opts().escape_markdown,
                        mode == InlineRenderMode::TableCell,
                        true,
                    );
                    let encoded_path = format_markdown_url(&media_path);
                    return Ok(format!("![{escaped_alt}]({encoded_path})"));
                }
                Err(reason) => {
                    session.warn_loss(part_id, reason);
                    let fallback = alt_opt
                        .or_else(|| extract_drawing_name(elem))
                        .unwrap_or_else(|| "[image]".to_owned());
                    return Ok(escape_inline_text(
                        &fallback,
                        session.md_opts().escape_markdown,
                        mode == InlineRenderMode::TableCell,
                        false,
                    ));
                }
            }
        }

        if link_rid.is_some() {
            session.warn_loss(part_id, "external linked drawing image cannot be extracted");
            let fallback = alt_opt
                .or_else(|| extract_drawing_name(elem))
                .unwrap_or_else(|| "[image]".to_owned());
            return Ok(escape_inline_text(
                &fallback,
                session.md_opts().escape_markdown,
                mode == InlineRenderMode::TableCell,
                false,
            ));
        }
    }

    session.warn_loss(
        part_id,
        "unsupported vector shape or drawing element converted to fallback",
    );
    let tbx_text = extract_textbox_fallback_text(session, part_id, elem, mode)?;
    if !tbx_text.is_empty() {
        return Ok(tbx_text);
    }
    if let Some(alt) = alt_opt {
        return Ok(escape_inline_text(
            &alt,
            session.md_opts().escape_markdown,
            mode == InlineRenderMode::TableCell,
            false,
        ));
    }
    Ok(String::new())
}

fn extract_textbox_fallback_text(
    session: &mut ExportSession<'_>,
    part_id: &PartId,
    elem: &OoxmlElement,
    mode: InlineRenderMode,
) -> Result<String, IoError> {
    let Some(txbx) = find_descendant_wml(elem, "txbxContent") else {
        return Ok(String::new());
    };
    let mut parts = Vec::new();
    for child in &txbx.children {
        if let Some(p) = child.as_element()
            && p.kind == NodeKind::Paragraph
        {
            let p_pr = find_wml_child(p, "pPr").map(Arc::as_ref);
            let meta = session.styles.resolve_paragraph_meta(p_pr);
            let mut collector =
                InlineCollector::from_session(session, part_id, meta.base_run, false);
            collector.walk_children(&p.children, 0, None);
            let atoms = collector.atoms;
            let rendered = render_inline_atoms(
                session,
                &atoms,
                InlineRenderContext {
                    part_id,
                    mode,
                    page_fields: None,
                    page_note_refs: None,
                },
            )?;
            let trimmed = rendered.trim();
            if !trimmed.is_empty() {
                parts.push(trimmed.to_owned());
            }
        }
    }
    Ok(parts.join(" "))
}

fn extract_drawing_alt_text(elem: &OoxmlElement) -> Option<String> {
    for tag in ["docPr", "cNvPr"] {
        if let Some(pr) = find_descendant_local(elem, tag) {
            if let Some(descr) = pr
                .attributes
                .iter()
                .find(|a| a.local_name.as_ref() == "descr")
                .map(|a| a.value.trim())
                .filter(|s| !s.is_empty())
            {
                return Some(descr.to_owned());
            }
            if let Some(title) = pr
                .attributes
                .iter()
                .find(|a| a.local_name.as_ref() == "title")
                .map(|a| a.value.trim())
                .filter(|s| !s.is_empty())
            {
                return Some(title.to_owned());
            }
        }
    }
    None
}

fn extract_drawing_name(elem: &OoxmlElement) -> Option<String> {
    for tag in ["docPr", "cNvPr"] {
        if let Some(pr) = find_descendant_local(elem, tag)
            && let Some(name) = pr
                .attributes
                .iter()
                .find(|a| a.local_name.as_ref() == "name")
                .map(|a| a.value.trim())
                .filter(|s| !s.is_empty())
        {
            return Some(name.to_owned());
        }
    }
    None
}

fn find_svg_blip_rel_id(blip: &OoxmlElement) -> Option<String> {
    let mut stack = vec![blip];
    let mut visited = 0usize;
    while let Some(el) = stack.pop() {
        visited += 1;
        if visited > 128 {
            break;
        }
        if el.local_name.as_ref() == "svgBlip"
            && el.namespace.as_str() == ASVG_NS
            && let Some(rid) = attr_any_ns(el, "embed")
        {
            return Some(rid.to_owned());
        }
        for child in &el.children {
            if let Some(ce) = child.as_element() {
                stack.push(ce);
            }
        }
    }
    None
}

fn extract_omml_linear_text(elem: &OoxmlElement) -> String {
    let mut out = String::new();
    append_omml_text(elem, 0, &mut out);
    out.trim().to_owned()
}

fn append_omml_text(elem: &OoxmlElement, depth: usize, out: &mut String) {
    if depth > MAX_WALK_DEPTH {
        return;
    }
    if elem.namespace == XmlNamespace::Omml {
        match elem.local_name.as_ref() {
            "t" => {
                for child in &elem.children {
                    if let Some(t) = child.as_text() {
                        out.push_str(&t.value);
                    }
                }
                return;
            }
            "f" => {
                append_omml_child_named(elem, "num", depth + 1, out);
                out.push('/');
                append_omml_child_named(elem, "den", depth + 1, out);
                return;
            }
            "sSup" => {
                append_omml_child_named(elem, "e", depth + 1, out);
                out.push('^');
                append_omml_child_named(elem, "sup", depth + 1, out);
                return;
            }
            "sSub" => {
                append_omml_child_named(elem, "e", depth + 1, out);
                out.push('_');
                append_omml_child_named(elem, "sub", depth + 1, out);
                return;
            }
            "sSubSup" => {
                append_omml_child_named(elem, "e", depth + 1, out);
                out.push('_');
                append_omml_child_named(elem, "sub", depth + 1, out);
                out.push('^');
                append_omml_child_named(elem, "sup", depth + 1, out);
                return;
            }
            "rad" => {
                out.push_str("sqrt(");
                append_omml_child_named(elem, "e", depth + 1, out);
                out.push(')');
                return;
            }
            _ => {}
        }
    }
    for child in &elem.children {
        if let Some(ce) = child.as_element() {
            append_omml_text(ce, depth + 1, out);
        }
    }
}

fn append_omml_child_named(parent: &OoxmlElement, local: &str, depth: usize, out: &mut String) {
    for child in &parent.children {
        if let Some(ce) = child.as_element()
            && ce.namespace == XmlNamespace::Omml
            && ce.local_name.as_ref() == local
        {
            append_omml_text(ce, depth + 1, out);
        }
    }
}

// ---------------------------------------------------------------------------
// Logical Block Output Assembly
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum PrevBlockKind {
    #[default]
    None,
    Normal,
    ListItem(bool), // true = ordered, false = bullet
    CodeBlock,
    Quote,
}

#[derive(Default)]
struct MarkdownDocumentBuilder {
    buf: String,
    prev: PrevBlockKind,
}

impl MarkdownDocumentBuilder {
    fn push_block(&mut self, kind: PrevBlockKind, content: &str) {
        if content.is_empty() && kind != PrevBlockKind::CodeBlock {
            return;
        }
        match (self.prev, kind) {
            (PrevBlockKind::None, PrevBlockKind::CodeBlock) => {
                self.buf.push_str("```\n");
                self.buf.push_str(content);
                self.buf.push_str("\n```");
            }
            (PrevBlockKind::CodeBlock, PrevBlockKind::CodeBlock) => {
                if let Some(prefix) = self.buf.strip_suffix("\n```") {
                    self.buf.truncate(prefix.len());
                }
                self.buf.push('\n');
                self.buf.push_str(content);
                self.buf.push_str("\n```");
            }
            (_, PrevBlockKind::CodeBlock) => {
                self.buf.push_str("\n\n```\n");
                self.buf.push_str(content);
                self.buf.push_str("\n```");
            }
            (PrevBlockKind::None, _) => {
                self.buf.push_str(content);
            }
            (PrevBlockKind::ListItem(prev_ord), PrevBlockKind::ListItem(cur_ord))
                if prev_ord == cur_ord =>
            {
                self.buf.push('\n');
                self.buf.push_str(content);
            }
            (PrevBlockKind::Quote, PrevBlockKind::Quote) => {
                self.buf.push_str("\n>\n");
                self.buf.push_str(content);
            }
            _ => {
                self.buf.push_str("\n\n");
                self.buf.push_str(content);
            }
        }
        self.prev = kind;
    }

    fn finish(self) -> String {
        self.buf.trim_end().to_owned()
    }
}

fn export_logical_body(session: &mut ExportSession<'_>) -> Result<String, IoError> {
    let main_part = session.pkg.main_part();
    let body = main_part
        .root
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.kind == NodeKind::Body || e.is_wml("body"));
    let Some(body) = body else {
        return Ok(String::new());
    };

    let body_scope = MceScope::from_part_body(Some(main_part));
    let mut builder = MarkdownDocumentBuilder::default();
    let mut counters = ListCounters::default();
    walk_logical_block_container(
        session,
        &main_part.part_id,
        &body.children,
        &body_scope,
        0,
        &mut counters,
        &mut builder,
    )?;

    if session.md_opts().include_footnotes {
        let order = std::mem::take(&mut session.note_tracker.order);
        append_note_definitions(session, &order, &mut builder)?;
    }

    Ok(builder.finish())
}

fn walk_logical_block_container(
    session: &mut ExportSession<'_>,
    part_id: &PartId,
    children: &[OoxmlNode],
    mce_scope: &MceScope,
    depth: usize,
    counters: &mut ListCounters,
    builder: &mut MarkdownDocumentBuilder,
) -> Result<(), IoError> {
    if depth > MAX_WALK_DEPTH {
        return Ok(());
    }
    let mce = MceContext::standard();
    let logical = mce.logical_children(children, mce_scope, depth, MAX_WALK_DEPTH);
    for item in logical.iter(mce_scope) {
        session.cancel().check()?;
        let Some(elem) = item.node.as_element() else {
            continue;
        };
        if is_skipped_block(elem) || elem.is_wml("sectPr") {
            continue;
        }
        let elem_scope = item.scope.push_element(elem);
        match elem.kind {
            NodeKind::Paragraph => {
                render_logical_paragraph(
                    session,
                    part_id,
                    elem,
                    elem_scope.as_ref(),
                    counters,
                    builder,
                )?;
            }
            NodeKind::Table => {
                let table_md =
                    render_logical_table(session, part_id, elem, elem_scope.as_ref(), 0)?;
                if !table_md.is_empty() {
                    builder.push_block(PrevBlockKind::Normal, &table_md);
                }
            }
            NodeKind::ContentControl => {
                if let Some(content) = find_sdt_content(elem) {
                    let c_scope = elem_scope.push_element(content);
                    walk_logical_block_container(
                        session,
                        part_id,
                        &content.children,
                        c_scope.as_ref(),
                        depth + 1,
                        counters,
                        builder,
                    )?;
                }
            }
            NodeKind::RevisionInsert | NodeKind::RevisionMoveTo => {
                walk_logical_block_container(
                    session,
                    part_id,
                    &elem.children,
                    elem_scope.as_ref(),
                    depth + 1,
                    counters,
                    builder,
                )?;
            }
            NodeKind::Generic if is_transparent_block_wrapper(elem) => {
                walk_logical_block_container(
                    session,
                    part_id,
                    &elem.children,
                    elem_scope.as_ref(),
                    depth + 1,
                    counters,
                    builder,
                )?;
            }
            _ => {}
        }
    }
    Ok(())
}

fn render_logical_paragraph(
    session: &mut ExportSession<'_>,
    part_id: &PartId,
    para: &OoxmlElement,
    mce_scope: &MceScope,
    counters: &mut ListCounters,
    builder: &mut MarkdownDocumentBuilder,
) -> Result<(), IoError> {
    let p_pr = find_wml_child(para, "pPr").map(Arc::as_ref);
    let meta = session.styles.resolve_paragraph_meta(p_pr);

    let mut collector = InlineCollector::from_session_in_scope(
        session,
        part_id,
        mce_scope.clone(),
        meta.base_run,
        false,
    );
    collector.walk_children(&para.children, 0, None);
    let atoms = collector.atoms;

    emit_styled_paragraph(
        session,
        ParagraphEmitInput {
            part_id,
            meta: &meta,
            atoms: &atoms,
            is_first_fragment: true,
            page_fields: None,
            page_note_refs: None,
        },
        counters,
        builder,
    )
}

struct ParagraphEmitInput<'a, 'b> {
    part_id: &'a PartId,
    meta: &'a ParagraphStyleMeta,
    atoms: &'a [InlineAtom<'a>],
    is_first_fragment: bool,
    page_fields: Option<PageFieldValues<'a>>,
    page_note_refs: Option<&'b mut Vec<(bool, i32)>>,
}

fn emit_styled_paragraph(
    session: &mut ExportSession<'_>,
    input: ParagraphEmitInput<'_, '_>,
    counters: &mut ListCounters,
    builder: &mut MarkdownDocumentBuilder,
) -> Result<(), IoError> {
    let ParagraphEmitInput {
        part_id,
        meta,
        atoms,
        is_first_fragment,
        page_fields,
        page_note_refs,
    } = input;

    let mode = if meta.is_code_block {
        InlineRenderMode::CodeBlock
    } else if meta.heading_level.is_some() {
        InlineRenderMode::Heading
    } else {
        InlineRenderMode::Normal
    };

    let raw_text = render_inline_atoms(
        session,
        atoms,
        InlineRenderContext {
            part_id,
            mode,
            page_fields,
            page_note_refs,
        },
    )?;

    if meta.is_code_block {
        let code_body = raw_text.trim_matches('\n');
        builder.push_block(PrevBlockKind::CodeBlock, code_body);
        return Ok(());
    }

    let trimmed = raw_text.trim();
    if trimmed.is_empty() {
        if meta.has_bottom_rule && is_first_fragment {
            builder.push_block(PrevBlockKind::Normal, "---");
        }
        return Ok(());
    }

    if let Some(level) = meta.heading_level
        && is_first_fragment
    {
        let hashes = "#".repeat(usize::from(level));
        builder.push_block(PrevBlockKind::Normal, &format!("{hashes} {trimmed}"));
        return Ok(());
    }

    if let Some((num_id, ilvl)) = &meta.num_pr
        && is_first_fragment
    {
        let (marker, indent) = counters.advance(session.numbering, num_id, *ilvl);
        let pad = " ".repeat(indent);
        let (is_ordered, prefix) = match marker {
            ListMarker::Bullet => (false, "- ".to_owned()),
            ListMarker::Ordered(n) => (true, format!("{n}. ")),
        };
        let body = if !is_ordered {
            format_task_prefix(trimmed)
        } else {
            trimmed.to_owned()
        };
        builder.push_block(
            PrevBlockKind::ListItem(is_ordered),
            &format!("{pad}{prefix}{body}"),
        );
        return Ok(());
    }

    if meta.is_quote {
        let quoted = trimmed
            .lines()
            .map(|l| {
                let clean = l.trim_end();
                if clean.is_empty() {
                    ">".to_owned()
                } else {
                    format!("> {clean}")
                }
            })
            .collect::<Vec<_>>()
            .join("\n");
        builder.push_block(PrevBlockKind::Quote, &quoted);
        return Ok(());
    }

    let safe_body = if session.md_opts().escape_markdown && meta.num_pr.is_none() {
        trimmed
            .lines()
            .map(escape_line_start_syntax)
            .collect::<Vec<_>>()
            .join("\n")
    } else {
        trimmed.to_owned()
    };

    builder.push_block(PrevBlockKind::Normal, &safe_body);
    Ok(())
}

fn format_task_prefix(trimmed: &str) -> String {
    if let Some(rest) = trimmed.strip_prefix('\u{2611}') {
        format!("[x]{rest}")
    } else if let Some(rest) = trimmed.strip_prefix('\u{2610}') {
        format!("[ ]{rest}")
    } else {
        trimmed.to_owned()
    }
}

// ---------------------------------------------------------------------------
// Tables & Nested Table Linearization
// ---------------------------------------------------------------------------

struct RenderedCell {
    text: String,
    grid_span: usize,
    alignment: TableColAlign,
}

fn collect_logical_table_cells_for_row<'a>(
    mce: &MceContext,
    row_el: &'a OoxmlElement,
    row_scope: &MceScope,
) -> Vec<(&'a OoxmlElement, MceScope)> {
    mce.logical_children(&row_el.children, row_scope, 0, MAX_WALK_DEPTH)
        .iter(row_scope)
        .filter_map(|item| {
            let cell_el = item.node.as_element()?;
            if cell_el.kind != NodeKind::TableCell && !cell_el.is_wml("tc") {
                return None;
            }
            Some((
                cell_el.as_ref(),
                item.scope.push_element(cell_el).into_owned(),
            ))
        })
        .collect()
}

fn render_logical_table(
    session: &mut ExportSession<'_>,
    part_id: &PartId,
    tbl: &OoxmlElement,
    mce_scope: &MceScope,
    table_depth: usize,
) -> Result<String, IoError> {
    let mce = MceContext::standard();
    let logical_rows = mce.logical_children(&tbl.children, mce_scope, 0, MAX_WALK_DEPTH);
    let mut rows: Vec<Vec<RenderedCell>> = Vec::new();
    for item in logical_rows.iter(mce_scope) {
        session.cancel().check()?;
        let Some(row_el) = item.node.as_element() else {
            continue;
        };
        if (row_el.kind != NodeKind::TableRow && !row_el.is_wml("tr"))
            || is_deleted_table_row(row_el)
        {
            continue;
        }
        let row_scope = item.scope.push_element(row_el);
        let mut cells = Vec::new();
        for (cell_el, cell_scope) in
            collect_logical_table_cells_for_row(&mce, row_el, row_scope.as_ref())
        {
            cells.push(render_logical_cell(
                session,
                part_id,
                cell_el,
                &cell_scope,
                table_depth,
            )?);
        }
        if !cells.is_empty() {
            rows.push(cells);
        }
    }

    Ok(format_gfm_pipe_table(&rows))
}

fn render_logical_cell(
    session: &mut ExportSession<'_>,
    part_id: &PartId,
    cell: &OoxmlElement,
    mce_scope: &MceScope,
    table_depth: usize,
) -> Result<RenderedCell, IoError> {
    let tc_pr = find_wml_child(cell, "tcPr").map(Arc::as_ref);
    let grid_span = tc_pr
        .and_then(|pr| find_wml_val(pr, "gridSpan"))
        .and_then(|v| v.trim().parse::<usize>().ok())
        .unwrap_or(1)
        .clamp(1, MAX_TABLE_COLS);

    let mut cell_parts = Vec::new();
    let mut alignment = TableColAlign::Unspecified;
    let mut walk_state = CellBlockWalkState {
        part_id,
        table_depth,
        alignment: &mut alignment,
        out: &mut cell_parts,
    };
    collect_cell_block_parts(session, &cell.children, mce_scope, 0, &mut walk_state)?;

    Ok(RenderedCell {
        text: cell_parts.join("<br>"),
        grid_span,
        alignment,
    })
}

struct CellBlockWalkState<'a> {
    part_id: &'a PartId,
    table_depth: usize,
    alignment: &'a mut TableColAlign,
    out: &'a mut Vec<String>,
}

fn collect_cell_block_parts(
    session: &mut ExportSession<'_>,
    children: &[OoxmlNode],
    mce_scope: &MceScope,
    depth: usize,
    state: &mut CellBlockWalkState<'_>,
) -> Result<(), IoError> {
    if depth > MAX_WALK_DEPTH {
        return Ok(());
    }
    let mce = MceContext::standard();
    let logical = mce.logical_children(children, mce_scope, depth, MAX_WALK_DEPTH);
    for item in logical.iter(mce_scope) {
        session.cancel().check()?;
        let Some(el) = item.node.as_element() else {
            continue;
        };
        if is_skipped_block(el) {
            continue;
        }
        let elem_scope = item.scope.push_element(el);
        match el.kind {
            NodeKind::Paragraph => {
                let p_pr = find_wml_child(el, "pPr").map(Arc::as_ref);
                let meta = session.styles.resolve_paragraph_meta(p_pr);
                if *state.alignment == TableColAlign::Unspecified
                    && meta.alignment != TableColAlign::Unspecified
                {
                    *state.alignment = meta.alignment;
                }
                let mut collector = InlineCollector::from_session_in_scope(
                    session,
                    state.part_id,
                    elem_scope.into_owned(),
                    meta.base_run,
                    false,
                );
                collector.walk_children(&el.children, 0, None);
                let atoms = collector.atoms;
                let rendered = render_inline_atoms(
                    session,
                    &atoms,
                    InlineRenderContext {
                        part_id: state.part_id,
                        mode: InlineRenderMode::TableCell,
                        page_fields: None,
                        page_note_refs: None,
                    },
                )?;
                let trimmed = rendered.trim();
                if !trimmed.is_empty() {
                    state.out.push(trimmed.to_owned());
                }
            }
            NodeKind::Table => {
                session.warn_loss(
                    state.part_id,
                    "nested table inside table cell linearized to plain text",
                );
                let linearized = linearize_nested_table(
                    session,
                    state.part_id,
                    el,
                    elem_scope.as_ref(),
                    state.table_depth + 1,
                )?;
                if !linearized.is_empty() {
                    state.out.push(linearized);
                }
            }
            NodeKind::ContentControl => {
                if let Some(content) = find_sdt_content(el) {
                    let c_scope = elem_scope.push_element(content);
                    collect_cell_block_parts(
                        session,
                        &content.children,
                        c_scope.as_ref(),
                        depth + 1,
                        state,
                    )?;
                }
            }
            NodeKind::RevisionInsert | NodeKind::RevisionMoveTo => {
                collect_cell_block_parts(
                    session,
                    &el.children,
                    elem_scope.as_ref(),
                    depth + 1,
                    state,
                )?;
            }
            NodeKind::Generic if is_transparent_block_wrapper(el) => {
                collect_cell_block_parts(
                    session,
                    &el.children,
                    elem_scope.as_ref(),
                    depth + 1,
                    state,
                )?;
            }
            _ => {}
        }
    }
    Ok(())
}

fn linearize_nested_table(
    session: &mut ExportSession<'_>,
    part_id: &PartId,
    tbl: &OoxmlElement,
    mce_scope: &MceScope,
    table_depth: usize,
) -> Result<String, IoError> {
    if table_depth > MAX_WALK_DEPTH {
        return Ok(String::new());
    }
    let mce = MceContext::standard();
    let logical_rows = mce.logical_children(&tbl.children, mce_scope, 0, MAX_WALK_DEPTH);
    let mut row_texts = Vec::new();
    for item in logical_rows.iter(mce_scope) {
        session.cancel().check()?;
        let Some(row_el) = item.node.as_element() else {
            continue;
        };
        if (row_el.kind != NodeKind::TableRow && !row_el.is_wml("tr"))
            || is_deleted_table_row(row_el)
        {
            continue;
        }
        let row_scope = item.scope.push_element(row_el);
        let mut cell_texts = Vec::new();
        for (cell_el, cell_scope) in
            collect_logical_table_cells_for_row(&mce, row_el, row_scope.as_ref())
        {
            let rendered =
                render_logical_cell(session, part_id, cell_el, &cell_scope, table_depth)?;
            if !rendered.text.is_empty() {
                cell_texts.push(rendered.text);
            }
        }
        if !cell_texts.is_empty() {
            row_texts.push(cell_texts.join(" ; "));
        }
    }
    Ok(row_texts.join("<br>"))
}

fn format_gfm_pipe_table(rows: &[Vec<RenderedCell>]) -> String {
    if rows.is_empty() {
        return String::new();
    }
    let col_count = rows
        .iter()
        .map(|row| row.iter().map(|c| c.grid_span).sum::<usize>())
        .max()
        .unwrap_or(0)
        .clamp(0, MAX_TABLE_COLS);
    if col_count == 0 {
        return String::new();
    }

    let mut alignments = vec![TableColAlign::Unspecified; col_count];
    for row in rows {
        let mut col = 0;
        for cell in row {
            if col >= col_count {
                break;
            }
            if alignments[col] == TableColAlign::Unspecified
                && cell.alignment != TableColAlign::Unspecified
            {
                alignments[col] = cell.alignment;
            }
            col += cell.grid_span;
        }
    }

    let mut lines = Vec::with_capacity(rows.len() + 1);
    for (row_idx, row) in rows.iter().enumerate() {
        let mut expanded: Vec<&str> = Vec::with_capacity(col_count);
        for cell in row {
            if expanded.len() >= col_count {
                break;
            }
            expanded.push(&cell.text);
            for _ in 1..cell.grid_span {
                if expanded.len() < col_count {
                    expanded.push("");
                }
            }
        }
        while expanded.len() < col_count {
            expanded.push("");
        }
        lines.push(format_pipe_row(&expanded));
        if row_idx == 0 {
            let sep: Vec<&str> = alignments.iter().map(|a| a.gfm_separator()).collect();
            lines.push(format_pipe_row(&sep));
        }
    }
    lines.join("\n")
}

fn format_pipe_row(cells: &[&str]) -> String {
    let mut line = String::from("|");
    for cell in cells {
        line.push(' ');
        if !cell.is_empty() {
            line.push_str(cell);
            line.push(' ');
        }
        line.push('|');
    }
    line
}

fn is_deleted_table_row(row_el: &OoxmlElement) -> bool {
    find_wml_child(row_el, "trPr").is_some_and(|tr_pr| find_wml_child(tr_pr, "del").is_some())
}

// ---------------------------------------------------------------------------
// Footnote & Endnote Definitions
// ---------------------------------------------------------------------------

fn append_note_definitions(
    session: &mut ExportSession<'_>,
    order: &[(bool, i32)],
    builder: &mut MarkdownDocumentBuilder,
) -> Result<(), IoError> {
    for &(is_footnote, note_id) in order {
        session.cancel().check()?;
        let Some(label) = session
            .note_tracker
            .labels
            .get(&(is_footnote, note_id))
            .cloned()
        else {
            continue;
        };
        let Some(entry) = session.notes.get(is_footnote, note_id) else {
            continue;
        };
        let note_part_id = entry.part_id.clone();
        let note_elem = entry.element;

        let note_scope = MceScope::from_part_and_container(session.pkg.part(&note_part_id), note_elem);
        let mut note_builder = MarkdownDocumentBuilder::default();
        let mut note_counters = ListCounters::default();
        walk_note_block_container(
            session,
            &note_part_id,
            &note_elem.children,
            &note_scope,
            0,
            &mut note_counters,
            &mut note_builder,
        )?;
        let body = note_builder.finish();
        let formatted = format_footnote_definition(&label, &body);
        builder.push_block(PrevBlockKind::Normal, &formatted);
    }
    Ok(())
}

fn walk_note_block_container(
    session: &mut ExportSession<'_>,
    part_id: &PartId,
    children: &[OoxmlNode],
    mce_scope: &MceScope,
    depth: usize,
    counters: &mut ListCounters,
    builder: &mut MarkdownDocumentBuilder,
) -> Result<(), IoError> {
    if depth > MAX_WALK_DEPTH {
        return Ok(());
    }
    let mce = MceContext::standard();
    let logical = mce.logical_children(children, mce_scope, depth, MAX_WALK_DEPTH);
    for item in logical.iter(mce_scope) {
        session.cancel().check()?;
        let Some(elem) = item.node.as_element() else {
            continue;
        };
        if is_skipped_block(elem) {
            continue;
        }
        let elem_scope = item.scope.push_element(elem);
        match elem.kind {
            NodeKind::Paragraph => {
                let p_pr = find_wml_child(elem, "pPr").map(Arc::as_ref);
                let meta = session.styles.resolve_paragraph_meta(p_pr);
                let mut collector = InlineCollector::from_session_in_scope(
                    session,
                    part_id,
                    elem_scope.into_owned(),
                    meta.base_run,
                    true,
                );
                collector.walk_children(&elem.children, 0, None);
                let atoms = collector.atoms;
                emit_styled_paragraph(
                    session,
                    ParagraphEmitInput {
                        part_id,
                        meta: &meta,
                        atoms: &atoms,
                        is_first_fragment: true,
                        page_fields: None,
                        page_note_refs: None,
                    },
                    counters,
                    builder,
                )?;
            }
            NodeKind::Table => {
                let tbl_md = render_logical_table(session, part_id, elem, elem_scope.as_ref(), 0)?;
                if !tbl_md.is_empty() {
                    builder.push_block(PrevBlockKind::Normal, &tbl_md);
                }
            }
            NodeKind::ContentControl => {
                if let Some(content) = find_sdt_content(elem) {
                    let c_scope = elem_scope.push_element(content);
                    walk_note_block_container(
                        session,
                        part_id,
                        &content.children,
                        c_scope.as_ref(),
                        depth + 1,
                        counters,
                        builder,
                    )?;
                }
            }
            NodeKind::RevisionInsert | NodeKind::RevisionMoveTo => {
                walk_note_block_container(
                    session,
                    part_id,
                    &elem.children,
                    elem_scope.as_ref(),
                    depth + 1,
                    counters,
                    builder,
                )?;
            }
            NodeKind::Generic if is_transparent_block_wrapper(elem) => {
                walk_note_block_container(
                    session,
                    part_id,
                    &elem.children,
                    elem_scope.as_ref(),
                    depth + 1,
                    counters,
                    builder,
                )?;
            }
            _ => {}
        }
    }
    Ok(())
}

fn format_footnote_definition(label: &str, body: &str) -> String {
    if body.is_empty() {
        return format!("[^{label}]:");
    }
    let mut lines = body.lines();
    let first = lines.next().unwrap_or("");
    let mut out = format!("[^{label}]: {first}");
    for line in lines {
        if line.is_empty() {
            out.push('\n');
        } else {
            out.push_str("\n    ");
            out.push_str(line);
        }
    }
    out
}

// ---------------------------------------------------------------------------
// Per-Page Layout Projector
// ---------------------------------------------------------------------------

struct CanonicalIndex<'a> {
    nodes: BTreeMap<(String, NodeId), (&'a OoxmlElement, MceScope)>,
    math_spacer_paras: BTreeSet<(String, NodeId)>,
}

impl<'a> CanonicalIndex<'a> {
    fn from_package_and_layout(pkg: &'a OoxmlPackage, layout: &DocumentLayout) -> Self {
        let mut nodes = BTreeMap::new();
        for (part_id, part) in pkg.parts() {
            let key = part_name_key(part_id.as_str());
            let root_scope = MceScope::new_rooted();
            index_part_nodes(&part.root, &key, &root_scope, 0, &mut nodes);
        }
        let math_spacer_paras = collect_paragraphs_with_equation_spacers(layout);
        Self {
            nodes,
            math_spacer_paras,
        }
    }

    fn get_with_scope(&self, part_id: &PartId, node_id: NodeId) -> Option<(&'a OoxmlElement, &MceScope)> {
        self.nodes
            .get(&(part_name_key(part_id.as_str()), node_id))
            .map(|(el, sc)| (*el, sc))
    }

    fn placed_math_ids_for(&self, p: &ParagraphBox) -> Option<BTreeSet<NodeId>> {
        let key = (part_name_key(p.part_id.as_str()), p.paragraph_id);
        if !self.math_spacer_paras.contains(&key) {
            return None;
        }
        Some(collect_fragment_equation_ids(p))
    }
}

fn collect_paragraphs_with_equation_spacers(layout: &DocumentLayout) -> BTreeSet<(String, NodeId)> {
    let mut out = BTreeSet::new();
    for page in layout.pages.iter() {
        for col in page.columns.iter() {
            collect_blocks_math_paras(&col.blocks, 0, &mut out);
        }
        for hf in page.headers.iter().chain(page.footers.iter()) {
            collect_blocks_math_paras(&hf.blocks, 0, &mut out);
        }
        collect_blocks_math_paras(&page.footnotes, 0, &mut out);
        collect_blocks_math_paras(&page.endnotes, 0, &mut out);
    }
    out
}

fn collect_blocks_math_paras(
    blocks: &[BlockBox],
    depth: usize,
    out: &mut BTreeSet<(String, NodeId)>,
) {
    if depth > MAX_WALK_DEPTH {
        return;
    }
    for block in blocks {
        match block {
            BlockBox::Paragraph(p) => {
                let has_eq = p.lines.iter().any(|l| {
                    l.spacers
                        .iter()
                        .any(|s| matches!(s.kind, InlineSpacerKind::Equation(_)))
                });
                if has_eq {
                    out.insert((part_name_key(p.part_id.as_str()), p.paragraph_id));
                }
            }
            BlockBox::Table(tbl) => {
                for row in tbl.rows.iter() {
                    for cell in row.cells.iter() {
                        collect_blocks_math_paras(&cell.blocks, depth + 1, out);
                    }
                }
            }
            BlockBox::SubDocument(_) => {}
        }
    }
}

fn collect_fragment_equation_ids(p: &ParagraphBox) -> BTreeSet<NodeId> {
    let mut ids = BTreeSet::new();
    for line in p.lines.iter() {
        for spacer in line.spacers.iter() {
            if matches!(spacer.kind, InlineSpacerKind::Equation(_)) {
                ids.insert(spacer.node_id);
            }
        }
    }
    ids
}

fn index_part_nodes<'a>(
    elem: &'a OoxmlElement,
    part_key: &str,
    parent_scope: &MceScope,
    depth: usize,
    out: &mut BTreeMap<(String, NodeId), (&'a OoxmlElement, MceScope)>,
) {
    if depth > MAX_WALK_DEPTH {
        return;
    }
    let elem_scope = parent_scope.push_element(elem);
    if matches!(
        elem.kind,
        NodeKind::Paragraph | NodeKind::Table | NodeKind::TableCell
    ) {
        out.insert(
            (part_key.to_owned(), elem.id),
            (elem, elem_scope.as_ref().clone()),
        );
    }
    for child in &elem.children {
        if let Some(ce) = child.as_element() {
            index_part_nodes(ce, part_key, elem_scope.as_ref(), depth + 1, out);
        }
    }
}

fn export_layout_pages(
    session: &mut ExportSession<'_>,
    layout: &DocumentLayout,
) -> Result<Vec<MarkdownPage>, IoError> {
    let index = CanonicalIndex::from_package_and_layout(session.pkg, layout);
    let total_pages = layout.pages.len();
    let mut page_counters = ListCounters::default();
    let mut seen_hf_parts: BTreeSet<String> = BTreeSet::new();
    let mut pages = Vec::with_capacity(total_pages);
    let prev_suppress = session.suppress_warnings;

    for (idx, page) in layout.pages.iter().enumerate() {
        session.cancel().check()?;
        let page_fields = PageFieldValues {
            display_page_number: page.display_page_number,
            formatted_page_number: &page.formatted_page_number,
            total_pages,
            section_number: page.section_index.saturating_add(1),
            section_page_count: page.section_page_count,
        };

        let header_markdown = if session.md_opts().include_headers_footers {
            render_header_footer_list(
                session,
                &index,
                &page.headers,
                page_fields,
                &mut seen_hf_parts,
            )?
        } else {
            None
        };

        let footer_markdown = if session.md_opts().include_headers_footers {
            render_header_footer_list(
                session,
                &index,
                &page.footers,
                page_fields,
                &mut seen_hf_parts,
            )?
        } else {
            None
        };

        // Logical export already walked body and note parts in full; suppress duplicates across page splits.
        session.suppress_warnings = true;
        let page_markdown =
            render_page_body(session, &index, page, page_fields, &mut page_counters)?;

        pages.push(MarkdownPage {
            page_number: idx + 1,
            markdown: page_markdown,
            header_markdown,
            footer_markdown,
        });
    }

    session.suppress_warnings = prev_suppress;
    Ok(pages)
}

fn render_header_footer_list(
    session: &mut ExportSession<'_>,
    index: &CanonicalIndex<'_>,
    items: &[HeaderFooterBox],
    page_fields: PageFieldValues<'_>,
    seen_hf_parts: &mut BTreeSet<String>,
) -> Result<Option<String>, IoError> {
    if items.is_empty() {
        return Ok(None);
    }
    let mut builder = MarkdownDocumentBuilder::default();
    let mut hf_counters = ListCounters::default();
    for hf in items {
        session.cancel().check()?;
        let is_first_visit = seen_hf_parts.insert(part_name_key(hf.part_id.as_str()));
        session.suppress_warnings = !is_first_visit;
        render_layout_blocks(
            session,
            index,
            &hf.blocks,
            LayoutBlockCtx {
                page_fields: Some(page_fields),
                inside_note: false,
                page_note_refs: None,
            },
            &mut hf_counters,
            &mut builder,
        )?;
    }
    let text = builder.finish();
    Ok((!text.is_empty()).then_some(text))
}

fn render_page_body(
    session: &mut ExportSession<'_>,
    index: &CanonicalIndex<'_>,
    page: &PageLayout,
    page_fields: PageFieldValues<'_>,
    counters: &mut ListCounters,
) -> Result<String, IoError> {
    let mut builder = MarkdownDocumentBuilder::default();
    let mut page_note_refs: Vec<(bool, i32)> = Vec::new();

    for col in page.columns.iter() {
        session.cancel().check()?;
        render_layout_blocks(
            session,
            index,
            &col.blocks,
            LayoutBlockCtx {
                page_fields: Some(page_fields),
                inside_note: false,
                page_note_refs: Some(&mut page_note_refs),
            },
            counters,
            &mut builder,
        )?;
    }

    if session.md_opts().include_footnotes {
        append_page_placed_notes(
            session,
            index,
            &page.footnotes,
            true,
            page_fields,
            &mut builder,
        )?;
        append_page_placed_notes(
            session,
            index,
            &page.endnotes,
            false,
            page_fields,
            &mut builder,
        )?;
    }

    Ok(builder.finish())
}

struct LayoutBlockCtx<'a, 'b> {
    page_fields: Option<PageFieldValues<'a>>,
    inside_note: bool,
    page_note_refs: Option<&'b mut Vec<(bool, i32)>>,
}

fn render_layout_blocks(
    session: &mut ExportSession<'_>,
    index: &CanonicalIndex<'_>,
    blocks: &[BlockBox],
    mut ctx: LayoutBlockCtx<'_, '_>,
    counters: &mut ListCounters,
    builder: &mut MarkdownDocumentBuilder,
) -> Result<(), IoError> {
    for block in blocks {
        session.cancel().check()?;
        match block {
            BlockBox::Paragraph(p) => {
                render_layout_paragraph(
                    session,
                    index,
                    p,
                    LayoutBlockCtx {
                        page_fields: ctx.page_fields,
                        inside_note: ctx.inside_note,
                        page_note_refs: ctx.page_note_refs.as_deref_mut(),
                    },
                    counters,
                    builder,
                )?;
            }
            BlockBox::Table(t) => {
                let table_md = render_layout_table(session, index, t, ctx.page_fields, 0)?;
                if !table_md.is_empty() {
                    builder.push_block(PrevBlockKind::Normal, &table_md);
                }
            }
            BlockBox::SubDocument(sd) => {
                builder.push_block(
                    PrevBlockKind::Normal,
                    &format!("[Subdocument: {}]", sd.target_path),
                );
            }
        }
    }
    Ok(())
}

fn render_layout_paragraph(
    session: &mut ExportSession<'_>,
    index: &CanonicalIndex<'_>,
    p: &ParagraphBox,
    ctx: LayoutBlockCtx<'_, '_>,
    counters: &mut ListCounters,
    builder: &mut MarkdownDocumentBuilder,
) -> Result<(), IoError> {
    let Some((para_el, para_scope)) = index.get_with_scope(&p.part_id, p.paragraph_id) else {
        return Ok(());
    };
    let p_pr = find_wml_child(para_el, "pPr").map(Arc::as_ref);
    let meta = session.styles.resolve_paragraph_meta(p_pr);

    let (is_first_fragment, frag_start, frag_end) = paragraph_fragment_bounds(p);
    if p.lines.is_empty() && p.utf16_len > 0 {
        return Ok(());
    }

    let mut collector = InlineCollector::from_session_in_scope(
        session,
        &p.part_id,
        para_scope.clone(),
        meta.base_run,
        ctx.inside_note,
    );
    collector.walk_children(&para_el.children, 0, None);
    let placed_math = index.placed_math_ids_for(p);
    let sliced = slice_atoms_by_utf16(collector.atoms, frag_start, frag_end, placed_math.as_ref());

    emit_styled_paragraph(
        session,
        ParagraphEmitInput {
            part_id: &p.part_id,
            meta: &meta,
            atoms: &sliced,
            is_first_fragment,
            page_fields: ctx.page_fields,
            page_note_refs: ctx.page_note_refs,
        },
        counters,
        builder,
    )
}

fn paragraph_fragment_bounds(p: &ParagraphBox) -> (bool, u32, u32) {
    let Some(first) = p.lines.first() else {
        return (true, 0, u32::MAX);
    };
    let is_first = first.line_index == 0;
    let frag_start = if is_first { 0 } else { first.utf16_start };
    let is_last = p.lines.last().is_some_and(|l| l.is_last_line_of_paragraph);
    let frag_end = if is_last {
        u32::MAX
    } else {
        p.lines.last().map_or(0, |l| l.utf16_end)
    };
    (is_first, frag_start, frag_end)
}

fn render_layout_table(
    session: &mut ExportSession<'_>,
    index: &CanonicalIndex<'_>,
    tbl: &TableBox,
    page_fields: Option<PageFieldValues<'_>>,
    table_depth: usize,
) -> Result<String, IoError> {
    let mut rows: Vec<Vec<RenderedCell>> = Vec::new();
    for row in tbl.rows.iter() {
        session.cancel().check()?;
        let mut cells = Vec::new();
        for cell in row.cells.iter() {
            cells.push(render_layout_cell(
                session,
                index,
                cell,
                page_fields,
                table_depth,
            )?);
        }
        if !cells.is_empty() {
            rows.push(cells);
        }
    }
    Ok(format_gfm_pipe_table(&rows))
}

fn render_layout_cell(
    session: &mut ExportSession<'_>,
    index: &CanonicalIndex<'_>,
    cell: &TableCellBox,
    page_fields: Option<PageFieldValues<'_>>,
    table_depth: usize,
) -> Result<RenderedCell, IoError> {
    let mut parts = Vec::new();
    let mut alignment = TableColAlign::Unspecified;
    for block in cell.blocks.iter() {
        session.cancel().check()?;
        match block {
            BlockBox::Paragraph(p) => {
                if let Some((para_el, para_scope)) = index.get_with_scope(&p.part_id, p.paragraph_id)
                {
                    let p_pr = find_wml_child(para_el, "pPr").map(Arc::as_ref);
                    let meta = session.styles.resolve_paragraph_meta(p_pr);
                    if alignment == TableColAlign::Unspecified
                        && meta.alignment != TableColAlign::Unspecified
                    {
                        alignment = meta.alignment;
                    }
                    let (_, frag_start, frag_end) = paragraph_fragment_bounds(p);
                    if p.lines.is_empty() && p.utf16_len > 0 {
                        continue;
                    }
                    let mut collector = InlineCollector::from_session_in_scope(
                        session,
                        &p.part_id,
                        para_scope.clone(),
                        meta.base_run,
                        false,
                    );
                    collector.walk_children(&para_el.children, 0, None);
                    let placed_math = index.placed_math_ids_for(p);
                    let sliced = slice_atoms_by_utf16(
                        collector.atoms,
                        frag_start,
                        frag_end,
                        placed_math.as_ref(),
                    );
                    let rendered = render_inline_atoms(
                        session,
                        &sliced,
                        InlineRenderContext {
                            part_id: &p.part_id,
                            mode: InlineRenderMode::TableCell,
                            page_fields,
                            page_note_refs: None,
                        },
                    )?;
                    let trimmed = rendered.trim();
                    if !trimmed.is_empty() {
                        parts.push(trimmed.to_owned());
                    }
                }
            }
            BlockBox::Table(nested) => {
                session.warn_loss(
                    &nested.part_id,
                    "nested table inside table cell linearized to plain text",
                );
                let linearized =
                    linearize_layout_table(session, index, nested, page_fields, table_depth + 1)?;
                if !linearized.is_empty() {
                    parts.push(linearized);
                }
            }
            BlockBox::SubDocument(_) => {}
        }
    }

    Ok(RenderedCell {
        text: parts.join("<br>"),
        grid_span: cell.grid_span.clamp(1, MAX_TABLE_COLS),
        alignment,
    })
}

fn linearize_layout_table(
    session: &mut ExportSession<'_>,
    index: &CanonicalIndex<'_>,
    tbl: &TableBox,
    page_fields: Option<PageFieldValues<'_>>,
    table_depth: usize,
) -> Result<String, IoError> {
    if table_depth > MAX_WALK_DEPTH {
        return Ok(String::new());
    }
    let mut row_texts = Vec::new();
    for row in tbl.rows.iter() {
        let mut cell_texts = Vec::new();
        for cell in row.cells.iter() {
            let rendered = render_layout_cell(session, index, cell, page_fields, table_depth)?;
            if !rendered.text.is_empty() {
                cell_texts.push(rendered.text);
            }
        }
        if !cell_texts.is_empty() {
            row_texts.push(cell_texts.join(" ; "));
        }
    }
    Ok(row_texts.join("<br>"))
}

fn append_page_placed_notes(
    session: &mut ExportSession<'_>,
    index: &CanonicalIndex<'_>,
    note_blocks: &[BlockBox],
    is_footnote: bool,
    page_fields: PageFieldValues<'_>,
    builder: &mut MarkdownDocumentBuilder,
) -> Result<(), IoError> {
    if note_blocks.is_empty() {
        return Ok(());
    }

    let mut grouped: BTreeMap<i32, Vec<&BlockBox>> = BTreeMap::new();
    let mut order: Vec<i32> = Vec::new();
    for blk in note_blocks {
        let key = (part_name_key(blk.part_id().as_str()), blk.node_id());
        let Some(&(owner_is_fn, note_id)) = session.notes.block_owner.get(&key) else {
            continue;
        };
        if owner_is_fn != is_footnote {
            continue;
        }
        if !grouped.contains_key(&note_id) {
            order.push(note_id);
        }
        grouped.entry(note_id).or_default().push(blk);
    }

    for note_id in order {
        session.cancel().check()?;
        let label = session.note_tracker.register(is_footnote, note_id);
        let Some(blks) = grouped.get(&note_id) else {
            continue;
        };
        let mut note_builder = MarkdownDocumentBuilder::default();
        let mut note_counters = ListCounters::default();
        for &blk in blks {
            match blk {
                BlockBox::Paragraph(p) => {
                    render_layout_paragraph(
                        session,
                        index,
                        p,
                        LayoutBlockCtx {
                            page_fields: Some(page_fields),
                            inside_note: true,
                            page_note_refs: None,
                        },
                        &mut note_counters,
                        &mut note_builder,
                    )?;
                }
                BlockBox::Table(t) => {
                    let tbl_md = render_layout_table(session, index, t, Some(page_fields), 0)?;
                    if !tbl_md.is_empty() {
                        note_builder.push_block(PrevBlockKind::Normal, &tbl_md);
                    }
                }
                BlockBox::SubDocument(_) => {}
            }
        }
        let body = note_builder.finish();
        let def = format_footnote_definition(&label, &body);
        builder.push_block(PrevBlockKind::Normal, &def);
    }

    Ok(())
}

// ---------------------------------------------------------------------------
// Generic OOXML Element Lookups
// ---------------------------------------------------------------------------

fn find_related_or_fallback_part<'a>(
    pkg: &'a OoxmlPackage,
    rel_type: &str,
    fallback_path: &str,
) -> Option<&'a OoxmlPart> {
    let main_id = pkg.main_part_id();
    for rel in pkg.relationships().for_owner(Some(main_id)) {
        if rel.rel_type == rel_type && rel.target_mode == TargetMode::Internal {
            if let Some(target) = &rel.resolved_target
                && let Some(part) = pkg.part(target)
            {
                return Some(part);
            }
            if let Ok(target) = resolve_internal_target(Some(main_id), &rel.raw_target)
                && let Some(part) = pkg.part(&target)
            {
                return Some(part);
            }
        }
    }
    PartId::new(fallback_path).ok().and_then(|id| pkg.part(&id))
}

fn find_wml_child<'a>(elem: &'a OoxmlElement, local: &str) -> Option<&'a Arc<OoxmlElement>> {
    elem.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml(local))
}

fn find_wml_val<'a>(elem: &'a OoxmlElement, local: &str) -> Option<&'a str> {
    find_wml_child(elem, local).and_then(|c| c.wml_attr("val"))
}

fn find_descendant_local<'a>(elem: &'a OoxmlElement, local: &str) -> Option<&'a OoxmlElement> {
    find_descendant_depth(elem, local, None, 0)
}

fn find_descendant_wml<'a>(elem: &'a OoxmlElement, local: &str) -> Option<&'a OoxmlElement> {
    find_descendant_depth(elem, local, Some(XmlNamespace::Wml), 0)
}

fn find_descendant_depth<'a>(
    elem: &'a OoxmlElement,
    local: &str,
    ns_filter: Option<XmlNamespace>,
    depth: usize,
) -> Option<&'a OoxmlElement> {
    if depth > MAX_INLINE_DEPTH {
        return None;
    }
    for child in &elem.children {
        let Some(ce) = child.as_element() else {
            continue;
        };
        if ce.local_name.as_ref() == local
            && ns_filter.as_ref().is_none_or(|ns| ce.namespace == *ns)
        {
            return Some(ce);
        }
        if let Some(found) = find_descendant_depth(ce, local, ns_filter.clone(), depth + 1) {
            return Some(found);
        }
    }
    None
}

fn attr_any_ns<'a>(elem: &'a OoxmlElement, local: &str) -> Option<&'a str> {
    elem.attributes
        .iter()
        .find(|a| a.local_name.as_ref() == local)
        .map(|a| a.value.as_ref())
}

fn is_skipped_block(elem: &OoxmlElement) -> bool {
    matches!(
        elem.kind,
        NodeKind::RevisionDelete | NodeKind::RevisionMoveFrom | NodeKind::DeletedText
    ) || (elem.kind == NodeKind::Generic
        && elem.namespace == XmlNamespace::Wml
        && matches!(elem.local_name.as_ref(), "del" | "moveFrom"))
}

fn is_transparent_block_wrapper(elem: &OoxmlElement) -> bool {
    elem.namespace == XmlNamespace::Wml
        && matches!(
            elem.local_name.as_ref(),
            "ins" | "moveTo" | "customXml" | "smartTag" | "sdt" | "sdtContent"
        )
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use std::fmt::Write as _;
    use std::sync::Arc;

    use base64::Engine as _;
    use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
    use rocx_contracts::{ImportWarningKind, ResourceLimits};
    use rocx_fonts::{DiscoveryMode, FontRegistry, ShapedTextMeasurer};
    use rocx_layout::{LayoutOptions, layout_document_full};
    use rocx_store::{
        CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_ENDNOTES, CONTENT_TYPE_FOOTER,
        CONTENT_TYPE_FOOTNOTES, CONTENT_TYPE_HEADER, CONTENT_TYPE_NUMBERING, CONTENT_TYPE_RELS,
        CONTENT_TYPE_SETTINGS, CONTENT_TYPE_STYLES, DRAWINGML_NS, MC_NS, OMML_NS,
        OPC_CONTENT_TYPES_NS, OPC_RELS_NS, OoxmlPackage, PIC_NS, REL_TYPE_ENDNOTES,
        REL_TYPE_FOOTER, REL_TYPE_FOOTNOTES, REL_TYPE_HEADER, REL_TYPE_HYPERLINK, REL_TYPE_IMAGE,
        REL_TYPE_NUMBERING, REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_SETTINGS, REL_TYPE_STYLES, RELS_NS,
        VML_NS, WML_NS, WP_NS, WPS_NS, write_zip_deterministic,
    };
    use sha2::{Digest, Sha256};

    use super::{
        InlineAtom, MAX_INLINE_DEPTH, MarkdownExportOptions, MarkdownExportOutput,
        MarkdownExporter, MarkdownLossCategory, export_document_to_markdown,
        inspect_markdown_save_loss, slice_atoms_by_utf16,
    };
    use crate::{
        CancellationToken, CodecCapabilities, DocumentExporter, ExportContext, ExportOptions,
        FormatId, FormatRegistry, ImportOptions, IoError, import_markdown_to_package,
    };

    const TINY_PNG_BYTES: &[u8] = &[
        0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44,
        0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1F,
        0x15, 0xC4, 0x89, 0x00, 0x00, 0x00, 0x0A, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9C, 0x63, 0x00,
        0x01, 0x00, 0x00, 0x05, 0x00, 0x01, 0x0D, 0x0A, 0x2D, 0xB4, 0x00, 0x00, 0x00, 0x00, 0x49,
        0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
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

    #[test]
    fn exports_logical_markdown_with_headings_lists_tables_links_media_and_footnotes() {
        let styles_xml = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
            <w:styles xmlns:w="{WML_NS}">
              <w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style>
              <w:style w:type="paragraph" w:styleId="Heading1">
                <w:name w:val="heading 1"/><w:basedOn w:val="Normal"/>
                <w:pPr><w:outlineLvl w:val="0"/></w:pPr>
                <w:rPr><w:b/></w:rPr>
              </w:style>
              <w:style w:type="paragraph" w:styleId="Heading2">
                <w:name w:val="heading 2"/><w:basedOn w:val="Normal"/>
                <w:pPr><w:outlineLvl w:val="1"/></w:pPr>
              </w:style>
            </w:styles>"#
        );
        let numbering_xml = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
            <w:numbering xmlns:w="{WML_NS}">
              <w:abstractNum w:abstractNumId="1">
                <w:lvl w:ilvl="0"><w:numFmt w:val="bullet"/><w:lvlText w:val="•"/></w:lvl>
                <w:lvl w:ilvl="1"><w:numFmt w:val="bullet"/><w:lvlText w:val="o"/></w:lvl>
              </w:abstractNum>
              <w:abstractNum w:abstractNumId="2">
                <w:lvl w:ilvl="0"><w:start w:val="1"/><w:numFmt w:val="decimal"/><w:lvlText w:val="%1."/></w:lvl>
                <w:lvl w:ilvl="1"><w:start w:val="1"/><w:numFmt w:val="decimal"/><w:lvlText w:val="%2."/></w:lvl>
              </w:abstractNum>
              <w:num w:numId="1"><w:abstractNumId w:val="1"/></w:num>
              <w:num w:numId="2"><w:abstractNumId w:val="2"/></w:num>
            </w:numbering>"#
        );
        let footnotes_xml = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
            <w:footnotes xmlns:w="{WML_NS}">
              <w:footnote w:type="separator" w:id="-1"><w:p><w:r><w:separator/></w:r></w:p></w:footnote>
              <w:footnote w:type="continuationSeparator" w:id="0"><w:p><w:r><w:continuationSeparator/></w:r></w:p></w:footnote>
              <w:footnote w:id="1"><w:p><w:r><w:footnoteRef/></w:r><w:r><w:t xml:space="preserve"> Footnote explanation.</w:t></w:r></w:p></w:footnote>
            </w:footnotes>"#
        );

        let doc_xml = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
            <w:document xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}" xmlns:wp="{WP_NS}" xmlns:a="{DRAWINGML_NS}" xmlns:pic="{PIC_NS}" xmlns:wps="{WPS_NS}" xmlns:m="{OMML_NS}">
              <w:body>
                <w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:t>Main Title</w:t></w:r></w:p>
                <w:p><w:pPr><w:pStyle w:val="Heading2"/></w:pPr><w:r><w:t>Sub Title</w:t></w:r></w:p>
                <w:p>
                  <w:r><w:rPr><w:b/></w:rPr><w:t xml:space="preserve"> bold </w:t></w:r>
                  <w:r><w:rPr><w:i/></w:rPr><w:t>ital</w:t></w:r>
                  <w:r><w:t xml:space="preserve"> </w:t></w:r>
                  <w:r><w:rPr><w:strike/></w:rPr><w:t>old</w:t></w:r>
                  <w:r><w:t xml:space="preserve"> </w:t></w:r>
                  <w:r><w:rPr><w:rFonts w:ascii="Courier New"/></w:rPr><w:t>fn()</w:t></w:r>
                  <w:ins w:id="1" w:author="a"><w:r><w:t xml:space="preserve"> kept</w:t></w:r></w:ins>
                  <w:del w:id="2" w:author="a"><w:r><w:delText>deleted</w:delText></w:r></w:del>
                  <w:r><w:rPr><w:vanish/></w:rPr><w:t>hidden</w:t></w:r>
                  <w:r><w:footnoteReference w:id="1"/></w:r>
                </w:p>
                <w:p>
                  <w:hyperlink r:id="rId10"><w:r><w:t>Safe</w:t></w:r></w:hyperlink>
                  <w:r><w:t xml:space="preserve"> and </w:t></w:r>
                  <w:hyperlink r:id="rId11"><w:r><w:t>Unsafe</w:t></w:r></w:hyperlink>
                </w:p>
                <w:p><w:pPr><w:numPr><w:ilvl w:val="0"/><w:numId w:val="1"/></w:numPr></w:pPr><w:r><w:t>Bullet A</w:t></w:r></w:p>
                <w:p><w:pPr><w:numPr><w:ilvl w:val="1"/><w:numId w:val="1"/></w:numPr></w:pPr><w:r><w:t>Bullet Nested</w:t></w:r></w:p>
                <w:p><w:pPr><w:numPr><w:ilvl w:val="0"/><w:numId w:val="2"/></w:numPr></w:pPr><w:r><w:t>First</w:t></w:r></w:p>
                <w:p><w:pPr><w:numPr><w:ilvl w:val="1"/><w:numId w:val="2"/></w:numPr></w:pPr><w:r><w:t>SubFirst</w:t></w:r></w:p>
                <w:p><w:pPr><w:numPr><w:ilvl w:val="0"/><w:numId w:val="2"/></w:numPr></w:pPr><w:r><w:t>Second</w:t></w:r></w:p>
                <w:tbl>
                  <w:tr>
                    <w:tc><w:p><w:r><w:t>Col | One</w:t></w:r></w:p></w:tc>
                    <w:tc><w:p><w:pPr><w:jc w:val="right"/></w:pPr><w:r><w:t>Col Two</w:t></w:r></w:p></w:tc>
                  </w:tr>
                  <w:tr>
                    <w:tc><w:p><w:r><w:t>Line 1</w:t></w:r></w:p><w:p><w:r><w:t>Line 2</w:t></w:r></w:p></w:tc>
                    <w:tc><w:p><w:r><w:t>42</w:t></w:r></w:p></w:tc>
                  </w:tr>
                </w:tbl>
                <w:p>
                  <w:r>
                    <w:drawing>
                      <wp:inline>
                        <wp:extent cx="9525" cy="9525"/>
                        <wp:docPr id="1" name="image1.png" descr="Sample Diagram"/>
                        <a:graphic>
                          <a:graphicData uri="{PIC_NS}">
                            <pic:pic>
                              <pic:nvPicPr><pic:cNvPr id="1" name="image1.png"/><pic:cNvPicPr/></pic:nvPicPr>
                              <pic:blipFill><a:blip r:embed="rId12"/></pic:blipFill>
                            </pic:pic>
                          </a:graphicData>
                        </a:graphic>
                      </wp:inline>
                    </w:drawing>
                  </w:r>
                </w:p>
                <w:p>
                  <w:r>
                    <w:drawing>
                      <wp:inline>
                        <wp:extent cx="914400" cy="457200"/>
                        <wp:docPr id="2" name="BoxShape" descr="Diagram Box"/>
                        <a:graphic>
                          <a:graphicData uri="{WPS_NS}">
                            <wps:wsp><wps:txbx><w:txbxContent><w:p><w:r><w:t>Shape text</w:t></w:r></w:p></w:txbxContent></wps:txbx></wps:wsp>
                          </a:graphicData>
                        </a:graphic>
                      </wp:inline>
                    </w:drawing>
                  </w:r>
                </w:p>
                <w:p>
                  <m:oMath><m:r><m:t>x+y</m:t></m:r></m:oMath>
                </w:p>
              </w:body>
            </w:document>"#
        );

        let doc_rels_extra = format!(
            r#"<Relationship Id="rId10" Type="{REL_TYPE_HYPERLINK}" Target="https://example.org/ok" TargetMode="External"/><Relationship Id="rId11" Type="{REL_TYPE_HYPERLINK}" Target="javascript:alert(1)" TargetMode="External"/><Relationship Id="rId12" Type="{REL_TYPE_IMAGE}" Target="media/image1.png"/><Relationship Id="rId13" Type="{REL_TYPE_FOOTNOTES}" Target="footnotes.xml"/>"#
        );

        let pkg = build_custom_package(
            &doc_xml,
            &styles_xml,
            Some(&numbering_xml),
            &doc_rels_extra,
            &[
                ExtraPart {
                    path: "word/media/image1.png",
                    content_type: "",
                    bytes: TINY_PNG_BYTES,
                },
                ExtraPart {
                    path: "word/footnotes.xml",
                    content_type: CONTENT_TYPE_FOOTNOTES,
                    bytes: footnotes_xml.as_bytes(),
                },
            ],
        );

        let ctx = ExportContext {
            package: &pkg,
            layout: None,
            fonts: None,
        };
        let sidecar_opts = ExportOptions {
            markdown: MarkdownExportOptions {
                embed_media_as_data_uri: false,
                ..MarkdownExportOptions::default()
            },
            ..ExportOptions::default()
        };
        let out =
            export_document_to_markdown(&ctx, &sidecar_opts).expect("export logical markdown");

        assert_logical_markdown_assertions(&out);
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

    #[test]
    fn exports_per_page_projections_using_layout_and_keeps_headers_out_of_logical() {
        let styles_xml = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
            <w:styles xmlns:w="{WML_NS}">
              <w:style w:type="paragraph" w:default="1" w:styleId="Normal">
                <w:name w:val="Normal"/>
                <w:rPr><w:rFonts w:ascii="Calibri" w:hAnsi="Calibri"/><w:sz w:val="24"/></w:rPr>
              </w:style>
            </w:styles>"#
        );
        let header_xml = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
            <w:hdr xmlns:w="{WML_NS}"><w:p><w:r><w:t>Confidential Header Banner</w:t></w:r></w:p></w:hdr>"#
        );
        let footer_xml = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
            <w:ftr xmlns:w="{WML_NS}"><w:p><w:r><w:t xml:space="preserve">Footer Page </w:t></w:r><w:fldSimple w:instr="PAGE"><w:r><w:t>0</w:t></w:r></w:fldSimple></w:p></w:ftr>"#
        );

        let long_text: String = (1..=350)
            .map(|i| format!("word{i:03}"))
            .collect::<Vec<_>>()
            .join(" ");
        let doc_xml = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
            <w:document xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}">
              <w:body>
                <w:p><w:r><w:t>{long_text}</w:t></w:r></w:p>
                <w:sectPr>
                  <w:headerReference w:type="default" r:id="rId10"/>
                  <w:footerReference w:type="default" r:id="rId11"/>
                  <w:pgSz w:w="12240" w:h="7200"/>
                  <w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440" w:header="720" w:footer="720" w:gutter="0"/>
                </w:sectPr>
              </w:body>
            </w:document>"#
        );
        let doc_rels_extra = format!(
            r#"<Relationship Id="rId10" Type="{REL_TYPE_HEADER}" Target="header1.xml"/><Relationship Id="rId11" Type="{REL_TYPE_FOOTER}" Target="footer1.xml"/>"#
        );

        let pkg = build_custom_package(
            &doc_xml,
            &styles_xml,
            None,
            &doc_rels_extra,
            &[
                ExtraPart {
                    path: "word/header1.xml",
                    content_type: CONTENT_TYPE_HEADER,
                    bytes: header_xml.as_bytes(),
                },
                ExtraPart {
                    path: "word/footer1.xml",
                    content_type: CONTENT_TYPE_FOOTER,
                    bytes: footer_xml.as_bytes(),
                },
            ],
        );

        let measurer =
            ShapedTextMeasurer::new(Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly)));
        let layout = layout_document_full(&pkg, &measurer, None, &LayoutOptions::default())
            .expect("layout 2-page doc");
        assert!(
            layout.pages.len() >= 2,
            "expected at least 2 pages, got {}",
            layout.pages.len()
        );

        let ctx = ExportContext {
            package: &pkg,
            layout: Some(&layout),
            fonts: None,
        };
        let out = export_document_to_markdown(&ctx, &ExportOptions::default())
            .expect("export per-page markdown");

        assert!(!out.markdown.contains("Confidential Header Banner"));
        assert!(!out.markdown.contains("Footer Page"));
        assert!(out.markdown.contains(&long_text));

        assert_eq!(out.pages.len(), layout.pages.len());
        assert_eq!(out.pages[0].page_number, 1);
        assert_eq!(out.pages[1].page_number, 2);
        assert_eq!(
            out.pages[0].header_markdown.as_deref(),
            Some("Confidential Header Banner")
        );
        assert_eq!(
            out.pages[0].footer_markdown.as_deref(),
            Some("Footer Page 1")
        );
        assert_eq!(
            out.pages[1].footer_markdown.as_deref(),
            Some("Footer Page 2")
        );
        assert!(out.pages[0].markdown.contains("word001"));
        assert!(!out.pages[0].markdown.contains("word350"));
        assert!(!out.pages[1].markdown.contains("word001"));
        let last_page = out.pages.last().expect("last page");
        assert!(last_page.markdown.contains("word350"));
        assert!(!last_page.markdown.contains("word001"));
        for i in 1..=350 {
            let token = format!("word{i:03}");
            assert!(
                out.pages.iter().any(|p| p.markdown.contains(&token)),
                "missing token {token} across split pages"
            );
        }

        let no_hf_out = export_document_to_markdown(
            &ctx,
            &ExportOptions {
                markdown: MarkdownExportOptions {
                    include_headers_footers: false,
                    ..MarkdownExportOptions::default()
                },
                ..ExportOptions::default()
            },
        )
        .expect("export without headers/footers");
        assert!(no_hf_out.pages[0].header_markdown.is_none());
        assert!(no_hf_out.pages[0].footer_markdown.is_none());

        let no_pages_out = export_document_to_markdown(
            &ctx,
            &ExportOptions {
                markdown: MarkdownExportOptions {
                    include_pages: false,
                    ..MarkdownExportOptions::default()
                },
                ..ExportOptions::default()
            },
        )
        .expect("export without pages");
        assert!(no_pages_out.pages.is_empty());
    }

    #[test]
    fn nested_table_linearizes_cleanly_with_loss_warning() {
        let styles_xml = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:styles xmlns:w="{WML_NS}"/>"#
        );
        let doc_xml = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
            <w:document xmlns:w="{WML_NS}">
              <w:body>
                <w:tbl>
                  <w:tr>
                    <w:tc><w:p><w:r><w:t>Outer A</w:t></w:r></w:p></w:tc>
                    <w:tc><w:p><w:r><w:t>Outer B</w:t></w:r></w:p></w:tc>
                  </w:tr>
                  <w:tr>
                    <w:tc>
                      <w:p><w:r><w:t>Before</w:t></w:r></w:p>
                      <w:tbl>
                        <w:tr>
                          <w:tc><w:p><w:r><w:t>Inner 1</w:t></w:r></w:p></w:tc>
                          <w:tc><w:p><w:r><w:t>Inner 2</w:t></w:r></w:p></w:tc>
                        </w:tr>
                      </w:tbl>
                    </w:tc>
                    <w:tc><w:p><w:r><w:t>Right Cell</w:t></w:r></w:p></w:tc>
                  </w:tr>
                </w:tbl>
              </w:body>
            </w:document>"#
        );
        let pkg = build_custom_package(&doc_xml, &styles_xml, None, "", &[]);
        let ctx = ExportContext {
            package: &pkg,
            layout: None,
            fonts: None,
        };
        let out = export_document_to_markdown(&ctx, &ExportOptions::default())
            .expect("export nested table");

        assert!(out.markdown.contains("| Outer A | Outer B |"));
        assert!(out.markdown.contains("Before"));
        assert!(out.markdown.contains("Inner 1"));
        assert!(out.markdown.contains("Inner 2"));
        assert!(out.markdown.contains("Right Cell"));
        assert!(
            out.warnings
                .iter()
                .any(|w| w.kind == ImportWarningKind::Loss && w.message.contains("nested table")),
            "expected Loss warning for nested table, got {:?}",
            out.warnings
        );
    }

    #[test]
    fn roundtrips_markdown_importer_output_and_registers_builtin_exporter() {
        let png_b64 = BASE64_STANDARD.encode(TINY_PNG_BYTES);
        let md = format!(
            "# Title\n\n\
             Hello **bold** and *italic* and `code` and [link](https://example.com)[^1].\n\n\
             - [x] Done\n\
             - [ ] Todo\n\n\
             > Quoted text\n\n\
             ```\nfn main() {{}}\n```\n\n\
             ![Logo](data:image/png;base64,{png_b64})\n\n\
             [^1]: Note text.\n"
        );
        let imported = import_markdown_to_package(md.as_bytes(), &ImportOptions::default())
            .expect("import markdown");
        let registry = FormatRegistry::with_builtin_codecs();
        assert_eq!(
            registry.capabilities(&FormatId::Markdown),
            CodecCapabilities {
                can_import: true,
                can_export: true,
                lossy_import: true,
                lossy_export: true,
            }
        );

        let ctx = ExportContext {
            package: &imported.package,
            layout: None,
            fonts: None,
        };
        let artifact = registry
            .export_bytes(&FormatId::Markdown, &ctx, &ExportOptions::default())
            .expect("registry export markdown");
        let exported = String::from_utf8(artifact.bytes).expect("utf-8 markdown");
        assert!(exported.contains("# Title"));
        assert!(exported.contains("**bold**"));
        assert!(exported.contains("*italic*"));
        assert!(exported.contains("`code`"));
        assert!(exported.contains("[link](https://example.com)"));
        assert!(exported.contains("- [x] Done"));
        assert!(exported.contains("- [ ] Todo"));
        assert!(exported.contains("> Quoted text"));
        assert!(exported.contains("```\nfn main() {}\n```"));
        assert!(exported.contains(&format!("![Logo](data:image/png;base64,{png_b64})")));
        assert!(exported.contains("[^1]"));
        assert!(exported.contains("[^1]: Note text."));
        assert!(
            artifact.sidecar_media.is_empty(),
            "default export embeds media inline so the file is self-contained"
        );
    }

    #[test]
    fn deduplicates_media_sanitizes_prefix_handles_svg_endnotes_and_cancellation() {
        let styles_xml = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:styles xmlns:w="{WML_NS}"/>"#
        );
        let endnotes_xml = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
            <w:endnotes xmlns:w="{WML_NS}">
              <w:endnote w:type="separator" w:id="-1"><w:p><w:r><w:separator/></w:r></w:p></w:endnote>
              <w:endnote w:id="1"><w:p><w:r><w:endnoteRef/></w:r><w:r><w:t xml:space="preserve"> Endnote text.</w:t></w:r></w:p></w:endnote>
            </w:endnotes>"#
        );
        let svg_bytes = br#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"/>"#;
        let doc_xml = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
            <w:document xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}" xmlns:wp="{WP_NS}" xmlns:a="{DRAWINGML_NS}" xmlns:pic="{PIC_NS}">
              <w:body>
                <w:p>
                  <w:r>
                    <w:drawing><wp:inline><wp:docPr id="1" name="a.png" descr="First"/><a:graphic><a:graphicData uri="{PIC_NS}"><pic:pic><pic:blipFill><a:blip r:embed="rId10"/></pic:blipFill></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing>
                  </w:r>
                  <w:r>
                    <w:drawing><wp:inline><wp:docPr id="2" name="a.png" descr="Again"/><a:graphic><a:graphicData uri="{PIC_NS}"><pic:pic><pic:blipFill><a:blip r:embed="rId10"/></pic:blipFill></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing>
                  </w:r>
                  <w:r>
                    <w:drawing><wp:inline><wp:docPr id="3" name="v.svg" descr="Vector"/><a:graphic><a:graphicData uri="{PIC_NS}"><pic:pic><pic:blipFill><a:blip r:embed="rId11"/></pic:blipFill></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing>
                  </w:r>
                  <w:r><w:endnoteReference w:id="1"/></w:r>
                </w:p>
                <w:p><w:r><w:t>*literal* and `ticks`</w:t></w:r></w:p>
              </w:body>
            </w:document>"#
        );
        let doc_rels_extra = format!(
            r#"<Relationship Id="rId10" Type="{REL_TYPE_IMAGE}" Target="media/image1.png"/><Relationship Id="rId11" Type="{REL_TYPE_IMAGE}" Target="media/vec.svg"/><Relationship Id="rId12" Type="{REL_TYPE_ENDNOTES}" Target="endnotes.xml"/>"#
        );

        let pkg = build_custom_package(
            &doc_xml,
            &styles_xml,
            None,
            &doc_rels_extra,
            &[
                ExtraPart {
                    path: "word/media/image1.png",
                    content_type: "",
                    bytes: TINY_PNG_BYTES,
                },
                ExtraPart {
                    path: "word/media/vec.svg",
                    content_type: "",
                    bytes: svg_bytes,
                },
                ExtraPart {
                    path: "word/endnotes.xml",
                    content_type: CONTENT_TYPE_ENDNOTES,
                    bytes: endnotes_xml.as_bytes(),
                },
            ],
        );

        let ctx = ExportContext {
            package: &pkg,
            layout: None,
            fonts: None,
        };
        let opts = ExportOptions {
            markdown: MarkdownExportOptions {
                media_dir_prefix: "../assets\\imgs/".to_owned(),
                embed_media_as_data_uri: false,
                ..MarkdownExportOptions::default()
            },
            ..ExportOptions::default()
        };
        let out = export_document_to_markdown(&ctx, &opts).expect("export dedup + svg + endnotes");
        assert_eq!(out.media.len(), 2);
        assert_eq!(out.media[0].path, "assets/imgs/img-001.png");
        assert_eq!(out.media[1].path, "assets/imgs/img-002.svg");
        assert_eq!(out.media[1].mime_type, "image/svg+xml");
        assert!(out.markdown.contains("![First](assets/imgs/img-001.png)"));
        assert!(out.markdown.contains("![Again](assets/imgs/img-001.png)"));
        assert!(out.markdown.contains("![Vector](assets/imgs/img-002.svg)"));
        assert!(out.markdown.contains("[^endnote-1]"));
        assert!(out.markdown.contains("[^endnote-1]: Endnote text."));
        assert!(out.markdown.contains(r"\*literal\* and \`ticks\`"));

        let unescaped = export_document_to_markdown(
            &ctx,
            &ExportOptions {
                markdown: MarkdownExportOptions {
                    escape_markdown: false,
                    extract_media: false,
                    include_footnotes: false,
                    ..MarkdownExportOptions::default()
                },
                ..ExportOptions::default()
            },
        )
        .expect("export unescaped without media/footnotes");
        assert!(unescaped.media.is_empty());
        assert!(!unescaped.markdown.contains("[^endnote-1]"));
        assert!(unescaped.markdown.contains("*literal* and `ticks`"));

        let token = CancellationToken::new();
        token.cancel();
        let err = DocumentExporter::export(
            &MarkdownExporter,
            &ctx,
            &ExportOptions {
                cancel: token,
                ..ExportOptions::default()
            },
        )
        .expect_err("cancelled export must abort");
        assert_eq!(err, IoError::Cancelled);
    }

    #[test]
    fn embeds_media_as_data_uris_by_default_and_reimport_preserves_images() {
        let styles_xml = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:styles xmlns:w="{WML_NS}"/>"#
        );
        let svg_bytes = br#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"/>"#;
        let drawing = |id: u32, descr: &str, rid: &str| {
            format!(
                r#"<w:r><w:drawing><wp:inline><wp:docPr id="{id}" name="img" descr="{descr}"/><a:graphic><a:graphicData uri="{PIC_NS}"><pic:pic><pic:blipFill><a:blip r:embed="{rid}"/></pic:blipFill></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing></w:r>"#
            )
        };
        let doc_xml = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:document xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}" xmlns:wp="{WP_NS}" xmlns:a="{DRAWINGML_NS}" xmlns:pic="{PIC_NS}"><w:body><w:p>{}{}</w:p><w:p>{}</w:p></w:body></w:document>"#,
            drawing(1, "First", "rId10"),
            drawing(2, "Again", "rId10"),
            drawing(3, "Vector", "rId11"),
        );
        let doc_rels_extra = format!(
            r#"<Relationship Id="rId10" Type="{REL_TYPE_IMAGE}" Target="media/image1.png"/><Relationship Id="rId11" Type="{REL_TYPE_IMAGE}" Target="media/vec.svg"/>"#
        );
        let pkg = build_custom_package(
            &doc_xml,
            &styles_xml,
            None,
            &doc_rels_extra,
            &[
                ExtraPart {
                    path: "word/media/image1.png",
                    content_type: "",
                    bytes: TINY_PNG_BYTES,
                },
                ExtraPart {
                    path: "word/media/vec.svg",
                    content_type: "",
                    bytes: svg_bytes,
                },
            ],
        );
        let ctx = ExportContext {
            package: &pkg,
            layout: None,
            fonts: None,
        };

        let out = export_document_to_markdown(&ctx, &ExportOptions::default())
            .expect("export with embedded media");
        let png_uri = format!(
            "data:image/png;base64,{}",
            BASE64_STANDARD.encode(TINY_PNG_BYTES)
        );
        let svg_uri = format!(
            "data:image/svg+xml;base64,{}",
            BASE64_STANDARD.encode(svg_bytes)
        );
        assert!(
            out.media.is_empty(),
            "embedded mode must not emit sidecar files"
        );
        assert!(out.markdown.contains(&format!("![First]({png_uri})")));
        assert!(out.markdown.contains(&format!("![Again]({png_uri})")));
        assert!(out.markdown.contains(&format!("![Vector]({svg_uri})")));

        // A byte-only reload must recover the raster image, and re-saving must be stable.
        let reimported =
            import_markdown_to_package(out.markdown.as_bytes(), &ImportOptions::default())
                .expect("reimport embedded markdown");
        let reimported_ctx = ExportContext {
            package: &reimported.package,
            layout: None,
            fonts: None,
        };
        let resaved = export_document_to_markdown(&reimported_ctx, &ExportOptions::default())
            .expect("re-export reimported markdown");
        assert_eq!(resaved.markdown.matches(png_uri.as_str()).count(), 2);
    }

    #[test]
    fn build_data_uri_encodes_mime_and_base64_payload() {
        assert_eq!(
            super::build_data_uri("image/gif", b"GIF89a"),
            "data:image/gif;base64,R0lGODlh"
        );
        assert_eq!(
            super::build_data_uri("image/png", b""),
            "data:image/png;base64,"
        );
    }

    #[test]
    fn markdown_exporter_supports_sidecar_opt_in_and_default_data_uri() {
        let styles_xml = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:styles xmlns:w="{WML_NS}"/>"#
        );
        let doc_xml = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:document xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}" xmlns:wp="{WP_NS}" xmlns:a="{DRAWINGML_NS}" xmlns:pic="{PIC_NS}"><w:body><w:p><w:r><w:drawing><wp:inline><wp:docPr id="1" name="img" descr="Tiny"/><a:graphic><a:graphicData uri="{PIC_NS}"><pic:pic><pic:blipFill><a:blip r:embed="rId10"/></pic:blipFill></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing></w:r></w:p></w:body></w:document>"#
        );
        let doc_rels_extra = format!(
            r#"<Relationship Id="rId10" Type="{REL_TYPE_IMAGE}" Target="media/image1.png"/>"#
        );
        let pkg = build_custom_package(
            &doc_xml,
            &styles_xml,
            None,
            &doc_rels_extra,
            &[ExtraPart {
                path: "word/media/image1.png",
                content_type: "",
                bytes: TINY_PNG_BYTES,
            }],
        );
        let ctx = ExportContext {
            package: &pkg,
            layout: None,
            fonts: None,
        };

        let embedded = DocumentExporter::export(&MarkdownExporter, &ctx, &ExportOptions::default())
            .expect("default embedded artifact");
        assert!(embedded.sidecar_media.is_empty());
        let embedded_md = String::from_utf8(embedded.bytes).expect("utf8");
        assert!(embedded_md.contains("data:image/png;base64,"));

        let sidecar_opts = ExportOptions {
            markdown: MarkdownExportOptions {
                embed_media_as_data_uri: false,
                media_dir_prefix: "assets".to_owned(),
                ..MarkdownExportOptions::default()
            },
            ..ExportOptions::default()
        };
        let sidecar = DocumentExporter::export(&MarkdownExporter, &ctx, &sidecar_opts)
            .expect("sidecar artifact");
        assert_eq!(sidecar.sidecar_media.len(), 1);
        assert_eq!(sidecar.sidecar_media[0].path, "assets/img-001.png");
        assert_eq!(sidecar.sidecar_media[0].bytes.as_ref(), TINY_PNG_BYTES);
        let sidecar_md = String::from_utf8(sidecar.bytes).expect("utf8");
        assert!(sidecar_md.contains("![Tiny](assets/img-001.png)"));
    }

    #[test]
    fn omml_in_split_paragraph_survives_page_boundaries_without_duplication() {
        let styles_xml = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
            <w:styles xmlns:w="{WML_NS}">
              <w:style w:type="paragraph" w:default="1" w:styleId="Normal">
                <w:name w:val="Normal"/>
                <w:rPr><w:rFonts w:ascii="Calibri" w:hAnsi="Calibri"/><w:sz w:val="24"/></w:rPr>
              </w:style>
            </w:styles>"#
        );
        let head_words: String = (1..=160)
            .map(|i| format!("head{i:03}"))
            .collect::<Vec<_>>()
            .join(" ");
        let tail_words: String = (1..=160)
            .map(|i| format!("tail{i:03}"))
            .collect::<Vec<_>>()
            .join(" ");
        let doc_xml = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
            <w:document xmlns:w="{WML_NS}" xmlns:m="{OMML_NS}">
              <w:body>
                <w:p>
                  <m:oMath><m:r><m:t>alpha+beta</m:t></m:r></m:oMath>
                  <w:r><w:t xml:space="preserve"> {head_words} </w:t></w:r>
                  <m:oMath><m:r><m:t>gamma+delta</m:t></m:r></m:oMath>
                  <w:r><w:t xml:space="preserve"> {tail_words}</w:t></w:r>
                </w:p>
                <w:sectPr>
                  <w:pgSz w:w="12240" w:h="7200"/>
                  <w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440" w:header="720" w:footer="720" w:gutter="0"/>
                </w:sectPr>
              </w:body>
            </w:document>"#
        );
        let pkg = build_custom_package(&doc_xml, &styles_xml, None, "", &[]);
        let measurer =
            ShapedTextMeasurer::new(Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly)));
        let layout = layout_document_full(&pkg, &measurer, None, &LayoutOptions::default())
            .expect("layout split math doc");
        assert!(layout.pages.len() >= 2);

        let ctx = ExportContext {
            package: &pkg,
            layout: Some(&layout),
            fonts: None,
        };
        let out = export_document_to_markdown(&ctx, &ExportOptions::default())
            .expect("export split math doc");
        let alpha_pages: usize = out
            .pages
            .iter()
            .filter(|p| p.markdown.contains("`alpha+beta`"))
            .count();
        let gamma_pages: usize = out
            .pages
            .iter()
            .filter(|p| p.markdown.contains("`gamma+delta`"))
            .count();
        assert_eq!(
            alpha_pages, 1,
            "expected alpha+beta on page 1 only: {:?}",
            out.pages
        );
        assert!(out.pages[0].markdown.contains("`alpha+beta`"));
        assert_eq!(
            gamma_pages, 1,
            "expected gamma+delta on one page only: {:?}",
            out.pages
        );

        let dummy_el = &pkg.main_part().root;
        let math_at_5 = InlineAtom::Math {
            elem: dummy_el,
            utf16_start: 5,
            hyperlink: None,
        };
        let math_at_10 = InlineAtom::Math {
            elem: dummy_el,
            utf16_start: 10,
            hyperlink: None,
        };
        assert_eq!(
            slice_atoms_by_utf16(vec![math_at_5.clone(), math_at_10], 5, 10, None).len(),
            1
        );
        assert_eq!(
            slice_atoms_by_utf16(
                vec![
                    math_at_5,
                    InlineAtom::Math {
                        elem: dummy_el,
                        utf16_start: 6,
                        hyperlink: None,
                    }
                ],
                5,
                5,
                None
            )
            .len(),
            1
        );
    }

    #[test]
    fn per_page_export_does_not_duplicate_body_warnings_or_exhaust_cap() {
        let styles_xml = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
            <w:styles xmlns:w="{WML_NS}">
              <w:style w:type="paragraph" w:default="1" w:styleId="Normal">
                <w:name w:val="Normal"/>
                <w:rPr><w:rFonts w:ascii="Calibri" w:hAnsi="Calibri"/><w:sz w:val="24"/></w:rPr>
              </w:style>
            </w:styles>"#
        );
        let header_xml = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
            <w:hdr xmlns:w="{WML_NS}" xmlns:wp="{WP_NS}" xmlns:a="{DRAWINGML_NS}" xmlns:wps="{WPS_NS}">
              <w:p>
                <w:r><w:drawing><wp:inline><wp:docPr id="9" name="HeaderShape"/><a:graphic><a:graphicData uri="{WPS_NS}"><wps:wsp><wps:txbx><w:txbxContent><w:p><w:r><w:t>HdrBanner</w:t></w:r></w:p></w:txbxContent></wps:txbx></wps:wsp></a:graphicData></a:graphic></wp:inline></w:drawing></w:r>
              </w:p>
            </w:hdr>"#
        );
        let filler: String = (1..=350)
            .map(|i| format!("tok{i:03}"))
            .collect::<Vec<_>>()
            .join(" ");
        let doc_xml = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
            <w:document xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}" xmlns:m="{OMML_NS}">
              <w:body>
                <w:p>
                  <w:hyperlink r:id="rId10"><w:r><w:t>BadLink</w:t></w:r></w:hyperlink>
                  <w:r><w:t xml:space="preserve"> {filler} </w:t></w:r>
                  <m:oMath><m:r><m:t>x+1</m:t></m:r></m:oMath>
                </w:p>
                <w:sectPr>
                  <w:headerReference w:type="default" r:id="rId11"/>
                  <w:pgSz w:w="12240" w:h="7200"/>
                  <w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440" w:header="720" w:footer="720" w:gutter="0"/>
                </w:sectPr>
              </w:body>
            </w:document>"#
        );
        let doc_rels_extra = format!(
            r#"<Relationship Id="rId10" Type="{REL_TYPE_HYPERLINK}" Target="javascript:alert(1)" TargetMode="External"/><Relationship Id="rId11" Type="{REL_TYPE_HEADER}" Target="header1.xml"/>"#
        );
        let pkg = build_custom_package(
            &doc_xml,
            &styles_xml,
            None,
            &doc_rels_extra,
            &[ExtraPart {
                path: "word/header1.xml",
                content_type: CONTENT_TYPE_HEADER,
                bytes: header_xml.as_bytes(),
            }],
        );
        let measurer =
            ShapedTextMeasurer::new(Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly)));
        let layout = layout_document_full(&pkg, &measurer, None, &LayoutOptions::default())
            .expect("layout 3-page warning doc");
        assert!(layout.pages.len() >= 3);

        let ctx = ExportContext {
            package: &pkg,
            layout: Some(&layout),
            fonts: None,
        };
        let opts = ExportOptions {
            limits: ResourceLimits {
                max_warnings: 3,
                ..ResourceLimits::DEFAULT
            },
            ..ExportOptions::default()
        };
        let out = export_document_to_markdown(&ctx, &opts).expect("export warning cap doc");
        let link_warns = out
            .warnings
            .iter()
            .filter(|w| w.message.contains("hyperlink"))
            .count();
        let omml_warns = out
            .warnings
            .iter()
            .filter(|w| w.message.contains("OMML"))
            .count();
        let hdr_warns = out
            .warnings
            .iter()
            .filter(|w| w.part.as_deref() == Some("word/header1.xml"))
            .count();
        assert_eq!(link_warns, 1, "warnings: {:?}", out.warnings);
        assert_eq!(omml_warns, 1, "warnings: {:?}", out.warnings);
        assert_eq!(hdr_warns, 1, "warnings: {:?}", out.warnings);
        assert!(
            !out.warnings
                .iter()
                .any(|w| w.kind == ImportWarningKind::Truncated),
            "warnings must not truncate: {:?}",
            out.warnings
        );
    }

    #[test]
    fn run_level_alternate_content_preserves_fallback_and_depth() {
        let styles_xml = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
            <w:styles xmlns:w="{WML_NS}">
              <w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style>
            </w:styles>"#
        );
        let mut deeply_nested = String::from("<w:t>TooDeep</w:t>");
        for _ in 0..=MAX_INLINE_DEPTH {
            deeply_nested = format!(
                "<mc:AlternateContent><mc:Fallback>{deeply_nested}</mc:Fallback></mc:AlternateContent>"
            );
        }
        let doc_xml = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
            <w:document xmlns:w="{WML_NS}" xmlns:mc="{MC_NS}" xmlns:v="{VML_NS}">
              <w:body>
                <w:p>
                  <w:r>
                    <w:rPr><w:b/></w:rPr>
                    <mc:AlternateContent>
                      <mc:Fallback>
                        <mc:AlternateContent>
                          <mc:Fallback>
                            <w:t xml:space="preserve">fb </w:t>
                            <w:sym w:font="Symbol" w:char="00B1"/>
                            <w:noBreakHyphen/>
                            <w:t xml:space="preserve">end</w:t>
                          </mc:Fallback>
                        </mc:AlternateContent>
                        <w:pict><v:shape><v:textbox><w:txbxContent><w:p><w:r><w:t>PictBox</w:t></w:r></w:p></w:txbxContent></v:textbox></v:shape></w:pict>
                      </mc:Fallback>
                    </mc:AlternateContent>
                  </w:r>
                </w:p>
                <w:p>
                  <w:r>{deeply_nested}</w:r>
                </w:p>
              </w:body>
            </w:document>"#
        );
        let pkg = build_custom_package(&doc_xml, &styles_xml, None, "", &[]);
        let ctx = ExportContext {
            package: &pkg,
            layout: None,
            fonts: None,
        };
        let out = export_document_to_markdown(&ctx, &ExportOptions::default())
            .expect("export alternate content");
        assert!(
            out.markdown.contains("**fb ±\u{2011}end**"),
            "got:\n{}",
            out.markdown
        );
        assert!(
            out.markdown.contains("PictBox"),
            "missing PictBox fallback in:\n{}",
            out.markdown
        );
        assert!(
            !out.markdown.contains("TooDeep"),
            "depth cap must drop overly deep nested AlternateContent:\n{}",
            out.markdown
        );
    }

    #[test]
    fn markdown_export_evaluates_choice_requires_and_process_content() {
        let styles_xml = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
            <w:styles xmlns:w="{WML_NS}">
              <w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style>
            </w:styles>"#
        );
        let doc_xml = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
            <w:document xmlns:w="{WML_NS}" xmlns:mc="{MC_NS}" xmlns:wps="{}" xmlns:ext="urn:example:ext" xmlns:qual="urn:example:qual"
              mc:Ignorable="ext qual" mc:ProcessContent="ext:* qual:keep">
              <w:body>
                <ext:blockWrap>
                  <w:p>
                    <ext:inline><w:r><w:t xml:space="preserve">Wildcard </w:t></w:r></ext:inline>
                    <qual:keep><w:r><w:t xml:space="preserve">Qualified </w:t></w:r></qual:keep>
                    <qual:drop><w:r><w:t>Dropped </w:t></w:r></qual:drop>
                    <mc:AlternateContent>
                      <mc:Choice Requires="ext"><w:r><w:t>UnknownChoice</w:t></w:r></mc:Choice>
                      <mc:Choice Requires="wps"><w:r><w:t>SelectedChoice</w:t></w:r></mc:Choice>
                      <mc:Fallback><w:r><w:t>IgnoredFallback</w:t></w:r></mc:Fallback>
                    </mc:AlternateContent>
                  </w:p>
                </ext:blockWrap>
              </w:body>
            </w:document>"#,
            rocx_store::WPS_NS
        );
        let pkg = build_custom_package(&doc_xml, &styles_xml, None, "", &[]);
        let ctx = ExportContext {
            package: &pkg,
            layout: None,
            fonts: None,
        };
        let out = export_document_to_markdown(&ctx, &ExportOptions::default()).expect("export");
        assert!(out.markdown.contains("Wildcard Qualified SelectedChoice"), "{}", out.markdown);
        assert!(!out.markdown.contains("UnknownChoice"), "{}", out.markdown);
        assert!(!out.markdown.contains("IgnoredFallback"), "{}", out.markdown);
        assert!(!out.markdown.contains("Dropped"), "{}", out.markdown);
    }

    #[test]
    fn markdown_export_and_loss_scan_propagate_mce_scope_to_cells_and_wrappers() {
        let styles_xml = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
            <w:styles xmlns:w="{WML_NS}">
              <w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style>
            </w:styles>"#
        );
        let doc_xml = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
            <w:document xmlns:w="{WML_NS}" xmlns:mc="{MC_NS}" xmlns:rootext="urn:example:root-ext" xmlns:dropext="urn:example:drop-ext"
              mc:Ignorable="rootext dropext" mc:ProcessContent="rootext:*">
              <w:body xmlns:bext="urn:example:body-ext" mc:Ignorable="bext" mc:ProcessContent="bext:*">
                <w:sdt xmlns:sdtext="urn:example:sdt-ext" mc:Ignorable="sdtext" mc:ProcessContent="sdtext:*">
                  <w:sdtContent>
                    <w:ins w:id="1" w:author="Tester" xmlns:insext="urn:example:ins-ext" mc:Ignorable="insext" mc:ProcessContent="insext:*">
                      <bext:outer xmlns:wrapext="urn:example:wrap-ext" mc:Ignorable="wrapext" mc:ProcessContent="wrapext:*">
                        <w:p>
                          <sdtext:keep><insext:keep><wrapext:keep><w:r><w:t>WrapperChain</w:t></w:r></wrapext:keep></insext:keep></sdtext:keep>
                        </w:p>
                      </bext:outer>
                    </w:ins>
                  </w:sdtContent>
                </w:sdt>
                <w:tbl>
                  <w:tr>
                    <w:tc>
                      <rootext:cellKeep>
                        <w:p>
                          <w:r><w:rPr><w:color w:val="FF0000"/></w:rPr><w:t>CellKeep</w:t></w:r>
                          <w:r><w:footnoteReference w:id="1"/></w:r>
                        </w:p>
                      </rootext:cellKeep>
                      <dropext:cellDrop>
                        <w:p><w:r><w:t>CellDrop</w:t></w:r></w:p>
                        <w:drawing/>
                      </dropext:cellDrop>
                    </w:tc>
                  </w:tr>
                </w:tbl>
              </w:body>
            </w:document>"#
        );
        let footnotes_xml = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
            <w:footnotes xmlns:w="{WML_NS}" xmlns:mc="{MC_NS}" xmlns:fext="urn:example:fn-ext"
              mc:Ignorable="fext" mc:ProcessContent="fext:*">
              <w:footnote w:id="1">
                <w:sdt xmlns:fnsdt="urn:example:fn-sdt" mc:Ignorable="fnsdt" mc:ProcessContent="fnsdt:*">
                  <w:sdtContent>
                    <w:p><fext:a><fnsdt:b><w:r><w:t>NoteScope</w:t></w:r></fnsdt:b></fext:a></w:p>
                  </w:sdtContent>
                </w:sdt>
              </w:footnote>
            </w:footnotes>"#
        );
        let doc_rels_extra = format!(
            r#"<Relationship Id="rId13" Type="{REL_TYPE_FOOTNOTES}" Target="footnotes.xml"/>"#
        );
        let pkg = build_custom_package(
            &doc_xml,
            &styles_xml,
            None,
            &doc_rels_extra,
            &[ExtraPart {
                path: "word/footnotes.xml",
                content_type: CONTENT_TYPE_FOOTNOTES,
                bytes: footnotes_xml.as_bytes(),
            }],
        );

        // Loss scan inside table cell must unwrap rootext:* (revealing color) and drop dropext:* (omitting drawing).
        let loss = inspect_markdown_save_loss(&pkg);
        assert!(
            loss.categories
                .contains(&MarkdownLossCategory::ColorsAndHighlighting),
            "expected color loss inside rootext:cellKeep in table cell; got {:?}",
            loss.categories
        );
        assert!(
            !loss.categories.contains(&MarkdownLossCategory::RichObjects),
            "ignored dropext:cellDrop inside table cell must not trigger RichObjects; got {:?}",
            loss.categories
        );

        let ctx = ExportContext {
            package: &pkg,
            layout: None,
            fonts: None,
        };
        let out = export_document_to_markdown(&ctx, &ExportOptions::default()).expect("export");
        assert!(out.markdown.contains("WrapperChain"), "{}", out.markdown);
        assert!(out.markdown.contains("CellKeep"), "{}", out.markdown);
        assert!(out.markdown.contains("NoteScope"), "{}", out.markdown);
        assert!(!out.markdown.contains("CellDrop"), "{}", out.markdown);
    }

    #[test]
    fn escapes_line_starts_after_hard_breaks_setext_runs_and_omml_pipes_in_tables() {
        let styles_xml = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
            <w:styles xmlns:w="{WML_NS}">
              <w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style>
            </w:styles>"#
        );
        let doc_xml = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
            <w:document xmlns:w="{WML_NS}" xmlns:m="{OMML_NS}">
              <w:body>
                <w:p>
                  <w:r>
                    <w:t>Before</w:t>
                    <w:br/><w:t>- item</w:t>
                    <w:br/><w:t># head</w:t>
                    <w:br/><w:t>&gt; quote</w:t>
                    <w:br/><w:t>1. num</w:t>
                    <w:br/><w:t>---</w:t>
                    <w:br/><w:t>===</w:t>
                  </w:r>
                </w:p>
                <w:p><w:r><w:t>---</w:t></w:r></w:p>
                <w:p><w:r><w:t>===</w:t></w:r></w:p>
                <w:tbl>
                  <w:tr>
                    <w:tc><w:p><w:r><w:t>Expr</w:t></w:r></w:p></w:tc>
                    <w:tc><w:p><w:r><w:t>Val</w:t></w:r></w:p></w:tc>
                  </w:tr>
                  <w:tr>
                    <w:tc><w:p><m:oMath><m:r><m:t>|x|</m:t></m:r></m:oMath></w:p></w:tc>
                    <w:tc><w:p><w:r><w:t>ok</w:t></w:r></w:p></w:tc>
                  </w:tr>
                </w:tbl>
              </w:body>
            </w:document>"#
        );
        let pkg = build_custom_package(&doc_xml, &styles_xml, None, "", &[]);
        let ctx = ExportContext {
            package: &pkg,
            layout: None,
            fonts: None,
        };
        let out = export_document_to_markdown(&ctx, &ExportOptions::default())
            .expect("export escaped lines and omml pipe table");
        for snippet in [
            "Before  \n\\- item  \n\\# head  \n\\> quote  \n1\\. num  \n\\---  \n\\===",
            "\n\n\\---\n\n\\===\n\n",
            r"| `\|x\|` | ok |",
        ] {
            assert!(
                out.markdown.contains(snippet),
                "missing `{snippet}` in:\n{}",
                out.markdown
            );
        }
    }

    #[test]
    fn complex_fields_hyperlink_and_page_numpages_render_and_sanitize() {
        let styles_xml = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
            <w:styles xmlns:w="{WML_NS}">
              <w:style w:type="paragraph" w:default="1" w:styleId="Normal">
                <w:name w:val="Normal"/>
                <w:rPr><w:rFonts w:ascii="Calibri" w:hAnsi="Calibri"/><w:sz w:val="24"/></w:rPr>
              </w:style>
            </w:styles>"#
        );
        let footer_xml = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
            <w:ftr xmlns:w="{WML_NS}">
              <w:p>
                <w:r><w:t xml:space="preserve">Pg </w:t></w:r>
                <w:r><w:fldChar w:fldCharType="begin"/></w:r>
                <w:r><w:instrText xml:space="preserve"> PAGE </w:instrText></w:r>
                <w:r><w:fldChar w:fldCharType="separate"/></w:r>
                <w:r><w:t>0</w:t></w:r>
                <w:r><w:fldChar w:fldCharType="end"/></w:r>
                <w:r><w:t xml:space="preserve"> of </w:t></w:r>
                <w:r><w:fldChar w:fldCharType="begin"/></w:r>
                <w:r><w:instrText xml:space="preserve"> NUMPAGES </w:instrText></w:r>
                <w:r><w:fldChar w:fldCharType="separate"/></w:r>
                <w:r><w:t>0</w:t></w:r>
                <w:r><w:fldChar w:fldCharType="end"/></w:r>
              </w:p>
            </w:ftr>"#
        );
        let filler: String = (1..=350)
            .map(|i| format!("cell{i:03}"))
            .collect::<Vec<_>>()
            .join(" ");
        let doc_xml = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
            <w:document xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}">
              <w:body>
                <w:p>
                  <w:r><w:fldChar w:fldCharType="begin"/></w:r>
                  <w:r><w:instrText xml:space="preserve"> HYPERLINK "https://example.org/docs" </w:instrText></w:r>
                  <w:r><w:fldChar w:fldCharType="separate"/></w:r>
                  <w:r><w:t>ComplexOk</w:t></w:r>
                  <w:r><w:fldChar w:fldCharType="end"/></w:r>
                  <w:r><w:t xml:space="preserve"> </w:t></w:r>
                  <w:r><w:fldChar w:fldCharType="begin"/></w:r>
                  <w:r><w:instrText xml:space="preserve"> HYPERLINK "javascript:alert(1)" </w:instrText></w:r>
                  <w:r><w:fldChar w:fldCharType="separate"/></w:r>
                  <w:r><w:t>ComplexBad</w:t></w:r>
                  <w:r><w:fldChar w:fldCharType="end"/></w:r>
                  <w:del w:id="1" w:author="a"><w:r><w:delInstrText xml:space="preserve"> HYPERLINK "https://deleted.example" </w:delInstrText><w:delText>DeletedField</w:delText></w:r></w:del>
                </w:p>
                <w:p>
                  <w:r><w:t xml:space="preserve">BodyPage </w:t></w:r>
                  <w:r><w:fldChar w:fldCharType="begin"/></w:r>
                  <w:r><w:instrText xml:space="preserve"> PAGE </w:instrText></w:r>
                  <w:r><w:fldChar w:fldCharType="separate"/></w:r>
                  <w:r><w:t>42</w:t></w:r>
                  <w:r><w:fldChar w:fldCharType="end"/></w:r>
                  <w:r><w:t xml:space="preserve"> {filler}</w:t></w:r>
                </w:p>
                <w:sectPr>
                  <w:footerReference w:type="default" r:id="rId10"/>
                  <w:pgSz w:w="12240" w:h="7200"/>
                  <w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440" w:header="720" w:footer="720" w:gutter="0"/>
                </w:sectPr>
              </w:body>
            </w:document>"#
        );
        let doc_rels_extra =
            format!(r#"<Relationship Id="rId10" Type="{REL_TYPE_FOOTER}" Target="footer1.xml"/>"#);
        let pkg = build_custom_package(
            &doc_xml,
            &styles_xml,
            None,
            &doc_rels_extra,
            &[ExtraPart {
                path: "word/footer1.xml",
                content_type: CONTENT_TYPE_FOOTER,
                bytes: footer_xml.as_bytes(),
            }],
        );
        let measurer =
            ShapedTextMeasurer::new(Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly)));
        let layout = layout_document_full(&pkg, &measurer, None, &LayoutOptions::default())
            .expect("layout complex fields doc");
        let total = layout.pages.len();
        assert!(total >= 2);

        let ctx = ExportContext {
            package: &pkg,
            layout: Some(&layout),
            fonts: None,
        };
        let out = export_document_to_markdown(&ctx, &ExportOptions::default())
            .expect("export complex fields");

        assert!(
            out.markdown
                .contains("[ComplexOk](https://example.org/docs)"),
            "missing safe complex hyperlink in:\n{}",
            out.markdown
        );
        assert!(out.markdown.contains("ComplexBad"));
        assert!(!out.markdown.contains("javascript:"));
        assert!(!out.markdown.contains("DeletedField"));
        assert!(out.markdown.contains("BodyPage 42"));
        assert!(
            out.pages[0]
                .markdown
                .contains("[ComplexOk](https://example.org/docs)")
        );
        assert!(out.pages[0].markdown.contains("BodyPage 1"));
        assert_eq!(
            out.pages[0].footer_markdown.as_deref(),
            Some(format!("Pg 1 of {total}").as_str())
        );
        assert_eq!(
            out.pages[1].footer_markdown.as_deref(),
            Some(format!("Pg 2 of {total}").as_str())
        );
        let field_link_warns = out
            .warnings
            .iter()
            .filter(|w| {
                w.kind == ImportWarningKind::Loss && w.message.contains("HYPERLINK field URL")
            })
            .count();
        assert_eq!(field_link_warns, 1, "warnings: {:?}", out.warnings);
    }

    #[test]
    fn inspect_markdown_save_loss_has_zero_false_positives_on_blank_normal_and_imported_markdown() {
        let blank_pkg = OoxmlPackage::new_blank();
        let blank_insp = inspect_markdown_save_loss(&blank_pkg);
        assert!(!blank_insp.has_unsupported_formatting(), "{blank_insp:?}");

        let normal_pkg = rocx_store::embedded_default_normal_dotx();
        let normal_insp = inspect_markdown_save_loss(&normal_pkg);
        assert!(!normal_insp.has_unsupported_formatting(), "{normal_insp:?}");

        let md = "\
# H1 Heading

## H2 Heading

### H3 Heading

#### H4 Heading

##### H5 Heading

###### H6 Heading

Paragraph with **bold**, *italic*, ~~strike~~, `inline code`, and [link](https://example.org).

> Blockquote with *emphasis* and [^fn1]

---

```rust
fn main() { println!(\"hello\"); }
```

- Bullet item
  1. Nested ordered
  - [x] Done task
  - [ ] Open task

| Left | Center | Right |
| :--- | :---: | ---: |
| a | b | c |

[^fn1]: Footnote body text
";
        let imported = import_markdown_to_package(md.as_bytes(), &ImportOptions::default())
            .expect("import rich markdown");
        let md_insp = inspect_markdown_save_loss(&imported.package);
        assert!(
            !md_insp.has_unsupported_formatting(),
            "freshly imported Markdown must report zero loss categories, got {md_insp:?}"
        );
    }

    #[test]
    fn inspect_markdown_save_loss_detects_all_nine_categories() {
        let base_styles = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style></w:styles>"#
        );
        let custom_styles = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style><w:style w:type="paragraph" w:styleId="FancyPara"><w:name w:val="Fancy Para"/><w:basedOn w:val="Normal"/></w:style><w:style w:type="character" w:styleId="FancyChar"><w:name w:val="Fancy Char"/></w:style><w:style w:type="table" w:styleId="FancyTable"><w:name w:val="Fancy Table"/></w:style></w:styles>"#
        );

        // 1) FontsAndSizes + ColorsAndHighlighting + CharacterFormatting
        let doc_inline = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
            <w:document xmlns:w="{WML_NS}">
              <w:body>
                <w:p><w:r><w:rPr><w:rFonts w:ascii="Georgia"/><w:sz w:val="28"/><w:color w:val="FF0000"/><w:u w:val="single"/><w:vertAlign w:val="superscript"/></w:rPr><w:t>Styled</w:t></w:r></w:p>
                <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
              </w:body>
            </w:document>"#
        );
        let inline_pkg = build_custom_package(&doc_inline, &base_styles, None, "", &[]);
        let inline_cats = inspect_markdown_save_loss(&inline_pkg).categories;
        assert!(inline_cats.contains(&MarkdownLossCategory::FontsAndSizes));
        assert!(inline_cats.contains(&MarkdownLossCategory::ColorsAndHighlighting));
        assert!(inline_cats.contains(&MarkdownLossCategory::CharacterFormatting));
        assert_eq!(inline_cats.len(), 3, "{inline_cats:?}");

        // 2) ParagraphFormatting
        let doc_para = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
            <w:document xmlns:w="{WML_NS}">
              <w:body>
                <w:p><w:pPr><w:jc w:val="center"/><w:ind w:firstLine="720"/><w:spacing w:before="240"/></w:pPr><w:r><w:t>Centered</w:t></w:r></w:p>
                <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
              </w:body>
            </w:document>"#
        );
        let para_pkg = build_custom_package(&doc_para, &base_styles, None, "", &[]);
        assert_eq!(
            inspect_markdown_save_loss(&para_pkg).categories,
            vec![MarkdownLossCategory::ParagraphFormatting]
        );

        // 3) CustomStyles + TableFormatting
        let doc_table = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
            <w:document xmlns:w="{WML_NS}">
              <w:body>
                <w:p><w:pPr><w:pStyle w:val="FancyPara"/></w:pPr><w:r><w:t>Custom</w:t></w:r></w:p>
                <w:tbl>
                  <w:tblPr><w:tblStyle w:val="FancyTable"/><w:tblBorders><w:top w:val="double" w:sz="12" w:color="112233"/></w:tblBorders></w:tblPr>
                  <w:tr><w:tc><w:tcPr><w:gridSpan w:val="2"/><w:vAlign w:val="center"/><w:shd w:val="clear" w:fill="DDEBF7"/></w:tcPr><w:p><w:r><w:t>Cell</w:t></w:r></w:p></w:tc></w:tr>
                </w:tbl>
                <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
              </w:body>
            </w:document>"#
        );
        let tbl_pkg = build_custom_package(&doc_table, &custom_styles, None, "", &[]);
        let tbl_cats = inspect_markdown_save_loss(&tbl_pkg).categories;
        assert_eq!(
            tbl_cats,
            vec![
                MarkdownLossCategory::CustomStyles,
                MarkdownLossCategory::TableFormatting,
            ]
        );

        // 4) PageLayoutAndHeaders (landscape + non-default margin + header)
        let doc_page = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
            <w:document xmlns:w="{WML_NS}">
              <w:body>
                <w:p><w:r><w:t>Body</w:t></w:r></w:p>
                <w:sectPr><w:pgSz w:w="15840" w:h="12240" w:orient="landscape"/><w:pgMar w:top="720" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
              </w:body>
            </w:document>"#
        );
        let page_pkg = build_custom_package(&doc_page, &base_styles, None, "", &[]);
        assert_eq!(
            inspect_markdown_save_loss(&page_pkg).categories,
            vec![MarkdownLossCategory::PageLayoutAndHeaders]
        );

        // 5) ReviewAndAnnotations (tracked change + bookmark)
        let doc_rev = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
            <w:document xmlns:w="{WML_NS}">
              <w:body>
                <w:p><w:bookmarkStart w:id="1" w:name="Sec1"/><w:ins w:id="2" w:author="a"><w:r><w:t>Inserted</w:t></w:r></w:ins><w:bookmarkEnd w:id="1"/></w:p>
                <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
              </w:body>
            </w:document>"#
        );
        let rev_pkg = build_custom_package(&doc_rev, &base_styles, None, "", &[]);
        assert_eq!(
            inspect_markdown_save_loss(&rev_pkg).categories,
            vec![MarkdownLossCategory::ReviewAndAnnotations]
        );

        // 6) RichObjects (OMML equation / drawing)
        let doc_rich = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
            <w:document xmlns:w="{WML_NS}" xmlns:m="{OMML_NS}">
              <w:body>
                <w:p><m:oMath><m:r><m:t>x=1</m:t></m:r></m:oMath></w:p>
                <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
              </w:body>
            </w:document>"#
        );
        let rich_pkg = build_custom_package(&doc_rich, &base_styles, None, "", &[]);
        assert_eq!(
            inspect_markdown_save_loss(&rich_pkg).categories,
            vec![MarkdownLossCategory::RichObjects]
        );
    }

    #[test]
    fn markdown_loss_category_identifiers_and_notes_headers_scan() {
        let all = [
            MarkdownLossCategory::FontsAndSizes,
            MarkdownLossCategory::ColorsAndHighlighting,
            MarkdownLossCategory::CharacterFormatting,
            MarkdownLossCategory::ParagraphFormatting,
            MarkdownLossCategory::CustomStyles,
            MarkdownLossCategory::TableFormatting,
            MarkdownLossCategory::PageLayoutAndHeaders,
            MarkdownLossCategory::ReviewAndAnnotations,
            MarkdownLossCategory::RichObjects,
        ];
        let mut keys = std::collections::BTreeSet::new();
        for cat in all {
            assert!(!cat.as_str().is_empty());
            assert!(cat.i18n_key().starts_with("markdownSave.loss."));
            assert!(keys.insert(cat.as_str()));
        }

        let blank_insp = inspect_markdown_save_loss(&OoxmlPackage::new_blank());
        assert!(!blank_insp.has_unsupported_formatting());

        let base_styles = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
            <w:styles xmlns:w="{WML_NS}">
              <w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style>
            </w:styles>"#
        );
        let doc_multi_sect = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
            <w:document xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}">
              <w:body>
                <w:p><w:pPr><w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr></w:pPr><w:r><w:t>S1</w:t></w:r></w:p>
                <w:p><w:del w:id="1" w:author="b"><w:r><w:delText>removed</w:delText></w:r></w:del><w:commentRangeStart w:id="2"/><w:r><w:t>c</w:t></w:r><w:commentRangeEnd w:id="2"/></w:p>
                <w:sectPr><w:headerReference w:type="default" r:id="rIdHdr"/><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
              </w:body>
            </w:document>"#
        );
        let hdr_xml = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:hdr xmlns:w="{WML_NS}"><w:p><w:r><w:t>Hdr Text</w:t></w:r></w:p></w:hdr>"#
        );
        let notes_xml = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:footnotes xmlns:w="{WML_NS}"><w:footnote w:id="1"><w:p><w:r><w:rPr><w:color w:val="FF0000"/></w:rPr><w:t>Red note</w:t></w:r></w:p></w:footnote></w:footnotes>"#
        );
        let rels_extra = format!(
            r#"<Relationship Id="rIdHdr" Type="{REL_TYPE_HEADER}" Target="header1.xml"/><Relationship Id="rIdFn" Type="{REL_TYPE_FOOTNOTES}" Target="footnotes.xml"/>"#
        );
        let pkg = build_custom_package(
            &doc_multi_sect,
            &base_styles,
            None,
            &rels_extra,
            &[
                ExtraPart {
                    path: "word/header1.xml",
                    content_type: CONTENT_TYPE_HEADER,
                    bytes: hdr_xml.as_bytes(),
                },
                ExtraPart {
                    path: "word/footnotes.xml",
                    content_type: CONTENT_TYPE_FOOTNOTES,
                    bytes: notes_xml.as_bytes(),
                },
            ],
        );
        let insp = inspect_markdown_save_loss(&pkg);
        assert!(insp.has_unsupported_formatting());
        assert!(
            insp.categories
                .contains(&MarkdownLossCategory::PageLayoutAndHeaders)
        );
        assert!(
            insp.categories
                .contains(&MarkdownLossCategory::ReviewAndAnnotations)
        );
        assert!(
            insp.categories
                .contains(&MarkdownLossCategory::ColorsAndHighlighting)
        );
    }

    #[test]
    fn export_markdown_covers_blocks_omml_symbols_urls_and_options() {
        let styles_xml = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
            <w:styles xmlns:w="{WML_NS}">
              <w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style>
              <w:style w:type="paragraph" w:styleId="Heading6"><w:name w:val="heading 6"/></w:style>
              <w:style w:type="paragraph" w:styleId="Quote"><w:name w:val="Quote"/></w:style>
              <w:style w:type="paragraph" w:styleId="CodeBlock"><w:name w:val="Code Block"/></w:style>
              <w:style w:type="character" w:styleId="InlineCode"><w:name w:val="Inline Code"/></w:style>
            </w:styles>"#
        );
        let numbering_xml = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
            <w:numbering xmlns:w="{WML_NS}">
              <w:abstractNum w:abstractNumId="1">
                <w:lvl w:ilvl="0"><w:numFmt w:val="bullet"/><w:lvlText w:val="•"/></w:lvl>
                <w:lvl w:ilvl="8"><w:start w:val="5"/><w:numFmt w:val="upperRoman"/><w:lvlText w:val="%9."/></w:lvl>
              </w:abstractNum>
              <w:num w:numId="1"><w:abstractNumId w:val="1"/></w:num>
            </w:numbering>"#
        );
        let doc_xml = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
            <w:document xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}" xmlns:m="{OMML_NS}">
              <w:body>
                <w:p><w:pPr><w:pStyle w:val="Heading6"/></w:pPr><w:r><w:t>Deep Head</w:t></w:r></w:p>
                <w:p><w:pPr><w:outlineLvl w:val="8"/></w:pPr><w:r><w:t>Clamped Head</w:t></w:r></w:p>
                <w:p><w:pPr><w:outlineLvl w:val="9"/></w:pPr><w:r><w:t>Outline9 Body 😀</w:t></w:r></w:p>
                <w:p><w:pPr><w:pStyle w:val="CodeBlock"/></w:pPr><w:r><w:t>let x = `a`;</w:t></w:r></w:p>
                <w:p><w:pPr><w:pStyle w:val="CodeBlock"/></w:pPr><w:r><w:t>let y = 2;</w:t></w:r></w:p>
                <w:p><w:pPr><w:pStyle w:val="Quote"/></w:pPr><w:r><w:t>Quote 1</w:t><w:br/><w:t>Quote 2</w:t></w:r></w:p>
                <w:p><w:pPr><w:pBdr><w:bottom w:val="single" w:sz="6" w:space="1" w:color="auto"/></w:pBdr></w:pPr></w:p>
                <w:p><w:pPr><w:numPr><w:ilvl w:val="0"/><w:numId w:val="1"/></w:numPr></w:pPr><w:r><w:t>☑ Checked</w:t></w:r></w:p>
                <w:p><w:pPr><w:numPr><w:ilvl w:val="0"/><w:numId w:val="1"/></w:numPr></w:pPr><w:r><w:t>☐ Unchecked</w:t></w:r></w:p>
                <w:p><w:pPr><w:numPr><w:ilvl w:val="12"/><w:numId w:val="1"/></w:numPr></w:pPr><w:r><w:t>Clamped List</w:t></w:r></w:p>
                <w:p>
                  <w:r><w:rPr><w:rStyle w:val="InlineCode"/></w:rPr><w:t>`ticks`</w:t></w:r>
                  <w:r><w:t xml:space="preserve"> gap </w:t></w:r>
                  <w:r><w:rPr><w:rFonts w:ascii="Consolas"/></w:rPr><w:t>mono</w:t></w:r>
                  <w:r><w:sym w:font="Symbol" w:char="F0B7"/></w:r>
                  <w:hyperlink r:id="rIdUrl"><w:r><w:t>Link (here)</w:t></w:r></w:hyperlink>
                </w:p>
                <w:p><m:oMath>
                  <m:f><m:num><m:r><m:t>a</m:t></m:r></m:num><m:den><m:r><m:t>b</m:t></m:r></m:den></m:f>
                  <m:sSup><m:e><m:r><m:t>x</m:t></m:r></m:e><m:sup><m:r><m:t>2</m:t></m:r></m:sup></m:sSup>
                  <m:sSub><m:e><m:r><m:t>y</m:t></m:r></m:e><m:sub><m:r><m:t>0</m:t></m:r></m:sub></m:sSub>
                  <m:sSubSup><m:e><m:r><m:t>z</m:t></m:r></m:e><m:sub><m:r><m:t>i</m:t></m:r></m:sub><m:sup><m:r><m:t>n</m:t></m:r></m:sup></m:sSubSup>
                  <m:rad><m:e><m:r><m:t>9</m:t></m:r></m:e></m:rad>
                </m:oMath></w:p>
                <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
              </w:body>
            </w:document>"#
        );
        let rels_extra = format!(
            r#"<Relationship Id="rIdUrl" Type="{REL_TYPE_HYPERLINK}" Target="https://example.org/a (b)" TargetMode="External"/>"#
        );
        let pkg = build_custom_package(
            &doc_xml,
            &styles_xml,
            Some(&numbering_xml),
            &rels_extra,
            &[],
        );
        let ctx = ExportContext {
            package: &pkg,
            layout: None,
            fonts: None,
        };
        let opts = ExportOptions {
            markdown: MarkdownExportOptions {
                include_pages: false,
                include_headers_footers: false,
                extract_media: false,
                media_dir_prefix: "../bad\\prefix".to_owned(),
                embed_media_as_data_uri: false,
                include_footnotes: false,
                escape_markdown: false,
            },
            ..ExportOptions::default()
        };
        let exporter = MarkdownExporter;
        assert_eq!(exporter.format(), FormatId::Markdown);
        assert!(exporter.is_lossy());
        let artifact = exporter.export(&ctx, &opts).expect("export artifact");
        let md = String::from_utf8(artifact.bytes).expect("utf8");
        assert!(md.contains("###### Deep Head"));
        assert!(md.contains("###### Clamped Head"));
        assert!(md.contains("Outline9 Body 😀"));
        assert!(md.contains("```\nlet x = `a`;\nlet y = 2;\n```"));
        assert!(md.contains("> Quote 1  \n> Quote 2") || md.contains("> Quote 1"));
        assert!(md.contains("---"));
        assert!(md.contains("- [x] Checked"));
        assert!(md.contains("- [ ] Unchecked"));
        assert!(md.contains("5. Clamped List"));
        assert!(md.contains("`` `ticks` ``"));
        assert!(md.contains("[Link (here)](https://example.org/a%20%28b%29)"));
        assert!(md.contains("a/b") && md.contains("x^2") && md.contains("sqrt(9)"));
    }

    #[test]
    fn export_markdown_handles_merged_wide_tables_missing_images_and_cancel() {
        let styles_xml = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
            <w:styles xmlns:w="{WML_NS}">
              <w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style>
            </w:styles>"#
        );
        let mut wide_cells = String::new();
        for c in 0..66 {
            let align = match c {
                0 => r#"<w:pPr><w:jc w:val="left"/></w:pPr>"#,
                1 => r#"<w:pPr><w:jc w:val="center"/></w:pPr>"#,
                2 => r#"<w:pPr><w:jc w:val="right"/></w:pPr>"#,
                _ => "",
            };
            let span = if c == 0 {
                r#"<w:tcPr><w:gridSpan w:val="2"/><w:vMerge w:val="restart"/></w:tcPr>"#
            } else {
                ""
            };
            let _ = write!(
                wide_cells,
                "<w:tc>{span}<w:p>{align}<w:r><w:t>C{c}|x</w:t></w:r></w:p></w:tc>"
            );
        }
        let doc_xml = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
            <w:document xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}" xmlns:a="{DRAWINGML_NS}" xmlns:wp="{WP_NS}" xmlns:wps="{WPS_NS}">
              <w:body>
                <w:tbl>
                  <w:tr>{wide_cells}</w:tr>
                  <w:tr><w:trPr><w:del/></w:trPr><w:tc><w:p><w:r><w:t>DeletedRow</w:t></w:r></w:p></w:tc></w:tr>
                </w:tbl>
                <w:p>
                  <w:r><w:drawing><wp:inline><wp:docPr id="1" name="BadImg" descr="MissingPic"/><a:graphic><a:graphicData><a:blip r:embed="rIdMissing"/></a:graphicData></a:graphic></wp:inline></w:drawing></w:r>
                  <w:r><w:drawing><wp:inline><wp:docPr id="2" name="ExtImg" descr="LinkedPic"/><a:graphic><a:graphicData><a:blip r:link="rIdExternal"/></a:graphicData></a:graphic></wp:inline></w:drawing></w:r>
                  <w:r><w:drawing><wp:inline><wp:docPr id="3" name="TxtBox"/><wps:txbx><w:txbxContent><w:p><w:r><w:t>BoxText</w:t></w:r></w:p></w:txbxContent></wps:txbx></wp:inline></w:drawing></w:r>
                </w:p>
                <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
              </w:body>
            </w:document>"#
        );
        let rels_extra = format!(
            r#"<Relationship Id="rIdExternal" Type="{REL_TYPE_IMAGE}" Target="https://example.org/img.png" TargetMode="External"/>"#
        );
        let pkg = build_custom_package(&doc_xml, &styles_xml, None, &rels_extra, &[]);
        let ctx = ExportContext {
            package: &pkg,
            layout: None,
            fonts: None,
        };
        let out = export_document_to_markdown(&ctx, &ExportOptions::default()).expect("export");
        assert!(out.markdown.contains("C0\\|x"));
        assert!(!out.markdown.contains("DeletedRow"));
        assert!(out.markdown.contains("MissingPic"));
        assert!(out.markdown.contains("LinkedPic"));
        assert!(out.markdown.contains("BoxText"));
        assert!(
            out.warnings
                .iter()
                .any(|w| w.kind == ImportWarningKind::Loss)
        );

        let cancel = CancellationToken::new();
        cancel.cancel();
        let cancelled_opts = ExportOptions {
            cancel,
            ..ExportOptions::default()
        };
        assert!(matches!(
            export_document_to_markdown(&ctx, &cancelled_opts),
            Err(IoError::Cancelled)
        ));
    }

    #[test]
    fn exports_layout_pages_with_tables_nested_tables_omml_and_notes_with_headers() {
        let styles_xml = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
            <w:styles xmlns:w="{WML_NS}">
              <w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style>
            </w:styles>"#
        );
        let doc_xml = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
            <w:document xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}" xmlns:m="{OMML_NS}">
              <w:body>
                <w:p><w:r><w:t>Body text</w:t><w:footnoteReference w:id="1"/><w:endnoteReference w:id="1"/></w:r></w:p>
                <w:tbl>
                  <w:tblGrid><w:gridCol w:w="4000"/><w:gridCol w:w="4000"/></w:tblGrid>
                  <w:tr>
                    <w:tc><w:p><w:r><w:t>Left</w:t></w:r><m:oMath><m:r><m:t>y=2</m:t></m:r></m:oMath></w:p></w:tc>
                    <w:tc>
                      <w:tbl><w:tblGrid><w:gridCol w:w="2000"/></w:tblGrid><w:tr><w:tc><w:p><w:r><w:t>InnerCell</w:t></w:r></w:p></w:tc></w:tr></w:tbl>
                    </w:tc>
                  </w:tr>
                </w:tbl>
                <w:sectPr>
                  <w:headerReference w:type="default" r:id="rIdHdr"/>
                  <w:footerReference w:type="default" r:id="rIdFtr"/>
                  <w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/>
                </w:sectPr>
              </w:body>
            </w:document>"#
        );
        let hdr_xml = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:hdr xmlns:w="{WML_NS}"><w:p><w:r><w:t>PageHdr</w:t></w:r></w:p></w:hdr>"#
        );
        let ftr_xml = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:ftr xmlns:w="{WML_NS}"><w:p><w:r><w:t>PageFtr</w:t></w:r></w:p></w:ftr>"#
        );
        let fn_xml = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:footnotes xmlns:w="{WML_NS}"><w:footnote w:id="1"><w:p><w:r><w:t>FootNote1</w:t></w:r></w:p></w:footnote></w:footnotes>"#
        );
        let en_xml = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:endnotes xmlns:w="{WML_NS}"><w:endnote w:id="1"><w:p><w:r><w:t>EndNote1</w:t></w:r></w:p></w:endnote></w:endnotes>"#
        );
        let rels_extra = format!(
            r#"<Relationship Id="rIdHdr" Type="{REL_TYPE_HEADER}" Target="header1.xml"/>
               <Relationship Id="rIdFtr" Type="{REL_TYPE_FOOTER}" Target="footer1.xml"/>
               <Relationship Id="rIdFn" Type="{REL_TYPE_FOOTNOTES}" Target="footnotes.xml"/>
               <Relationship Id="rIdEn" Type="{REL_TYPE_ENDNOTES}" Target="endnotes.xml"/>"#
        );
        let pkg = build_custom_package(
            &doc_xml,
            &styles_xml,
            None,
            &rels_extra,
            &[
                ExtraPart {
                    path: "word/header1.xml",
                    content_type: CONTENT_TYPE_HEADER,
                    bytes: hdr_xml.as_bytes(),
                },
                ExtraPart {
                    path: "word/footer1.xml",
                    content_type: CONTENT_TYPE_FOOTER,
                    bytes: ftr_xml.as_bytes(),
                },
                ExtraPart {
                    path: "word/footnotes.xml",
                    content_type: CONTENT_TYPE_FOOTNOTES,
                    bytes: fn_xml.as_bytes(),
                },
                ExtraPart {
                    path: "word/endnotes.xml",
                    content_type: CONTENT_TYPE_ENDNOTES,
                    bytes: en_xml.as_bytes(),
                },
            ],
        );
        let fonts = Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly));
        let measurer = ShapedTextMeasurer::new(Arc::clone(&fonts));
        let layout =
            layout_document_full(&pkg, &measurer, None, &LayoutOptions::default()).unwrap();
        let ctx = ExportContext {
            package: &pkg,
            layout: Some(&layout),
            fonts: Some(&fonts),
        };
        let out = export_document_to_markdown(&ctx, &ExportOptions::default()).expect("md layout");
        assert!(!out.pages.is_empty());
        assert_eq!(out.pages[0].header_markdown.as_deref(), Some("PageHdr"));
        assert_eq!(out.pages[0].footer_markdown.as_deref(), Some("PageFtr"));
        assert!(out.pages[0].markdown.contains("InnerCell"));
        assert!(out.pages[0].markdown.contains("FootNote1"));
        assert!(out.pages[0].markdown.contains("EndNote1"));
    }
}
