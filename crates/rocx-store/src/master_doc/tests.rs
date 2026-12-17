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

mod master_doc_base;
mod master_doc_subdoc;
mod master_doc_subdoc_uri_and_path_helpers_cover_valid_and_hostile_inputs_cases;
