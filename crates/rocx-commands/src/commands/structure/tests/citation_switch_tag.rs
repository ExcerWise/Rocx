use super::*;

#[test]
fn citation_switch_before_tag_and_bibliographies_gallery_parity() {
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}">
                <w:body>
                    <w:p>
                        <w:r><w:t xml:space="preserve">Lead keyword </w:t></w:r>
                        <w:fldSimple w:instr=" CITATION \l 1033 Alpha19 "><w:r><w:t>[?]</w:t></w:r></w:fldSimple>
                        <w:r><w:t xml:space="preserve"> and </w:t></w:r>
                        <w:fldSimple w:instr=" CITATION \p &quot;4&quot; \l 1033 \t Beta20 "><w:r><w:t>[?]</w:t></w:r></w:fldSimple>
                    </w:p>
                    <w:sdt>
                        <w:sdtPr><w:id w:val="201"/><w:docPartObj><w:docPartGallery w:val="Bibliographies"/></w:docPartObj></w:sdtPr>
                        <w:sdtContent>
                            <w:p><w:pPr><w:pStyle w:val="BibliographyHeading"/></w:pPr><w:r><w:t>Works Cited</w:t></w:r></w:p>
                            <w:p><w:r><w:t>keyword stale entry</w:t></w:r></w:p>
                        </w:sdtContent>
                    </w:sdt>
                    <w:sdt>
                        <w:sdtPr><w:id w:val="202"/></w:sdtPr>
                        <w:sdtContent>
                            <w:p><w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText xml:space="preserve"> BIBLIOGRAPHY </w:instrText></w:r><w:r><w:fldChar w:fldCharType="separate"/></w:r><w:r><w:t>keyword empty bib</w:t></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r></w:p>
                        </w:sdtContent>
                    </w:sdt>
                </w:body>
            </w:document>"#
    );
    let ct = format!(
        r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/></Types>"#
    );
    let root_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="r1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="r2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/></Relationships>"#
    );
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style></w:styles>"#
    );
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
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
    for (tag, last, title, year) in [
        ("Beta20", "Beta", "Second Paper", "2020"),
        ("Alpha19", "Alpha", "First Paper", "2019"),
    ] {
        exec(
            &mut session,
            "bibliography.upsertSource",
            json!({
                "tag": tag,
                "sourceType": "Book",
                "title": title,
                "authors": [{ "first": "A", "last": last }],
                "year": year,
            }),
        )
        .unwrap();
    }
    exec(
        &mut session,
        "bibliography.setStyle",
        json!({ "style": "ieee" }),
    )
    .unwrap();

    let dir = temp_master_dir("conc_bib_plural");
    let conc_path = dir.join("conc.txt");
    std::fs::write(&conc_path, "keyword\tIndex:Keyword\n").unwrap();
    let conc_res = exec(
        &mut session,
        "index.applyConcordance",
        json!({ "path": conc_path.to_string_lossy() }),
    )
    .unwrap();
    assert_eq!(
        conc_res.data["markedCount"],
        json!(1),
        "concordance must mark body intro once and skip both Bibliographies gallery SDT and BIBLIOGRAPHY-instr SDT"
    );

    exec(&mut session, "fields.updateAll", json!({})).unwrap();
    let body_sdts: Vec<_> = session.package().main_part().root.children[0]
        .as_element()
        .unwrap()
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .filter(|e| e.is_wml("sdt"))
        .map(|e| e.id)
        .collect();
    let plural_texts =
        extract_sdt_content_paragraph_texts(session.package().main_part(), body_sdts[0]);
    assert!(
        plural_texts
            .iter()
            .any(|t| t.starts_with("[1]") && t.contains("First Paper")),
        "Bibliographies gallery SDT must update via fields.updateAll: {plural_texts:?}"
    );
    assert!(
        plural_texts
            .iter()
            .any(|t| t.starts_with("[2]") && t.contains("Second Paper")),
        "Bibliographies gallery SDT must order cited sources [1],[2]: {plural_texts:?}"
    );

    // Verify bibliography.updateBibliography also handles docPartGallery="Bibliographies".
    exec(
        &mut session,
        "bibliography.upsertSource",
        json!({
            "tag": "Alpha19",
            "sourceType": "Book",
            "title": "First Paper Rev2",
            "authors": [{ "first": "A", "last": "Alpha" }],
            "year": "2019",
        }),
    )
    .unwrap();
    let bib_upd = exec(&mut session, "bibliography.updateBibliography", json!({})).unwrap();
    assert!(bib_upd.data["updatedCount"].as_u64().unwrap_or(0) >= 1);
    let plural_texts2 =
        extract_sdt_content_paragraph_texts(session.package().main_part(), body_sdts[0]);
    assert!(
        plural_texts2.iter().any(|t| t.contains("First Paper Rev2")),
        "bibliography.updateBibliography must update Bibliographies gallery SDT: {plural_texts2:?}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn fields_update_all_skips_locked_revision_and_forms_protected_targets_while_updating_unlocked() {
    let rels_ns = rocx_store::RELS_NS;
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:r="{rels_ns}">
                <w:body>
                    <w:p>
                        <w:bookmarkStart w:id="10" w:name="TargetBm"/><w:r><w:t>Fresh Target</w:t></w:r><w:bookmarkEnd w:id="10"/>
                        <w:r><w:xe w:val="Alpha"/></w:r>
                    </w:p>
                    <w:p>
                        <w:fldSimple w:instr=" REF TargetBm "><w:r><w:t>Sec1StaleRef</w:t></w:r></w:fldSimple>
                    </w:p>
                    <w:tbl>
                        <w:tblGrid><w:gridCol w:w="2400"/><w:gridCol w:w="2400"/></w:tblGrid>
                        <w:tr>
                            <w:tc><w:p><w:r><w:t>10</w:t></w:r></w:p></w:tc>
                            <w:tc><w:p><w:fldSimple w:instr=" =A1*2 "><w:r><w:t>0</w:t></w:r></w:fldSimple></w:p></w:tc>
                        </w:tr>
                    </w:tbl>
                    <w:sdt>
                        <w:sdtPr><w:id w:val="301"/><w:docPartObj><w:docPartGallery w:val="Table of Contents"/></w:docPartObj></w:sdtPr>
                        <w:sdtContent><w:p><w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText xml:space="preserve"> TOC \o &quot;1-3&quot; </w:instrText></w:r><w:r><w:fldChar w:fldCharType="separate"/></w:r><w:r><w:t>Sec1StaleToc</w:t></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r></w:p></w:sdtContent>
                    </w:sdt>
                    <w:p><w:pPr><w:sectPr/></w:pPr></w:p>

                    <w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:t>Sec2 Heading</w:t></w:r></w:p>
                    <w:p>
                        <w:fldSimple w:instr=" REF TargetBm "><w:r><w:t>Sec2StaleRef</w:t></w:r></w:fldSimple>
                    </w:p>
                    <w:p>
                        <w:sdt>
                            <w:sdtPr><w:id w:val="302"/><w:lock w:val="contentLocked"/></w:sdtPr>
                            <w:sdtContent><w:fldSimple w:instr=" REF TargetBm "><w:r><w:t>LockedInlineRef</w:t></w:r></w:fldSimple></w:sdtContent>
                        </w:sdt>
                        <w:ins w:id="88" w:author="Ed" w:date="2026-01-01T00:00:00Z">
                            <w:fldSimple w:instr=" REF TargetBm "><w:r><w:t>RevInlineRef</w:t></w:r></w:fldSimple>
                        </w:ins>
                    </w:p>
                    <w:tbl>
                        <w:tblGrid><w:gridCol w:w="2400"/><w:gridCol w:w="2400"/></w:tblGrid>
                        <w:tr>
                            <w:tc><w:p><w:r><w:t>7</w:t></w:r></w:p></w:tc>
                            <w:tc><w:p><w:fldSimple w:instr=" =A1*3 "><w:r><w:t>0</w:t></w:r></w:fldSimple></w:p></w:tc>
                        </w:tr>
                    </w:tbl>
                    <w:tbl>
                        <w:tblGrid><w:gridCol w:w="2400"/><w:gridCol w:w="2400"/></w:tblGrid>
                        <w:tr>
                            <w:tc><w:p><w:r><w:t>7</w:t></w:r></w:p></w:tc>
                            <w:tc><w:p><w:sdt><w:sdtPr><w:id w:val="303"/><w:lock w:val="sdtLocked"/></w:sdtPr><w:sdtContent><w:r><w:t>9</w:t></w:r></w:sdtContent></w:sdt><w:fldSimple w:instr=" =A1*4 "><w:r><w:t>0</w:t></w:r></w:fldSimple></w:p></w:tc>
                        </w:tr>
                    </w:tbl>
                    <w:sdt>
                        <w:sdtPr><w:id w:val="304"/><w:lock w:val="contentLocked"/><w:docPartObj><w:docPartGallery w:val="Table of Contents"/></w:docPartObj></w:sdtPr>
                        <w:sdtContent><w:p><w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText xml:space="preserve"> TOC \o &quot;1-3&quot; </w:instrText></w:r><w:r><w:fldChar w:fldCharType="separate"/></w:r><w:r><w:t>LockedToc</w:t></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r></w:p></w:sdtContent>
                    </w:sdt>
                    <w:sdt>
                        <w:sdtPr><w:id w:val="305"/><w:docPartObj><w:docPartGallery w:val="Table of Contents"/></w:docPartObj></w:sdtPr>
                        <w:sdtContent><w:p><w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText xml:space="preserve"> TOC \o &quot;1-3&quot; </w:instrText></w:r><w:r><w:fldChar w:fldCharType="separate"/></w:r><w:r><w:t>UnlockedToc</w:t></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r></w:p></w:sdtContent>
                    </w:sdt>
                    <w:sdt>
                        <w:sdtPr><w:id w:val="306"/><w:docPartObj><w:docPartGallery w:val="Index"/></w:docPartObj></w:sdtPr>
                        <w:sdtContent><w:p><w:ins w:id="89" w:author="Ed" w:date="2026-01-01T00:00:00Z"><w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText xml:space="preserve"> INDEX \c &quot;2&quot; \h &quot;A&quot; </w:instrText></w:r><w:r><w:fldChar w:fldCharType="separate"/></w:r><w:r><w:t>RevIndex</w:t></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r></w:ins></w:p></w:sdtContent>
                    </w:sdt>
                    <w:sdt>
                        <w:sdtPr><w:id w:val="307"/><w:docPartObj><w:docPartGallery w:val="Index"/></w:docPartObj></w:sdtPr>
                        <w:sdtContent><w:p><w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText xml:space="preserve"> INDEX \c &quot;2&quot; \h &quot;A&quot; </w:instrText></w:r><w:r><w:fldChar w:fldCharType="separate"/></w:r><w:r><w:t>UnlockedIndex</w:t></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r></w:p></w:sdtContent>
                    </w:sdt>
                    <w:sectPr><w:headerReference w:type="default" r:id="r3"/><w:formProt w:val="0"/></w:sectPr>
                </w:body>
            </w:document>"#
    );
    let hdr = format!(
        r#"<w:hdr xmlns:w="{WML_NS}"><w:p><w:fldSimple w:instr=" REF TargetBm "><w:r><w:t>HdrFormsProtected</w:t></w:r></w:fldSimple></w:p></w:hdr>"#
    );
    let ct = format!(
        r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/><Override PartName="/word/header1.xml" ContentType="{}"/></Types>"#,
        rocx_store::CONTENT_TYPE_HEADER
    );
    let root_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="r1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="r2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/><Relationship Id="r3" Type="{}" Target="header1.xml"/></Relationships>"#,
        rocx_store::REL_TYPE_HEADER
    );
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style><w:style w:type="paragraph" w:styleId="Heading1"><w:name w:val="heading 1"/><w:pPr><w:outlineLvl w:val="0"/></w:pPr></w:style></w:styles>"#
    );
    let settings = format!(
        r#"<w:settings xmlns:w="{WML_NS}"><w:documentProtection w:edit="forms" w:enforcement="1"/></w:settings>"#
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
    let pkg = OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT)
        .unwrap()
        .0;
    let mut session = EditorSession::from_package(pkg, None, SessionConfig::default()).unwrap();
    let part_id = session.package().main_part_id().clone();
    // Place selection inside unprotected Section 2 (`Sec2 Heading`).
    let sec2_p = session
        .store()
        .body()
        .index()
        .paragraphs()
        .iter()
        .copied()
        .find(|&pid| {
            rocx_store::ops::find_element_in_part(session.package().main_part(), pid)
                .is_some_and(|e| super::super::project_final_paragraph_text(e) == "Sec2 Heading")
        })
        .unwrap();
    session
        .set_selection(DocumentSelection::collapsed(
            StoryScope::Body,
            CaretPosition {
                part_id,
                paragraph_id: sec2_p,
                utf16_offset: 0,
            },
        ))
        .unwrap();

    exec(&mut session, "fields.updateAll", json!({})).expect(
        "fields.updateAll must skip locked/revision/Forms targets and update unlocked Sec2",
    );

    let body_xml =
        String::from_utf8(rocx_store::serialize_ooxml_part(session.package().main_part()).unwrap())
            .unwrap();
    // Sec1 (Forms-protected) stayed untouched.
    assert!(body_xml.contains("Sec1StaleRef"));
    assert!(body_xml.contains("Sec1StaleToc"));
    // Sec2 locked/revision targets stayed untouched.
    assert!(body_xml.contains("LockedInlineRef"));
    assert!(body_xml.contains("RevInlineRef"));
    assert!(body_xml.contains("LockedToc"));
    assert!(body_xml.contains("RevIndex"));
    // Sec2 unlocked targets updated!
    assert!(!body_xml.contains("Sec2StaleRef"));
    assert!(body_xml.contains("Fresh Target"));
    assert!(!body_xml.contains("UnlockedToc"));
    assert!(!body_xml.contains("UnlockedIndex"));
    assert!(body_xml.contains(">21<"));
    // Header (Forms-protected) stayed untouched.
    let hdr_part = super::super::story_part(
        session.package(),
        &StoryScope::HeaderFooter {
            rel_id: "r3".to_owned(),
        },
    )
    .unwrap();
    let hdr_xml = String::from_utf8(rocx_store::serialize_ooxml_part(hdr_part).unwrap()).unwrap();
    assert!(hdr_xml.contains("HdrFormsProtected"));
}

#[test]
fn cross_story_update_all_and_insert_cross_reference_commit_atomically() {
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:r="{}">
                <w:body>
                    <w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:t>Unbookmarked Heading</w:t></w:r></w:p>
                    <w:p><w:bookmarkStart w:id="1" w:name="BmA"/><w:r><w:t>ValueA</w:t></w:r><w:bookmarkEnd w:id="1"/></w:p>
                    <w:p><w:fldSimple w:instr=" REF BmA "><w:r><w:t>StaleBody</w:t></w:r></w:fldSimple></w:p>
                    <w:sectPr><w:headerReference w:type="default" r:id="r3"/></w:sectPr>
                </w:body>
            </w:document>"#,
        rocx_store::RELS_NS
    );
    let hdr = format!(
        r#"<w:hdr xmlns:w="{WML_NS}">
                <w:p><w:fldSimple w:instr=" REF BmA "><w:r><w:t>StaleHdr</w:t></w:r></w:fldSimple></w:p>
                <w:p><w:ins w:id="7" w:author="Ed" w:date="2026-01-01T00:00:00Z"><w:r><w:t>RevHdr</w:t></w:r></w:ins></w:p>
            </w:hdr>"#
    );
    let ct = format!(
        r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/><Override PartName="/word/header1.xml" ContentType="{}"/></Types>"#,
        rocx_store::CONTENT_TYPE_HEADER
    );
    let root_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="r1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="r2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/><Relationship Id="r3" Type="{}" Target="header1.xml"/></Relationships>"#,
        rocx_store::REL_TYPE_HEADER
    );
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style><w:style w:type="paragraph" w:styleId="Heading1"><w:name w:val="heading 1"/><w:pPr><w:outlineLvl w:val="0"/></w:pPr></w:style></w:styles>"#
    );
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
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
    let pkg = OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT)
        .unwrap()
        .0;
    let mut session = EditorSession::from_package(pkg, None, SessionConfig::default()).unwrap();

    let body_heading_id = session.store().body().index().paragraphs()[0];
    let hdr_scope = StoryScope::HeaderFooter {
        rel_id: "r3".to_owned(),
    };
    let (hdr_part_id, hdr_part) =
        super::super::story_part_and_id(session.package(), &hdr_scope).unwrap();
    let hdr_paras: Vec<_> = hdr_part
        .root
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .filter(|e| e.kind == rocx_store::NodeKind::Paragraph)
        .map(|e| e.id)
        .collect();
    let hdr_editable_p = hdr_paras[0];
    let hdr_rev_p = hdr_paras[1];

    // 1. Cross-story insert.crossReference from revision-marked Header paragraph to unbookmarked Body heading:
    // must fail AND roll back Body bookmark creation atomically!
    session
        .set_selection(DocumentSelection::collapsed(
            hdr_scope.clone(),
            CaretPosition {
                part_id: hdr_part_id.clone(),
                paragraph_id: hdr_rev_p,
                utf16_offset: 0,
            },
        ))
        .unwrap();
    let pkg_before_fail = session.package().clone();
    let rev_before_fail = session.store().revision();
    assert!(
        exec(
            &mut session,
            "insert.crossReference",
            json!({ "targetKind": "heading", "paragraphId": body_heading_id.0 }),
        )
        .is_err()
    );
    assert_eq!(
        session.package(),
        &pkg_before_fail,
        "failed cross-story insert.crossReference must NOT leave orphaned bookmark in Body"
    );
    assert_eq!(session.store().revision(), rev_before_fail);
    assert!(session.undo().is_none());

    // 2. Valid cross-story insert.crossReference from editable Header paragraph undoes atomically in one step.
    session
        .set_selection(DocumentSelection::collapsed(
            hdr_scope.clone(),
            CaretPosition {
                part_id: hdr_part_id,
                paragraph_id: hdr_editable_p,
                utf16_offset: 0,
            },
        ))
        .unwrap();
    exec(
        &mut session,
        "insert.crossReference",
        json!({ "targetKind": "heading", "paragraphId": body_heading_id.0 }),
    )
    .expect("valid cross-story insert.crossReference");
    assert!(
        session.store().body().index().bookmarks().len() > 1,
        "Body must receive _Ref bookmark"
    );
    session.undo().expect("single atomic undo");
    assert_eq!(
        session.package(),
        &pkg_before_fail,
        "single undo must revert both Header field and Body bookmark"
    );

    // 3. Cross-story fields.updateAll updates both Body and Header and undoes atomically in one step.
    exec(&mut session, "fields.updateAll", json!({})).expect("cross-story fields.updateAll");
    let body_xml =
        String::from_utf8(rocx_store::serialize_ooxml_part(session.package().main_part()).unwrap())
            .unwrap();
    let hdr_xml = String::from_utf8(
        rocx_store::serialize_ooxml_part(
            super::super::story_part(session.package(), &hdr_scope).unwrap(),
        )
        .unwrap(),
    )
    .unwrap();
    assert!(!body_xml.contains("StaleBody"));
    assert!(!hdr_xml.contains("StaleHdr"));
    session.undo().expect("single atomic undo for updateAll");
    assert_eq!(session.package(), &pkg_before_fail);
    session.redo().expect("single atomic redo for updateAll");
    let hdr_xml_redo = String::from_utf8(
        rocx_store::serialize_ooxml_part(
            super::super::story_part(session.package(), &hdr_scope).unwrap(),
        )
        .unwrap(),
    )
    .unwrap();
    assert!(!hdr_xml_redo.contains("StaleHdr"));

    // 4. Direct multi-story failure in commit_per_story_field_ops rolls back Body completely.
    session.undo().expect("undo back to initial");
    let pkg_before_partial = session.package().clone();
    let rev_before_partial = session.store().revision();
    let body_fld_id = session.store().body().index().paragraphs()[2];
    let body_fld_node =
        rocx_store::ops::find_element_in_part(session.package().main_part(), body_fld_id)
            .unwrap()
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.kind == rocx_store::NodeKind::FldSimple)
            .unwrap()
            .id;
    let fail_err = super::super::commit_per_story_field_ops(
        &mut session,
        vec![
            (
                StoryScope::Body,
                vec![rocx_store::TreeDocOp::SetFieldResult {
                    field_start_id: body_fld_node,
                    result: "ShouldRollBack".to_owned(),
                }],
            ),
            (
                hdr_scope,
                vec![rocx_store::TreeDocOp::SetFieldResult {
                    field_start_id: rocx_contracts::NodeId(999_999),
                    result: "Nope".to_owned(),
                }],
            ),
        ],
    )
    .unwrap_err();
    assert!(matches!(
        fail_err,
        CommandError::Rejected(rocx_store::StoreRejection::NodeNotFound)
    ));
    assert_eq!(
        session.package(),
        &pkg_before_partial,
        "failed multi-story field commit must roll back Body mutation atomically"
    );
    assert_eq!(session.store().revision(), rev_before_partial);
    assert!(session.undo().is_none());
}

#[test]
fn image_effects_and_compress_commands_round_trip_and_skip_svg() {
    use base64::Engine as _;

    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    let png1 = make_test_noisy_png(240, 240, 1);
    let png2 = make_test_noisy_png(240, 240, 7);
    let svg_bytes =
            br#"<svg xmlns="http://www.w3.org/2000/svg" width="40" height="40"><rect width="40" height="40" fill="blue"/></svg>"#;

    let insert_img = |s: &mut EditorSession, bytes: &[u8], ct: &str| {
        exec(
            s,
            "image.insert",
            json!({
                "bytesBase64": base64::engine::general_purpose::STANDARD.encode(bytes),
                "contentType": ct,
                "widthEmu": 914_400,
                "heightEmu": 914_400,
            }),
        )
        .unwrap()
        .data["drawingId"]
            .as_u64()
            .unwrap()
    };
    let d1 = insert_img(&mut session, &png1, "image/png");
    let _d2 = insert_img(&mut session, &png2, "image/png");
    let d_svg = insert_img(&mut session, svg_bytes, "image/svg+xml");

    verify_effects_round_trip(&mut session, d1);

    let svg_out = exec(
        &mut session,
        "image.compress",
        json!({ "drawingId": d_svg, "preset": "email96" }),
    )
    .expect("skip svg compress");
    assert!(!svg_out.changed);
    assert_eq!(svg_out.data["compressedCount"].as_u64(), Some(0));
    assert_eq!(svg_out.data["skippedSvgCount"].as_u64(), Some(1));

    let pkg_before_compress = session.package().clone();
    let comp_out = exec(
        &mut session,
        "image.compress",
        json!({
            "drawingId": d1,
            "preset": "email96",
            "jpegQuality": 75,
            "format": "jpeg",
            "deleteCroppedAreas": true,
            "applyToAll": true,
        }),
    )
    .expect("compress all");
    assert!(comp_out.changed);
    assert_eq!(comp_out.data["compressedCount"].as_u64(), Some(2));
    assert_eq!(comp_out.data["skippedSvgCount"].as_u64(), Some(1));
    assert!(comp_out.data["savedBytes"].as_u64().unwrap() > 0);
    assert_ne!(session.package(), &pkg_before_compress);

    session.undo().expect("atomic undo of multi-image compress");
    assert_eq!(session.package(), &pkg_before_compress);
}

#[test]
fn image_insert_and_compress_jxl_with_selectable_rates_and_undo() {
    use base64::Engine as _;
    use rocx_contracts::{ImageCompressionFormat, ImageCompressionPreset};

    use crate::{ImageCompressPlanOptions, preview_image_compression};

    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    let png_src = make_test_noisy_png(256, 256, 13);

    // Insert a real JXL image (compressed from PNG) and confirm image.insert probes it cleanly.
    let jxl_seed = rocx_paint_ir::compress_raster_image(
        &png_src,
        &rocx_paint_ir::ImageCompressionOptions {
            target_ppi: None,
            format: ImageCompressionFormat::Jxl,
            jxl_quality: Some(80),
            ..rocx_paint_ir::ImageCompressionOptions::default()
        },
    )
    .expect("encode seed jxl");
    let jxl_insert = exec(
        &mut session,
        "image.insert",
        json!({
            "bytesBase64": base64::engine::general_purpose::STANDARD.encode(&jxl_seed.bytes),
            "contentType": "image/jxl",
        }),
    )
    .expect("insert jxl image without explicit emu");
    assert!(jxl_insert.changed);
    assert!(
        session
            .package()
            .raw_parts()
            .keys()
            .any(|id| id.as_str().ends_with(".jxl"))
    );

    // Compress a PNG drawing to JXL with selectable compression rates.
    let mut s_rates = EditorSession::new_blank(SessionConfig::default()).unwrap();
    let d_png = exec(
        &mut s_rates,
        "image.insert",
        json!({
            "bytesBase64": base64::engine::general_purpose::STANDARD.encode(&png_src),
            "contentType": "image/png",
            "widthEmu": 914_400,
            "heightEmu": 914_400,
        }),
    )
    .expect("insert png")
    .data["drawingId"]
        .as_u64()
        .unwrap();

    let preview_compact = preview_image_compression(
        &s_rates,
        ImageCompressPlanOptions {
            preset: ImageCompressionPreset::Print220,
            custom_ppi: None,
            jpeg_quality: 85,
            jxl_quality: Some(45),
            format: ImageCompressionFormat::Jxl,
            delete_cropped_areas: false,
            apply_to_all: true,
        },
    )
    .expect("preview jxl 45");
    let preview_high = preview_image_compression(
        &s_rates,
        ImageCompressPlanOptions {
            preset: ImageCompressionPreset::Print220,
            custom_ppi: None,
            jpeg_quality: 85,
            jxl_quality: Some(90),
            format: ImageCompressionFormat::Jxl,
            delete_cropped_areas: false,
            apply_to_all: true,
        },
    )
    .expect("preview jxl 90");
    assert_eq!(preview_compact.target_count, 1);
    assert_eq!(preview_high.target_count, 1);
    assert!(
        preview_compact.compressed_bytes < preview_high.compressed_bytes,
        "compact JXL ({}) should be smaller than high-quality JXL ({})",
        preview_compact.compressed_bytes,
        preview_high.compressed_bytes
    );

    // Conflicting jxlLossless + jxlQuality < 100 must be rejected.
    assert!(
        exec(
            &mut s_rates,
            "image.compress",
            json!({
                "drawingId": d_png,
                "format": "jxl",
                "jxlLossless": true,
                "jxlQuality": 70,
            }),
        )
        .is_err()
    );

    // Execute JXL compression at rate 55 and verify parity with preview + undo.
    let pkg_before = s_rates.package().clone();
    let comp = exec(
        &mut s_rates,
        "image.compress",
        json!({
            "drawingId": d_png,
            "preset": "print220",
            "format": "jxl",
            "jxlQuality": 55,
        }),
    )
    .expect("compress png to jxl");
    assert!(comp.changed);
    assert_eq!(comp.data["compressedCount"].as_u64(), Some(1));
    let jxl_part = s_rates
        .package()
        .raw_parts()
        .keys()
        .find(|id| id.as_str().ends_with(".jxl"))
        .cloned()
        .expect("compressed .jxl media part");
    assert_eq!(
        s_rates.package().content_types().resolve(jxl_part.as_str()),
        Some("image/jxl")
    );

    s_rates.undo().expect("undo jxl compression");
    assert_eq!(s_rates.package(), &pkg_before);

    // Lossless JXL mode (jxlLossless: true) is accepted cleanly.
    let lossless = exec(
        &mut s_rates,
        "image.compress",
        json!({
            "drawingId": d_png,
            "preset": "print220",
            "format": "jxl",
            "jxlLossless": true,
        }),
    )
    .expect("lossless jxl compress command executes cleanly");
    assert!(lossless.data["compressedCount"].as_u64().is_some());
}

#[test]
fn compress_apply_to_all_and_preview_skip_locked_tracked_and_forms_protected_drawings() {
    let png_big = make_test_noisy_png(240, 240, 11);
    verify_sdt_and_tracked_skip(&png_big);
    verify_forms_protection_skip(&png_big);
}
