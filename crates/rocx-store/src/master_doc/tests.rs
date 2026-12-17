use rocx_contracts::{CitationStyle, PartId, ResourceLimits};

use super::{
    MAX_MASTER_SUBDOCS, assemble_master_document, list_master_subdocs, package_has_subdocs,
};
use crate::bibliography::{
    BibAuthor, BibSource, BibSourceType, BibliographyStore, read_bibliography_from_package,
    write_bibliography_to_package_with_parts,
};
use crate::errors::StoreRejection;
use crate::namespaces::{OPC_CONTENT_TYPES_NS, OPC_RELS_NS, RELS_NS, WML_NS};
use crate::opc::{
    CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_ENDNOTES, CONTENT_TYPE_FOOTNOTES,
    CONTENT_TYPE_NUMBERING, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS, CONTENT_TYPE_STYLES,
    REL_TYPE_ENDNOTES, REL_TYPE_FOOTNOTES, REL_TYPE_HYPERLINK, REL_TYPE_IMAGE, REL_TYPE_NUMBERING,
    REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_SETTINGS, REL_TYPE_STYLES, REL_TYPE_SUBDOCUMENT,
    write_zip_deterministic,
};
use crate::ops::LifecycleOp;
use crate::package::OoxmlPackage;
use crate::package_edit::validate_package_invariants;
use crate::revision_view::DocumentProtectionEdit;
use crate::store::{TransactionOptions, TreePackageStore};

fn build_chapter_package(
    chapter_text: &str,
    image_bytes: &[u8],
    hyperlink_url: &str,
    bookmark_name: &str,
    note_text: &str,
    custom_style_id: Option<&str>,
    bib_source: Option<BibSource>,
) -> OoxmlPackage {
    let ct_overrides = format!(
        r#"<Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Default Extension="png" ContentType="image/png"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/><Override PartName="/word/numbering.xml" ContentType="{CONTENT_TYPE_NUMBERING}"/><Override PartName="/word/footnotes.xml" ContentType="{CONTENT_TYPE_FOOTNOTES}"/><Override PartName="/word/endnotes.xml" ContentType="{CONTENT_TYPE_ENDNOTES}"/>"#
    );
    let ct = format!(r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}">{ct_overrides}</Types>"#);
    let root_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}">
                <Relationship Id="rId1" Type="{REL_TYPE_IMAGE}" Target="media/image1.png"/>
                <Relationship Id="rId2" Type="{REL_TYPE_HYPERLINK}" Target="{hyperlink_url}" TargetMode="External"/>
                <Relationship Id="rId3" Type="{REL_TYPE_STYLES}" Target="styles.xml"/>
                <Relationship Id="rId4" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/>
                <Relationship Id="rId5" Type="{REL_TYPE_NUMBERING}" Target="numbering.xml"/>
                <Relationship Id="rId6" Type="{REL_TYPE_FOOTNOTES}" Target="footnotes.xml"/>
                <Relationship Id="rId7" Type="{REL_TYPE_ENDNOTES}" Target="endnotes.xml"/>
            </Relationships>"#
    );
    let p_style_xml = custom_style_id
        .map(|sid| format!(r#"<w:pStyle w:val="{sid}"/>"#))
        .unwrap_or_default();
    let extra_style_def = custom_style_id
            .map(|sid| {
                format!(
                    r#"<w:style w:type="paragraph" w:styleId="{sid}"><w:name w:val="{sid}"/><w:basedOn w:val="Normal"/></w:style>"#
                )
            })
            .unwrap_or_default();
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style>{extra_style_def}</w:styles>"#
    );
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let numbering = format!(
        r#"<w:numbering xmlns:w="{WML_NS}">
                <w:abstractNum w:abstractNumId="0"><w:lvl w:ilvl="0"><w:start w:val="1"/><w:numFmt w:val="decimal"/><w:lvlText w:val="%1."/><w:lvlJc w:val="left"/></w:lvl></w:abstractNum>
                <w:num w:numId="1"><w:abstractNumId w:val="0"/></w:num>
            </w:numbering>"#
    );
    let footnotes = format!(
        r#"<w:footnotes xmlns:w="{WML_NS}"><w:footnote w:type="separator" w:id="-1"><w:p><w:r><w:separator/></w:r></w:p></w:footnote><w:footnote w:id="1"><w:p><w:r><w:t>FN:{note_text}</w:t></w:r></w:p></w:footnote></w:footnotes>"#
    );
    let endnotes = format!(
        r#"<w:endnotes xmlns:w="{WML_NS}"><w:endnote w:type="separator" w:id="-1"><w:p><w:r><w:separator/></w:r></w:p></w:endnote><w:endnote w:id="1"><w:p><w:r><w:t>EN:{note_text}</w:t></w:r></w:p></w:endnote></w:endnotes>"#
    );
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:wp="http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing" xmlns:pic="http://schemas.openxmlformats.org/drawingml/2006/picture">
              <w:body>
                <w:p>
                  <w:pPr>{p_style_xml}<w:numPr><w:ilvl w:val="0"/><w:numId w:val="1"/></w:numPr></w:pPr>
                  <w:bookmarkStart w:id="0" w:name="{bookmark_name}"/>
                  <w:r><w:t>{chapter_text}</w:t></w:r>
                  <w:bookmarkEnd w:id="0"/>
                  <w:hyperlink r:id="rId2"><w:r><w:t>Link</w:t></w:r></w:hyperlink>
                  <w:r><w:footnoteReference w:id="1"/></w:r>
                  <w:r><w:endnoteReference w:id="1"/></w:r>
                  <w:r><w:drawing><wp:inline><wp:extent cx="914400" cy="914400"/><a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/picture"><pic:pic><pic:blipFill><a:blip r:embed="rId1"/></pic:blipFill></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing></w:r>
                </w:p>
                <w:sectPr><w:pgSz w:w="12240" w:h="15840"/></w:sectPr>
              </w:body>
            </w:document>"#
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
        ("word/numbering.xml".to_owned(), numbering.as_bytes()),
        ("word/footnotes.xml".to_owned(), footnotes.as_bytes()),
        ("word/endnotes.xml".to_owned(), endnotes.as_bytes()),
        ("word/media/image1.png".to_owned(), image_bytes),
    ])
    .expect("zip");
    let mut pkg = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT)
        .expect("open chapter")
        .0;
    if let Some(src) = bib_source {
        let mut store = BibliographyStore {
            selected_style: CitationStyle::Apa,
            ..BibliographyStore::default()
        };
        store.sources.insert(src.tag.clone(), src);
        write_bibliography_to_package_with_parts(&mut pkg, &store).expect("write bib");
    }
    pkg
}

#[test]
fn master_doc_subdoc_crud_and_book_assembly_remaps_ids_and_validates() {
    let mut store = TreePackageStore::new(OoxmlPackage::new_blank());
    assert!(list_master_subdocs(store.package()).is_empty());
    assert_invalid_targets_rejected(&mut store);

    store
        .apply_lifecycle_op(
            &LifecycleOp::InsertSubDocument {
                insert_after_block_id: None,
                target_path: "chapters/ch1.docx".to_owned(),
            },
            TransactionOptions::interactive(),
        )
        .expect("insert ch1");
    store
        .apply_lifecycle_op(
            &LifecycleOp::InsertSubDocument {
                insert_after_block_id: None,
                target_path: "chapters/ch2.docx".to_owned(),
            },
            TransactionOptions::interactive(),
        )
        .expect("insert ch2");

    let entries = list_master_subdocs(store.package());
    assert_eq!(entries.len(), 2);
    assert_eq!(entries[0].target_path, "chapters/ch1.docx");
    assert_eq!(entries[1].target_path, "chapters/ch2.docx");
    assert!(package_has_subdocs(store.package()));

    let r0 = entries[0].rel_id.clone();
    let r1 = entries[1].rel_id.clone();
    assert_reorder_undo_redo(&mut store, &r0, &r1);

    let ch1 = build_chapter_package(
        "Chapter One",
        b"PNG_ONE",
        "https://example.com/ch1",
        "Intro",
        "NoteOne",
        Some("ChapterOneStyle"),
        Some(BibSource {
            tag: "Smith2024".to_owned(),
            source_type: BibSourceType::Book,
            title: "First Book".to_owned(),
            authors: vec![BibAuthor {
                first: "Alice".to_owned(),
                middle: String::new(),
                last: "Smith".to_owned(),
                corporate: None,
            }],
            year: "2024".to_owned(),
            ..BibSource::default()
        }),
    );
    let ch2 = build_chapter_package(
        "Chapter Two",
        b"PNG_TWO",
        "https://example.com/ch2",
        "Intro",
        "NoteTwo",
        Some("ChapterTwoStyle"),
        Some(BibSource {
            tag: "Smith2024".to_owned(),
            source_type: BibSourceType::Book,
            title: "Different Second Book".to_owned(),
            authors: vec![BibAuthor {
                first: "Bob".to_owned(),
                middle: String::new(),
                last: "Smith".to_owned(),
                corporate: None,
            }],
            year: "2025".to_owned(),
            ..BibSource::default()
        }),
    );

    let assembled = assemble_master_document(
        store.package(),
        &[("chapters/ch1.docx", &ch1), ("chapters/ch2.docx", &ch2)],
        true,
    )
    .expect("assemble book");
    assert_assembled_book_invariants(&assembled);
    assert_unlink_remove_and_readonly_guard(&store, ch1, &r0, &r1);
    let _ = MAX_MASTER_SUBDOCS;
}

fn assert_invalid_targets_rejected(store: &mut TreePackageStore) {
    // `validate_subdoc_target_path` allows sandbox-checked relative `..` and local `file:///`
    // URIs (callers enforce directory confinement via `PathSandbox`), while rejecting empty,
    // oversized, UNC, non-file URLs, non-local `file://` hosts, control/NUL, and DOS devices.
    for bad in [
        "",
        "\\\\server\\share\\ch1.docx",
        "//server/share/ch1.docx",
        "/\\server\\share\\ch1.docx",
        "\\/server/share/ch1.docx",
        "bad\0.docx",
        "bad%00.docx",
        "https://example.com/ch1.docx",
        "file://evil-host/share/ch1.docx",
        "file:///%5c%5cevil-host/share/ch1.docx",
        "CON.docx",
        "chapters/LPT1.docx",
    ] {
        assert!(
            store
                .apply_lifecycle_op(
                    &LifecycleOp::InsertSubDocument {
                        insert_after_block_id: None,
                        target_path: bad.to_owned(),
                    },
                    TransactionOptions::interactive(),
                )
                .is_err(),
            "expected invalid target `{bad}` to be rejected"
        );
    }
}

fn assert_reorder_undo_redo(store: &mut TreePackageStore, r0: &str, r1: &str) {
    store
        .apply_lifecycle_op(
            &LifecycleOp::ReorderSubDocuments {
                rel_ids: vec![r1.to_owned(), r0.to_owned()],
            },
            TransactionOptions::interactive(),
        )
        .expect("reorder");
    assert_eq!(
        list_master_subdocs(store.package())
            .iter()
            .map(|e| e.target_path.as_str())
            .collect::<Vec<_>>(),
        vec!["chapters/ch2.docx", "chapters/ch1.docx"]
    );
    assert!(store.undo().is_some());
    assert_eq!(
        list_master_subdocs(store.package())
            .iter()
            .map(|e| e.target_path.as_str())
            .collect::<Vec<_>>(),
        vec!["chapters/ch1.docx", "chapters/ch2.docx"]
    );
    assert!(store.redo().is_some());
    assert!(store.undo().is_some());
}

fn assert_assembled_book_invariants(assembled: &OoxmlPackage) {
    validate_package_invariants(assembled).expect("valid assembled package");
    assert!(!package_has_subdocs(assembled));
    assert!(
        assembled
            .relationships()
            .for_owner(Some(assembled.main_part_id()))
            .iter()
            .all(|r| r.rel_type != REL_TYPE_SUBDOCUMENT)
    );
    assert!(
        assembled
            .raw_parts()
            .values()
            .any(|v| v.as_slice() == b"PNG_ONE")
    );
    assert!(
        assembled
            .raw_parts()
            .values()
            .any(|v| v.as_slice() == b"PNG_TWO")
    );
    assert!(
        assembled
            .raw_parts()
            .keys()
            .any(|k| k.as_str().starts_with("word/media/subdoc_1_"))
    );
    assert!(
        assembled
            .raw_parts()
            .keys()
            .any(|k| k.as_str().starts_with("word/media/subdoc_2_"))
    );

    let bib = read_bibliography_from_package(assembled);
    assert_eq!(bib.sources.len(), 2);

    let num_part = assembled
        .part(&PartId::new("word/numbering.xml").unwrap())
        .expect("numbering.xml merged");
    let num_count = num_part
        .root
        .children
        .iter()
        .filter_map(|n| n.as_element())
        .filter(|e| e.is_wml("num"))
        .count();
    assert_eq!(num_count, 2);

    let styles = assembled
        .part(&PartId::new("word/styles.xml").unwrap())
        .expect("styles.xml merged");
    let style_ids: Vec<&str> = styles
        .root
        .children
        .iter()
        .filter_map(|n| n.as_element())
        .filter_map(|e| e.wml_attr("styleId"))
        .collect();
    assert!(style_ids.contains(&"ChapterOneStyle"));
    assert!(style_ids.contains(&"ChapterTwoStyle"));

    let fn_part = assembled
        .part(&PartId::new("word/footnotes.xml").unwrap())
        .expect("footnotes.xml merged");
    let fn_ids: Vec<&str> = fn_part
        .root
        .children
        .iter()
        .filter_map(|n| n.as_element())
        .filter(|e| e.kind == crate::NodeKind::Note)
        .filter_map(|e| e.wml_attr("id"))
        .filter(|id| id.parse::<i32>().is_ok_and(|n| n > 0))
        .collect();
    assert_eq!(fn_ids, vec!["1", "2"]);

    let mut bm_names = Vec::new();
    let mut bm_ids = Vec::new();
    collect_bookmarks_for_test(&assembled.main_part().root, &mut bm_ids, &mut bm_names);
    assert_eq!(bm_ids.len(), 2);
    assert_ne!(bm_ids[0], bm_ids[1]);
    assert_eq!(bm_names.len(), 2);
    assert_ne!(bm_names[0], bm_names[1]);

    let roundtrip_bytes = assembled.to_bytes().expect("to_bytes");
    let _ = OoxmlPackage::from_bytes(&roundtrip_bytes, &ResourceLimits::DEFAULT)
        .expect("round-trip assembled book");
}

fn collect_bookmarks_for_test(
    elem: &crate::OoxmlElement,
    ids: &mut Vec<String>,
    names: &mut Vec<String>,
) {
    if elem.kind == crate::NodeKind::BookmarkStart {
        if let Some(id) = elem.wml_attr("id") {
            ids.push(id.to_owned());
        }
        if let Some(name) = elem.wml_attr("name") {
            names.push(name.to_owned());
        }
    }
    for child in &elem.children {
        if let Some(ce) = child.as_element() {
            collect_bookmarks_for_test(ce, ids, names);
        }
    }
}

fn assert_unlink_remove_and_readonly_guard(
    store: &TreePackageStore,
    ch1: OoxmlPackage,
    r0: &str,
    r1: &str,
) {
    let mut unlink_store = store.clone();
    unlink_store
        .apply_lifecycle_op(
            &LifecycleOp::ReplaceSubDocumentWithBlocks {
                rel_id: r0.to_owned(),
                subdoc_package: Box::new(ch1),
                insert_section_break: true,
            },
            TransactionOptions::interactive(),
        )
        .expect("unlink ch1");
    assert_eq!(list_master_subdocs(unlink_store.package()).len(), 1);
    assert!(unlink_store.undo().is_some());
    assert_eq!(list_master_subdocs(unlink_store.package()).len(), 2);
    assert!(unlink_store.redo().is_some());
    assert_eq!(list_master_subdocs(unlink_store.package()).len(), 1);

    unlink_store
        .apply_lifecycle_op(
            &LifecycleOp::RemoveSubDocument {
                rel_id: r1.to_owned(),
            },
            TransactionOptions::interactive(),
        )
        .expect("remove ch2");
    assert!(list_master_subdocs(unlink_store.package()).is_empty());

    unlink_store
        .apply_lifecycle_op(
            &LifecycleOp::SetDocumentProtection {
                edit: DocumentProtectionEdit::ReadOnly,
                enforced: true,
                formatting_restrictions: None,
            },
            TransactionOptions::interactive(),
        )
        .expect("protect readonly");
    let err = unlink_store
        .apply_lifecycle_op(
            &LifecycleOp::InsertSubDocument {
                insert_after_block_id: None,
                target_path: "chapters/ch3.docx".to_owned(),
            },
            TransactionOptions::interactive(),
        )
        .unwrap_err();
    assert_eq!(err, StoreRejection::DocumentProtected);
}

#[test]
fn master_doc_rejects_over_64_subdocs_and_nested_recursion() {
    let mut store = TreePackageStore::new(OoxmlPackage::new_blank());
    for i in 0..MAX_MASTER_SUBDOCS {
        store
            .apply_lifecycle_op(
                &LifecycleOp::InsertSubDocument {
                    insert_after_block_id: None,
                    target_path: format!("ch_{i}.docx"),
                },
                TransactionOptions::interactive(),
            )
            .expect("insert within cap");
    }
    assert!(
        store
            .apply_lifecycle_op(
                &LifecycleOp::InsertSubDocument {
                    insert_after_block_id: None,
                    target_path: "ch_64.docx".to_owned(),
                },
                TransactionOptions::interactive(),
            )
            .is_err()
    );

    let mut single_master = TreePackageStore::new(OoxmlPackage::new_blank());
    single_master
        .apply_lifecycle_op(
            &LifecycleOp::InsertSubDocument {
                insert_after_block_id: None,
                target_path: "nested.docx".to_owned(),
            },
            TransactionOptions::interactive(),
        )
        .unwrap();
    let mut nested_sub = TreePackageStore::new(OoxmlPackage::new_blank());
    nested_sub
        .apply_lifecycle_op(
            &LifecycleOp::InsertSubDocument {
                insert_after_block_id: None,
                target_path: "leaf.docx".to_owned(),
            },
            TransactionOptions::interactive(),
        )
        .unwrap();
    assert!(
        assemble_master_document(
            single_master.package(),
            &[("nested.docx", nested_sub.package())],
            true,
        )
        .is_err()
    );
}

fn build_note_ns_chapter(
    chapter_tag: &str,
    note_img: &[u8],
    hyperlink_url: &str,
    custom_ns_uri: &str,
    bookmark_name: &str,
) -> OoxmlPackage {
    let ct = format!(
        r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Default Extension="png" ContentType="image/png"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/><Override PartName="/word/footnotes.xml" ContentType="{CONTENT_TYPE_FOOTNOTES}"/><Override PartName="/word/endnotes.xml" ContentType="{CONTENT_TYPE_ENDNOTES}"/></Types>"#
    );
    let root_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/><Relationship Id="rId3" Type="{REL_TYPE_FOOTNOTES}" Target="footnotes.xml"/><Relationship Id="rId4" Type="{REL_TYPE_ENDNOTES}" Target="endnotes.xml"/></Relationships>"#
    );
    let note_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_IMAGE}" Target="media/note_img.png"/><Relationship Id="rId2" Type="{REL_TYPE_HYPERLINK}" Target="{hyperlink_url}" TargetMode="External"/></Relationships>"#
    );
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style></w:styles>"#
    );
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let note_body = format!(
        r#"<w:p cust:tag="{chapter_tag}">
                <w:hyperlink r:id="rId2"><w:r><w:t>NoteLink</w:t></w:r></w:hyperlink>
                <w:fldSimple w:instr="REF {bookmark_name} \h"><w:r><w:t>1</w:t></w:r></w:fldSimple>
                <w:r><w:fldChar w:fldCharType="begin"/></w:r>
                <w:r><w:instrText xml:space="preserve"> REF {bookmark_name} </w:instrText></w:r>
                <w:r><w:fldChar w:fldCharType="separate"/></w:r>
                <w:r><w:t>1</w:t></w:r>
                <w:r><w:fldChar w:fldCharType="end"/></w:r>
                <w:r><w:drawing><wp:inline><wp:extent cx="914400" cy="914400"/><a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/picture"><pic:pic><pic:blipFill><a:blip r:embed="rId1"/></pic:blipFill></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing></w:r>
            </w:p>"#
    );
    let footnotes = format!(
        r#"<w:footnotes xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:wp="http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing" xmlns:pic="http://schemas.openxmlformats.org/drawingml/2006/picture" xmlns:cust="{custom_ns_uri}"><w:footnote w:type="separator" w:id="-1"><w:p><w:r><w:separator/></w:r></w:p></w:footnote><w:footnote w:id="1">{note_body}</w:footnote></w:footnotes>"#
    );
    let endnotes = format!(
        r#"<w:endnotes xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:wp="http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing" xmlns:pic="http://schemas.openxmlformats.org/drawingml/2006/picture" xmlns:cust="{custom_ns_uri}"><w:endnote w:type="separator" w:id="-1"><w:p><w:r><w:separator/></w:r></w:p></w:endnote><w:endnote w:id="1">{note_body}</w:endnote></w:endnotes>"#
    );
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}"><w:body><w:p><w:bookmarkStart w:id="0" w:name="{bookmark_name}"/><w:r><w:t>{chapter_tag}</w:t></w:r><w:bookmarkEnd w:id="0"/><w:r><w:footnoteReference w:id="1"/></w:r><w:r><w:endnoteReference w:id="1"/></w:r></w:p><w:sectPr><w:pgSz w:w="12240" w:h="15840"/></w:sectPr></w:body></w:document>"#
    );
    let bytes = write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        (
            "word/_rels/footnotes.xml.rels".to_owned(),
            note_rels.as_bytes(),
        ),
        (
            "word/_rels/endnotes.xml.rels".to_owned(),
            note_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), doc.as_bytes()),
        ("word/styles.xml".to_owned(), styles.as_bytes()),
        ("word/settings.xml".to_owned(), settings.as_bytes()),
        ("word/footnotes.xml".to_owned(), footnotes.as_bytes()),
        ("word/endnotes.xml".to_owned(), endnotes.as_bytes()),
        ("word/media/note_img.png".to_owned(), note_img),
    ])
    .expect("zip");
    OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT)
        .expect("open note ns chapter")
        .0
}

fn collect_field_instrs(elem: &crate::OoxmlElement, out: &mut Vec<String>) {
    if elem.is_wml("fldSimple")
        && let Some(instr) = elem.wml_attr("instr")
    {
        out.push(instr.to_owned());
    }
    if elem.is_wml("p") {
        let mut active: Vec<String> = Vec::new();
        let mut in_result: Vec<bool> = Vec::new();
        collect_complex_instrs_in_para(elem, &mut active, &mut in_result, out);
    }
    for child in &elem.children {
        if let Some(ce) = child.as_element() {
            collect_field_instrs(ce, out);
        }
    }
}

fn collect_complex_instrs_in_para(
    elem: &crate::OoxmlElement,
    active: &mut Vec<String>,
    in_result: &mut Vec<bool>,
    out: &mut Vec<String>,
) {
    for child in &elem.children {
        let Some(ce) = child.as_element() else {
            continue;
        };
        if ce.is_wml("p") {
            continue;
        }
        if ce.is_wml("fldChar") {
            match ce.wml_attr("fldCharType") {
                Some("begin") => {
                    active.push(String::new());
                    in_result.push(false);
                }
                Some("separate") => {
                    if let Some(flag) = in_result.last_mut() {
                        *flag = true;
                    }
                }
                Some("end") => {
                    in_result.pop();
                    if let Some(instr) = active.pop() {
                        out.push(instr);
                    }
                }
                _ => {}
            }
        } else if ce.is_wml("instrText")
            && let Some(buf) = active.last_mut()
            && in_result.last().copied() == Some(false)
        {
            for n in &ce.children {
                if let Some(t) = n.as_text() {
                    buf.push_str(&t.value);
                }
            }
        } else {
            collect_complex_instrs_in_para(ce, active, in_result, out);
        }
    }
}

#[test]
fn master_doc_merges_note_namespaces_and_body_bookmark_remaps() {
    let ct = format!(
        r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/><Override PartName="/word/footnotes.xml" ContentType="{CONTENT_TYPE_FOOTNOTES}"/></Types>"#
    );
    let root_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/><Relationship Id="rId3" Type="{REL_TYPE_FOOTNOTES}" Target="footnotes.xml"/></Relationships>"#
    );
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p/><w:sectPr/></w:body></w:document>"#
    );
    let styles = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let master_fn = format!(
        r#"<w:footnotes xmlns:w="{WML_NS}" xmlns:cust="urn:master:ns"><w:footnote w:type="separator" w:id="-1"><w:p><w:r><w:separator/></w:r></w:p></w:footnote><w:footnote w:type="continuationSeparator" w:id="0"><w:p><w:r><w:continuationSeparator/></w:r></w:p></w:footnote></w:footnotes>"#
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
        ("word/footnotes.xml".to_owned(), master_fn.as_bytes()),
    ])
    .unwrap();
    let master_pkg = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT)
        .unwrap()
        .0;
    let mut store = TreePackageStore::new(master_pkg);
    store
        .apply_lifecycle_op(
            &LifecycleOp::InsertSubDocument {
                insert_after_block_id: None,
                target_path: "ch1.docx".to_owned(),
            },
            TransactionOptions::interactive(),
        )
        .unwrap();
    store
        .apply_lifecycle_op(
            &LifecycleOp::InsertSubDocument {
                insert_after_block_id: None,
                target_path: "ch2.docx".to_owned(),
            },
            TransactionOptions::interactive(),
        )
        .unwrap();

    let ch1 = build_note_ns_chapter(
        "Ch1",
        b"FN_PNG_1",
        "https://example.com/fn1",
        "urn:ch1:ns",
        "Intro",
    );
    let ch2 = build_note_ns_chapter(
        "Ch2",
        b"FN_PNG_2",
        "https://example.com/fn2",
        "urn:ch2:ns",
        "Intro",
    );

    let assembled = assemble_master_document(
        store.package(),
        &[("ch1.docx", &ch1), ("ch2.docx", &ch2)],
        true,
    )
    .expect("assemble book with note drawings/hyperlinks");
    validate_package_invariants(&assembled).expect("valid invariants");

    let roundtrip = assembled.to_bytes().expect("serialize assembled");
    let (reopened, _) =
        OoxmlPackage::from_bytes(&roundtrip, &ResourceLimits::DEFAULT).expect("reopen valid XML");
    validate_package_invariants(&reopened).expect("reopened invariants");

    for part_path in ["word/footnotes.xml", "word/endnotes.xml"] {
        let part = reopened
            .part(&PartId::new(part_path).unwrap())
            .unwrap_or_else(|| panic!("missing {part_path}"));
        let prefixes: Vec<&str> = part
            .root
            .namespace_bindings()
            .iter()
            .map(|b| b.prefix.as_str())
            .collect();
        for req in ["w", "r", "a", "wp", "pic"] {
            assert!(
                prefixes.contains(&req),
                "{part_path} root missing xmlns:{req}, had {prefixes:?}"
            );
        }
        let mut instrs = Vec::new();
        collect_field_instrs(&part.root, &mut instrs);
        assert!(
            instrs.iter().any(|s| s.contains("Intro_ch2")),
            "{part_path} should remap body bookmark REF to Intro_ch2, got {instrs:?}"
        );
    }
}

#[test]
fn master_doc_rewrites_substring_colliding_quoted_and_multirun_fields() {
    let build_field_chapter = |title: &str, year: &str, body_xml: &str| -> OoxmlPackage {
        let ct = format!(
            r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/></Types>"#
        );
        let root_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
        );
        let doc_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/></Relationships>"#
        );
        let doc = format!(
            r#"<w:document xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}"><w:body>{body_xml}<w:sectPr><w:pgSz w:w="12240" w:h="15840"/></w:sectPr></w:body></w:document>"#
        );
        let styles = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
        let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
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
        let mut pkg = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT)
            .unwrap()
            .0;
        let mut bib = BibliographyStore {
            selected_style: CitationStyle::Apa,
            ..BibliographyStore::default()
        };
        bib.sources.insert(
            "CIT".to_owned(),
            BibSource {
                tag: "CIT".to_owned(),
                source_type: BibSourceType::Book,
                title: title.to_owned(),
                authors: vec![BibAuthor {
                    first: "Ada".to_owned(),
                    middle: String::new(),
                    last: "Lovelace".to_owned(),
                    corporate: None,
                }],
                year: year.to_owned(),
                ..BibSource::default()
            },
        );
        write_bibliography_to_package_with_parts(&mut pkg, &bib).unwrap();
        pkg
    };

    let ch1_body = r#"<w:p>
            <w:bookmarkStart w:id="0" w:name="F"/><w:bookmarkEnd w:id="0"/>
            <w:bookmarkStart w:id="1" w:name="PAGE"/><w:bookmarkEnd w:id="1"/>
            <w:bookmarkStart w:id="2" w:name="NOTE"/><w:bookmarkEnd w:id="2"/>
            <w:bookmarkStart w:id="3" w:name="Intro"/><w:bookmarkEnd w:id="3"/>
            <w:r><w:t>Chapter 1</w:t></w:r>
        </w:p>"#;
    let ch2_body = r#"<w:p>
            <w:bookmarkStart w:id="0" w:name="F"/><w:bookmarkEnd w:id="0"/>
            <w:bookmarkStart w:id="1" w:name="PAGE"/><w:bookmarkEnd w:id="1"/>
            <w:bookmarkStart w:id="2" w:name="NOTE"/><w:bookmarkEnd w:id="2"/>
            <w:bookmarkStart w:id="3" w:name="Intro"/><w:bookmarkEnd w:id="3"/>
            <w:fldSimple w:instr="CITATION CIT \l 1033"><w:r><w:t>(CIT)</w:t></w:r></w:fldSimple>
            <w:fldSimple w:instr="REF F \h"><w:r><w:t>1</w:t></w:r></w:fldSimple>
            <w:fldSimple w:instr="PAGEREF PAGE \h"><w:r><w:t>1</w:t></w:r></w:fldSimple>
            <w:fldSimple w:instr="NOTEREF NOTE \h"><w:r><w:t>1</w:t></w:r></w:fldSimple>
            <w:fldSimple w:instr='REF "Intro" \h'><w:r><w:t>1</w:t></w:r></w:fldSimple>
            <w:r><w:fldChar w:fldCharType="begin"/></w:r>
            <w:r><w:instrText xml:space="preserve"> REF </w:instrText></w:r>
            <w:r><w:instrText>"In</w:instrText></w:r>
            <w:r><w:instrText>tro" \h </w:instrText></w:r>
            <w:r><w:fldChar w:fldCharType="separate"/></w:r>
            <w:r><w:t>1</w:t></w:r>
            <w:r><w:fldChar w:fldCharType="end"/></w:r>
            <w:r><w:fldChar w:fldCharType="begin"/></w:r>
            <w:r><w:instrText xml:space="preserve"> CITATION </w:instrText></w:r>
            <w:r><w:instrText>CIT </w:instrText></w:r>
            <w:r><w:fldChar w:fldCharType="separate"/></w:r>
            <w:r><w:t>(CIT)</w:t></w:r>
            <w:r><w:fldChar w:fldCharType="end"/></w:r>
        </w:p>"#;
    let ch1 = build_field_chapter("Title One", "2020", ch1_body);
    let ch2 = build_field_chapter("Title Two", "2021", ch2_body);

    let mut store = TreePackageStore::new(OoxmlPackage::new_blank());
    store
        .apply_lifecycle_op(
            &LifecycleOp::InsertSubDocument {
                insert_after_block_id: None,
                target_path: "ch1.docx".to_owned(),
            },
            TransactionOptions::interactive(),
        )
        .unwrap();
    store
        .apply_lifecycle_op(
            &LifecycleOp::InsertSubDocument {
                insert_after_block_id: None,
                target_path: "ch2.docx".to_owned(),
            },
            TransactionOptions::interactive(),
        )
        .unwrap();

    let assembled = assemble_master_document(
        store.package(),
        &[("ch1.docx", &ch1), ("ch2.docx", &ch2)],
        true,
    )
    .expect("assemble book");
    validate_package_invariants(&assembled).expect("valid invariants");

    let mut instrs = Vec::new();
    collect_field_instrs(&assembled.main_part().root, &mut instrs);
    assert!(
        instrs.iter().any(|s| s == r"CITATION CIT_ch2 \l 1033"),
        "got {instrs:?}"
    );
    assert!(
        instrs.iter().any(|s| s == r"REF F_ch2 \h"),
        "got {instrs:?}"
    );
    assert!(
        instrs.iter().any(|s| s == r"PAGEREF PAGE_ch2 \h"),
        "got {instrs:?}"
    );
    assert!(
        instrs.iter().any(|s| s == r"NOTEREF NOTE_ch2 \h"),
        "got {instrs:?}"
    );
    assert!(
        instrs.iter().any(|s| s == r#"REF "Intro_ch2" \h"#),
        "got {instrs:?}"
    );
    assert!(
        instrs.iter().any(|s| s == r#" REF "Intro_ch2" \h "#),
        "got {instrs:?}"
    );
    assert!(
        instrs.iter().any(|s| s == " CITATION CIT_ch2 "),
        "got {instrs:?}"
    );
}

fn collect_hf_rids_in_doc(
    elem: &crate::OoxmlElement,
    out: &mut std::collections::BTreeSet<String>,
) {
    if (elem.is_wml("headerReference") || elem.is_wml("footerReference"))
        && let Some(rid) = elem.attr(&crate::XmlNamespace::Rels, "id")
    {
        out.insert(rid.to_owned());
    }
    for c in &elem.children {
        if let Some(ce) = c.as_element() {
            collect_hf_rids_in_doc(ce, out);
        }
    }
}

fn assert_zero_orphan_hf_parts(pkg: &OoxmlPackage) {
    use crate::opc::{REL_TYPE_FOOTER, REL_TYPE_HEADER};
    let mut ref_rids = std::collections::BTreeSet::new();
    collect_hf_rids_in_doc(&pkg.main_part().root, &mut ref_rids);
    let rels = pkg.relationships().for_owner(Some(pkg.main_part_id()));
    let mut targeted_hf_parts = std::collections::BTreeSet::new();
    for rel in rels {
        if rel.rel_type == REL_TYPE_HEADER || rel.rel_type == REL_TYPE_FOOTER {
            assert!(
                ref_rids.contains(&rel.id),
                "orphaned H/F relationship `{}` -> `{}` not referenced in document.xml",
                rel.id,
                rel.raw_target
            );
            if let Some(target) = &rel.resolved_target {
                targeted_hf_parts.insert(target.as_str().to_ascii_lowercase());
            }
        }
    }
    for part_id in pkg.parts().keys() {
        let lower = part_id.as_str().to_ascii_lowercase();
        if lower.starts_with("word/header") || lower.starts_with("word/footer") {
            assert!(
                targeted_hf_parts.contains(&lower),
                "orphaned H/F part `{}` not referenced by document.xml",
                part_id.as_str()
            );
        }
    }
}

fn build_hf_chapter(
    body_text: &str,
    header_text: &str,
    footer_text: Option<&str>,
    w_twips: &str,
    h_twips: &str,
) -> OoxmlPackage {
    use crate::opc::{CONTENT_TYPE_FOOTER, CONTENT_TYPE_HEADER, REL_TYPE_FOOTER, REL_TYPE_HEADER};
    let footer_override = footer_text
        .map(|_| {
            format!(
                r#"<Override PartName="/word/footer1.xml" ContentType="{CONTENT_TYPE_FOOTER}"/>"#
            )
        })
        .unwrap_or_default();
    let ct = format!(
        r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/><Override PartName="/word/header1.xml" ContentType="{CONTENT_TYPE_HEADER}"/>{footer_override}</Types>"#
    );
    let root_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let footer_rel = footer_text
        .map(|_| {
            format!(r#"<Relationship Id="rId4" Type="{REL_TYPE_FOOTER}" Target="footer1.xml"/>"#)
        })
        .unwrap_or_default();
    let doc_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/><Relationship Id="rId3" Type="{REL_TYPE_HEADER}" Target="header1.xml"/>{footer_rel}</Relationships>"#
    );
    let footer_ref = footer_text
        .map(|_| r#"<w:footerReference w:type="default" r:id="rId4"/>"#)
        .unwrap_or_default();
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}"><w:body><w:p><w:r><w:t>{body_text}</w:t></w:r></w:p><w:sectPr><w:headerReference w:type="default" r:id="rId3"/>{footer_ref}<w:pgSz w:w="{w_twips}" w:h="{h_twips}"/></w:sectPr></w:body></w:document>"#
    );
    let styles = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let hdr = format!(
        r#"<w:hdr xmlns:w="{WML_NS}"><w:p><w:r><w:t>{header_text}</w:t></w:r></w:p></w:hdr>"#
    );
    let mut entries: Vec<(String, &[u8])> = vec![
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
    ];
    let ftr_xml;
    if let Some(ft) = footer_text {
        ftr_xml =
            format!(r#"<w:ftr xmlns:w="{WML_NS}"><w:p><w:r><w:t>{ft}</w:t></w:r></w:p></w:ftr>"#);
        entries.push(("word/footer1.xml".to_owned(), ftr_xml.as_bytes()));
    }
    let bytes = write_zip_deterministic(&entries).unwrap();
    OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT)
        .unwrap()
        .0
}

#[test]
fn master_doc_preserves_chapter_sectpr_no_hf_orphans_and_breaks() {
    let master_pkg = build_hf_chapter("Master Cover", "Master Header", None, "12240", "15840");
    let ch1 = build_hf_chapter(
        "Chapter One",
        "Ch1 Header",
        Some("Ch1 Footer"),
        "15840",
        "12240",
    );
    let ch2 = build_hf_chapter("Chapter Two", "Ch2 Header", None, "11906", "16838");

    let mut store = TreePackageStore::new(master_pkg);
    store
        .apply_lifecycle_op(
            &LifecycleOp::InsertSubDocument {
                insert_after_block_id: None,
                target_path: "ch1.docx".to_owned(),
            },
            TransactionOptions::interactive(),
        )
        .unwrap();
    store
        .apply_lifecycle_op(
            &LifecycleOp::InsertSubDocument {
                insert_after_block_id: None,
                target_path: "ch2.docx".to_owned(),
            },
            TransactionOptions::interactive(),
        )
        .unwrap();

    // 1) With section breaks enabled: cover section break + chapter 1 & 2 sectPrs & H/F preserved.
    let assembled = assemble_master_document(
        store.package(),
        &[("ch1.docx", &ch1), ("ch2.docx", &ch2)],
        true,
    )
    .expect("assemble with section breaks");
    validate_package_invariants(&assembled).expect("valid assembled");
    assert_zero_orphan_hf_parts(&assembled);

    let body = crate::ops::section::find_body(assembled.main_part()).unwrap();
    let mid_sects: Vec<&crate::OoxmlElement> = body
        .children
        .iter()
        .filter_map(|n| n.as_element())
        .filter(|e| e.is_wml("p"))
        .filter_map(|p| {
            p.children
                .iter()
                .filter_map(|c| c.as_element())
                .find(|c| c.is_wml("pPr"))
                .and_then(|ppr| {
                    ppr.children
                        .iter()
                        .filter_map(|c| c.as_element())
                        .find(|c| c.is_wml("sectPr"))
                        .map(std::sync::Arc::as_ref)
                })
        })
        .collect();
    // Cover break + Ch1 break = 2 mid-body sectPrs, plus Ch2 trailing body sectPr.
    assert_eq!(mid_sects.len(), 2, "expected cover break + ch1 break");
    let ch1_pg_sz = mid_sects[1]
        .children
        .iter()
        .filter_map(|n| n.as_element())
        .find(|e| e.is_wml("pgSz"))
        .expect("ch1 pgSz");
    assert_eq!(ch1_pg_sz.wml_attr("w"), Some("15840"));

    let trailing = crate::ops::section::body_sect_pr(body).expect("trailing sectPr");
    let ch2_pg_sz = trailing
        .children
        .iter()
        .filter_map(|n| n.as_element())
        .find(|e| e.is_wml("pgSz"))
        .expect("ch2 pgSz");
    assert_eq!(ch2_pg_sz.wml_attr("w"), Some("11906"));

    let bytes = assembled.to_bytes().unwrap();
    let _ = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).unwrap();

    // 2) With section breaks disabled: no orphaned ch1/ch2 H/F parts left behind.
    let flat = assemble_master_document(
        store.package(),
        &[("ch1.docx", &ch1), ("ch2.docx", &ch2)],
        false,
    )
    .expect("assemble without section breaks");
    validate_package_invariants(&flat).expect("valid flat");
    assert_zero_orphan_hf_parts(&flat);

    // 3) Middle-chapter unlinking between preceding Cover and following ch2 keeps leading + trailing breaks.
    let entries = list_master_subdocs(store.package());
    let r1 = entries[0].rel_id.clone();
    store
        .apply_lifecycle_op(
            &LifecycleOp::ReplaceSubDocumentWithBlocks {
                rel_id: r1,
                subdoc_package: Box::new(ch1),
                insert_section_break: true,
            },
            TransactionOptions::interactive(),
        )
        .expect("unlink middle chapter");
    assert_zero_orphan_hf_parts(store.package());
    let unlinked_body = crate::ops::section::find_body(store.package().main_part()).unwrap();
    let unlink_mid_sects: Vec<&crate::OoxmlElement> = unlinked_body
        .children
        .iter()
        .filter_map(|n| n.as_element())
        .filter(|e| e.is_wml("p"))
        .filter_map(|p| {
            p.children
                .iter()
                .filter_map(|c| c.as_element())
                .find(|c| c.is_wml("pPr"))
                .and_then(|ppr| {
                    ppr.children
                        .iter()
                        .filter_map(|c| c.as_element())
                        .find(|c| c.is_wml("sectPr"))
                        .map(std::sync::Arc::as_ref)
                })
        })
        .collect();
    assert_eq!(
        unlink_mid_sects.len(),
        2,
        "middle chapter unlink must emit leading + trailing breaks"
    );
    let unlinked_ch1_pg_sz = unlink_mid_sects[1]
        .children
        .iter()
        .filter_map(|n| n.as_element())
        .find(|e| e.is_wml("pgSz"))
        .expect("unlinked ch1 pgSz");
    assert_eq!(unlinked_ch1_pg_sz.wml_attr("w"), Some("15840"));
}

fn build_master_with_raw_body(body_inner_xml: &str, rels_xml: &str) -> OoxmlPackage {
    let ct = format!(
        r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/></Types>"#
    );
    let root_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/>{rels_xml}</Relationships>"#
    );
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}"><w:body>{body_inner_xml}<w:sectPr><w:pgSz w:w="12240" w:h="15840"/></w:sectPr></w:body></w:document>"#
    );
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style></w:styles>"#
    );
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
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
    OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT)
        .unwrap()
        .0
}

fn collect_all_para_texts(elem: &crate::OoxmlElement, out: &mut Vec<String>) {
    if elem.is_wml("p") {
        let mut text = String::new();
        fn gather_t(e: &crate::OoxmlElement, buf: &mut String) {
            if e.is_wml("t") {
                for n in &e.children {
                    if let Some(t) = n.as_text() {
                        buf.push_str(&t.value);
                    }
                }
            }
            for c in &e.children {
                if let Some(ce) = c.as_element() {
                    gather_t(ce, buf);
                }
            }
        }
        gather_t(elem, &mut text);
        out.push(text);
        return;
    }
    for c in &elem.children {
        if let Some(ce) = c.as_element() {
            collect_all_para_texts(ce, out);
        }
    }
}

#[test]
fn master_doc_ecma376_paragraph_wrapping_and_legacy_mixed_compat() {
    // 1) InsertSubDocument wraps <w:subDoc/> inside <w:p> child of w:body.
    let mut store = TreePackageStore::new(OoxmlPackage::new_blank());
    store
        .apply_lifecycle_op(
            &LifecycleOp::InsertSubDocument {
                insert_after_block_id: None,
                target_path: "ch1.docx".to_owned(),
            },
            TransactionOptions::interactive(),
        )
        .unwrap();
    let body = crate::ops::section::find_body(store.package().main_part()).unwrap();
    let wrapper_p = body
        .children
        .iter()
        .filter_map(|n| n.as_element())
        .find(|e| {
            e.is_wml("p")
                && e.children
                    .iter()
                    .any(|c| c.as_element().is_some_and(|s| s.is_wml("subDoc")))
        })
        .expect("inserted subDoc must be wrapped in w:p");
    assert_eq!(wrapper_p.kind, crate::NodeKind::Paragraph);
    let serialized = String::from_utf8(
        crate::serialize::serialize_ooxml_part(store.package().main_part()).unwrap(),
    )
    .unwrap();
    assert!(serialized.contains("<w:p><w:subDoc "));

    // 2) Mixed legacy bare <w:subDoc/> + <w:p><w:subDoc/></w:p> + <w:p> with sibling runs.
    let mixed_rels = format!(
        r#"<Relationship Id="rId10" Type="{REL_TYPE_SUBDOCUMENT}" Target="ch1.docx" TargetMode="External"/>
               <Relationship Id="rId11" Type="{REL_TYPE_SUBDOCUMENT}" Target="ch2.docx" TargetMode="External"/>
               <Relationship Id="rId12" Type="{REL_TYPE_SUBDOCUMENT}" Target="ch3.docx" TargetMode="External"/>"#
    );
    let mixed_body = r#"
            <w:subDoc r:id="rId10"/>
            <w:p><w:pPr><w:jc w:val="center"/></w:pPr><w:subDoc r:id="rId11"/></w:p>
            <w:p><w:pPr><w:jc w:val="right"/></w:pPr><w:r><w:t>Before</w:t></w:r><w:subDoc r:id="rId12"/><w:r><w:t>After</w:t></w:r></w:p>
        "#;
    let mixed_pkg = build_master_with_raw_body(mixed_body, &mixed_rels);
    assert_eq!(
        list_master_subdocs(&mixed_pkg)
            .iter()
            .map(|e| e.rel_id.as_str())
            .collect::<Vec<_>>(),
        vec!["rId10", "rId11", "rId12"]
    );

    // Reorder across mixed bare + wrapped hosts.
    let mut mixed_store = TreePackageStore::new(mixed_pkg);
    mixed_store
        .apply_lifecycle_op(
            &LifecycleOp::ReorderSubDocuments {
                rel_ids: vec!["rId12".to_owned(), "rId10".to_owned(), "rId11".to_owned()],
            },
            TransactionOptions::interactive(),
        )
        .expect("reorder mixed hosts");
    assert_eq!(
        list_master_subdocs(mixed_store.package())
            .iter()
            .map(|e| e.rel_id.as_str())
            .collect::<Vec<_>>(),
        vec!["rId12", "rId10", "rId11"]
    );

    // Remove rId11 (only non-pPr child of w:p): removes enclosing w:p.
    let before_p_count = crate::ops::section::find_body(mixed_store.package().main_part())
        .unwrap()
        .children
        .iter()
        .filter(|n| n.as_element().is_some_and(|e| e.is_wml("p")))
        .count();
    mixed_store
        .apply_lifecycle_op(
            &LifecycleOp::RemoveSubDocument {
                rel_id: "rId11".to_owned(),
            },
            TransactionOptions::interactive(),
        )
        .expect("remove wrapped pure subdoc");
    let after_p_count = crate::ops::section::find_body(mixed_store.package().main_part())
        .unwrap()
        .children
        .iter()
        .filter(|n| n.as_element().is_some_and(|e| e.is_wml("p")))
        .count();
    assert_eq!(after_p_count, before_p_count - 1);

    // Remove rId12 (sibling runs present): preserves w:p and sibling runs!
    mixed_store
        .apply_lifecycle_op(
            &LifecycleOp::RemoveSubDocument {
                rel_id: "rId12".to_owned(),
            },
            TransactionOptions::interactive(),
        )
        .expect("remove inline subdoc with sibling runs");
    let mut texts = Vec::new();
    collect_all_para_texts(&mixed_store.package().main_part().root, &mut texts);
    assert!(texts.iter().any(|t| t == "BeforeAfter"));
    assert_eq!(list_master_subdocs(mixed_store.package()).len(), 1);

    // 3) Split & hoist on assemble_master_document and ReplaceSubDocumentWithBlocks.
    let ch1 = build_chapter_package(
        "LegacyBody",
        b"P1",
        "https://a.test",
        "B1",
        "N1",
        None,
        None,
    );
    let ch2 = build_chapter_package(
        "PureWrapped",
        b"P2",
        "https://b.test",
        "B2",
        "N2",
        None,
        None,
    );
    let ch3 = build_chapter_package(
        "InlineSplit",
        b"P3",
        "https://c.test",
        "B3",
        "N3",
        None,
        None,
    );

    let fresh_mixed = build_master_with_raw_body(mixed_body, &mixed_rels);
    let assembled = assemble_master_document(
        &fresh_mixed,
        &[("ch1.docx", &ch1), ("ch2.docx", &ch2), ("ch3.docx", &ch3)],
        false,
    )
    .expect("assemble mixed");
    validate_package_invariants(&assembled).expect("valid assembled");

    // Verify NO <w:p> is nested inside another <w:p>, and Before/InlineSplit/After are hoisted in order.
    let assembled_body = crate::ops::section::find_body(assembled.main_part()).unwrap();
    for child in &assembled_body.children {
        if let Some(p) = child.as_element()
            && p.is_wml("p")
        {
            assert!(
                !p.children
                    .iter()
                    .any(|c| c.as_element().is_some_and(|e| e.is_wml("p"))),
                "w:p must never be nested inside w:p"
            );
        }
    }
    let mut body_texts = Vec::new();
    collect_all_para_texts(assembled_body, &mut body_texts);
    assert_eq!(
        body_texts,
        vec![
            "LegacyBodyLink",
            "PureWrappedLink",
            "Before",
            "InlineSplitLink",
            "After"
        ]
    );

    // Also verify ReplaceSubDocumentWithBlocks splits & hoists [Before, InlineSplitLink, After] with section breaks.
    let mut split_store = TreePackageStore::new(fresh_mixed);
    split_store
        .apply_lifecycle_op(
            &LifecycleOp::ReplaceSubDocumentWithBlocks {
                rel_id: "rId12".to_owned(),
                subdoc_package: Box::new(ch3),
                insert_section_break: true,
            },
            TransactionOptions::interactive(),
        )
        .expect("unlink split subdoc");
    let mut unlink_texts = Vec::new();
    collect_all_para_texts(&split_store.package().main_part().root, &mut unlink_texts);
    assert!(unlink_texts.contains(&"Before".to_owned()));
    assert!(unlink_texts.contains(&"InlineSplitLink".to_owned()));
    assert!(unlink_texts.contains(&"After".to_owned()));
}

#[test]
fn master_doc_subdoc_uri_and_path_helpers_cover_valid_and_hostile_inputs() {
    use super::{
        MAX_SUBDOC_TARGET_LEN, decode_subdoc_target_to_path, encode_subdoc_target_uri,
        validate_subdoc_target_path,
    };
    use std::path::PathBuf;

    assert_eq!(
        decode_subdoc_target_to_path("Chapter%201.docx").unwrap(),
        PathBuf::from("Chapter 1.docx")
    );
    assert_eq!(
        decode_subdoc_target_to_path("chapters/caf%C3%A9%201.docx").unwrap(),
        PathBuf::from("chapters/café 1.docx")
    );
    assert_eq!(
        decode_subdoc_target_to_path("../shared/ch%201.docx").unwrap(),
        PathBuf::from("../shared/ch 1.docx")
    );
    assert_eq!(
        decode_subdoc_target_to_path("file:///C:/Book/ch%201.docx").unwrap(),
        PathBuf::from("C:/Book/ch 1.docx")
    );
    assert_eq!(
        decode_subdoc_target_to_path("file://localhost/C:/Book/ch%201.docx").unwrap(),
        PathBuf::from("C:/Book/ch 1.docx")
    );
    assert_eq!(
        decode_subdoc_target_to_path("file:///dir/ch%201.docx").unwrap(),
        PathBuf::from("/dir/ch 1.docx")
    );

    assert!(validate_subdoc_target_path("Chapter%201.docx").is_ok());
    assert!(validate_subdoc_target_path("../shared/ch1.docx").is_ok());
    assert!(validate_subdoc_target_path("file:///C:/Book/ch1.docx").is_ok());

    assert_eq!(
        encode_subdoc_target_uri(r"chapters\Chapter 1 (Draft #2).docx"),
        "chapters/Chapter%201%20%28Draft%20%232%29.docx"
    );
    assert_eq!(
        encode_subdoc_target_uri("file:///C:/Book/ch 1_~v2.docx"),
        "file:///C:/Book/ch%201_~v2.docx"
    );
    let roundtrip = encode_subdoc_target_uri(r"sub dir\café #1.docx");
    assert_eq!(
        decode_subdoc_target_to_path(&roundtrip).unwrap(),
        PathBuf::from("sub dir/café #1.docx")
    );

    let oversized = format!("{}.docx", "a".repeat(MAX_SUBDOC_TARGET_LEN));
    for hostile in [
        "",
        oversized.as_str(),
        "bad\0.docx",
        "bad%00.docx",
        "bad\n.docx",
        "bad%0A.docx",
        "bad\u{0007}.docx",
        "\\\\server\\share\\ch1.docx",
        "//server/share/ch1.docx",
        "/\\server\\share\\ch1.docx",
        "\\/server/share/ch1.docx",
        "http://example.com/ch1.docx",
        "https://example.com/ch1.docx",
        "ftp://example.com/ch1.docx",
        "mailto:user@example.com",
        "file://evil-host/share/ch1.docx",
        "file:/relative/ch1.docx",
        "file:///",
        "file:///C:/Book/%ZZ.docx",
        "file:///C:/Book/%FF.docx",
        "file:///%5c%5cevil-host/share/ch1.docx",
        "C:relative.docx",
        "ch1.docx:stream",
        "CON.docx",
        "PRN",
        "AUX.docx",
        "NUL.docx",
        "chapters/COM1.docx",
        "chapters/lpt9.docx",
    ] {
        assert!(
            decode_subdoc_target_to_path(hostile).is_err(),
            "expected hostile target `{hostile}` to fail decode"
        );
        assert!(
            validate_subdoc_target_path(hostile).is_err(),
            "expected hostile target `{hostile}` to fail validate"
        );
    }
}

#[test]
fn master_doc_merges_comments_threading_smartart_charts_and_hf_remaps() {
    use crate::namespaces::{DGM_NS, DSP_NS};
    use crate::opc::relationships::{REL_TYPE_CHART, REL_TYPE_DIAGRAM_DRAWING};
    use crate::opc::{
        CONTENT_TYPE_COMMENTS, CONTENT_TYPE_COMMENTS_EXTENDED, CONTENT_TYPE_COMMENTS_EXTENSIBLE,
        CONTENT_TYPE_COMMENTS_IDS, CONTENT_TYPE_DIAGRAM_COLORS, CONTENT_TYPE_DIAGRAM_DATA,
        CONTENT_TYPE_DIAGRAM_LAYOUT, CONTENT_TYPE_DIAGRAM_QUICK_STYLE, CONTENT_TYPE_HEADER,
        REL_TYPE_COMMENTS, REL_TYPE_COMMENTS_EXTENDED, REL_TYPE_COMMENTS_EXTENSIBLE,
        REL_TYPE_COMMENTS_IDS, REL_TYPE_DIAGRAM_COLORS, REL_TYPE_DIAGRAM_DATA,
        REL_TYPE_DIAGRAM_LAYOUT, REL_TYPE_DIAGRAM_QUICK_STYLE, REL_TYPE_HEADER, REL_TYPE_PACKAGE,
    };

    let build_rich_chapter = |tag: &str,
                              chart_data: &[u8],
                              img_data: &[u8],
                              comment_img: &[u8]|
     -> OoxmlPackage {
        let ct = format!(
            r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}">
                    <Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/>
                    <Default Extension="xml" ContentType="application/xml"/>
                    <Default Extension="png" ContentType="image/png"/>
                    <Default Extension="xlsx" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet"/>
                    <Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/>
                    <Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/>
                    <Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/>
                    <Override PartName="/word/numbering.xml" ContentType="{CONTENT_TYPE_NUMBERING}"/>
                    <Override PartName="/word/header1.xml" ContentType="{CONTENT_TYPE_HEADER}"/>
                    <Override PartName="/word/comments.xml" ContentType="{CONTENT_TYPE_COMMENTS}"/>
                    <Override PartName="/word/commentsExtended.xml" ContentType="{CONTENT_TYPE_COMMENTS_EXTENDED}"/>
                    <Override PartName="/word/commentsIds.xml" ContentType="{CONTENT_TYPE_COMMENTS_IDS}"/>
                    <Override PartName="/word/commentsExtensible.xml" ContentType="{CONTENT_TYPE_COMMENTS_EXTENSIBLE}"/>
                    <Override PartName="/word/diagrams/data1.xml" ContentType="{CONTENT_TYPE_DIAGRAM_DATA}"/>
                    <Override PartName="/word/diagrams/layout1.xml" ContentType="{CONTENT_TYPE_DIAGRAM_LAYOUT}"/>
                    <Override PartName="/word/diagrams/colors1.xml" ContentType="{CONTENT_TYPE_DIAGRAM_COLORS}"/>
                    <Override PartName="/word/diagrams/quickStyle1.xml" ContentType="{CONTENT_TYPE_DIAGRAM_QUICK_STYLE}"/>
                    <Override PartName="/word/diagrams/drawing1.xml" ContentType="application/vnd.ms-office.drawingml.diagramDrawing+xml"/>
                    <Override PartName="/word/charts/chart1.xml" ContentType="application/vnd.openxmlformats-officedocument.drawingml.chart+xml"/>
                </Types>"#
        );
        let root_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
        );
        let doc_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}">
                    <Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/>
                    <Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/>
                    <Relationship Id="rId3" Type="{REL_TYPE_NUMBERING}" Target="numbering.xml"/>
                    <Relationship Id="rId4" Type="{REL_TYPE_HEADER}" Target="header1.xml"/>
                    <Relationship Id="rId5" Type="{REL_TYPE_COMMENTS}" Target="comments.xml"/>
                    <Relationship Id="rId6" Type="{REL_TYPE_COMMENTS_EXTENDED}" Target="commentsExtended.xml"/>
                    <Relationship Id="rId7" Type="{REL_TYPE_COMMENTS_IDS}" Target="commentsIds.xml"/>
                    <Relationship Id="rId8" Type="{REL_TYPE_COMMENTS_EXTENSIBLE}" Target="commentsExtensible.xml"/>
                    <Relationship Id="rId9" Type="{REL_TYPE_DIAGRAM_DATA}" Target="diagrams/data1.xml"/>
                    <Relationship Id="rId10" Type="{REL_TYPE_DIAGRAM_LAYOUT}" Target="diagrams/layout1.xml"/>
                    <Relationship Id="rId11" Type="{REL_TYPE_DIAGRAM_COLORS}" Target="diagrams/colors1.xml"/>
                    <Relationship Id="rId12" Type="{REL_TYPE_DIAGRAM_QUICK_STYLE}" Target="diagrams/quickStyle1.xml"/>
                    <Relationship Id="rId13" Type="{REL_TYPE_CHART}" Target="charts/chart1.xml"/>
                </Relationships>"#
        );
        let hdr_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_IMAGE}" Target="media/hdr_img.png"/></Relationships>"#
        );
        let cmt_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}">
                    <Relationship Id="rId1" Type="{REL_TYPE_IMAGE}" Target="media/cmt_img.png"/>
                    <Relationship Id="rId2" Type="{REL_TYPE_HYPERLINK}" Target="https://example.com/{tag}" TargetMode="External"/>
                </Relationships>"#
        );
        let data_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_DIAGRAM_DRAWING}" Target="drawing1.xml"/></Relationships>"#
        );
        let drw_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_IMAGE}" Target="../media/hdr_img.png"/></Relationships>"#
        );
        let chart_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_PACKAGE}" Target="../embeddings/data1.xlsx"/></Relationships>"#
        );

        let doc = format!(
            r#"<w:document xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:wp="http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing" xmlns:dgm="{DGM_NS}" xmlns:c="http://schemas.openxmlformats.org/drawingml/2006/chart">
                    <w:body>
                        <w:p>
                            <w:bookmarkStart w:id="0" w:name="Sec"/>
                            <w:commentRangeStart w:id="0"/>
                            <w:r><w:t>{tag}</w:t></w:r>
                            <w:commentRangeEnd w:id="0"/>
                            <w:r><w:commentReference w:id="0"/></w:r>
                            <w:commentRangeStart w:id="1"/>
                            <w:commentRangeEnd w:id="1"/>
                            <w:r><w:commentReference w:id="1"/></w:r>
                            <w:bookmarkEnd w:id="0"/>
                            <w:r><w:drawing><wp:inline><wp:extent cx="914400" cy="914400"/><a:graphic><a:graphicData uri="{DGM_NS}"><dgm:relIds r:dm="rId9" r:lo="rId10" r:qs="rId12" r:cs="rId11"/></a:graphicData></a:graphic></wp:inline></w:drawing></w:r>
                            <w:r><w:drawing><wp:inline><wp:extent cx="914400" cy="914400"/><a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/chart"><c:chart r:id="rId13"/></a:graphicData></a:graphic></wp:inline></w:drawing></w:r>
                        </w:p>
                        <w:sectPr><w:headerReference w:type="default" r:id="rId4"/><w:pgSz w:w="12240" w:h="15840"/></w:sectPr>
                    </w:body>
                </w:document>"#
        );
        let hdr = format!(
            r#"<w:hdr xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:wp="http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing" xmlns:pic="http://schemas.openxmlformats.org/drawingml/2006/picture">
                    <w:p>
                        <w:pPr><w:numPr><w:ilvl w:val="0"/><w:numId w:val="1"/></w:numPr></w:pPr>
                        <w:fldSimple w:instr="REF Sec \h"><w:r><w:t>1</w:t></w:r></w:fldSimple>
                        <w:fldSimple w:instr="CITATION RefTag \l 1033"><w:r><w:t>(RefTag)</w:t></w:r></w:fldSimple>
                        <w:r><w:drawing><wp:inline><wp:extent cx="100" cy="100"/><a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/picture"><pic:pic><pic:blipFill><a:blip r:embed="rId1"/></pic:blipFill></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing></w:r>
                    </w:p>
                </w:hdr>"#
        );
        let comments = format!(
            r#"<w:comments xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}" xmlns:w14="http://schemas.microsoft.com/office/word/2010/wordml" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:wp="http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing" xmlns:pic="http://schemas.openxmlformats.org/drawingml/2006/picture">
                    <w:comment w:id="0" w:author="Alice">
                        <w:p w14:paraId="11111111">
                            <w:hyperlink r:id="rId2"><w:r><w:t>Root {tag}</w:t></w:r></w:hyperlink>
                            <w:r><w:drawing><wp:inline><wp:extent cx="100" cy="100"/><a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/picture"><pic:pic><pic:blipFill><a:blip r:embed="rId1"/></pic:blipFill></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing></w:r>
                        </w:p>
                    </w:comment>
                    <w:comment w:id="1" w:author="Bob">
                        <w:p w14:paraId="22222222"><w:r><w:t>Reply {tag}</w:t></w:r></w:p>
                    </w:comment>
                </w:comments>"#
        );
        let comments_ex = r#"<w15:commentsEx xmlns:w15="http://schemas.microsoft.com/office/word/2012/wordml">
                <w15:commentEx w15:paraId="11111111" w15:done="0"/>
                <w15:commentEx w15:paraId="22222222" w15:paraIdParent="11111111" w15:done="1"/>
            </w15:commentsEx>"#;
        let comments_ids = r#"<w16cid:commentsIds xmlns:w16cid="http://schemas.microsoft.com/office/word/2016/wordml/cid">
                <w16cid:commentId w16cid:paraId="11111111" w16cid:durableId="AAAAAAAA"/>
                <w16cid:commentId w16cid:paraId="22222222" w16cid:durableId="BBBBBBBB"/>
            </w16cid:commentsIds>"#;
        let comments_cex = r#"<w16cex:commentsExtensible xmlns:w16cex="http://schemas.microsoft.com/office/word/2018/wordml/cex">
                <w16cex:commentExtensible w16cex:durableId="AAAAAAAA" w16cex:dateUtc="2026-01-01T00:00:00Z"/>
                <w16cex:commentExtensible w16cex:durableId="BBBBBBBB" w16cex:dateUtc="2026-01-01T00:01:00Z"/>
            </w16cex:commentsExtensible>"#;
        let data1 = format!(
            r#"<dgm:dataModel xmlns:dgm="{DGM_NS}" xmlns:dsp="{DSP_NS}"><dgm:extLst><dgm:ext uri="http://schemas.microsoft.com/office/drawing/2008/diagram"><dsp:dataModelExt relId="rId1"/></dgm:ext></dgm:extLst></dgm:dataModel>"#
        );
        let drawing1 = format!(
            r#"<dsp:drawing xmlns:dsp="{DSP_NS}" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:r="{RELS_NS}"><dsp:spTree><dsp:sp><a:blip r:embed="rId1"/></dsp:sp></dsp:spTree></dsp:drawing>"#
        );
        let layout1 = format!(r#"<dgm:layoutDef xmlns:dgm="{DGM_NS}"/>"#);
        let colors1 = format!(r#"<dgm:colorsDef xmlns:dgm="{DGM_NS}"/>"#);
        let qs1 = format!(r#"<dgm:styleDef xmlns:dgm="{DGM_NS}"/>"#);
        let chart1 = format!(
            r#"<c:chartSpace xmlns:c="http://schemas.openxmlformats.org/drawingml/2006/chart" xmlns:r="{RELS_NS}"><c:externalData r:id="rId1"/></c:chartSpace>"#
        );
        let styles = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
        let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
        let numbering = format!(
            r#"<w:numbering xmlns:w="{WML_NS}"><w:abstractNum w:abstractNumId="0"><w:lvl w:ilvl="0"><w:start w:val="1"/><w:numFmt w:val="decimal"/><w:lvlText w:val="%1."/><w:lvlJc w:val="left"/></w:lvl></w:abstractNum><w:num w:numId="1"><w:abstractNumId w:val="0"/></w:num></w:numbering>"#
        );
        let bytes = write_zip_deterministic(&[
            ("[Content_Types].xml".to_owned(), ct.as_bytes()),
            ("_rels/.rels".to_owned(), root_rels.as_bytes()),
            (
                "word/_rels/document.xml.rels".to_owned(),
                doc_rels.as_bytes(),
            ),
            (
                "word/_rels/header1.xml.rels".to_owned(),
                hdr_rels.as_bytes(),
            ),
            (
                "word/_rels/comments.xml.rels".to_owned(),
                cmt_rels.as_bytes(),
            ),
            (
                "word/diagrams/_rels/data1.xml.rels".to_owned(),
                data_rels.as_bytes(),
            ),
            (
                "word/diagrams/_rels/drawing1.xml.rels".to_owned(),
                drw_rels.as_bytes(),
            ),
            (
                "word/charts/_rels/chart1.xml.rels".to_owned(),
                chart_rels.as_bytes(),
            ),
            ("word/document.xml".to_owned(), doc.as_bytes()),
            ("word/styles.xml".to_owned(), styles.as_bytes()),
            ("word/settings.xml".to_owned(), settings.as_bytes()),
            ("word/numbering.xml".to_owned(), numbering.as_bytes()),
            ("word/header1.xml".to_owned(), hdr.as_bytes()),
            ("word/comments.xml".to_owned(), comments.as_bytes()),
            (
                "word/commentsExtended.xml".to_owned(),
                comments_ex.as_bytes(),
            ),
            ("word/commentsIds.xml".to_owned(), comments_ids.as_bytes()),
            (
                "word/commentsExtensible.xml".to_owned(),
                comments_cex.as_bytes(),
            ),
            ("word/diagrams/data1.xml".to_owned(), data1.as_bytes()),
            ("word/diagrams/layout1.xml".to_owned(), layout1.as_bytes()),
            ("word/diagrams/colors1.xml".to_owned(), colors1.as_bytes()),
            ("word/diagrams/quickStyle1.xml".to_owned(), qs1.as_bytes()),
            ("word/diagrams/drawing1.xml".to_owned(), drawing1.as_bytes()),
            ("word/charts/chart1.xml".to_owned(), chart1.as_bytes()),
            ("word/media/hdr_img.png".to_owned(), img_data),
            ("word/media/cmt_img.png".to_owned(), comment_img),
            ("word/embeddings/data1.xlsx".to_owned(), chart_data),
        ])
        .unwrap();
        let mut pkg = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT)
            .unwrap()
            .0;
        let mut bib = BibliographyStore {
            selected_style: CitationStyle::Apa,
            ..BibliographyStore::default()
        };
        bib.sources.insert(
            "RefTag".to_owned(),
            BibSource {
                tag: "RefTag".to_owned(),
                source_type: BibSourceType::Book,
                title: format!("Book {tag}"),
                authors: vec![BibAuthor {
                    first: "Ada".to_owned(),
                    middle: String::new(),
                    last: "Lovelace".to_owned(),
                    corporate: None,
                }],
                year: "2024".to_owned(),
                ..BibSource::default()
            },
        );
        write_bibliography_to_package_with_parts(&mut pkg, &bib).unwrap();
        pkg
    };

    let ch1 = build_rich_chapter("One", b"XLSX_ONE", b"HDR_ONE", b"CMT_ONE");
    let ch2 = build_rich_chapter("Two", b"XLSX_TWO", b"HDR_TWO", b"CMT_TWO");

    let mut store = TreePackageStore::new(OoxmlPackage::new_blank());
    store
        .apply_lifecycle_op(
            &LifecycleOp::InsertSubDocument {
                insert_after_block_id: None,
                target_path: "ch1.docx".to_owned(),
            },
            TransactionOptions::interactive(),
        )
        .unwrap();
    store
        .apply_lifecycle_op(
            &LifecycleOp::InsertSubDocument {
                insert_after_block_id: None,
                target_path: "ch2.docx".to_owned(),
            },
            TransactionOptions::interactive(),
        )
        .unwrap();

    let assembled = assemble_master_document(
        store.package(),
        &[("ch1.docx", &ch1), ("ch2.docx", &ch2)],
        true,
    )
    .expect("assemble rich chapters");
    validate_package_invariants(&assembled).expect("valid rich assembled package");

    // 1) Comments + threading + comment-owned media/hyperlinks merged without ID collisions.
    let comments_part = assembled
        .part(&PartId::new("word/comments.xml").unwrap())
        .expect("merged comments.xml");
    let comment_elems: Vec<&crate::OoxmlElement> = comments_part
        .root
        .children
        .iter()
        .filter_map(|n| n.as_element().map(std::sync::Arc::as_ref))
        .filter(|e| e.kind == crate::NodeKind::Comment)
        .collect();
    assert_eq!(comment_elems.len(), 4);
    let cmt_ids: std::collections::BTreeSet<&str> = comment_elems
        .iter()
        .filter_map(|e| e.wml_attr("id"))
        .collect();
    assert_eq!(cmt_ids.len(), 4, "all 4 comment IDs must be unique");

    let cmt_ex = assembled
        .part(&PartId::new("word/commentsExtended.xml").unwrap())
        .expect("merged commentsExtended.xml");
    assert_eq!(cmt_ex.root.children.len(), 4);
    // Reply paraIdParent in ch2 must point to ch2's remapped root paraId (not ch1's "11111111").
    let ch2_root_para_id = comment_elems[2].children[0]
        .as_element()
        .unwrap()
        .attr(&crate::XmlNamespace::W14, "paraId")
        .unwrap()
        .to_owned();
    let ch2_reply_para_id = comment_elems[3].children[0]
        .as_element()
        .unwrap()
        .attr(&crate::XmlNamespace::W14, "paraId")
        .unwrap()
        .to_owned();
    assert_ne!(ch2_root_para_id, "11111111");
    let ch2_reply_ex = cmt_ex.root.children[3].as_element().unwrap();
    assert_eq!(
        ch2_reply_ex
            .attr(&crate::XmlNamespace::W15, "paraId")
            .unwrap()
            .to_ascii_uppercase(),
        ch2_reply_para_id.to_ascii_uppercase()
    );
    assert_eq!(
        ch2_reply_ex
            .attr(&crate::XmlNamespace::W15, "paraIdParent")
            .unwrap()
            .to_ascii_uppercase(),
        ch2_root_para_id.to_ascii_uppercase()
    );

    let cmt_ids_part = assembled
        .part(&PartId::new("word/commentsIds.xml").unwrap())
        .expect("merged commentsIds.xml");
    assert_eq!(cmt_ids_part.root.children.len(), 4);
    let cmt_cex_part = assembled
        .part(&PartId::new("word/commentsExtensible.xml").unwrap())
        .expect("merged commentsExtensible.xml");
    assert_eq!(cmt_cex_part.root.children.len(), 4);
    // Verify durableId remapping matches between commentsIds and commentsExtensible.
    let ch2_durable_in_ids = cmt_ids_part.root.children[2]
        .as_element()
        .unwrap()
        .attributes
        .iter()
        .find(|a| a.local_name.as_ref() == "durableId")
        .unwrap()
        .value
        .to_string();
    let ch2_durable_in_cex = cmt_cex_part.root.children[2]
        .as_element()
        .unwrap()
        .attributes
        .iter()
        .find(|a| a.local_name.as_ref() == "durableId")
        .unwrap()
        .value
        .to_string();
    assert_ne!(ch2_durable_in_ids, "AAAAAAAA");
    assert_eq!(ch2_durable_in_ids, ch2_durable_in_cex);

    assert!(
        assembled
            .raw_parts()
            .values()
            .any(|b| b.as_slice() == b"CMT_ONE")
    );
    assert!(
        assembled
            .raw_parts()
            .values()
            .any(|b| b.as_slice() == b"CMT_TWO")
    );

    // 2) SmartArt + Charts + nested embeddings/drawings preserved for both chapters.
    assert!(
        assembled
            .raw_parts()
            .values()
            .any(|b| b.as_slice() == b"XLSX_ONE")
    );
    assert!(
        assembled
            .raw_parts()
            .values()
            .any(|b| b.as_slice() == b"XLSX_TWO")
    );
    assert!(
        assembled
            .parts()
            .keys()
            .any(|p| p.as_str().starts_with("word/diagrams/subdoc_1_drawing"))
    );
    assert!(
        assembled
            .parts()
            .keys()
            .any(|p| p.as_str().starts_with("word/diagrams/subdoc_2_drawing"))
    );
    assert!(
        assembled
            .parts()
            .keys()
            .any(|p| p.as_str().starts_with("word/charts/subdoc_1_chart"))
    );
    assert!(
        assembled
            .parts()
            .keys()
            .any(|p| p.as_str().starts_with("word/charts/subdoc_2_chart"))
    );

    // 3) Header/Footer remapped numId, bm_name, bib_tag for ch2!
    let ch2_hdr_id = assembled
        .parts()
        .keys()
        .find(|p| p.as_str().starts_with("word/header_subdoc_2_"))
        .expect("ch2 header part")
        .clone();
    let ch2_hdr = assembled.part(&ch2_hdr_id).unwrap();
    let mut ch2_hdr_instrs = Vec::new();
    collect_field_instrs(&ch2_hdr.root, &mut ch2_hdr_instrs);
    assert!(
        ch2_hdr_instrs.iter().any(|i| i.contains("Sec_ch2")),
        "ch2 header must remap bookmark REF to Sec_ch2, got {ch2_hdr_instrs:?}"
    );
    assert!(
        ch2_hdr_instrs.iter().any(|i| i.contains("RefTag_ch2")),
        "ch2 header must remap CITATION to RefTag_ch2, got {ch2_hdr_instrs:?}"
    );
    // Check numId in ch2 header was remapped from 1 to 2.
    let serialized_ch2_hdr =
        String::from_utf8(crate::serialize::serialize_ooxml_part(ch2_hdr).unwrap()).unwrap();
    assert!(
        serialized_ch2_hdr.contains(r#"w:val="2""#),
        "ch2 header numId should remap to 2: {serialized_ch2_hdr}"
    );

    let bytes = assembled.to_bytes().unwrap();
    let (reopened, _) = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).unwrap();
    validate_package_invariants(&reopened).unwrap();
}

#[test]
fn master_doc_expand_collapse_extract_and_merge_subdoc_packages_roundtrip() {
    use super::{
        collapse_expanded_master_package, extract_blocks_to_subdocument_package,
        merge_subdoc_packages, merge_subdocs_into_master_with_spans,
    };
    use crate::opc::{CONTENT_TYPE_THEME, REL_TYPE_THEME};

    // Build master with cover paragraph, custom style, theme, and 2 subdoc links.
    let ct = format!(
        r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}">
                <Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/>
                <Default Extension="xml" ContentType="application/xml"/>
                <Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/>
                <Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/>
                <Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/>
                <Override PartName="/word/theme/theme1.xml" ContentType="{CONTENT_TYPE_THEME}"/>
            </Types>"#
    );
    let root_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}">
                <Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/>
                <Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/>
                <Relationship Id="rId3" Type="{REL_TYPE_THEME}" Target="theme/theme1.xml"/>
            </Relationships>"#
    );
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}"><w:body><w:p><w:r><w:t>Master Cover</w:t></w:r></w:p><w:sectPr><w:pgSz w:w="12240" w:h="15840"/></w:sectPr></w:body></w:document>"#
    );
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style><w:style w:type="paragraph" w:styleId="MasterHeading"><w:name w:val="MasterHeading"/></w:style></w:styles>"#
    );
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let theme = r#"<a:theme xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" name="RocxTheme"><a:themeElements/></a:theme>"#;
    let master_bytes = write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), doc.as_bytes()),
        ("word/styles.xml".to_owned(), styles.as_bytes()),
        ("word/settings.xml".to_owned(), settings.as_bytes()),
        ("word/theme/theme1.xml".to_owned(), theme.as_bytes()),
    ])
    .unwrap();
    let master_pkg = OoxmlPackage::from_bytes(&master_bytes, &ResourceLimits::DEFAULT)
        .unwrap()
        .0;

    let mut store = TreePackageStore::new(master_pkg);
    store
        .apply_lifecycle_op(
            &LifecycleOp::InsertSubDocument {
                insert_after_block_id: None,
                target_path: "ch1.docx".to_owned(),
            },
            TransactionOptions::interactive(),
        )
        .unwrap();
    store
        .apply_lifecycle_op(
            &LifecycleOp::InsertSubDocument {
                insert_after_block_id: None,
                target_path: "ch2.docx".to_owned(),
            },
            TransactionOptions::interactive(),
        )
        .unwrap();
    let authored_entries = list_master_subdocs(store.package());

    let ch1 = build_chapter_package(
        "Chapter One",
        b"CH1_PNG",
        "https://example.com/1",
        "BmOne",
        "NoteOne",
        Some("StyleOne"),
        Some(BibSource {
            tag: "Cite1".to_owned(),
            source_type: BibSourceType::Book,
            title: "Book One".to_owned(),
            authors: vec![BibAuthor {
                first: "A".to_owned(),
                middle: String::new(),
                last: "Author".to_owned(),
                corporate: None,
            }],
            year: "2024".to_owned(),
            ..BibSource::default()
        }),
    );
    let ch2 = build_chapter_package(
        "Chapter Two",
        b"CH2_PNG",
        "https://example.com/2",
        "BmTwo",
        "NoteTwo",
        Some("StyleTwo"),
        None,
    );

    // 1) Expand with spans.
    let (expanded, spans) = merge_subdocs_into_master_with_spans(
        store.package(),
        &[("ch1.docx", &ch1), ("ch2.docx", &ch2)],
        true,
    )
    .expect("expand with spans");
    assert_eq!(spans.len(), 2);
    assert_eq!(spans[0].rel_id, authored_entries[0].rel_id);
    assert_eq!(spans[0].target_path, "ch1.docx");
    assert!(spans[0].leading_break_id.is_some());
    assert!(spans[0].trailing_break_id.is_some());
    assert_eq!(spans[1].rel_id, authored_entries[1].rel_id);
    assert_eq!(spans[1].target_path, "ch2.docx");

    // 2) Extract chapter 1 blocks back into a fresh package (base_subdoc = None -> inherits styles + theme).
    let extracted_fresh =
        extract_blocks_to_subdocument_package(&expanded, &spans[0].block_ids, None, None)
            .expect("extract fresh subdoc");
    validate_package_invariants(&extracted_fresh).expect("valid fresh extracted");
    assert!(
        extracted_fresh
            .raw_parts()
            .values()
            .any(|b| b.as_slice() == b"CH1_PNG")
    );
    assert!(
        !extracted_fresh
            .raw_parts()
            .values()
            .any(|b| b.as_slice() == b"CH2_PNG")
    );
    assert!(
        extracted_fresh
            .relationships()
            .for_owner(Some(extracted_fresh.main_part_id()))
            .iter()
            .any(|r| r.rel_type == REL_TYPE_THEME)
    );
    let fresh_styles = extracted_fresh
        .part(&PartId::new("word/styles.xml").unwrap())
        .unwrap();
    assert!(
        fresh_styles
            .root
            .children
            .iter()
            .filter_map(|n| n.as_element())
            .any(|e| e.wml_attr("styleId") == Some("MasterHeading"))
    );

    // 3) Extract chapter 1 blocks onto `base_subdoc = Some(&ch1)` -> preserves ch1's settings/theme.
    let extracted_roundtrip =
        extract_blocks_to_subdocument_package(&expanded, &spans[0].block_ids, None, Some(&ch1))
            .expect("extract with base_subdoc");
    validate_package_invariants(&extracted_roundtrip).expect("valid base_subdoc extracted");
    assert!(
        extracted_roundtrip
            .raw_parts()
            .values()
            .any(|b| b.as_slice() == b"CH1_PNG")
    );
    assert!(
        !extracted_roundtrip
            .raw_parts()
            .values()
            .any(|b| b.as_slice() == b"CH2_PNG")
    );
    let rt_bytes = extracted_roundtrip.to_bytes().unwrap();
    let _ = OoxmlPackage::from_bytes(&rt_bytes, &ResourceLimits::DEFAULT).unwrap();

    // 4) Collapse expanded master package back to <w:p><w:subDoc/></w:p> links.
    let collapsed = collapse_expanded_master_package(&expanded, &spans).expect("collapse expanded");
    validate_package_invariants(&collapsed).expect("valid collapsed");
    let collapsed_entries = list_master_subdocs(&collapsed);
    assert_eq!(collapsed_entries.len(), 2);
    assert_eq!(collapsed_entries[0].rel_id, authored_entries[0].rel_id);
    assert_eq!(collapsed_entries[0].target_path, "ch1.docx");
    assert_eq!(collapsed_entries[1].rel_id, authored_entries[1].rel_id);
    assert_eq!(collapsed_entries[1].target_path, "ch2.docx");
    let mut collapsed_texts = Vec::new();
    collect_all_para_texts(&collapsed.main_part().root, &mut collapsed_texts);
    assert_eq!(
        collapsed_texts
            .into_iter()
            .filter(|t| !t.is_empty())
            .collect::<Vec<_>>(),
        vec!["Master Cover"]
    );

    // 5) Merge subdoc packages directly.
    let merged_pkg = merge_subdoc_packages(&ch1, &[&ch2], true).expect("merge_subdoc_packages");
    validate_package_invariants(&merged_pkg).expect("valid merged subdoc package");
    let mut merged_texts = Vec::new();
    collect_all_para_texts(&merged_pkg.main_part().root, &mut merged_texts);
    assert!(merged_texts.contains(&"Chapter OneLink".to_owned()));
    assert!(merged_texts.contains(&"Chapter TwoLink".to_owned()));
    assert!(
        merged_pkg
            .raw_parts()
            .values()
            .any(|b| b.as_slice() == b"CH1_PNG")
    );
    assert!(
        merged_pkg
            .raw_parts()
            .values()
            .any(|b| b.as_slice() == b"CH2_PNG")
    );

    // 6) Collapse still restores subDoc link when all body blocks of a span were deleted.
    let mut span_deleted_spans = spans.clone();
    span_deleted_spans[1].block_ids.clear();
    let collapsed_empty_span = collapse_expanded_master_package(&expanded, &span_deleted_spans)
        .expect("collapse with deleted span blocks");
    validate_package_invariants(&collapsed_empty_span).expect("valid collapsed empty span");
    assert_eq!(list_master_subdocs(&collapsed_empty_span).len(), 2);
}

#[test]
fn master_doc_extract_preserves_base_docprops_and_theme() {
    use super::{extract_blocks_to_subdocument_package, merge_subdocs_into_master_with_spans};

    let ch1 = build_chapter_package(
        "Chapter One",
        b"CH1_PNG",
        "https://example.com/1",
        "BmOne",
        "NoteOne",
        Some("StyleOne"),
        None,
    );
    let mut store = TreePackageStore::new(OoxmlPackage::new_blank());
    store
        .apply_lifecycle_op(
            &LifecycleOp::InsertSubDocument {
                insert_after_block_id: None,
                target_path: "ch1.docx".to_owned(),
            },
            TransactionOptions::interactive(),
        )
        .unwrap();
    let (expanded, spans) =
        merge_subdocs_into_master_with_spans(store.package(), &[("ch1.docx", &ch1)], true).unwrap();

    let mut base_with_props = ch1.clone();
    let core_xml = br#"<cp:coreProperties xmlns:cp="http://schemas.openxmlformats.org/package/2006/metadata/core-properties" xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:title>UntouchedBaseTitle</dc:title></cp:coreProperties>"#;
    let core_id = PartId::new("docProps/core.xml").unwrap();
    let core_part = crate::build_ooxml_part(
        core_id.clone(),
        crate::opc::CONTENT_TYPE_CORE_PROPERTIES,
        &crate::read_xml_bounded(core_xml, &ResourceLimits::DEFAULT).unwrap(),
        &mut crate::WarningCollector::new(16),
    )
    .unwrap();
    crate::ensure_part(&mut base_with_props, core_part).unwrap();
    crate::add_relationship(
        &mut base_with_props,
        None,
        crate::opc::REL_TYPE_CORE_PROPERTIES,
        "docProps/core.xml",
        crate::opc::TargetMode::Internal,
    )
    .unwrap();
    let extracted_with_props = extract_blocks_to_subdocument_package(
        &expanded,
        &spans[0].block_ids,
        None,
        Some(&base_with_props),
    )
    .expect("extract preserving base docProps");
    validate_package_invariants(&extracted_with_props).unwrap();
    assert!(extracted_with_props.part(&core_id).is_some());
}

fn count_elem_name(elem: &crate::OoxmlElement, local: &str) -> usize {
    let mut count = usize::from(elem.local_name.as_ref() == local);
    for child in &elem.children {
        if let Some(ce) = child.as_element() {
            count += count_elem_name(ce, local);
        }
    }
    count
}

fn collect_marker_ids_by_local(elem: &crate::OoxmlElement, local: &str, out: &mut Vec<String>) {
    if elem.local_name.as_ref() == local
        && let Some(id) = elem.wml_attr("id")
    {
        out.push(id.to_owned());
    }
    for child in &elem.children {
        if let Some(ce) = child.as_element() {
            collect_marker_ids_by_local(ce, local, out);
        }
    }
}

fn build_rich_monolithic_review_source() -> OoxmlPackage {
    use crate::opc::{
        CONTENT_TYPE_COMMENTS, CONTENT_TYPE_COMMENTS_EXTENDED, CONTENT_TYPE_COMMENTS_EXTENSIBLE,
        CONTENT_TYPE_COMMENTS_IDS, CONTENT_TYPE_CORE_PROPERTIES, CONTENT_TYPE_ENDNOTES,
        CONTENT_TYPE_EXTENDED_PROPERTIES, CONTENT_TYPE_FOOTNOTES, CONTENT_TYPE_HEADER,
        CONTENT_TYPE_PEOPLE, REL_TYPE_COMMENTS, REL_TYPE_COMMENTS_EXTENDED,
        REL_TYPE_COMMENTS_EXTENSIBLE, REL_TYPE_COMMENTS_IDS, REL_TYPE_CORE_PROPERTIES,
        REL_TYPE_ENDNOTES, REL_TYPE_EXTENDED_PROPERTIES, REL_TYPE_FOOTNOTES, REL_TYPE_HEADER,
        REL_TYPE_PEOPLE,
    };

    let ct = format!(
        r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}">
                <Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/>
                <Default Extension="xml" ContentType="application/xml"/>
                <Default Extension="png" ContentType="image/png"/>
                <Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/>
                <Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/>
                <Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/>
                <Override PartName="/word/people.xml" ContentType="{CONTENT_TYPE_PEOPLE}"/>
                <Override PartName="/word/fontTable.xml" ContentType="{}"/>
                <Override PartName="/word/webSettings.xml" ContentType="{}"/>
                <Override PartName="/word/numbering.xml" ContentType="{CONTENT_TYPE_NUMBERING}"/>
                <Override PartName="/word/header1.xml" ContentType="{CONTENT_TYPE_HEADER}"/>
                <Override PartName="/word/header2.xml" ContentType="{CONTENT_TYPE_HEADER}"/>
                <Override PartName="/word/footnotes.xml" ContentType="{CONTENT_TYPE_FOOTNOTES}"/>
                <Override PartName="/word/endnotes.xml" ContentType="{CONTENT_TYPE_ENDNOTES}"/>
                <Override PartName="/word/comments.xml" ContentType="{CONTENT_TYPE_COMMENTS}"/>
                <Override PartName="/word/commentsExtended.xml" ContentType="{CONTENT_TYPE_COMMENTS_EXTENDED}"/>
                <Override PartName="/word/commentsIds.xml" ContentType="{CONTENT_TYPE_COMMENTS_IDS}"/>
                <Override PartName="/word/commentsExtensible.xml" ContentType="{CONTENT_TYPE_COMMENTS_EXTENSIBLE}"/>
                <Override PartName="/docProps/core.xml" ContentType="{CONTENT_TYPE_CORE_PROPERTIES}"/>
                <Override PartName="/docProps/app.xml" ContentType="{CONTENT_TYPE_EXTENDED_PROPERTIES}"/>
            </Types>"#,
        super::CONTENT_TYPE_FONT_TABLE,
        super::CONTENT_TYPE_WEB_SETTINGS,
    );
    let root_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}">
                <Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/>
                <Relationship Id="rId2" Type="{REL_TYPE_CORE_PROPERTIES}" Target="docProps/core.xml"/>
                <Relationship Id="rId3" Type="{REL_TYPE_EXTENDED_PROPERTIES}" Target="docProps/app.xml"/>
            </Relationships>"#
    );
    let doc_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}">
                <Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/>
                <Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/>
                <Relationship Id="rId3" Type="{REL_TYPE_PEOPLE}" Target="people.xml"/>
                <Relationship Id="rId4" Type="{}" Target="fontTable.xml"/>
                <Relationship Id="rId5" Type="{}" Target="webSettings.xml"/>
                <Relationship Id="rId6" Type="{REL_TYPE_NUMBERING}" Target="numbering.xml"/>
                <Relationship Id="rId7" Type="{REL_TYPE_HEADER}" Target="header1.xml"/>
                <Relationship Id="rId8" Type="{REL_TYPE_HEADER}" Target="header2.xml"/>
                <Relationship Id="rId9" Type="{REL_TYPE_FOOTNOTES}" Target="footnotes.xml"/>
                <Relationship Id="rId10" Type="{REL_TYPE_ENDNOTES}" Target="endnotes.xml"/>
                <Relationship Id="rId11" Type="{REL_TYPE_COMMENTS}" Target="comments.xml"/>
                <Relationship Id="rId12" Type="{REL_TYPE_COMMENTS_EXTENDED}" Target="commentsExtended.xml"/>
                <Relationship Id="rId13" Type="{REL_TYPE_COMMENTS_IDS}" Target="commentsIds.xml"/>
                <Relationship Id="rId14" Type="{REL_TYPE_COMMENTS_EXTENSIBLE}" Target="commentsExtensible.xml"/>
            </Relationships>"#,
        super::REL_TYPE_FONT_TABLE,
        super::REL_TYPE_WEB_SETTINGS,
    );
    let cmt_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}">
                <Relationship Id="rId1" Type="{REL_TYPE_IMAGE}" Target="media/cmt_pic.png"/>
                <Relationship Id="rId2" Type="{REL_TYPE_HYPERLINK}" Target="https://example.com/comment-thread" TargetMode="External"/>
            </Relationships>"#
    );
    let settings_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}">
                <Relationship Id="rId1" Type="{}" Target="https://example.com/template.dotx" TargetMode="External"/>
            </Relationships>"#,
        crate::opc::REL_TYPE_ATTACHED_TEMPLATE
    );

    // Body blocks:
    // 0: Preamble paragraph with comment 10 (root 10 -> reply 11 -> reply 12)
    // 1: Chapter 1 paragraph 1: opens spanning comment 20 (root 20 -> reply 21), opens moveFromRangeStart 1, has <w:ins>, <w:pPrChange>, <w:rPrChange>, <w:moveFrom>
    // 2: Chapter 1 paragraph 2 (ends section 1 via pPr/sectPr A4 portrait referencing header1)
    // 3: Chapter 2 paragraph 1: closes spanning comment 20 (commentRangeEnd 20 + commentReference 20), closes moveFromRangeEnd 1, opens+closes moveToRange 2 + <w:moveTo> + <w:del>, footnoteReference 1, endnoteReference 1
    // 4: Chapter 2 table: no markers
    // Body trailing sectPr: US Letter landscape referencing header2
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}" xmlns:w14="http://schemas.microsoft.com/office/word/2010/wordml">
                <w:body>
                    <w:p>
                        <w:commentRangeStart w:id="10"/>
                        <w:r><w:t>Preamble Intro</w:t></w:r>
                        <w:commentRangeEnd w:id="10"/>
                        <w:r><w:commentReference w:id="10"/></w:r>
                    </w:p>
                    <w:p>
                        <w:pPr>
                            <w:pStyle w:val="Heading1"/>
                            <w:pPrChange w:id="1" w:author="Alice" w:date="2026-01-01T00:00:00Z"><w:pPr/></w:pPrChange>
                        </w:pPr>
                        <w:commentRangeStart w:id="20"/>
                        <w:moveFromRangeStart w:id="1" w:name="mv1" w:author="Bob" w:date="2026-01-01T00:00:00Z"/>
                        <w:ins w:id="2" w:author="Alice" w:date="2026-01-01T00:00:00Z">
                            <w:r>
                                <w:rPr><w:b/><w:rPrChange w:id="3" w:author="Alice" w:date="2026-01-01T00:00:00Z"><w:rPr/></w:rPrChange></w:rPr>
                                <w:t>Chapter One Inserted</w:t>
                            </w:r>
                        </w:ins>
                        <w:moveFrom w:id="4" w:author="Bob" w:date="2026-01-01T00:00:00Z">
                            <w:r><w:delText>Moved Text</w:delText></w:r>
                        </w:moveFrom>
                    </w:p>
                    <w:p>
                        <w:pPr>
                            <w:sectPr>
                                <w:headerReference w:type="default" r:id="rId7"/>
                                <w:pgSz w:w="11906" w:h="16838"/>
                            </w:sectPr>
                        </w:pPr>
                        <w:r><w:t>Chapter One Tail</w:t></w:r>
                    </w:p>
                    <w:p>
                        <w:commentRangeEnd w:id="20"/>
                        <w:r><w:commentReference w:id="20"/></w:r>
                        <w:moveFromRangeEnd w:id="1"/>
                        <w:moveToRangeStart w:id="2" w:name="mv1" w:author="Bob" w:date="2026-01-01T00:00:00Z"/>
                        <w:moveTo w:id="5" w:author="Bob" w:date="2026-01-01T00:00:00Z">
                            <w:r><w:t>Moved Text</w:t></w:r>
                        </w:moveTo>
                        <w:moveToRangeEnd w:id="2"/>
                        <w:del w:id="6" w:author="Alice" w:date="2026-01-01T00:00:00Z">
                            <w:r><w:delText>Old Text</w:delText></w:r>
                        </w:del>
                        <w:r><w:footnoteReference w:id="1"/></w:r>
                        <w:r><w:endnoteReference w:id="1"/></w:r>
                    </w:p>
                    <w:tbl>
                        <w:tr><w:tc><w:p><w:r><w:t>Ch2 Cell</w:t></w:r></w:p></w:tc></w:tr>
                    </w:tbl>
                    <w:sectPr>
                        <w:headerReference w:type="default" r:id="rId8"/>
                        <w:pgSz w:w="15840" w:h="12240" w:orient="landscape"/>
                    </w:sectPr>
                </w:body>
            </w:document>"#
    );

    let hdr1 = format!(
        r#"<w:hdr xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}">
                <w:p>
                    <w:commentRangeStart w:id="30"/>
                    <w:ins w:id="7" w:author="Alice" w:date="2026-01-01T00:00:00Z"><w:r><w:t>Hdr1</w:t></w:r></w:ins>
                    <w:commentRangeEnd w:id="30"/>
                    <w:r><w:commentReference w:id="30"/></w:r>
                </w:p>
            </w:hdr>"#
    );
    let hdr2 =
        format!(r#"<w:hdr xmlns:w="{WML_NS}"><w:p><w:r><w:t>Hdr2</w:t></w:r></w:p></w:hdr>"#);
    let footnotes = format!(
        r#"<w:footnotes xmlns:w="{WML_NS}">
                <w:footnote w:type="separator" w:id="-1"><w:p><w:r><w:separator/></w:r></w:p></w:footnote>
                <w:footnote w:type="continuationSeparator" w:id="0"><w:p><w:r><w:continuationSeparator/></w:r></w:p></w:footnote>
                <w:footnote w:id="1">
                    <w:p>
                        <w:commentRangeStart w:id="40"/>
                        <w:ins w:id="8" w:author="Bob" w:date="2026-01-01T00:00:00Z"><w:r><w:t>Fn1</w:t></w:r></w:ins>
                        <w:commentRangeEnd w:id="40"/>
                        <w:r><w:commentReference w:id="40"/></w:r>
                    </w:p>
                </w:footnote>
            </w:footnotes>"#
    );
    let endnotes = format!(
        r#"<w:endnotes xmlns:w="{WML_NS}">
                <w:endnote w:type="separator" w:id="-1"><w:p><w:r><w:separator/></w:r></w:p></w:endnote>
                <w:endnote w:type="continuationSeparator" w:id="0"><w:p><w:r><w:continuationSeparator/></w:r></w:p></w:endnote>
                <w:endnote w:id="1">
                    <w:p>
                        <w:commentRangeStart w:id="50"/>
                        <w:r><w:t>En1</w:t></w:r>
                        <w:commentRangeEnd w:id="50"/>
                        <w:r><w:commentReference w:id="50"/></w:r>
                    </w:p>
                </w:endnote>
            </w:endnotes>"#
    );

    let comments = format!(
        r#"<w:comments xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}" xmlns:w14="http://schemas.microsoft.com/office/word/2010/wordml" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:wp="http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing" xmlns:pic="http://schemas.openxmlformats.org/drawingml/2006/picture">
                <w:comment w:id="10" w:author="Alice">
                    <w:p w14:paraId="10000001">
                        <w:pPr><w:pStyle w:val="CommentStyle"/></w:pPr>
                        <w:hyperlink r:id="rId2"><w:r><w:t>Root10</w:t></w:r></w:hyperlink>
                        <w:r><w:drawing><wp:inline><wp:extent cx="100" cy="100"/><a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/picture"><pic:pic><pic:blipFill><a:blip r:embed="rId1"/></pic:blipFill></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing></w:r>
                    </w:p>
                </w:comment>
                <w:comment w:id="11" w:author="Bob"><w:p w14:paraId="10000002"><w:pPr><w:numPr><w:ilvl w:val="0"/><w:numId w:val="1"/></w:numPr></w:pPr><w:r><w:t>Reply11</w:t></w:r></w:p></w:comment>
                <w:comment w:id="12" w:author="Alice"><w:p w14:paraId="10000003"><w:r><w:t>Reply12</w:t></w:r></w:p></w:comment>
                <w:comment w:id="20" w:author="Alice"><w:p w14:paraId="20000001"><w:r><w:t>Root20</w:t></w:r></w:p></w:comment>
                <w:comment w:id="21" w:author="Bob"><w:p w14:paraId="20000002"><w:r><w:t>Reply21</w:t></w:r></w:p></w:comment>
                <w:comment w:id="30" w:author="Alice"><w:p w14:paraId="30000001"><w:r><w:t>HdrCmt30</w:t></w:r></w:p></w:comment>
                <w:comment w:id="31" w:author="Bob"><w:p w14:paraId="30000002"><w:r><w:t>HdrReply31</w:t></w:r></w:p></w:comment>
                <w:comment w:id="40" w:author="Alice"><w:p w14:paraId="40000001"><w:r><w:t>FnCmt40</w:t></w:r></w:p></w:comment>
                <w:comment w:id="41" w:author="Bob"><w:p w14:paraId="40000002"><w:r><w:t>FnReply41</w:t></w:r></w:p></w:comment>
                <w:comment w:id="50" w:author="Alice"><w:p w14:paraId="50000001"><w:r><w:t>EnCmt50</w:t></w:r></w:p></w:comment>
                <w:comment w:id="51" w:author="Bob"><w:p w14:paraId="50000002"><w:r><w:t>EnReply51</w:t></w:r></w:p></w:comment>
            </w:comments>"#
    );
    let comments_ex = r#"<w15:commentsEx xmlns:w15="http://schemas.microsoft.com/office/word/2012/wordml">
            <w15:commentEx w15:paraId="10000001" w15:done="0"/>
            <w15:commentEx w15:paraId="10000002" w15:paraIdParent="10000001" w15:done="1"/>
            <w15:commentEx w15:paraId="10000003" w15:paraIdParent="10000002" w15:done="0"/>
            <w15:commentEx w15:paraId="20000001" w15:done="0"/>
            <w15:commentEx w15:paraId="20000002" w15:paraIdParent="20000001" w15:done="1"/>
            <w15:commentEx w15:paraId="30000001" w15:done="0"/>
            <w15:commentEx w15:paraId="30000002" w15:paraIdParent="30000001" w15:done="0"/>
            <w15:commentEx w15:paraId="40000001" w15:done="0"/>
            <w15:commentEx w15:paraId="40000002" w15:paraIdParent="40000001" w15:done="0"/>
            <w15:commentEx w15:paraId="50000001" w15:done="0"/>
        </w15:commentsEx>"#;
    let comments_ids = r#"<w16cid:commentsIds xmlns:w16cid="http://schemas.microsoft.com/office/word/2016/wordml/cid">
            <w16cid:commentId w16cid:paraId="10000001" w16cid:durableId="D1000001"/>
            <w16cid:commentId w16cid:paraId="10000002" w16cid:durableId="D1000002"/>
            <w16cid:commentId w16cid:paraId="10000003" w16cid:durableId="D1000003"/>
            <w16cid:commentId w16cid:paraId="20000001" w16cid:durableId="D2000001"/>
            <w16cid:commentId w16cid:paraId="20000002" w16cid:durableId="D2000002"/>
            <w16cid:commentId w16cid:paraId="30000001" w16cid:durableId="D3000001"/>
            <w16cid:commentId w16cid:paraId="30000002" w16cid:durableId="D3000002"/>
            <w16cid:commentId w16cid:paraId="40000001" w16cid:durableId="D4000001"/>
            <w16cid:commentId w16cid:paraId="40000002" w16cid:durableId="D4000002"/>
            <w16cid:commentId w16cid:paraId="50000001" w16cid:durableId="D5000001"/>
            <w16cid:commentId w16cid:paraId="50000002" w16cid:durableId="D5000002" w16cid:parentId="D5000001"/>
        </w16cid:commentsIds>"#;
    let comments_cex = r#"<w16cex:commentsExtensible xmlns:w16cex="http://schemas.microsoft.com/office/word/2018/wordml/cex">
            <w16cex:commentExtensible w16cex:durableId="D1000001" w16cex:dateUtc="2026-01-01T00:00:00Z"/>
            <w16cex:commentExtensible w16cex:durableId="D1000002" w16cex:dateUtc="2026-01-01T00:01:00Z"/>
            <w16cex:commentExtensible w16cex:durableId="D2000001" w16cex:dateUtc="2026-01-01T00:02:00Z"/>
            <w16cex:commentExtensible w16cex:durableId="D5000002" w16cex:dateUtc="2026-01-01T00:03:00Z"/>
        </w16cex:commentsExtensible>"#;

    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}">
                <w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style>
                <w:style w:type="paragraph" w:styleId="Heading1"><w:name w:val="heading 1"/></w:style>
                <w:style w:type="paragraph" w:styleId="CommentStyle"><w:name w:val="Comment Text"/></w:style>
            </w:styles>"#
    );
    let settings = format!(
        r#"<w:settings xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}">
                <w:attachedTemplate r:id="rId1"/>
                <w:trackRevisions/>
                <w:doNotTrackFormatting/>
                <w:doNotTrackMoves/>
                <w:revisionView w:markup="1" w:comments="1" w:insDel="1" w:formatting="1"/>
                <w:documentProtection w:edit="trackedChanges"/>
                <w:rsids><w:rsidRoot w:val="00AA11BB"/><w:rsid w:val="00AA11BB"/></w:rsids>
            </w:settings>"#
    );
    let people = r#"<w15:people xmlns:w15="http://schemas.microsoft.com/office/word/2012/wordml">
            <w15:person w15:author="Alice"><w15:presenceInfo w15:providerId="None" w15:userId="alice"/></w15:person>
            <w15:person w15:author="Bob"><w15:presenceInfo w15:providerId="None" w15:userId="bob"/></w15:person>
        </w15:people>"#;
    let font_table = format!(r#"<w:fonts xmlns:w="{WML_NS}"><w:font w:name="Calibri"/></w:fonts>"#);
    let web_settings = format!(r#"<w:webSettings xmlns:w="{WML_NS}"/>"#);
    let numbering = format!(
        r#"<w:numbering xmlns:w="{WML_NS}">
                <w:abstractNum w:abstractNumId="0"><w:lvl w:ilvl="0"><w:start w:val="1"/><w:numFmt w:val="decimal"/><w:lvlText w:val="%1."/><w:lvlJc w:val="left"/></w:lvl></w:abstractNum>
                <w:num w:numId="1"><w:abstractNumId w:val="0"/></w:num>
            </w:numbering>"#
    );
    let core_xml = r#"<cp:coreProperties xmlns:cp="http://schemas.openxmlformats.org/package/2006/metadata/core-properties" xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:title>Book Title</dc:title></cp:coreProperties>"#;
    let app_xml = r#"<Properties xmlns="http://schemas.openxmlformats.org/officeDocument/2006/extended-properties"><Application>Rocx</Application></Properties>"#;

    let bytes = write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        (
            "word/_rels/comments.xml.rels".to_owned(),
            cmt_rels.as_bytes(),
        ),
        (
            "word/_rels/settings.xml.rels".to_owned(),
            settings_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), doc.as_bytes()),
        ("word/styles.xml".to_owned(), styles.as_bytes()),
        ("word/settings.xml".to_owned(), settings.as_bytes()),
        ("word/people.xml".to_owned(), people.as_bytes()),
        ("word/fontTable.xml".to_owned(), font_table.as_bytes()),
        ("word/webSettings.xml".to_owned(), web_settings.as_bytes()),
        ("word/numbering.xml".to_owned(), numbering.as_bytes()),
        ("word/header1.xml".to_owned(), hdr1.as_bytes()),
        ("word/header2.xml".to_owned(), hdr2.as_bytes()),
        ("word/footnotes.xml".to_owned(), footnotes.as_bytes()),
        ("word/endnotes.xml".to_owned(), endnotes.as_bytes()),
        ("word/comments.xml".to_owned(), comments.as_bytes()),
        (
            "word/commentsExtended.xml".to_owned(),
            comments_ex.as_bytes(),
        ),
        ("word/commentsIds.xml".to_owned(), comments_ids.as_bytes()),
        (
            "word/commentsExtensible.xml".to_owned(),
            comments_cex.as_bytes(),
        ),
        ("word/media/cmt_pic.png".to_owned(), b"CMT_PNG_PAYLOAD"),
        ("docProps/core.xml".to_owned(), core_xml.as_bytes()),
        ("docProps/app.xml".to_owned(), app_xml.as_bytes()),
    ])
    .unwrap();
    OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT)
        .unwrap()
        .0
}

fn collect_package_comment_ids(pkg: &OoxmlPackage) -> std::collections::BTreeSet<String> {
    let cpart = pkg
        .part(&PartId::new("word/comments.xml").unwrap())
        .expect("comments.xml");
    cpart
        .root
        .children
        .iter()
        .filter_map(|ch| ch.as_element()?.wml_attr("id").map(str::to_owned))
        .collect()
}

fn assert_master_preamble_review_metadata(master: &OoxmlPackage) {
    use crate::opc::{CONTENT_TYPE_PEOPLE, REL_TYPE_PEOPLE};

    validate_package_invariants(master).expect("valid master");
    assert_eq!(list_master_subdocs(master).len(), 2);
    for part_path in [
        "word/settings.xml",
        "word/people.xml",
        "word/fontTable.xml",
        "word/webSettings.xml",
        "docProps/core.xml",
        "docProps/app.xml",
    ] {
        assert!(
            master.part(&PartId::new(part_path).unwrap()).is_some(),
            "master missing {part_path}"
        );
    }
    assert_eq!(
        master.content_types().resolve("word/people.xml"),
        Some(CONTENT_TYPE_PEOPLE)
    );
    assert!(
        master
            .relationships()
            .find_by_type(Some(master.main_part_id()), REL_TYPE_PEOPLE)
            .is_some()
    );
    assert_eq!(
        collect_package_comment_ids(master),
        ["10", "11", "12"].into_iter().map(str::to_owned).collect()
    );
    assert!(
        master
            .raw_parts()
            .values()
            .any(|b| b.as_slice() == b"CMT_PNG_PAYLOAD")
    );
    assert!(
        master
            .part(&PartId::new("word/numbering.xml").unwrap())
            .is_some()
    );
    let master_ext = master
        .part(&PartId::new("word/commentsExtended.xml").unwrap())
        .unwrap();
    assert!(master_ext.root.children.iter().any(|n| {
        n.as_element().is_some_and(|e| {
            e.attributes
                .iter()
                .any(|a| a.local_name.as_ref() == "done" && a.value.as_ref() == "1")
        })
    }));
}

fn assert_converted_ch1(ch1: &OoxmlPackage) {
    validate_package_invariants(ch1).expect("valid ch1");
    assert!(
        ch1.part(&PartId::new("word/settings.xml").unwrap())
            .is_some()
    );
    assert!(ch1.part(&PartId::new("word/people.xml").unwrap()).is_some());
    assert!(
        ch1.part(&PartId::new("word/fontTable.xml").unwrap())
            .is_some()
    );
    let ch1_settings = ch1
        .part(&PartId::new("word/settings.xml").unwrap())
        .unwrap();
    assert_eq!(count_elem_name(&ch1_settings.root, "trackRevisions"), 1);
    assert_eq!(count_elem_name(&ch1_settings.root, "documentProtection"), 1);

    let ch1_body = crate::ops::section::find_body(ch1.main_part()).unwrap();
    let ch1_sect = crate::ops::section::body_sect_pr(ch1_body).unwrap();
    assert_eq!(
        crate::ops::section::sect_child(ch1_sect, "pgSz")
            .unwrap()
            .wml_attr("w"),
        Some("11906")
    );
    assert_eq!(count_elem_name(ch1_body, "sectPr"), 1);
    assert_eq!(count_elem_name(ch1_body, "ins"), 1);
    assert_eq!(count_elem_name(ch1_body, "pPrChange"), 1);
    assert_eq!(count_elem_name(ch1_body, "rPrChange"), 1);
    assert_eq!(count_elem_name(ch1_body, "moveFrom"), 1);
    assert_eq!(count_elem_name(ch1_body, "commentRangeStart"), 1);
    assert_eq!(count_elem_name(ch1_body, "commentRangeEnd"), 1);
    assert_eq!(count_elem_name(ch1_body, "commentReference"), 1);
    assert_eq!(count_elem_name(ch1_body, "moveFromRangeStart"), 1);
    assert_eq!(count_elem_name(ch1_body, "moveFromRangeEnd"), 1);
    assert_eq!(
        collect_package_comment_ids(ch1),
        ["20", "21", "30", "31"]
            .into_iter()
            .map(str::to_owned)
            .collect()
    );
}

fn assert_converted_ch2(ch2: &OoxmlPackage) {
    validate_package_invariants(ch2).expect("valid ch2");
    let ch2_body = crate::ops::section::find_body(ch2.main_part()).unwrap();
    let ch2_sect = crate::ops::section::body_sect_pr(ch2_body).unwrap();
    assert_eq!(
        crate::ops::section::sect_child(ch2_sect, "pgSz")
            .unwrap()
            .wml_attr("orient"),
        Some("landscape")
    );
    assert_eq!(count_elem_name(ch2_body, "commentRangeStart"), 1);
    assert_eq!(count_elem_name(ch2_body, "commentRangeEnd"), 1);
    assert_eq!(count_elem_name(ch2_body, "commentReference"), 1);
    assert_eq!(count_elem_name(ch2_body, "moveFromRangeStart"), 1);
    assert_eq!(count_elem_name(ch2_body, "moveFromRangeEnd"), 1);
    assert_eq!(count_elem_name(ch2_body, "moveToRangeStart"), 1);
    assert_eq!(count_elem_name(ch2_body, "moveToRangeEnd"), 1);
    assert_eq!(count_elem_name(ch2_body, "moveTo"), 1);
    assert_eq!(count_elem_name(ch2_body, "del"), 1);
    assert_eq!(
        collect_package_comment_ids(ch2),
        ["20", "21", "40", "41", "50", "51"]
            .into_iter()
            .map(str::to_owned)
            .collect()
    );
}

#[test]
fn master_conversion_splits_preserve_review_threads_boundaries_sections_and_roundtrip() {
    use super::{
        MasterSplitSpec, build_master_document_from_splits, merge_subdocs_into_master_with_spans,
    };
    use crate::oracle::{canonical_ooxml_hash, diff_semantic_digests, semantic_digest};
    use std::collections::BTreeSet;

    let source = build_rich_monolithic_review_source();
    let before_hash = canonical_ooxml_hash(source.main_part());
    let before_digest = semantic_digest(&source);

    let splits = vec![
        MasterSplitSpec {
            start_block_idx: 1,
            end_block_idx: 3,
            target_uri: "chapters/ch1.docx".to_owned(),
        },
        MasterSplitSpec {
            start_block_idx: 3,
            end_block_idx: 5,
            target_uri: "chapters/ch2.docx".to_owned(),
        },
    ];

    // 1) Keep preamble in master and verify source is untouched.
    let bundle =
        build_master_document_from_splits(&source, &splits, true).expect("convert with preamble");
    assert_eq!(bundle.preamble_block_count, 1);
    assert_eq!(bundle.subdocuments.len(), 2);
    assert_eq!(before_hash, canonical_ooxml_hash(source.main_part()));
    assert!(diff_semantic_digests(&before_digest, &semantic_digest(&source)).is_empty());

    assert_master_preamble_review_metadata(&bundle.master_package);
    let ch1 = &bundle.subdocuments[0].package;
    let ch2 = &bundle.subdocuments[1].package;
    assert_converted_ch1(ch1);
    assert_converted_ch2(ch2);

    // 2) Round-trip: ZIP serialize/reopen + merge_subdocs_into_master_with_spans.
    let ch1_reopened = OoxmlPackage::from_bytes(&ch1.to_bytes().unwrap(), &ResourceLimits::DEFAULT)
        .unwrap()
        .0;
    let ch2_reopened = OoxmlPackage::from_bytes(&ch2.to_bytes().unwrap(), &ResourceLimits::DEFAULT)
        .unwrap()
        .0;
    let master_reopened = OoxmlPackage::from_bytes(
        &bundle.master_package.to_bytes().unwrap(),
        &ResourceLimits::DEFAULT,
    )
    .unwrap()
    .0;
    let (reassembled, spans) = merge_subdocs_into_master_with_spans(
        &master_reopened,
        &[
            ("chapters/ch1.docx", &ch1_reopened),
            ("chapters/ch2.docx", &ch2_reopened),
        ],
        true,
    )
    .expect("reassemble converted master");
    validate_package_invariants(&reassembled).expect("valid reassembled");
    assert_eq!(spans.len(), 2);
    let reassembled_comments = reassembled
        .part(&PartId::new("word/comments.xml").unwrap())
        .unwrap();
    let mut reassembled_ids = BTreeSet::new();
    for ch in &reassembled_comments.root.children {
        if let Some(e) = ch.as_element()
            && let Some(id) = e.wml_attr("id")
        {
            assert!(
                reassembled_ids.insert(id.to_owned()),
                "duplicate comment id `{id}` after reassembly"
            );
        }
    }
    assert_eq!(reassembled_ids.len(), 13);

    // 3) Without preamble kept in master.
    let no_preamble_bundle = build_master_document_from_splits(&source, &splits, false)
        .expect("convert without preamble");
    assert_eq!(no_preamble_bundle.preamble_block_count, 0);
    validate_package_invariants(&no_preamble_bundle.master_package).unwrap();
    assert!(
        no_preamble_bundle
            .master_package
            .part(&PartId::new("word/comments.xml").unwrap())
            .is_none()
    );
    assert_eq!(
        list_master_subdocs(&no_preamble_bundle.master_package).len(),
        2
    );
}

#[test]
fn master_conversion_balances_table_boundary_and_forward_sectpr_inheritance() {
    use super::{MasterSplitSpec, build_master_document_from_splits};

    let ct = format!(
        r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}">
                <Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/>
                <Default Extension="xml" ContentType="application/xml"/>
                <Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/>
                <Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/>
                <Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/>
            </Types>"#
    );
    let root_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}">
                <Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/>
                <Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/>
            </Relationships>"#
    );
    // Block 0: table opening comment 7 and moveToRangeStart 9
    // Block 1: table closing comment 7 and moveToRangeEnd 9 (and empty section break paragraph after split 0)
    // Block 2: empty section break paragraph carrying pgSz w="9000"
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}">
                <w:body>
                    <w:tbl><w:tr><w:tc><w:p><w:commentRangeStart w:id="7"/><w:moveToRangeStart w:id="9"/><w:r><w:t>T1</w:t></w:r></w:p></w:tc></w:tr></w:tbl>
                    <w:tbl><w:tr><w:tc><w:p><w:commentRangeEnd w:id="7"/><w:r><w:commentReference w:id="7"/></w:r><w:moveToRangeEnd w:id="9"/><w:r><w:t>T2</w:t></w:r></w:p></w:tc></w:tr></w:tbl>
                    <w:p><w:pPr><w:sectPr><w:pgSz w:w="9000" w:h="14000"/></w:sectPr></w:pPr></w:p>
                    <w:sectPr><w:pgSz w:w="12240" w:h="15840"/></w:sectPr>
                </w:body>
            </w:document>"#
    );
    let styles = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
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

    let splits = vec![
        MasterSplitSpec {
            start_block_idx: 0,
            end_block_idx: 1,
            target_uri: "t1.docx".to_owned(),
        },
        MasterSplitSpec {
            start_block_idx: 1,
            end_block_idx: 2,
            target_uri: "t2.docx".to_owned(),
        },
    ];
    let bundle = build_master_document_from_splits(&pkg, &splits, false).unwrap();

    let t1 = &bundle.subdocuments[0].package;
    validate_package_invariants(t1).unwrap();
    let t1_body = crate::ops::section::find_body(t1.main_part()).unwrap();
    // Forward-scanned sectPr from block 2 (w=9000) inherited by t1 and t2.
    let t1_sect = crate::ops::section::body_sect_pr(t1_body).unwrap();
    assert_eq!(
        crate::ops::section::sect_child(t1_sect, "pgSz")
            .unwrap()
            .wml_attr("w"),
        Some("9000")
    );
    // Clean trailing paragraph created after table for closing markers.
    let mut t1_ends = Vec::new();
    collect_marker_ids_by_local(t1_body, "commentRangeEnd", &mut t1_ends);
    assert_eq!(t1_ends, vec!["7"]);
    assert_eq!(count_elem_name(t1_body, "commentReference"), 1);
    assert_eq!(count_elem_name(t1_body, "moveToRangeEnd"), 1);

    let t2 = &bundle.subdocuments[1].package;
    validate_package_invariants(t2).unwrap();
    let t2_body = crate::ops::section::find_body(t2.main_part()).unwrap();
    // Clean leading paragraph created before table for opening markers.
    let mut t2_starts = Vec::new();
    collect_marker_ids_by_local(t2_body, "commentRangeStart", &mut t2_starts);
    assert_eq!(t2_starts, vec!["7"]);
    assert_eq!(count_elem_name(t2_body, "moveToRangeStart"), 1);
}

#[test]
fn master_conversion_rejects_invalid_splits_already_master_and_over_cap() {
    use super::{MasterSplitSpec, build_master_document_from_splits};
    use crate::StoreError;
    use rocx_contracts::EngineError;

    // Build source with 3 body paragraphs.
    let ct = format!(
        r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}">
                <Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/>
                <Default Extension="xml" ContentType="application/xml"/>
                <Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/>
                <Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/>
                <Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/>
            </Types>"#
    );
    let root_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}">
                <Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/>
                <Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/>
            </Relationships>"#
    );
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p><w:r><w:t>0</w:t></w:r></w:p><w:p><w:r><w:t>1</w:t></w:r></w:p><w:p><w:r><w:t>2</w:t></w:r></w:p><w:sectPr/></w:body></w:document>"#
    );
    let styles = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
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

    // Empty splits.
    assert!(matches!(
        build_master_document_from_splits(&pkg, &[], false),
        Err(StoreError::InvalidArgs(_))
    ));
    // Empty range (start == end).
    assert!(matches!(
        build_master_document_from_splits(
            &pkg,
            &[MasterSplitSpec {
                start_block_idx: 1,
                end_block_idx: 1,
                target_uri: "a.docx".to_owned(),
            }],
            false
        ),
        Err(StoreError::InvalidArgs(_))
    ));
    // Out-of-bounds range.
    assert!(matches!(
        build_master_document_from_splits(
            &pkg,
            &[MasterSplitSpec {
                start_block_idx: 0,
                end_block_idx: 4,
                target_uri: "a.docx".to_owned(),
            }],
            false
        ),
        Err(StoreError::InvalidArgs(_))
    ));
    // Overlapping range.
    assert!(matches!(
        build_master_document_from_splits(
            &pkg,
            &[
                MasterSplitSpec {
                    start_block_idx: 0,
                    end_block_idx: 2,
                    target_uri: "a.docx".to_owned(),
                },
                MasterSplitSpec {
                    start_block_idx: 1,
                    end_block_idx: 3,
                    target_uri: "b.docx".to_owned(),
                },
            ],
            false
        ),
        Err(StoreError::InvalidArgs(_))
    ));
    // Duplicate target URI (case-insensitive).
    assert!(matches!(
        build_master_document_from_splits(
            &pkg,
            &[
                MasterSplitSpec {
                    start_block_idx: 0,
                    end_block_idx: 1,
                    target_uri: "Ch1.docx".to_owned(),
                },
                MasterSplitSpec {
                    start_block_idx: 1,
                    end_block_idx: 2,
                    target_uri: "ch1.docx".to_owned(),
                },
            ],
            false
        ),
        Err(StoreError::InvalidArgs(_))
    ));
    // Hostile/invalid target URIs.
    for bad_uri in ["https://example.com/escape.docx", "CON.docx", ""] {
        assert!(
            build_master_document_from_splits(
                &pkg,
                &[MasterSplitSpec {
                    start_block_idx: 0,
                    end_block_idx: 1,
                    target_uri: bad_uri.to_owned(),
                }],
                false
            )
            .is_err(),
            "expected `{bad_uri}` to be rejected"
        );
    }
    // Exceeding MAX_MASTER_SUBDOCS (64).
    let too_many: Vec<MasterSplitSpec> = (0..=MAX_MASTER_SUBDOCS)
        .map(|i| MasterSplitSpec {
            start_block_idx: i,
            end_block_idx: i + 1,
            target_uri: format!("ch_{i}.docx"),
        })
        .collect();
    assert!(matches!(
        build_master_document_from_splits(&pkg, &too_many, false),
        Err(StoreError::Contract(EngineError::ResourceLimitExceeded(_)))
    ));

    // Already-master package rejected.
    let valid_bundle = build_master_document_from_splits(
        &pkg,
        &[MasterSplitSpec {
            start_block_idx: 0,
            end_block_idx: 3,
            target_uri: "only.docx".to_owned(),
        }],
        false,
    )
    .unwrap();
    assert!(matches!(
        build_master_document_from_splits(
            &valid_bundle.master_package,
            &[MasterSplitSpec {
                start_block_idx: 0,
                end_block_idx: 1,
                target_uri: "x.docx".to_owned(),
            }],
            false
        ),
        Err(StoreError::InvalidArgs(_))
    ));
}

#[test]
fn master_conversion_extract_blocks_balances_comment_ref_only_and_copies_people() {
    use super::extract_blocks_to_subdocument_package;
    use crate::opc::{
        CONTENT_TYPE_COMMENTS, CONTENT_TYPE_PEOPLE, REL_TYPE_COMMENTS, REL_TYPE_PEOPLE,
    };
    use std::collections::BTreeSet;

    let ct = format!(
        r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}">
                <Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/>
                <Default Extension="xml" ContentType="application/xml"/>
                <Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/>
                <Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/>
                <Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/>
                <Override PartName="/word/people.xml" ContentType="{CONTENT_TYPE_PEOPLE}"/>
                <Override PartName="/word/comments.xml" ContentType="{CONTENT_TYPE_COMMENTS}"/>
            </Types>"#
    );
    let root_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}">
                <Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/>
                <Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/>
                <Relationship Id="rId3" Type="{REL_TYPE_PEOPLE}" Target="people.xml"/>
                <Relationship Id="rId4" Type="{REL_TYPE_COMMENTS}" Target="comments.xml"/>
            </Relationships>"#
    );
    // Single paragraph containing only <w:commentReference w:id="5"/> (without Start or End) + <w:moveFromRangeEnd w:id="3"/>.
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}">
                <w:body>
                    <w:p>
                        <w:pPr><w:pStyle w:val="Normal"/></w:pPr>
                        <w:moveFromRangeEnd w:id="3"/>
                        <w:r><w:t>RefOnly</w:t><w:commentReference w:id="5"/></w:r>
                    </w:p>
                    <w:sectPr/>
                </w:body>
            </w:document>"#
    );
    let comments = format!(
        r#"<w:comments xmlns:w="{WML_NS}" xmlns:w14="http://schemas.microsoft.com/office/word/2010/wordml">
                <w:comment w:id="5" w:author="Alice"><w:p w14:paraId="55550001"><w:r><w:t>Root5</w:t></w:r></w:p></w:comment>
            </w:comments>"#
    );
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"><w:trackRevisions/></w:settings>"#);
    let people = r#"<w15:people xmlns:w15="http://schemas.microsoft.com/office/word/2012/wordml"><w15:person w15:author="Alice"/></w15:people>"#;
    let styles = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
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
        ("word/people.xml".to_owned(), people.as_bytes()),
        ("word/comments.xml".to_owned(), comments.as_bytes()),
    ])
    .unwrap();
    let pkg = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT)
        .unwrap()
        .0;

    let body = crate::ops::section::find_body(pkg.main_part()).unwrap();
    let p_id = body.children[0].as_element().unwrap().id;
    let extracted = extract_blocks_to_subdocument_package(&pkg, &[p_id], None, None).unwrap();
    validate_package_invariants(&extracted).unwrap();

    let ex_body = crate::ops::section::find_body(extracted.main_part()).unwrap();
    let ex_para = ex_body.children[0].as_element().unwrap();
    // pPr remains at index 0!
    assert!(ex_para.children[0].as_element().unwrap().is_wml("pPr"));
    assert_eq!(count_elem_name(ex_para, "commentRangeStart"), 1);
    assert_eq!(count_elem_name(ex_para, "commentRangeEnd"), 1);
    assert_eq!(count_elem_name(ex_para, "commentReference"), 1);
    assert_eq!(count_elem_name(ex_para, "moveFromRangeStart"), 1);
    assert_eq!(count_elem_name(ex_para, "moveFromRangeEnd"), 1);
    assert!(
        extracted
            .part(&PartId::new("word/people.xml").unwrap())
            .is_some()
    );
    let ex_settings = extracted
        .part(&PartId::new("word/settings.xml").unwrap())
        .unwrap();
    assert_eq!(count_elem_name(&ex_settings.root, "trackRevisions"), 1);
    let ex_cmts = extracted
        .part(&PartId::new("word/comments.xml").unwrap())
        .unwrap();
    let ids: BTreeSet<&str> = ex_cmts
        .root
        .children
        .iter()
        .filter_map(|n| n.as_element()?.wml_attr("id"))
        .collect();
    assert_eq!(ids, ["5"].into_iter().collect());
}
