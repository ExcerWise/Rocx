//! CommonMark / GitHub Flavored Markdown importer via `pulldown-cmark 0.13.6`.

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use pulldown_cmark::{Alignment, Event, HeadingLevel, Options, Parser, Tag, TagEnd};
use rocx_contracts::{
    EngineError, ImportWarning, ImportWarningKind, ResourceLimits, sanitize_hyperlink_url,
};
use rocx_layout::MAX_IMAGE_BYTES;
use rocx_paint_ir::images::decode_raster_image;
use rocx_store::{
    CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_FOOTNOTES, CONTENT_TYPE_NUMBERING, CONTENT_TYPE_RELS,
    CONTENT_TYPE_SETTINGS, CONTENT_TYPE_STYLES, DRAWINGML_NS, OPC_CONTENT_TYPES_NS, OPC_RELS_NS,
    OoxmlPackage, PIC_NS, REL_TYPE_FOOTNOTES, REL_TYPE_HYPERLINK, REL_TYPE_IMAGE,
    REL_TYPE_NUMBERING, REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_SETTINGS, REL_TYPE_STYLES, RELS_NS,
    StoreError, WML_NS, WP_NS, WarningCollector, escape_xml, escape_xml_attr, is_valid_xml_text,
    write_zip_deterministic,
};

use crate::limits::MAX_MARKDOWN_BYTES;
use crate::{DocumentImporter, FormatId, ImportOptions, ImportResult, IoError};

const EMU_PER_PX_96DPI: i64 = 9_525;
const MAX_INLINE_WIDTH_EMU: i64 = 5_943_600;
const MAX_INLINE_HEIGHT_EMU: i64 = 8_229_600;
const TABLE_TOTAL_WIDTH_TWIPS: i32 = 9_360;
const MIN_TABLE_COL_TWIPS: i32 = 240;
const MAX_TABLE_COLS: usize = 63;
const MAX_WORD_LIST_LEVEL: u8 = 8;
const MAX_LIST_START_VALUE: u64 = 999_999;

/// Importer converting UTF-8 CommonMark/GFM Markdown into a canonical OOXML package.
#[derive(Debug, Clone, Copy, Default)]
pub struct MarkdownImporter;

impl DocumentImporter for MarkdownImporter {
    fn format(&self) -> FormatId {
        FormatId::Markdown
    }

    fn is_lossy(&self) -> bool {
        true
    }

    fn import(&self, bytes: &[u8], opts: &ImportOptions) -> Result<ImportResult, IoError> {
        import_markdown_to_package(bytes, opts)
    }
}

/// Decodes UTF-8 Markdown `bytes` into a validated canonical [`ImportResult`].
///
/// # Errors
///
/// Returns [`IoError::Cancelled`] on cancellation, [`IoError::LimitExceeded`] when any
/// resource budget is exceeded, [`IoError::Markdown`] on invalid UTF-8, or [`IoError::Store`]
/// if package validation fails.
pub fn import_markdown_to_package(
    bytes: &[u8],
    opts: &ImportOptions,
) -> Result<ImportResult, IoError> {
    opts.cancel.check()?;
    let text = preflight_markdown_input(bytes, &opts.limits)?;

    let md_options = Options::ENABLE_TABLES
        | Options::ENABLE_STRIKETHROUGH
        | Options::ENABLE_TASKLISTS
        | Options::ENABLE_FOOTNOTES;

    let mut state = MdBuildState::new(opts);
    for event in Parser::new_ext(text, md_options) {
        opts.cancel.check()?;
        state.handle_event(event)?;
    }

    state.finalize()?;
    opts.cancel.check()?;

    let zip_bytes = state.build_zip_bytes()?;
    opts.cancel.check()?;

    let (package, pkg_warnings) = match OoxmlPackage::from_bytes(&zip_bytes, &opts.limits) {
        Ok(ok) => ok,
        Err(StoreError::Contract(EngineError::ResourceLimitExceeded(msg))) => {
            return Err(IoError::LimitExceeded(msg));
        }
        Err(err) => return Err(IoError::Store(err)),
    };

    for warning in pkg_warnings {
        state.warnings.push(warning);
    }
    opts.cancel.check()?;

    Ok(ImportResult {
        package,
        format: FormatId::Markdown,
        warnings: state.warnings.into_warnings(),
        lossy_source: true,
    })
}

fn preflight_markdown_input<'a>(
    bytes: &'a [u8],
    limits: &ResourceLimits,
) -> Result<&'a str, IoError> {
    if bytes.len() > MAX_MARKDOWN_BYTES {
        return Err(IoError::LimitExceeded(format!(
            "markdown input size {} bytes exceeds MAX_MARKDOWN_BYTES {MAX_MARKDOWN_BYTES}",
            bytes.len()
        )));
    }

    let text = std::str::from_utf8(bytes)
        .map_err(|err| IoError::Markdown(format!("invalid UTF-8 Markdown input: {err}")))?;

    let char_count = text.chars().count();
    if char_count > limits.max_text_chars {
        return Err(IoError::LimitExceeded(format!(
            "markdown text length {char_count} chars exceeds max_text_chars {}",
            limits.max_text_chars
        )));
    }

    Ok(text)
}

#[derive(Debug, Clone, Copy, Default)]
struct InlineFlags {
    bold: u32,
    italic: u32,
    strike: u32,
}

#[derive(Debug, Clone)]
struct ListLevel {
    num_id: u32,
    level: u8,
    item_needs_marker: bool,
}

#[derive(Debug, Clone)]
struct NumListDef {
    num_id: u32,
    abstract_num_id: u32,
    start: Option<(u8, u64)>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct RunStyleKey {
    bold: bool,
    italic: bool,
    strike: bool,
    is_code: bool,
    in_link: bool,
}

impl RunStyleKey {
    fn from_state(flags: InlineFlags, is_code: bool, in_link: bool) -> Self {
        Self {
            bold: flags.bold > 0,
            italic: flags.italic > 0,
            strike: flags.strike > 0,
            is_code,
            in_link,
        }
    }
}

#[derive(Debug, Clone)]
struct PendingTextRun {
    style: RunStyleKey,
    text: String,
}

/// Coalesces adjacent text runs sharing identical `<w:rPr>` properties within a run container.
#[derive(Debug, Clone, Default)]
struct RunBuffer {
    runs_xml: String,
    pending: Option<PendingTextRun>,
}

impl RunBuffer {
    fn push_text(&mut self, style: RunStyleKey, text: &str) -> Result<(), IoError> {
        if text.is_empty() {
            return Ok(());
        }
        if let Some(pending) = self.pending.as_mut()
            && pending.style == style
        {
            pending.text.push_str(text);
            return Ok(());
        }
        self.flush_pending()?;
        self.pending = Some(PendingTextRun {
            style,
            text: text.to_owned(),
        });
        Ok(())
    }

    fn push_xml(&mut self, xml: &str) -> Result<(), IoError> {
        self.flush_pending()?;
        self.runs_xml.push_str(xml);
        Ok(())
    }

    fn flush_pending(&mut self) -> Result<(), IoError> {
        let Some(pending) = self.pending.take() else {
            return Ok(());
        };
        let escaped = escape_xml(&pending.text)?;
        let rpr = build_run_properties_xml(pending.style);
        let space_attr = if needs_xml_space_preserve(&pending.text) {
            r#" xml:space="preserve""#
        } else {
            ""
        };
        let _ = write!(
            self.runs_xml,
            "<w:r>{rpr}<w:t{space_attr}>{escaped}</w:t></w:r>"
        );
        Ok(())
    }

    fn is_empty(&self) -> bool {
        self.runs_xml.is_empty() && self.pending.is_none()
    }

    fn into_runs_xml(mut self) -> Result<String, IoError> {
        self.flush_pending()?;
        Ok(self.runs_xml)
    }
}

#[derive(Debug, Clone)]
struct ActiveLink {
    rel_id: String,
    tooltip: Option<String>,
    runs: RunBuffer,
}

#[derive(Debug, Clone)]
struct ActiveImage {
    dest_url: String,
    title: String,
    alt_text: String,
    nested_depth: usize,
}

#[derive(Debug, Clone)]
struct ActiveParagraph {
    heading_level: Option<u8>,
    blockquote_depth: u32,
    num_pr: Option<(u32, u8)>,
    list_indent_level: Option<u8>,
    table_align: Option<Alignment>,
    prepend_footnote_ref: bool,
    runs: RunBuffer,
    link_stack: Vec<Option<ActiveLink>>,
}

#[derive(Debug, Clone)]
struct MdTableRow {
    is_header: bool,
    cells: Vec<String>,
}

#[derive(Debug, Clone)]
struct MdTableState {
    alignments: Vec<Alignment>,
    rows: Vec<MdTableRow>,
    current_row: Option<MdTableRow>,
    in_cell: bool,
    current_cell_col: usize,
    current_cell_xml: String,
}

#[derive(Debug, Clone)]
struct ActiveFootnote {
    note_id: i32,
    xml: String,
    needs_ref_mark: bool,
}

#[derive(Debug, Clone)]
struct EmbeddedMedia {
    part_name: String,
    bytes: Vec<u8>,
}

#[derive(Debug, Clone)]
struct StoryRel {
    id: String,
    rel_type: &'static str,
    target: String,
    external: bool,
}

#[derive(Debug, Clone)]
struct StoryRels {
    next_id: u32,
    rels: Vec<StoryRel>,
}

impl StoryRels {
    fn new(first_dynamic_id: u32) -> Self {
        Self {
            next_id: first_dynamic_id,
            rels: Vec::new(),
        }
    }

    fn alloc_rel(&mut self, rel_type: &'static str, target: String, external: bool) -> String {
        let id = format!("rId{}", self.next_id);
        self.next_id = self.next_id.saturating_add(1);
        self.rels.push(StoryRel {
            id: id.clone(),
            rel_type,
            target,
            external,
        });
        id
    }
}

struct MdBuildState<'a> {
    limits: &'a ResourceLimits,
    warnings: WarningCollector,
    body_xml: String,
    body_rels: StoryRels,
    footnote_rels: StoryRels,
    media: Vec<EmbeddedMedia>,
    media_extensions: BTreeMap<String, &'static str>,
    total_media_bytes: usize,
    next_doc_pr_id: u32,
    elements: usize,
    list_items: usize,
    table_cells: usize,
    emitted_chars: usize,
    blockquote_depth: u32,
    list_stack: Vec<ListLevel>,
    num_defs: Vec<NumListDef>,
    next_num_id: u32,
    inline: InlineFlags,
    in_code_block: bool,
    code_block_buf: String,
    in_html_block: bool,
    html_block_buf: String,
    active_para: Option<ActiveParagraph>,
    active_image: Option<ActiveImage>,
    table_stack: Vec<MdTableState>,
    footnote_ids: BTreeMap<String, i32>,
    next_footnote_id: i32,
    footnotes: BTreeMap<i32, String>,
    active_footnote: Option<ActiveFootnote>,
    ignored_footnote_depth: u32,
}

impl<'a> MdBuildState<'a> {
    fn new(opts: &'a ImportOptions) -> Self {
        // rId1=styles, rId2=settings, rId3=numbering, optional rId4=footnotes
        Self {
            limits: &opts.limits,
            warnings: WarningCollector::new(opts.limits.max_warnings),
            body_xml: String::new(),
            body_rels: StoryRels::new(5),
            footnote_rels: StoryRels::new(1),
            media: Vec::new(),
            media_extensions: BTreeMap::new(),
            total_media_bytes: 0,
            next_doc_pr_id: 1,
            elements: 0,
            list_items: 0,
            table_cells: 0,
            emitted_chars: 0,
            blockquote_depth: 0,
            list_stack: Vec::new(),
            num_defs: Vec::new(),
            next_num_id: 3,
            inline: InlineFlags::default(),
            in_code_block: false,
            code_block_buf: String::new(),
            in_html_block: false,
            html_block_buf: String::new(),
            active_para: None,
            active_image: None,
            table_stack: Vec::new(),
            footnote_ids: BTreeMap::new(),
            next_footnote_id: 1,
            footnotes: BTreeMap::new(),
            active_footnote: None,
            ignored_footnote_depth: 0,
        }
    }

    fn count_element(&mut self) -> Result<(), IoError> {
        self.elements = self.elements.saturating_add(1);
        if self.elements > self.limits.max_markdown_elements {
            return Err(IoError::LimitExceeded(format!(
                "markdown elements {} exceeded max_markdown_elements {}",
                self.elements, self.limits.max_markdown_elements
            )));
        }
        Ok(())
    }

    fn count_chars(&mut self, s: &str) -> Result<(), IoError> {
        self.emitted_chars = self.emitted_chars.saturating_add(s.chars().count());
        if self.emitted_chars > self.limits.max_text_chars {
            return Err(IoError::LimitExceeded(format!(
                "emitted markdown chars {} exceeded max_text_chars {}",
                self.emitted_chars, self.limits.max_text_chars
            )));
        }
        Ok(())
    }

    fn active_part_name(&self) -> &'static str {
        if self.active_footnote.is_some() {
            "word/footnotes.xml"
        } else {
            "word/document.xml"
        }
    }

    fn push_loss_warning(&mut self, message: impl Into<String>) {
        let part = self.active_part_name().to_owned();
        self.warnings.push(ImportWarning {
            kind: ImportWarningKind::Loss,
            part: Some(part),
            message: message.into(),
        });
    }

    fn push_repair_warning(&mut self, message: impl Into<String>) {
        let part = self.active_part_name().to_owned();
        self.warnings.push(ImportWarning {
            kind: ImportWarningKind::Repair,
            part: Some(part),
            message: message.into(),
        });
    }

    fn sanitize_text<'s>(&mut self, raw: &'s str) -> Cow<'s, str> {
        let (clean, repaired) = sanitize_xml_10_text(raw);
        if repaired {
            self.push_repair_warning("replaced invalid XML 1.0 control characters in text");
        }
        clean
    }

    fn handle_event(&mut self, event: Event<'_>) -> Result<(), IoError> {
        match event {
            Event::Start(tag) => {
                self.count_element()?;
                self.handle_start(tag)
            }
            Event::End(tag_end) => self.handle_end(tag_end),
            Event::Text(text) => self.handle_text(&text),
            Event::Code(code) => {
                self.count_element()?;
                self.handle_inline_code(&code)
            }
            Event::SoftBreak => self.handle_soft_break(),
            Event::HardBreak => {
                self.count_element()?;
                self.handle_hard_break()
            }
            Event::Rule => {
                self.count_element()?;
                self.handle_rule()
            }
            Event::TaskListMarker(checked) => {
                self.count_element()?;
                self.handle_task_marker(checked)
            }
            Event::FootnoteReference(label) => {
                self.count_element()?;
                self.handle_footnote_reference(&label)
            }
            Event::Html(html) => {
                self.count_element()?;
                if self.in_html_block {
                    self.html_block_buf.push_str(&html);
                    Ok(())
                } else {
                    self.handle_raw_html(&html)
                }
            }
            Event::InlineHtml(html) => {
                self.count_element()?;
                self.handle_raw_html(&html)
            }
            Event::InlineMath(math) | Event::DisplayMath(math) => {
                self.count_element()?;
                self.handle_math(&math)
            }
        }
    }

    fn handle_start(&mut self, tag: Tag<'_>) -> Result<(), IoError> {
        if let Some(img) = self.active_image.as_mut() {
            if matches!(tag, Tag::Image { .. }) {
                img.nested_depth = img.nested_depth.saturating_add(1);
            }
            return Ok(());
        }
        match tag {
            Tag::Paragraph => self.open_paragraph(None)?,
            Tag::Heading { level, .. } => {
                self.open_paragraph(Some(heading_level_num(level)))?;
            }
            Tag::BlockQuote(_) => {
                self.flush_open_paragraph()?;
                self.blockquote_depth = self.blockquote_depth.saturating_add(1);
            }
            Tag::CodeBlock(_) => {
                self.flush_open_paragraph()?;
                self.in_code_block = true;
                self.code_block_buf.clear();
            }
            Tag::List(start) => self.start_list(start)?,
            Tag::Item => self.start_list_item()?,
            Tag::FootnoteDefinition(label) => self.start_footnote_definition(&label)?,
            Tag::Table(alignments) => self.start_table(alignments)?,
            Tag::TableHead => self.start_table_row(true),
            Tag::TableRow => self.start_table_row(false),
            Tag::TableCell => self.start_table_cell()?,
            Tag::Strong => self.inline.bold = self.inline.bold.saturating_add(1),
            Tag::Emphasis => self.inline.italic = self.inline.italic.saturating_add(1),
            Tag::Strikethrough => self.inline.strike = self.inline.strike.saturating_add(1),
            Tag::Link {
                dest_url, title, ..
            } => self.start_link(&dest_url, &title)?,
            Tag::Image {
                dest_url, title, ..
            } => self.start_image(&dest_url, &title),
            Tag::HtmlBlock => {
                self.flush_open_paragraph()?;
                self.in_html_block = true;
                self.html_block_buf.clear();
            }
            Tag::MetadataBlock(_)
            | Tag::Superscript
            | Tag::Subscript
            | Tag::DefinitionList
            | Tag::DefinitionListTitle
            | Tag::DefinitionListDefinition => {}
        }
        Ok(())
    }

    fn handle_end(&mut self, tag_end: TagEnd) -> Result<(), IoError> {
        if let Some(mut img) = self.active_image.take() {
            if matches!(tag_end, TagEnd::Image) {
                if img.nested_depth == 0 {
                    return self.finish_image(img);
                }
                img.nested_depth = img.nested_depth.saturating_sub(1);
            }
            self.active_image = Some(img);
            return Ok(());
        }
        match tag_end {
            TagEnd::Paragraph | TagEnd::Heading(_) => self.flush_open_paragraph()?,
            TagEnd::BlockQuote(_) => {
                self.flush_open_paragraph()?;
                self.blockquote_depth = self.blockquote_depth.saturating_sub(1);
            }
            TagEnd::CodeBlock => self.finish_code_block()?,
            TagEnd::List(_) => {
                self.flush_open_paragraph()?;
                self.list_stack.pop();
            }
            TagEnd::Item => self.finish_list_item()?,
            TagEnd::FootnoteDefinition => self.finish_footnote_definition()?,
            TagEnd::Table => self.finish_table()?,
            TagEnd::TableHead | TagEnd::TableRow => self.finish_table_row(),
            TagEnd::TableCell => self.finish_table_cell()?,
            TagEnd::Strong => self.inline.bold = self.inline.bold.saturating_sub(1),
            TagEnd::Emphasis => self.inline.italic = self.inline.italic.saturating_sub(1),
            TagEnd::Strikethrough => self.inline.strike = self.inline.strike.saturating_sub(1),
            TagEnd::Link => self.finish_link()?,
            TagEnd::HtmlBlock => self.finish_html_block()?,
            TagEnd::Image
            | TagEnd::MetadataBlock(_)
            | TagEnd::Superscript
            | TagEnd::Subscript
            | TagEnd::DefinitionList
            | TagEnd::DefinitionListTitle
            | TagEnd::DefinitionListDefinition => {}
        }
        Ok(())
    }

    fn start_list(&mut self, start: Option<u64>) -> Result<(), IoError> {
        self.flush_open_paragraph()?;
        let level = u8::try_from(self.list_stack.len())
            .unwrap_or(MAX_WORD_LIST_LEVEL)
            .min(MAX_WORD_LIST_LEVEL);
        let num_id = self.next_num_id;
        self.next_num_id = self.next_num_id.saturating_add(1);

        let (abstract_num_id, start_override) = match start {
            None => (1, None),
            Some(val) => (2, Some((level, val.clamp(1, MAX_LIST_START_VALUE)))),
        };
        self.num_defs.push(NumListDef {
            num_id,
            abstract_num_id,
            start: start_override,
        });
        self.list_stack.push(ListLevel {
            num_id,
            level,
            item_needs_marker: false,
        });
        Ok(())
    }

    fn start_list_item(&mut self) -> Result<(), IoError> {
        self.flush_open_paragraph()?;
        self.list_items = self.list_items.saturating_add(1);
        if self.list_items > self.limits.max_markdown_list_items {
            return Err(IoError::LimitExceeded(format!(
                "markdown list items {} exceeded max_markdown_list_items {}",
                self.list_items, self.limits.max_markdown_list_items
            )));
        }
        if let Some(top) = self.list_stack.last_mut() {
            top.item_needs_marker = true;
        }
        Ok(())
    }

    fn finish_list_item(&mut self) -> Result<(), IoError> {
        self.flush_open_paragraph()?;
        if self
            .list_stack
            .last()
            .is_some_and(|top| top.item_needs_marker)
        {
            self.open_paragraph(None)?;
            self.flush_open_paragraph()?;
        }
        Ok(())
    }

    fn start_footnote_definition(&mut self, label: &str) -> Result<(), IoError> {
        self.flush_open_paragraph()?;
        if self.active_footnote.is_some() {
            self.ignored_footnote_depth = self.ignored_footnote_depth.saturating_add(1);
            self.push_loss_warning("nested footnote definition is unsupported in OOXML");
            return Ok(());
        }
        let note_id = self.get_or_alloc_footnote_id(label);
        self.active_footnote = Some(ActiveFootnote {
            note_id,
            xml: String::new(),
            needs_ref_mark: true,
        });
        Ok(())
    }

    fn finish_footnote_definition(&mut self) -> Result<(), IoError> {
        self.flush_open_paragraph()?;
        if self.ignored_footnote_depth > 0 {
            self.ignored_footnote_depth -= 1;
            return Ok(());
        }
        let Some(mut fn_state) = self.active_footnote.take() else {
            return Ok(());
        };
        if fn_state.needs_ref_mark {
            let ref_para = footnote_ref_only_paragraph();
            if fn_state.xml.is_empty() {
                fn_state.xml = ref_para;
            } else {
                fn_state.xml = format!("{ref_para}{}", fn_state.xml);
            }
        }
        if fn_state.xml.ends_with("</w:tbl>") {
            fn_state.xml.push_str("<w:p/>");
        }
        self.footnotes.insert(fn_state.note_id, fn_state.xml);
        Ok(())
    }

    fn start_table(&mut self, alignments: Vec<Alignment>) -> Result<(), IoError> {
        self.flush_open_paragraph()?;
        if alignments.len() > MAX_TABLE_COLS {
            self.push_loss_warning("table columns clamped to Word maximum of 63");
        }
        let clamped: Vec<Alignment> = alignments.into_iter().take(MAX_TABLE_COLS).collect();
        self.table_stack.push(MdTableState {
            alignments: clamped,
            rows: Vec::new(),
            current_row: None,
            in_cell: false,
            current_cell_col: 0,
            current_cell_xml: String::new(),
        });
        Ok(())
    }

    fn start_table_row(&mut self, is_header: bool) {
        if let Some(tbl) = self.table_stack.last_mut() {
            tbl.current_row = Some(MdTableRow {
                is_header,
                cells: Vec::new(),
            });
        }
    }

    fn finish_table_row(&mut self) {
        if let Some(tbl) = self.table_stack.last_mut()
            && let Some(row) = tbl.current_row.take()
        {
            tbl.rows.push(row);
        }
    }

    fn start_table_cell(&mut self) -> Result<(), IoError> {
        self.table_cells = self.table_cells.saturating_add(1);
        if self.table_cells > self.limits.max_markdown_table_cells {
            return Err(IoError::LimitExceeded(format!(
                "markdown table cells {} exceeded max_markdown_table_cells {}",
                self.table_cells, self.limits.max_markdown_table_cells
            )));
        }
        if let Some(tbl) = self.table_stack.last_mut() {
            let col_idx = tbl.current_row.as_ref().map_or(0, |r| r.cells.len());
            tbl.in_cell = true;
            tbl.current_cell_col = col_idx;
            tbl.current_cell_xml.clear();
        }
        Ok(())
    }

    fn finish_table_cell(&mut self) -> Result<(), IoError> {
        self.flush_open_paragraph()?;
        if let Some(tbl) = self.table_stack.last_mut() {
            tbl.in_cell = false;
            let mut cell_xml = std::mem::take(&mut tbl.current_cell_xml);
            if cell_xml.is_empty() {
                let align = tbl.alignments.get(tbl.current_cell_col).copied();
                cell_xml = empty_aligned_paragraph(align);
            }
            if let Some(row) = tbl.current_row.as_mut()
                && row.cells.len() < MAX_TABLE_COLS
            {
                row.cells.push(cell_xml);
            }
        }
        Ok(())
    }

    fn finish_table(&mut self) -> Result<(), IoError> {
        self.flush_open_paragraph()?;
        let Some(tbl) = self.table_stack.pop() else {
            return Ok(());
        };
        if tbl.rows.is_empty() {
            return Ok(());
        }
        let max_row_cells = tbl.rows.iter().map(|r| r.cells.len()).max().unwrap_or(1);
        let num_cols = tbl
            .alignments
            .len()
            .max(max_row_cells)
            .clamp(1, MAX_TABLE_COLS);
        let col_w = (TABLE_TOTAL_WIDTH_TWIPS / i32::try_from(num_cols).unwrap_or(1))
            .max(MIN_TABLE_COL_TWIPS);
        let total_w = col_w.saturating_mul(i32::try_from(num_cols).unwrap_or(1));

        let mut xml = String::new();
        let _ = write!(
            xml,
            r#"<w:tbl><w:tblPr><w:tblW w:w="{total_w}" w:type="dxa"/><w:tblBorders><w:top w:val="single" w:sz="4" w:space="0" w:color="CCCCCC"/><w:left w:val="single" w:sz="4" w:space="0" w:color="CCCCCC"/><w:bottom w:val="single" w:sz="4" w:space="0" w:color="CCCCCC"/><w:right w:val="single" w:sz="4" w:space="0" w:color="CCCCCC"/><w:insideH w:val="single" w:sz="4" w:space="0" w:color="CCCCCC"/><w:insideV w:val="single" w:sz="4" w:space="0" w:color="CCCCCC"/></w:tblBorders><w:tblLook w:val="04A0" w:firstRow="1" w:lastRow="0" w:firstColumn="1" w:lastColumn="0" w:noHBand="0" w:noVBand="1"/></w:tblPr><w:tblGrid>"#
        );
        for _ in 0..num_cols {
            let _ = write!(xml, r#"<w:gridCol w:w="{col_w}"/>"#);
        }
        xml.push_str("</w:tblGrid>");

        for row in tbl.rows {
            xml.push_str("<w:tr>");
            if row.is_header {
                xml.push_str("<w:trPr><w:tblHeader/></w:trPr>");
            }
            for col_idx in 0..num_cols {
                let cell_body = row
                    .cells
                    .get(col_idx)
                    .filter(|s| !s.is_empty())
                    .cloned()
                    .unwrap_or_else(|| {
                        empty_aligned_paragraph(tbl.alignments.get(col_idx).copied())
                    });
                let shd = if row.is_header {
                    r#"<w:shd w:val="clear" w:color="auto" w:fill="F2F2F2"/>"#
                } else {
                    ""
                };
                let _ = write!(
                    xml,
                    r#"<w:tc><w:tcPr><w:tcW w:w="{col_w}" w:type="dxa"/>{shd}</w:tcPr>{cell_body}</w:tc>"#
                );
            }
            xml.push_str("</w:tr>");
        }
        xml.push_str("</w:tbl>");
        self.append_block_xml(&xml);
        Ok(())
    }

    fn start_link(&mut self, dest_url: &str, title: &str) -> Result<(), IoError> {
        self.ensure_paragraph_open()?;
        let sanitized = sanitize_hyperlink_url(dest_url);
        let active_link = match sanitized {
            Some(url) => {
                let escaped_url = self.sanitize_text(&url).into_owned();
                let rels = self.current_story_rels_mut();
                let rel_id = rels.alloc_rel(REL_TYPE_HYPERLINK, escaped_url, true);
                let clean_title = if title.is_empty() {
                    None
                } else {
                    Some(self.sanitize_text(title).into_owned())
                };
                Some(ActiveLink {
                    rel_id,
                    tooltip: clean_title,
                    runs: RunBuffer::default(),
                })
            }
            None => {
                self.push_loss_warning("dropped unsafe or unsupported Markdown hyperlink URL");
                None
            }
        };
        if let Some(para) = self.active_para.as_mut() {
            para.link_stack.push(active_link);
        }
        Ok(())
    }

    fn finish_link(&mut self) -> Result<(), IoError> {
        let Some(para) = self.active_para.as_mut() else {
            return Ok(());
        };
        let Some(Some(link)) = para.link_stack.pop() else {
            return Ok(());
        };
        if link.runs.is_empty() {
            return Ok(());
        }
        let link_runs_xml = link.runs.into_runs_xml()?;
        let mut hyperlink_xml = String::new();
        let escaped_id = escape_xml_attr(&link.rel_id).unwrap_or_default();
        if let Some(tip) = link.tooltip.as_deref()
            && let Ok(escaped_tip) = escape_xml_attr(tip)
        {
            let _ = write!(
                hyperlink_xml,
                r#"<w:hyperlink r:id="{escaped_id}" w:tooltip="{escaped_tip}">{link_runs_xml}</w:hyperlink>"#,
            );
        } else {
            let _ = write!(
                hyperlink_xml,
                r#"<w:hyperlink r:id="{escaped_id}">{link_runs_xml}</w:hyperlink>"#,
            );
        }
        append_to_paragraph_target(para, &hyperlink_xml)
    }

    fn start_image(&mut self, dest_url: &str, title: &str) {
        self.active_image = Some(ActiveImage {
            dest_url: dest_url.to_owned(),
            title: title.to_owned(),
            alt_text: String::new(),
            nested_depth: 0,
        });
    }

    fn finish_image(&mut self, img: ActiveImage) -> Result<(), IoError> {
        self.ensure_paragraph_open()?;
        match self.try_embed_data_image(&img.dest_url, &img.alt_text)? {
            Some(drawing_run) => self.append_inline_xml(&drawing_run)?,
            None => {
                let fallback = if !img.alt_text.is_empty() {
                    img.alt_text
                } else if !img.title.is_empty() {
                    img.title
                } else {
                    "[image]".to_owned()
                };
                self.push_loss_warning(
                    "external, unsupported, or invalid Markdown image replaced with alt text fallback",
                );
                self.emit_text_run(&fallback, false)?;
            }
        }
        Ok(())
    }

    fn try_embed_data_image(
        &mut self,
        dest_url: &str,
        alt_text: &str,
    ) -> Result<Option<String>, IoError> {
        let Some((mime, ext, b64_payload)) = parse_data_image_uri(dest_url) else {
            return Ok(None);
        };
        let max_raw = MAX_IMAGE_BYTES
            .min(self.limits.max_part_bytes)
            .min(self.limits.max_memory_bytes);
        let max_b64 = max_raw.div_ceil(3).saturating_mul(4).saturating_add(16);
        if b64_payload.len() > max_b64 {
            return Ok(None);
        }

        let Ok(decoded) = BASE64_STANDARD.decode(b64_payload.as_bytes()) else {
            return Ok(None);
        };
        if decoded.is_empty()
            || decoded.len() > max_raw
            || !matches_declared_image_magic(ext, &decoded)
            || self.total_media_bytes.saturating_add(decoded.len()) > self.limits.max_memory_bytes
            || self.total_media_bytes.saturating_add(decoded.len()) > self.limits.max_package_bytes
        {
            return Ok(None);
        }

        let Ok(raster) = decode_raster_image(&decoded) else {
            return Ok(None);
        };
        let (cx, cy) = compute_drawing_emu(raster.width_px, raster.height_px);

        let img_idx = self.media.len().saturating_add(1);
        let file_name = format!("md_img_{img_idx:03}.{ext}");
        let part_name = format!("word/media/{file_name}");
        let rel_target = format!("media/{file_name}");

        self.total_media_bytes = self.total_media_bytes.saturating_add(decoded.len());
        self.media.push(EmbeddedMedia {
            part_name,
            bytes: decoded,
        });
        self.media_extensions.insert(ext.to_owned(), mime);

        let doc_pr_id = self.next_doc_pr_id;
        self.next_doc_pr_id = self.next_doc_pr_id.saturating_add(1);
        let rel_id = self
            .current_story_rels_mut()
            .alloc_rel(REL_TYPE_IMAGE, rel_target, false);

        let clean_alt = if alt_text.is_empty() {
            None
        } else {
            Some(self.sanitize_text(alt_text).into_owned())
        };
        let drawing_xml =
            build_inline_drawing_run(doc_pr_id, &file_name, clean_alt.as_deref(), cx, cy, &rel_id)?;
        Ok(Some(drawing_xml))
    }

    fn handle_text(&mut self, text: &str) -> Result<(), IoError> {
        if let Some(img) = self.active_image.as_mut() {
            img.alt_text.push_str(text);
            return Ok(());
        }
        if self.in_code_block {
            self.count_chars(text)?;
            self.code_block_buf.push_str(text);
            return Ok(());
        }
        self.ensure_paragraph_open()?;
        self.emit_text_run(text, false)
    }

    fn handle_inline_code(&mut self, code: &str) -> Result<(), IoError> {
        if let Some(img) = self.active_image.as_mut() {
            img.alt_text.push_str(code);
            return Ok(());
        }
        self.ensure_paragraph_open()?;
        self.emit_text_run(code, true)
    }

    fn handle_soft_break(&mut self) -> Result<(), IoError> {
        if let Some(img) = self.active_image.as_mut() {
            img.alt_text.push(' ');
            return Ok(());
        }
        if self.in_code_block {
            self.code_block_buf.push('\n');
            return Ok(());
        }
        if self.active_para.is_some() {
            return self.emit_text_run(" ", false);
        }
        Ok(())
    }

    fn handle_hard_break(&mut self) -> Result<(), IoError> {
        if let Some(img) = self.active_image.as_mut() {
            img.alt_text.push(' ');
            return Ok(());
        }
        self.ensure_paragraph_open()?;
        let rpr = build_run_properties_xml(RunStyleKey::from_state(
            self.inline,
            false,
            self.in_active_link(),
        ));
        let run = format!("<w:r>{rpr}<w:br/></w:r>");
        self.append_inline_xml(&run)
    }

    fn handle_rule(&mut self) -> Result<(), IoError> {
        self.flush_open_paragraph()?;
        let ind = if self.blockquote_depth > 0 {
            let left = self.blockquote_depth.saturating_mul(360);
            format!(r#"<w:ind w:left="{left}"/>"#)
        } else {
            String::new()
        };
        let rule_p = format!(
            r#"<w:p><w:pPr><w:pBdr><w:bottom w:val="single" w:sz="6" w:space="1" w:color="CCCCCC"/></w:pBdr><w:spacing w:before="120" w:after="120"/>{ind}</w:pPr></w:p>"#
        );
        self.append_block_xml(&rule_p);
        Ok(())
    }

    fn handle_task_marker(&mut self, checked: bool) -> Result<(), IoError> {
        self.ensure_paragraph_open()?;
        let marker = if checked { "\u{2611} " } else { "\u{2610} " };
        self.emit_text_run(marker, false)
    }

    fn handle_footnote_reference(&mut self, label: &str) -> Result<(), IoError> {
        if self.active_footnote.is_some() {
            self.push_loss_warning("footnote reference inside footnote definition flattened");
            self.ensure_paragraph_open()?;
            return self.emit_text_run(&format!("[^{label}]"), false);
        }
        self.ensure_paragraph_open()?;
        let note_id = self.get_or_alloc_footnote_id(label);
        let run = format!(
            r#"<w:r><w:rPr><w:vertAlign w:val="superscript"/></w:rPr><w:footnoteReference w:id="{note_id}"/></w:r>"#
        );
        self.append_inline_xml(&run)
    }

    fn handle_raw_html(&mut self, html: &str) -> Result<(), IoError> {
        if let Some(img) = self.active_image.as_mut() {
            img.alt_text.push_str(html);
            return Ok(());
        }
        let trimmed = html.trim_end_matches(['\r', '\n']);
        if trimmed.is_empty() {
            return Ok(());
        }
        self.push_loss_warning("raw HTML in Markdown preserved as plain text");
        self.ensure_paragraph_open()?;
        self.emit_multiline_text_runs(trimmed)
    }

    fn finish_html_block(&mut self) -> Result<(), IoError> {
        self.in_html_block = false;
        let raw = std::mem::take(&mut self.html_block_buf);
        let trimmed = raw.trim_end_matches(['\r', '\n']);
        if trimmed.is_empty() {
            return Ok(());
        }
        self.push_loss_warning("raw HTML in Markdown preserved as plain text");
        self.ensure_paragraph_open()?;
        self.emit_multiline_text_runs(trimmed)?;
        self.flush_open_paragraph()
    }

    fn emit_multiline_text_runs(&mut self, text: &str) -> Result<(), IoError> {
        for (idx, line) in text.split('\n').enumerate() {
            if idx > 0 {
                self.handle_hard_break()?;
            }
            let clean_line = line.strip_suffix('\r').unwrap_or(line);
            self.emit_text_run(clean_line, false)?;
        }
        Ok(())
    }

    fn handle_math(&mut self, math: &str) -> Result<(), IoError> {
        self.push_loss_warning("Markdown math expression imported as code-styled plain text");
        self.ensure_paragraph_open()?;
        self.emit_text_run(math, true)
    }

    fn finish_code_block(&mut self) -> Result<(), IoError> {
        self.in_code_block = false;
        let raw = std::mem::take(&mut self.code_block_buf);
        let clean = self.sanitize_text(&raw).into_owned();
        let trimmed = clean
            .strip_suffix("\r\n")
            .or_else(|| clean.strip_suffix('\n'))
            .unwrap_or(&clean);

        let mut runs_xml = String::new();
        for (idx, line) in trimmed.split('\n').enumerate() {
            if idx > 0 {
                runs_xml.push_str("<w:r><w:br/></w:r>");
            }
            let clean_line = line.strip_suffix('\r').unwrap_or(line);
            if !clean_line.is_empty() {
                let escaped = escape_xml(clean_line)?;
                let space_attr = if needs_xml_space_preserve(clean_line) {
                    r#" xml:space="preserve""#
                } else {
                    ""
                };
                let _ = write!(runs_xml, "<w:r><w:t{space_attr}>{escaped}</w:t></w:r>");
            }
        }

        let mut ppr = String::from(r#"<w:pStyle w:val="CodeBlock"/>"#);
        if let Some(level) = self.consume_list_indent_for_non_list_style() {
            let left = u32::from(level).saturating_add(1).saturating_mul(720);
            let _ = write!(ppr, r#"<w:ind w:left="{left}"/>"#);
        } else if self.blockquote_depth > 0 {
            let left = self.blockquote_depth.saturating_mul(360);
            let _ = write!(ppr, r#"<w:ind w:left="{left}"/>"#);
        }

        let xml = format!("<w:p><w:pPr>{ppr}</w:pPr>{runs_xml}</w:p>");
        self.append_block_xml(&xml);
        Ok(())
    }

    fn consume_list_indent_for_non_list_style(&mut self) -> Option<u8> {
        self.list_stack.last().map(|top| top.level)
    }

    fn get_or_alloc_footnote_id(&mut self, label: &str) -> i32 {
        if let Some(&existing) = self.footnote_ids.get(label) {
            return existing;
        }
        let id = self.next_footnote_id;
        self.next_footnote_id = self.next_footnote_id.saturating_add(1);
        self.footnote_ids.insert(label.to_owned(), id);
        id
    }

    fn current_story_rels_mut(&mut self) -> &mut StoryRels {
        if self.active_footnote.is_some() {
            &mut self.footnote_rels
        } else {
            &mut self.body_rels
        }
    }

    fn in_active_link(&self) -> bool {
        self.active_para
            .as_ref()
            .is_some_and(|p| p.link_stack.iter().any(Option::is_some))
    }

    fn ensure_paragraph_open(&mut self) -> Result<(), IoError> {
        if self.active_para.is_none() {
            self.open_paragraph(None)?;
        }
        Ok(())
    }

    fn open_paragraph(&mut self, heading_level: Option<u8>) -> Result<(), IoError> {
        self.flush_open_paragraph()?;

        let in_table_cell = self.table_stack.last().is_some_and(|t| t.in_cell);
        let table_align = if in_table_cell {
            self.table_stack
                .last()
                .and_then(|t| t.alignments.get(t.current_cell_col).copied())
        } else {
            None
        };

        let (num_pr, list_indent_level) =
            if !in_table_cell && let Some(top) = self.list_stack.last_mut() {
                if top.item_needs_marker {
                    top.item_needs_marker = false;
                    (Some((top.num_id, top.level)), None)
                } else {
                    (None, Some(top.level))
                }
            } else {
                (None, None)
            };

        let blockquote_depth = if in_table_cell {
            0
        } else {
            self.blockquote_depth
        };

        let prepend_footnote_ref = self
            .active_footnote
            .as_mut()
            .is_some_and(|fn_state| std::mem::replace(&mut fn_state.needs_ref_mark, false));

        self.active_para = Some(ActiveParagraph {
            heading_level,
            blockquote_depth,
            num_pr,
            list_indent_level,
            table_align,
            prepend_footnote_ref,
            runs: RunBuffer::default(),
            link_stack: Vec::new(),
        });
        Ok(())
    }

    fn flush_open_paragraph(&mut self) -> Result<(), IoError> {
        let Some(mut para) = self.active_para.take() else {
            return Ok(());
        };
        while let Some(link_opt) = para.link_stack.pop() {
            if let Some(link) = link_opt
                && !link.runs.is_empty()
            {
                let link_runs = link.runs.into_runs_xml()?;
                let escaped_id = escape_xml_attr(&link.rel_id)?;
                let wrapped =
                    format!(r#"<w:hyperlink r:id="{escaped_id}">{link_runs}</w:hyperlink>"#,);
                append_to_paragraph_target(&mut para, &wrapped)?;
            }
        }
        para.runs.flush_pending()?;
        let xml = build_paragraph_xml(&para);
        self.append_block_xml(&xml);
        Ok(())
    }

    fn emit_text_run(&mut self, raw: &str, is_code: bool) -> Result<(), IoError> {
        if raw.is_empty() {
            return Ok(());
        }
        self.count_chars(raw)?;
        let clean = self.sanitize_text(raw).into_owned();
        let style = RunStyleKey::from_state(self.inline, is_code, self.in_active_link());
        if let Some(para) = self.active_para.as_mut() {
            append_text_to_paragraph_target(para, style, &clean)?;
        }
        Ok(())
    }

    fn append_inline_xml(&mut self, xml: &str) -> Result<(), IoError> {
        if let Some(para) = self.active_para.as_mut() {
            append_to_paragraph_target(para, xml)?;
        }
        Ok(())
    }

    fn append_block_xml(&mut self, xml: &str) {
        if let Some(tbl) = self.table_stack.last_mut()
            && tbl.in_cell
        {
            tbl.current_cell_xml.push_str(xml);
            return;
        }
        if let Some(fn_state) = self.active_footnote.as_mut() {
            fn_state.xml.push_str(xml);
            return;
        }
        self.body_xml.push_str(xml);
    }

    fn finalize(&mut self) -> Result<(), IoError> {
        self.flush_open_paragraph()?;
        if self.in_code_block {
            self.finish_code_block()?;
        }
        if self.in_html_block {
            self.finish_html_block()?;
        }
        while !self.table_stack.is_empty() {
            self.finish_table_row();
            self.finish_table()?;
        }
        if self.active_footnote.is_some() {
            self.finish_footnote_definition()?;
        }

        let missing_ids: Vec<i32> = self
            .footnote_ids
            .values()
            .copied()
            .filter(|id| !self.footnotes.contains_key(id))
            .collect();
        for missing_id in missing_ids {
            self.push_loss_warning(
                "undefined Markdown footnote reference emitted as empty footnote",
            );
            self.footnotes
                .insert(missing_id, footnote_ref_only_paragraph());
        }

        if self.body_xml.is_empty() || self.body_xml.ends_with("</w:tbl>") {
            self.body_xml.push_str("<w:p/>");
        }
        Ok(())
    }

    fn build_zip_bytes(&self) -> Result<Vec<u8>, IoError> {
        let has_footnotes = !self.footnotes.is_empty();
        let has_footnote_rels = has_footnotes && !self.footnote_rels.rels.is_empty();

        let content_types_xml = build_content_types_xml(&self.media_extensions, has_footnotes);
        let root_rels_xml = build_root_rels_xml();
        let doc_rels_xml = build_doc_rels_xml(&self.body_rels, has_footnotes)?;
        let document_xml = build_document_xml(&self.body_xml);
        let styles_xml = build_styles_xml();
        let settings_xml = build_settings_xml();
        let numbering_xml = build_numbering_xml(&self.num_defs);

        let mut owned_parts: Vec<(String, Vec<u8>)> = vec![
            (
                "[Content_Types].xml".to_owned(),
                content_types_xml.into_bytes(),
            ),
            ("_rels/.rels".to_owned(), root_rels_xml.into_bytes()),
            (
                "word/_rels/document.xml.rels".to_owned(),
                doc_rels_xml.into_bytes(),
            ),
            ("word/document.xml".to_owned(), document_xml.into_bytes()),
            ("word/styles.xml".to_owned(), styles_xml.into_bytes()),
            ("word/settings.xml".to_owned(), settings_xml.into_bytes()),
            ("word/numbering.xml".to_owned(), numbering_xml.into_bytes()),
        ];

        if has_footnotes {
            let footnotes_xml = build_footnotes_xml(&self.footnotes);
            owned_parts.push(("word/footnotes.xml".to_owned(), footnotes_xml.into_bytes()));
            if has_footnote_rels {
                let fn_rels_xml = build_rels_xml(&self.footnote_rels.rels)?;
                owned_parts.push((
                    "word/_rels/footnotes.xml.rels".to_owned(),
                    fn_rels_xml.into_bytes(),
                ));
            }
        }

        for item in &self.media {
            owned_parts.push((item.part_name.clone(), item.bytes.clone()));
        }

        let entries: Vec<(String, &[u8])> = owned_parts
            .iter()
            .map(|(name, data)| (name.clone(), data.as_slice()))
            .collect();
        Ok(write_zip_deterministic(&entries)?)
    }
}

fn append_to_paragraph_target(para: &mut ActiveParagraph, xml: &str) -> Result<(), IoError> {
    if let Some(Some(link)) = para.link_stack.iter_mut().rev().find(|l| l.is_some()) {
        link.runs.push_xml(xml)
    } else {
        para.runs.push_xml(xml)
    }
}

fn append_text_to_paragraph_target(
    para: &mut ActiveParagraph,
    style: RunStyleKey,
    text: &str,
) -> Result<(), IoError> {
    if let Some(Some(link)) = para.link_stack.iter_mut().rev().find(|l| l.is_some()) {
        link.runs.push_text(style, text)
    } else {
        para.runs.push_text(style, text)
    }
}

fn heading_level_num(level: HeadingLevel) -> u8 {
    match level {
        HeadingLevel::H1 => 1,
        HeadingLevel::H2 => 2,
        HeadingLevel::H3 => 3,
        HeadingLevel::H4 => 4,
        HeadingLevel::H5 => 5,
        HeadingLevel::H6 => 6,
    }
}

fn sanitize_xml_10_text(raw: &str) -> (Cow<'_, str>, bool) {
    if is_valid_xml_text(raw) {
        return (Cow::Borrowed(raw), false);
    }
    let cleaned: String = raw
        .chars()
        .map(|c| {
            if matches!(
                c as u32,
                0x09 | 0x0A | 0x0D | 0x20..=0xD7FF | 0xE000..=0xFFFD | 0x10000..=0x10FFFF
            ) {
                c
            } else {
                '\u{FFFD}'
            }
        })
        .collect();
    (Cow::Owned(cleaned), true)
}

fn needs_xml_space_preserve(text: &str) -> bool {
    let bytes = text.as_bytes();
    matches!(bytes.first(), Some(b' ' | b'\t' | b'\r' | b'\n'))
        || matches!(bytes.last(), Some(b' ' | b'\t' | b'\r' | b'\n'))
        || bytes.contains(&b'\t')
}

fn build_run_properties_xml(style: RunStyleKey) -> String {
    let mut inner = String::new();
    if style.in_link {
        inner.push_str(r#"<w:rStyle w:val="Hyperlink"/>"#);
    }
    if style.is_code {
        inner.push_str(
            r#"<w:rFonts w:ascii="Courier New" w:eastAsia="Courier New" w:hAnsi="Courier New" w:cs="Courier New"/>"#,
        );
    }
    if style.bold {
        inner.push_str("<w:b/><w:bCs/>");
    }
    if style.italic {
        inner.push_str("<w:i/><w:iCs/>");
    }
    if style.strike {
        inner.push_str("<w:strike/>");
    }
    if style.is_code {
        inner.push_str(r#"<w:shd w:val="clear" w:color="auto" w:fill="F2F2F2"/>"#);
    }
    if inner.is_empty() {
        String::new()
    } else {
        format!("<w:rPr>{inner}</w:rPr>")
    }
}

fn build_paragraph_xml(para: &ActiveParagraph) -> String {
    let mut ppr = String::new();
    if let Some(level) = para.heading_level {
        let _ = write!(ppr, r#"<w:pStyle w:val="Heading{level}"/>"#);
    } else if para.blockquote_depth > 0 {
        ppr.push_str(r#"<w:pStyle w:val="Quote"/>"#);
    }

    if let Some((num_id, ilvl)) = para.num_pr {
        let _ = write!(
            ppr,
            r#"<w:numPr><w:ilvl w:val="{ilvl}"/><w:numId w:val="{num_id}"/></w:numPr>"#
        );
    }

    if para.heading_level.is_some() && para.blockquote_depth > 0 {
        ppr.push_str(
            r#"<w:pBdr><w:left w:val="single" w:sz="18" w:space="8" w:color="CCCCCC"/></w:pBdr>"#,
        );
    }

    if let Some(level) = para.list_indent_level {
        let left = u32::from(level).saturating_add(1).saturating_mul(720);
        let _ = write!(ppr, r#"<w:ind w:left="{left}"/>"#);
    } else if para.blockquote_depth > 1
        || (para.heading_level.is_some() && para.blockquote_depth > 0)
    {
        let left = para.blockquote_depth.saturating_mul(360);
        let _ = write!(ppr, r#"<w:ind w:left="{left}"/>"#);
    }

    if let Some(align) = para.table_align
        && let Some(jc_val) = alignment_wml_str(align)
    {
        let _ = write!(ppr, r#"<w:jc w:val="{jc_val}"/>"#);
    }

    let ppr_xml = if ppr.is_empty() {
        String::new()
    } else {
        format!("<w:pPr>{ppr}</w:pPr>")
    };

    let prefix = if para.prepend_footnote_ref {
        if para.runs.is_empty() {
            r#"<w:r><w:rPr><w:vertAlign w:val="superscript"/></w:rPr><w:footnoteRef/></w:r>"#
        } else {
            r#"<w:r><w:rPr><w:vertAlign w:val="superscript"/></w:rPr><w:footnoteRef/></w:r><w:r><w:t xml:space="preserve"> </w:t></w:r>"#
        }
    } else {
        ""
    };

    format!("<w:p>{ppr_xml}{prefix}{}</w:p>", para.runs.runs_xml)
}

const fn alignment_wml_str(align: Alignment) -> Option<&'static str> {
    match align {
        Alignment::None => None,
        Alignment::Left => Some("left"),
        Alignment::Center => Some("center"),
        Alignment::Right => Some("right"),
    }
}

fn empty_aligned_paragraph(align: Option<Alignment>) -> String {
    match align.and_then(alignment_wml_str) {
        Some(jc) => format!(r#"<w:p><w:pPr><w:jc w:val="{jc}"/></w:pPr></w:p>"#),
        None => "<w:p/>".to_owned(),
    }
}

fn footnote_ref_only_paragraph() -> String {
    r#"<w:p><w:r><w:rPr><w:vertAlign w:val="superscript"/></w:rPr><w:footnoteRef/></w:r></w:p>"#
        .to_owned()
}

fn parse_data_image_uri(raw: &str) -> Option<(&'static str, &'static str, &str)> {
    let trimmed = raw.trim();
    let after_scheme = strip_ascii_prefix_ignore_case(trimmed, "data:")?;
    let (meta, payload) = after_scheme.split_once(',')?;
    let mut parts = meta.split(';');
    let mime_raw = parts.next()?.trim();
    let (mime, ext) = if mime_raw.eq_ignore_ascii_case("image/png") {
        ("image/png", "png")
    } else if mime_raw.eq_ignore_ascii_case("image/jpeg")
        || mime_raw.eq_ignore_ascii_case("image/jpg")
    {
        ("image/jpeg", "jpeg")
    } else if mime_raw.eq_ignore_ascii_case("image/gif") {
        ("image/gif", "gif")
    } else if mime_raw.eq_ignore_ascii_case("image/webp") {
        ("image/webp", "webp")
    } else if mime_raw.eq_ignore_ascii_case("image/jxl") {
        ("image/jxl", "jxl")
    } else {
        return None;
    };
    if !parts.any(|p| p.trim().eq_ignore_ascii_case("base64")) {
        return None;
    }
    let payload_trimmed = payload.trim();
    if payload_trimmed.is_empty() {
        return None;
    }
    Some((mime, ext, payload_trimmed))
}

fn matches_declared_image_magic(ext: &str, bytes: &[u8]) -> bool {
    match ext {
        "png" => bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]),
        "jpeg" => bytes.starts_with(&[0xFF, 0xD8, 0xFF]),
        "gif" => bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a"),
        "webp" => bytes.len() >= 12 && bytes.starts_with(b"RIFF") && &bytes[8..12] == b"WEBP",
        "jxl" => {
            bytes.starts_with(&[0xFF, 0x0A])
                || bytes.starts_with(&[
                    0x00, 0x00, 0x00, 0x0C, b'J', b'X', b'L', b' ', 0x0D, 0x0A, 0x87, 0x0A,
                ])
        }
        _ => false,
    }
}

fn strip_ascii_prefix_ignore_case<'a>(input: &'a str, prefix: &str) -> Option<&'a str> {
    let head = input.get(..prefix.len())?;
    head.eq_ignore_ascii_case(prefix)
        .then_some(&input[prefix.len()..])
}

fn compute_drawing_emu(width_px: u32, height_px: u32) -> (i64, i64) {
    let mut w = i64::from(width_px.max(1)).saturating_mul(EMU_PER_PX_96DPI);
    let mut h = i64::from(height_px.max(1)).saturating_mul(EMU_PER_PX_96DPI);
    if w > MAX_INLINE_WIDTH_EMU || h > MAX_INLINE_HEIGHT_EMU {
        let scale_w = MAX_INLINE_WIDTH_EMU as f64 / w as f64;
        let scale_h = MAX_INLINE_HEIGHT_EMU as f64 / h as f64;
        let scale = scale_w.min(scale_h);
        w = ((w as f64) * scale).round().max(1.0) as i64;
        h = ((h as f64) * scale).round().max(1.0) as i64;
    }
    (w.max(1), h.max(1))
}

fn build_inline_drawing_run(
    doc_pr_id: u32,
    name: &str,
    alt_text: Option<&str>,
    cx: i64,
    cy: i64,
    rel_id: &str,
) -> Result<String, IoError> {
    let esc_name = escape_xml_attr(name)?;
    let esc_rel = escape_xml_attr(rel_id)?;
    let descr_attr = match alt_text {
        Some(alt) if !alt.is_empty() => format!(r#" descr="{}""#, escape_xml_attr(alt)?),
        _ => String::new(),
    };

    Ok(format!(
        r#"<w:r><w:drawing xmlns:wp="{WP_NS}" xmlns:a="{DRAWINGML_NS}" xmlns:pic="{PIC_NS}"><wp:inline distT="0" distB="0" distL="0" distR="0"><wp:extent cx="{cx}" cy="{cy}"/><wp:docPr id="{doc_pr_id}" name="{esc_name}"{descr_attr}/><a:graphic><a:graphicData uri="{PIC_NS}"><pic:pic><pic:nvPicPr><pic:cNvPr id="{doc_pr_id}" name="{esc_name}"{descr_attr}/><pic:cNvPicPr/></pic:nvPicPr><pic:blipFill><a:blip r:embed="{esc_rel}"/><a:stretch><a:fillRect/></a:stretch></pic:blipFill><pic:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="{cx}" cy="{cy}"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></pic:spPr></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing></w:r>"#
    ))
}

fn build_content_types_xml(
    media_extensions: &BTreeMap<String, &'static str>,
    has_footnotes: bool,
) -> String {
    let mut xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/>"#
    );
    for (ext, mime) in media_extensions {
        let _ = write!(xml, r#"<Default Extension="{ext}" ContentType="{mime}"/>"#);
    }
    let _ = write!(
        xml,
        r#"<Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/><Override PartName="/word/numbering.xml" ContentType="{CONTENT_TYPE_NUMBERING}"/>"#
    );
    if has_footnotes {
        let _ = write!(
            xml,
            r#"<Override PartName="/word/footnotes.xml" ContentType="{CONTENT_TYPE_FOOTNOTES}"/>"#
        );
    }
    xml.push_str("</Types>");
    xml
}

fn build_root_rels_xml() -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    )
}

fn build_doc_rels_xml(body_rels: &StoryRels, has_footnotes: bool) -> Result<String, IoError> {
    let mut rels = vec![
        StoryRel {
            id: "rId1".to_owned(),
            rel_type: REL_TYPE_STYLES,
            target: "styles.xml".to_owned(),
            external: false,
        },
        StoryRel {
            id: "rId2".to_owned(),
            rel_type: REL_TYPE_SETTINGS,
            target: "settings.xml".to_owned(),
            external: false,
        },
        StoryRel {
            id: "rId3".to_owned(),
            rel_type: REL_TYPE_NUMBERING,
            target: "numbering.xml".to_owned(),
            external: false,
        },
    ];
    if has_footnotes {
        rels.push(StoryRel {
            id: "rId4".to_owned(),
            rel_type: REL_TYPE_FOOTNOTES,
            target: "footnotes.xml".to_owned(),
            external: false,
        });
    }
    rels.extend(body_rels.rels.iter().cloned());
    build_rels_xml(&rels)
}

fn build_rels_xml(rels: &[StoryRel]) -> Result<String, IoError> {
    let mut xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}">"#
    );
    for rel in rels {
        let esc_id = escape_xml_attr(&rel.id)?;
        let esc_target = escape_xml_attr(&rel.target)?;
        let mode = if rel.external {
            r#" TargetMode="External""#
        } else {
            ""
        };
        let _ = write!(
            xml,
            r#"<Relationship Id="{esc_id}" Type="{}" Target="{esc_target}"{mode}/>"#,
            rel.rel_type
        );
    }
    xml.push_str("</Relationships>");
    Ok(xml)
}

fn build_document_xml(body_xml: &str) -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:document xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}"><w:body>{body_xml}<w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440" w:header="720" w:footer="720" w:gutter="0"/></w:sectPr></w:body></w:document>"#
    )
}

fn build_settings_xml() -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:settings xmlns:w="{WML_NS}"><w:defaultTabStop w:val="720"/></w:settings>"#
    )
}

fn build_styles_xml() -> String {
    let mut xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:styles xmlns:w="{WML_NS}"><w:docDefaults><w:rPrDefault><w:rPr><w:rFonts w:ascii="Calibri" w:eastAsia="Calibri" w:hAnsi="Calibri" w:cs="Calibri"/><w:sz w:val="22"/><w:szCs w:val="22"/></w:rPr></w:rPrDefault><w:pPrDefault><w:pPr><w:spacing w:after="120" w:line="259" w:lineRule="auto"/></w:pPr></w:pPrDefault></w:docDefaults><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/><w:qFormat/></w:style><w:style w:type="character" w:default="1" w:styleId="DefaultParagraphFont"><w:name w:val="Default Paragraph Font"/><w:uiPriority w:val="1"/><w:semiHidden/><w:unhideWhenUsed/></w:style><w:style w:type="table" w:default="1" w:styleId="TableNormal"><w:name w:val="Normal Table"/><w:uiPriority w:val="99"/><w:semiHidden/><w:unhideWhenUsed/></w:style>"#
    );

    const HEADING_SPECS: [(u8, u32, u32); 6] = [
        (1, 40, 240),
        (2, 32, 200),
        (3, 28, 160),
        (4, 26, 120),
        (5, 24, 100),
        (6, 22, 80),
    ];
    for (level, sz_hp, before_twips) in HEADING_SPECS {
        let outline_lvl = level - 1;
        let _ = write!(
            xml,
            r#"<w:style w:type="paragraph" w:styleId="Heading{level}"><w:name w:val="heading {level}"/><w:basedOn w:val="Normal"/><w:next w:val="Normal"/><w:qFormat/><w:pPr><w:keepNext/><w:keepLines/><w:spacing w:before="{before_twips}" w:after="80"/><w:outlineLvl w:val="{outline_lvl}"/></w:pPr><w:rPr><w:b/><w:bCs/><w:sz w:val="{sz_hp}"/><w:szCs w:val="{sz_hp}"/></w:rPr></w:style>"#
        );
    }

    xml.push_str(
        r#"<w:style w:type="paragraph" w:styleId="Quote"><w:name w:val="Quote"/><w:basedOn w:val="Normal"/><w:next w:val="Normal"/><w:qFormat/><w:pPr><w:pBdr><w:left w:val="single" w:sz="18" w:space="8" w:color="CCCCCC"/></w:pBdr><w:spacing w:before="80" w:after="80"/><w:ind w:left="360"/></w:pPr><w:rPr><w:i/><w:iCs/><w:color w:val="444444"/></w:rPr></w:style>"#,
    );
    xml.push_str(
        r#"<w:style w:type="paragraph" w:styleId="CodeBlock"><w:name w:val="CodeBlock"/><w:basedOn w:val="Normal"/><w:next w:val="Normal"/><w:pPr><w:shd w:val="clear" w:color="auto" w:fill="F4F4F4"/><w:spacing w:before="80" w:after="80" w:line="240" w:lineRule="auto"/><w:ind w:left="180" w:right="180"/></w:pPr><w:rPr><w:rFonts w:ascii="Courier New" w:eastAsia="Courier New" w:hAnsi="Courier New" w:cs="Courier New"/><w:sz w:val="20"/><w:szCs w:val="20"/></w:rPr></w:style>"#,
    );
    xml.push_str(
        r#"<w:style w:type="character" w:styleId="Hyperlink"><w:name w:val="Hyperlink"/><w:basedOn w:val="DefaultParagraphFont"/><w:rPr><w:color w:val="0563C1"/><w:u w:val="single"/></w:rPr></w:style>"#,
    );
    xml.push_str("</w:styles>");
    xml
}

fn build_numbering_xml(num_defs: &[NumListDef]) -> String {
    let mut xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:numbering xmlns:w="{WML_NS}">"#
    );

    const BULLETS: [&str; 3] = ["\u{2022}", "o", "\u{25AA}"];
    xml.push_str(
        r#"<w:abstractNum w:abstractNumId="1"><w:multiLevelType w:val="hybridMultilevel"/>"#,
    );
    for lvl in 0..=MAX_WORD_LIST_LEVEL {
        let left = (u32::from(lvl) + 1) * 720;
        let glyph = BULLETS[usize::from(lvl) % BULLETS.len()];
        let _ = write!(
            xml,
            r#"<w:lvl w:ilvl="{lvl}"><w:start w:val="1"/><w:numFmt w:val="bullet"/><w:lvlText w:val="{glyph}"/><w:lvlJc w:val="left"/><w:pPr><w:ind w:left="{left}" w:hanging="360"/></w:pPr></w:lvl>"#
        );
    }
    xml.push_str("</w:abstractNum>");

    xml.push_str(
        r#"<w:abstractNum w:abstractNumId="2"><w:multiLevelType w:val="hybridMultilevel"/>"#,
    );
    for lvl in 0..=MAX_WORD_LIST_LEVEL {
        let left = (u32::from(lvl) + 1) * 720;
        let placeholder = usize::from(lvl) + 1;
        let _ = write!(
            xml,
            r#"<w:lvl w:ilvl="{lvl}"><w:start w:val="1"/><w:numFmt w:val="decimal"/><w:lvlText w:val="%{placeholder}."/><w:lvlJc w:val="left"/><w:pPr><w:ind w:left="{left}" w:hanging="360"/></w:pPr></w:lvl>"#
        );
    }
    xml.push_str("</w:abstractNum>");

    xml.push_str(r#"<w:num w:numId="1"><w:abstractNumId w:val="1"/></w:num>"#);
    xml.push_str(r#"<w:num w:numId="2"><w:abstractNumId w:val="2"/></w:num>"#);

    let mut seen_ids = BTreeSet::new();
    seen_ids.insert(1);
    seen_ids.insert(2);
    for def in num_defs {
        if !seen_ids.insert(def.num_id) {
            continue;
        }
        let _ = write!(
            xml,
            r#"<w:num w:numId="{}"><w:abstractNumId w:val="{}"/>"#,
            def.num_id, def.abstract_num_id
        );
        if let Some((lvl, start)) = def.start {
            let _ = write!(
                xml,
                r#"<w:lvlOverride w:ilvl="{lvl}"><w:startOverride w:val="{start}"/></w:lvlOverride>"#
            );
        }
        xml.push_str("</w:num>");
    }

    xml.push_str("</w:numbering>");
    xml
}

fn build_footnotes_xml(footnotes: &BTreeMap<i32, String>) -> String {
    let mut xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:footnotes xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}">"#
    );
    xml.push_str(
        r#"<w:footnote w:type="separator" w:id="-1"><w:p><w:r><w:separator/></w:r></w:p></w:footnote>"#,
    );
    xml.push_str(
        r#"<w:footnote w:type="continuationSeparator" w:id="0"><w:p><w:r><w:continuationSeparator/></w:r></w:p></w:footnote>"#,
    );
    for (id, body_xml) in footnotes {
        let _ = write!(xml, r#"<w:footnote w:id="{id}">{body_xml}</w:footnote>"#);
    }
    xml.push_str("</w:footnotes>");
    xml
}

#[cfg(test)]
mod tests;
