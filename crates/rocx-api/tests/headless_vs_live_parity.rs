#![forbid(unsafe_code)]

//! External Milestone 9 integration suite pinning headless vs live `ControlServer` parity,
//! 1 MiB query truncation & pagination, and fail-closed `control-key.*` auto-discovery.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

use rocx_api::{
    ApiConfig, ApiError, ApplyRedactionsResult, AuthorIdentity, BackendKind, ChangeInventoryResult,
    CommandError, CommandId, CommandInfo, CommandOutcome, CommandRequest, CommentThreadInfo,
    ConnectOptions, ControlClient, ControlErrorCode, ControlKeyError, ConvertFormat,
    ConvertOptions, DocumentSummary, DocumentText, DocxClient, EditorSession, FindParams,
    FindResult, FormatId, Locale, MarkupFilter, MarkupViewMode, MergeConflictPolicy,
    MergeDocumentsParams, NodeId, NoteKind, OoxmlPackage, OutlineResult, ParagraphAlign,
    ParagraphPage, ParagraphQueryOptions, PartId, PathSandbox, PrintJobPlanParams,
    PrintJobPlanResult, PrinterInfo, PrivacyScrubOptions, ProofIssue, RedactionPageRect,
    RedactionPdfOptions, RedactionStyle, RemoteCanExecuteState, ReplaceParams, ResourceLimits,
    RevisionId, RevisionKind, ScriptRunOptions, ScriptRunReport, SelectionInfo, SessionSnapshot,
    SetSelectionParams, StoryScope, StyleEntry, TablePage, TableQueryOptions, TextQueryOptions,
    VersionKind, VersionListResult, VersionStore, WordCountStats, convert_bytes, parse_script_json,
    run_script,
};
use rocx_commands::{
    ControlServer, ControlServerConfig, MAX_QUERY_RESPONSE_BYTES, MAX_QUERY_TABLE_CELLS,
    MAX_QUERY_TEXT_CHARS, QueuedDocumentHost, SessionConfig,
};
use rocx_control_key::ControlKeyGuard;
use rocx_store::{WML_NS, read_zip_bounded, validate_package_invariants, write_zip_deterministic};
use rocx_versioning::VersionStoreConfig;
use serde_json::json;

static TEMP_SEQ: AtomicU64 = AtomicU64::new(1);

struct TempDirGuard(PathBuf);

impl TempDirGuard {
    fn new(prefix: &str) -> Self {
        let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "rust_docx_m9_parity_{prefix}_{}_{}",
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

struct LivePump {
    running: Arc<AtomicBool>,
    server: ControlServer,
    pump: Option<std::thread::JoinHandle<()>>,
}

impl LivePump {
    fn start(profile_dir: &Path, instance_id: &str, session: EditorSession) -> (Self, u16) {
        let (host_client, mut inbox) = QueuedDocumentHost::pair(64);
        let running = Arc::new(AtomicBool::new(true));
        let flag = Arc::clone(&running);
        let pump = std::thread::spawn(move || {
            let mut active = session;
            while flag.load(Ordering::Acquire) {
                if inbox.drain_on_main_thread(&mut active) == 0 {
                    std::thread::sleep(Duration::from_millis(2));
                }
            }
            inbox.drain_on_main_thread(&mut active);
        });
        let server = ControlServer::start_with_client(
            ControlServerConfig {
                bind_host: "127.0.0.1".to_owned(),
                bind_port: 0,
                profile_dir: profile_dir.to_path_buf(),
                instance_id: instance_id.to_owned(),
                ..ControlServerConfig::default()
            },
            host_client,
        )
        .expect("start ControlServer");
        let port = server.local_addr().port();
        (
            Self {
                running,
                server,
                pump: Some(pump),
            },
            port,
        )
    }
}

impl Drop for LivePump {
    fn drop(&mut self) {
        self.server.stop();
        self.running.store(false, Ordering::Release);
        if let Some(handle) = self.pump.take() {
            let _ = handle.join();
        }
    }
}

struct ParityTrace {
    can_bold: RemoteCanExecuteState,
    can_missing: RemoteCanExecuteState,
    doc_commands: Vec<CommandInfo>,
    styles: Vec<StyleEntry>,
    surrogate_sel: SelectionInfo,
    spelling_issues: Vec<ProofIssue>,
    find_result: FindResult,
    text_snapshot: DocumentText,
    paragraphs_snapshot: ParagraphPage,
    tables_snapshot: TablePage,
    outline_snapshot: OutlineResult,
    word_count_snapshot: WordCountStats,
    summary_snapshot: DocumentSummary,
    selection_snapshot: SelectionInfo,
    versions_list: VersionListResult,
    restored_text: DocumentText,
    dry_run_report: ScriptRunReport,
    live_script_report: ScriptRunReport,
    after_script_text: DocumentText,
    comments: Vec<CommentThreadInfo>,
    changes_inventory: ChangeInventoryResult,
    all_markup_text: DocumentText,
    all_markup_paras: ParagraphPage,
    no_markup_text: DocumentText,
    original_text: DocumentText,
    final_text: DocumentText,
    saved_path: PathBuf,
}

fn build_parity_session_config(sandbox: PathSandbox, versions_root: &Path) -> SessionConfig {
    let store = Arc::new(
        VersionStore::new(VersionStoreConfig::with_versions_root(versions_root))
            .expect("create VersionStore"),
    );
    SessionConfig {
        sandbox,
        version_store: Some(store),
        author: AuthorIdentity::new("Alice", Some("A")).expect("author"),
        ..SessionConfig::default()
    }
}

fn setup_document_content_and_formatting(
    client: &mut DocxClient,
) -> (Vec<StyleEntry>, SelectionInfo) {
    client
        .execute_json(
            "style.create",
            json!({
                "styleId": "Heading1",
                "name": "heading 1",
                "kind": "paragraph",
                "basedOn": "Normal",
                "qFormat": true,
                "pPr": [{ "local_name": "outlineLvl", "attributes": { "val": "0" } }],
            }),
        )
        .expect("create Heading1 style");
    let styles = client.list_styles().expect("list_styles");
    assert!(styles.iter().any(|s| s.style_id == "Normal"));
    assert!(styles.iter().any(|s| s.style_id == "Heading1"));

    client.insert_text("Executive Title").expect("insert title");
    client.apply_style("Heading1").expect("apply Heading1");
    client
        .set_alignment(ParagraphAlign::Center)
        .expect("center title");
    client.split_paragraph().expect("split paragraph");
    client.apply_style("Normal").expect("apply Normal");

    client
        .insert_text("Alpha 😀🚀 beta teh alpha target ")
        .expect("insert body");
    client
        .insert_hyperlink("https://example.org/spec", Some("SpecLink"))
        .expect("insert hyperlink");

    client
        .set_selection(SetSelectionParams::range_in_paragraph(1, 0, 5))
        .expect("select Alpha");
    client.set_bold(Some(true)).expect("set_bold");
    client.set_italic(Some(true)).expect("set_italic");
    client.set_underline(Some(true)).expect("set_underline");
    client.set_font_family("Calibri").expect("set_font_family");
    client.set_font_size(13.5).expect("set_font_size");
    client.set_text_color("#224466").expect("set_text_color");

    // Odd UTF-16 offset `7` inside "Alpha 😀🚀" lands mid-surrogate of 😀 (6..8) -> clamps to 6;
    // odd offset `9` lands mid-surrogate of 🚀 (8..10) -> clamps to 8 before extending to 10.
    let mid_clamped = client
        .set_selection(SetSelectionParams::range_in_paragraph(1, 7, 9))
        .expect("set_selection mid-surrogate");
    assert_eq!(mid_clamped.anchor_offset, 6);
    assert_eq!(mid_clamped.focus_offset, 8);
    assert_eq!(
        client
            .get_selection()
            .expect("get mid-surrogate selection")
            .selected_text,
        "😀"
    );

    let clamped = client
        .set_selection(SetSelectionParams::range_in_paragraph(1, 7, 10))
        .expect("set_selection surrogate");
    assert_eq!(clamped.anchor_offset, 6);
    assert_eq!(clamped.focus_offset, 10);
    let surrogate_sel = client.get_selection().expect("get surrogate selection");
    assert_eq!(surrogate_sel.selected_text, "😀🚀");

    (styles, surrogate_sel)
}

fn exercise_search_tables_and_queries(
    client: &mut DocxClient,
) -> (
    Vec<ProofIssue>,
    FindResult,
    DocumentText,
    ParagraphPage,
    TablePage,
    OutlineResult,
    WordCountStats,
    DocumentSummary,
    SelectionInfo,
) {
    let spelling_issues = client.check_spelling().expect("check_spelling");
    assert!(!spelling_issues.is_empty());

    let find_result = client.find(FindParams::new("alpha")).expect("find alpha");
    assert_eq!(find_result.total_matches, 2);

    let rep = client
        .replace(&ReplaceParams::new("teh", "the"))
        .expect("replace teh");
    assert!(rep.changed);
    let rep_all = client
        .replace_all(&ReplaceParams::new("alpha", "gamma"))
        .expect("replace_all alpha");
    assert!(rep_all.changed);

    let para1_len = client
        .get_paragraphs(ParagraphQueryOptions {
            story: None,
            offset: Some(1),
            limit: Some(1),
            include_runs: false,
        })
        .expect("para1 len")
        .paragraphs[0]
        .utf16_len;
    client
        .set_selection(SetSelectionParams::at_paragraph(
            1,
            u32::try_from(para1_len).unwrap_or(u32::MAX),
        ))
        .expect("caret end of para 1");
    client.insert_table(2, 3).expect("insert_table");
    client.insert_text("Cell00").expect("fill table cell");

    let text_snapshot = client
        .get_text(TextQueryOptions::default())
        .expect("get_text");
    let paragraphs_snapshot = client
        .get_paragraphs(ParagraphQueryOptions {
            story: None,
            offset: Some(0),
            limit: Some(20),
            include_runs: true,
        })
        .expect("get_paragraphs");
    let tables_snapshot = client
        .get_tables(TableQueryOptions::default())
        .expect("get_tables");
    let outline_snapshot = client.get_outline(None).expect("get_outline");
    let word_count_snapshot = client.word_count().expect("word_count");
    let summary_snapshot = client.document_summary().expect("document_summary");
    let selection_snapshot = client.get_selection().expect("get_selection");

    (
        spelling_issues,
        find_result,
        text_snapshot,
        paragraphs_snapshot,
        tables_snapshot,
        outline_snapshot,
        word_count_snapshot,
        summary_snapshot,
        selection_snapshot,
    )
}

fn exercise_versions_and_scripts(
    client: &mut DocxClient,
    doc_path: &Path,
) -> (
    VersionListResult,
    DocumentText,
    ScriptRunReport,
    ScriptRunReport,
    DocumentText,
) {
    let saved = client.save_as(doc_path).expect("save_as");
    assert_eq!(saved, std::fs::canonicalize(doc_path).expect("canon saved"));
    let named = client
        .save_named_version("Baseline v1")
        .expect("save_named_version");
    assert_eq!(named.kind, VersionKind::Named);
    assert!(named.pinned);

    client
        .set_selection(SetSelectionParams::at_paragraph(1, 0))
        .expect("caret para 1 start");
    client.insert_text("TempEdit ").expect("temp edit");
    let versions_list = client.list_versions().expect("list_versions");
    assert!(
        versions_list
            .versions
            .iter()
            .any(|v| v.version_id == named.version_id)
    );

    let restored = client
        .restore_version_into_current(&named.version_id)
        .expect("restore_version_into_current");
    assert_eq!(
        restored.safety_snapshot.as_ref().map(|s| s.kind),
        Some(VersionKind::PreRestore)
    );
    let restored_text = client
        .get_text(TextQueryOptions::default())
        .expect("restored text");
    assert!(!restored_text.text.contains("TempEdit"));

    let script = parse_script_json(
        br#"{
            "version": 1,
            "steps": [
                { "id": "sel", "command": "doc.setSelection", "params": { "paragraphIndex": 1, "anchorOffset": 0 } },
                { "id": "ins", "command": "edit.insertText", "params": { "text": "Scripted " } },
                { "id": "wc", "command": "doc.wordCount", "params": {} }
            ]
        }"#,
    )
    .expect("parse script");

    let rev_before_dry = client.snapshot().expect("snap before dry").revision;
    let dry_run_report = run_script(
        client,
        &script,
        &ScriptRunOptions {
            stop_on_error: true,
            dry_run: true,
            request_id_prefix: None,
        },
    )
    .expect("dry_run script");
    assert_eq!(dry_run_report.executed, 0);
    assert_eq!(dry_run_report.succeeded, 3);
    assert_eq!(
        client.snapshot().expect("snap after dry").revision,
        rev_before_dry
    );

    let live_script_report =
        run_script(client, &script, &ScriptRunOptions::default()).expect("execute script");
    assert_eq!(live_script_report.executed, 3);
    assert_eq!(live_script_report.succeeded, 3);
    assert_eq!(live_script_report.failed, 0);
    assert_eq!(live_script_report.skipped, 0);
    assert!(live_script_report.results[0].request_id.is_some());
    assert!(live_script_report.results[1].request_id.is_some());
    assert_eq!(live_script_report.results[2].request_id, None);
    let after_script_text = client
        .get_text(TextQueryOptions::default())
        .expect("after script text");
    assert!(after_script_text.text.contains("Scripted "));

    (
        versions_list,
        restored_text,
        dry_run_report,
        live_script_report,
        after_script_text,
    )
}

fn exercise_comments_and_tracked_markup(
    client: &mut DocxClient,
) -> (
    Vec<CommentThreadInfo>,
    ChangeInventoryResult,
    DocumentText,
    ParagraphPage,
    DocumentText,
    DocumentText,
    DocumentText,
) {
    client
        .set_selection(SetSelectionParams::range_in_paragraph(0, 0, 9))
        .expect("select Executive");
    let created = client
        .create_comment("Verify heading")
        .expect("create_comment");
    client
        .reply_comment(&created.root.id, "Confirmed")
        .expect("reply_comment");
    let comments = client.list_comments().expect("list_comments");
    assert_eq!(comments.len(), 1);
    assert_eq!(comments[0].replies.len(), 1);

    client
        .set_track_changes(true)
        .expect("enable track changes");
    client
        .set_selection(SetSelectionParams::at_paragraph(1, 0))
        .expect("caret para 1 start");
    client.insert_text("Tracked ").expect("tracked insert");
    client
        .set_selection(SetSelectionParams::range_in_paragraph(1, 8, 17))
        .expect("select Scripted ");
    client.delete_backward().expect("tracked delete");

    let changes_inventory = client.list_changes().expect("list_changes");
    assert_eq!(changes_inventory.changes.len(), 2);
    assert!(
        changes_inventory
            .changes
            .iter()
            .any(|c| c.kind == RevisionKind::Insertion)
    );
    assert!(
        changes_inventory
            .changes
            .iter()
            .any(|c| c.kind == RevisionKind::Deletion)
    );

    client
        .set_markup_mode(MarkupViewMode::AllMarkup)
        .expect("AllMarkup");
    let all_markup_text = client
        .get_text(TextQueryOptions::default())
        .expect("AllMarkup text");
    let all_markup_paras = client
        .get_paragraphs(ParagraphQueryOptions {
            include_runs: true,
            ..ParagraphQueryOptions::default()
        })
        .expect("AllMarkup paras");

    client
        .set_markup_mode(MarkupViewMode::NoMarkup)
        .expect("NoMarkup");
    let no_markup_text = client
        .get_text(TextQueryOptions::default())
        .expect("NoMarkup text");

    client
        .set_markup_mode(MarkupViewMode::Original)
        .expect("Original");
    let original_text = client
        .get_text(TextQueryOptions::default())
        .expect("Original text");
    assert_ne!(all_markup_text.text, no_markup_text.text);
    assert_ne!(no_markup_text.text, original_text.text);

    client
        .set_markup_mode(MarkupViewMode::AllMarkup)
        .expect("restore AllMarkup");
    client
        .set_markup_filter(&MarkupFilter::default())
        .expect("default filter");
    client
        .accept_all_changes(false)
        .expect("accept_all_changes");
    client
        .set_track_changes(false)
        .expect("disable track changes");

    let final_text = client
        .get_text(TextQueryOptions::default())
        .expect("final text");

    (
        comments,
        changes_inventory,
        all_markup_text,
        all_markup_paras,
        no_markup_text,
        original_text,
        final_text,
    )
}

fn run_parity_workflow(client: &mut DocxClient, doc_path: &Path) -> ParityTrace {
    let can_bold = client.can_execute("text.bold").expect("can_execute bold");
    let can_missing = client
        .can_execute("doc.doesNotExist")
        .expect("can_execute missing");
    let doc_commands = client
        .list_commands(Some("doc."))
        .expect("list doc commands");

    let (styles, surrogate_sel) = setup_document_content_and_formatting(client);
    let (
        spelling_issues,
        find_result,
        text_snapshot,
        paragraphs_snapshot,
        tables_snapshot,
        outline_snapshot,
        word_count_snapshot,
        summary_snapshot,
        selection_snapshot,
    ) = exercise_search_tables_and_queries(client);
    let (versions_list, restored_text, dry_run_report, live_script_report, after_script_text) =
        exercise_versions_and_scripts(client, doc_path);
    let (
        comments,
        changes_inventory,
        all_markup_text,
        all_markup_paras,
        no_markup_text,
        original_text,
        final_text,
    ) = exercise_comments_and_tracked_markup(client);

    let saved_path = client.save().expect("final save");
    assert_keep_standard_docx_on_disk(&saved_path);

    ParityTrace {
        can_bold,
        can_missing,
        doc_commands,
        styles,
        surrogate_sel,
        spelling_issues,
        find_result,
        text_snapshot,
        paragraphs_snapshot,
        tables_snapshot,
        outline_snapshot,
        word_count_snapshot,
        summary_snapshot,
        selection_snapshot,
        versions_list,
        restored_text,
        dry_run_report,
        live_script_report,
        after_script_text,
        comments,
        changes_inventory,
        all_markup_text,
        all_markup_paras,
        no_markup_text,
        original_text,
        final_text,
        saved_path,
    }
}

fn assert_keep_standard_docx_on_disk(path: &Path) {
    let bytes = std::fs::read(path).expect("read saved docx");
    let zip = read_zip_bounded(&bytes, &ResourceLimits::DEFAULT).expect("read zip bounded");
    assert!(
        !zip.entries.iter().any(|entry| {
            let lower = entry.key.to_ascii_lowercase();
            lower.contains("version") || lower.contains("customxml")
        }),
        "Keep-Standard violation in {}",
        path.display()
    );
    let (pkg, _) =
        OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).expect("parse saved docx");
    validate_package_invariants(&pkg).expect("validate package invariants");
}

fn assert_summary_parity(left: &DocumentSummary, right: &DocumentSummary) {
    assert_eq!(left.revision, right.revision);
    assert_eq!(left.dirty, right.dirty);
    assert_eq!(left.requires_save_as, right.requires_save_as);
    assert_eq!(left.opened_format_id, right.opened_format_id);
    assert_eq!(left.lossy_source, right.lossy_source);
    assert_eq!(left.track_revisions, right.track_revisions);
    assert_eq!(left.markup_mode, right.markup_mode);
    assert_eq!(left.page_count, right.page_count);
    assert_eq!(left.paragraph_count, right.paragraph_count);
    assert_eq!(left.table_count, right.table_count);
    assert_eq!(left.word_count, right.word_count);
    assert_eq!(left.outline, right.outline);
    assert_eq!(left.can_undo, right.can_undo);
    assert_eq!(left.can_redo, right.can_redo);
}

fn assert_comment_parity(left: &[CommentThreadInfo], right: &[CommentThreadInfo]) {
    assert_eq!(left.len(), right.len());
    for (a, b) in left.iter().zip(right.iter()) {
        assert_eq!(a.root.id, b.root.id);
        assert_eq!(a.root.para_id, b.root.para_id);
        assert_eq!(a.root.author, b.root.author);
        assert_eq!(a.root.initials, b.root.initials);
        assert_eq!(a.root.text, b.root.text);
        assert_eq!(a.replies.len(), b.replies.len());
        for (ra, rb) in a.replies.iter().zip(b.replies.iter()) {
            assert_eq!(ra.id, rb.id);
            assert_eq!(ra.para_id, rb.para_id);
            assert_eq!(ra.author, rb.author);
            assert_eq!(ra.text, rb.text);
        }
        assert_eq!(a.done, b.done);
        assert_eq!(a.anchored_part, b.anchored_part);
        assert_eq!(a.anchor_page, b.anchor_page);
        assert_eq!(a.anchor_y_pt, b.anchor_y_pt);
        assert_eq!(a.author_color, b.author_color);
    }
}

fn assert_changes_parity(left: &ChangeInventoryResult, right: &ChangeInventoryResult) {
    assert_eq!(left.reviewers, right.reviewers);
    assert_eq!(left.author_colors, right.author_colors);
    assert_eq!(left.active_change_id, right.active_change_id);
    assert_eq!(left.changes.len(), right.changes.len());
    for (a, b) in left.changes.iter().zip(right.changes.iter()) {
        assert_change_group_parity(a, b);
    }
}

fn assert_change_group_parity(a: &rocx_api::ChangeGroupInfo, b: &rocx_api::ChangeGroupInfo) {
    assert_eq!(a.group_id, b.group_id);
    assert_eq!(a.kind, b.kind);
    assert_eq!(a.author, b.author);
    assert_eq!(a.primary_part_id, b.primary_part_id);
    assert_eq!(a.primary_node_id, b.primary_node_id);
    assert_eq!(a.paragraph_id, b.paragraph_id);
    assert_eq!(a.revision_ids, b.revision_ids);
    assert_eq!(a.summary_text, b.summary_text);
    assert_eq!(a.locked, b.locked);
    assert_eq!(a.visible, b.visible);
    assert_eq!(a.author_color, b.author_color);
    assert_eq!(a.atoms.len(), b.atoms.len());
    for (aa, ab) in a.atoms.iter().zip(b.atoms.iter()) {
        assert_change_atom_parity(aa, ab);
    }
}

fn assert_change_atom_parity(aa: &rocx_api::ChangeAtomInfo, ab: &rocx_api::ChangeAtomInfo) {
    assert_eq!(aa.revision_id, ab.revision_id);
    assert_eq!(aa.part_id, ab.part_id);
    assert_eq!(aa.node_id, ab.node_id);
    assert_eq!(aa.paragraph_id, ab.paragraph_id);
    assert_eq!(aa.kind, ab.kind);
    assert_eq!(aa.author, ab.author);
    assert_eq!(aa.summary_text, ab.summary_text);
    assert_eq!(aa.locked, ab.locked);
}

fn assert_versions_parity(left: &VersionListResult, right: &VersionListResult) {
    assert_eq!(left.versions.len(), right.versions.len());
    for (a, b) in left.versions.iter().zip(right.versions.iter()) {
        assert_eq!(a.sha256_hex, b.sha256_hex);
        assert_eq!(a.byte_len, b.byte_len);
        assert_eq!(a.kind, b.kind);
        assert_eq!(a.pinned, b.pinned);
        assert_eq!(a.label, b.label);
        assert_eq!(a.author, b.author);
    }
}

fn assert_script_report_parity(left: &ScriptRunReport, right: &ScriptRunReport) {
    assert_eq!(left.total_steps, right.total_steps);
    assert_eq!(left.executed, right.executed);
    assert_eq!(left.succeeded, right.succeeded);
    assert_eq!(left.failed, right.failed);
    assert_eq!(left.skipped, right.skipped);
    assert_eq!(left.dry_run, right.dry_run);
    assert_eq!(left.results.len(), right.results.len());
    for (a, b) in left.results.iter().zip(right.results.iter()) {
        assert_eq!(a.step_index, b.step_index);
        assert_eq!(a.id, b.id);
        assert_eq!(a.command, b.command);
        assert_eq!(a.status, b.status);
        assert_eq!(a.request_id.is_some(), b.request_id.is_some());
        assert_eq!(a.revision, b.revision);
        assert_eq!(a.changed, b.changed);
        assert_eq!(a.data, b.data);
        assert_eq!(a.error_code, b.error_code);
        assert_eq!(a.reason_key, b.reason_key);
    }
}

fn assert_parity_traces_match(headless: &ParityTrace, live: &ParityTrace) {
    assert_eq!(headless.can_bold, live.can_bold);
    assert_eq!(headless.can_missing, live.can_missing);
    assert_eq!(headless.doc_commands, live.doc_commands);
    assert_eq!(headless.styles, live.styles);
    assert_eq!(headless.surrogate_sel, live.surrogate_sel);
    assert_eq!(headless.spelling_issues, live.spelling_issues);
    assert_eq!(headless.find_result, live.find_result);
    assert_eq!(headless.text_snapshot, live.text_snapshot);
    assert_eq!(headless.paragraphs_snapshot, live.paragraphs_snapshot);
    assert_eq!(headless.tables_snapshot, live.tables_snapshot);
    assert_eq!(headless.outline_snapshot, live.outline_snapshot);
    assert_eq!(headless.word_count_snapshot, live.word_count_snapshot);
    assert_summary_parity(&headless.summary_snapshot, &live.summary_snapshot);
    assert_eq!(headless.selection_snapshot, live.selection_snapshot);
    assert_versions_parity(&headless.versions_list, &live.versions_list);
    assert_eq!(headless.restored_text, live.restored_text);
    assert_script_report_parity(&headless.dry_run_report, &live.dry_run_report);
    assert_script_report_parity(&headless.live_script_report, &live.live_script_report);
    assert_eq!(headless.after_script_text, live.after_script_text);
    assert_comment_parity(&headless.comments, &live.comments);
    assert_changes_parity(&headless.changes_inventory, &live.changes_inventory);
    assert_eq!(headless.all_markup_text, live.all_markup_text);
    assert_eq!(headless.all_markup_paras, live.all_markup_paras);
    assert_eq!(headless.no_markup_text, live.no_markup_text);
    assert_eq!(headless.original_text, live.original_text);
    assert_eq!(headless.final_text, live.final_text);
    assert_ne!(headless.saved_path, live.saved_path);
}

#[test]
fn headless_and_live_window_match_across_edits_queries_styles_tables_and_review() {
    let temp = TempDirGuard::new("full_workflow");
    let headless_work = temp.path().join("headless_work");
    let headless_profile = headless_work.join("profile");
    let live_work = temp.path().join("live_work");
    let live_versions = temp.path().join("live_versions");
    let control_profile = temp.path().join("control_profile");
    for dir in [
        &headless_work,
        &headless_profile,
        &live_work,
        &live_versions,
        &control_profile,
    ] {
        std::fs::create_dir_all(dir).expect("create dir");
    }

    let headless_sandbox =
        PathSandbox::confined(vec![headless_work.clone()], vec![headless_work.clone()]);
    let mut headless = DocxClient::new_blank(ApiConfig {
        sandbox: headless_sandbox,
        author: Some(AuthorIdentity::new("Alice", Some("A")).expect("author")),
        version_profile_dir: Some(headless_profile),
        ..ApiConfig::default()
    })
    .expect("new_blank headless");
    assert_eq!(headless.backend_kind(), BackendKind::Headless);
    let headless_trace = run_parity_workflow(&mut headless, &headless_work.join("parity.docx"));

    let live_sandbox = PathSandbox::confined(vec![live_work.clone()], vec![live_work.clone()]);
    let live_session =
        EditorSession::new_blank(build_parity_session_config(live_sandbox, &live_versions))
            .expect("new_blank live session");
    let (_pump, port) = LivePump::start(&control_profile, "parity-live", live_session);
    let mut live = DocxClient::connect(ConnectOptions {
        port,
        profile_dir: Some(control_profile),
        instance_id: Some("parity-live".to_owned()),
        ..ConnectOptions::default()
    })
    .expect("connect live");
    assert!(matches!(
        live.backend_kind(),
        BackendKind::LiveControl { .. }
    ));
    let live_trace = run_parity_workflow(&mut live, &live_work.join("parity.docx"));
    drop(live);

    assert_parity_traces_match(&headless_trace, &live_trace);
}

fn build_large_250_para_25_table_package() -> OoxmlPackage {
    use rocx_store::{
        CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS, CONTENT_TYPE_STYLES,
        OPC_CONTENT_TYPES_NS, OPC_RELS_NS, REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_SETTINGS,
        REL_TYPE_STYLES,
    };

    let ct = format!(
        r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/></Types>"#
    );
    let root_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/></Relationships>"#
    );
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}">
          <w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style>
          <w:style w:type="paragraph" w:styleId="Heading1"><w:name w:val="heading 1"/><w:pPr><w:outlineLvl w:val="0"/></w:pPr></w:style>
        </w:styles>"#
    );
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);

    let para_payload = "ParagraphSegment_0123456789_ABCDEFGHIJKLMNOPQRSTUVWXYZ_".repeat(60);
    let cell_payload = "CellPayload_0123456789_".repeat(14);
    let mut body = String::with_capacity(2_500_000);
    for idx in 0..250 {
        if idx % 10 == 0 {
            body.push_str(&format!(
                r#"<w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:t>Section {idx:03}: {para_payload}</w:t></w:r></w:p>"#
            ));
        } else {
            body.push_str(&format!(
                r#"<w:p><w:r><w:t>Para {idx:03}: {para_payload}</w:t></w:r></w:p>"#
            ));
        }
    }
    for t_idx in 0..25 {
        body.push_str("<w:tbl>");
        for r_idx in 0..5 {
            body.push_str("<w:tr>");
            for c_idx in 0..18 {
                body.push_str(&format!(
                    "<w:tc><w:p><w:r><w:t>T{t_idx:02}R{r_idx}C{c_idx:02}:{cell_payload}</w:t></w:r></w:p></w:tc>"
                ));
            }
            body.push_str("</w:tr>");
        }
        body.push_str("</w:tbl>");
    }

    let doc_xml = format!(r#"<w:document xmlns:w="{WML_NS}"><w:body>{body}</w:body></w:document>"#);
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
    ])
    .expect("deterministic zip");
    OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT)
        .expect("parse large package")
        .0
}

#[test]
fn large_document_queries_stay_bounded_with_truncation_over_1mib_control_link() {
    let temp = TempDirGuard::new("large_doc");
    let profile_dir = temp.path().join("profile");
    std::fs::create_dir_all(&profile_dir).expect("create profile");

    let pkg = build_large_250_para_25_table_package();
    let mut headless =
        DocxClient::from_package(pkg.clone(), None, ApiConfig::default()).expect("headless large");
    let live_session =
        EditorSession::from_package(pkg, None, SessionConfig::default()).expect("live large");
    let (_pump, port) = LivePump::start(&profile_dir, "large-doc", live_session);
    let mut live = DocxClient::connect(ConnectOptions {
        port,
        profile_dir: Some(profile_dir),
        instance_id: Some("large-doc".to_owned()),
        ..ConnectOptions::default()
    })
    .expect("connect large live");

    let h_text = headless
        .get_text(TextQueryOptions {
            story: None,
            max_chars: Some(MAX_QUERY_TEXT_CHARS),
        })
        .expect("headless get_text");
    let l_text = live
        .get_text(TextQueryOptions {
            story: None,
            max_chars: Some(MAX_QUERY_TEXT_CHARS),
        })
        .expect("live get_text");
    assert!(h_text.truncated);
    assert!(h_text.total_chars > h_text.returned_chars);
    assert_eq!(h_text, l_text);

    let h_paras = headless
        .get_paragraphs(ParagraphQueryOptions {
            story: None,
            offset: Some(0),
            limit: Some(200),
            include_runs: true,
        })
        .expect("headless large paragraphs");
    let l_paras = live
        .get_paragraphs(ParagraphQueryOptions {
            story: None,
            offset: Some(0),
            limit: Some(200),
            include_runs: true,
        })
        .expect("live large paragraphs");
    assert!(h_paras.truncated);
    assert!(h_paras.total_paragraphs >= 250);
    assert!(h_paras.paragraphs.len() < 200);
    assert_eq!(h_paras, l_paras);

    let mut collected_para_indices = Vec::new();
    let mut offset = 0usize;
    let total_paragraphs = l_paras.total_paragraphs;
    loop {
        let h_page = headless
            .get_paragraphs(ParagraphQueryOptions {
                story: None,
                offset: Some(offset),
                limit: Some(100),
                include_runs: false,
            })
            .expect("headless page");
        let l_page = live
            .get_paragraphs(ParagraphQueryOptions {
                story: None,
                offset: Some(offset),
                limit: Some(100),
                include_runs: false,
            })
            .expect("live page");
        assert_eq!(h_page, l_page);
        assert!(!l_page.paragraphs.is_empty());
        for p in &l_page.paragraphs {
            collected_para_indices.push(p.index);
        }
        offset += l_page.paragraphs.len();
        if !l_page.truncated {
            break;
        }
    }
    assert_eq!(
        collected_para_indices,
        (0..total_paragraphs).collect::<Vec<_>>()
    );

    let h_tables = headless
        .get_tables(TableQueryOptions {
            offset: Some(0),
            limit: Some(50),
            max_cells_per_table: Some(MAX_QUERY_TABLE_CELLS),
        })
        .expect("headless large tables");
    let l_tables = live
        .get_tables(TableQueryOptions {
            offset: Some(0),
            limit: Some(50),
            max_cells_per_table: Some(MAX_QUERY_TABLE_CELLS),
        })
        .expect("live large tables");
    assert_eq!(h_tables.total_tables, 25);
    assert!(h_tables.truncated);
    assert_eq!(h_tables, l_tables);
    assert!(
        serde_json::to_vec(&l_tables)
            .expect("serialize tables")
            .len()
            <= MAX_QUERY_RESPONSE_BYTES
    );

    let mut table_indices = Vec::new();
    let mut t_off = 0usize;
    loop {
        let h_tpage = headless
            .get_tables(TableQueryOptions {
                offset: Some(t_off),
                limit: Some(5),
                max_cells_per_table: Some(30),
            })
            .expect("headless table page");
        let l_tpage = live
            .get_tables(TableQueryOptions {
                offset: Some(t_off),
                limit: Some(5),
                max_cells_per_table: Some(30),
            })
            .expect("live table page");
        assert_eq!(h_tpage, l_tpage);
        assert!(!l_tpage.tables.is_empty());
        for tbl in &l_tpage.tables {
            table_indices.push(tbl.index);
        }
        t_off += l_tpage.tables.len();
        if !l_tpage.truncated {
            break;
        }
    }
    assert_eq!(table_indices, (0..25).collect::<Vec<_>>());

    let h_outline = headless.get_outline(None).expect("headless outline");
    let l_outline = live.get_outline(None).expect("live outline");
    assert_eq!(h_outline.total_entries, 25);
    assert_eq!(h_outline, l_outline);
}

#[cfg(windows)]
fn create_dir_link(target_dir: &Path, link_dir: &Path) {
    let output = std::process::Command::new("cmd")
        .args([
            "/C",
            "mklink",
            "/J",
            &link_dir.to_string_lossy(),
            &target_dir.to_string_lossy(),
        ])
        .output()
        .expect("invoke mklink /J");
    assert!(
        output.status.success(),
        "mklink /J failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[cfg(unix)]
fn create_dir_link(target_dir: &Path, link_dir: &Path) {
    std::os::unix::fs::symlink(target_dir, link_dir).expect("create dir symlink");
}

#[cfg(windows)]
fn create_file_symlink_if_supported(target_file: &Path, link_file: &Path) -> bool {
    std::os::windows::fs::symlink_file(target_file, link_file).is_ok()
}

#[cfg(unix)]
fn create_file_symlink_if_supported(target_file: &Path, link_file: &Path) -> bool {
    std::os::unix::fs::symlink(target_file, link_file).is_ok()
}

fn verify_host_and_symlink_rejections(profile_dir: &Path, outside_dir: &Path, temp_root: &Path) {
    for bad_host in ["::1", "0.0.0.0", "127.0.0.2", "203.0.113.10", "example.com"] {
        let err = DocxClient::connect(ConnectOptions {
            host: bad_host.to_owned(),
            port: 7981,
            key_hex: Some("a".repeat(64)),
            ..ConnectOptions::default()
        })
        .expect_err("non-loopback host must fail closed");
        assert!(matches!(
            err,
            ApiError::ControlKey(ControlKeyError::DisallowedHost(_))
        ));
    }

    let junc_key = profile_dir.join("control-key.junc_inst");
    create_dir_link(outside_dir, &junc_key);
    let junc_explicit = DocxClient::connect(ConnectOptions {
        port: 7981,
        profile_dir: Some(profile_dir.to_path_buf()),
        instance_id: Some("junc_inst".to_owned()),
        ..ConnectOptions::default()
    })
    .expect_err("junction control-key.* must fail explicit lookup");
    assert!(matches!(
        junc_explicit,
        ApiError::ControlKey(ControlKeyError::Io(_))
    ));
    let junc_auto = DocxClient::connect(ConnectOptions {
        port: 7981,
        profile_dir: Some(profile_dir.to_path_buf()),
        instance_id: None,
        ..ConnectOptions::default()
    })
    .expect_err("junction control-key.* alone must fail auto-discovery");
    assert!(matches!(junc_auto, ApiError::NoControlInstance { .. }));
    let _ = std::fs::remove_dir(&junc_key);

    let outside_key = outside_dir.join("secret.key");
    std::fs::write(&outside_key, "0123456789abcdef".repeat(4)).expect("write outside key");
    let sym_key = profile_dir.join("control-key.sym_inst");
    if create_file_symlink_if_supported(&outside_key, &sym_key) {
        let sym_explicit = DocxClient::connect(ConnectOptions {
            port: 7981,
            profile_dir: Some(profile_dir.to_path_buf()),
            instance_id: Some("sym_inst".to_owned()),
            ..ConnectOptions::default()
        })
        .expect_err("symlinked control-key.* must fail explicit lookup");
        assert!(matches!(
            sym_explicit,
            ApiError::ControlKey(ControlKeyError::Io(_))
        ));
        let sym_auto = DocxClient::connect(ConnectOptions {
            port: 7981,
            profile_dir: Some(profile_dir.to_path_buf()),
            instance_id: None,
            ..ConnectOptions::default()
        })
        .expect_err("symlinked control-key.* alone must fail auto-discovery");
        assert!(matches!(sym_auto, ApiError::NoControlInstance { .. }));
        let _ = std::fs::remove_file(&sym_key);
    }

    let junc_profile = temp_root.join("junc_profile");
    create_dir_link(outside_dir, &junc_profile);
    let _outside_guard = ControlKeyGuard::create(outside_dir, "escape").expect("outside key");
    let junc_prof_err = DocxClient::connect(ConnectOptions {
        port: 7981,
        profile_dir: Some(junc_profile),
        instance_id: None,
        ..ConnectOptions::default()
    })
    .expect_err("junctioned profile_dir must fail closed");
    assert!(matches!(
        junc_prof_err,
        ApiError::ControlKey(ControlKeyError::Io(_))
    ));
}

#[test]
fn auto_discovery_fails_closed_on_zero_or_multiple_instances_and_connects_on_single() {
    let temp = TempDirGuard::new("discovery");
    let profile_dir = temp.path().join("profile");
    let outside_dir = temp.path().join("outside");
    std::fs::create_dir_all(&profile_dir).expect("create profile dir");
    std::fs::create_dir_all(&outside_dir).expect("create outside dir");

    // 0 instances -> NoControlInstance.
    let zero_err = DocxClient::connect(ConnectOptions {
        port: 7981,
        profile_dir: Some(profile_dir.clone()),
        instance_id: None,
        ..ConnectOptions::default()
    })
    .expect_err("0 instances must fail closed");
    assert!(matches!(
        zero_err,
        ApiError::NoControlInstance { ref profile_dir } if profile_dir.ends_with("profile")
    ));
    assert_eq!(zero_err.error_code(), ControlErrorCode::Unauthorized);

    verify_host_and_symlink_rejections(&profile_dir, &outside_dir, temp.path());

    // 1 live instance -> auto-discovery succeeds without instance_id.
    let mut s1 = EditorSession::new_blank(SessionConfig::default()).expect("session 1");
    s1.execute_command(CommandRequest::new(
        CommandId::new("edit.insertText").expect("cmd"),
        json!({ "text": "InstanceOne" }),
    ))
    .expect("seed s1");
    let (_pump1, port1) = LivePump::start(&profile_dir, "alpha-win", s1);

    let mut discovered = DocxClient::connect(ConnectOptions {
        host: "localhost".to_owned(),
        port: port1,
        profile_dir: Some(profile_dir.clone()),
        instance_id: None,
        ..ConnectOptions::default()
    })
    .expect("single live instance must auto-discover");
    assert_eq!(
        discovered
            .get_text(TextQueryOptions::default())
            .expect("get_text single")
            .text,
        "InstanceOne"
    );
    drop(discovered);

    // 2 live instances -> omitted instance_id fails closed with AmbiguousControlInstance.
    let s2 = EditorSession::new_blank(SessionConfig::default()).expect("session 2");
    let (_pump2, port2) = LivePump::start(&profile_dir, "beta-win", s2);

    let ambig_err = DocxClient::connect(ConnectOptions {
        port: port1,
        profile_dir: Some(profile_dir.clone()),
        instance_id: None,
        ..ConnectOptions::default()
    })
    .expect_err("2 instances without instance_id must fail closed");
    assert!(matches!(
        ambig_err,
        ApiError::AmbiguousControlInstance { ref instances, .. }
            if instances == &vec!["alpha-win".to_owned(), "beta-win".to_owned()]
    ));
    assert_eq!(ambig_err.error_code(), ControlErrorCode::Rejected);

    // Explicit instance_id selects target instance cleanly even when 2 exist.
    let mut explicit = DocxClient::connect(ConnectOptions {
        port: port2,
        profile_dir: Some(profile_dir),
        instance_id: Some("beta-win".to_owned()),
        ..ConnectOptions::default()
    })
    .expect("explicit instance_id connects to beta-win");
    assert_eq!(
        explicit
            .get_text(TextQueryOptions::default())
            .expect("beta text")
            .text,
        ""
    );
}

#[test]
fn root_reexports_cover_public_api_surface_and_types() {
    let temp = TempDirGuard::new("root_reexports");
    let versions_dir = temp.path().join("versions");
    let profile_dir = temp.path().join("profile");
    std::fs::create_dir_all(&profile_dir).expect("create profile");

    let store: Arc<VersionStore> = Arc::new(
        VersionStore::new(VersionStoreConfig::with_versions_root(&versions_dir))
            .expect("create VersionStore"),
    );
    let config = ApiConfig {
        locale: Locale::En,
        version_store: Some(store),
        ..ApiConfig::default()
    };

    let mut headless =
        DocxClient::from_package(OoxmlPackage::new_blank(), None, config).expect("from_package");
    let session: Option<&EditorSession> = headless.session();
    assert!(session.is_some());

    let req = CommandRequest::new(
        CommandId::new("edit.insertText").expect("cmd"),
        json!({ "text": "Root" }),
    );
    let outcome: CommandOutcome = headless.execute(req).expect("execute");
    let rev: RevisionId = outcome.revision;
    let snap: SessionSnapshot = headless.snapshot().expect("snapshot");
    assert_eq!(snap.revision, rev);

    let can: RemoteCanExecuteState = headless.can_execute("text.bold").expect("can_execute");
    assert!(can.enabled);

    let sel = headless.get_selection().expect("get_selection");
    let story: StoryScope = sel.story;
    let part: PartId = sel.part_id;
    let node: NodeId = sel.anchor_paragraph_id;
    assert_eq!(story, StoryScope::Body);
    assert_eq!(part.as_str(), "word/document.xml");
    assert_ne!(node.0, 0);

    let missing_notes = headless
        .get_text(TextQueryOptions {
            story: Some(StoryScope::NotesPart {
                note_kind: NoteKind::Footnote,
            }),
            max_chars: None,
        })
        .expect_err("blank doc has no footnotes part");
    assert!(matches!(
        missing_notes,
        ApiError::Command(CommandError::BadRequest(_))
    ));

    let fmt: FormatId = ConvertFormat::Docx.to_format_id();
    assert_eq!(fmt, FormatId::Docx);

    let live_session = EditorSession::new_blank(SessionConfig::default()).expect("live session");
    let (_pump, port) = LivePump::start(&profile_dir, "reexport-win", live_session);
    let addr = std::net::SocketAddr::from(([127, 0, 0, 1], port));
    let raw_client: ControlClient =
        ControlClient::connect_from_profile(addr, &profile_dir, "reexport-win")
            .expect("connect raw ControlClient");
    let mut live = DocxClient::connect_with_client(addr, raw_client);
    let live_snap: SessionSnapshot = live.snapshot().expect("live snapshot");
    assert_eq!(live_snap.word_count, 0);
}

#[test]
fn m12_commands_and_word_count_dispatch_via_api() {
    let temp = TempDirGuard::new("m12_api_parity");
    let profile_dir = temp.path().join("profile");
    std::fs::create_dir_all(&profile_dir).expect("create profile");

    let mut headless =
        DocxClient::from_package(OoxmlPackage::new_blank(), None, ApiConfig::default())
            .expect("headless");
    let live_session = EditorSession::new_blank(SessionConfig::default()).expect("live session");
    let (_pump, port) = LivePump::start(&profile_dir, "m12-win", live_session);
    let mut live = DocxClient::connect(ConnectOptions {
        host: "127.0.0.1".to_owned(),
        port,
        profile_dir: Some(profile_dir),
        instance_id: Some("m12-win".to_owned()),
        ..ConnectOptions::default()
    })
    .expect("live connect");

    for client in [&mut headless, &mut live] {
        client
            .execute(CommandRequest::new(
                CommandId::new("edit.insertText").expect("cmd"),
                json!({ "text": "Alpha beta gamma" }),
            ))
            .expect("seed text");

        let zoom_out = client
            .execute(CommandRequest::new(
                CommandId::new("view.zoom_fit_width").expect("cmd"),
                json!({ "viewportWidthPt": 1000.0 }),
            ))
            .expect("view.zoom_fit_width");
        let zoom_val = zoom_out.data["zoom"].as_f64().expect("zoom float");
        assert!((0.20..=6.00).contains(&zoom_val));

        let theme_out = client
            .execute(CommandRequest::new(
                CommandId::new("design.applyTheme").expect("cmd"),
                json!({ "theme": "Facet" }),
            ))
            .expect("design.applyTheme");
        assert!(theme_out.changed);

        let wc_typed: WordCountStats = client.word_count().expect("typed word_count");
        assert_eq!(wc_typed.words, 3);
        assert!(wc_typed.lines >= 1);
        assert_eq!(wc_typed.words_before_cursor, 3);
        assert_eq!(wc_typed.words_after_cursor, 0);
        assert_eq!(wc_typed.chars_before_cursor, 16);
        assert_eq!(wc_typed.chars_after_cursor, 0);

        let wc_raw = client
            .execute(CommandRequest::new(
                CommandId::new("doc.wordCount").expect("cmd"),
                json!({ "includeFootnotesEndnotes": true }),
            ))
            .expect("doc.wordCount raw");
        assert_eq!(wc_raw.data["words"], json!(3));
        assert_eq!(wc_raw.data["includeFootnotesEndnotes"], json!(true));
        assert_eq!(wc_raw.data["wordsBeforeCursor"], json!(3));
        assert_eq!(wc_raw.data["wordsAfterCursor"], json!(0));
        assert_eq!(wc_raw.data["charsBeforeCursor"], json!(16));
        assert_eq!(wc_raw.data["charsAfterCursor"], json!(0));

        let prot = client
            .execute(CommandRequest::new(
                CommandId::new("review.setDocumentProtection").expect("cmd"),
                json!({ "edit": "readOnly", "enforcement": true }),
            ))
            .expect("protect readOnly");
        assert!(prot.changed);

        let blocked = client
            .execute(CommandRequest::new(
                CommandId::new("edit.insertText").expect("cmd"),
                json!({ "text": "Blocked" }),
            ))
            .expect_err("readOnly protection blocks insertText");
        assert_eq!(blocked.error_code(), ControlErrorCode::Rejected);

        let unprot = client
            .execute(CommandRequest::new(
                CommandId::new("review.setDocumentProtection").expect("cmd"),
                json!({ "edit": "none", "enforcement": false }),
            ))
            .expect("unprotect");
        assert!(unprot.changed);
    }

    assert_eq!(
        headless.word_count().expect("headless wc"),
        live.word_count().expect("live wc")
    );
}

#[derive(Debug, PartialEq)]
struct M13ParityTrace {
    view_outcomes: Vec<(bool, serde_json::Value)>,
    hide_ws_disabled: bool,
    hide_ws_enabled: bool,
    outline_outcomes: Vec<(bool, serde_json::Value)>,
    outline_snapshot: OutlineResult,
    paragraphs_snapshot: ParagraphPage,
    error_codes: Vec<ControlErrorCode>,
}

fn run_m13_client_trace(client: &mut DocxClient) -> M13ParityTrace {
    let mut view_outcomes = Vec::new();
    for (cmd_id, params) in [
        ("view.setViewMode", json!({ "mode": "webLayout" })),
        ("view.setPageSpread", json!({ "spread": "multiPage" })),
        ("view.setViewMode", json!({ "mode": "printLayout" })),
        ("view.setPageSpread", json!({ "spread": "singlePage" })),
        ("view.toggleHideWhitespace", json!({})),
        ("view.toggleFullScreen", json!({ "fullScreen": true })),
        ("view.toggleSplitView", json!({ "split": true })),
        ("view.toggleSplitSideBySide", json!({ "split": true })),
        ("view.setSplitRatio", json!({ "ratio": 0.35 })),
        ("view.setSplitRatio", json!({ "ratio": 0.99 })),
        ("view.setPrintPreviewGrid", json!({ "grid": "fourUp" })),
        ("view.printPreview", json!({})),
    ] {
        let out = client
            .execute(CommandRequest::new(
                CommandId::new(cmd_id).expect("cmd"),
                params,
            ))
            .unwrap_or_else(|e| panic!("M13 command `{cmd_id}` failed: {e}"));
        view_outcomes.push((out.changed, out.data));
    }

    let hide_ws_enabled = client
        .can_execute("view.toggleHideWhitespace")
        .expect("can_execute hideWhitespace in printPreview")
        .enabled;
    assert!(!hide_ws_enabled);

    client
        .execute(CommandRequest::new(
            CommandId::new("view.setViewMode").expect("cmd"),
            json!({ "mode": "printLayout" }),
        ))
        .expect("back to printLayout");
    let hide_ws_after_restore = client
        .can_execute("view.toggleHideWhitespace")
        .expect("can_execute hideWhitespace in printLayout+singlePage")
        .enabled;
    assert!(hide_ws_after_restore);

    // Seed two paragraphs for outline structure parity.
    client.insert_text("Section Alpha").expect("insert alpha");
    client.split_paragraph().expect("split para");
    client.insert_text("Section Beta").expect("insert beta");

    let mut outline_outcomes = Vec::new();
    // Promote para 1 -> H1, move to para 0 & promote -> H1, move para 1 up/down, demote, demoteToBody.
    client
        .set_selection(SetSelectionParams::at_paragraph(0, 0))
        .expect("select para 0");
    let p0 = client
        .execute(CommandRequest::new(
            CommandId::new("outline.promote").expect("cmd"),
            json!({}),
        ))
        .expect("promote para 0");
    outline_outcomes.push((p0.changed, p0.data));

    client
        .set_selection(SetSelectionParams::at_paragraph(1, 0))
        .expect("select para 1");
    for (cmd_id, params) in [
        ("outline.promote", json!({})),
        ("outline.demote", json!({})),
        ("outline.promote", json!({})),
        ("outline.moveUp", json!({})),
        ("outline.moveDown", json!({})),
        ("outline.demoteToBody", json!({})),
    ] {
        let out = client
            .execute(CommandRequest::new(
                CommandId::new(cmd_id).expect("cmd"),
                params,
            ))
            .unwrap_or_else(|e| panic!("outline `{cmd_id}` failed: {e}"));
        outline_outcomes.push((out.changed, out.data));
    }

    let outline_snapshot = client.get_outline(None).expect("get_outline");
    let paragraphs_snapshot = client
        .get_paragraphs(ParagraphQueryOptions {
            story: None,
            offset: Some(0),
            limit: Some(10),
            include_runs: false,
        })
        .expect("get_paragraphs");

    let mut error_codes = Vec::new();
    for (cmd_id, params) in [
        ("view.setViewMode", json!({ "mode": "nonExistentMode" })),
        ("view.setSplitRatio", json!({ "ratio": "NaN" })),
        ("view.printPreview", json!({ "extra": 1 })),
        ("view.setViewMode", json!({ "mode": "webLayout" })),
    ] {
        if cmd_id == "view.setViewMode" && params["mode"] == json!("webLayout") {
            client
                .execute(CommandRequest::new(
                    CommandId::new(cmd_id).expect("cmd"),
                    params,
                ))
                .expect("enter webLayout");
            let err = client
                .execute(CommandRequest::new(
                    CommandId::new("view.toggleHideWhitespace").expect("cmd"),
                    json!({}),
                ))
                .expect_err("toggleHideWhitespace in webLayout must fail");
            error_codes.push(err.error_code());
        } else {
            let err = client
                .execute(CommandRequest::new(
                    CommandId::new(cmd_id).expect("cmd"),
                    params,
                ))
                .expect_err("hostile M13 view param must fail");
            error_codes.push(err.error_code());
        }
    }

    client
        .execute(CommandRequest::new(
            CommandId::new("review.setDocumentProtection").expect("cmd"),
            json!({ "edit": "readOnly", "enforcement": true }),
        ))
        .expect("enable readOnly");
    let ro_err = client
        .execute(CommandRequest::new(
            CommandId::new("outline.promote").expect("cmd"),
            json!({}),
        ))
        .expect_err("readOnly blocks outline.promote");
    error_codes.push(ro_err.error_code());

    M13ParityTrace {
        view_outcomes,
        hide_ws_disabled: !hide_ws_enabled,
        hide_ws_enabled: hide_ws_after_restore,
        outline_outcomes,
        outline_snapshot,
        paragraphs_snapshot,
        error_codes,
    }
}

#[test]
fn m13_view_and_outline_commands_dispatch_identically_headless_vs_live() {
    let temp = TempDirGuard::new("m13_api_parity");
    let profile_dir = temp.path().join("profile");
    std::fs::create_dir_all(&profile_dir).expect("create profile");

    let mut headless =
        DocxClient::from_package(OoxmlPackage::new_blank(), None, ApiConfig::default())
            .expect("headless");
    let live_session = EditorSession::new_blank(SessionConfig::default()).expect("live session");
    let (_pump, port) = LivePump::start(&profile_dir, "m13-win", live_session);
    let mut live = DocxClient::connect(ConnectOptions {
        host: "127.0.0.1".to_owned(),
        port,
        profile_dir: Some(profile_dir),
        instance_id: Some("m13-win".to_owned()),
        ..ConnectOptions::default()
    })
    .expect("live connect");

    let headless_trace = run_m13_client_trace(&mut headless);
    let live_trace = run_m13_client_trace(&mut live);
    assert_eq!(headless_trace, live_trace);
    assert_eq!(
        headless_trace.error_codes,
        vec![
            ControlErrorCode::BadRequest,
            ControlErrorCode::BadRequest,
            ControlErrorCode::BadRequest,
            ControlErrorCode::BadRequest,
            ControlErrorCode::Rejected,
        ]
    );
}

#[derive(Debug, PartialEq)]
struct M14ParityTrace {
    view_outcomes: Vec<(bool, serde_json::Value)>,
    row_outcomes: Vec<(bool, serde_json::Value)>,
    move_outcomes: Vec<(bool, serde_json::Value)>,
    paragraphs_snapshot: ParagraphPage,
    tables_snapshot: TablePage,
    text_snapshot: DocumentText,
    error_codes: Vec<ControlErrorCode>,
    pdf_baseline_bytes: Vec<u8>,
    pdf_dark_aids_bytes: Vec<u8>,
}

fn run_m14_client_trace(
    client: &mut DocxClient,
    pdf_baseline_path: &Path,
    pdf_dark_aids_path: &Path,
) -> M14ParityTrace {
    client.insert_text("Alpha Beta").expect("insert p0");
    client.split_paragraph().expect("split para");
    client.insert_text("Gamma Delta").expect("insert p1");
    client.split_paragraph().expect("split before table");
    client.insert_table(2, 2).expect("insert 2x2 table");
    client.insert_text("Cell00").expect("fill cell00");

    client
        .export_file(pdf_baseline_path, Some(ConvertFormat::Pdf))
        .expect("export baseline PDF");
    let pdf_baseline_bytes = std::fs::read(pdf_baseline_path).expect("read baseline PDF");
    assert!(pdf_baseline_bytes.starts_with(b"%PDF-"));

    let mut view_outcomes = Vec::new();
    for (cmd_id, params) in [
        ("view.setTheme", json!({ "theme": "dark" })),
        ("view.toggleDarkCanvas", json!({ "darkCanvas": true })),
        ("view.toggleGridlines", json!({ "showGridlines": true })),
        ("view.toggleSnapToGrid", json!({ "snapToGrid": true })),
        (
            "view.toggleBaselineGrid",
            json!({ "showBaselineGrid": true }),
        ),
        ("view.toggleBoundaries", json!({ "showBoundaries": true })),
        (
            "view.setGridConfig",
            json!({ "gridSpacingPt": 24.0, "baselineStepPt": 16.0 }),
        ),
    ] {
        let out = client
            .execute(CommandRequest::new(
                CommandId::new(cmd_id).expect("cmd"),
                params,
            ))
            .unwrap_or_else(|e| panic!("M14 view `{cmd_id}` failed: {e}"));
        view_outcomes.push((out.changed, out.data));
    }

    client
        .export_file(pdf_dark_aids_path, Some(ConvertFormat::Pdf))
        .expect("export dark/aids PDF");
    let pdf_dark_aids_bytes = std::fs::read(pdf_dark_aids_path).expect("read dark/aids PDF");
    assert_eq!(
        pdf_baseline_bytes, pdf_dark_aids_bytes,
        "PDF export must be completely isolated from darkCanvas and visual aids"
    );

    let mut row_outcomes = Vec::new();
    for params in [
        json!({ "heightPt": 24.0, "rule": "exact" }),
        json!({ "heightTwips": 600, "rule": "atLeast" }),
        json!({ "rule": "auto" }),
    ] {
        let out = client
            .execute(CommandRequest::new(
                CommandId::new("table.rowHeight").expect("cmd"),
                params,
            ))
            .expect("table.rowHeight");
        row_outcomes.push((out.changed, out.data));
    }
    client
        .execute(CommandRequest::new(
            CommandId::new("edit.undo").expect("cmd"),
            json!({}),
        ))
        .expect("undo rowHeight");
    client
        .execute(CommandRequest::new(
            CommandId::new("edit.redo").expect("cmd"),
            json!({}),
        ))
        .expect("redo rowHeight");

    let paras_before = client
        .get_paragraphs(ParagraphQueryOptions {
            story: None,
            offset: Some(0),
            limit: Some(10),
            include_runs: false,
        })
        .expect("get_paragraphs before move");
    let p0_id = paras_before.paragraphs[0].node_id.0;
    let p1_id = paras_before.paragraphs[1].node_id.0;

    let mut move_outcomes = Vec::new();
    let copy_out = client
        .execute(CommandRequest::new(
            CommandId::new("edit.moveRange").expect("cmd"),
            json!({
                "sourceStartParagraphId": p0_id,
                "sourceStartOffset": 0,
                "sourceEndParagraphId": p0_id,
                "sourceEndOffset": 5,
                "targetParagraphId": p1_id,
                "targetOffset": 11,
                "copy": true
            }),
        ))
        .expect("edit.moveRange copy");
    move_outcomes.push((copy_out.changed, copy_out.data));

    let move_out = client
        .execute(CommandRequest::new(
            CommandId::new("edit.moveRange").expect("cmd"),
            json!({
                "sourceStartParagraphId": p0_id,
                "sourceStartOffset": 6,
                "sourceEndParagraphId": p0_id,
                "sourceEndOffset": 10,
                "targetParagraphId": p1_id,
                "targetOffset": 0,
                "copy": false
            }),
        ))
        .expect("edit.moveRange move");
    move_outcomes.push((move_out.changed, move_out.data));
    client
        .execute(CommandRequest::new(
            CommandId::new("edit.undo").expect("cmd"),
            json!({}),
        ))
        .expect("undo moveRange");
    client
        .execute(CommandRequest::new(
            CommandId::new("edit.redo").expect("cmd"),
            json!({}),
        ))
        .expect("redo moveRange");

    let paragraphs_snapshot = client
        .get_paragraphs(ParagraphQueryOptions {
            story: None,
            offset: Some(0),
            limit: Some(20),
            include_runs: false,
        })
        .expect("get_paragraphs");
    let tables_snapshot = client
        .get_tables(TableQueryOptions::default())
        .expect("get_tables");
    let text_snapshot = client
        .get_text(TextQueryOptions::default())
        .expect("get_text");

    let mut error_codes = Vec::new();
    for (cmd_id, params) in [
        ("view.setTheme", json!({ "theme": "neon" })),
        ("view.setGridConfig", json!({ "gridSpacingPt": 3.5 })),
        ("view.setGridConfig", json!({ "baselineStepPt": "NaN" })),
        ("table.rowHeight", json!({ "heightTwips": -10 })),
        (
            "edit.moveRange",
            json!({
                "sourceStartParagraphId": p1_id,
                "sourceStartOffset": 0,
                "sourceEndParagraphId": p1_id,
                "sourceEndOffset": 4,
                "targetParagraphId": p1_id,
                "targetOffset": 2,
                "copy": false
            }),
        ),
    ] {
        let err = client
            .execute(CommandRequest::new(
                CommandId::new(cmd_id).expect("cmd"),
                params,
            ))
            .expect_err("hostile M14 param must fail");
        error_codes.push(err.error_code());
    }

    client
        .execute(CommandRequest::new(
            CommandId::new("review.toggleTrackChanges").expect("cmd"),
            json!({ "enabled": true }),
        ))
        .expect("enable track changes");
    let tc_err = client
        .execute(CommandRequest::new(
            CommandId::new("edit.moveRange").expect("cmd"),
            json!({
                "sourceStartParagraphId": p1_id,
                "sourceStartOffset": 0,
                "sourceEndParagraphId": p1_id,
                "sourceEndOffset": 4,
                "targetParagraphId": p0_id,
                "targetOffset": 0,
                "copy": false
            }),
        ))
        .expect_err("Track Changes blocks edit.moveRange");
    error_codes.push(tc_err.error_code());

    client
        .execute(CommandRequest::new(
            CommandId::new("review.setDocumentProtection").expect("cmd"),
            json!({ "edit": "readOnly", "enforcement": true }),
        ))
        .expect("enable readOnly");
    let ro_err = client
        .execute(CommandRequest::new(
            CommandId::new("table.rowHeight").expect("cmd"),
            json!({ "heightPt": 20.0, "rule": "exact" }),
        ))
        .expect_err("readOnly blocks table.rowHeight");
    error_codes.push(ro_err.error_code());

    M14ParityTrace {
        view_outcomes,
        row_outcomes,
        move_outcomes,
        paragraphs_snapshot,
        tables_snapshot,
        text_snapshot,
        error_codes,
        pdf_baseline_bytes,
        pdf_dark_aids_bytes,
    }
}

#[test]
fn m14_visual_aids_row_height_move_range_parity_and_pdf_isolation() {
    let temp = TempDirGuard::new("m14_api_parity");
    let headless_work = temp.path().join("headless_work");
    let live_work = temp.path().join("live_work");
    let profile_dir = temp.path().join("profile");
    for dir in [&headless_work, &live_work, &profile_dir] {
        std::fs::create_dir_all(dir).expect("create dir");
    }

    let mut headless = DocxClient::new_blank(ApiConfig {
        sandbox: PathSandbox::confined(vec![headless_work.clone()], vec![headless_work.clone()]),
        ..ApiConfig::default()
    })
    .expect("headless");
    let live_session = EditorSession::new_blank(SessionConfig {
        sandbox: PathSandbox::confined(vec![live_work.clone()], vec![live_work.clone()]),
        ..SessionConfig::default()
    })
    .expect("live session");
    let (_pump, port) = LivePump::start(&profile_dir, "m14-win", live_session);
    let mut live = DocxClient::connect(ConnectOptions {
        host: "127.0.0.1".to_owned(),
        port,
        profile_dir: Some(profile_dir),
        instance_id: Some("m14-win".to_owned()),
        ..ConnectOptions::default()
    })
    .expect("live connect");

    let headless_trace = run_m14_client_trace(
        &mut headless,
        &headless_work.join("baseline.pdf"),
        &headless_work.join("dark_aids.pdf"),
    );
    let live_trace = run_m14_client_trace(
        &mut live,
        &live_work.join("baseline.pdf"),
        &live_work.join("dark_aids.pdf"),
    );
    assert_eq!(headless_trace, live_trace);
    assert_eq!(
        headless_trace.error_codes,
        vec![
            ControlErrorCode::BadRequest,
            ControlErrorCode::BadRequest,
            ControlErrorCode::BadRequest,
            ControlErrorCode::BadRequest,
            ControlErrorCode::BadRequest,
            ControlErrorCode::Rejected,
            ControlErrorCode::Rejected,
        ]
    );
}

#[derive(Debug, PartialEq)]
struct M15ParityTrace {
    view_outcomes: Vec<(bool, serde_json::Value)>,
    props_outcomes: Vec<(bool, serde_json::Value)>,
    doc_outcomes: Vec<(bool, serde_json::Value)>,
    objects_snapshot: serde_json::Value,
    text_snapshot: DocumentText,
    error_codes: Vec<ControlErrorCode>,
    pdf_baseline_bytes: Vec<u8>,
    pdf_spotlight_bytes: Vec<u8>,
}

fn exec_api_cmd(
    client: &mut DocxClient,
    cmd_id: &str,
    params: serde_json::Value,
) -> CommandOutcome {
    client
        .execute(CommandRequest::new(
            CommandId::new(cmd_id).expect("cmd"),
            params,
        ))
        .unwrap_or_else(|e| panic!("M15 `{cmd_id}` failed: {e}"))
}

fn exec_api_err_code(
    client: &mut DocxClient,
    cmd_id: &str,
    params: serde_json::Value,
) -> ControlErrorCode {
    client
        .execute(CommandRequest::new(
            CommandId::new(cmd_id).expect("cmd"),
            params,
        ))
        .expect_err("hostile M15 param must fail")
        .error_code()
}

struct M15ViewPropsTrace {
    view_outcomes: Vec<(bool, serde_json::Value)>,
    props_outcomes: Vec<(bool, serde_json::Value)>,
    pdf_baseline_bytes: Vec<u8>,
    pdf_spotlight_bytes: Vec<u8>,
}

fn run_m15_view_and_props(
    client: &mut DocxClient,
    pdf_baseline_path: &Path,
    pdf_spotlight_path: &Path,
) -> M15ViewPropsTrace {
    client.insert_text("Heading Alpha").expect("insert p0");
    client.split_paragraph().expect("split");
    client.insert_text("Body Beta").expect("insert p1");

    client
        .export_file(pdf_baseline_path, Some(ConvertFormat::Pdf))
        .expect("export baseline PDF");
    let pdf_baseline_bytes = std::fs::read(pdf_baseline_path).expect("read baseline PDF");
    assert!(pdf_baseline_bytes.starts_with(b"%PDF-"));

    let mut view_outcomes = Vec::new();
    for (cmd_id, params) in [
        ("view.setUiScale", json!({ "scale": 1.25 })),
        (
            "view.toggleStyleSpotlight",
            json!({ "showStyleSpotlight": true }),
        ),
        ("view.toggleRibbonCollapsed", json!({ "collapsed": true })),
    ] {
        let out = exec_api_cmd(client, cmd_id, params);
        view_outcomes.push((out.changed, out.data));
    }

    client
        .export_file(pdf_spotlight_path, Some(ConvertFormat::Pdf))
        .expect("export spotlight PDF");
    let pdf_spotlight_bytes = std::fs::read(pdf_spotlight_path).expect("read spotlight PDF");
    assert_eq!(
        pdf_baseline_bytes, pdf_spotlight_bytes,
        "PDF export must be isolated from Style Spotlight"
    );

    let mut props_outcomes = Vec::new();
    let get_before = exec_api_cmd(client, "doc.getProperties", json!({}));
    props_outcomes.push((get_before.changed, get_before.data));
    let set_out = exec_api_cmd(
        client,
        "doc.setProperties",
        json!({ "title": "M15 Parity", "author": "Ada", "keywords": "rust,docx" }),
    );
    props_outcomes.push((set_out.changed, set_out.data));
    let get_after = exec_api_cmd(client, "doc.getProperties", json!({}));
    props_outcomes.push((get_after.changed, get_after.data));

    M15ViewPropsTrace {
        view_outcomes,
        props_outcomes,
        pdf_baseline_bytes,
        pdf_spotlight_bytes,
    }
}

fn run_m15_client_trace(
    client: &mut DocxClient,
    pdf_baseline_path: &Path,
    pdf_spotlight_path: &Path,
) -> M15ParityTrace {
    let M15ViewPropsTrace {
        view_outcomes,
        props_outcomes,
        pdf_baseline_bytes,
        pdf_spotlight_bytes,
    } = run_m15_view_and_props(client, pdf_baseline_path, pdf_spotlight_path);

    let mut doc_outcomes = Vec::new();
    for (cmd_id, params) in [
        ("insert.symbol", json!({ "symbol": "§" })),
        ("insert.symbol", json!({ "codePoint": 8364 })),
        (
            "proof.setRunLanguage",
            json!({ "lang": "fr-FR", "scope": "document" }),
        ),
        ("insert.bookmark", json!({ "name": "ParityMark" })),
        (
            "table.insert",
            json!({ "rows": 2, "cols": 2, "insertAfter": true }),
        ),
    ] {
        let out = exec_api_cmd(client, cmd_id, params);
        doc_outcomes.push((out.changed, out.data));
    }

    let png_b64 = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=";
    let img_out = exec_api_cmd(
        client,
        "image.insert",
        json!({ "bytesBase64": png_b64, "contentType": "image/png", "name": "DecoImg" }),
    );
    let drawing_id = img_out.data["drawingId"].as_u64().expect("drawingId");
    let alt_out = exec_api_cmd(
        client,
        "image.altText",
        json!({ "drawingId": drawing_id, "decorative": true }),
    );
    doc_outcomes.push((alt_out.changed, alt_out.data));

    let objects_snapshot = exec_api_cmd(client, "doc.listObjects", json!({})).data;
    let goto_bm = exec_api_cmd(
        client,
        "nav.goTo",
        json!({ "kind": "bookmark", "value": "ParityMark" }),
    );
    doc_outcomes.push((goto_bm.changed, goto_bm.data));
    let goto_p1 = exec_api_cmd(client, "nav.goTo", json!({ "kind": "page", "value": 1 }));
    doc_outcomes.push((goto_p1.changed, goto_p1.data));

    let text_snapshot = client
        .get_text(TextQueryOptions::default())
        .expect("get_text");

    let mut error_codes = Vec::new();
    for (cmd_id, params) in [
        ("view.setUiScale", json!({ "scale": 0.5 })),
        ("view.toggleStyleSpotlight", json!({ "extra": 1 })),
        ("view.toggleRibbonCollapsed", json!({ "collapsed": "bad" })),
        ("doc.getProperties", json!({ "extra": 1 })),
        ("doc.setProperties", json!({ "title": "Bad\u{0000}Title" })),
        ("doc.listObjects", json!({ "kind": "bogus" })),
        ("nav.goTo", json!({ "kind": "page", "value": 999 })),
        ("insert.symbol", json!({ "codePoint": 0xD800 })),
        (
            "proof.setRunLanguage",
            json!({ "lang": "fr-FR", "scope": "document", "paragraphId": 1 }),
        ),
        (
            "image.altText",
            json!({ "drawingId": drawing_id, "decorative": "yes" }),
        ),
    ] {
        error_codes.push(exec_api_err_code(client, cmd_id, params));
    }

    exec_api_cmd(
        client,
        "review.setDocumentProtection",
        json!({ "edit": "readOnly", "enforcement": true }),
    );
    for (cmd_id, params) in [
        ("doc.setProperties", json!({ "title": "Blocked" })),
        ("insert.symbol", json!({ "symbol": "©" })),
        (
            "proof.setRunLanguage",
            json!({ "lang": "de-DE", "scope": "document" }),
        ),
    ] {
        error_codes.push(exec_api_err_code(client, cmd_id, params));
    }

    M15ParityTrace {
        view_outcomes,
        props_outcomes,
        doc_outcomes,
        objects_snapshot,
        text_snapshot,
        error_codes,
        pdf_baseline_bytes,
        pdf_spotlight_bytes,
    }
}

#[test]
fn m15_commands_headless_vs_live_parity_and_spotlight_pdf_isolation() {
    let temp = TempDirGuard::new("m15_api_parity");
    let headless_work = temp.path().join("headless_work");
    let live_work = temp.path().join("live_work");
    let profile_dir = temp.path().join("profile");
    for dir in [&headless_work, &live_work, &profile_dir] {
        std::fs::create_dir_all(dir).expect("create dir");
    }

    let mut headless = DocxClient::new_blank(ApiConfig {
        sandbox: PathSandbox::confined(vec![headless_work.clone()], vec![headless_work.clone()]),
        ..ApiConfig::default()
    })
    .expect("headless");
    let live_session = EditorSession::new_blank(SessionConfig {
        sandbox: PathSandbox::confined(vec![live_work.clone()], vec![live_work.clone()]),
        ..SessionConfig::default()
    })
    .expect("live session");
    let (_pump, port) = LivePump::start(&profile_dir, "m15-win", live_session);
    let mut live = DocxClient::connect(ConnectOptions {
        host: "127.0.0.1".to_owned(),
        port,
        profile_dir: Some(profile_dir),
        instance_id: Some("m15-win".to_owned()),
        ..ConnectOptions::default()
    })
    .expect("live connect");

    let headless_trace = run_m15_client_trace(
        &mut headless,
        &headless_work.join("baseline.pdf"),
        &headless_work.join("spotlight.pdf"),
    );
    let live_trace = run_m15_client_trace(
        &mut live,
        &live_work.join("baseline.pdf"),
        &live_work.join("spotlight.pdf"),
    );
    assert_eq!(headless_trace, live_trace);
    assert_eq!(
        headless_trace.error_codes,
        vec![
            ControlErrorCode::BadRequest,
            ControlErrorCode::BadRequest,
            ControlErrorCode::BadRequest,
            ControlErrorCode::BadRequest,
            ControlErrorCode::BadRequest,
            ControlErrorCode::BadRequest,
            ControlErrorCode::BadRequest,
            ControlErrorCode::BadRequest,
            ControlErrorCode::BadRequest,
            ControlErrorCode::BadRequest,
            ControlErrorCode::Rejected,
            ControlErrorCode::Rejected,
            ControlErrorCode::Rejected,
        ]
    );
}

#[derive(Debug, PartialEq)]
struct M16ParityTrace {
    outcomes: Vec<(bool, serde_json::Value)>,
    text_snapshot: DocumentText,
    error_codes: Vec<ControlErrorCode>,
}

fn run_m16_typography_and_presets(client: &mut DocxClient) -> Vec<(bool, serde_json::Value)> {
    let mut outcomes = Vec::new();
    client
        .insert_text("Drop cap Item 42 alpha")
        .expect("insert p0");
    client.split_paragraph().expect("split");
    client.insert_text("Second Styled").expect("insert p1");

    client
        .set_selection(SetSelectionParams::range_in_paragraph(0, 0, 8))
        .expect("select p0");

    for (cmd_id, params) in [
        ("font.capabilities", json!({ "family": "Carlito" })),
        (
            "text.openType",
            json!({
                "ligatures": "standardContextual",
                "numForm": "oldStyle",
                "numSpacing": "tabular",
                "contextualAlternates": true,
                "stylisticSets": ["ss01"],
                "charScalePct": 115,
                "kerningMinPt": 10.0
            }),
        ),
        (
            "text.fontVariations",
            json!({ "axes": [{ "tag": "wght", "value": 650.0 }] }),
        ),
        (
            "paragraph.dropCap",
            json!({ "mode": "dropped", "lines": 3, "distancePt": 6.0, "charCount": 1 }),
        ),
        ("doc.setParagraphComposer", json!({ "mode": "multiLine" })),
        ("section.listPresets", json!({})),
        (
            "section.applyPreset",
            json!({ "presetId": "CompactNarrow" }),
        ),
    ] {
        let out = exec_api_cmd(client, cmd_id, params);
        outcomes.push((out.changed, out.data));
    }
    outcomes
}

fn run_m16_styles_and_search(client: &mut DocxClient) -> Vec<(bool, serde_json::Value)> {
    let mut outcomes = Vec::new();
    for (cmd_id, params) in [
        (
            "style.create",
            json!({ "styleId": "Heading1", "name": "heading 1", "kind": "paragraph", "basedOn": "Normal" }),
        ),
        (
            "style.createTableStyle",
            json!({ "styleId": "M16ApiGrid", "name": "M16 API Grid", "rowBandSize": 1 }),
        ),
        (
            "style.duplicateTableStyle",
            json!({ "sourceStyleId": "M16ApiGrid", "newStyleId": "M16ApiGrid2", "newName": "M16 API Grid 2" }),
        ),
    ] {
        let out = exec_api_cmd(client, cmd_id, params);
        outcomes.push((out.changed, out.data));
    }

    client
        .set_selection(SetSelectionParams::range_in_paragraph(2, 0, 6))
        .expect("select p2");
    client.apply_style("Heading1").expect("apply Heading1");
    client.set_bold(Some(true)).expect("set bold");

    for (cmd_id, params) in [
        ("style.updateFromSelection", json!({})),
        ("style.selectAllInstances", json!({ "styleId": "Heading1" })),
        ("edit.formatPainterToggle", json!({ "sticky": true })),
        ("edit.formatPainterToggle", json!({})),
        (
            "doc.find",
            json!({ "query": r"([A-Za-z]+)\s+(\d+)", "matchMode": "regex", "scope": "activeStory" }),
        ),
        (
            "doc.replace",
            json!({ "query": r"([A-Za-z]+)\s+(\d+)", "replacement": "$2-$1", "matchMode": "regex" }),
        ),
        (
            "doc.replaceAll",
            json!({ "query": "alpha", "replacement": "beta", "matchMode": "literal" }),
        ),
    ] {
        let out = exec_api_cmd(client, cmd_id, params);
        outcomes.push((out.changed, out.data));
    }
    outcomes
}

fn run_m16_client_trace(client: &mut DocxClient) -> M16ParityTrace {
    let mut outcomes = run_m16_typography_and_presets(client);
    outcomes.extend(run_m16_styles_and_search(client));
    let text_snapshot = client
        .get_text(TextQueryOptions::default())
        .expect("get_text");

    let mut error_codes = Vec::new();
    for (cmd_id, params) in [
        ("text.openType", json!({ "charScalePct": 700 })),
        (
            "text.fontVariations",
            json!({ "axes": [{ "tag": "bad", "value": 400.0 }] }),
        ),
        ("font.capabilities", json!({ "family": "" })),
        (
            "paragraph.dropCap",
            json!({ "mode": "dropped", "lines": 11 }),
        ),
        ("doc.setParagraphComposer", json!({ "mode": "bogus" })),
        ("section.listPresets", json!(["bad"])),
        (
            "section.applyPreset",
            json!({ "presetId": "MissingPreset" }),
        ),
        (
            "style.createTableStyle",
            json!({ "styleId": "Bad", "name": "Bad", "rowBandSize": -1 }),
        ),
        (
            "style.duplicateTableStyle",
            json!({ "sourceStyleId": "Heading1", "newStyleId": "Bad", "newName": "Bad" }),
        ),
        (
            "style.selectAllInstances",
            json!({ "styleId": "MissingStyle" }),
        ),
        ("edit.formatPainterToggle", json!({ "sticky": "yes" })),
        (
            "doc.find",
            json!({ "query": "a{999999}", "matchMode": "regex" }),
        ),
        (
            "doc.replace",
            json!({ "query": "a{999999}", "replacement": "x", "matchMode": "regex" }),
        ),
        ("doc.replaceAll", json!({ "query": "", "findFormat": {} })),
    ] {
        error_codes.push(exec_api_err_code(client, cmd_id, params));
    }

    exec_api_cmd(
        client,
        "review.setDocumentProtection",
        json!({ "edit": "readOnly", "enforcement": true }),
    );
    for (cmd_id, params) in [
        ("text.openType", json!({ "ligatures": "none" })),
        ("paragraph.dropCap", json!({ "mode": "none" })),
        ("doc.setParagraphComposer", json!({ "mode": "greedy" })),
    ] {
        error_codes.push(exec_api_err_code(client, cmd_id, params));
    }

    M16ParityTrace {
        outcomes,
        text_snapshot,
        error_codes,
    }
}

#[test]
fn m16_commands_headless_vs_live_parity_and_hostile_rejection() {
    let temp = TempDirGuard::new("m16_api_parity");
    let headless_work = temp.path().join("headless_work");
    let live_work = temp.path().join("live_work");
    let profile_dir = temp.path().join("profile");
    for dir in [&headless_work, &live_work, &profile_dir] {
        std::fs::create_dir_all(dir).expect("create dir");
    }

    let mut headless = DocxClient::new_blank(ApiConfig {
        sandbox: PathSandbox::confined(vec![headless_work.clone()], vec![headless_work.clone()]),
        ..ApiConfig::default()
    })
    .expect("headless");
    let live_session = EditorSession::new_blank(SessionConfig {
        sandbox: PathSandbox::confined(vec![live_work.clone()], vec![live_work.clone()]),
        ..SessionConfig::default()
    })
    .expect("live session");
    let (_pump, port) = LivePump::start(&profile_dir, "m16-win", live_session);
    let mut live = DocxClient::connect(ConnectOptions {
        host: "127.0.0.1".to_owned(),
        port,
        profile_dir: Some(profile_dir),
        instance_id: Some("m16-win".to_owned()),
        ..ConnectOptions::default()
    })
    .expect("live connect");

    let headless_trace = run_m16_client_trace(&mut headless);
    let live_trace = run_m16_client_trace(&mut live);
    assert_eq!(headless_trace, live_trace);
    assert_eq!(
        headless_trace.error_codes,
        vec![
            ControlErrorCode::BadRequest,
            ControlErrorCode::BadRequest,
            ControlErrorCode::BadRequest,
            ControlErrorCode::BadRequest,
            ControlErrorCode::BadRequest,
            ControlErrorCode::BadRequest,
            ControlErrorCode::BadRequest,
            ControlErrorCode::BadRequest,
            ControlErrorCode::BadRequest,
            ControlErrorCode::BadRequest,
            ControlErrorCode::BadRequest,
            ControlErrorCode::BadRequest,
            ControlErrorCode::BadRequest,
            ControlErrorCode::BadRequest,
            ControlErrorCode::Rejected,
            ControlErrorCode::Rejected,
            ControlErrorCode::Rejected,
        ]
    );
}

#[derive(Debug, PartialEq)]
struct M17ParityTrace {
    outcomes: Vec<(bool, serde_json::Value)>,
    text_snapshot: DocumentText,
    error_codes: Vec<ControlErrorCode>,
}

fn seed_m17_chapter_and_concordance(work_dir: &Path) -> (PathBuf, PathBuf, PathBuf) {
    let conc_path = work_dir.join("concordance.txt");
    std::fs::write(&conc_path, "keyword\tIndexing:Keywords\n").expect("write conc");

    let ch_path = work_dir.join("ch1.docx");
    let chapters_dir = work_dir.join("chapters");
    std::fs::create_dir_all(&chapters_dir).expect("create chapters dir");
    let nested_ch_path = chapters_dir.join("ch1.docx");
    let ch_session = EditorSession::new_blank(SessionConfig::default()).expect("blank ch");
    let ch_bytes = ch_session.package().to_bytes().expect("ch bytes");
    std::fs::write(&ch_path, &ch_bytes).expect("write ch1");
    std::fs::write(&nested_ch_path, ch_bytes).expect("write chapters/ch1");

    let master_path = work_dir.join("master.docx");
    (master_path, conc_path, ch_path)
}

fn run_m17_hf_line_tables(client: &mut DocxClient) -> Vec<(bool, serde_json::Value)> {
    let mut outcomes = Vec::new();
    client.insert_text("Name,Amount").expect("r0");
    client.split_paragraph().expect("s1");
    client.insert_text("Beta,20").expect("r1");
    client.split_paragraph().expect("s2");
    client.insert_text("Alpha,10").expect("r2");
    client.split_paragraph().expect("s3");
    client.insert_text("Total,0").expect("r3");

    for (cmd_id, params) in [
        (
            "insert.headerFooter",
            json!({ "action": "create", "kind": "header", "type": "default" }),
        ),
        (
            "insert.headerFooter",
            json!({ "action": "enter", "kind": "header", "type": "default" }),
        ),
        ("headerFooter.state", json!({})),
        ("insert.headerFooter", json!({ "action": "close" })),
        (
            "layout.lineNumbers",
            json!({ "mode": "continuous", "start": 1, "countBy": 1 }),
        ),
        ("paragraph.suppressLineNumbers", json!({ "suppress": true })),
        ("layout.lineNumbers", json!({ "mode": "none" })),
    ] {
        let out = exec_api_cmd(client, cmd_id, params);
        outcomes.push((out.changed, out.data));
    }

    let paras = client
        .get_paragraphs(ParagraphQueryOptions {
            story: None,
            offset: Some(0),
            limit: Some(20),
            include_runs: false,
        })
        .expect("get_paragraphs");
    let pids: Vec<u64> = paras.paragraphs.iter().map(|p| p.node_id.0).collect();
    let tbl = exec_api_cmd(
        client,
        "table.convertTextToTable",
        json!({ "paragraphIds": pids, "separator": "comma", "columnCount": 2 }),
    );
    let tbl_id = tbl.data["tableId"].as_u64().expect("tableId");
    let cell_ids: Vec<u64> = tbl.data["cellIds"]
        .as_array()
        .expect("cellIds")
        .iter()
        .map(|v| v.as_u64().expect("cell u64"))
        .collect();
    outcomes.push((tbl.changed, tbl.data));

    for (cmd_id, params) in [
        (
            "table.formula",
            json!({ "cellId": cell_ids[7], "formula": "=SUM(ABOVE)", "numberFormat": "#,##0.00" }),
        ),
        ("table.refreshFormulas", json!({ "tableId": tbl_id })),
        (
            "table.sort",
            json!({
                "tableId": tbl_id,
                "hasHeaderRow": true,
                "keys": [{ "columnIndex": 0, "sortType": "text", "direction": "asc" }]
            }),
        ),
        (
            "table.convertTableToText",
            json!({ "tableId": tbl_id, "separator": "tab" }),
        ),
    ] {
        let out = exec_api_cmd(client, cmd_id, params);
        outcomes.push((out.changed, out.data));
    }
    outcomes
}

fn run_m17_lists_refs_index(
    client: &mut DocxClient,
    conc_path: &Path,
) -> Vec<(bool, serde_json::Value)> {
    let mut outcomes = Vec::new();
    client.split_paragraph().expect("split");
    client.insert_text("Heading One").expect("h1");
    let p_h1 = client
        .get_paragraphs(ParagraphQueryOptions {
            story: None,
            offset: Some(0),
            limit: Some(20),
            include_runs: false,
        })
        .expect("paras")
        .paragraphs
        .len()
        - 1;
    exec_api_cmd(
        client,
        "style.create",
        json!({ "styleId": "Heading1", "name": "heading 1", "kind": "paragraph", "basedOn": "Normal" }),
    );
    client
        .set_selection(SetSelectionParams::range_in_paragraph(p_h1, 0, 5))
        .expect("sel h1");
    client.apply_style("Heading1").expect("apply h1");
    client.split_paragraph().expect("split body");
    client.insert_text("Rust keyword item one").expect("item 1");
    let p_body = p_h1 + 1;
    client.split_paragraph().expect("split item2");
    client.insert_text("Item two").expect("item 2");
    let p_item2 = p_h1 + 2;

    let paras = client
        .get_paragraphs(ParagraphQueryOptions {
            story: None,
            offset: Some(0),
            limit: Some(20),
            include_runs: false,
        })
        .expect("get_paragraphs");
    let body_id = paras.paragraphs[p_body].node_id.0;
    let _ = paras.paragraphs[p_item2].node_id.0;

    client
        .set_selection(SetSelectionParams {
            paragraph_index: Some(p_body),
            anchor_offset: Some(0),
            focus_paragraph_index: Some(p_item2),
            focus_offset: Some(0),
            ..SetSelectionParams::default()
        })
        .expect("select list range");

    let ml = exec_api_cmd(
        client,
        "list.multilevel",
        json!({ "preset": "decimalOutline", "styleId": "M17ApiList", "name": "M17 API List", "applyToSelection": true }),
    );
    outcomes.push((ml.changed, ml.data));
    let ch = exec_api_cmd(
        client,
        "list.chapterNumbering",
        json!({ "preset": "chapterPrefix" }),
    );
    outcomes.push((ch.changed, ch.data));

    client
        .set_selection(SetSelectionParams::at_paragraph(p_item2, 0))
        .expect("select p_item2");

    for (cmd_id, params) in [
        (
            "list.setNumberingValue",
            json!({ "startAt": 3, "restart": true }),
        ),
        ("list.continueNumbering", json!({})),
        ("list.restartNumbering", json!({})),
        ("list.listStyles", json!({})),
        (
            "insert.caption",
            json!({ "anchorParagraphId": body_id, "label": "Figure", "text": "Chart", "bookmarkName": "fig_api" }),
        ),
        (
            "doc.crossReferenceTargets",
            json!({ "targetKind": "heading" }),
        ),
    ] {
        let out = exec_api_cmd(client, cmd_id, params);
        outcomes.push((out.changed, out.data));
    }

    client
        .set_selection(SetSelectionParams::range_in_paragraph(p_item2, 0, 0))
        .expect("sel item2");
    let xref = exec_api_cmd(
        client,
        "insert.crossReference",
        json!({ "targetKind": "bookmark", "bookmark": "fig_api", "insertAs": "text" }),
    );
    outcomes.push((xref.changed, xref.data));

    client
        .set_selection(SetSelectionParams::range_in_paragraph(p_body, 0, 4))
        .expect("sel body");
    for (cmd_id, params) in [
        (
            "insert.tableOfFigures",
            json!({ "label": "Figure", "includeLabelAndNumber": true }),
        ),
        (
            "insert.markTcEntry",
            json!({ "paragraphId": body_id, "text": "TC Entry", "level": 1 }),
        ),
        (
            "insert.markIndexEntry",
            json!({ "paragraphId": body_id, "mainEntry": "Rust" }),
        ),
        (
            "insert.index",
            json!({ "columns": 2, "headingLetter": true }),
        ),
        (
            "index.applyConcordance",
            json!({ "path": conc_path.to_string_lossy() }),
        ),
        ("fields.updateAll", json!({})),
    ] {
        let out = exec_api_cmd(client, cmd_id, params);
        outcomes.push((out.changed, out.data));
    }
    outcomes
}

fn run_m17_bib_and_master(
    client: &mut DocxClient,
    master_path: &Path,
) -> Vec<(bool, serde_json::Value)> {
    let mut outcomes = Vec::new();
    let _ = exec_api_cmd(
        client,
        "file.saveAs",
        json!({ "path": master_path.to_string_lossy() }),
    );
    for (cmd_id, params) in [
        (
            "bibliography.upsertSource",
            json!({
                "tag": "Knuth1997",
                "sourceType": "Book",
                "title": "TAOCP",
                "authors": [{ "first": "Donald", "last": "Knuth" }],
                "year": "1997"
            }),
        ),
        ("bibliography.listSources", json!({})),
        ("bibliography.setStyle", json!({ "style": "ieee" })),
        (
            "bibliography.insertCitation",
            json!({ "tag": "Knuth1997", "pages": "5" }),
        ),
        (
            "bibliography.insertBibliography",
            json!({ "title": "References" }),
        ),
        ("bibliography.updateBibliography", json!({})),
        ("bibliography.deleteSource", json!({ "tag": "Knuth1997" })),
        (
            "master.insertSubDocument",
            json!({ "targetPath": "ch1.docx" }),
        ),
        ("master.listSubDocuments", json!({})),
    ] {
        let out = exec_api_cmd(client, cmd_id, params);
        outcomes.push((out.changed, out.data));
    }

    let list_out = exec_api_cmd(client, "master.listSubDocuments", json!({}));
    let rel_id = list_out.data["subDocuments"][0]["relId"]
        .as_str()
        .expect("relId")
        .to_owned();
    let reord = exec_api_cmd(
        client,
        "master.reorderSubDocuments",
        json!({ "relIds": [rel_id.clone()] }),
    );
    outcomes.push((reord.changed, reord.data));

    let comp = exec_api_cmd(
        client,
        "master.compileBook",
        json!({ "insertChapterSectionBreaks": true }),
    );
    outcomes.push((comp.changed, comp.data));

    let ins2 = exec_api_cmd(
        client,
        "master.insertSubDocument",
        json!({ "targetPath": "ch1.docx" }),
    );
    let rel2 = ins2.data["relId"].as_str().expect("rel2").to_owned();
    let unlink = exec_api_cmd(client, "master.unlinkSubDocument", json!({ "relId": rel2 }));
    outcomes.push((unlink.changed, unlink.data));

    let ins3 = exec_api_cmd(
        client,
        "master.insertSubDocument",
        json!({ "targetPath": "chapters/ch1.docx" }),
    );
    let rel3 = ins3.data["relId"].as_str().expect("rel3").to_owned();
    let unlink_nested = exec_api_cmd(client, "master.unlinkSubDocument", json!({ "relId": rel3 }));
    outcomes.push((unlink_nested.changed, unlink_nested.data));

    let ins4 = exec_api_cmd(
        client,
        "master.insertSubDocument",
        json!({ "targetPath": "ch1.docx" }),
    );
    let rel4 = ins4.data["relId"].as_str().expect("rel4").to_owned();
    let rem = exec_api_cmd(client, "master.removeSubDocument", json!({ "relId": rel4 }));
    outcomes.push((rem.changed, rem.data));
    outcomes
}

fn run_m17_client_trace(
    client: &mut DocxClient,
    work_dir: &Path,
    outside_dir: &Path,
) -> M17ParityTrace {
    let (master_path, conc_path, _ch_path) = seed_m17_chapter_and_concordance(work_dir);
    let mut outcomes = run_m17_hf_line_tables(client);
    outcomes.extend(run_m17_lists_refs_index(client, &conc_path));
    outcomes.extend(run_m17_bib_and_master(client, &master_path));

    let text_snapshot = client
        .get_text(TextQueryOptions::default())
        .expect("get_text");

    let outside_conc = outside_dir.join("evil_conc.txt");
    let outside_book = outside_dir.join("evil_book.docx");
    let junc_dir = work_dir.join("junc_out");
    create_dir_link(outside_dir, &junc_dir);
    let mut error_codes = Vec::new();
    for (cmd_id, params) in [
        ("layout.lineNumbers", json!({ "mode": "bogus" })),
        (
            "table.formula",
            json!({ "cellId": 999_999u64, "formula": "=1+1" }),
        ),
        (
            "bibliography.upsertSource",
            json!({ "tag": "Bad", "url": "javascript:alert(1)" }),
        ),
        (
            "index.applyConcordance",
            json!({ "path": "../evil_conc.txt" }),
        ),
        (
            "index.applyConcordance",
            json!({ "path": r"\\evil\share\conc.txt" }),
        ),
        (
            "index.applyConcordance",
            json!({ "path": outside_conc.to_string_lossy() }),
        ),
        (
            "index.applyConcordance",
            json!({ "path": junc_dir.join("evil_conc.txt").to_string_lossy() }),
        ),
        (
            "master.compileBook",
            json!({ "outputPath": "../evil_book.docx" }),
        ),
        (
            "master.compileBook",
            json!({ "outputPath": outside_book.to_string_lossy() }),
        ),
        (
            "master.compileBook",
            json!({ "outputPath": junc_dir.join("evil_book.docx").to_string_lossy() }),
        ),
    ] {
        error_codes.push(exec_api_err_code(client, cmd_id, params));
    }

    let junc_ins = exec_api_cmd(
        client,
        "master.insertSubDocument",
        json!({ "targetPath": "junc_out/evil_ch.docx" }),
    );
    let junc_rel = junc_ins.data["relId"]
        .as_str()
        .expect("junc relId")
        .to_owned();
    let comp_junc_err = client
        .execute_json("master.compileBook", json!({}))
        .expect_err("junc_out/evil_ch.docx compileBook must fail");
    assert!(
        comp_junc_err
            .to_string()
            .contains("outside confined read roots"),
        "expected junction canonicalization escape error, got: {comp_junc_err}"
    );
    error_codes.push(comp_junc_err.error_code());
    let unlink_junc_err = client
        .execute_json("master.unlinkSubDocument", json!({ "relId": junc_rel }))
        .expect_err("junc_out/evil_ch.docx unlinkSubDocument must fail");
    assert!(
        unlink_junc_err
            .to_string()
            .contains("outside confined read roots"),
        "expected junction canonicalization escape error, got: {unlink_junc_err}"
    );
    error_codes.push(unlink_junc_err.error_code());
    let _ = exec_api_cmd(
        client,
        "master.removeSubDocument",
        json!({ "relId": junc_rel }),
    );

    M17ParityTrace {
        outcomes,
        text_snapshot,
        error_codes,
    }
}

#[test]
fn m17_commands_headless_vs_live_parity_and_sandbox_rejection() {
    let temp = TempDirGuard::new("m17_api_parity");
    let headless_work = temp.path().join("headless_work");
    let live_work = temp.path().join("live_work");
    let outside_dir = temp.path().join("outside");
    let profile_dir = temp.path().join("profile");
    for dir in [&headless_work, &live_work, &outside_dir, &profile_dir] {
        std::fs::create_dir_all(dir).expect("create dir");
    }
    std::fs::write(outside_dir.join("evil_conc.txt"), "Rust\tRust\n").expect("write evil conc");
    let evil_ch = EditorSession::new_blank(SessionConfig::default()).expect("blank evil ch");
    std::fs::write(
        outside_dir.join("evil_ch.docx"),
        evil_ch.package().to_bytes().expect("evil ch bytes"),
    )
    .expect("write evil ch");

    let mut headless = DocxClient::new_blank(ApiConfig {
        sandbox: PathSandbox::confined(vec![headless_work.clone()], vec![headless_work.clone()]),
        ..ApiConfig::default()
    })
    .expect("headless");
    let live_session = EditorSession::new_blank(SessionConfig {
        sandbox: PathSandbox::confined(vec![live_work.clone()], vec![live_work.clone()]),
        ..SessionConfig::default()
    })
    .expect("live session");
    let (_pump, port) = LivePump::start(&profile_dir, "m17-win", live_session);
    let mut live = DocxClient::connect(ConnectOptions {
        host: "127.0.0.1".to_owned(),
        port,
        profile_dir: Some(profile_dir),
        instance_id: Some("m17-win".to_owned()),
        ..ConnectOptions::default()
    })
    .expect("live connect");

    let headless_trace = run_m17_client_trace(&mut headless, &headless_work, &outside_dir);
    let live_trace = run_m17_client_trace(&mut live, &live_work, &outside_dir);
    assert_eq!(headless_trace, live_trace);
    assert_eq!(
        headless_trace.error_codes,
        vec![
            ControlErrorCode::BadRequest,
            ControlErrorCode::Rejected,
            ControlErrorCode::Rejected,
            ControlErrorCode::Rejected,
            ControlErrorCode::Rejected,
            ControlErrorCode::Rejected,
            ControlErrorCode::Rejected,
            ControlErrorCode::Rejected,
            ControlErrorCode::Rejected,
            ControlErrorCode::Rejected,
            ControlErrorCode::Rejected,
            ControlErrorCode::Rejected,
        ]
    );
}

#[derive(Debug, PartialEq)]
struct M18ParityTrace {
    outcomes: Vec<(bool, serde_json::Value)>,
    text_snapshot: DocumentText,
    error_codes: Vec<ControlErrorCode>,
}

fn m18_parity_png_bytes() -> Vec<u8> {
    vec![
        0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44,
        0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1F,
        0x15, 0xC4, 0x89, 0x00, 0x00, 0x00, 0x0A, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9C, 0x63, 0x00,
        0x01, 0x00, 0x00, 0x05, 0x00, 0x01, 0x0D, 0x0A, 0x2D, 0xB4, 0x00, 0x00, 0x00, 0x00, 0x49,
        0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
    ]
}

fn seed_m18_api_files(work_dir: &Path) -> (PathBuf, PathBuf, PathBuf, PathBuf) {
    let pdf_path = work_dir.join("spec.pdf");
    let mp4_path = work_dir.join("clip.mp4");
    let poster_path = work_dir.join("poster.png");
    let extract_path = work_dir.join("extracted.pdf");
    std::fs::write(&pdf_path, b"%PDF-1.7\n1 0 obj\n<<>>\nendobj\n").expect("write pdf");
    std::fs::write(
        &mp4_path,
        b"\x00\x00\x00\x18ftypmp42\x00\x00\x00\x00mp42isom",
    )
    .expect("write mp4");
    std::fs::write(&poster_path, m18_parity_png_bytes()).expect("write poster");
    (pdf_path, mp4_path, poster_path, extract_path)
}

fn run_m18_images_shapes_smartart_eq_barcode(
    client: &mut DocxClient,
) -> Vec<(bool, serde_json::Value)> {
    let mut outcomes = Vec::new();
    let img_b64 = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNkYAAAAAYAAjCB0C8AAAAASUVORK5CYII=";

    let img = exec_api_cmd(
        client,
        "image.insert",
        json!({ "bytesBase64": img_b64, "contentType": "image/png", "widthEmu": 457_200, "heightEmu": 457_200 }),
    );
    let img_id = img.data["drawingId"].as_u64().expect("img drawingId");
    outcomes.push((img.changed, img.data));

    for (cmd_id, params) in [
        (
            "image.effects",
            json!({ "drawingId": img_id, "colorMode": "sepia", "brightness": 10, "gamma": 1.2 }),
        ),
        (
            "image.compress",
            json!({ "drawingId": img_id, "preset": "email96", "jpegQuality": 75, "format": "jpeg" }),
        ),
    ] {
        let out = exec_api_cmd(client, cmd_id, params);
        outcomes.push((out.changed, out.data));
    }

    let sh = exec_api_cmd(
        client,
        "insert.shape",
        json!({ "preset": "star5", "fillHex": "#FFCC00", "strokeHex": "#1F4E79" }),
    );
    let sh_id = sh.data["drawingId"].as_u64().expect("shape drawingId");
    outcomes.push((sh.changed, sh.data));
    for (cmd_id, params) in [
        (
            "shape.style",
            json!({ "drawingId": sh_id, "strokeDash": "dash" }),
        ),
        ("shape.inspect", json!({ "drawingId": sh_id })),
    ] {
        let out = exec_api_cmd(client, cmd_id, params);
        outcomes.push((out.changed, out.data));
    }

    let tb1 = exec_api_cmd(
        client,
        "insert.textBox",
        json!({ "text": "Box1", "widthEmu": 457_200, "heightEmu": 228_600 }),
    );
    let tb1_id = tb1.data["drawingId"].as_u64().expect("tb1");
    outcomes.push((tb1.changed, tb1.data));
    let tb2 = exec_api_cmd(
        client,
        "insert.textBox",
        json!({ "text": "", "widthEmu": 457_200, "heightEmu": 228_600 }),
    );
    let tb2_id = tb2.data["drawingId"].as_u64().expect("tb2");
    outcomes.push((tb2.changed, tb2.data));
    for (cmd_id, params) in [
        (
            "shape.linkTextBox",
            json!({ "sourceDrawingId": tb1_id, "targetDrawingId": tb2_id }),
        ),
        (
            "shape.setText",
            json!({ "drawingId": tb1_id, "text": "Chain overflow text" }),
        ),
        ("shape.unlinkTextBox", json!({ "drawingId": tb2_id })),
    ] {
        let out = exec_api_cmd(client, cmd_id, params);
        outcomes.push((out.changed, out.data));
    }

    let sa = exec_api_cmd(
        client,
        "insert.smartArt",
        json!({
            "layout": "basicProcess",
            "palette": "colorful",
            "nodes": [{ "id": "a", "label": "One" }, { "id": "b", "label": "Two" }]
        }),
    );
    let sa_id = sa.data["drawingId"].as_u64().expect("sa id");
    outcomes.push((sa.changed, sa.data));
    for (cmd_id, params) in [
        (
            "smartArt.update",
            json!({ "drawingId": sa_id, "layout": "hierarchy", "palette": "accent2" }),
        ),
        ("smartArt.inspect", json!({ "drawingId": sa_id })),
    ] {
        let out = exec_api_cmd(client, cmd_id, params);
        outcomes.push((out.changed, out.data));
    }

    let eq = exec_api_cmd(
        client,
        "insert.equation",
        json!({ "latex": r"\frac{x^2}{y+1}", "display": true }),
    );
    let eq_id = eq.data["equationId"].as_u64().expect("eq id");
    outcomes.push((eq.changed, eq.data));
    for (cmd_id, params) in [
        ("equation.inspect", json!({ "equationId": eq_id })),
        (
            "equation.update",
            json!({ "equationId": eq_id, "linearText": "a/b + c" }),
        ),
        ("insert.removeEquation", json!({ "equationId": eq_id })),
    ] {
        let out = exec_api_cmd(client, cmd_id, params);
        outcomes.push((out.changed, out.data));
    }

    let bc = exec_api_cmd(
        client,
        "insert.barcode",
        json!({ "symbology": "qrCode", "payload": "https://rocx.example" }),
    );
    let bc_id = bc.data["drawingId"].as_u64().expect("bc id");
    outcomes.push((bc.changed, bc.data));
    for (cmd_id, params) in [
        (
            "barcode.update",
            json!({ "drawingId": bc_id, "symbology": "code128", "payload": "ROCX-128", "showHumanText": true }),
        ),
        ("barcode.inspect", json!({ "drawingId": bc_id })),
    ] {
        let out = exec_api_cmd(client, cmd_id, params);
        outcomes.push((out.changed, out.data));
    }
    outcomes
}

fn run_m18_media_and_forms(
    client: &mut DocxClient,
    pdf_path: &Path,
    mp4_path: &Path,
    poster_path: &Path,
    extract_path: &Path,
) -> Vec<(bool, serde_json::Value)> {
    let mut outcomes = Vec::new();
    let ole = exec_api_cmd(
        client,
        "insert.oleObject",
        json!({ "path": pdf_path.to_string_lossy() }),
    );
    let ole_id = ole.data["nodeId"].as_u64().expect("ole nodeId");
    outcomes.push((ole.changed, ole.data));

    let ext = exec_api_cmd(
        client,
        "media.extract",
        json!({ "nodeId": ole_id, "outputPath": extract_path.to_string_lossy() }),
    );
    assert_eq!(
        std::fs::read(extract_path).expect("read extracted pdf"),
        b"%PDF-1.7\n1 0 obj\n<<>>\nendobj\n"
    );
    outcomes.push((
        ext.changed,
        json!({
            "nodeId": ext.data["nodeId"],
            "filename": ext.data["filename"],
            "bytesWritten": ext.data["bytesWritten"],
        }),
    ));

    let media = exec_api_cmd(
        client,
        "insert.media",
        json!({
            "path": mp4_path.to_string_lossy(),
            "posterPath": poster_path.to_string_lossy(),
            "label": "Clip"
        }),
    );
    let media_id = media.data["nodeId"].as_u64().expect("media nodeId");
    outcomes.push((media.changed, media.data));
    for (cmd_id, params) in [
        (
            "media.update",
            json!({ "nodeId": media_id, "label": "Clip Updated" }),
        ),
        ("media.inspect", json!({ "nodeId": media_id })),
        ("media.remove", json!({ "nodeId": media_id })),
    ] {
        let out = exec_api_cmd(client, cmd_id, params);
        outcomes.push((out.changed, out.data));
    }

    let email = exec_api_cmd(
        client,
        "insert.contentControl",
        json!({
            "kind": "plainText",
            "alias": "Email",
            "tag": "email",
            "tabIndex": 1,
            "required": true,
            "validation": { "rule": "email" },
            "inline": false
        }),
    );
    let email_id = email.data["sdtId"].as_u64().expect("email sdtId");
    outcomes.push((email.changed, email.data));
    let chk = exec_api_cmd(
        client,
        "insert.contentControl",
        json!({ "kind": "checkbox", "alias": "Terms", "checked": false, "tabIndex": 2, "inline": false }),
    );
    let chk_id = chk.data["sdtId"].as_u64().expect("chk sdtId");
    outcomes.push((chk.changed, chk.data));

    for (cmd_id, params) in [
        (
            "insert.setContentControlValue",
            json!({ "sdtId": email_id, "value": "ada@lovelace.org" }),
        ),
        (
            "form.setProperties",
            json!({ "sdtId": email_id, "alias": "PrimaryEmail" }),
        ),
        ("form.toggleCheckbox", json!({ "sdtId": chk_id })),
        ("form.listControls", json!({})),
        ("form.validateAll", json!({})),
        ("form.nextField", json!({ "fromSdtId": email_id })),
        ("form.prevField", json!({})),
        ("form.designMode", json!({ "enabled": true })),
        ("form.designMode", json!({ "enabled": false })),
        ("form.removeControl", json!({ "sdtId": chk_id })),
    ] {
        let out = exec_api_cmd(client, cmd_id, params);
        outcomes.push((out.changed, out.data));
    }
    outcomes
}

fn run_m18_client_trace(
    client: &mut DocxClient,
    work_dir: &Path,
    outside_dir: &Path,
) -> M18ParityTrace {
    let (pdf_path, mp4_path, poster_path, extract_path) = seed_m18_api_files(work_dir);
    let mut outcomes = run_m18_images_shapes_smartart_eq_barcode(client);
    outcomes.extend(run_m18_media_and_forms(
        client,
        &pdf_path,
        &mp4_path,
        &poster_path,
        &extract_path,
    ));

    let text_snapshot = client
        .get_text(TextQueryOptions::default())
        .expect("get_text");

    let junc_dir = work_dir.join("junc_m18");
    create_dir_link(outside_dir, &junc_dir);
    let mut hostile_cases = vec![
        (
            "insert.oleObject",
            json!({ "path": "../outside/secret.pdf" }),
        ),
        (
            "insert.oleObject",
            json!({ "path": r"\\evil\share\secret.pdf" }),
        ),
        (
            "insert.oleObject",
            json!({ "path": outside_dir.join("secret.pdf").to_string_lossy() }),
        ),
        (
            "insert.oleObject",
            json!({ "path": junc_dir.join("secret.pdf").to_string_lossy() }),
        ),
        (
            "insert.oleObject",
            json!({ "filename": "evil.exe", "bytesBase64": "YQ==" }),
        ),
        ("insert.media", json!({ "path": "../outside/secret.mp4" })),
        (
            "insert.media",
            json!({ "path": r"\\evil\share\secret.mp4" }),
        ),
        (
            "insert.media",
            json!({ "path": outside_dir.join("secret.mp4").to_string_lossy() }),
        ),
        (
            "insert.media",
            json!({ "path": junc_dir.join("secret.mp4").to_string_lossy() }),
        ),
        (
            "insert.media",
            json!({ "path": mp4_path.to_string_lossy(), "posterPath": outside_dir.join("evil.png").to_string_lossy() }),
        ),
        ("insert.media", json!({ "url": "javascript:alert(1)" })),
        (
            "media.extract",
            json!({ "outputPath": "../outside/escape.pdf" }),
        ),
        (
            "media.extract",
            json!({ "outputPath": r"\\evil\share\escape.pdf" }),
        ),
        (
            "media.extract",
            json!({ "outputPath": outside_dir.join("escape.pdf").to_string_lossy() }),
        ),
        (
            "media.extract",
            json!({ "outputPath": junc_dir.join("escape.pdf").to_string_lossy() }),
        ),
        ("insert.contentControl", json!({ "kind": "signatureLine" })),
        (
            "insert.contentControl",
            json!({ "kind": "plainText", "validation": { "rule": "regex", "pattern": "a".repeat(257) } }),
        ),
    ];
    let sym_pdf = work_dir.join("sym_secret.pdf");
    if create_file_symlink_if_supported(&outside_dir.join("secret.pdf"), &sym_pdf) {
        hostile_cases.push((
            "insert.oleObject",
            json!({ "path": sym_pdf.to_string_lossy() }),
        ));
    }
    let error_codes: Vec<ControlErrorCode> = hostile_cases
        .into_iter()
        .map(|(cmd, params)| exec_api_err_code(client, cmd, params))
        .collect();

    M18ParityTrace {
        outcomes,
        text_snapshot,
        error_codes,
    }
}

#[test]
fn m18_commands_headless_vs_live_parity_and_sandbox_rejection() {
    let temp = TempDirGuard::new("m18_api_parity");
    let headless_work = temp.path().join("headless_work");
    let live_work = temp.path().join("live_work");
    let outside_dir = temp.path().join("outside");
    let profile_dir = temp.path().join("profile");
    for dir in [&headless_work, &live_work, &outside_dir, &profile_dir] {
        std::fs::create_dir_all(dir).expect("create dir");
    }
    std::fs::write(
        outside_dir.join("secret.pdf"),
        b"%PDF-1.7\n1 0 obj\n<<>>\nendobj\n",
    )
    .expect("write outside pdf");
    std::fs::write(
        outside_dir.join("secret.mp4"),
        b"\x00\x00\x00\x18ftypmp42\x00\x00\x00\x00mp42isom",
    )
    .expect("write outside mp4");
    std::fs::write(outside_dir.join("evil.png"), m18_parity_png_bytes())
        .expect("write outside png");

    let mut headless = DocxClient::new_blank(ApiConfig {
        sandbox: PathSandbox::confined(vec![headless_work.clone()], vec![headless_work.clone()]),
        ..ApiConfig::default()
    })
    .expect("headless");
    let live_session = EditorSession::new_blank(SessionConfig {
        sandbox: PathSandbox::confined(vec![live_work.clone()], vec![live_work.clone()]),
        ..SessionConfig::default()
    })
    .expect("live session");
    let (_pump, port) = LivePump::start(&profile_dir, "m18-win", live_session);
    let mut live = DocxClient::connect(ConnectOptions {
        host: "127.0.0.1".to_owned(),
        port,
        profile_dir: Some(profile_dir),
        instance_id: Some("m18-win".to_owned()),
        ..ConnectOptions::default()
    })
    .expect("live connect");

    let headless_trace = run_m18_client_trace(&mut headless, &headless_work, &outside_dir);
    let live_trace = run_m18_client_trace(&mut live, &live_work, &outside_dir);
    assert_eq!(headless_trace, live_trace);
    assert!(
        headless_trace.error_codes.len() >= 17
            && headless_trace.error_codes[..16]
                .iter()
                .all(|&c| c == ControlErrorCode::Rejected)
            && headless_trace.error_codes[16] == ControlErrorCode::BadRequest
    );
}

#[derive(Debug, PartialEq)]
struct M19ParityTrace {
    outcomes: Vec<(bool, serde_json::Value)>,
    typed_dicts_len: usize,
    typed_hyph_enabled: bool,
    typed_synonym_found: bool,
    text_snapshot: DocumentText,
    error_codes: Vec<ControlErrorCode>,
}

fn run_m19_dict_and_grammar_trace(
    client: &mut DocxClient,
    work_dir: &Path,
    lt_port: u16,
) -> Vec<(bool, serde_json::Value)> {
    let sv_aff = work_dir.join("sv-SE.aff");
    let sv_dic = work_dir.join("sv-SE.dic");
    std::fs::write(&sv_aff, "SET UTF-8\n").expect("write sv aff");
    std::fs::write(&sv_dic, "1\nhej\n").expect("write sv dic");

    let mut outcomes = Vec::new();
    for (cmd_id, params) in [
        ("proof.listDictionaries", json!({})),
        (
            "proof.installDictionary",
            json!({
                "language": "sv-SE",
                "affPath": sv_aff.to_string_lossy(),
                "dicPath": sv_dic.to_string_lossy()
            }),
        ),
        (
            "proof.installDictionary",
            json!({ "language": "da-DK", "affText": "SET UTF-8\n", "dicText": "1\ntak\n" }),
        ),
        ("proof.removeDictionary", json!({ "language": "sv-SE" })),
        ("proof.removeDictionary", json!({ "language": "da-DK" })),
        ("proof.addCustomWord", json!({ "word": "RocxParity" })),
        ("proof.listCustomWords", json!({})),
        ("proof.removeCustomWord", json!({ "word": "RocxParity" })),
        ("proof.listCustomWords", json!({})),
        ("proof.getGrammarConfig", json!({})),
    ] {
        let out = exec_api_cmd(client, cmd_id, params);
        outcomes.push((out.changed, out.data));
    }

    client
        .insert_text("The the Happy world")
        .expect("insert text");
    let pid = client
        .get_paragraphs(ParagraphQueryOptions {
            story: None,
            offset: Some(0),
            limit: Some(5),
            include_runs: false,
        })
        .expect("get paragraphs")
        .paragraphs[0]
        .node_id
        .0;

    for (cmd_id, params) in [
        (
            "proof.ignoreRule",
            json!({ "ruleId": "grammar.repeated_word" }),
        ),
        ("proof.checkLanguageTool", json!({})),
        (
            "proof.setGrammarConfig",
            json!({
                "checkStyle": false,
                "languageTool": {
                    "enabled": true,
                    "endpoint": format!("http://127.0.0.1:{lt_port}/v2/check"),
                    "allowRemote": false,
                    "timeoutMs": 2000
                }
            }),
        ),
        ("proof.checkLanguageTool", json!({ "paragraphId": pid })),
        ("proof.checkDocument", json!({})),
    ] {
        let out = exec_api_cmd(client, cmd_id, params);
        outcomes.push((out.changed, out.data));
    }
    outcomes
}

fn run_m19_hyph_and_thesaurus_trace(client: &mut DocxClient) -> Vec<(bool, serde_json::Value)> {
    let mut outcomes = Vec::new();
    for (cmd_id, params) in [
        ("proof.getHyphenation", json!({})),
        (
            "proof.setHyphenation",
            json!({
                "autoHyphenation": true,
                "hyphenationZoneTwips": 360,
                "acrossPageRule": "moveWord",
                "wordSpacing": { "enabled": true, "minPct": 80, "desiredPct": 100, "maxPct": 125 }
            }),
        ),
        ("proof.getHyphenation", json!({})),
        ("paragraph.suppressAutoHyphens", json!({ "suppress": true })),
        ("paragraph.suppressAutoHyphens", json!({})),
    ] {
        let out = exec_api_cmd(client, cmd_id, params);
        outcomes.push((out.changed, out.data));
    }

    client
        .set_selection(SetSelectionParams::at_paragraph(0, 10))
        .expect("caret on Happy");
    for (cmd_id, params) in [
        ("proof.thesaurusLookup", json!({})),
        ("proof.replaceWithSynonym", json!({ "synonym": "glad" })),
        ("edit.undo", json!({})),
        ("edit.redo", json!({})),
    ] {
        let out = exec_api_cmd(client, cmd_id, params);
        outcomes.push((out.changed, out.data));
    }
    outcomes
}

fn run_m19_client_trace(
    client: &mut DocxClient,
    work_dir: &Path,
    outside_dir: &Path,
    lt_port: u16,
) -> M19ParityTrace {
    let mut outcomes = run_m19_dict_and_grammar_trace(client, work_dir, lt_port);
    outcomes.extend(run_m19_hyph_and_thesaurus_trace(client));

    let typed_dicts_len = client.list_dictionaries().expect("typed dicts").len();
    let typed_hyph_enabled = client
        .get_hyphenation()
        .expect("typed hyph")
        .auto_hyphenation;
    let typed_synonym_found = client
        .thesaurus_lookup(Some("fast"), Some("en-US"))
        .expect("typed thesaurus")
        .is_some();
    let text_snapshot = client
        .get_text(TextQueryOptions::default())
        .expect("get_text");

    let junc_dir = work_dir.join("junc_m19");
    create_dir_link(outside_dir, &junc_dir);
    let mut hostile_cases = vec![
        (
            "proof.installDictionary",
            json!({
                "language": "sv-SE",
                "affPath": "../outside/evil.aff",
                "dicPath": "../outside/evil.dic"
            }),
        ),
        (
            "proof.installDictionary",
            json!({
                "language": "sv-SE",
                "affPath": r"\\evil\share\evil.aff",
                "dicPath": r"\\evil\share\evil.dic"
            }),
        ),
        (
            "proof.installDictionary",
            json!({
                "language": "sv-SE",
                "affPath": outside_dir.join("evil.aff").to_string_lossy(),
                "dicPath": outside_dir.join("evil.dic").to_string_lossy()
            }),
        ),
        (
            "proof.installDictionary",
            json!({
                "language": "sv-SE",
                "affPath": junc_dir.join("evil.aff").to_string_lossy(),
                "dicPath": junc_dir.join("evil.dic").to_string_lossy()
            }),
        ),
        (
            "proof.setGrammarConfig",
            json!({
                "languageTool": {
                    "enabled": true,
                    "endpoint": "http://169.254.169.254/v2/check",
                    "allowRemote": false
                }
            }),
        ),
        (
            "proof.setGrammarConfig",
            json!({
                "languageTool": {
                    "enabled": true,
                    "endpoint": "file:///etc/passwd",
                    "allowRemote": true
                }
            }),
        ),
        (
            "proof.setGrammarConfig",
            json!({
                "languageTool": {
                    "enabled": true,
                    "endpoint": "http://0.0.0.0:8081/v2/check",
                    "allowRemote": true
                }
            }),
        ),
        ("proof.setHyphenation", json!({ "minWordLength": 99 })),
        (
            "proof.replaceWithSynonym",
            json!({ "synonym": "glad", "start": 5, "end": 2 }),
        ),
    ];
    let sym_aff = work_dir.join("sym_evil.aff");
    if create_file_symlink_if_supported(&outside_dir.join("evil.aff"), &sym_aff) {
        hostile_cases.push((
            "proof.installDictionary",
            json!({
                "language": "sv-SE",
                "affPath": sym_aff.to_string_lossy(),
                "dicPath": work_dir.join("sv-SE.dic").to_string_lossy()
            }),
        ));
    }
    let error_codes: Vec<ControlErrorCode> = hostile_cases
        .into_iter()
        .map(|(cmd, params)| exec_api_err_code(client, cmd, params))
        .collect();

    M19ParityTrace {
        outcomes,
        typed_dicts_len,
        typed_hyph_enabled,
        typed_synonym_found,
        text_snapshot,
        error_codes,
    }
}

#[test]
fn m19_commands_headless_vs_live_parity_and_sandbox_ssrf_rejection() {
    use std::io::{Read, Write};
    use std::net::TcpListener;

    let temp = TempDirGuard::new("m19_api_parity");
    let headless_work = temp.path().join("headless_work");
    let live_work = temp.path().join("live_work");
    let outside_dir = temp.path().join("outside");
    let profile_dir = temp.path().join("profile");
    for dir in [&headless_work, &live_work, &outside_dir, &profile_dir] {
        std::fs::create_dir_all(dir).expect("create dir");
    }
    std::fs::write(outside_dir.join("evil.aff"), "SET UTF-8\n").expect("write evil aff");
    std::fs::write(outside_dir.join("evil.dic"), "1\nevil\n").expect("write evil dic");

    let listener = TcpListener::bind("127.0.0.1:0").expect("bind mock LT");
    let lt_port = listener.local_addr().unwrap().port();
    let lt_handle = std::thread::spawn(move || {
        for _ in 0..2 {
            if let Ok((mut stream, _)) = listener.accept() {
                let mut buf = [0u8; 4096];
                let _ = stream.read(&mut buf);
                let body = r#"{"matches":[{"message":"Parity LT","offset":0,"length":3,"replacements":[{"value":"The"}],"rule":{"id":"LT_PARITY","issueType":"grammar"}}]}"#;
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                let _ = stream.write_all(resp.as_bytes());
            }
        }
    });

    let mut headless = DocxClient::new_blank(ApiConfig {
        sandbox: PathSandbox::confined(vec![headless_work.clone()], vec![headless_work.clone()]),
        ..ApiConfig::default()
    })
    .expect("headless");
    let live_session = EditorSession::new_blank(SessionConfig {
        sandbox: PathSandbox::confined(vec![live_work.clone()], vec![live_work.clone()]),
        ..SessionConfig::default()
    })
    .expect("live session");
    let (_pump, port) = LivePump::start(&profile_dir, "m19-win", live_session);
    let mut live = DocxClient::connect(ConnectOptions {
        host: "127.0.0.1".to_owned(),
        port,
        profile_dir: Some(profile_dir),
        instance_id: Some("m19-win".to_owned()),
        ..ConnectOptions::default()
    })
    .expect("live connect");

    let headless_trace = run_m19_client_trace(&mut headless, &headless_work, &outside_dir, lt_port);
    let live_trace = run_m19_client_trace(&mut live, &live_work, &outside_dir, lt_port);
    let _ = lt_handle.join();

    assert_eq!(headless_trace, live_trace);
    assert_eq!(headless_trace.typed_dicts_len, 26);
    assert!(headless_trace.typed_hyph_enabled);
    assert!(headless_trace.typed_synonym_found);
    assert!(
        headless_trace.error_codes.len() >= 9
            && headless_trace.error_codes[..7]
                .iter()
                .all(|&c| c == ControlErrorCode::Rejected)
            && headless_trace.error_codes[7] == ControlErrorCode::BadRequest
            && headless_trace.error_codes[8] == ControlErrorCode::BadRequest
    );
}

#[derive(Debug, PartialEq)]
struct M20ParityTrace {
    merge_conflicts: usize,
    audit_before_findings: bool,
    audit_after_findings: bool,
    redaction_marks_len: usize,
    redacted_pdf_nonempty: bool,
    loss_formats: Vec<(FormatId, bool)>,
    printer_names: Vec<String>,
    print_plan_valid: bool,
    error_codes: Vec<ControlErrorCode>,
}

fn seed_m20_merge_docs(dir: &Path) -> (PathBuf, PathBuf, PathBuf) {
    let base = dir.join("base.docx");
    let ours = dir.join("ours.docx");
    let theirs = dir.join("theirs.docx");
    let write_doc = |path: &Path, lines: &[&str]| {
        let mut c = DocxClient::new_blank(ApiConfig {
            sandbox: PathSandbox::confined(vec![dir.to_path_buf()], vec![dir.to_path_buf()]),
            ..ApiConfig::default()
        })
        .expect("blank");
        for (idx, line) in lines.iter().enumerate() {
            if idx > 0 {
                c.split_paragraph().expect("split");
            }
            c.insert_text(line).expect("insert");
        }
        c.save_as(path).expect("save");
    };
    write_doc(&base, &["Alpha", "Beta", "Gamma"]);
    write_doc(&ours, &["Alpha Ours", "Beta", "Gamma"]);
    write_doc(&theirs, &["Alpha", "Beta", "Gamma Theirs"]);
    (base, ours, theirs)
}

fn run_m20_client_trace(
    client: &mut DocxClient,
    work_dir: &Path,
    outside_dir: &Path,
) -> M20ParityTrace {
    let (base, ours, theirs) = seed_m20_merge_docs(work_dir);
    let merged_out = work_dir.join("merged.docx");

    let merge_res = client
        .merge_documents(&MergeDocumentsParams {
            base_path: base.clone(),
            ours_path: ours.clone(),
            theirs_path: theirs.clone(),
            output_path: Some(merged_out.clone()),
            conflict_policy: MergeConflictPolicy::KeepBothAsTracked,
            ours_author: Some("Alice".to_owned()),
            theirs_author: Some("Bob".to_owned()),
            compare_formatting: true,
            compare_tables: true,
            compare_headers_footers: true,
            compare_notes: true,
            merge_comments: true,
            return_base64: Some(false),
            activate_preview: false,
        })
        .expect("merge_documents");
    assert!(merged_out.exists());

    client
        .insert_text("Public parity text. SecretToken999.")
        .expect("insert");
    let audit_before = client.audit_privacy_metadata().expect("audit before");
    let _ = client
        .strip_privacy_metadata(&PrivacyScrubOptions::all())
        .expect("strip metadata");
    let audit_after = client.audit_privacy_metadata().expect("audit after");

    let marks = client
        .find_and_mark_redactions("SecretToken999", true, true, RedactionStyle::Black)
        .expect("find_and_mark_redactions");
    let listed = client.list_redactions().expect("list_redactions");
    assert_eq!(listed.len(), marks.len());
    let redacted_pdf = work_dir.join("redacted.pdf");
    let pdf_out = client
        .export_redacted_pdf(
            &redacted_pdf,
            &RedactionPdfOptions {
                dpi: 150,
                style: RedactionStyle::Black,
                strip_all_metadata: true,
            },
        )
        .expect("export_redacted_pdf");
    let redacted_pdf_nonempty = pdf_out.data["bytes"].as_u64().unwrap_or(0) > 100;
    if let Some(first) = listed.first() {
        let _ = client.remove_redaction(first.id).expect("remove_redaction");
    }
    let rect_mark = client
        .add_redaction_rect(
            RedactionPageRect {
                page_index: 0,
                x_pt: 72.0,
                y_pt: 72.0,
                width_pt: 120.0,
                height_pt: 18.0,
            },
            RedactionStyle::White,
            Some("PARITY_RECT"),
        )
        .expect("add_redaction_rect");
    assert_eq!(rect_mark.label.as_deref(), Some("PARITY_RECT"));
    let _ = client
        .find_and_mark_redactions("SecretToken999", true, true, RedactionStyle::Black)
        .expect("re-mark SecretToken999");
    let applied_res: ApplyRedactionsResult = client
        .apply_redactions_to_document(Some("[STRIPPED]"))
        .expect("apply_redactions_to_document");
    assert_eq!(applied_res.applied_count, 1);
    assert_eq!(applied_res.skipped_rects, 1);
    let cleared_count = client.clear_redactions().expect("clear_redactions");
    assert!(cleared_count >= 1);
    assert!(
        client
            .list_redactions()
            .expect("list after clear")
            .is_empty()
    );

    let mut loss_formats = Vec::new();
    for fmt in [
        ConvertFormat::Rtf,
        ConvertFormat::PlainText,
        ConvertFormat::Html,
        ConvertFormat::Epub,
        ConvertFormat::Odt,
        ConvertFormat::Docx,
    ] {
        let rep = client
            .inspect_export_loss(fmt)
            .expect("inspect_export_loss");
        loss_formats.push((rep.format.clone(), rep.has_loss()));
    }

    let printers_typed: Vec<PrinterInfo> = client.list_printers(false).expect("list_printers");
    let printer_names: Vec<String> = printers_typed.into_iter().map(|p| p.name).collect();
    assert!(
        !printer_names.is_empty() && printer_names.iter().all(|n| !n.trim().is_empty()),
        "list_printers must return non-empty printer names: {printer_names:?}",
    );
    let plan: PrintJobPlanResult = client
        .plan_print_job(&PrintJobPlanParams {
            printer_name: Some("System Default".to_owned()),
            tray: Some("Auto".to_owned()),
            duplex: Some("longEdge".to_owned()),
            color_mode: Some("grayscale".to_owned()),
            comments_mode: Some("endOfDocument".to_owned()),
            copies: Some(1),
            ..PrintJobPlanParams::default()
        })
        .expect("plan_print_job");
    let print_plan_valid = plan.valid;

    let mut error_codes = Vec::new();
    // 1. Sandbox escape on merge_documents
    let merge_escape = client
        .merge_documents(&MergeDocumentsParams {
            base_path: outside_dir.join("escape.docx"),
            ours_path: ours,
            theirs_path: theirs,
            output_path: None,
            conflict_policy: MergeConflictPolicy::KeepBothAsTracked,
            ours_author: None,
            theirs_author: None,
            compare_formatting: true,
            compare_tables: true,
            compare_headers_footers: true,
            compare_notes: true,
            merge_comments: true,
            return_base64: Some(false),
            activate_preview: false,
        })
        .expect_err("outside merge must fail");
    error_codes.push(match merge_escape {
        ApiError::Command(err) => err.control_error_code(),
        other => panic!("unexpected merge error: {other:?}"),
    });
    // 2. Sandbox escape on export_redacted_pdf
    let pdf_escape = client
        .export_redacted_pdf(
            &outside_dir.join("leak.pdf"),
            &RedactionPdfOptions::default(),
        )
        .expect_err("outside redacted pdf must fail");
    error_codes.push(match pdf_escape {
        ApiError::Command(err) => err.control_error_code(),
        other => panic!("unexpected pdf error: {other:?}"),
    });
    // 3. Adversarial printer name on print.planJob
    error_codes.push(exec_api_err_code(
        client,
        "print.planJob",
        json!({ "printerName": "-o evil;rm" }),
    ));
    // 4. Out-of-range DPI on redact.exportFlattenedPdf
    error_codes.push(exec_api_err_code(
        client,
        "redact.exportFlattenedPdf",
        json!({ "outputPath": work_dir.join("bad_dpi.pdf").to_string_lossy(), "dpi": 999 }),
    ));

    M20ParityTrace {
        merge_conflicts: merge_res.conflict_count,
        audit_before_findings: audit_before.has_findings(),
        audit_after_findings: audit_after.has_findings(),
        redaction_marks_len: listed.len(),
        redacted_pdf_nonempty,
        loss_formats,
        printer_names,
        print_plan_valid,
        error_codes,
    }
}

#[test]
fn m20_commands_headless_vs_live_parity_and_convert_bytes_all_formats() {
    let temp = TempDirGuard::new("m20_api_parity");
    let headless_work = temp.path().join("headless_work");
    let live_work = temp.path().join("live_work");
    let outside_dir = temp.path().join("outside");
    let profile_dir = temp.path().join("profile");
    for dir in [&headless_work, &live_work, &outside_dir, &profile_dir] {
        std::fs::create_dir_all(dir).expect("create dir");
    }
    let blank = OoxmlPackage::new_blank().to_bytes().expect("blank bytes");
    std::fs::write(outside_dir.join("escape.docx"), &blank).expect("write outside");

    let mut headless = DocxClient::new_blank(ApiConfig {
        sandbox: PathSandbox::confined(vec![headless_work.clone()], vec![headless_work.clone()]),
        ..ApiConfig::default()
    })
    .expect("headless");
    let live_session = EditorSession::new_blank(SessionConfig {
        sandbox: PathSandbox::confined(vec![live_work.clone()], vec![live_work.clone()]),
        ..SessionConfig::default()
    })
    .expect("live session");
    let (_pump, port) = LivePump::start(&profile_dir, "m20-win", live_session);
    let mut live = DocxClient::connect(ConnectOptions {
        host: "127.0.0.1".to_owned(),
        port,
        profile_dir: Some(profile_dir),
        instance_id: Some("m20-win".to_owned()),
        ..ConnectOptions::default()
    })
    .expect("live connect");

    let h_trace = run_m20_client_trace(&mut headless, &headless_work, &outside_dir);
    let l_trace = run_m20_client_trace(&mut live, &live_work, &outside_dir);
    assert_eq!(h_trace, l_trace);
    assert_eq!(h_trace.merge_conflicts, 0);
    assert!(!h_trace.audit_after_findings);
    assert!(h_trace.redaction_marks_len >= 1);
    assert!(h_trace.redacted_pdf_nonempty);
    assert!(h_trace.print_plan_valid);
    assert_eq!(h_trace.error_codes[0], ControlErrorCode::Rejected);
    assert_eq!(h_trace.error_codes[1], ControlErrorCode::Rejected);

    // Verify convert_bytes across all M20 formats + DOCX/ODT/PDF
    let src_path = headless_work.join("src_convert.docx");
    let mut src = DocxClient::new_blank(ApiConfig {
        sandbox: PathSandbox::confined(vec![headless_work.clone()], vec![headless_work.clone()]),
        ..ApiConfig::default()
    })
    .expect("src");
    src.insert_text("M20 API convert parity line.")
        .expect("insert");
    src.save_as(&src_path).expect("save src");
    let src_bytes = std::fs::read(&src_path).expect("read src");
    let conv_opts = ConvertOptions {
        bundled_fonts_only: true,
        ..ConvertOptions::default()
    };
    for out_fmt in [
        ConvertFormat::Odt,
        ConvertFormat::Rtf,
        ConvertFormat::PlainText,
        ConvertFormat::Html,
        ConvertFormat::Epub,
        ConvertFormat::Pdf,
    ] {
        let (exported, report) =
            convert_bytes(ConvertFormat::Docx, &src_bytes, out_fmt, &conv_opts)
                .expect("convert docx -> out_fmt");
        assert!(!exported.is_empty());
        assert_eq!(report.output_format, out_fmt);
        let (round_docx, _) = convert_bytes(out_fmt, &exported, ConvertFormat::Docx, &conv_opts)
            .expect("convert out_fmt -> docx");
        let (pkg, _) =
            OoxmlPackage::from_bytes(&round_docx, &ResourceLimits::DEFAULT).expect("open round");
        validate_package_invariants(&pkg).expect("valid roundtrip docx invariants");
        let round_text = rocx_store::serialize_ooxml_part(pkg.main_part())
            .map(|b| String::from_utf8_lossy(&b).into_owned())
            .expect("serialize main part");
        assert!(
            round_text.contains("M20 API convert parity line."),
            "round-tripped {out_fmt:?} -> docx lost source text: {round_text}"
        );
    }
}
