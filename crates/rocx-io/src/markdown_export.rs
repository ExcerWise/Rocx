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
