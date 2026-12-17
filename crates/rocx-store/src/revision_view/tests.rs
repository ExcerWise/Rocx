use rocx_contracts::{PartId, ResourceLimits};

use super::{
    DocumentProtectionEdit, list_comments, paragraph_has_revision_markup,
    paragraph_touches_revision_span, project_final_paragraph_text, read_document_protection,
    read_tracking_settings,
};
use crate::namespaces::{OPC_CONTENT_TYPES_NS, OPC_RELS_NS, W14_NS, W15_NS, WML_NS};
use crate::opc::{
    CONTENT_TYPE_COMMENTS, CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS,
    REL_TYPE_COMMENTS, REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_SETTINGS, write_zip_deterministic,
};
use crate::package::OoxmlPackage;
use crate::tree::{NodeKind, OoxmlNode};

#[test]
fn revision_view_projects_final_text_and_reads_tracking_and_protection() {
    let ct = format!(
        r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/></Types>"#
    );
    let root_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/></Relationships>"#
    );
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p><w:r><w:t xml:space="preserve">Hello </w:t></w:r><w:ins w:id="1" w:author="A"><w:r><w:t xml:space="preserve">new </w:t></w:r></w:ins><w:del w:id="2" w:author="A"><w:r><w:delText xml:space="preserve">old </w:delText></w:r></w:del><w:r><w:t>world</w:t></w:r></w:p></w:body></w:document>"#
    );
    let settings = format!(
        r#"<w:settings xmlns:w="{WML_NS}"><w:trackRevisions/><w:documentProtection w:edit="readOnly" w:enforcement="1"/></w:settings>"#
    );
    let bytes = write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), doc.as_bytes()),
        ("word/settings.xml".to_owned(), settings.as_bytes()),
    ])
    .unwrap();

    let (pkg, _) = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).unwrap();
    let body = pkg.main_part().root.children[0].as_element().unwrap();
    let para = body.children[0].as_element().unwrap();

    assert_eq!(project_final_paragraph_text(para), "Hello new world");
    assert!(paragraph_has_revision_markup(para));
    assert!(paragraph_touches_revision_span(para, 6, 10));
    assert!(!paragraph_touches_revision_span(para, 11, 15));
    assert!(read_tracking_settings(&pkg).track_revisions);

    let prot = read_document_protection(&pkg);
    assert!(prot.enforced);
    assert_eq!(prot.edit, DocumentProtectionEdit::ReadOnly);

    // Save/reopen preserves all revision XML losslessly.
    let saved = pkg.to_bytes().unwrap();
    let (reopened, _) = OoxmlPackage::from_bytes(&saved, &ResourceLimits::DEFAULT).unwrap();
    let reopened_para = reopened.main_part().root.children[0]
        .as_element()
        .unwrap()
        .children[0]
        .as_element()
        .unwrap();
    assert_eq!(
        project_final_paragraph_text(reopened_para),
        "Hello new world"
    );
    assert!(paragraph_has_revision_markup(reopened_para));
}

#[test]
fn reads_onoff_disable_values_and_threaded_comments() {
    let ct = format!(
        r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/><Override PartName="/word/comments.xml" ContentType="{CONTENT_TYPE_COMMENTS}"/></Types>"#
    );
    let root_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/><Relationship Id="rId2" Type="{REL_TYPE_COMMENTS}" Target="comments.xml"/></Relationships>"#
    );
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p><w:commentRangeStart w:id="1"/><w:r><w:t>Body</w:t></w:r><w:commentRangeEnd w:id="1"/><w:r><w:commentReference w:id="1"/><w:commentReference w:id="2"/></w:r></w:p></w:body></w:document>"#
    );
    let settings = format!(
        r#"<w:settings xmlns:w="{WML_NS}"><w:trackRevisions w:val="0"/><w:documentProtection w:edit="forms" w:enforcement="off" w:hash="abcd"/></w:settings>"#
    );
    let comments = format!(
        r#"<w:comments xmlns:w="{WML_NS}" xmlns:w14="{W14_NS}"><w:comment w:id="1" w:author="Alice" w:initials="A"><w:p w14:paraId="00000010"><w:r><w:t>Root remark</w:t></w:r></w:p></w:comment><w:comment w:id="2" w:author="Bob"><w:p w14:paraId="00000020"><w:r><w:t>Reply text</w:t></w:r></w:p></w:comment></w:comments>"#
    );
    let comments_ext = format!(
        r#"<w15:commentsEx xmlns:w15="{W15_NS}"><w15:commentEx w15:paraId="00000020" w15:paraIdParent="00000010" w15:done="1"/></w15:commentsEx>"#
    );
    let bytes = write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), doc.as_bytes()),
        ("word/settings.xml".to_owned(), settings.as_bytes()),
        ("word/comments.xml".to_owned(), comments.as_bytes()),
        (
            "word/commentsExtended.xml".to_owned(),
            comments_ext.as_bytes(),
        ),
    ])
    .unwrap();

    let (pkg, _) = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).unwrap();
    let tracking = read_tracking_settings(&pkg);
    assert!(!tracking.track_revisions);
    let prot = read_document_protection(&pkg);
    assert_eq!(prot.edit, DocumentProtectionEdit::Forms);
    assert!(!prot.enforced);
    assert!(prot.password);

    let list = list_comments(&pkg);
    assert_eq!(list.len(), 2);
    assert_eq!(list[0].id, "1");
    assert_eq!(list[0].author, "Alice");
    assert_eq!(list[0].initials.as_deref(), Some("A"));
    assert_eq!(list[0].text, "Root remark");
    assert!(!list[0].done);
    assert_eq!(
        list[0].anchored_part,
        Some(PartId::new("word/document.xml").unwrap())
    );

    assert_eq!(list[1].id, "2");
    assert_eq!(list[1].parent_comment_id.as_deref(), Some("1"));
    assert!(list[1].done);
}

#[test]
fn touches_revision_span_covers_del_move_and_rpr_change() {
    let ct = format!(
        r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/></Types>"#
    );
    let root_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    // Offsets in final ("No Markup") text:
    // "AA" -> [0, 2)
    // <w:del>"gone"</w:del> -> [2, 2) (collapsed in final)
    // "BB" -> [2, 4)
    // <w:moveFrom>"moved"</w:moveFrom> -> [4, 4) (collapsed in final)
    // <w:moveTo>"dest"</w:moveTo> -> [4, 8)
    // "CC" -> [8, 10)
    // <w:r><w:rPr><w:b/><w:rPrChange w:id="9" w:author="A"><w:rPr/></w:rPrChange></w:rPr><w:t>DD</w:t></w:r> -> [10, 12)
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p>
                <w:r><w:t>AA</w:t></w:r>
                <w:del w:id="1" w:author="A"><w:r><w:delText>gone</w:delText></w:r></w:del>
                <w:r><w:t>BB</w:t></w:r>
                <w:moveFrom w:id="2" w:author="A"><w:r><w:delText>moved</w:delText></w:r></w:moveFrom>
                <w:moveTo w:id="3" w:author="A"><w:r><w:t>dest</w:t></w:r></w:moveTo>
                <w:r><w:t>CC</w:t></w:r>
                <w:r><w:rPr><w:b/><w:rPrChange w:id="4" w:author="A"><w:rPr/></w:rPrChange></w:rPr><w:t>DD</w:t></w:r>
            </w:p></w:body></w:document>"#
    );
    let bytes = write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        ("word/document.xml".to_owned(), doc.as_bytes()),
    ])
    .unwrap();

    let (pkg, _) = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).unwrap();
    let body = pkg.main_part().root.children[0].as_element().unwrap();
    let para = body.children[0].as_element().unwrap();

    assert_eq!(project_final_paragraph_text(para), "AABBdestCCDD");
    assert!(paragraph_has_revision_markup(para));

    // Clean region "AA" [0, 1] does not touch <w:del> at cursor 2.
    assert!(!paragraph_touches_revision_span(para, 0, 1));
    // Collapsed cursor exactly on <w:del> (offset 2) touches it; straddling [1, 3] touches it.
    assert!(paragraph_touches_revision_span(para, 2, 2));
    assert!(paragraph_touches_revision_span(para, 1, 3));
    // Clean midpoint [3, 3] inside "BB" does not touch <w:del> (2) or <w:moveFrom>/<w:moveTo> (4).
    assert!(!paragraph_touches_revision_span(para, 3, 3));
    // Spanning across <w:moveFrom> at 4..4 and into <w:moveTo> [4, 8) touches revision span.
    assert!(paragraph_touches_revision_span(para, 4, 4));
    assert!(paragraph_touches_revision_span(para, 5, 6));
    // Strictly inside clean "CC" [8, 10): [8, 9] touches <w:moveTo> end (cursor 8? Open vs closed: 8 is s_end of moveTo!).
    assert!(!paragraph_touches_revision_span(para, 9, 9));
    // Run formatting revision <w:rPrChange> on "DD" [10, 12).
    assert!(paragraph_touches_revision_span(para, 10, 12));
    assert!(paragraph_touches_revision_span(para, 11, 11));
}

#[test]
fn final_text_and_revision_span_stay_aligned_across_note_soft_hyphen_and_demoted_run() {
    let ct = format!(
        r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/></Types>"#
    );
    let root_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p>
                <w:r><w:t>A</w:t><w:footnoteReference w:id="1"/><w:softHyphen/><w:t>B</w:t></w:r>
                <w:r><w:t>C</w:t></w:r>
                <w:ins w:id="2" w:author="A"><w:r><w:t>NEW</w:t></w:r></w:ins>
                <w:r><w:rPr><w:b/><w:rPrChange w:id="3" w:author="A"><w:rPr/></w:rPrChange></w:rPr><w:t>DE</w:t></w:r>
                <w:r><w:t>Z</w:t></w:r>
            </w:p></w:body></w:document>"#
    );
    let bytes = write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        ("word/document.xml".to_owned(), doc.as_bytes()),
    ])
    .unwrap();

    let (pkg, _) = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).unwrap();
    let body = pkg.main_part().root.children[0].as_element().unwrap();
    let raw_para = body.children[0].as_element().unwrap();

    // Demote the clean "C" run and the formatted "DE" run to NodeKind::Generic w:r.
    let mut children = raw_para.children.to_vec();
    let run_c = children[1].as_element().unwrap();
    children[1] = OoxmlNode::Element(
        run_c.with_kind_and_children(NodeKind::Generic, run_c.children.to_vec()),
    );
    let run_de = children[3].as_element().unwrap();
    children[3] = OoxmlNode::Element(
        run_de.with_kind_and_children(NodeKind::Generic, run_de.children.to_vec()),
    );
    let para = raw_para.with_children(children);

    // Final text:
    // "A" (0..1) + NoteReference \u{FFFC} (1..2) + softHyphen \u{00AD} (2..3) + "B" (3..4)
    // + demoted w:r "C" (4..5) + <w:ins>"NEW"</w:ins> (5..8)
    // + demoted w:r(rPrChange) "DE" (8..10) + "Z" (10..11)
    let projected = project_final_paragraph_text(&para);
    assert_eq!(projected, "A\u{FFFC}\u{00AD}BCNEWDEZ");

    let new_start_utf16 = projected[..projected.find("NEW").unwrap()]
        .encode_utf16()
        .count();
    assert_eq!(new_start_utf16, 5);

    // Before <w:ins> does not shift into the clean prefix [0, 5) or [4, 4].
    assert!(!paragraph_touches_revision_span(&para, 0, 4));
    assert!(!paragraph_touches_revision_span(&para, 4, 4));
    // Exact start and interior of <w:ins> [5, 8) are detected using projected offsets.
    assert!(paragraph_touches_revision_span(
        &para,
        new_start_utf16,
        new_start_utf16
    ));
    assert!(paragraph_touches_revision_span(&para, 6, 7));
    // Demoted w:r with <w:rPrChange> on "DE" [8, 10) is detected; clean "Z" [10, 11] is not.
    assert!(paragraph_touches_revision_span(&para, 8, 9));
    assert!(!paragraph_touches_revision_span(&para, 10, 11));
    assert!(!paragraph_touches_revision_span(&para, 11, 11));
}

#[test]
fn project_paragraph_for_markup_mode_matches_all_four_modes_and_reviewer_filter() {
    use std::collections::BTreeSet;

    use rocx_contracts::{MarkupFilter, MarkupViewMode, RevisionKind};

    use super::project_paragraph_for_markup_mode;

    let ct = format!(
        r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/></Types>"#
    );
    let root_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p><w:commentRangeStart w:id="9"/><w:r><w:t xml:space="preserve">Hi </w:t></w:r><w:ins w:id="1" w:author="Alice"><w:r><w:t xml:space="preserve">new </w:t></w:r></w:ins><w:del w:id="2" w:author="Bob"><w:r><w:delText xml:space="preserve">old </w:delText></w:r></w:del><w:commentRangeEnd w:id="9"/><w:r><w:commentReference w:id="9"/><w:t>end</w:t></w:r></w:p></w:body></w:document>"#
    );
    let bytes = write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        ("word/document.xml".to_owned(), doc.as_bytes()),
    ])
    .unwrap();
    let (pkg, _) = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).unwrap();
    let para = pkg.main_part().root.children[0]
        .as_element()
        .unwrap()
        .children[0]
        .as_element()
        .unwrap();

    let show_all = MarkupFilter::default();
    let no_markup = project_paragraph_for_markup_mode(para, MarkupViewMode::NoMarkup, &show_all);
    assert_eq!(no_markup.text, project_final_paragraph_text(para));
    assert_eq!(no_markup.text, "Hi new end");
    assert!(!no_markup.has_changes);

    let simple = project_paragraph_for_markup_mode(para, MarkupViewMode::SimpleMarkup, &show_all);
    assert_eq!(simple.text, no_markup.text);
    assert!(simple.has_changes);

    let all_markup = project_paragraph_for_markup_mode(para, MarkupViewMode::AllMarkup, &show_all);
    assert_eq!(all_markup.text, "Hi new old end");
    assert!(all_markup.has_changes);
    assert!(all_markup.spans.iter().any(|s| {
        s.kind == Some(RevisionKind::Insertion)
            && s.author.as_deref() == Some("Alice")
            && s.revision_id.as_deref() == Some("1")
            && s.utf16_start == 3
            && s.utf16_end == 7
            && s.comment_ids == vec!["9".to_owned()]
    }));
    assert!(all_markup.spans.iter().any(|s| {
        s.kind == Some(RevisionKind::Deletion)
            && s.author.as_deref() == Some("Bob")
            && s.revision_id.as_deref() == Some("2")
            && s.utf16_start == 7
            && s.utf16_end == 11
            && s.comment_ids == vec!["9".to_owned()]
    }));

    let original = project_paragraph_for_markup_mode(para, MarkupViewMode::Original, &show_all);
    assert_eq!(original.text, "Hi old end");
    assert!(!original.has_changes);

    let hidden_bob = MarkupFilter {
        hidden_authors: BTreeSet::from(["Bob".to_owned()]),
        ..Default::default()
    };
    let filtered = project_paragraph_for_markup_mode(para, MarkupViewMode::AllMarkup, &hidden_bob);
    assert_eq!(filtered.text, "Hi new end");
    assert!(
        !filtered
            .spans
            .iter()
            .any(|s| s.kind == Some(RevisionKind::Deletion))
    );
}

#[test]
fn revision_id_and_para_id_allocators_handle_malformed_and_overflow_ids() {
    use super::{allocate_next_revision_id, allocate_unique_para_id};

    let ct = format!(
        r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/comments.xml" ContentType="{CONTENT_TYPE_COMMENTS}"/></Types>"#
    );
    let root_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_COMMENTS}" Target="comments.xml"/></Relationships>"#
    );
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:w14="{W14_NS}"><w:body><w:p w14:paraId="00000001"><w:ins w:id="abc" w:author="A"><w:r><w:t>x</w:t></w:r></w:ins><w:del w:id="-5" w:author="A"><w:r><w:delText>y</w:delText></w:r></w:del><w:ins w:id="4" w:author="A"><w:r><w:t>z</w:t></w:r></w:ins></w:p></w:body></w:document>"#
    );
    let comments = format!(
        r#"<w:comments xmlns:w="{WML_NS}" xmlns:w14="{W14_NS}"><w:comment w:id="4" w:author="A"><w:p w14:paraId="00000002"><w:r><w:t>c</w:t></w:r></w:p></w:comment></w:comments>"#
    );
    let bytes = write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), doc.as_bytes()),
        ("word/comments.xml".to_owned(), comments.as_bytes()),
    ])
    .unwrap();
    let (pkg, _) = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).unwrap();

    let next_rev = allocate_next_revision_id(&pkg).expect("allocate next rev id");
    assert_eq!(next_rev, 5);
    let next_para = allocate_unique_para_id(&pkg).expect("allocate unique para id");
    assert_eq!(next_para.len(), 8);
    assert_ne!(next_para, "00000000");
    assert_ne!(next_para, "00000001");
    assert_ne!(next_para, "00000002");

    let max_doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p><w:ins w:id="{}" w:author="A"><w:r><w:t>x</w:t></w:r></w:ins></w:p></w:body></w:document>"#,
        i64::MAX
    );
    let max_bytes = write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        ("word/document.xml".to_owned(), max_doc.as_bytes()),
    ])
    .unwrap();
    let (max_pkg, _) = OoxmlPackage::from_bytes(&max_bytes, &ResourceLimits::DEFAULT).unwrap();
    assert!(allocate_next_revision_id(&max_pkg).is_err());
}

#[test]
fn project_paragraph_for_markup_mode_handles_surrogates_tabs_breaks_and_moves() {
    use rocx_contracts::{MarkupFilter, MarkupViewMode, RevisionKind};

    use super::project_paragraph_for_markup_mode;

    let ct = format!(
        r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/></Types>"#
    );
    let root_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p><w:commentRangeStart w:id="3"/><w:r><w:t>😀</w:t><w:tab/></w:r><w:moveFrom w:id="1" w:author="A"><w:r><w:delText>old</w:delText></w:r></w:moveFrom><w:moveTo w:id="2" w:author="A"><w:r><w:t>new</w:t><w:br/></w:r></w:moveTo><w:commentRangeEnd w:id="3"/></w:p></w:body></w:document>"#
    );
    let bytes = write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        ("word/document.xml".to_owned(), doc.as_bytes()),
    ])
    .unwrap();
    let (pkg, _) = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).unwrap();
    let para = pkg.main_part().root.children[0]
        .as_element()
        .unwrap()
        .children[0]
        .as_element()
        .unwrap();

    let filter = MarkupFilter::default();
    let no_markup = project_paragraph_for_markup_mode(para, MarkupViewMode::NoMarkup, &filter);
    assert_eq!(no_markup.text, project_final_paragraph_text(para));
    assert_eq!(no_markup.text, "😀\tnew\n");

    let all = project_paragraph_for_markup_mode(para, MarkupViewMode::AllMarkup, &filter);
    assert_eq!(all.text, "😀\toldnew\n");
    // 😀 = 2 UTF-16 units, \t = 1 unit -> "old" starts at UTF-16 offset 3..6, "new\n" at 6..10
    assert!(all.spans.iter().any(|s| {
        s.kind == Some(RevisionKind::MoveFrom)
            && s.utf16_start == 3
            && s.utf16_end == 6
            && s.comment_ids == vec!["3".to_owned()]
    }));
    assert!(all.spans.iter().any(|s| {
        s.kind == Some(RevisionKind::MoveTo)
            && s.utf16_start == 6
            && s.utf16_end == 10
            && s.comment_ids == vec!["3".to_owned()]
    }));

    let orig = project_paragraph_for_markup_mode(para, MarkupViewMode::Original, &filter);
    assert_eq!(orig.text, "😀\told");
}

#[test]
fn simple_markup_and_all_markup_agree_false_for_hidden_author_deletions_and_moves() {
    use std::collections::BTreeSet;

    use rocx_contracts::{MarkupFilter, MarkupViewMode};

    use super::project_paragraph_for_markup_mode;

    let ct = format!(
        r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/></Types>"#
    );
    let root_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p><w:del w:id="1" w:author="Bob"><w:r><w:delText>old</w:delText></w:r></w:del><w:moveFrom w:id="2" w:author="Bob"><w:r><w:rPr><w:rPrChange w:id="3" w:author="Alice"><w:rPr/></w:rPrChange></w:rPr><w:delText>mv</w:delText></w:r></w:moveFrom></w:p></w:body></w:document>"#
    );
    let bytes = write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        ("word/document.xml".to_owned(), doc.as_bytes()),
    ])
    .unwrap();
    let (pkg, _) = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).unwrap();
    let para = pkg.main_part().root.children[0]
        .as_element()
        .unwrap()
        .children[0]
        .as_element()
        .unwrap();

    let hide_bob = MarkupFilter {
        hidden_authors: BTreeSet::from(["Bob".to_owned()]),
        ..Default::default()
    };
    let simple_hidden_bob =
        project_paragraph_for_markup_mode(para, MarkupViewMode::SimpleMarkup, &hide_bob);
    let all_hidden_bob =
        project_paragraph_for_markup_mode(para, MarkupViewMode::AllMarkup, &hide_bob);
    assert!(!all_hidden_bob.has_changes);
    assert!(!simple_hidden_bob.has_changes);
    assert_eq!(all_hidden_bob.text, "");

    let hide_ins_del = MarkupFilter {
        show_insertions_deletions: false,
        ..Default::default()
    };
    assert!(
        !project_paragraph_for_markup_mode(para, MarkupViewMode::SimpleMarkup, &hide_ins_del)
            .has_changes
    );
    assert!(
        !project_paragraph_for_markup_mode(para, MarkupViewMode::AllMarkup, &hide_ins_del)
            .has_changes
    );
}

#[test]
fn document_and_write_protection_password_hooks_fail_closed_and_delegate_to_verifier() {
    use rocx_contracts::{
        CommunityPasswordVerifier, EngineError, ProtectionPasswordTuple,
        ProtectionPasswordVerifier, SecretCredential,
    };

    use super::{
        read_document_protection_password, read_document_protection_with_verifier,
        read_write_protection_password, verify_document_protection_password,
        verify_write_protection_password,
    };

    struct MockVerifier;
    impl ProtectionPasswordVerifier for MockVerifier {
        fn verify_password(
            &self,
            tuple: &ProtectionPasswordTuple,
            credential: &SecretCredential,
        ) -> Result<bool, EngineError> {
            Ok(tuple.hash_b64.as_deref() == Some("aGFzaA==")
                && tuple.spin_count == Some(100_000)
                && credential.as_str() == "open-sesame"
                || tuple.legacy_hash.as_deref() == Some("AAAA")
                    && credential.as_str() == "legacy-pw")
        }

        fn generate_password(
            &self,
            credential: &SecretCredential,
        ) -> Result<ProtectionPasswordTuple, EngineError> {
            Ok(ProtectionPasswordTuple {
                algorithm_name: Some("SHA-512".to_owned()),
                spin_count: Some(100_000),
                hash_b64: Some(format!("mock:{}", credential.as_str())),
                ..ProtectionPasswordTuple::default()
            })
        }
    }

    let ct = format!(
        r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/></Types>"#
    );
    let root_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/></Relationships>"#
    );
    let doc = format!(r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p/></w:body></w:document>"#);
    let settings = format!(
        r#"<w:settings xmlns:w="{WML_NS}"><w:writeProtection w:hash="AAAA" w:salt="BBBB" w:cryptSpinCount="10"/><w:documentProtection w:edit="readOnly" w:enforcement="1" w:algorithmName="SHA-512" w:cryptProviderType="rsaAES" w:cryptAlgorithmClass="hash" w:cryptAlgorithmType="typeAny" w:cryptAlgorithmSid="14" w:spinCount="100000" w:hashValue="aGFzaA==" w:saltValue="c2FsdA=="/></w:settings>"#
    );
    let bytes = write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), doc.as_bytes()),
        ("word/settings.xml".to_owned(), settings.as_bytes()),
    ])
    .unwrap();
    let (pkg, _) = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).unwrap();

    let doc_tuple = read_document_protection_password(&pkg).expect("doc tuple");
    assert_eq!(doc_tuple.algorithm_name.as_deref(), Some("SHA-512"));
    assert_eq!(doc_tuple.crypt_algorithm_sid, Some(14));
    assert_eq!(doc_tuple.spin_count, Some(100_000));
    assert_eq!(doc_tuple.hash_b64.as_deref(), Some("aGFzaA=="));
    assert_eq!(doc_tuple.salt_b64.as_deref(), Some("c2FsdA=="));

    let write_tuple = read_write_protection_password(&pkg).expect("write tuple");
    assert_eq!(write_tuple.legacy_hash.as_deref(), Some("AAAA"));
    assert_eq!(write_tuple.legacy_salt.as_deref(), Some("BBBB"));
    assert_eq!(write_tuple.spin_count, Some(10));

    let right_pw = SecretCredential::new("open-sesame");
    let wrong_pw = SecretCredential::new("nope");
    assert_eq!(
        verify_document_protection_password(&pkg, &right_pw, None),
        Ok(false)
    );
    assert_eq!(
        verify_document_protection_password(&pkg, &right_pw, Some(&CommunityPasswordVerifier)),
        Ok(false)
    );
    assert_eq!(
        verify_document_protection_password(&pkg, &right_pw, Some(&MockVerifier)),
        Ok(true)
    );
    assert_eq!(
        verify_document_protection_password(&pkg, &wrong_pw, Some(&MockVerifier)),
        Ok(false)
    );
    assert_eq!(
        verify_write_protection_password(
            &pkg,
            &SecretCredential::new("legacy-pw"),
            Some(&MockVerifier)
        ),
        Ok(true)
    );
    assert_eq!(
        verify_write_protection_password(
            &pkg,
            &SecretCredential::new("legacy-pw"),
            Some(&CommunityPasswordVerifier)
        ),
        Ok(false)
    );

    let (prot, verified_none) =
        read_document_protection_with_verifier(&pkg, None, Some(&MockVerifier)).unwrap();
    assert!(prot.password);
    assert!(!verified_none);

    let (_, verified_ok) =
        read_document_protection_with_verifier(&pkg, Some(&right_pw), Some(&MockVerifier)).unwrap();
    assert!(verified_ok);
}

#[test]
fn section_form_prot_parses_values_and_resolves_against_forms_protection() {
    use crate::{OoxmlElement, is_section_forms_protected, read_section_form_protection};

    let mk_pkg = |edit_attr: &str, enforced: &str, body: &str| {
        let ct = format!(
            r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/></Types>"#
        );
        let root_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
        );
        let doc_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/></Relationships>"#
        );
        let settings = format!(
            r#"<w:settings xmlns:w="{WML_NS}"><w:documentProtection w:edit="{edit_attr}" w:enforcement="{enforced}"/></w:settings>"#
        );
        let doc = format!(r#"<w:document xmlns:w="{WML_NS}"><w:body>{body}</w:body></w:document>"#);
        let bytes = write_zip_deterministic(&[
            ("[Content_Types].xml".to_owned(), ct.as_bytes()),
            ("_rels/.rels".to_owned(), root_rels.as_bytes()),
            (
                "word/_rels/document.xml.rels".to_owned(),
                doc_rels.as_bytes(),
            ),
            ("word/document.xml".to_owned(), doc.as_bytes()),
            ("word/settings.xml".to_owned(), settings.as_bytes()),
        ])
        .unwrap();
        OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT)
            .unwrap()
            .0
    };

    let body = concat!(
        r#"<w:p><w:pPr><w:sectPr><w:formProt w:val="0"/></w:sectPr></w:pPr><w:r><w:t>S0</w:t></w:r></w:p>"#,
        r#"<w:p><w:pPr><w:sectPr><w:formProt w:val="FALSE"/></w:sectPr></w:pPr><w:r><w:t>S1</w:t></w:r></w:p>"#,
        r#"<w:p><w:pPr><w:sectPr><w:formProt/></w:sectPr></w:pPr><w:r><w:t>S2</w:t></w:r></w:p>"#,
        r#"<w:p><w:r><w:t>S3</w:t></w:r></w:p>"#,
        r#"<w:sectPr/>"#,
    );
    let pkg_forms = mk_pkg("forms", "1", body);
    let body_el = pkg_forms
        .main_part()
        .root
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("body"))
        .unwrap();
    let sect_prs: Vec<&OoxmlElement> = body_el
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .filter_map(|e| {
            if e.is_wml("sectPr") {
                Some(e.as_ref())
            } else {
                e.children
                    .iter()
                    .filter_map(OoxmlNode::as_element)
                    .find(|c| c.is_wml("pPr"))
                    .and_then(|ppr| {
                        ppr.children
                            .iter()
                            .filter_map(OoxmlNode::as_element)
                            .find(|c| c.is_wml("sectPr"))
                            .map(std::sync::Arc::as_ref)
                    })
            }
        })
        .collect();
    assert_eq!(sect_prs.len(), 4);
    assert_eq!(read_section_form_protection(sect_prs[0]), Some(false));
    assert_eq!(read_section_form_protection(sect_prs[1]), Some(false));
    assert_eq!(read_section_form_protection(sect_prs[2]), Some(true));
    assert_eq!(read_section_form_protection(sect_prs[3]), None);

    assert!(!is_section_forms_protected(&pkg_forms, Some(sect_prs[0])));
    assert!(!is_section_forms_protected(&pkg_forms, Some(sect_prs[1])));
    assert!(is_section_forms_protected(&pkg_forms, Some(sect_prs[2])));
    assert!(is_section_forms_protected(&pkg_forms, Some(sect_prs[3])));
    assert!(is_section_forms_protected(&pkg_forms, None));

    let pkg_unenforced = mk_pkg("forms", "0", body);
    assert!(!is_section_forms_protected(&pkg_unenforced, None));

    let pkg_readonly = mk_pkg("readOnly", "1", body);
    assert!(!is_section_forms_protected(&pkg_readonly, None));
}

#[test]
fn project_paragraph_treats_ruby_as_unit_atom_in_all_markup_modes() {
    use super::project_paragraph_for_markup_mode;
    use rocx_contracts::{MarkupFilter, MarkupViewMode};
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p>
                <w:r><w:t>A</w:t></w:r>
                <w:ins w:id="1" w:author="Alice"><w:r><w:ruby>
                    <w:rubyPr><w:rubyAlign w:val="center"/><w:hps w:val="10"/><w:hpsRaise w:val="18"/><w:hpsBaseText w:val="20"/><w:lid w:val="ja-JP"/></w:rubyPr>
                    <w:rt><w:r><w:t>かん</w:t></w:r></w:rt>
                    <w:rubyBase><w:r><w:t>漢</w:t></w:r></w:rubyBase>
                </w:ruby></w:r></w:ins>
                <w:del w:id="2" w:author="Bob"><w:r><w:ruby>
                    <w:rubyPr><w:rubyAlign w:val="center"/><w:hps w:val="10"/><w:hpsRaise w:val="18"/><w:hpsBaseText w:val="20"/><w:lid w:val="ja-JP"/></w:rubyPr>
                    <w:rt><w:r><w:t>きゅう</w:t></w:r></w:rt>
                    <w:rubyBase><w:r><w:t>旧</w:t></w:r></w:rubyBase>
                </w:ruby></w:r></w:del>
                <w:r><w:t>Z</w:t></w:r>
            </w:p></w:body></w:document>"#
    );
    let ct = format!(
        r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/></Types>"#
    );
    let rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let bytes = write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), rels.as_bytes()),
        ("word/document.xml".to_owned(), doc.as_bytes()),
    ])
    .unwrap();
    let (pkg, _) = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).unwrap();
    let body = pkg.main_part().root.children[0].as_element().unwrap();
    let para = body.children[0].as_element().unwrap();

    assert_eq!(project_final_paragraph_text(para), "A\u{FFFC}Z");
    let no_markup =
        project_paragraph_for_markup_mode(para, MarkupViewMode::NoMarkup, &MarkupFilter::default());
    assert_eq!(no_markup.text, "A\u{FFFC}Z");

    let all_markup = project_paragraph_for_markup_mode(
        para,
        MarkupViewMode::AllMarkup,
        &MarkupFilter::default(),
    );
    assert_eq!(all_markup.text, "A\u{FFFC}\u{FFFC}Z");
    assert_eq!(all_markup.spans.len(), 4);
    assert_eq!(
        all_markup
            .spans
            .iter()
            .filter(|s| s.revision_id.is_some())
            .count(),
        2
    );
    assert!(all_markup.has_changes);

    let original =
        project_paragraph_for_markup_mode(para, MarkupViewMode::Original, &MarkupFilter::default());
    assert_eq!(original.text, "A\u{FFFC}Z");
}

#[test]
fn projects_numbering_custom_xml_del_instr_and_table_cell_revisions() {
    use super::{
        allocate_next_revision_id, project_paragraph_for_markup_mode,
        project_table_cell_for_markup_mode,
    };
    use rocx_contracts::{MarkupFilter, MarkupViewMode, RevisionKind};

    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}">
              <w:body>
                <w:p>
                  <w:pPr><w:numPr><w:numId w:val="2"/><w:numberingChange w:id="5" w:author="Alice" w:original="%1."/></w:numPr></w:pPr>
                  <w:customXmlInsRangeStart w:id="6" w:author="Bob"/>
                  <w:r><w:delInstrText>PAGE</w:delInstrText><w:t>Hello</w:t></w:r>
                  <w:customXmlInsRangeEnd w:id="6"/>
                </w:p>
                <w:tbl>
                  <w:tr>
                    <w:tc><w:tcPr><w:cellIns w:id="7" w:author="Alice"/></w:tcPr><w:p><w:r><w:t>Ins</w:t></w:r></w:p></w:tc>
                    <w:tc><w:tcPr><w:cellDel w:id="8" w:author="Bob"/></w:tcPr><w:p><w:r><w:delText>Del</w:delText></w:r></w:p></w:tc>
                    <w:tc><w:tcPr><w:cellMerge w:id="9" w:author="Carol" w:vMerge="rest" w:vMergeOrig="cont"/></w:tcPr><w:p><w:r><w:t>Mrg</w:t></w:r></w:p></w:tc>
                  </w:tr>
                </w:tbl>
              </w:body>
            </w:document>"#
    );
    let ct = format!(
        r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/></Types>"#
    );
    let rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let bytes = write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), rels.as_bytes()),
        ("word/document.xml".to_owned(), doc.as_bytes()),
    ])
    .unwrap();
    let (pkg, _) = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).unwrap();
    assert_eq!(allocate_next_revision_id(&pkg).unwrap(), 10);

    let body = pkg.main_part().root.children[0].as_element().unwrap();
    let para = body.children[0].as_element().unwrap();
    assert!(paragraph_has_revision_markup(para));
    assert_eq!(project_final_paragraph_text(para), "Hello");
    let all_para = project_paragraph_for_markup_mode(
        para,
        MarkupViewMode::AllMarkup,
        &MarkupFilter::default(),
    );
    assert!(all_para.has_changes);
    assert_eq!(all_para.text, "Hello");
    let simple_para = project_paragraph_for_markup_mode(
        para,
        MarkupViewMode::SimpleMarkup,
        &MarkupFilter::default(),
    );
    assert!(simple_para.has_changes);

    let tbl = body.children[1].as_element().unwrap();
    let tr = tbl.children[0].as_element().unwrap();
    let tc_ins_pr = tr.children[0].as_element().unwrap().children[0]
        .as_element()
        .map(std::sync::Arc::as_ref);
    let tc_del_pr = tr.children[1].as_element().unwrap().children[0]
        .as_element()
        .map(std::sync::Arc::as_ref);
    let tc_mrg_pr = tr.children[2].as_element().unwrap().children[0]
        .as_element()
        .map(std::sync::Arc::as_ref);

    let f = MarkupFilter::default();
    assert!(
        project_table_cell_for_markup_mode(tc_ins_pr, MarkupViewMode::NoMarkup, &f).include_cell
    );
    assert!(
        !project_table_cell_for_markup_mode(tc_ins_pr, MarkupViewMode::Original, &f).include_cell
    );
    let all_ins = project_table_cell_for_markup_mode(tc_ins_pr, MarkupViewMode::AllMarkup, &f);
    assert_eq!(all_ins.revision_kind, Some(RevisionKind::TableCellInsert));

    assert!(
        !project_table_cell_for_markup_mode(tc_del_pr, MarkupViewMode::NoMarkup, &f).include_cell
    );
    let orig_del = project_table_cell_for_markup_mode(tc_del_pr, MarkupViewMode::Original, &f);
    assert!(orig_del.include_cell && orig_del.allow_del_text);
    let simp_del = project_table_cell_for_markup_mode(tc_del_pr, MarkupViewMode::SimpleMarkup, &f);
    assert!(!simp_del.include_cell);
    assert_eq!(simp_del.change_bar_author.as_deref(), Some("Bob"));
    let all_del = project_table_cell_for_markup_mode(tc_del_pr, MarkupViewMode::AllMarkup, &f);
    assert!(all_del.include_cell && all_del.allow_del_text);
    assert_eq!(all_del.revision_kind, Some(RevisionKind::TableCellDelete));
    let mut hide_bob = MarkupFilter::default();
    hide_bob.hidden_authors.insert("Bob".to_owned());
    assert!(
        !project_table_cell_for_markup_mode(tc_del_pr, MarkupViewMode::AllMarkup, &hide_bob)
            .include_cell
    );

    let orig_mrg = project_table_cell_for_markup_mode(tc_mrg_pr, MarkupViewMode::Original, &f);
    assert!(orig_mrg.use_vmerge_orig);
    assert_eq!(orig_mrg.vmerge_orig.as_deref(), Some("cont"));
    let all_mrg = project_table_cell_for_markup_mode(tc_mrg_pr, MarkupViewMode::AllMarkup, &f);
    assert_eq!(all_mrg.revision_kind, Some(RevisionKind::TableCellMerge));

    // customXmlMoveFrom/customXmlMoveTo projection + unprefixed vMergeOrig
    let mv_doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
              <w:p><w:customXmlMoveFromRangeStart w:id="11" w:author="Alice"/><w:r><w:t>From</w:t></w:r><w:customXmlMoveFromRangeEnd w:id="11"/><w:customXmlMoveToRangeStart w:id="12" w:author="Bob"/><w:r><w:t>To</w:t></w:r><w:customXmlMoveToRangeEnd w:id="12"/></w:p>
              <w:tbl><w:tr><w:tc><w:tcPr><w:cellMerge w:id="13" w:author="Alice" w:vMerge="cont" vMergeOrig="rest"/></w:tcPr><w:p/></w:tc></w:tr></w:tbl>
            </w:body></w:document>"#
    );
    let mv_bytes = write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), rels.as_bytes()),
        ("word/document.xml".to_owned(), mv_doc.as_bytes()),
    ])
    .unwrap();
    let (mv_pkg, _) = OoxmlPackage::from_bytes(&mv_bytes, &ResourceLimits::DEFAULT).unwrap();
    let mv_body = mv_pkg.main_part().root.children[0].as_element().unwrap();
    let mv_p = mv_body.children[0].as_element().unwrap();
    assert!(paragraph_has_revision_markup(mv_p));
    let all_mv = project_paragraph_for_markup_mode(
        mv_p,
        MarkupViewMode::AllMarkup,
        &MarkupFilter::default(),
    );
    assert!(all_mv.has_changes);
    assert_eq!(all_mv.text, "FromTo");
    let mv_tc_pr = mv_body.children[1].as_element().unwrap().children[0]
        .as_element()
        .unwrap()
        .children[0]
        .as_element()
        .unwrap()
        .children[0]
        .as_element()
        .map(std::sync::Arc::as_ref);
    let orig_unpref = project_table_cell_for_markup_mode(mv_tc_pr, MarkupViewMode::Original, &f);
    assert!(orig_unpref.use_vmerge_orig);
    assert_eq!(orig_unpref.vmerge_orig.as_deref(), Some("rest"));
}
