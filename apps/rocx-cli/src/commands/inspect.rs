//! Handler for `rocx-cli inspect`.

use std::io::Write;

use rocx_api::{
    ApiError, DocumentSummary, DocumentText, DocxClient, MarkupViewMode, NoteKind, OoxmlPackage,
    OutlineResult, ParagraphInfo, ParagraphPage, ParagraphQueryOptions, PartId, SelectionInfo,
    StoryScope, TablePage, TableQueryOptions, TextQueryOptions, ZoteroDocumentSummary,
};
use serde::Serialize;

use crate::cli::{InspectArgs, InspectStory};
use crate::commands::{
    build_api_config, build_automation_sandbox, open_target_client, report_api_error,
    with_sandbox_worker_flags, write_json_line,
};
use crate::exit_code::ExitCode;

const REL_TYPE_HEADER: &str =
    "http://schemas.openxmlformats.org/officeDocument/2006/relationships/header";
const REL_TYPE_FOOTER: &str =
    "http://schemas.openxmlformats.org/officeDocument/2006/relationships/footer";
const REL_TYPE_FOOTNOTES: &str =
    "http://schemas.openxmlformats.org/officeDocument/2006/relationships/footnotes";
const REL_TYPE_ENDNOTES: &str =
    "http://schemas.openxmlformats.org/officeDocument/2006/relationships/endnotes";

const DEFAULT_TEXT_CHARS: usize = 65_536;
const MAX_TEXT_CHARS: usize = 262_144;
const DEFAULT_PARAGRAPH_LIMIT: usize = 50;
const MAX_PARAGRAPH_LIMIT: usize = 200;

/// Combined JSON projection emitted by `rocx-cli inspect --json`.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InspectOutput {
    /// Document summary projection (`--summary`, or default when no projection flag is passed).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub summary: Option<DocumentSummary>,
    /// Projected story plain text (`--text`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text: Option<DocumentText>,
    /// Paginated story paragraphs (`--paragraphs`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub paragraphs: Option<ParagraphPage>,
    /// Paginated body tables (`--tables`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tables: Option<TablePage>,
    /// Document heading outline (`--outline`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub outline: Option<OutlineResult>,
    /// Active selection coordinates and text (`--selection`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub selection: Option<SelectionInfo>,
    /// Optional Zotero citation/preference summary emitted when the document uses Zotero.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub zotero: Option<ZoteroDocumentSummary>,
}

/// Executes `rocx-cli inspect`, writing output to `out` and diagnostics to `err`.
pub fn run_inspect<W: Write, E: Write>(args: &InspectArgs, out: &mut W, err: &mut E) -> ExitCode {
    let sandbox = build_automation_sandbox(&args.sandbox);
    let api_config = match build_api_config(sandbox, args.locale, args.author.as_ref(), None, None)
    {
        Ok(cfg) => with_sandbox_worker_flags(cfg, &args.sandbox),
        Err(api_err) => return report_api_error(err, "inspect", &api_err),
    };
    let mut client = match open_target_client(&args.target, api_config) {
        Ok(client) => client,
        Err(api_err) => return report_api_error(err, "inspect", &api_err),
    };
    let output = match collect_inspect_output(&mut client, args) {
        Ok(output) => output,
        Err(api_err) => return report_api_error(err, "inspect", &api_err),
    };

    if args.json {
        return write_json_line(out, err, &output);
    }
    write_human_inspect_output(out, err, &output)
}

fn collect_inspect_output(
    client: &mut DocxClient,
    args: &InspectArgs,
) -> Result<InspectOutput, ApiError> {
    let want_summary = args.summary
        || (!args.text && !args.paragraphs && !args.tables && !args.outline && !args.selection);
    let mut summary = want_summary
        .then(|| client.document_summary())
        .transpose()?;
    if let (Some(summary_mut), Some(method)) = (summary.as_mut(), args.word_count_method) {
        summary_mut.word_count = client.word_count_with_options(true, Some(method))?;
    }
    let text = args
        .text
        .then(|| query_inspect_text(client, args))
        .transpose()?;
    let paragraphs = args
        .paragraphs
        .then(|| query_inspect_paragraphs(client, args))
        .transpose()?;
    let tables = args
        .tables
        .then(|| {
            client.get_tables(TableQueryOptions {
                offset: args.offset,
                limit: args.limit,
                max_cells_per_table: None,
            })
        })
        .transpose()?;
    let outline = args
        .outline
        .then(|| client.get_outline(args.limit))
        .transpose()?;
    let selection = args.selection.then(|| client.get_selection()).transpose()?;
    let zotero = if want_summary {
        client
            .zotero_document_summary()
            .ok()
            .filter(|z| z.has_prefs || z.citation_count > 0 || z.has_bibliography)
    } else {
        None
    };

    Ok(InspectOutput {
        summary,
        text,
        paragraphs,
        tables,
        outline,
        selection,
        zotero,
    })
}

fn single_story_scope(story: InspectStory) -> StoryScope {
    match story {
        InspectStory::Footnotes => StoryScope::NotesPart {
            note_kind: NoteKind::Footnote,
        },
        InspectStory::Endnotes => StoryScope::NotesPart {
            note_kind: NoteKind::Endnote,
        },
        _ => StoryScope::Body,
    }
}

fn headless_package(client: &DocxClient) -> Result<&OoxmlPackage, ApiError> {
    client.session().map(|s| s.package()).ok_or_else(|| {
        ApiError::InvalidArgument(
            "`--story headers|footers|all` requires a file or template target (not `--connect`)"
                .to_owned(),
        )
    })
}

fn collect_rel_scopes(pkg: &OoxmlPackage, rel_type: &str) -> Vec<StoryScope> {
    let main_id = pkg.main_part_id();
    pkg.relationships()
        .for_owner(Some(main_id))
        .iter()
        .filter(|rel| {
            rel.rel_type == rel_type
                && rel
                    .resolved_target
                    .as_ref()
                    .is_some_and(|target| pkg.part(target).is_some())
        })
        .map(|rel| StoryScope::HeaderFooter {
            rel_id: rel.id.clone(),
        })
        .collect()
}

fn has_notes_part(pkg: &OoxmlPackage, rel_type: &str, fallback_part: &str) -> bool {
    let main_id = pkg.main_part_id();
    if let Some(rel) = pkg.relationships().find_by_type(Some(main_id), rel_type)
        && let Some(target) = &rel.resolved_target
        && pkg.part(target).is_some()
    {
        return true;
    }
    PartId::new(fallback_part)
        .ok()
        .is_some_and(|id| pkg.part(&id).is_some())
}

fn collect_multi_story_scopes(
    client: &DocxClient,
    story: InspectStory,
) -> Result<Vec<StoryScope>, ApiError> {
    let pkg = headless_package(client)?;
    match story {
        InspectStory::Headers => Ok(collect_rel_scopes(pkg, REL_TYPE_HEADER)),
        InspectStory::Footers => Ok(collect_rel_scopes(pkg, REL_TYPE_FOOTER)),
        InspectStory::All => {
            let mut scopes = vec![StoryScope::Body];
            scopes.extend(collect_rel_scopes(pkg, REL_TYPE_HEADER));
            scopes.extend(collect_rel_scopes(pkg, REL_TYPE_FOOTER));
            if has_notes_part(pkg, REL_TYPE_FOOTNOTES, "word/footnotes.xml") {
                scopes.push(StoryScope::NotesPart {
                    note_kind: NoteKind::Footnote,
                });
            }
            if has_notes_part(pkg, REL_TYPE_ENDNOTES, "word/endnotes.xml") {
                scopes.push(StoryScope::NotesPart {
                    note_kind: NoteKind::Endnote,
                });
            }
            Ok(scopes)
        }
        InspectStory::Body | InspectStory::Footnotes | InspectStory::Endnotes => {
            Ok(vec![single_story_scope(story)])
        }
    }
}

fn query_inspect_text(
    client: &mut DocxClient,
    args: &InspectArgs,
) -> Result<DocumentText, ApiError> {
    let story = args.story.unwrap_or(InspectStory::Body);
    match story {
        InspectStory::Body | InspectStory::Footnotes | InspectStory::Endnotes => {
            client.get_text(TextQueryOptions {
                story: Some(single_story_scope(story)),
                max_chars: args.max_chars,
            })
        }
        InspectStory::Headers | InspectStory::Footers | InspectStory::All => {
            let scopes = collect_multi_story_scopes(client, story)?;
            aggregate_text_scopes(client, scopes, args.max_chars)
        }
    }
}

fn aggregate_text_scopes(
    client: &mut DocxClient,
    scopes: Vec<StoryScope>,
    max_chars: Option<usize>,
) -> Result<DocumentText, ApiError> {
    if scopes.is_empty() {
        let snap = client.snapshot()?;
        return Ok(DocumentText {
            text: String::new(),
            total_chars: 0,
            returned_chars: 0,
            truncated: false,
            markup_mode: snap.markup_mode,
        });
    }
    if scopes.len() == 1 {
        let scope = scopes.into_iter().next();
        return client.get_text(TextQueryOptions {
            story: scope,
            max_chars,
        });
    }

    let char_budget = max_chars.unwrap_or(DEFAULT_TEXT_CHARS).min(MAX_TEXT_CHARS);
    let mut state = TextAggregateState {
        char_budget,
        markup_mode: MarkupViewMode::NoMarkup,
        ..TextAggregateState::default()
    };
    for (idx, scope) in scopes.into_iter().enumerate() {
        let part = client.get_text(TextQueryOptions {
            story: Some(scope),
            max_chars: Some(char_budget),
        })?;
        if idx == 0 {
            state.markup_mode = part.markup_mode;
        }
        state.push_part(&part);
    }

    Ok(DocumentText {
        text: state.text,
        total_chars: state.total_chars,
        returned_chars: state.returned_chars,
        truncated: state.any_truncated || state.total_chars > state.returned_chars,
        markup_mode: state.markup_mode,
    })
}

#[derive(Default)]
struct TextAggregateState {
    char_budget: usize,
    text: String,
    total_chars: usize,
    returned_chars: usize,
    had_nonempty_total: bool,
    any_truncated: bool,
    markup_mode: MarkupViewMode,
}

impl TextAggregateState {
    fn push_part(&mut self, part: &DocumentText) {
        if part.truncated {
            self.any_truncated = true;
        }
        if part.total_chars > 0 {
            if self.had_nonempty_total {
                self.total_chars = self.total_chars.saturating_add(1);
            }
            self.had_nonempty_total = true;
            self.total_chars = self.total_chars.saturating_add(part.total_chars);
        }
        if part.text.is_empty() {
            return;
        }
        if !self.text.is_empty() && self.returned_chars < self.char_budget {
            self.text.push('\n');
            self.returned_chars += 1;
        }
        for ch in part.text.chars() {
            if self.returned_chars >= self.char_budget {
                break;
            }
            self.text.push(ch);
            self.returned_chars += 1;
        }
    }
}

fn query_inspect_paragraphs(
    client: &mut DocxClient,
    args: &InspectArgs,
) -> Result<ParagraphPage, ApiError> {
    let story = args.story.unwrap_or(InspectStory::Body);
    match story {
        InspectStory::Body | InspectStory::Footnotes | InspectStory::Endnotes => client
            .get_paragraphs(ParagraphQueryOptions {
                story: Some(single_story_scope(story)),
                offset: args.offset,
                limit: args.limit,
                include_runs: args.include_runs,
            }),
        InspectStory::Headers | InspectStory::Footers | InspectStory::All => {
            let scopes = collect_multi_story_scopes(client, story)?;
            aggregate_paragraph_scopes(client, scopes, args)
        }
    }
}

fn aggregate_paragraph_scopes(
    client: &mut DocxClient,
    scopes: Vec<StoryScope>,
    args: &InspectArgs,
) -> Result<ParagraphPage, ApiError> {
    if scopes.len() == 1 {
        let scope = scopes.into_iter().next();
        return client.get_paragraphs(ParagraphQueryOptions {
            story: scope,
            offset: args.offset,
            limit: args.limit,
            include_runs: args.include_runs,
        });
    }

    let req_offset = args.offset.unwrap_or(0);
    let req_limit = args
        .limit
        .unwrap_or(DEFAULT_PARAGRAPH_LIMIT)
        .min(MAX_PARAGRAPH_LIMIT);
    let mut paragraphs: Vec<ParagraphInfo> = Vec::new();
    let mut total_paragraphs = 0usize;
    let mut byte_truncated = false;

    for scope in scopes {
        if paragraphs.len() >= req_limit {
            let count_only = client.get_paragraphs(ParagraphQueryOptions {
                story: Some(scope),
                offset: Some(0),
                limit: Some(0),
                include_runs: false,
            })?;
            total_paragraphs = total_paragraphs.saturating_add(count_only.total_paragraphs);
            continue;
        }

        let local_offset = req_offset.saturating_sub(total_paragraphs);
        let (scope_total, scope_truncated) = fetch_scope_paragraphs(
            client,
            &scope,
            local_offset,
            req_limit.saturating_sub(paragraphs.len()),
            args.include_runs,
            &mut paragraphs,
        )?;
        total_paragraphs = total_paragraphs.saturating_add(scope_total);
        byte_truncated |= scope_truncated;
    }

    let truncated =
        byte_truncated || total_paragraphs > req_offset.saturating_add(paragraphs.len());
    Ok(ParagraphPage {
        paragraphs,
        total_paragraphs,
        offset: req_offset,
        limit: req_limit,
        truncated,
    })
}

fn fetch_scope_paragraphs(
    client: &mut DocxClient,
    scope: &StoryScope,
    mut local_offset: usize,
    mut remaining: usize,
    include_runs: bool,
    out: &mut Vec<ParagraphInfo>,
) -> Result<(usize, bool), ApiError> {
    let first = client.get_paragraphs(ParagraphQueryOptions {
        story: Some(scope.clone()),
        offset: Some(local_offset),
        limit: Some(remaining),
        include_runs,
    })?;
    let scope_total = first.total_paragraphs;
    if local_offset >= scope_total || remaining == 0 {
        return Ok((scope_total, false));
    }

    let mut page = first;
    loop {
        let count = page.paragraphs.len();
        out.extend(page.paragraphs);
        remaining = remaining.saturating_sub(count);
        local_offset = local_offset.saturating_add(count);
        if remaining == 0 || local_offset >= scope_total || !page.truncated {
            let byte_capped = count == 0 && page.truncated && remaining > 0;
            return Ok((scope_total, byte_capped));
        }
        if count == 0 {
            return Ok((scope_total, true));
        }
        page = client.get_paragraphs(ParagraphQueryOptions {
            story: Some(scope.clone()),
            offset: Some(local_offset),
            limit: Some(remaining),
            include_runs,
        })?;
    }
}

fn write_human_inspect_output<W: Write, E: Write>(
    out: &mut W,
    err: &mut E,
    output: &InspectOutput,
) -> ExitCode {
    if let Err(io_err) = write_human_sections(out, output).and_then(|()| out.flush()) {
        let _ = writeln!(err, "rocx-cli inspect: failed to write output: {io_err}");
        return ExitCode::IoOrConnection;
    }
    ExitCode::Success
}

fn write_human_sections<W: Write>(out: &mut W, output: &InspectOutput) -> std::io::Result<()> {
    if let Some(summary) = &output.summary {
        write_summary_section(out, summary)?;
    }
    if let Some(text) = &output.text {
        write_text_section(out, text)?;
    }
    if let Some(paragraphs) = &output.paragraphs {
        write_paragraphs_section(out, paragraphs)?;
    }
    if let Some(tables) = &output.tables {
        write_tables_section(out, tables)?;
    }
    if let Some(outline) = &output.outline {
        write_outline_section(out, outline)?;
    }
    if let Some(selection) = &output.selection {
        write_selection_section(out, selection)?;
    }
    if let Some(zotero) = &output.zotero {
        writeln!(
            out,
            "[zotero] prefs={} style={} locale={} citations={} bibliography={}",
            zotero.has_prefs,
            zotero.style_id.as_deref().unwrap_or("-"),
            zotero.locale.as_deref().unwrap_or("-"),
            zotero.citation_count,
            zotero.has_bibliography
        )?;
    }
    Ok(())
}

fn write_summary_section<W: Write>(out: &mut W, summary: &DocumentSummary) -> std::io::Result<()> {
    writeln!(out, "[summary]")?;
    writeln!(
        out,
        "documentId={} revision={} dirty={} pages={} paragraphs={} tables={} words={}",
        summary.document_id,
        summary.revision.0,
        summary.dirty,
        summary.page_count,
        summary.paragraph_count,
        summary.table_count,
        summary.word_count.words
    )
}

fn write_text_section<W: Write>(out: &mut W, text: &DocumentText) -> std::io::Result<()> {
    writeln!(
        out,
        "[text] chars={}/{} truncated={}",
        text.returned_chars, text.total_chars, text.truncated
    )?;
    if !text.text.is_empty() {
        writeln!(out, "{}", text.text)?;
    }
    Ok(())
}

fn write_paragraphs_section<W: Write>(out: &mut W, page: &ParagraphPage) -> std::io::Result<()> {
    writeln!(
        out,
        "[paragraphs] offset={} limit={} total={} truncated={}",
        page.offset, page.limit, page.total_paragraphs, page.truncated
    )?;
    for para in &page.paragraphs {
        writeln!(
            out,
            "#{index} (id={id}, style={style}): {text}",
            index = para.index,
            id = para.node_id.0,
            style = para.style_id.as_deref().unwrap_or("-"),
            text = para.text
        )?;
    }
    Ok(())
}

fn write_tables_section<W: Write>(out: &mut W, page: &TablePage) -> std::io::Result<()> {
    writeln!(
        out,
        "[tables] offset={} limit={} total={} truncated={}",
        page.offset, page.limit, page.total_tables, page.truncated
    )?;
    for tbl in &page.tables {
        writeln!(
            out,
            "table #{} (id={}, {}x{}, truncated={})",
            tbl.index, tbl.node_id.0, tbl.row_count, tbl.col_count, tbl.cells_truncated
        )?;
    }
    Ok(())
}

fn write_outline_section<W: Write>(out: &mut W, outline: &OutlineResult) -> std::io::Result<()> {
    writeln!(
        out,
        "[outline] total={} truncated={}",
        outline.total_entries, outline.truncated
    )?;
    for entry in &outline.entries {
        writeln!(
            out,
            "H{} (p={}): {}",
            entry.level, entry.paragraph_index, entry.text
        )?;
    }
    Ok(())
}

fn write_selection_section<W: Write>(out: &mut W, sel: &SelectionInfo) -> std::io::Result<()> {
    writeln!(
        out,
        "[selection] part={} collapsed={} anchor=({:?}, {}) focus=({:?}, {})",
        sel.part_id.as_str(),
        sel.is_collapsed,
        sel.anchor_paragraph_index,
        sel.anchor_offset,
        sel.focus_paragraph_index,
        sel.focus_offset
    )
}

#[cfg(test)]
mod tests;
