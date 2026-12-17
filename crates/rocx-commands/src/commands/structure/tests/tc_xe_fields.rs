use super::*;

#[test]
fn tc_xe_and_fields_update_all_rebuilds_index_and_settles_two_passes() {
    use rocx_contracts::NodeId;
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}">
                <w:body>
                    <w:p><w:r><w:t>Index Page</w:t></w:r></w:p>
                    <w:sdt>
                        <w:sdtPr><w:id w:val="99"/><w:docPartObj><w:docPartGallery w:val="Table of Contents"/></w:docPartObj></w:sdtPr>
                        <w:sdtContent><w:p><w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText xml:space="preserve"> TOC \o "1-3" \f C </w:instrText></w:r><w:r><w:fldChar w:fldCharType="separate"/></w:r><w:r><w:t>Old TOC</w:t></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r></w:p></w:sdtContent>
                    </w:sdt>
                    <w:p><w:r><w:br w:type="page"/></w:r></w:p>
                    <w:p><w:bookmarkStart w:id="1" w:name="SpanBm"/><w:r><w:t>Range Start</w:t></w:r><w:r><w:br w:type="page"/></w:r></w:p>
                    <w:p><w:r><w:t>Compiler One</w:t></w:r><w:r><w:br w:type="page"/></w:r></w:p>
                    <w:p><w:r><w:t>Range End and Compiler Two</w:t></w:r><w:bookmarkEnd w:id="1"/><w:r><w:br w:type="page"/></w:r></w:p>
                    <w:p><w:r><w:t>Compiler Three and Late TC</w:t></w:r></w:p>
                    <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
                </w:body>
            </w:document>"#
    );
    let styles_xml = format!(
        r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:rFonts w:ascii="Calibri" w:hAnsi="Calibri"/><w:sz w:val="24"/></w:rPr></w:style></w:styles>"#
    );
    let settings_xml = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let ct = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/></Types>"#
    );
    let root_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="r1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="r2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/></Relationships>"#
    );
    let zip = write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), doc.as_bytes()),
        ("word/styles.xml".to_owned(), styles_xml.as_bytes()),
        ("word/settings.xml".to_owned(), settings_xml.as_bytes()),
    ])
    .unwrap();
    let pkg = OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT)
        .unwrap()
        .0;
    let mut session = EditorSession::from_package(pkg, None, SessionConfig::default()).unwrap();
    let paras = session.store().body().index().paragraphs().to_vec();
    let p0 = paras[0];
    let p_page2 = paras[3];
    let p_page3 = paras[4];
    let p_page4 = paras[5];
    let p_page5 = paras[6];

    let toc_id = session
        .package()
        .main_part()
        .root
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("body"))
        .unwrap()
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("sdt"))
        .unwrap()
        .id;

    // Insert INDEX SDT after p0 (before the TOC and page-1 break paragraph).
    let idx_res = exec(
        &mut session,
        "insert.index",
        json!({
            "insertAfterParagraphId": p0.0,
            "columns": 2,
            "headingLetter": true,
            "runIn": false
        }),
    )
    .expect("insert index");
    let index_id = NodeId(idx_res.data["indexId"].as_u64().unwrap());

    let p4_len = "Range End and Compiler Two".encode_utf16().count();
    for (pid, text_off) in [
        (p_page3, "Compiler One".len()),
        (p_page4, p4_len),
        (p_page5, "Compiler Three".len()),
    ] {
        exec(
            &mut session,
            "insert.markIndexEntry",
            json!({
                "paragraphId": pid.0,
                "offset": text_off,
                "mainEntry": "Compiler",
                "subEntry": "Frontend"
            }),
        )
        .unwrap();
    }
    exec(
        &mut session,
        "insert.markIndexEntry",
        json!({
            "paragraphId": p_page2.0,
            "offset": 0,
            "mainEntry": "SpanEntry",
            "rangeBookmark": "SpanBm",
            "bold": true
        }),
    )
    .unwrap();
    exec(
        &mut session,
        "insert.markIndexEntry",
        json!({
            "paragraphId": p_page5.0,
            "offset": 0,
            "mainEntry": "Parser",
            "crossRef": "See Compiler"
        }),
    )
    .unwrap();
    exec(
        &mut session,
        "insert.markTcEntry",
        json!({
            "paragraphId": p_page5.0,
            "offset": 0,
            "text": "Late Chapter",
            "level": 1,
            "identifier": "C"
        }),
    )
    .unwrap();

    exec(&mut session, "fields.updateAll", json!({})).expect("updateAll rebuilds TOC and INDEX");

    let index_texts = extract_sdt_content_paragraph_texts(session.package().main_part(), index_id);
    assert!(
        index_texts
            .iter()
            .any(|l| l.contains("Frontend, 3\u{2013}5")),
        "expected collapsed 3–5 range in rebuilt INDEX SDT, got {index_texts:?}"
    );
    assert!(
        index_texts
            .iter()
            .any(|l| l.contains("SpanEntry, 2\u{2013}4")),
        "expected bookmark range 2–4 in rebuilt INDEX SDT, got {index_texts:?}"
    );
    assert!(
        index_texts
            .iter()
            .any(|l| l.contains("Parser, See Compiler")),
        "expected cross-reference preserved in INDEX SDT, got {index_texts:?}"
    );

    let toc_texts = extract_sdt_content_paragraph_texts(session.package().main_part(), toc_id);
    assert!(
        toc_texts.iter().any(|l| l.contains("Late Chapter\t5")),
        "expected TC entry settled on page 5 in TOC SDT, got {toc_texts:?}"
    );

    let rev_after_pass1 = session.snapshot().revision;
    let layout_pass1 = session.ensure_print_layout_arc().unwrap();
    exec(&mut session, "fields.updateAll", json!({})).unwrap();
    let index_texts_pass2 =
        extract_sdt_content_paragraph_texts(session.package().main_part(), index_id);
    let toc_texts_pass2 =
        extract_sdt_content_paragraph_texts(session.package().main_part(), toc_id);
    assert_eq!(index_texts_pass2, index_texts);
    assert_eq!(toc_texts_pass2, toc_texts);
    let layout_pass2 = session.ensure_print_layout_arc().unwrap();
    assert_eq!(layout_pass2.index_entries, layout_pass1.index_entries);
    assert_eq!(layout_pass2.bookmarks, layout_pass1.bookmarks);

    // Without TOC SDT (only INDEX SDT), second fields.updateAll pass is an exact no-op with identical layout_hash.
    let mut pure_idx_session = session;
    pure_idx_session
        .transact_story(
            StoryScope::Body,
            [rocx_store::TreeDocOp::RemoveToc { toc_id }],
            rocx_store::TransactionOptions::interactive(),
        )
        .unwrap();
    exec(&mut pure_idx_session, "fields.updateAll", json!({})).unwrap();
    let l1 = pure_idx_session.ensure_print_layout_arc().unwrap();
    let pure_second = exec(&mut pure_idx_session, "fields.updateAll", json!({})).unwrap();
    let l2 = pure_idx_session.ensure_print_layout_arc().unwrap();
    assert!(
        !pure_second.changed && rev_after_pass1 != pure_idx_session.snapshot().revision,
        "pure INDEX fields.updateAll must settle with changed == false on pass 2"
    );
    assert_eq!(l1.layout_hash(), l2.layout_hash());
}

#[test]
fn mark_all_and_concordance_skip_revision_adjacent_and_rpr_change_matches_atomically() {
    use crate::sandbox::PathSandbox;
    use std::sync::atomic::{AtomicU64, Ordering};

    static SEQ: AtomicU64 = AtomicU64::new(1);
    let root = std::env::temp_dir().join(format!(
        "rocx_conc_rev_{}_{}",
        std::process::id(),
        SEQ.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::create_dir_all(&root).unwrap();
    let conc_path = root.join("rev_terms.tsv");
    std::fs::write(&conc_path, "Cargo\tTooling:Cargo\nRust\tLang:Rust\n").unwrap();

    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}">
                <w:body>
                    <w:p>
                        <w:r><w:t>Rust</w:t></w:r>
                        <w:ins w:id="1" w:author="A" w:date="2026-01-01T00:00:00Z"><w:r><w:t> added</w:t></w:r></w:ins>
                        <w:r><w:t xml:space="preserve"> clean Rust </w:t></w:r>
                        <w:r><w:t>Rust</w:t></w:r>
                        <w:del w:id="2" w:author="A" w:date="2026-01-01T00:00:00Z"><w:r><w:delText> old</w:delText></w:r></w:del>
                        <w:r><w:t xml:space="preserve"> </w:t></w:r>
                        <w:r><w:rPr><w:b/><w:rPrChange w:id="3" w:author="A" w:date="2026-01-01T00:00:00Z"><w:rPr/></w:rPrChange></w:rPr><w:t>Rust</w:t></w:r>
                        <w:r><w:t xml:space="preserve"> and Rust.</w:t></w:r>
                    </w:p>
                    <w:p><w:r><w:t>Cargo and Rust.</w:t></w:r></w:p>
                    <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
                </w:body>
            </w:document>"#
    );
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:rFonts w:ascii="Calibri" w:hAnsi="Calibri"/><w:sz w:val="24"/></w:rPr></w:style></w:styles>"#
    );
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let ct = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/></Types>"#
    );
    let root_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="r1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="r2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/></Relationships>"#
    );
    let zip = write_zip_deterministic(&[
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
    let pkg = OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT)
        .unwrap()
        .0;
    let cfg = SessionConfig {
        sandbox: PathSandbox::confined(vec![root.clone()], vec![]),
        ..SessionConfig::default()
    };
    let mut session = EditorSession::from_package(pkg, None, cfg).unwrap();

    let ma = exec(
        &mut session,
        "insert.markIndexEntry",
        json!({ "mainEntry": "Rust", "markAll": true }),
    )
    .expect("markAll must skip revision-touched occurrences without aborting clean matches");
    assert_eq!(ma.data["markedCount"], json!(3));

    session.undo().unwrap();
    let conc = exec(
        &mut session,
        "index.applyConcordance",
        json!({ "path": conc_path.to_string_lossy() }),
    )
    .expect("concordance must skip revision-touched occurrences without aborting clean matches");
    assert_eq!(conc.data["markedCount"], json!(4));

    let layout = session.ensure_print_layout_arc().unwrap();
    assert_eq!(layout.index_entries.len(), 4);
    assert_eq!(
        layout
            .index_entries
            .iter()
            .filter(|e| e.main_entry == "Lang")
            .count(),
        3
    );
    assert_eq!(
        layout
            .index_entries
            .iter()
            .filter(|e| e.main_entry == "Tooling")
            .count(),
        1
    );

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn mark_all_and_concordance_align_utf16_offsets_across_pict_and_object() {
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:v="urn:schemas-microsoft-com:vml">
                <w:body>
                    <w:p><w:r><w:pict><v:rect style="width:10pt;height:10pt"/></w:pict><w:t xml:space="preserve">Alpha </w:t></w:r><w:r><w:object/></w:r><w:r><w:t>Rust 😀 tail</w:t></w:r></w:p>
                    <w:p><w:r><w:pict><v:rect style="width:10pt;height:10pt"/></w:pict><w:t xml:space="preserve">Alpha </w:t></w:r><w:r><w:object/></w:r><w:r><w:t>Rust</w:t></w:r></w:p>
                    <w:p><w:r><w:pict><v:shape><v:textbox><w:txbxContent><w:p><w:r><w:t>Rust</w:t></w:r></w:p></w:txbxContent></v:textbox></v:shape></w:pict><w:t>AfterBox Rust</w:t></w:r></w:p>
                    <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
                </w:body>
            </w:document>"#
    );
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:rFonts w:ascii="Calibri" w:hAnsi="Calibri"/><w:sz w:val="24"/></w:rPr></w:style></w:styles>"#
    );
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let ct = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/></Types>"#
    );
    let root_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="r1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="r2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/></Relationships>"#
    );
    let zip = write_zip_deterministic(&[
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
    let pkg = OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT)
        .unwrap()
        .0;
    let mut session = EditorSession::from_package(pkg, None, SessionConfig::default()).unwrap();

    let ma = exec(
        &mut session,
        "insert.markIndexEntry",
        json!({ "mainEntry": "Rust", "markAll": true }),
    )
    .expect("markAll after pict/object must align UTF-16 offsets");
    assert_eq!(ma.data["markedCount"], json!(3));

    // Verify XE in paragraph 0 sits exactly between "Alpha Rust" and " 😀 tail" (not shifted).
    let xml =
        String::from_utf8(rocx_store::serialize_ooxml_part(session.package().main_part()).unwrap())
            .unwrap();
    assert!(
            xml.contains(
                r#"<w:t>Rust</w:t></w:r><w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText xml:space="preserve"> XE &quot;Rust&quot; </w:instrText></w:r><w:r><w:fldChar w:fldCharType="separate"/></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r><w:r><w:t xml:space="preserve"> 😀 tail</w:t>"#
            ),
            "expected XE immediately after Rust before surrogate emoji, got: {xml}"
        );
}

#[test]
fn insert_index_persists_entry_type_and_separator_across_update_all_and_reload() {
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}">
                <w:body>
                    <w:p><w:r><w:t>Index Anchor</w:t></w:r></w:p>
                    <w:p><w:r><w:t>Water</w:t></w:r><w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText xml:space="preserve"> XE "Water:Boiling" \f "chem" </w:instrText></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r></w:p>
                    <w:p><w:r><w:t>Widget</w:t></w:r><w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText xml:space="preserve"> XE "Widget" </w:instrText></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r></w:p>
                    <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
                </w:body>
            </w:document>"#
    );
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:rFonts w:ascii="Calibri" w:hAnsi="Calibri"/><w:sz w:val="24"/></w:rPr></w:style></w:styles>"#
    );
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let ct = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/></Types>"#
    );
    let root_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="r1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="r2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/></Relationships>"#
    );
    let zip = write_zip_deterministic(&[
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
    let pkg = OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT)
        .unwrap()
        .0;
    let mut session = EditorSession::from_package(pkg, None, SessionConfig::default()).unwrap();
    let p0 = session.store().body().index().paragraphs()[0];

    let idx_res = exec(
        &mut session,
        "insert.index",
        json!({
            "insertAfterParagraphId": p0.0,
            "columns": 3,
            "headingLetter": true,
            "runIn": true,
            "entryType": "chem",
            "separator": "; "
        }),
    )
    .expect("insert.index");
    let index_id = rocx_contracts::NodeId(idx_res.data["indexId"].as_u64().unwrap());

    let sdt_elem = rocx_store::ops::find_element_in_part(session.package().main_part(), index_id)
        .expect("index sdt");
    let instr = super::super::extract_sdt_field_instruction_by_kw(sdt_elem, "INDEX")
        .expect("INDEX instruction");
    let parsed = rocx_layout::parse_index_spec(&instr).expect("parsed INDEX spec");
    assert_eq!(parsed.columns, 3);
    assert_eq!(parsed.heading_template.as_deref(), Some("A"));
    assert!(parsed.run_in);
    assert_eq!(parsed.entry_type.as_deref(), Some("chem"));
    assert_eq!(parsed.separator, "; ");

    exec(&mut session, "fields.updateAll", json!({})).expect("updateAll");
    let texts = extract_sdt_content_paragraph_texts(session.package().main_part(), index_id);
    assert!(
        texts.iter().any(|t| t == "Water; Boiling; 1"),
        "expected filtered chem entry with `; ` separator after updateAll, got {texts:?}"
    );
    assert!(
        !texts.iter().any(|t| t.contains("Widget")),
        "untyped Widget must stay filtered out by \\f \"chem\", got {texts:?}"
    );

    let bytes = session.package().to_bytes().unwrap();
    let reloaded_pkg = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT)
        .unwrap()
        .0;
    let mut reloaded =
        EditorSession::from_package(reloaded_pkg, None, SessionConfig::default()).unwrap();
    exec(&mut reloaded, "fields.updateAll", json!({})).expect("updateAll after reload");
    let reloaded_sdt = reloaded
        .package()
        .main_part()
        .root
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("body"))
        .unwrap()
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| super::super::is_index_sdt_elem(e))
        .expect("reloaded index sdt");
    let reloaded_instr = super::super::extract_sdt_field_instruction_by_kw(reloaded_sdt, "INDEX")
        .expect("reloaded INDEX instr");
    let reloaded_spec = rocx_layout::parse_index_spec(&reloaded_instr).expect("reloaded spec");
    assert_eq!(reloaded_spec.entry_type.as_deref(), Some("chem"));
    assert_eq!(reloaded_spec.separator, "; ");
    let reloaded_texts =
        extract_sdt_content_paragraph_texts(reloaded.package().main_part(), reloaded_sdt.id);
    assert_eq!(reloaded_texts, texts);
}

#[test]
fn citations_and_bibliography_settle_ieee_numbering_and_style_switch() {
    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    let p0 = session.store().body().index().paragraphs()[0];
    exec(
        &mut session,
        "edit.insertText",
        json!({ "paragraphId": p0.0, "offset": 0, "text": "First  and second ." }),
    )
    .unwrap();

    exec(
        &mut session,
        "bibliography.upsertSource",
        json!({
            "tag": "Zeta24",
            "sourceType": "Book",
            "title": "Rust Architecture",
            "authors": [{ "first": "Alice", "middle": "", "last": "Zeta" }],
            "year": "2024",
            "publisher": "Acme"
        }),
    )
    .expect("upsert Zeta24");
    exec(
        &mut session,
        "bibliography.upsertSource",
        json!({
            "tag": "Alpha20",
            "sourceType": "JournalArticle",
            "title": "Typography",
            "authors": [{ "first": "Bob", "middle": "", "last": "Alpha" }],
            "year": "2020",
            "journalName": "Doc Eng",
            "volume": "4",
            "pages": "1-12"
        }),
    )
    .expect("upsert Alpha20");

    exec(
        &mut session,
        "bibliography.insertCitation",
        json!({ "paragraphId": p0.0, "offset": 6, "tag": "Zeta24" }),
    )
    .expect("insert citation Zeta24");
    let len_after_first = super::super::project_final_paragraph_text(
        super::super::find_element_in_part(session.package().main_part(), p0).unwrap(),
    )
    .encode_utf16()
    .count();
    exec(
            &mut session,
            "bibliography.insertCitation",
            json!({ "paragraphId": p0.0, "offset": len_after_first - 1, "tag": "Alpha20", "pages": "7" }),
        )
        .expect("insert citation Alpha20");

    let bib_res = exec(
        &mut session,
        "bibliography.insertBibliography",
        json!({ "insertAfterParagraphId": p0.0, "title": "References" }),
    )
    .expect("insertBibliography");
    let bib_id = rocx_contracts::NodeId(bib_res.data["bibliographyId"].as_u64().unwrap());

    // Default APA: alphabetical Alpha20 before Zeta24.
    let (_, apa_fields) = session.collect_settled_field_values().expect("apa settled");
    let apa_vals: Vec<&String> = apa_fields.values().collect();
    assert!(
        apa_vals.iter().any(|v| v.as_str() == "(Zeta, 2024)"),
        "apa_vals={apa_vals:?}"
    );
    assert!(
        apa_vals.iter().any(|v| v.as_str() == "(Alpha, 2020, p. 7)"),
        "apa_vals={apa_vals:?}"
    );

    // Switch to IEEE: first-cited Zeta24 is [1], second Alpha20 is [2].
    exec(
        &mut session,
        "bibliography.setStyle",
        json!({ "style": "ieee" }),
    )
    .expect("setStyle ieee");
    exec(&mut session, "fields.updateAll", json!({})).expect("updateAll");
    let (_, ieee_fields) = session
        .collect_settled_field_values()
        .expect("ieee settled");
    let ieee_vals: Vec<&String> = ieee_fields.values().collect();
    assert!(
        ieee_vals.iter().any(|v| v.as_str() == "[1]"),
        "ieee_vals={ieee_vals:?}"
    );
    assert!(
        ieee_vals.iter().any(|v| v.as_str() == "[2, p. 7]"),
        "ieee_vals={ieee_vals:?}"
    );

    let cached_p0 = super::super::project_final_paragraph_text(
        super::super::find_element_in_part(session.package().main_part(), p0).unwrap(),
    );
    assert!(cached_p0.contains("[1]"), "cached_p0={cached_p0}");
    assert!(cached_p0.contains("[2, p. 7]"), "cached_p0={cached_p0}");

    let bib_texts = extract_sdt_content_paragraph_texts(session.package().main_part(), bib_id);
    assert!(
        bib_texts
            .iter()
            .any(|t| t.starts_with("[1]") && t.contains("Zeta"))
    );
    assert!(
        bib_texts
            .iter()
            .any(|t| t.starts_with("[2]") && t.contains("Alpha"))
    );
}

#[test]
fn citations_and_bibliography_enforce_readonly_protection_validation_and_undo_redo() {
    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    let p0 = session.store().body().index().paragraphs()[0];
    let reg = crate::commands::builtin_registry();
    let list_meta = reg
        .meta("bibliography.listSources")
        .expect("listSources meta");
    assert!(!crate::control::is_non_idempotent_command(
        "bibliography.listSources",
        list_meta,
    ));

    let invalid_tag = exec(
        &mut session,
        "bibliography.upsertSource",
        json!({ "tag": "bad tag", "sourceType": "Book", "title": "Invalid" }),
    )
    .unwrap_err();
    assert!(matches!(
        invalid_tag,
        crate::error::CommandError::Rejected(rocx_store::StoreRejection::InvalidArgs(_))
    ));
    assert_eq!(invalid_tag.control_error_code(), ControlErrorCode::Rejected);

    let unsafe_url = exec(
        &mut session,
        "bibliography.upsertSource",
        json!({
            "tag": "Web01",
            "sourceType": "InternetSite",
            "title": "Unsafe",
            "url": "javascript:alert(1)"
        }),
    )
    .unwrap_err();
    assert!(matches!(
        unsafe_url,
        crate::error::CommandError::Rejected(rocx_store::StoreRejection::InvalidArgs(_))
    ));
    assert_eq!(unsafe_url.control_error_code(), ControlErrorCode::Rejected);

    let missing_tag = exec(
        &mut session,
        "bibliography.insertCitation",
        json!({ "paragraphId": p0.0, "offset": 0, "tag": "MissingTag" }),
    )
    .unwrap_err();
    assert!(matches!(
        missing_tag,
        crate::error::CommandError::Rejected(rocx_store::StoreRejection::InvalidArgs(_))
    ));
    assert_eq!(missing_tag.control_error_code(), ControlErrorCode::Rejected);

    exec(
        &mut session,
        "bibliography.upsertSource",
        json!({
            "tag": "Ref1",
            "sourceType": "Report",
            "title": "Technical Specification",
            "authors": [{ "corporate": "Acme Consortium" }],
            "year": "2025",
            "publisher": "Acme",
            "url": "https://example.org/spec"
        }),
    )
    .unwrap();
    let listed = exec(&mut session, "bibliography.listSources", json!({})).unwrap();
    assert_eq!(listed.data["selectedStyle"], "apa");
    assert_eq!(listed.data["sources"].as_array().unwrap().len(), 1);
    assert_eq!(listed.data["sources"][0]["tag"], "Ref1");

    exec(
        &mut session,
        "bibliography.insertCitation",
        json!({ "paragraphId": p0.0, "offset": 0, "tag": "Ref1" }),
    )
    .unwrap();
    let bib_res = exec(
        &mut session,
        "bibliography.insertBibliography",
        json!({ "insertAfterParagraphId": p0.0, "title": "Bibliography" }),
    )
    .unwrap();
    let bib_id = rocx_contracts::NodeId(bib_res.data["bibliographyId"].as_u64().unwrap());

    // Enforce ReadOnly: listSources remains allowed, all mutations blocked cleanly.
    exec(
        &mut session,
        "review.setDocumentProtection",
        json!({ "edit": "readOnly", "enforced": true }),
    )
    .unwrap();
    assert!(exec(&mut session, "bibliography.listSources", json!({})).is_ok());
    for (cmd_id, payload) in [
        (
            "bibliography.upsertSource",
            json!({ "tag": "Ref2", "title": "Blocked" }),
        ),
        ("bibliography.deleteSource", json!({ "tag": "Ref1" })),
        ("bibliography.setStyle", json!({ "style": "ieee" })),
        (
            "bibliography.insertCitation",
            json!({ "paragraphId": p0.0, "offset": 0, "tag": "Ref1" }),
        ),
        (
            "bibliography.insertBibliography",
            json!({ "insertAfterParagraphId": p0.0 }),
        ),
        (
            "bibliography.updateBibliography",
            json!({ "bibliographyId": bib_id.0 }),
        ),
    ] {
        let err = exec(&mut session, cmd_id, payload)
            .expect_err(&format!("{cmd_id} must fail under ReadOnly"));
        assert!(matches!(
            err,
            crate::error::CommandError::Rejected(rocx_store::StoreRejection::DocumentProtected)
        ));
        assert_eq!(err.control_error_code(), ControlErrorCode::Rejected);
    }

    // Lift protection and verify deleteSource + updateBibliography + atomic undo/redo.
    exec(
        &mut session,
        "review.setDocumentProtection",
        json!({ "edit": "none", "enforced": false }),
    )
    .unwrap();
    exec(
        &mut session,
        "bibliography.deleteSource",
        json!({ "tag": "Ref1" }),
    )
    .unwrap();
    let upd = exec(&mut session, "bibliography.updateBibliography", json!({})).unwrap();
    assert_eq!(upd.data["updatedCount"], json!(1));
    assert!(
        rocx_store::read_bibliography_from_package(session.package())
            .sources
            .is_empty()
    );
    rocx_store::validate_package_invariants(session.package()).expect("invariants valid");

    // Undo through delete + protection toggles restores Ref1 cleanly without orphaned parts.
    while session.undo().is_some() {}
    rocx_store::validate_package_invariants(session.package()).expect("invariants after undo");
    assert!(
        rocx_store::read_bibliography_from_package(session.package())
            .sources
            .is_empty()
    );
    while session.redo().is_some() {}
    rocx_store::validate_package_invariants(session.package()).expect("invariants after redo");
}

#[test]
fn update_all_and_update_bibliography_skip_locked_and_revision_sdts_while_updating_unlocked() {
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}">
                <w:body>
                    <w:p><w:r><w:t>Body intro</w:t></w:r></w:p>
                    <w:sdt>
                        <w:sdtPr><w:id w:val="101"/><w:docPartObj><w:docPartGallery w:val="Bibliography"/></w:docPartObj></w:sdtPr>
                        <w:sdtContent>
                            <w:p><w:pPr><w:pStyle w:val="BibliographyHeading"/></w:pPr><w:r><w:t>References</w:t></w:r></w:p>
                            <w:p><w:pPr><w:pStyle w:val="Bibliography"/></w:pPr><w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText xml:space="preserve"> BIBLIOGRAPHY </w:instrText></w:r><w:r><w:fldChar w:fldCharType="separate"/></w:r><w:r><w:t>Stale unlocked</w:t></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r></w:p>
                        </w:sdtContent>
                    </w:sdt>
                    <w:sdt>
                        <w:sdtPr><w:id w:val="102"/><w:lock w:val="contentLocked"/><w:docPartObj><w:docPartGallery w:val="Bibliography"/></w:docPartObj></w:sdtPr>
                        <w:sdtContent>
                            <w:p><w:pPr><w:pStyle w:val="BibliographyHeading"/></w:pPr><w:r><w:t>Locked Refs</w:t></w:r></w:p>
                            <w:p><w:pPr><w:pStyle w:val="Bibliography"/></w:pPr><w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText xml:space="preserve"> BIBLIOGRAPHY </w:instrText></w:r><w:r><w:fldChar w:fldCharType="separate"/></w:r><w:r><w:t>Stale locked</w:t></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r></w:p>
                        </w:sdtContent>
                    </w:sdt>
                    <w:sdt>
                        <w:sdtPr><w:id w:val="103"/><w:docPartObj><w:docPartGallery w:val="Bibliography"/></w:docPartObj></w:sdtPr>
                        <w:sdtContent>
                            <w:p><w:pPr><w:pStyle w:val="BibliographyHeading"/></w:pPr><w:r><w:t>Rev Refs</w:t></w:r></w:p>
                            <w:p><w:pPr><w:pStyle w:val="Bibliography"/></w:pPr><w:ins w:id="50" w:author="Editor" w:date="2026-01-01T00:00:00Z"><w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText xml:space="preserve"> BIBLIOGRAPHY </w:instrText></w:r><w:r><w:fldChar w:fldCharType="separate"/></w:r><w:r><w:t>Stale revision</w:t></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r></w:ins></w:p>
                        </w:sdtContent>
                    </w:sdt>
                </w:body>
            </w:document>"#
    );
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style></w:styles>"#
    );
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let ct = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/></Types>"#
    );
    let root_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="r1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="r2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/></Relationships>"#
    );
    let zip = write_zip_deterministic(&[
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
    let pkg = OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT)
        .unwrap()
        .0;
    let mut session = EditorSession::from_package(pkg, None, SessionConfig::default()).unwrap();

    let body = session
        .package()
        .main_part()
        .root
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("body"))
        .unwrap();
    let top_sdts: Vec<_> = body
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .filter(|e| e.is_wml("sdt"))
        .map(|e| e.id)
        .collect();
    assert_eq!(top_sdts.len(), 3);
    let unlocked_id = top_sdts[0];
    let locked_id = top_sdts[1];
    let rev_id = top_sdts[2];

    exec(
        &mut session,
        "bibliography.upsertSource",
        json!({
            "tag": "Zeta24",
            "sourceType": "Book",
            "title": "First Edition",
            "authors": [{ "first": "Alice", "middle": "", "last": "Zeta" }],
            "year": "2024",
            "publisher": "Acme"
        }),
    )
    .unwrap();
    exec(
        &mut session,
        "bibliography.setStyle",
        json!({ "style": "ieee" }),
    )
    .unwrap();
    let p0 = session.store().body().index().paragraphs()[0];
    exec(
        &mut session,
        "bibliography.insertCitation",
        json!({ "paragraphId": p0.0, "offset": 0, "tag": "Zeta24" }),
    )
    .unwrap();

    // Target-less bibliography.updateBibliography must skip locked & revision SDTs and update unlocked.
    let upd = exec(&mut session, "bibliography.updateBibliography", json!({}))
        .expect("target-less updateBibliography must skip locked/rev SDTs");
    assert_eq!(upd.data["updatedCount"], json!(1));
    assert!(
        extract_sdt_content_paragraph_texts(session.package().main_part(), unlocked_id)
            .iter()
            .any(|t| t.contains("First Edition")),
        "unlocked bibliography must update"
    );
    assert_eq!(
        extract_sdt_content_paragraph_texts(session.package().main_part(), locked_id),
        vec!["Locked Refs", "Stale locked"]
    );
    assert_eq!(
        extract_sdt_content_paragraph_texts(session.package().main_part(), rev_id),
        vec!["Rev Refs", "Stale revision"]
    );

    // Update source title and verify fields.updateAll also updates only the unlocked SDT without aborting.
    exec(
        &mut session,
        "bibliography.upsertSource",
        json!({
            "tag": "Zeta24",
            "sourceType": "Book",
            "title": "Second Edition",
            "authors": [{ "first": "Alice", "middle": "", "last": "Zeta" }],
            "year": "2024",
            "publisher": "Acme"
        }),
    )
    .unwrap();
    exec(&mut session, "fields.updateAll", json!({}))
        .expect("fields.updateAll must skip locked/rev SDTs without aborting");
    assert!(
        extract_sdt_content_paragraph_texts(session.package().main_part(), unlocked_id)
            .iter()
            .any(|t| t.contains("Second Edition")),
        "unlocked bibliography must reflect updated source via fields.updateAll"
    );
    assert_eq!(
        extract_sdt_content_paragraph_texts(session.package().main_part(), locked_id),
        vec!["Locked Refs", "Stale locked"]
    );
    assert_eq!(
        extract_sdt_content_paragraph_texts(session.package().main_part(), rev_id),
        vec!["Rev Refs", "Stale revision"]
    );

    // Explicit bibliographyId targeting locked or revision-wrapped SDTs must still reject.
    let err_locked = exec(
        &mut session,
        "bibliography.updateBibliography",
        json!({ "bibliographyId": locked_id.0 }),
    )
    .unwrap_err();
    assert!(matches!(
        err_locked,
        crate::error::CommandError::Rejected(rocx_store::StoreRejection::ContentControlLocked)
    ));
    let err_rev = exec(
        &mut session,
        "bibliography.updateBibliography",
        json!({ "bibliographyId": rev_id.0 }),
    )
    .unwrap_err();
    assert!(matches!(
        err_rev,
        crate::error::CommandError::Rejected(rocx_store::StoreRejection::TrackedChangesUnsupported)
    ));
}
