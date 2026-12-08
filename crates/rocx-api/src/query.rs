//! Typed document query, selection inspection, search, and word-count facades for [`crate::DocxClient`].

use serde::Serialize;
use serde_json::{Value, json};

use crate::client::DocxClient;
use crate::error::ApiError;
use crate::types::{
    DocumentSummary, DocumentText, FindParams, FindResult, OutlineResult, ParagraphPage,
    ParagraphQueryOptions, SelectionInfo, SetSelectionParams, TablePage, TableQueryOptions,
    TextQueryOptions, WordCountStats,
};

impl DocxClient {
    /// Returns projected plain text across visible paragraphs in the target story (`doc.getText`).
    pub fn get_text(&mut self, options: TextQueryOptions) -> Result<DocumentText, ApiError> {
        let params = serialize_params(&options)?;
        self.execute_typed("doc.getText", params)
    }

    /// Returns a paginated slice of paragraphs in the target story (`doc.getParagraphs`).
    pub fn get_paragraphs(
        &mut self,
        options: ParagraphQueryOptions,
    ) -> Result<ParagraphPage, ApiError> {
        let params = serialize_params(&options)?;
        self.execute_typed("doc.getParagraphs", params)
    }

    /// Returns a paginated slice of body tables and projected cell text (`doc.getTables`).
    pub fn get_tables(&mut self, options: TableQueryOptions) -> Result<TablePage, ApiError> {
        let params = serialize_params(&options)?;
        self.execute_typed("doc.getTables", params)
    }

    /// Returns bounded heading outline entries for the main document body (`doc.getOutline`).
    pub fn get_outline(&mut self, max_entries: Option<usize>) -> Result<OutlineResult, ApiError> {
        let params = match max_entries {
            Some(max) => json!({ "maxEntries": max }),
            None => json!({}),
        };
        self.execute_typed("doc.getOutline", params)
    }

    /// Returns the active selection coordinates and bounded selected text (`doc.getSelection`).
    pub fn get_selection(&mut self) -> Result<SelectionInfo, ApiError> {
        self.execute_typed("doc.getSelection", json!({}))
    }

    /// Moves the selection to `target` with server-side non-surrogate UTF-16 boundary clamping
    /// (`doc.setSelection`).
    pub fn set_selection(&mut self, target: SetSelectionParams) -> Result<SelectionInfo, ApiError> {
        let params = serialize_params(&target)?;
        self.execute_typed("doc.setSelection", params)
    }

    /// Computes visible document and selection word, character, and paragraph counts
    /// (`doc.wordCount`).
    pub fn word_count(&mut self) -> Result<WordCountStats, ApiError> {
        self.execute_typed("doc.wordCount", json!({}))
    }

    /// Searches the active story for bounded matches and optionally selects the next hit
    /// (`doc.find`).
    pub fn find(&mut self, params: FindParams) -> Result<FindResult, ApiError> {
        let json_params = serialize_params(&params)?;
        self.execute_typed("doc.find", json_params)
    }

    /// Captures a bounded structural, lifecycle, count, and outline summary of the document.
    pub fn document_summary(&mut self) -> Result<DocumentSummary, ApiError> {
        let snap = self.snapshot()?;
        let word_count = self.word_count()?;
        let paragraphs = self.get_paragraphs(ParagraphQueryOptions {
            story: None,
            offset: Some(0),
            limit: Some(0),
            include_runs: false,
        })?;
        let tables = self.get_tables(TableQueryOptions {
            offset: Some(0),
            limit: Some(0),
            max_cells_per_table: Some(0),
        })?;
        let outline = self.get_outline(None)?;
        Ok(DocumentSummary {
            document_id: snap.document_id,
            revision: snap.revision,
            dirty: snap.dirty,
            requires_save_as: snap.requires_save_as,
            source_path: snap.source_path,
            opened_format_id: snap.opened_format_id,
            lossy_source: snap.lossy_source,
            track_revisions: snap.track_revisions,
            markup_mode: snap.markup_mode,
            page_count: snap.page_count,
            paragraph_count: paragraphs.total_paragraphs,
            table_count: tables.total_tables,
            word_count,
            outline,
            can_undo: snap.can_undo,
            can_redo: snap.can_redo,
        })
    }
}

fn serialize_params<T: Serialize>(value: &T) -> Result<Value, ApiError> {
    serde_json::to_value(value).map_err(|err| {
        ApiError::InvalidArgument(format!("failed to serialize query parameters: {err}"))
    })
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
    use std::time::Duration;

    use rocx_commands::{
        CommandError, ControlServer, ControlServerConfig, EditorSession, HostInbox,
        QueuedDocumentHost, SessionConfig,
    };
    use rocx_contracts::MarkupViewMode;
    use rocx_store::{embedded_default_normal_dotx, new_document_from_template};
    use serde_json::json;

    use crate::{
        ApiConfig, ApiError, ConnectOptions, DocxClient, FindParams, ParagraphQueryOptions,
        SetSelectionParams, TableQueryOptions, TextQueryOptions,
    };

    static TEMP_SEQ: AtomicU64 = AtomicU64::new(1);

    struct TempDirGuard(PathBuf);

    impl TempDirGuard {
        fn new(prefix: &str) -> Self {
            let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
            let dir = std::env::temp_dir().join(format!(
                "rust_docx_api_query_{prefix}_{}_{}",
                std::process::id(),
                seq
            ));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).expect("create temp dir");
            Self(dir)
        }

        fn path(&self) -> &std::path::Path {
            &self.0
        }
    }

    impl Drop for TempDirGuard {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn spawn_normal_pump(mut inbox: HostInbox) -> (Arc<AtomicBool>, std::thread::JoinHandle<()>) {
        let running = Arc::new(AtomicBool::new(true));
        let flag = Arc::clone(&running);
        let handle = std::thread::spawn(move || {
            let tpl = embedded_default_normal_dotx();
            let pkg = new_document_from_template(&tpl, None, true).expect("doc from Normal.dotx");
            let mut session =
                EditorSession::from_package(pkg, None, SessionConfig::default()).expect("session");
            while flag.load(Ordering::Acquire) {
                if inbox.drain_on_main_thread(&mut session) == 0 {
                    std::thread::sleep(Duration::from_millis(2));
                }
            }
        });
        (running, handle)
    }

    fn populate_and_assert_queries(client: &mut DocxClient) {
        seed_sample_document(client);
        verify_selection_and_text_queries(client);
        let p0_id_and_p1_id = verify_paragraphs_tables_and_outline(client);
        verify_word_count_cross_selection_find_and_summary(client, p0_id_and_p1_id);
    }

    fn seed_sample_document(client: &mut DocxClient) {
        client
            .execute_json("edit.insertText", json!({ "text": "Heading One" }))
            .expect("insert heading");
        client
            .execute_json("style.apply", json!({ "styleId": "Heading1" }))
            .expect("apply Heading1");
        client
            .execute_json("edit.splitParagraph", json!({}))
            .expect("split");
        client
            .execute_json("style.apply", json!({ "styleId": "Normal" }))
            .expect("apply Normal");
        client
            .execute_json(
                "edit.insertText",
                json!({ "text": "A😀B target word target" }),
            )
            .expect("insert body");
        client
            .execute_json("edit.selectAll", json!({}))
            .expect("selectAll");
        client
            .execute_json("text.bold", json!({ "value": true }))
            .expect("bold");
        client
            .set_selection(SetSelectionParams::at_paragraph(1, 25))
            .expect("move caret to end");
        client
            .execute_json("table.insert", json!({ "rows": 2, "cols": 2 }))
            .expect("insert table");
        client
            .execute_json("edit.insertText", json!({ "text": "Cell00" }))
            .expect("fill cell");
    }

    fn verify_selection_and_text_queries(client: &mut DocxClient) {
        // Surrogate-pair clamping on "A😀B target word target": odd offset 2 -> 1.
        let set_sel = client
            .set_selection(SetSelectionParams::range_in_paragraph(1, 2, 4))
            .expect("set_selection surrogate");
        assert!(!set_sel.is_collapsed);
        assert_eq!(set_sel.anchor_paragraph_index, Some(1));
        assert_eq!(set_sel.anchor_offset, 1);
        assert_eq!(set_sel.focus_offset, 4);

        let got_sel = client.get_selection().expect("get_selection");
        assert_eq!(got_sel.selected_text, "😀B");
        assert!(!got_sel.text_truncated);

        // Text query full and capped.
        let full_text = client
            .get_text(TextQueryOptions::default())
            .expect("get_text full");
        assert!(full_text.text.contains("Heading One"));
        assert!(full_text.text.contains("A😀B target word target"));
        assert!(!full_text.truncated);
        assert_eq!(full_text.markup_mode, MarkupViewMode::NoMarkup);

        let capped_text = client
            .get_text(TextQueryOptions {
                story: None,
                max_chars: Some(7),
            })
            .expect("get_text capped");
        assert_eq!(capped_text.text, "Heading");
        assert_eq!(capped_text.returned_chars, 7);
        assert!(capped_text.truncated);
    }

    fn verify_paragraphs_tables_and_outline(
        client: &mut DocxClient,
    ) -> (rocx_contracts::NodeId, rocx_contracts::NodeId) {
        let p0 = client
            .get_paragraphs(ParagraphQueryOptions {
                story: None,
                offset: Some(0),
                limit: Some(2),
                include_runs: true,
            })
            .expect("get_paragraphs page 0");
        assert!(p0.truncated);
        assert_eq!(p0.paragraphs.len(), 2);
        assert!(p0.paragraphs[0].visible);
        assert_eq!(p0.paragraphs[0].style_id.as_deref(), Some("Heading1"));
        assert_eq!(p0.paragraphs[0].heading_level, Some(1));
        let runs1 = p0.paragraphs[1].runs.as_ref().expect("runs included");
        assert!(!runs1.is_empty());
        assert!(runs1[0].bold);

        let p_tail = client
            .get_paragraphs(ParagraphQueryOptions {
                story: None,
                offset: Some(2),
                limit: Some(10),
                include_runs: false,
            })
            .expect("get_paragraphs tail");
        assert!(!p_tail.truncated);
        assert!(p_tail.paragraphs[0].runs.is_none());

        let tables = client
            .get_tables(TableQueryOptions {
                offset: Some(0),
                limit: Some(10),
                max_cells_per_table: Some(2),
            })
            .expect("get_tables");
        assert_eq!(tables.total_tables, 1);
        assert_eq!(tables.tables[0].row_count, 2);
        assert_eq!(tables.tables[0].col_count, 2);
        assert!(tables.tables[0].cells_truncated);
        assert_eq!(tables.tables[0].rows[0][0].text, "Cell00");

        let outline = client.get_outline(None).expect("get_outline");
        assert_eq!(outline.total_entries, 1);
        assert!(!outline.truncated);
        assert_eq!(outline.entries[0].level, 1);
        assert_eq!(outline.entries[0].text, "Heading One");

        let outline_capped = client.get_outline(Some(0)).expect("get_outline capped");
        assert!(outline_capped.truncated);
        assert!(outline_capped.entries.is_empty());

        (p0.paragraphs[0].node_id, p0.paragraphs[1].node_id)
    }

    fn verify_word_count_cross_selection_find_and_summary(
        client: &mut DocxClient,
        (p0_id, p1_id): (rocx_contracts::NodeId, rocx_contracts::NodeId),
    ) {
        let counts = client.word_count().expect("word_count");
        assert!(counts.words >= 6);
        assert!(counts.has_selection);
        assert!(counts.selection_chars_with_spaces >= 2);

        let bad_sel = client
            .set_selection(SetSelectionParams {
                paragraph_index: Some(0),
                node_id: Some(p0_id),
                ..SetSelectionParams::default()
            })
            .expect_err("mutually exclusive paragraph_index and node_id must fail");
        assert!(matches!(
            bad_sel,
            ApiError::Command(CommandError::BadRequest(_))
        ));

        let cross_para = client
            .set_selection(SetSelectionParams {
                node_id: Some(p0_id),
                anchor_offset: Some(8),
                focus_node_id: Some(p1_id),
                focus_offset: Some(4),
                ..SetSelectionParams::default()
            })
            .expect("nodeId cross-para selection");
        assert_eq!(cross_para.anchor_paragraph_id, p0_id);
        assert_eq!(cross_para.focus_paragraph_id, p1_id);
        let cross_sel = client.get_selection().expect("get cross selection");
        assert_eq!(cross_sel.selected_text, "One\nA😀B");

        let found = client.find(FindParams::new("target")).expect("find target");
        assert_eq!(found.total_matches, 2);
        assert!(!found.truncated);
        assert!(found.current_match.is_some());

        let summary = client.document_summary().expect("document_summary");
        assert_eq!(summary.table_count, 1);
        assert_eq!(summary.outline.total_entries, 1);
        assert_eq!(summary.markup_mode, MarkupViewMode::NoMarkup);
        assert_eq!(summary.word_count.words, counts.words);
    }

    #[test]
    fn typed_queries_cover_text_paragraphs_tables_outline_word_count_and_surrogate_selection() {
        let mut headless =
            DocxClient::open_from_template(None, ApiConfig::default()).expect("headless normal");
        populate_and_assert_queries(&mut headless);

        let temp = TempDirGuard::new("parity");
        let profile_dir = temp.path().join("profile");
        std::fs::create_dir_all(&profile_dir).expect("profile dir");
        let (host_client, inbox) = QueuedDocumentHost::pair(32);
        let (running, pump) = spawn_normal_pump(inbox);
        let mut server = ControlServer::start_with_client(
            ControlServerConfig {
                bind_host: "127.0.0.1".to_owned(),
                bind_port: 0,
                profile_dir: profile_dir.clone(),
                instance_id: "query-test".to_owned(),
                ..ControlServerConfig::default()
            },
            host_client,
        )
        .expect("control server");
        let mut live = DocxClient::connect(ConnectOptions {
            port: server.local_addr().port(),
            profile_dir: Some(profile_dir),
            instance_id: Some("query-test".to_owned()),
            ..ConnectOptions::default()
        })
        .expect("connect live");

        populate_and_assert_queries(&mut live);

        let headless_text = headless
            .get_text(TextQueryOptions::default())
            .expect("headless text");
        let live_text = live
            .get_text(TextQueryOptions::default())
            .expect("live text");
        assert_eq!(headless_text, live_text);

        let headless_summary = headless.document_summary().expect("headless summary");
        let live_summary = live.document_summary().expect("live summary");
        assert_eq!(headless_summary.word_count, live_summary.word_count);
        assert_eq!(
            headless_summary.paragraph_count,
            live_summary.paragraph_count
        );
        assert_eq!(headless_summary.table_count, live_summary.table_count);
        assert_eq!(headless_summary.outline, live_summary.outline);

        drop(live);
        running.store(false, Ordering::Release);
        server.stop();
        pump.join().expect("join pump");
    }

    #[test]
    fn get_paragraphs_and_text_respect_visible_flag_across_markup_modes() {
        use rocx_contracts::ResourceLimits;
        use rocx_store::{
            CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS,
            CONTENT_TYPE_STYLES, OPC_CONTENT_TYPES_NS, OPC_RELS_NS, OoxmlPackage,
            REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_SETTINGS, REL_TYPE_STYLES, WML_NS,
            write_zip_deterministic,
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
        let doc_xml = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body>
              <w:p><w:r><w:t>Visible</w:t></w:r></w:p>
              <w:del w:id="1" w:author="Bob"><w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:delText>DeletedHeading</w:delText></w:r></w:p></w:del>
            </w:body></w:document>"#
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
        ])
        .expect("zip bytes");
        let (pkg, _) = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).expect("pkg");
        let mut client =
            DocxClient::from_package(pkg, None, ApiConfig::default()).expect("from_package");

        let no_markup_paras = client
            .get_paragraphs(ParagraphQueryOptions {
                include_runs: true,
                ..ParagraphQueryOptions::default()
            })
            .expect("noMarkup paragraphs");
        assert_eq!(no_markup_paras.paragraphs.len(), 2);
        assert!(no_markup_paras.paragraphs[0].visible);
        assert!(!no_markup_paras.paragraphs[1].visible);
        assert_eq!(no_markup_paras.paragraphs[1].style_id, None);
        assert_eq!(no_markup_paras.paragraphs[1].heading_level, None);
        assert_eq!(no_markup_paras.paragraphs[1].list_num_id, None);
        assert_eq!(no_markup_paras.paragraphs[1].list_level, None);
        assert_eq!(no_markup_paras.paragraphs[1].text, "");

        client
            .execute_json("review.setMarkupMode", json!({ "mode": "allMarkup" }))
            .expect("allMarkup");
        let all_text = client
            .get_text(TextQueryOptions::default())
            .expect("allMarkup text");
        assert_eq!(all_text.markup_mode, MarkupViewMode::AllMarkup);
        assert_eq!(all_text.text, "Visible\nDeletedHeading");
        let all_paras = client
            .get_paragraphs(ParagraphQueryOptions::default())
            .expect("allMarkup paragraphs");
        assert!(all_paras.paragraphs[1].visible);
        assert_eq!(all_paras.paragraphs[1].heading_level, Some(1));
    }
}
