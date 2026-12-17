use super::*;

#[test]
fn proofing_commands_cover_check_suggest_replace_ignore_custom_and_language_edges() {
    let mut s =
        EditorSession::from_package(OoxmlPackage::new_blank(), None, SessionConfig::default())
            .expect("blank");
    let empty_chk = exec(&mut s, "proof.checkDocument", json!({})).expect("check empty");
    assert!(empty_chk.data["spans"].as_array().unwrap().is_empty());

    exec(&mut s, "edit.insertText", json!({ "text": "Teh qwick" })).unwrap();
    let pid = s.store().body().index().paragraphs()[0];
    let part_id = s.package().main_part_id().clone();
    s.set_selection(DocumentSelection::collapsed(
        StoryScope::Body,
        CaretPosition {
            part_id: part_id.clone(),
            paragraph_id: pid,
            utf16_offset: 1,
        },
    ))
    .unwrap();

    let _sug = exec(&mut s, "proof.suggestionsAtCaret", json!({})).unwrap();
    assert!(
        exec(
            &mut s,
            "proof.replaceMisspelling",
            json!({ "replacement": "The", "start": 3, "end": 1 })
        )
        .is_err()
    );
    exec(
        &mut s,
        "proof.replaceMisspelling",
        json!({ "replacement": "The", "start": 0, "end": 3 }),
    )
    .unwrap();
    let text_after = {
        let para = rocx_store::ops::find_element_in_part(s.package().main_part(), pid).unwrap();
        project_final_paragraph_text(para)
    };
    assert!(text_after.starts_with("The"));

    assert!(exec(&mut s, "proof.ignoreWord", json!({ "word": "   " })).is_err());
    assert!(exec(&mut s, "proof.ignoreWord", json!({})).is_err());
    exec(&mut s, "proof.ignoreWord", json!({ "word": "qwick" })).unwrap();
    assert!(exec(&mut s, "proof.addCustomWord", json!({ "word": "" })).is_err());
    exec(&mut s, "proof.addCustomWord", json!({ "word": "Rocx" })).unwrap();

    assert!(exec(&mut s, "proof.setRunLanguage", json!({})).is_err());
    assert!(
        exec(
            &mut s,
            "proof.setRunLanguage",
            json!({ "lang": "invalid language!" })
        )
        .is_err()
    );
    assert!(
        exec(
            &mut s,
            "proof.setRunLanguage",
            json!({ "lang": "en-US", "start": 0 })
        )
        .is_err()
    );
    assert!(
        exec(
            &mut s,
            "proof.setRunLanguage",
            json!({ "lang": "en-US", "start": 4, "end": 2 })
        )
        .is_err()
    );
    s.set_selection(
        DocumentSelection::new(
            StoryScope::Body,
            CaretPosition {
                part_id: part_id.clone(),
                paragraph_id: pid,
                utf16_offset: 0,
            },
            CaretPosition {
                part_id,
                paragraph_id: pid,
                utf16_offset: 3,
            },
        )
        .unwrap(),
    )
    .unwrap();
    exec(
        &mut s,
        "proof.setRunLanguage",
        json!({ "lang": "en-US", "noProof": true }),
    )
    .unwrap();
    exec(&mut s, "proof.setRunLanguage", json!({ "lang": null })).unwrap();
}

#[test]
fn m19_proofing_hyphenation_and_thesaurus_commands_round_trip() {
    use std::sync::atomic::{AtomicU64, Ordering};

    static TEMP_SEQ: AtomicU64 = AtomicU64::new(1);
    let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let temp_root =
        std::env::temp_dir().join(format!("rocx-m19-cmd-test-{}-{seq}", std::process::id()));
    let allowed_dir = temp_root.join("allowed");
    let outside_dir = temp_root.join("outside");
    std::fs::create_dir_all(&allowed_dir).expect("mkdir allowed");
    std::fs::create_dir_all(&outside_dir).expect("mkdir outside");

    let config = SessionConfig {
        sandbox: crate::PathSandbox::confined(vec![allowed_dir.clone()], vec![allowed_dir.clone()]),
        ..SessionConfig::default()
    };
    let mut s = EditorSession::from_package(OoxmlPackage::new_blank(), None, config)
        .expect("confined blank session");

    verify_dictionaries_and_custom_words(&mut s, &allowed_dir, &outside_dir);
    verify_grammar_and_languagetool(&mut s);
    verify_hyphenation_and_suppress_auto_hyphens(&mut s);
    verify_thesaurus_and_protection(&mut s);

    let _ = std::fs::remove_dir_all(&temp_root);
}

#[test]
fn m19_proofing_and_hyphenation_edge_cases_and_validation() {
    use std::sync::atomic::{AtomicU64, Ordering};

    static EDGE_SEQ: AtomicU64 = AtomicU64::new(1);
    let seq = EDGE_SEQ.fetch_add(1, Ordering::Relaxed);
    let root = std::env::temp_dir().join(format!("rocx-m19-edge-{}-{seq}", std::process::id()));
    std::fs::create_dir_all(&root).expect("mkdir");
    let bad_utf8 = root.join("bad.aff");
    std::fs::write(&bad_utf8, [0xff, 0xfe]).expect("bad utf8");
    let ok_dic = root.join("ok.dic");
    std::fs::write(&ok_dic, "1\nfoo\n").expect("ok dic");

    let mut s = EditorSession::from_package(
        OoxmlPackage::new_blank(),
        None,
        SessionConfig {
            sandbox: crate::PathSandbox::confined(vec![root.clone()], vec![root.clone()]),
            ..SessionConfig::default()
        },
    )
    .expect("blank");

    verify_install_grammar_and_lt_edges(&mut s, &bad_utf8, &ok_dic);
    verify_hyphenation_and_thesaurus_edges(&mut s);

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn set_document_language_en_gb_updates_large_document_and_preserves_empty_paragraphs() {
    let mut text = String::new();
    for idx in 0..1000 {
        text.push_str(&format!("Sentence {idx}\n"));
    }
    let import = rocx_io::FormatRegistry::with_builtin_codecs()
        .import_bytes(
            &rocx_io::FormatId::PlainText,
            text.as_bytes(),
            &rocx_io::ImportOptions::default(),
        )
        .expect("import 1000 paragraphs");
    let mut s =
        EditorSession::from_import_result(import, None, SessionConfig::default()).expect("session");

    let start = std::time::Instant::now();
    let outcome = exec(
        &mut s,
        "proof.setRunLanguage",
        json!({ "scope": "document", "lang": "en-GB" }),
    )
    .expect("document-wide en-GB language update");
    assert_eq!(outcome.data["scope"], "document");
    assert_eq!(outcome.data["paragraphsUpdated"], 1000);
    assert!(
        start.elapsed() < std::time::Duration::from_secs(2),
        "expected fast document language command, took {:?}",
        start.elapsed()
    );
    let _ = s
        .ensure_layout()
        .expect("layout succeeds after en-GB change");
}

#[test]
fn compliance_commands_check_apply_ignore_configure_and_undo_cleanly() {
    let mut s =
        EditorSession::from_package(OoxmlPackage::new_blank(), None, SessionConfig::default())
            .expect("blank");

    let cfg = exec(&mut s, "proof.getComplianceConfig", json!({})).expect("getComplianceConfig");
    assert_eq!(cfg.data["config"]["enabled"], true);
    assert_eq!(cfg.data["packs"].as_array().unwrap().len(), 18);

    exec(
        &mut s,
        "edit.insertText",
        json!({ "text": "The colour--is bad due to the fact that \"yes\"." }),
    )
    .unwrap();

    let report = exec(&mut s, "proof.checkCompliance", json!({})).expect("checkCompliance");
    let issues = report.data["issues"].as_array().unwrap();
    assert!(
        issues.len() >= 3,
        "expected >= 3 compliance issues, got {issues:?}"
    );
    assert!(report.data["summary"]["total"].as_u64().unwrap() >= 3);
    assert!(report.data["detectedLanguages"]["en-US"].as_u64().unwrap() >= 1);

    let colour_issue = issues
        .iter()
        .find(|i| i["ruleId"] == "compliance.en-US.orthography.colour_to_color")
        .expect("colour issue");
    let pid = colour_issue["paragraphId"].as_u64().unwrap();
    let start = colour_issue["utf16Start"].as_u64().unwrap();
    let end = colour_issue["utf16End"].as_u64().unwrap();
    let occ_hash = colour_issue["occurrenceHash"].as_u64().unwrap();

    // Stale expectedText must fail cleanly without mutating.
    assert!(
        exec(
            &mut s,
            "proof.applyComplianceFix",
            json!({
                "paragraphId": pid,
                "start": start,
                "end": end,
                "replacement": "color",
                "expectedText": "wrong"
            })
        )
        .is_err()
    );

    // Apply valid compliance fix and verify undo restores original text.
    let fixed = exec(
        &mut s,
        "proof.applyComplianceFix",
        json!({
            "paragraphId": pid,
            "start": start,
            "end": end,
            "replacement": "color",
            "expectedText": "colour"
        }),
    )
    .expect("applyComplianceFix");
    assert_eq!(fixed.data["replaced"], "colour");
    assert_eq!(fixed.data["replacement"], "color");

    let para_after = {
        let para = rocx_store::ops::find_element_in_part(
            s.package().main_part(),
            rocx_contracts::NodeId(pid),
        )
        .unwrap();
        project_final_paragraph_text(para)
    };
    assert!(para_after.contains("color"));

    exec(&mut s, "edit.undo", json!({})).expect("undo compliance fix");
    let para_undone = {
        let para = rocx_store::ops::find_element_in_part(
            s.package().main_part(),
            rocx_contracts::NodeId(pid),
        )
        .unwrap();
        project_final_paragraph_text(para)
    };
    assert!(para_undone.contains("colour"));

    // Ignore occurrence ("Don't check this") and verify suppression + clear.
    let ign = exec(
        &mut s,
        "proof.ignoreComplianceOccurrence",
        json!({
            "paragraphId": pid,
            "ruleId": "compliance.en-US.orthography.colour_to_color",
            "occurrenceHash": occ_hash
        }),
    )
    .expect("ignoreComplianceOccurrence");
    assert_eq!(ign.data["ignored"], true);
    assert_eq!(ign.data["ignoredOccurrenceCount"], 1);

    let after_ign = exec(&mut s, "proof.checkCompliance", json!({})).unwrap();
    assert!(
        !after_ign.data["issues"]
            .as_array()
            .unwrap()
            .iter()
            .any(|i| i["ruleId"] == "compliance.en-US.orthography.colour_to_color")
    );

    exec(&mut s, "proof.clearIgnoredComplianceOccurrences", json!({})).unwrap();
    let after_clr = exec(&mut s, "proof.checkCompliance", json!({})).unwrap();
    assert!(
        after_clr.data["issues"]
            .as_array()
            .unwrap()
            .iter()
            .any(|i| i["ruleId"] == "compliance.en-US.orthography.colour_to_color")
    );

    // Domain filter + config toggles.
    exec(
        &mut s,
        "proof.setComplianceConfig",
        json!({ "checkWriting": false, "checkOrthography": false, "checkTypography": true }),
    )
    .unwrap();
    let typo_only = exec(&mut s, "proof.checkCompliance", json!({})).unwrap();
    assert_eq!(typo_only.data["summary"]["writing"], 0);
    assert_eq!(typo_only.data["summary"]["orthography"], 0);
    assert!(typo_only.data["summary"]["typography"].as_u64().unwrap() >= 1);

    let packs = exec(&mut s, "proof.listCompliancePacks", json!({})).unwrap();
    assert_eq!(packs.data["packs"].as_array().unwrap().len(), 18);
}

#[test]
fn list_language_spans_and_batch_set_run_language_cover_stories_and_undo() {
    use rocx_contracts::ResourceLimits;
    use rocx_store::{
        CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_HEADER, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS,
        CONTENT_TYPE_STYLES, OPC_CONTENT_TYPES_NS, OPC_RELS_NS, OoxmlPackage, REL_TYPE_HEADER,
        REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_SETTINGS, REL_TYPE_STYLES, RELS_NS, WML_NS,
        write_zip_deterministic,
    };

    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}"><w:body>
                <w:p>
                    <w:r><w:t>Hello </w:t></w:r>
                    <w:r><w:rPr><w:lang w:val="pt-BR"/></w:rPr><w:t xml:space="preserve">Bom </w:t></w:r>
                    <w:r><w:rPr><w:b/><w:lang w:val="pt-BR"/></w:rPr><w:t>dia</w:t></w:r>
                </w:p>
                <w:p><w:r><w:rPr><w:lang w:val="de-DE"/></w:rPr><w:t xml:space="preserve">   </w:t></w:r></w:p>
                <w:sectPr><w:headerReference w:type="default" r:id="rHdr"/></w:sectPr>
            </w:body></w:document>"#
    );
    let hdr = format!(
        r#"<w:hdr xmlns:w="{WML_NS}"><w:p><w:r><w:rPr><w:lang w:val="fr-FR"/></w:rPr><w:t>Bonjour</w:t></w:r></w:p></w:hdr>"#
    );
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}">
                <w:docDefaults><w:rPrDefault><w:rPr><w:lang w:val="en-US"/></w:rPr></w:rPrDefault></w:docDefaults>
                <w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style>
            </w:styles>"#
    );
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let ct = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/><Override PartName="/word/header1.xml" ContentType="{CONTENT_TYPE_HEADER}"/></Types>"#
    );
    let root_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="r1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="r2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/><Relationship Id="rHdr" Type="{REL_TYPE_HEADER}" Target="header1.xml"/></Relationships>"#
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
        ("word/header1.xml".to_owned(), hdr.as_bytes()),
    ])
    .unwrap();
    let (pkg, _) = OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT).unwrap();
    let mut s = EditorSession::from_package(pkg, None, SessionConfig::default()).unwrap();

    let listed = exec(&mut s, "proof.listLanguageSpans", json!({})).unwrap();
    assert_eq!(listed.data["mainLanguage"], "en-US");
    assert_eq!(listed.data["hasMultipleLanguages"], true);
    let spans = listed.data["spans"].as_array().unwrap();
    // Coalesces "Bom " + "dia" into one pt-BR span; includes whitespace-only de-DE; includes header fr-FR.
    assert_eq!(spans.len(), 3);
    assert_eq!(spans[0]["language"], "pt-BR");
    assert_eq!(spans[0]["shortTag"], "BR");
    assert_eq!(spans[0]["textFragment"], "Bom dia");
    assert_eq!(spans[0]["storyKind"], "body");
    assert_eq!(spans[1]["language"], "de-DE");
    assert_eq!(spans[1]["shortTag"], "DE");
    assert_eq!(spans[1]["textFragment"], "");
    assert_eq!(spans[1]["utf16Start"], 0);
    assert_eq!(spans[1]["utf16End"], 3);
    assert_eq!(spans[1]["storyKind"], "body");
    assert_eq!(spans[2]["language"], "fr-FR");
    assert_eq!(spans[2]["shortTag"], "FR");
    assert_eq!(spans[2]["storyKind"], "header");

    // Batch fix all spans to en-US in a single undoable transaction.
    let batch_items: Vec<serde_json::Value> = spans
        .iter()
        .map(|sp| {
            json!({
                "partId": sp["partId"],
                "paragraphId": sp["paragraphId"],
                "start": sp["utf16Start"],
                "end": sp["utf16End"],
            })
        })
        .collect();
    exec(
        &mut s,
        "proof.setRunLanguage",
        json!({ "lang": "en-US", "spans": batch_items }),
    )
    .unwrap();
    let after = exec(&mut s, "proof.listLanguageSpans", json!({})).unwrap();
    assert_eq!(after.data["hasMultipleLanguages"], false);
    assert_eq!(after.data["spans"].as_array().unwrap().len(), 0);
    s.ensure_layout().expect("layout after batch");
    let layout = s.cached_layout().expect("cached layout");
    let remaining_non_main = layout
        .pages
        .iter()
        .flat_map(|p| p.columns.iter())
        .flat_map(|c| c.blocks.iter())
        .filter_map(|b| match b {
            rocx_layout::BlockBox::Paragraph(para) => Some(para),
            _ => None,
        })
        .flat_map(|para| para.lines.iter())
        .flat_map(|line| line.language_spans.iter())
        .any(|sp| rocx_layout::normalize_bcp47_tag(sp.lang.as_ref()) != "en-US");
    assert!(
        !remaining_non_main,
        "expected zero non-main language_spans in layout after batch conversion"
    );

    // Single undo restores body, whitespace-only, and header foreign spans.
    assert!(s.undo().is_some());
    let undone = exec(&mut s, "proof.listLanguageSpans", json!({})).unwrap();
    assert_eq!(undone.data["hasMultipleLanguages"], true);
    assert_eq!(undone.data["spans"].as_array().unwrap().len(), 3);

    // Document-wide language change also updates docDefaults mainLanguage.
    exec(
        &mut s,
        "proof.setRunLanguage",
        json!({ "scope": "document", "lang": "pt-BR" }),
    )
    .unwrap();
    let after_doc = exec(&mut s, "proof.listLanguageSpans", json!({})).unwrap();
    assert_eq!(after_doc.data["mainLanguage"], "pt-BR");
}

#[test]
fn toggle_language_tags_updates_session_and_command_result() {
    let mut s = EditorSession::new_blank(SessionConfig::default()).unwrap();
    assert!(!s.show_language_tags());
    let toggled = exec(&mut s, "view.toggleLanguageTags", json!({})).unwrap();
    assert_eq!(toggled.data["showLanguageTags"], true);
    assert!(s.show_language_tags());
}
