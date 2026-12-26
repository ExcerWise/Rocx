use rocx_contracts::ResourceLimits;

use crate::errors::StoreRejection;
use crate::namespaces::{OPC_CONTENT_TYPES_NS, OPC_RELS_NS, WML_NS};
use crate::opc::{
    CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS, CONTENT_TYPE_STYLES,
    REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_SETTINGS, REL_TYPE_STYLES, write_zip_deterministic,
};
use crate::ops::{PageOrientation, SectionBreakType, TreeDocOp};
use crate::oracle::{canonical_ooxml_fingerprint, diff_semantic_digests, semantic_digest};
use crate::package::OoxmlPackage;
use crate::store::TreeDocumentStore;

fn pkg_from_doc_xml(doc_xml: &str) -> OoxmlPackage {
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
        ("word/document.xml".to_owned(), doc_xml.as_bytes()),
        ("word/styles.xml".to_owned(), styles.as_bytes()),
        ("word/settings.xml".to_owned(), settings.as_bytes()),
    ])
    .expect("zip fixture");
    OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT)
        .expect("open fixture")
        .0
}

#[test]
fn rejects_textbox_section_ops_and_updates_default_ns_pg_sz_pg_mar() {
    // 1) Refuses SetSectionMark and anchored SetSectionProperties targeting a paragraph in w:txbxContent.
    let txbx_doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p><w:r><w:txbxContent><w:p><w:r><w:t>InBox</w:t></w:r></w:p></w:txbxContent></w:r></w:p>
                <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
            </w:body></w:document>"#
    );
    let mut txbx_store = TreeDocumentStore::new(pkg_from_doc_xml(&txbx_doc));
    assert_eq!(txbx_store.index().paragraphs().len(), 2);
    let body_p = txbx_store.index().paragraphs()[0];
    let box_p = txbx_store.index().paragraphs()[1];
    let body_id = txbx_store.package().main_part().root.children[0]
        .as_element()
        .unwrap()
        .id;
    assert_eq!(txbx_store.index().story_root_of(body_p), Some(body_id));
    assert_ne!(txbx_store.index().story_root_of(box_p), Some(body_id));

    assert!(matches!(
        txbx_store.transact([TreeDocOp::SetSectionMark {
            paragraph_id: box_p,
            break_type: Some(SectionBreakType::Continuous),
        }]),
        Err(StoreRejection::InvalidOperation(_))
    ));
    assert!(matches!(
        txbx_store.transact([TreeDocOp::SetSectionProperties {
            page_width_twips: Some(11906),
            page_height_twips: Some(16838),
            orientation: None,
            margin_top_twips: None,
            margin_right_twips: None,
            margin_bottom_twips: None,
            margin_left_twips: None,
            anchor_paragraph_id: Some(box_p),
        }]),
        Err(StoreRejection::InvalidOperation(_))
    ));

    // 2) Mutating existing pgSz/pgMar in a default-xmlns document (without xmlns:w) passes delta validation & D9.
    let default_ns_doc = format!(
        r#"<document xmlns="{WML_NS}"><body><p><r><t>Hello</t></r></p><sectPr><pgSz w="12240" h="15840"/><pgMar top="1440" right="1440" bottom="1440" left="1440"/></sectPr></body></document>"#
    );
    let mut ns_store = TreeDocumentStore::new(pkg_from_doc_xml(&default_ns_doc));
    ns_store
        .transact([TreeDocOp::SetSectionProperties {
            page_width_twips: None,
            page_height_twips: None,
            orientation: Some(PageOrientation::Landscape),
            margin_top_twips: Some(720),
            margin_right_twips: None,
            margin_bottom_twips: None,
            margin_left_twips: None,
            anchor_paragraph_id: None,
        }])
        .expect("default-ns section edit must pass delta validation");

    let saved = ns_store.package().to_bytes().expect("save");
    let (reopened, _) = OoxmlPackage::from_bytes(&saved, &ResourceLimits::DEFAULT).expect("reopen");
    assert_eq!(
        canonical_ooxml_fingerprint(ns_store.package().main_part()),
        canonical_ooxml_fingerprint(reopened.main_part())
    );
    assert!(
        diff_semantic_digests(
            &semantic_digest(ns_store.package()),
            &semantic_digest(&reopened)
        )
        .is_empty()
    );
}

#[test]
fn section_extended_ops_respect_ct_sectpr_sequence_and_roundtrip() {
    use super::CT_SECTPR_SEQUENCE;
    use crate::ops::{
        BorderEdgeName, BorderEdgeWrite, LifecycleOp, PageBordersDisplay, PageBordersOffset,
        PageBordersSpec, PageBordersZOrder, SectionColumnsSpec, SectionVerticalAlign,
    };
    use crate::package_edit::{settings_part_id, validate_package_invariants};
    use crate::store::{StoryScope, TransactionOptions, TreePackageStore};

    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p><w:r><w:t>First</w:t></w:r></w:p>
                <w:p><w:r><w:t>Second</w:t></w:r></w:p>
                <w:p><w:r><w:t>Third</w:t></w:r></w:p>
                <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
            </w:body></w:document>"#
    );
    let mut pkg_store = TreePackageStore::new(pkg_from_doc_xml(&doc));
    let p0 = pkg_store.body().index().paragraphs()[0];
    let p1 = pkg_store.body().index().paragraphs()[1];

    pkg_store
        .transact_story(
            StoryScope::Body,
            [
                TreeDocOp::SetSectionMark {
                    paragraph_id: p0,
                    break_type: Some(SectionBreakType::EvenPage),
                },
                TreeDocOp::SetSectionMark {
                    paragraph_id: p1,
                    break_type: Some(SectionBreakType::OddPage),
                },
                TreeDocOp::SetSectionExtendedProperties {
                    gutter_twips: Some(720),
                    rtl_gutter: Some(true),
                    vertical_align: Some(SectionVerticalAlign::Center),
                    columns: Some(SectionColumnsSpec {
                        count: 3,
                        space_twips: Some(360),
                        equal_width: true,
                        separator: true,
                        custom_cols: Vec::new(),
                    }),
                    page_borders: Some(Box::new(PageBordersSpec {
                        edges: vec![
                            BorderEdgeWrite {
                                color: Some("112233".to_owned()),
                                size_eighths_pt: Some(12),
                                space_pt: Some(24),
                                ..BorderEdgeWrite::new(BorderEdgeName::Top, "single")
                            },
                            BorderEdgeWrite {
                                color: Some("112233".to_owned()),
                                size_eighths_pt: Some(12),
                                space_pt: Some(24),
                                ..BorderEdgeWrite::new(BorderEdgeName::Left, "single")
                            },
                            BorderEdgeWrite {
                                color: Some("112233".to_owned()),
                                size_eighths_pt: Some(12),
                                space_pt: Some(24),
                                ..BorderEdgeWrite::new(BorderEdgeName::Bottom, "single")
                            },
                            BorderEdgeWrite {
                                color: Some("112233".to_owned()),
                                size_eighths_pt: Some(12),
                                space_pt: Some(24),
                                ..BorderEdgeWrite::new(BorderEdgeName::Right, "single")
                            },
                        ],
                        offset_from: PageBordersOffset::Page,
                        display: PageBordersDisplay::AllPages,
                        z_order: PageBordersZOrder::Front,
                    })),
                    anchor_paragraph_id: None,
                },
            ],
            TransactionOptions::interactive(),
        )
        .expect("extended section ops");

    pkg_store
        .apply_lifecycle_op(
            &LifecycleOp::SetMirrorMargins(true),
            TransactionOptions::interactive(),
        )
        .expect("set mirror margins");
    pkg_store
        .apply_lifecycle_op(
            &LifecycleOp::SetPageBackground {
                color_hex: Some("DDEBF7".to_owned()),
            },
            TransactionOptions::interactive(),
        )
        .expect("set page background");

    validate_package_invariants(pkg_store.package()).expect("valid package");

    let main_part = pkg_store.package().main_part();
    let bg = super::sect_child(&main_part.root, "background").expect("w:background");
    assert_eq!(bg.wml_attr("color"), Some("DDEBF7"));
    let doc_children: Vec<&str> = main_part
        .root
        .children
        .iter()
        .filter_map(|n| n.as_element().map(|e| e.local_name.as_ref()))
        .collect();
    assert_eq!(doc_children, vec!["background", "body"]);

    let body = super::find_body(main_part).unwrap();
    let sect = super::body_sect_pr(body).expect("trailing sectPr");
    let sect_order: Vec<usize> = sect
        .children
        .iter()
        .filter_map(|n| n.as_element())
        .filter_map(|e| {
            CT_SECTPR_SEQUENCE
                .iter()
                .position(|&k| k == e.local_name.as_ref())
        })
        .collect();
    assert!(sect_order.windows(2).all(|w| w[0] < w[1]));

    let settings_part = pkg_store
        .package()
        .part(&settings_part_id(pkg_store.package()).expect("settings id"))
        .expect("settings part");
    assert!(super::sect_child(&settings_part.root, "mirrorMargins").is_some());
    assert!(super::sect_child(&settings_part.root, "displayBackgroundShape").is_some());

    let saved = pkg_store.snapshot().to_bytes().expect("save");
    let (reopened, warnings) =
        OoxmlPackage::from_bytes(&saved, &ResourceLimits::DEFAULT).expect("reopen");
    assert!(warnings.is_empty());
    assert_eq!(
        canonical_ooxml_fingerprint(pkg_store.package().main_part()),
        canonical_ooxml_fingerprint(reopened.main_part())
    );
    assert!(
        diff_semantic_digests(
            &semantic_digest(pkg_store.package()),
            &semantic_digest(&reopened)
        )
        .is_empty()
    );

    // Undo background, mirror margins, and section extended batch, then redo.
    assert!(pkg_store.undo().is_some());
    assert!(super::sect_child(&pkg_store.package().main_part().root, "background").is_none());
    assert!(pkg_store.undo().is_some());
    assert!(pkg_store.undo().is_some());
    let body_after_undo = super::find_body(pkg_store.package().main_part()).unwrap();
    let sect_after_undo = super::body_sect_pr(body_after_undo).unwrap();
    assert!(super::sect_child(sect_after_undo, "pgBorders").is_none());
    assert!(super::sect_child(sect_after_undo, "cols").is_none());
    assert!(pkg_store.redo().is_some());
    assert!(pkg_store.redo().is_some());
    assert!(pkg_store.redo().is_some());
    assert_eq!(
        super::sect_child(&pkg_store.package().main_part().root, "background")
            .and_then(|e| e.wml_attr("color")),
        Some("DDEBF7")
    );
}

fn assert_rejects_invalid_hf_distances(store: &mut crate::store::TreePackageStore) {
    use super::SectionPageSetupSpec;
    use crate::store::{StoryScope, TransactionOptions};

    for (hdr, ftr) in [(Some(-1), None), (None, Some(31_681))] {
        let res = store.transact_story(
            StoryScope::Body,
            [TreeDocOp::SetSectionPageSetup(Box::new(
                SectionPageSetupSpec {
                    header_distance_twips: hdr,
                    footer_distance_twips: ftr,
                    ..SectionPageSetupSpec::default()
                },
            ))],
            TransactionOptions::interactive(),
        );
        assert!(matches!(res, Err(StoreRejection::InvalidArgs(_))));
    }
}

#[test]
fn section_header_footer_distances_persist_undo_and_validate() {
    use super::{SectionPageSetupSpec, read_section_hf_state};
    use crate::ops::{HeaderFooterKind, HeaderFooterType, LifecycleOp};
    use crate::package_edit::validate_package_invariants;
    use crate::store::{StoryScope, TransactionOptions, TreePackageStore};

    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p><w:r><w:t>Sec1</w:t></w:r></w:p>
                <w:p><w:r><w:t>Sec2</w:t></w:r></w:p>
                <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440" w:header="720" w:footer="720"/></w:sectPr>
            </w:body></w:document>"#
    );
    let mut store = TreePackageStore::new(pkg_from_doc_xml(&doc));
    let p0 = store.body().index().paragraphs()[0];
    store
        .transact_story(
            StoryScope::Body,
            [TreeDocOp::SetSectionMark {
                paragraph_id: p0,
                break_type: Some(SectionBreakType::NextPage),
            }],
            TransactionOptions::interactive(),
        )
        .expect("insert section break");

    store
        .apply_lifecycle_op(
            &LifecycleOp::CreateHeaderFooter {
                section_index: 0,
                kind: HeaderFooterKind::Header,
                hf_type: HeaderFooterType::Default,
            },
            TransactionOptions::interactive(),
        )
        .expect("create sec0 header");
    store
        .apply_lifecycle_op(
            &LifecycleOp::SetSectionFurnitureOptions {
                even_and_odd_headers: Some(true),
                different_first_page: Some(true),
                section_index: Some(0),
            },
            TransactionOptions::interactive(),
        )
        .expect("set options");

    assert_rejects_invalid_hf_distances(&mut store);

    // Update distances on section 0 only while preserving existing page margins.
    store
        .transact_story(
            StoryScope::Body,
            [TreeDocOp::SetSectionPageSetup(Box::new(
                SectionPageSetupSpec {
                    header_distance_twips: Some(540),
                    footer_distance_twips: Some(900),
                    anchor_paragraph_id: Some(p0),
                    ..SectionPageSetupSpec::default()
                },
            ))],
            TransactionOptions::interactive(),
        )
        .expect("set header/footer distances");

    validate_package_invariants(store.package()).expect("valid package");
    let s0 = read_section_hf_state(store.package(), 0);
    assert_eq!(s0.section_count, 2);
    assert!(s0.different_first_page);
    assert!(s0.even_and_odd_headers);
    assert_eq!(s0.header_distance_twips, 540);
    assert_eq!(s0.footer_distance_twips, 900);
    assert!(s0.header_default.has_own_part);
    assert!(!s0.header_default.linked_to_previous);
    assert!(s0.header_default.rel_id.is_some());

    let s1 = read_section_hf_state(store.package(), 1);
    assert_eq!(s1.header_distance_twips, 720);
    assert_eq!(s1.footer_distance_twips, 720);
    assert!(!s1.header_default.has_own_part);
    assert!(s1.header_default.linked_to_previous);
    assert_eq!(s1.header_default.rel_id, s0.header_default.rel_id);

    // Save + reopen persistence.
    let saved = store.snapshot().to_bytes().expect("save");
    let (reopened, _) = OoxmlPackage::from_bytes(&saved, &ResourceLimits::DEFAULT).expect("reopen");
    let reopened_s0 = read_section_hf_state(&reopened, 0);
    assert_eq!(reopened_s0.header_distance_twips, 540);
    assert_eq!(reopened_s0.footer_distance_twips, 900);

    // Undo + redo restores distances.
    assert!(store.undo().is_some());
    let after_undo = read_section_hf_state(store.package(), 0);
    assert_eq!(after_undo.header_distance_twips, 720);
    assert_eq!(after_undo.footer_distance_twips, 720);
    assert!(store.redo().is_some());
    let after_redo = read_section_hf_state(store.package(), 0);
    assert_eq!(after_redo.header_distance_twips, 540);
    assert_eq!(after_redo.footer_distance_twips, 900);
}

#[test]
fn line_numbering_and_suppress_round_trip_and_undo_atomically() {
    use rocx_contracts::{LineNumberRestart, LineNumberingSpec};

    use super::read_section_line_numbering;
    use crate::namespaces::CT_PPR_SEQUENCE;
    use crate::ops::OoxmlProperty;
    use crate::package_edit::validate_package_invariants;
    use crate::store::{StoryScope, TransactionOptions, TreePackageStore};
    use crate::tree::OoxmlNode;

    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p><w:pPr><w:jc w:val="left"/></w:pPr><w:r><w:t>First</w:t></w:r></w:p>
                <w:p><w:r><w:t>Second</w:t></w:r></w:p>
                <w:sectPr><w:pgBorders><w:top w:val="single" w:sz="4"/></w:pgBorders><w:pgNumType w:start="1"/><w:cols w:num="1"/></w:sectPr>
            </w:body></w:document>"#
    );
    let mut store = TreePackageStore::new(pkg_from_doc_xml(&doc));
    let p0 = store.body().index().paragraphs()[0];
    let p1 = store.body().index().paragraphs()[1];
    assert_eq!(read_section_line_numbering(store.package(), Some(p0)), None);

    let spec = LineNumberingSpec {
        count_by: 5,
        start: 10,
        distance_twips: Some(360),
        restart: LineNumberRestart::Continuous,
    };
    store
        .transact_story(
            StoryScope::Body,
            [
                TreeDocOp::SetSectionLineNumbering {
                    anchor_paragraph_id: Some(p0),
                    spec: Some(spec),
                },
                TreeDocOp::SetParagraphProperties {
                    paragraph_id: p0,
                    properties: vec![OoxmlProperty::val("jc", "center")],
                    suppress_line_numbers: Some(true),
                    suppress_auto_hyphens: None,
                },
                TreeDocOp::SetParagraphProperties {
                    paragraph_id: p1,
                    properties: Vec::new(),
                    suppress_line_numbers: Some(true),
                    suppress_auto_hyphens: None,
                },
            ],
            TransactionOptions::interactive(),
        )
        .expect("apply line numbering and suppress");

    validate_package_invariants(store.package()).expect("valid package");
    assert_eq!(
        read_section_line_numbering(store.package(), Some(p0)),
        Some(spec)
    );
    assert_eq!(
        read_section_line_numbering(store.package(), None),
        Some(spec)
    );

    // Verify CT_SECTPR_SEQUENCE and CT_PPR_SEQUENCE order.
    let body = super::find_body(store.package().main_part()).unwrap();
    let sect = super::body_sect_pr(body).unwrap();
    let sect_names: Vec<&str> = sect
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .map(|e| e.local_name.as_ref())
        .collect();
    let ln_pos = sect_names.iter().position(|&n| n == "lnNumType").unwrap();
    let pgb_pos = sect_names.iter().position(|&n| n == "pgBorders").unwrap();
    let pgn_pos = sect_names.iter().position(|&n| n == "pgNumType").unwrap();
    assert!(
        pgb_pos < ln_pos && ln_pos < pgn_pos,
        "sect order: {sect_names:?}"
    );

    let p0_el = crate::ops::find_element_in_part(store.package().main_part(), p0).unwrap();
    let (_, ppr0) = crate::ops::find_ppr(p0_el).unwrap();
    let ppr_names: Vec<&str> = ppr0
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .map(|e| e.local_name.as_ref())
        .collect();
    assert!(ppr_names.contains(&"suppressLineNumbers"));
    assert!(ppr_names.contains(&"jc"));
    let sup_rank = CT_PPR_SEQUENCE
        .iter()
        .position(|&n| n == "suppressLineNumbers")
        .unwrap();
    let jc_rank = CT_PPR_SEQUENCE.iter().position(|&n| n == "jc").unwrap();
    let sup_idx = ppr_names
        .iter()
        .position(|&n| n == "suppressLineNumbers")
        .unwrap();
    let jc_idx = ppr_names.iter().position(|&n| n == "jc").unwrap();
    assert_eq!(
        sup_rank < jc_rank,
        sup_idx < jc_idx,
        "pPr order: {ppr_names:?}"
    );

    // Save + reopen persistence.
    let saved = store.snapshot().to_bytes().expect("save");
    let (reopened, _) = OoxmlPackage::from_bytes(&saved, &ResourceLimits::DEFAULT).expect("reopen");
    assert_eq!(read_section_line_numbering(&reopened, None), Some(spec));

    // Removing line numbering and clearing suppressLineNumbers.
    store
        .transact_story(
            StoryScope::Body,
            [
                TreeDocOp::SetSectionLineNumbering {
                    anchor_paragraph_id: None,
                    spec: None,
                },
                TreeDocOp::SetParagraphProperties {
                    paragraph_id: p0,
                    properties: vec![OoxmlProperty::val("jc", "center")],
                    suppress_line_numbers: Some(false),
                    suppress_auto_hyphens: None,
                },
            ],
            TransactionOptions::interactive(),
        )
        .expect("clear line numbering and suppress");
    assert_eq!(read_section_line_numbering(store.package(), None), None);
    let p0_cleared = crate::ops::find_element_in_part(store.package().main_part(), p0).unwrap();
    assert!(
        !p0_cleared
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .any(|e| e.is_wml("pPr") && super::sect_child(e, "suppressLineNumbers").is_some())
    );

    // Atomic undo restores both; redo clears again.
    assert!(store.undo().is_some());
    assert_eq!(
        read_section_line_numbering(store.package(), None),
        Some(spec)
    );
    assert!(store.undo().is_some());
    assert_eq!(read_section_line_numbering(store.package(), None), None);
    assert!(store.redo().is_some());
    assert_eq!(
        read_section_line_numbering(store.package(), None),
        Some(spec)
    );
}

#[test]
fn suppress_line_numbers_emits_val_zero_only_when_style_chain_suppresses() {
    use crate::ops::OoxmlProperty;
    use crate::package_edit::validate_package_invariants;
    use crate::store::{StoryScope, TransactionOptions, TreePackageStore};
    use crate::tree::OoxmlNode;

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
                <w:style w:type="paragraph" w:styleId="SuppressedStyle">
                    <w:name w:val="SuppressedStyle"/>
                    <w:basedOn w:val="Normal"/>
                    <w:pPr><w:suppressLineNumbers/></w:pPr>
                </w:style>
                <w:style w:type="paragraph" w:styleId="InheritedSuppressed">
                    <w:name w:val="InheritedSuppressed"/>
                    <w:basedOn w:val="SuppressedStyle"/>
                </w:style>
                <w:style w:type="paragraph" w:styleId="ChildCleared">
                    <w:name w:val="ChildCleared"/>
                    <w:basedOn w:val="SuppressedStyle"/>
                    <w:pPr><w:suppressLineNumbers w:val="0"/></w:pPr>
                </w:style>
            </w:styles>"#
    );
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p><w:pPr><w:suppressLineNumbers/></w:pPr><w:r><w:t>P0</w:t></w:r></w:p>
                <w:p><w:pPr><w:pStyle w:val="SuppressedStyle"/><w:jc w:val="center"/></w:pPr><w:r><w:t>P1</w:t></w:r></w:p>
                <w:p><w:pPr><w:pStyle w:val="InheritedSuppressed"/></w:pPr><w:r><w:t>P2</w:t></w:r></w:p>
                <w:p><w:pPr><w:pStyle w:val="ChildCleared"/><w:suppressLineNumbers/></w:pPr><w:r><w:t>P3</w:t></w:r></w:p>
                <w:sectPr><w:pgSz w:w="12240" w:h="15840"/></w:sectPr>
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
        ("word/document.xml".to_owned(), doc.as_bytes()),
        ("word/styles.xml".to_owned(), styles.as_bytes()),
        ("word/settings.xml".to_owned(), settings.as_bytes()),
    ])
    .expect("zip fixture");
    let (pkg, _) = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).expect("pkg");
    let mut store = TreePackageStore::new(pkg);
    let paras = store.body().index().paragraphs().to_vec();

    store
        .transact_story(
            StoryScope::Body,
            [
                TreeDocOp::SetParagraphProperties {
                    paragraph_id: paras[0],
                    properties: Vec::new(),
                    suppress_line_numbers: Some(false),
                    suppress_auto_hyphens: None,
                },
                TreeDocOp::SetParagraphProperties {
                    paragraph_id: paras[1],
                    properties: vec![
                        OoxmlProperty::val("pStyle", "SuppressedStyle"),
                        OoxmlProperty::val("jc", "center"),
                    ],
                    suppress_line_numbers: Some(false),
                    suppress_auto_hyphens: None,
                },
                TreeDocOp::SetParagraphProperties {
                    paragraph_id: paras[2],
                    properties: vec![OoxmlProperty::val("pStyle", "InheritedSuppressed")],
                    suppress_line_numbers: Some(false),
                    suppress_auto_hyphens: None,
                },
                TreeDocOp::SetParagraphProperties {
                    paragraph_id: paras[3],
                    properties: vec![OoxmlProperty::val("pStyle", "ChildCleared")],
                    suppress_line_numbers: Some(false),
                    suppress_auto_hyphens: None,
                },
            ],
            TransactionOptions::interactive(),
        )
        .expect("clear suppression");

    let sup_attr = |s: &TreePackageStore, pid| -> Option<Option<String>> {
        let el = crate::ops::find_element_in_part(s.package().main_part(), pid).unwrap();
        let (_, ppr) = crate::ops::find_ppr(el)?;
        let sup = ppr
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.is_wml("suppressLineNumbers"))?;
        Some(sup.wml_attr("val").map(str::to_owned))
    };

    assert_eq!(
        sup_attr(&store, paras[0]),
        None,
        "normal style stays minimal"
    );
    assert_eq!(
        sup_attr(&store, paras[1]),
        Some(Some("0".to_owned())),
        "named style suppression requires explicit w:val='0'"
    );
    assert_eq!(
        sup_attr(&store, paras[2]),
        Some(Some("0".to_owned())),
        "basedOn style suppression requires explicit w:val='0'"
    );
    assert_eq!(
        sup_attr(&store, paras[3]),
        None,
        "child style already clearing suppression stays minimal"
    );

    // Re-suppressing paras[1] replaces w:val="0" with <w:suppressLineNumbers/>.
    store
        .transact_story(
            StoryScope::Body,
            [TreeDocOp::SetParagraphProperties {
                paragraph_id: paras[1],
                properties: vec![
                    OoxmlProperty::val("pStyle", "SuppressedStyle"),
                    OoxmlProperty::val("jc", "center"),
                ],
                suppress_line_numbers: Some(true),
                suppress_auto_hyphens: None,
            }],
            TransactionOptions::interactive(),
        )
        .expect("re-suppress");
    assert_eq!(sup_attr(&store, paras[1]), Some(None));
    validate_package_invariants(store.package()).expect("valid package");
}

#[test]
fn textbox_governing_section_and_content_width_follow_anchor_section() {
    use crate::namespaces::{DRAWINGML_NS, WP_NS, WPS_NS};

    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:wp="{WP_NS}" xmlns:a="{DRAWINGML_NS}" xmlns:wps="{WPS_NS}"><w:body>
                <w:p><w:r><w:drawing><wp:anchor><wp:extent cx="914400" cy="914400"/><wp:docPr id="1" name="Box1"/><a:graphic><a:graphicData uri="http://schemas.microsoft.com/office/word/2010/wordprocessingShape"><wps:wsp><wps:txbx><w:txbxContent><w:p><w:r><w:t>InSec1Box</w:t></w:r></w:p></w:txbxContent></wps:txbx></wps:wsp></a:graphicData></a:graphic></wp:anchor></w:drawing></w:r></w:p>
                <w:p><w:pPr><w:sectPr><w:pgSz w:w="8000" w:h="10000"/><w:pgMar w:top="720" w:right="720" w:bottom="720" w:left="720"/></w:sectPr></w:pPr></w:p>
                <w:p><w:r><w:t>Sec2</w:t></w:r></w:p>
                <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
            </w:body></w:document>"#
    );
    let store = TreeDocumentStore::new(pkg_from_doc_xml(&doc_xml));
    let outer_p = store.index().paragraphs()[0];
    let box_p = store.index().paragraphs()[1];
    assert_eq!(
        super::governing_content_width_twips(store.package().main_part(), store.index(), outer_p),
        8000 - 1440
    );
    assert_eq!(
        super::governing_content_width_twips(store.package().main_part(), store.index(), box_p),
        8000 - 1440
    );
}

#[test]
fn section_first_page_number_start_roundtrips_preserves_fmt_and_undoes() {
    use crate::package_edit::validate_package_invariants;
    use crate::store::TreeDocumentStore;

    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p><w:r><w:t>Hello</w:t></w:r></w:p>
                <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgNumType w:fmt="lowerRoman"/></w:sectPr>
            </w:body></w:document>"#
    );
    let mut store = TreeDocumentStore::new(pkg_from_doc_xml(&doc_xml));
    assert_eq!(
        super::read_first_section_page_number_start(store.package()),
        None
    );

    store
        .transact([TreeDocOp::SetSectionPageNumberStart { start: Some(4) }])
        .expect("set start 4");
    assert_eq!(
        super::read_first_section_page_number_start(store.package()),
        Some(4)
    );
    let body = super::find_body(store.package().main_part()).unwrap();
    let sect = super::body_sect_pr(body).unwrap();
    let pg = super::sect_child(sect, "pgNumType").unwrap();
    assert_eq!(pg.wml_attr("fmt"), Some("lowerRoman"));
    assert_eq!(pg.wml_attr("start"), Some("4"));

    store
        .transact([TreeDocOp::SetSectionPageNumberStart { start: None }])
        .expect("clear start");
    assert_eq!(
        super::read_first_section_page_number_start(store.package()),
        None
    );
    let body2 = super::find_body(store.package().main_part()).unwrap();
    let pg2 = super::sect_child(super::body_sect_pr(body2).unwrap(), "pgNumType").unwrap();
    assert_eq!(pg2.wml_attr("fmt"), Some("lowerRoman"));
    assert_eq!(pg2.wml_attr("start"), None);

    let _ = store.undo().expect("undo clear");
    assert_eq!(
        super::read_first_section_page_number_start(store.package()),
        Some(4)
    );
    assert!(
        store
            .transact([TreeDocOp::SetSectionPageNumberStart { start: Some(0) }])
            .is_err()
    );
    validate_package_invariants(store.package()).expect("valid package");
}

#[test]
fn section_margin_clamping_and_validation_handle_i32_min_without_overflow() {
    assert_eq!(
        super::sect_pr::clamped_margin(Some("-2147483648"), 1440),
        1440
    );
    assert_eq!(
        super::sect_pr::clamped_margin(Some("2147483647"), 1440),
        1440
    );
    assert_eq!(super::sect_pr::clamped_margin(Some("-720"), 1440), -720);

    let metrics = super::SectionMetrics {
        width: 12_240,
        height: 15_840,
        top: 1_440,
        right: 1_440,
        bottom: 1_440,
        left: 1_440,
        gutter: 0,
    };
    let bad_height = super::SectionWriteSpec {
        margin_top: Some(i32::MIN),
        ..Default::default()
    };
    assert!(matches!(
        super::sect_pr::validate_content_box(metrics, &bad_height),
        Err(StoreRejection::InvalidArgs(_))
    ));

    let bad_width = super::SectionWriteSpec {
        margin_left: Some(i32::MAX),
        margin_right: Some(i32::MAX),
        ..Default::default()
    };
    assert!(matches!(
        super::sect_pr::validate_content_box(metrics, &bad_width),
        Err(StoreRejection::InvalidArgs(_))
    ));
}
