use rocx_contracts::ResourceLimits;
use rocx_store::{
    CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS, CONTENT_TYPE_STYLES,
    OPC_CONTENT_TYPES_NS, OPC_RELS_NS, OoxmlPackage, REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_SETTINGS,
    REL_TYPE_STYLES, WML_NS, write_zip_deterministic,
};

use super::{OutlineViewState, build_outline_rows, compute_utf16_text_diff, first_line_display};

fn make_pkg(body_xml: &str) -> OoxmlPackage {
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
                <w:style w:type="paragraph" w:styleId="Heading1"><w:name w:val="heading 1"/><w:pPr><w:outlineLvl w:val="0"/></w:pPr><w:rPr><w:b/><w:color w:val="2F5496"/><w:sz w:val="32"/></w:rPr></w:style>
                <w:style w:type="paragraph" w:styleId="Heading2"><w:name w:val="heading 2"/><w:pPr><w:outlineLvl w:val="1"/></w:pPr></w:style>
            </w:styles>"#
    );
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>{body_xml}<w:sectPr><w:pgSz w:w="12240" w:h="15840"/></w:sectPr></w:body></w:document>"#
    );
    let bytes = write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), doc.as_bytes()),
        ("word/styles.xml".to_owned(), styles.as_bytes()),
        ("word/settings.xml".to_owned(), settings.as_bytes()),
    ])
    .expect("zip");
    OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT)
        .expect("open")
        .0
}

#[test]
fn outline_helpers_handle_first_line_diff_nested_collapse_and_tables() {
    let (t1, trunc1) = first_line_display("Short", true);
    assert_eq!(t1, "Short");
    assert!(!trunc1);

    let long_line = "a".repeat(100);
    let (t2, trunc2) = first_line_display(&long_line, true);
    assert!(trunc2);
    assert!(t2.ends_with('…'));
    assert!(t2.chars().count() <= 81);

    let (start, end, ins) = compute_utf16_text_diff("Hello world", "Hello Rocx world");
    assert_eq!((start, end, ins), (6, 6, "Rocx ".to_owned()));

    let pkg = make_pkg(
        r#"
            <w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:t>H1</w:t></w:r></w:p>
            <w:tbl><w:tblGrid><w:gridCol w:w="2400"/></w:tblGrid><w:tr><w:tc><w:p><w:r><w:t>Cell</w:t></w:r></w:p></w:tc></w:tr></w:tbl>
            <w:p><w:pPr><w:pStyle w:val="Heading2"/></w:pPr><w:r><w:t>H2</w:t></w:r></w:p>
            "#,
    );
    let mut state = OutlineViewState::default();
    let rows = build_outline_rows(&pkg, &state);
    assert_eq!(rows.len(), 3);
    assert!(rows[1].is_table);
    assert!(rows[0].bold);
    assert_eq!(rows[0].color_hex.as_deref(), Some("2F5496"));
    assert!(!rows[2].has_children);

    state.toggle_collapsed(rows[0].node_id);
    let collapsed = build_outline_rows(&pkg, &state);
    assert_eq!(collapsed.len(), 1);
    assert!(collapsed[0].is_collapsed);
    state.set_show_level(Some(12));
    assert_eq!(state.show_level, Some(9));
    state.expand_heading(rows[0].node_id);
    assert!(state.collapsed_headings.is_empty());

    // Emoji / surrogate pair UTF-16 diff & multi-byte truncation.
    let (d_start, d_end, d_ins) = compute_utf16_text_diff("Hi 🎉!", "Hi 🚀!");
    assert_eq!((d_start, d_end, d_ins), (3, 5, "🚀".to_owned()));
    let utf8_long = "é".repeat(90);
    let (trunc_utf8, did_trunc) = first_line_display(&utf8_long, true);
    assert!(did_trunc);
    assert!(trunc_utf8.ends_with('…'));

    // SDT-wrapped heading and nested collapse behavior.
    let sdt_pkg = make_pkg(
        r#"
            <w:sdt><w:sdtPr><w:text/></w:sdtPr><w:sdtContent>
                <w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:t>SDT H1</w:t></w:r></w:p>
            </w:sdtContent></w:sdt>
            <w:p><w:pPr><w:pStyle w:val="Heading2"/></w:pPr><w:r><w:t>Nested H2</w:t></w:r></w:p>
            <w:p><w:r><w:t>Nested Body</w:t></w:r></w:p>
            "#,
    );
    let mut sdt_state = OutlineViewState::default();
    let sdt_rows = build_outline_rows(&sdt_pkg, &sdt_state);
    assert_eq!(sdt_rows.len(), 3);
    sdt_state.collapse_heading(sdt_rows[1].node_id);
    sdt_state.collapse_heading(sdt_rows[0].node_id);
    assert_eq!(build_outline_rows(&sdt_pkg, &sdt_state).len(), 1);
    sdt_state.expand_heading(sdt_rows[0].node_id);
    // Expanding H1 reveals H2 while keeping Nested Body collapsed under H2.
    let after_expand = build_outline_rows(&sdt_pkg, &sdt_state);
    assert_eq!(after_expand.len(), 2);
    assert_eq!(after_expand[1].text, "Nested H2");
    assert!(after_expand[1].is_collapsed);
    sdt_state.clear_collapsed();
    assert!(sdt_state.collapsed_headings.is_empty());
}

#[test]
fn outline_table_row_label_is_localized_and_selection_maps_enclosing_table() {
    use rocx_commands::{DocumentSelection, EditorSession, SessionConfig};
    use rocx_i18n::{Locale, catalog};
    use rocx_layout::CaretPosition;
    use rocx_store::{NodeKind, OoxmlNode, StoryScope};

    let pkg = make_pkg(
        r#"
            <w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:t>Intro</w:t></w:r></w:p>
            <w:tbl><w:tblGrid><w:gridCol w:w="2400"/><w:gridCol w:w="2400"/></w:tblGrid>
                <w:tr><w:tc><w:p><w:r><w:t>A1</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>B1</w:t></w:r></w:p></w:tc></w:tr>
                <w:tr><w:tc><w:p><w:r><w:t>A2</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>B2</w:t></w:r></w:p></w:tc></w:tr>
            </w:tbl>
            "#,
    );
    let state = OutlineViewState::default();

    for &locale in &Locale::ALL {
        let rows = super::build_outline_rows_localized(&pkg, &state, locale);
        let expected = catalog(locale)
            .format("outline.tableRow", &[("rows", "2"), ("cols", "2")])
            .expect("tableRow format");
        assert_eq!(rows[1].text, expected, "locale {locale:?}");
        assert_eq!(rows[1].full_text, expected, "locale {locale:?}");
    }

    let rows = build_outline_rows(&pkg, &state);
    let tbl_id = rows[1].node_id;
    let body = pkg.main_part().root.children[0].as_element().expect("body");
    let tbl = body.children[1].as_element().expect("tbl");
    let first_cell_para_id = tbl
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.kind == NodeKind::TableRow)
        .and_then(|tr| tr.children.iter().filter_map(OoxmlNode::as_element).next())
        .and_then(|tc| {
            tc.children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .find(|p| p.kind == NodeKind::Paragraph)
        })
        .expect("cell para")
        .id;

    let mut session =
        EditorSession::from_package(pkg, None, SessionConfig::default()).expect("session");
    let part_id = session.package().main_part_id().clone();
    session
        .set_selection(DocumentSelection::collapsed(
            StoryScope::Body,
            CaretPosition {
                part_id,
                paragraph_id: first_cell_para_id,
                utf16_offset: 0,
            },
        ))
        .expect("select cell para");

    assert_eq!(
        super::resolve_selected_outline_row_id(&session, &rows),
        Some(tbl_id)
    );

    // When the table is hidden under a collapsed parent heading, projection falls back cleanly.
    let mut collapsed_state = OutlineViewState::default();
    collapsed_state.collapse_heading(rows[0].node_id);
    let collapsed_rows = build_outline_rows(session.package(), &collapsed_state);
    assert_eq!(collapsed_rows.len(), 1);
    assert_eq!(
        super::resolve_selected_outline_row_id(&session, &collapsed_rows),
        Some(rows[0].node_id)
    );
}

#[test]
fn outline_view_projects_subdocument_cards_without_fs_io_and_localizes_across_14_locales() {
    use rocx_commands::{EditorSession, SessionConfig};
    use rocx_i18n::{Locale, catalog};
    use rocx_store::{LifecycleOp, TransactionOptions};

    let pkg = make_pkg(
        r#"<w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:t>Master Intro</w:t></w:r></w:p>"#,
    );
    let mut session =
        EditorSession::from_package(pkg, None, SessionConfig::default()).expect("session");
    session
        .apply_lifecycle_op(
            &LifecycleOp::InsertSubDocument {
                insert_after_block_id: None,
                target_path: "nonexistent/folder/ch1.docx".to_owned(),
            },
            TransactionOptions::interactive(),
        )
        .expect("insert subdoc without filesystem access");

    let state = OutlineViewState::default();
    let rows = build_outline_rows(session.package(), &state);
    assert_eq!(rows.len(), 2);
    assert_eq!(
        rows[1].subdoc_target.as_deref(),
        Some("nonexistent/folder/ch1.docx")
    );
    assert!(!rows[1].is_table);
    assert!(rows[1].subdoc_rel_id.is_some());

    for &locale in &Locale::ALL {
        let cat = catalog(locale);
        assert!(
            !cat.translate("outline.manageSubdocuments")
                .trim()
                .is_empty()
        );
        assert!(!cat.translate("outline.subdocumentBadge").trim().is_empty());
    }
}

#[test]
fn outline_view_collects_wrapped_mixed_and_bare_subdocs_and_computes_master_toolbar_caps() {
    use rocx_commands::{CommandRequest, DocumentSelection, EditorSession, SessionConfig};
    use rocx_contracts::CommandId;
    use rocx_layout::CaretPosition;
    use rocx_store::{REL_TYPE_SUBDOCUMENT, RELS_NS, StoryScope};
    use serde_json::json;

    let ct = format!(
        r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/></Types>"#
    );
    let root_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}">
                <Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/>
                <Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/>
                <Relationship Id="rId10" Type="{REL_TYPE_SUBDOCUMENT}" Target="ch1.docx" TargetMode="External"/>
                <Relationship Id="rId11" Type="{REL_TYPE_SUBDOCUMENT}" Target="ch2.docx" TargetMode="External"/>
                <Relationship Id="rId12" Type="{REL_TYPE_SUBDOCUMENT}" Target="ch3.docx" TargetMode="External"/>
            </Relationships>"#
    );
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}">
                <w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style>
                <w:style w:type="paragraph" w:styleId="Heading1"><w:name w:val="heading 1"/><w:pPr><w:outlineLvl w:val="0"/></w:pPr></w:style>
            </w:styles>"#
    );
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}"><w:body>
                <w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:t>Master Intro</w:t></w:r></w:p>
                <w:p><w:subDoc r:id="rId10"/></w:p>
                <w:p><w:r><w:t>Mixed Label</w:t></w:r><w:subDoc r:id="rId11"/></w:p>
                <w:subDoc r:id="rId12"/>
                <w:sectPr/>
            </w:body></w:document>"#
    );
    let bytes = write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), doc.as_bytes()),
        ("word/styles.xml".to_owned(), styles.as_bytes()),
        ("word/settings.xml".to_owned(), settings.as_bytes()),
    ])
    .unwrap();
    let pkg = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT)
        .unwrap()
        .0;

    let mut state = OutlineViewState::default();
    let rows = build_outline_rows(&pkg, &state);
    // Intro, wrapped ch1 (no empty para row), Mixed Label para + ch2 card, bare ch3 card = 5 rows.
    assert_eq!(rows.len(), 5);
    assert_eq!(rows[0].text, "Master Intro");
    assert_eq!(rows[1].subdoc_target.as_deref(), Some("ch1.docx"));
    assert_eq!(rows[2].text, "Mixed Label");
    assert_eq!(rows[3].subdoc_target.as_deref(), Some("ch2.docx"));
    assert_eq!(rows[4].subdoc_target.as_deref(), Some("ch3.docx"));

    // Multi-select with Ctrl and Shift.
    let ordered = vec!["rId10".to_owned(), "rId11".to_owned(), "rId12".to_owned()];
    state.toggle_master_document_tools();
    assert!(state.show_master_document_tools);
    state.select_subdoc("rId10", false, false, &ordered);
    state.select_subdoc("rId11", false, true, &ordered);
    assert_eq!(state.selected_subdoc_rel_ids.len(), 2);

    let mut session = EditorSession::from_package(pkg, None, SessionConfig::default()).unwrap();
    let caps =
        super::compute_outline_master_toolbar_caps(&session, &state, &rows, Some(rows[0].node_id));
    assert!(!caps.expanded);
    assert!(caps.can_expand_collapse);
    assert!(caps.can_create);
    assert_eq!(caps.create_start_block_id, Some(rows[0].node_id));
    assert!(caps.can_insert);
    assert_eq!(caps.insert_after_block_id, Some(rows[0].node_id));
    assert!(caps.can_merge);
    assert_eq!(caps.merge_rel_ids, vec!["rId10", "rId11"]);
    assert!(!caps.can_split);
    assert!(caps.can_toggle_lock);

    // Selecting non-adjacent subdocs (rId10 + rId12) disables Merge.
    state.select_subdoc("rId10", false, false, &ordered);
    state.select_subdoc("rId12", true, false, &ordered);
    let caps_non_adj =
        super::compute_outline_master_toolbar_caps(&session, &state, &rows, Some(rows[0].node_id));
    assert!(!caps_non_adj.can_merge);

    // Locking rId10 disables Unlink and Merge.
    session
        .execute_command(CommandRequest::new(
            CommandId::new("master.setSubDocumentLock").unwrap(),
            json!({ "relId": "rId10", "locked": true }),
        ))
        .unwrap();
    state.select_subdoc("rId10", false, false, &ordered);
    state.select_subdoc("rId11", false, true, &ordered);
    let caps_locked =
        super::compute_outline_master_toolbar_caps(&session, &state, &rows, Some(rows[1].node_id));
    assert!(caps_locked.active_locked);
    assert!(!caps_locked.can_unlink);
    assert!(!caps_locked.can_merge);

    // Enclosing <w:p> caret maps back to wrapped subdoc card in resolve_selected_outline_row_id.
    let body_paras = session.store().body().index().paragraphs().to_vec();
    let part_id = session.package().main_part_id().clone();
    session
        .set_selection(DocumentSelection::collapsed(
            StoryScope::Body,
            CaretPosition {
                part_id,
                paragraph_id: body_paras[1],
                utf16_offset: 0,
            },
        ))
        .unwrap();
    assert_eq!(
        super::resolve_selected_outline_row_id(&session, &rows),
        Some(rows[1].node_id)
    );
}

#[test]
fn outline_view_master_split_capability_checks_interior_unlocked_subdoc_blocks() {
    use rocx_commands::{CommandRequest, EditorSession, SessionConfig};
    use rocx_contracts::CommandId;
    use serde_json::json;

    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let dir =
        std::env::temp_dir().join(format!("rocx_outline_split_{}_{nanos}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let ch1 = dir.join("ch1.docx");
    let master = dir.join("book.docx");

    let mut ch_s = EditorSession::new_blank(SessionConfig::default()).unwrap();
    ch_s.execute_command(CommandRequest::new(
        CommandId::new("edit.insertText").unwrap(),
        json!({ "text": "Part 1" }),
    ))
    .unwrap();
    ch_s.execute_command(CommandRequest::new(
        CommandId::new("edit.splitParagraph").unwrap(),
        json!({}),
    ))
    .unwrap();
    ch_s.execute_command(CommandRequest::new(
        CommandId::new("edit.insertText").unwrap(),
        json!({ "text": "Part 2" }),
    ))
    .unwrap();
    std::fs::write(&ch1, ch_s.package().to_bytes().unwrap()).unwrap();

    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    session
        .execute_command(CommandRequest::new(
            CommandId::new("file.saveAs").unwrap(),
            json!({ "path": master.to_string_lossy() }),
        ))
        .unwrap();
    session
        .execute_command(CommandRequest::new(
            CommandId::new("master.insertSubDocument").unwrap(),
            json!({ "targetPath": "ch1.docx" }),
        ))
        .unwrap();
    session
        .execute_command(CommandRequest::new(
            CommandId::new("master.expandSubDocuments").unwrap(),
            json!({}),
        ))
        .unwrap();

    let state = OutlineViewState::default();
    let rows = build_outline_rows(session.package(), &state);
    let entry = &session.master_expansion_state().entries[0];
    let first_block = entry.owned_block_ids[0];
    let second_block = entry.owned_block_ids[1];

    let caps_first =
        super::compute_outline_master_toolbar_caps(&session, &state, &rows, Some(first_block));
    assert!(caps_first.expanded);
    assert!(!caps_first.can_split);
    assert!(!caps_first.can_create);

    let caps_second =
        super::compute_outline_master_toolbar_caps(&session, &state, &rows, Some(second_block));
    assert!(caps_second.can_split);
    assert_eq!(caps_second.split_node_id, Some(second_block));

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn outline_row_font_size_respects_formatting_fallbacks_and_bounds() {
    use rocx_contracts::NodeId;

    use super::OutlineRow;
    use super::outline_toolbar::row_font_size_px;

    let make_row = |level: Option<u8>, font_size_half_pt: Option<u32>| OutlineRow {
        node_id: NodeId(1),
        body_child_index: 0,
        level,
        text: "Typography and Paragraph Formatting".to_owned(),
        full_text: "Typography and Paragraph Formatting".to_owned(),
        style_id: None,
        has_children: false,
        is_collapsed: false,
        is_truncated: false,
        is_table: false,
        subdoc_target: None,
        subdoc_rel_id: None,
        bold: false,
        italic: false,
        font_size_half_pt,
        color_hex: None,
    };

    // Unformatted mode uses uniform 13.5px regardless of heading level or font size.
    assert_eq!(row_font_size_px(&make_row(Some(1), Some(36)), false), 13.5);
    assert_eq!(row_font_size_px(&make_row(None, Some(72)), false), 13.5);

    // Fallback heading sizes when font_size_half_pt is absent.
    let fallback_cases = [
        (Some(1), 19.0),
        (Some(2), 16.0),
        (Some(3), 14.5),
        (Some(4), 13.5),
        (Some(5), 13.5),
        (Some(6), 13.5),
        (Some(7), 13.5),
        (Some(8), 13.5),
        (Some(9), 13.5),
        (None, 13.0),
    ];
    for (level, expected_px) in fallback_cases {
        assert_eq!(row_font_size_px(&make_row(level, None), true), expected_px);
    }

    // Explicit font_size_half_pt clamping boundaries (including 18pt / 36 half-pt H1).
    let explicit_cases = [
        (Some(12), 11.0),
        (Some(22), 11.0),
        (Some(28), 14.0),
        (Some(36), 18.0),
        (Some(72), 26.0),
        (Some(144), 26.0),
    ];
    for (half_pt, expected_px) in explicit_cases {
        assert_eq!(
            row_font_size_px(&make_row(Some(1), half_pt), true),
            expected_px
        );
    }
}

#[test]
fn outline_row_line_height_prevents_vertical_clipping() {
    use super::outline_toolbar::{OUTLINE_ROW_LINE_HEIGHT_RATIO, row_line_height_px};

    // Degenerate inputs clamp safely to positive finite values.
    for invalid in [0.0, -4.0] {
        let lh = row_line_height_px(invalid);
        assert!(lh.is_finite() && lh >= 2.0, "bad line height for {invalid}");
    }

    // Exact ceiling values for key outline row sizes.
    let exact_cases = [
        (11.0, 17.0),
        (13.5, 21.0),
        (14.0, 21.0),
        (18.0, 27.0),
        (19.0, 29.0),
        (26.0, 39.0),
    ];
    for (font_px, expected_lh) in exact_cases {
        assert_eq!(row_line_height_px(font_px), expected_lh);
    }

    // Regression invariant across the entire clamped range (plus fractional defaults).
    let sample_sizes: Vec<f32> = (11u32..=26u32)
        .map(|s| s as f32)
        .chain([13.5, 14.5])
        .collect();
    for font_px in sample_sizes {
        let lh = row_line_height_px(font_px);
        assert!(
            lh >= (font_px * OUTLINE_ROW_LINE_HEIGHT_RATIO).ceil(),
            "line height {lh} too small for ratio at {font_px}px"
        );
        assert!(
            lh - font_px * 1.3301 >= 2.0,
            "insufficient ascender/descender clearance at {font_px}px: line_height={lh}"
        );
    }
}
