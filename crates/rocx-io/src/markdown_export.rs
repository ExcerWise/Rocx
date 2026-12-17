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

mod walk_element;

mod inspect;
pub use self::inspect::inspect_markdown_save_loss;
use self::inspect::{has_meaningful_fill, inspect_block_children};

mod classify_media_type;
use self::classify_media_type::{
    apply_ooxml_props_to_run, apply_rpr_element_to_run, attach_hyperlink_to_atom, build_data_uri,
    classify_media_type, collect_plain_text_from_atoms, compute_sha256_hex, decode_symbol_char,
    find_sdt_content, has_visible_bottom_border, heading_level_from_style_label,
    index_note_descendants, inspect_table_pr, inspect_table_row, is_code_block_style_name,
    is_inline_code_style_name, is_mono_font, is_omml_elem, is_quote_style_name,
    is_skipped_in_final, is_skipped_revision_or_marker, parse_dynamic_page_field,
    parse_first_field_arg, parse_lvl_def, parse_num_pr_element, push_text_segment,
    render_inline_atoms, resolve_heading_level, resolve_paragraph_num_pr, sanitize_anchor_fragment,
    sanitize_media_prefix, slice_atoms_by_utf16, strip_ascii_prefix_ignore_case,
};

mod styled_paragraph;
use self::styled_paragraph::{
    coalesce_segments, emit_segments, emit_styled_paragraph, extract_omml_linear_text,
    render_drawing_element, walk_logical_block_container, wrap_inline_code_for_mode,
};

mod cell_block_parts;
use self::cell_block_parts::{
    append_note_definitions, collect_fragment_equation_ids,
    collect_paragraphs_with_equation_spacers, format_footnote_definition, format_gfm_pipe_table,
    format_task_prefix, index_part_nodes, paragraph_fragment_bounds, render_header_footer_list,
    render_layout_blocks, render_layout_paragraph, render_logical_table,
};

mod layout_cell;
use self::layout_cell::{
    append_page_placed_notes, attr_any_ns, find_descendant_local, find_descendant_wml,
    find_related_or_fallback_part, find_wml_child, find_wml_val, is_skipped_block,
    is_transparent_block_wrapper, render_layout_table,
};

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

mod style_catalog;
use self::style_catalog::{ParagraphStyleMeta, StyleCatalog};

mod numbering;
use self::numbering::{ListCounters, ListFormat, ListMarker, NumLevelDef, NumberingCatalog};

mod media_registry;
use self::media_registry::{MediaRegistry, NoteEntry};

mod notes;
use self::notes::{NoteCatalog, NoteTracker};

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

struct ParagraphEmitInput<'a, 'b> {
    part_id: &'a PartId,
    meta: &'a ParagraphStyleMeta,
    atoms: &'a [InlineAtom<'a>],
    is_first_fragment: bool,
    page_fields: Option<PageFieldValues<'a>>,
    page_note_refs: Option<&'b mut Vec<(bool, i32)>>,
}

// ---------------------------------------------------------------------------
// Tables & Nested Table Linearization
// ---------------------------------------------------------------------------

struct RenderedCell {
    text: String,
    grid_span: usize,
    alignment: TableColAlign,
}

struct CellBlockWalkState<'a> {
    part_id: &'a PartId,
    table_depth: usize,
    alignment: &'a mut TableColAlign,
    out: &'a mut Vec<String>,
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

    fn get_with_scope(
        &self,
        part_id: &PartId,
        node_id: NodeId,
    ) -> Option<(&'a OoxmlElement, &MceScope)> {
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

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests;
