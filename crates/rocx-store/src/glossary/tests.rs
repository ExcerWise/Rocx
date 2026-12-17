use rocx_contracts::{PartId, ResourceLimits};

use super::{
    DocPartSpec, find_glossary_part_id, insert_glossary_doc_part, list_glossary_doc_parts,
    upsert_glossary_doc_part,
};
use crate::namespaces::{OPC_RELS_NS, WML_NS};
use crate::opc::{CONTENT_TYPE_XML, REL_TYPE_HYPERLINK, REL_TYPE_IMAGE, TargetMode};
use crate::ops::WmlBuilder;
use crate::package::OoxmlPackage;
use crate::package_edit::{add_relationship, ensure_raw_part, validate_package_invariants};
use crate::revision_view::project_final_paragraph_text;
use crate::tree::{NodeIdAllocator, NodeKind, OoxmlNode};

#[test]
fn glossary_upsert_list_insert_with_relationship_remapping_and_roundtrip() {
    let mut pkg = OoxmlPackage::new_blank();
    assert!(find_glossary_part_id(&pkg).is_none());
    assert!(list_glossary_doc_parts(&pkg).is_empty());

    let builder = WmlBuilder::for_part(pkg.main_part());
    let mut alloc = NodeIdAllocator::new();
    let p_style = builder.generic_wml(
        alloc.alloc(),
        "pStyle",
        vec![builder.attr("val", "Heading1")],
        Vec::new(),
    );
    let p_pr = builder.elem(
        alloc.alloc(),
        NodeKind::ParagraphProperties,
        "pPr",
        Vec::new(),
        vec![OoxmlNode::Element(p_style)],
    );
    let txt_run = builder.elem(
        alloc.alloc(),
        NodeKind::Run,
        "r",
        Vec::new(),
        vec![OoxmlNode::Element(
            builder.text_elem(&mut alloc, "Building Block Link"),
        )],
    );
    let link = builder.elem(
        alloc.alloc(),
        NodeKind::Hyperlink,
        "hyperlink",
        vec![crate::tree::OoxmlAttribute::new(
            crate::namespaces::XmlNamespace::Rels,
            "id",
            Some(std::sync::Arc::from("r")),
            "rId99".to_owned(),
        )],
        vec![OoxmlNode::Element(txt_run)],
    );
    let block = builder.elem(
        alloc.alloc(),
        NodeKind::Paragraph,
        "p",
        Vec::new(),
        vec![OoxmlNode::Element(p_pr), OoxmlNode::Element(link)],
    );

    let glossary_id = upsert_glossary_doc_part(
        &mut pkg,
        &DocPartSpec {
            name: "Disclaimer".to_owned(),
            gallery: Some("AutoText".to_owned()),
            category: Some("General".to_owned()),
            style_id: Some("Heading1".to_owned()),
            description: Some("Standard legal disclaimer".to_owned()),
            guid: Some("{11111111-2222-3333-4444-555555555555}".to_owned()),
            types: vec!["autoExp".to_owned()],
            behaviors: vec!["p".to_owned()],
            blocks: vec![block],
        },
    )
    .expect("upsert glossary docPart");

    // Attach external hyperlink relationship under word/glossary/_rels/document.xml.rels.
    let glossary_part = pkg.part(&glossary_id).unwrap().clone();
    let _ = OPC_RELS_NS;
    let _ = WML_NS;
    let _ = CONTENT_TYPE_XML;
    let _ = REL_TYPE_IMAGE;
    let _ = ensure_raw_part;
    let added_rid = add_relationship(
        &mut pkg,
        Some(&glossary_id),
        REL_TYPE_HYPERLINK,
        "https://example.com/disclaimer",
        TargetMode::External,
    )
    .expect("add glossary rel");
    // Rewrite rId99 in the stored docPart to match the minted glossary rel ID.
    let mut root_str =
        String::from_utf8(crate::serialize_ooxml_part(&glossary_part).unwrap()).unwrap();
    root_str = root_str.replace("rId99", &added_rid);
    let raw = crate::xml::read_xml_bounded(root_str.as_bytes(), &ResourceLimits::DEFAULT).unwrap();
    let mut wc = crate::errors::WarningCollector::new(ResourceLimits::DEFAULT.max_warnings);
    let rebuilt = crate::tree::build_ooxml_part(
        glossary_id.clone(),
        glossary_part.content_type.clone(),
        &raw,
        &mut wc,
    )
    .unwrap();
    crate::package_edit::ensure_part(&mut pkg, rebuilt).unwrap();

    let entries = list_glossary_doc_parts(&pkg);
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].name, "Disclaimer");
    assert_eq!(entries[0].gallery.as_deref(), Some("AutoText"));
    assert_eq!(entries[0].block_count, 1);

    let inserted = insert_glossary_doc_part(&mut pkg, "Disclaimer", Some("AutoText"), None, true)
        .expect("insert building block");
    assert_eq!(inserted.len(), 1);

    let main_id = pkg.main_part_id().clone();
    assert!(
        pkg.relationships()
            .for_owner(Some(&main_id))
            .iter()
            .any(|r| r.rel_type == REL_TYPE_HYPERLINK
                && r.raw_target == "https://example.com/disclaimer")
    );

    let before_el = crate::ops::find_element_in_part(pkg.main_part(), inserted[0])
        .expect("inserted paragraph before reload");
    assert_eq!(
        project_final_paragraph_text(before_el),
        "Building Block Link"
    );

    validate_package_invariants(&pkg).expect("valid invariants");
    let bytes = pkg.to_bytes().expect("serialize");
    let (reloaded, _) = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).expect("reload");
    assert_eq!(list_glossary_doc_parts(&reloaded).len(), 1);
    let p_el = crate::ops::section::find_body(reloaded.main_part())
        .expect("body after reload")
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .rfind(|e| e.kind == NodeKind::Paragraph)
        .expect("inserted paragraph after reload");
    assert_eq!(project_final_paragraph_text(p_el), "Building Block Link");

    // Upserting with gallery: None must not overwrite an entry in gallery: Some("AutoText").
    upsert_glossary_doc_part(
        &mut pkg,
        &DocPartSpec {
            name: "Disclaimer".to_owned(),
            gallery: None,
            category: None,
            style_id: None,
            description: None,
            guid: None,
            types: Vec::new(),
            behaviors: Vec::new(),
            blocks: vec![builder.elem(
                alloc.alloc(),
                NodeKind::Paragraph,
                "p",
                Vec::new(),
                vec![OoxmlNode::Element(builder.elem(
                    alloc.alloc(),
                    NodeKind::Run,
                    "r",
                    Vec::new(),
                    vec![OoxmlNode::Element(
                        builder.text_elem(&mut alloc, "Default Gallery"),
                    )],
                ))],
            )],
        },
    )
    .expect("upsert gallery=None entry with same name");
    let entries_after = list_glossary_doc_parts(&pkg);
    assert_eq!(entries_after.len(), 2);
    assert!(
        entries_after
            .iter()
            .any(|e| e.gallery.as_deref() == Some("AutoText"))
    );
    assert!(entries_after.iter().any(|e| e.gallery.is_none()));

    // Reject invalid whitespace/empty style_id cleanly.
    assert!(matches!(
        upsert_glossary_doc_part(
            &mut pkg,
            &DocPartSpec {
                name: "Bad".to_owned(),
                gallery: None,
                category: None,
                style_id: Some("   ".to_owned()),
                description: None,
                guid: None,
                types: Vec::new(),
                behaviors: Vec::new(),
                blocks: vec![builder.elem(
                    alloc.alloc(),
                    NodeKind::Paragraph,
                    "p",
                    Vec::new(),
                    Vec::new(),
                )],
            },
        ),
        Err(crate::StoreRejection::InvalidArgs(_))
    ));

    let _ = PartId::new("word/glossary/document.xml").unwrap();
}
