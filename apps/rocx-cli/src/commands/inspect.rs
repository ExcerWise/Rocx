//! Handler for `rocx-cli inspect`.

use std::io::Write;

use rocx_api::{
    ApiError, DocumentSummary, DocumentText, DocxClient, MarkupViewMode, NoteKind, OoxmlPackage,
    OutlineResult, ParagraphInfo, ParagraphPage, ParagraphQueryOptions, PartId, SelectionInfo,
    StoryScope, TablePage, TableQueryOptions, TextQueryOptions,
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
    let summary = want_summary
        .then(|| client.document_summary())
        .transpose()?;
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

    Ok(InspectOutput {
        summary,
        text,
        paragraphs,
        tables,
        outline,
        selection,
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
mod tests {
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicU64, Ordering};

    use rocx_store::{
        CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_ENDNOTES, CONTENT_TYPE_FOOTER,
        CONTENT_TYPE_FOOTNOTES, CONTENT_TYPE_HEADER, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS,
        CONTENT_TYPE_STYLES, OPC_CONTENT_TYPES_NS, OPC_RELS_NS, REL_TYPE_ENDNOTES, REL_TYPE_FOOTER,
        REL_TYPE_FOOTNOTES, REL_TYPE_HEADER, REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_SETTINGS,
        REL_TYPE_STYLES, WML_NS, write_zip_deterministic,
    };
    use serde_json::Value;

    use super::{
        REL_TYPE_ENDNOTES as LOCAL_ENDNOTES, REL_TYPE_FOOTER as LOCAL_FOOTER,
        REL_TYPE_FOOTNOTES as LOCAL_FOOTNOTES, REL_TYPE_HEADER as LOCAL_HEADER,
    };
    use crate::{ExitCode, run_args_with_io};

    static TEMP_SEQ: AtomicU64 = AtomicU64::new(1);

    struct TempDirGuard(PathBuf);

    impl TempDirGuard {
        fn new(prefix: &str) -> Self {
            let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
            let dir = std::env::temp_dir().join(format!(
                "rust_docx_cli_inspect_{prefix}_{}_{}",
                std::process::id(),
                seq
            ));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).expect("create temp dir");
            Self(dir)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TempDirGuard {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn args(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| (*s).to_owned()).collect()
    }

    fn write_sample_docx(path: &Path) {
        let ct = format!(
            r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/><Override PartName="/word/header1.xml" ContentType="{CONTENT_TYPE_HEADER}"/><Override PartName="/word/footer1.xml" ContentType="{CONTENT_TYPE_FOOTER}"/><Override PartName="/word/footnotes.xml" ContentType="{CONTENT_TYPE_FOOTNOTES}"/><Override PartName="/word/endnotes.xml" ContentType="{CONTENT_TYPE_ENDNOTES}"/></Types>"#
        );
        let root_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
        );
        let doc_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/><Relationship Id="rId3" Type="{REL_TYPE_HEADER}" Target="header1.xml"/><Relationship Id="rId4" Type="{REL_TYPE_FOOTER}" Target="footer1.xml"/><Relationship Id="rId5" Type="{REL_TYPE_FOOTNOTES}" Target="footnotes.xml"/><Relationship Id="rId6" Type="{REL_TYPE_ENDNOTES}" Target="endnotes.xml"/></Relationships>"#
        );
        let styles = format!(
            r#"<w:styles xmlns:w="{WML_NS}">
              <w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style>
              <w:style w:type="paragraph" w:styleId="Heading1"><w:name w:val="heading 1"/><w:pPr><w:outlineLvl w:val="0"/></w:pPr></w:style>
            </w:styles>"#
        );
        let doc_xml = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body>
              <w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:t>Heading One</w:t></w:r></w:p>
              <w:p><w:r><w:rPr><w:b/></w:rPr><w:t>Body Paragraph</w:t></w:r></w:p>
              <w:tbl><w:tr><w:tc><w:p><w:r><w:t>Cell00</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>Cell01</w:t></w:r></w:p></w:tc></w:tr></w:tbl>
              <w:p><w:r><w:t>Tail Paragraph</w:t></w:r></w:p>
            </w:body></w:document>"#
        );
        let header_xml = format!(
            r#"<w:hdr xmlns:w="{WML_NS}"><w:p><w:r><w:t>HeaderText</w:t></w:r></w:p></w:hdr>"#
        );
        let footer_xml = format!(
            r#"<w:ftr xmlns:w="{WML_NS}"><w:p><w:r><w:t>FooterText</w:t></w:r></w:p></w:ftr>"#
        );
        let footnotes_xml = format!(
            r#"<w:footnotes xmlns:w="{WML_NS}"><w:footnote w:id="1"><w:p><w:r><w:t>FootnoteText</w:t></w:r></w:p></w:footnote></w:footnotes>"#
        );
        let endnotes_xml = format!(
            r#"<w:endnotes xmlns:w="{WML_NS}"><w:endnote w:id="1"><w:p><w:r><w:t>EndnoteText</w:t></w:r></w:p></w:endnote></w:endnotes>"#
        );
        let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
        let bytes = write_zip_deterministic(&[
            ("[Content_Types].xml".to_owned(), ct.as_bytes()),
            ("_rels/.rels".to_owned(), root_rels.as_bytes()),
            (
                "word/_rels/document.xml.rels".to_owned(),
                doc_rels.as_bytes(),
            ),
            ("word/document.xml".to_owned(), doc_xml.as_bytes()),
            ("word/styles.xml".to_owned(), styles.as_bytes()),
            ("word/settings.xml".to_owned(), settings.as_bytes()),
            ("word/header1.xml".to_owned(), header_xml.as_bytes()),
            ("word/footer1.xml".to_owned(), footer_xml.as_bytes()),
            ("word/footnotes.xml".to_owned(), footnotes_xml.as_bytes()),
            ("word/endnotes.xml".to_owned(), endnotes_xml.as_bytes()),
        ])
        .expect("zip bytes");
        std::fs::write(path, bytes).expect("write sample.docx");
    }

    fn assert_default_and_story_text(doc_str: &str) {
        let mut out = Vec::new();
        let mut err = Vec::new();
        let default_code = run_args_with_io(
            args(&["rocx-cli", "inspect", doc_str, "--json"]),
            &mut out,
            &mut err,
        );
        assert_eq!(default_code, ExitCode::Success);
        assert!(err.is_empty());
        let summary_json: Value = serde_json::from_slice(&out).expect("summary json");
        assert!(summary_json.get("summary").is_some());
        assert!(summary_json.get("text").is_none());

        out.clear();
        err.clear();
        let fn_code = run_args_with_io(
            args(&[
                "rocx-cli",
                "inspect",
                doc_str,
                "--text",
                "--story",
                "footnotes",
                "--max-chars",
                "8",
                "--json",
            ]),
            &mut out,
            &mut err,
        );
        assert_eq!(fn_code, ExitCode::Success);
        let fn_json: Value = serde_json::from_slice(&out).expect("footnote json");
        assert_eq!(fn_json["text"]["text"], "Footnote");
        assert_eq!(fn_json["text"]["truncated"], true);

        for (story, expected) in [
            ("headers", "HeaderText"),
            ("footers", "FooterText"),
            ("endnotes", "EndnoteText"),
            ("all", "HeaderText"),
        ] {
            out.clear();
            err.clear();
            let code = run_args_with_io(
                args(&[
                    "rocx-cli", "inspect", doc_str, "--text", "--story", story, "--json",
                ]),
                &mut out,
                &mut err,
            );
            assert_eq!(code, ExitCode::Success);
            let parsed: Value = serde_json::from_slice(&out).expect("story json");
            let text = parsed["text"]["text"].as_str().expect("text string");
            assert!(text.contains(expected), "story `{story}` text: `{text}`");
        }
    }

    fn assert_combined_and_paginated_projections(doc_str: &str) {
        let mut out = Vec::new();
        let mut err = Vec::new();
        let all_code = run_args_with_io(
            args(&[
                "rocx-cli",
                "inspect",
                doc_str,
                "--summary",
                "--text",
                "--paragraphs",
                "--tables",
                "--outline",
                "--selection",
                "--offset",
                "1",
                "--limit",
                "1",
                "--include-runs",
                "--json",
            ]),
            &mut out,
            &mut err,
        );
        assert_eq!(all_code, ExitCode::Success);
        assert!(err.is_empty());
        let all_json: Value = serde_json::from_slice(&out).expect("combined json");
        assert!(all_json["summary"].is_object());
        assert!(all_json["text"]["text"].as_str().is_some());
        assert_eq!(
            all_json["paragraphs"]["paragraphs"]
                .as_array()
                .expect("paras")
                .len(),
            1
        );
        assert_eq!(
            all_json["paragraphs"]["paragraphs"][0]["text"],
            "Body Paragraph"
        );
        assert_eq!(
            all_json["paragraphs"]["paragraphs"][0]["runs"][0]["bold"],
            true
        );
        assert_eq!(all_json["tables"]["totalTables"], 1);
        assert_eq!(all_json["outline"]["entries"][0]["text"], "Heading One");
        assert_eq!(all_json["selection"]["isCollapsed"], true);

        out.clear();
        err.clear();
        let all_paras_code = run_args_with_io(
            args(&[
                "rocx-cli",
                "inspect",
                doc_str,
                "--paragraphs",
                "--story",
                "all",
                "--offset",
                "5",
                "--limit",
                "2",
                "--json",
            ]),
            &mut out,
            &mut err,
        );
        assert_eq!(all_paras_code, ExitCode::Success);
        let all_paras_json: Value = serde_json::from_slice(&out).expect("all paras json");
        assert_eq!(all_paras_json["paragraphs"]["offset"], 5);
        assert_eq!(all_paras_json["paragraphs"]["totalParagraphs"], 9);
        assert_eq!(
            all_paras_json["paragraphs"]["paragraphs"][0]["text"],
            "HeaderText"
        );
        assert_eq!(
            all_paras_json["paragraphs"]["paragraphs"][1]["text"],
            "FooterText"
        );
    }

    fn assert_human_and_sandbox_denial(doc_str: &str) {
        let mut out = Vec::new();
        let mut err = Vec::new();
        let human_code = run_args_with_io(
            args(&[
                "rocx-cli",
                "inspect",
                doc_str,
                "--summary",
                "--text",
                "--paragraphs",
                "--tables",
                "--outline",
                "--selection",
            ]),
            &mut out,
            &mut err,
        );
        assert_eq!(human_code, ExitCode::Success);
        assert!(err.is_empty());
        let human = String::from_utf8(out).expect("utf8 human output");
        for section in [
            "[summary]",
            "[text]",
            "[paragraphs]",
            "[tables]",
            "[outline]",
            "[selection]",
        ] {
            assert!(human.contains(section), "missing {section}");
        }

        let mut denied_out = Vec::new();
        let mut denied_err = Vec::new();
        let denied_code = run_args_with_io(
            args(&[
                "rocx-cli",
                "inspect",
                doc_str,
                "--automation-confined",
                "--json",
            ]),
            &mut denied_out,
            &mut denied_err,
        );
        assert_eq!(denied_code, ExitCode::SecurityOrAuth);
        assert!(denied_out.is_empty());
        assert!(!denied_err.is_empty());
    }

    #[test]
    fn inspects_summary_text_paragraphs_tables_outline_selection_and_json_cleanly() {
        assert_eq!(LOCAL_HEADER, REL_TYPE_HEADER);
        assert_eq!(LOCAL_FOOTER, REL_TYPE_FOOTER);
        assert_eq!(LOCAL_FOOTNOTES, REL_TYPE_FOOTNOTES);
        assert_eq!(LOCAL_ENDNOTES, REL_TYPE_ENDNOTES);

        let temp = TempDirGuard::new("all_projections");
        let doc_path = temp.path().join("sample.docx");
        write_sample_docx(&doc_path);
        let doc_str = doc_path.to_string_lossy().into_owned();

        assert_default_and_story_text(&doc_str);
        assert_combined_and_paginated_projections(&doc_str);
        assert_human_and_sandbox_denial(&doc_str);
    }
}
