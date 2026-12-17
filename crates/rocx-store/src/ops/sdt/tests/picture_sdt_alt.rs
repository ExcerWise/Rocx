use super::*;

#[test]
fn picture_sdt_alt_text_updates_under_forms_protection_and_rejects_empty_placeholder() {
    use crate::ops::sdt::list_document_content_controls;
    use crate::package_edit::validate_package_invariants;

    let settings = format!(
        r#"<w:settings xmlns:w="{WML_NS}"><w:documentProtection w:edit="forms" w:enforcement="1"/></w:settings>"#
    );
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:sdt>
                    <w:sdtPr><w:picture/></w:sdtPr>
                    <w:sdtContent><w:p><w:r><w:t>Pick image</w:t></w:r></w:p></w:sdtContent>
                </w:sdt>
                <w:sectPr/>
            </w:body></w:document>"#
    );
    let mut store = TreeDocumentStore::new(pkg_with_settings(&doc, &settings));
    let sdt_id = store.index().content_controls()[0];

    // Empty Picture SDT without a drawing rejects PictureAltText cleanly.
    assert!(matches!(
        store.transact([TreeDocOp::SetContentControlValue {
            sdt_id,
            value: ContentControlValue::PictureAltText(Some("NoImage".to_owned())),
        }]),
        Err(StoreRejection::InvalidOperation(_))
    ));

    let png: Vec<u8> = vec![
        0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44,
        0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1F,
        0x15, 0xC4, 0x89, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9C, 0x63, 0x00,
        0x01, 0x00, 0x00, 0x05, 0x00, 0x01, 0x0D, 0x0A, 0x2D, 0xB4, 0x00, 0x00, 0x00, 0x00, 0x49,
        0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
    ];
    store
        .transact([TreeDocOp::SetContentControlValue {
            sdt_id,
            value: ContentControlValue::Picture {
                image_bytes: png,
                content_type: "image/png".to_owned(),
                alt_text: Some("Original".to_owned()),
            },
        }])
        .expect("populate picture under forms protection");
    assert_eq!(
        list_document_content_controls(store.package())[0]
            .picture_alt
            .as_deref(),
        Some("Original")
    );

    store
        .transact([TreeDocOp::SetContentControlValue {
            sdt_id,
            value: ContentControlValue::PictureAltText(Some("Updated".to_owned())),
        }])
        .expect("update picture alt text under forms protection");
    assert_eq!(
        list_document_content_controls(store.package())[0]
            .picture_alt
            .as_deref(),
        Some("Updated")
    );

    store
        .transact([TreeDocOp::SetContentControlValue {
            sdt_id,
            value: ContentControlValue::PictureAltText(None),
        }])
        .expect("clear picture alt text");
    assert_eq!(
        list_document_content_controls(store.package())[0].picture_alt,
        None
    );
    validate_package_invariants(store.package()).expect("valid invariants");
}

#[test]
fn signature_line_sdt_authorization_fails_closed_in_community_and_delegates_to_provider() {
    use rocx_contracts::{
        CommunitySignatureProvider, EngineError, OoxmlSignatureProvider, OoxmlSignatureSummary,
        OoxmlSigningRequest, SecretCredential,
    };

    use super::super::{
        apply_sdt_op_with_signature_provider, authorize_signature_control_kind,
        authorize_signature_sdt_provider,
    };
    use crate::tree::{NodeIdAllocator, PartIndex};

    struct MockSignatureProvider {
        allow_sdt: bool,
    }
    impl OoxmlSignatureProvider for MockSignatureProvider {
        fn inspect_signatures(
            &self,
            _package_bytes: &[u8],
            _limits: &ResourceLimits,
        ) -> Result<OoxmlSignatureSummary, EngineError> {
            Ok(OoxmlSignatureSummary::default())
        }

        fn verify_signatures(
            &self,
            _package_bytes: &[u8],
            _limits: &ResourceLimits,
        ) -> Result<OoxmlSignatureSummary, EngineError> {
            Ok(OoxmlSignatureSummary::default())
        }

        fn sign_package(
            &self,
            package_bytes: &[u8],
            _request: &OoxmlSigningRequest,
            _credential: Option<&SecretCredential>,
            _limits: &ResourceLimits,
        ) -> Result<Vec<u8>, EngineError> {
            Ok(package_bytes.to_vec())
        }

        fn authorize_signature_line_sdt(&self) -> Result<(), EngineError> {
            if self.allow_sdt {
                Ok(())
            } else {
                Err(EngineError::DigitalSignatureUnsupported)
            }
        }
    }

    // Fail closed when None or CommunitySignatureProvider.
    for provider in [
        None,
        Some(&CommunitySignatureProvider as &dyn OoxmlSignatureProvider),
    ] {
        let err = authorize_signature_control_kind("signatureLine", provider)
            .expect_err("community must reject signatureLine");
        assert_eq!(
            err,
            StoreRejection::InvalidOperation(
                "digital signature content controls are not supported".to_owned()
            )
        );
        assert!(authorize_signature_control_kind("plainText", provider).is_ok());
        assert!(authorize_signature_sdt_provider(provider).is_err());
    }

    let mock_allow = MockSignatureProvider { allow_sdt: true };
    assert!(authorize_signature_control_kind("signatureLine", Some(&mock_allow)).is_ok());

    let sig_doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body><w:sdt><w:sdtPr><w:docPartObj><w:docPartGallery w:val="Signature Line"/></w:docPartObj></w:sdtPr><w:sdtContent><w:p><w:r><w:t>Sign here</w:t></w:r></w:p></w:sdtContent></w:sdt></w:body></w:document>"#
    );
    let mut pkg = pkg_with_settings(&sig_doc, &format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#));
    let main_id = pkg.main_part_id().clone();
    let sdt_id = list_document_content_controls(&pkg)
        .into_iter()
        .next()
        .map(|c| c.sdt_id);
    assert!(sdt_id.is_none());

    let raw_sdt_id = pkg.main_part().root.children[0]
        .as_element()
        .unwrap()
        .children[0]
        .as_element()
        .unwrap()
        .id;

    let mut index = PartIndex::build(pkg.main_part());
    let mut alloc = NodeIdAllocator::from_part(pkg.main_part());
    let remove_op = TreeDocOp::RemoveContentControl {
        sdt_id: raw_sdt_id,
        keep_content: true,
    };

    let comm_err = apply_sdt_op_with_signature_provider(
        &mut pkg,
        &mut index,
        &main_id,
        &remove_op,
        &mut alloc,
        Some(&CommunitySignatureProvider),
    )
    .expect_err("community must reject signature SDT removal");
    assert_eq!(
        comm_err,
        StoreRejection::InvalidOperation(
            "digital signature content controls are not supported".to_owned()
        )
    );

    apply_sdt_op_with_signature_provider(
        &mut pkg,
        &mut index,
        &main_id,
        &remove_op,
        &mut alloc,
        Some(&mock_allow),
    )
    .expect("mock pro signature provider authorizes signature SDT removal");
}

#[test]
fn data_bound_sdt_two_way_sync_updates_custom_xml_siblings_and_undo_redo() {
    use rocx_contracts::PartId;

    use crate::ops::sdt::{sync_sdts_from_custom_xml, update_custom_xml_node_and_sync};
    use crate::tree::OoxmlNode;

    let store_id = "{11111111-2222-3333-4444-555555555555}";
    let prefix = r#"xmlns:ns='urn:test'"#;
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}">
                <w:body>
                    <w:sdt>
                        <w:sdtPr>
                            <w:alias w:val="Customer A"/>
                            <w:dataBinding w:storeItemID="{store_id}" w:xpath="/ns:order/ns:customer" w:prefixMappings="{prefix}"/>
                            <w:text/>
                        </w:sdtPr>
                        <w:sdtContent><w:p><w:r><w:t>Stale</w:t></w:r></w:p></w:sdtContent>
                    </w:sdt>
                    <w:sdt>
                        <w:sdtPr>
                            <w:alias w:val="Customer B"/>
                            <w:dataBinding w:storeItemID="{store_id}" w:xpath="/ns:order/ns:customer" w:prefixMappings="{prefix}"/>
                            <w:text/>
                        </w:sdtPr>
                        <w:sdtContent><w:p><w:r><w:t>Old</w:t></w:r></w:p></w:sdtContent>
                    </w:sdt>
                    <w:sdt>
                        <w:sdtPr>
                            <w:alias w:val="Locked Customer"/>
                            <w:lock w:val="contentLocked"/>
                            <w:dataBinding w:storeItemID="{store_id}" w:xpath="/ns:order/ns:customer" w:prefixMappings="{prefix}"/>
                            <w:text/>
                        </w:sdtPr>
                        <w:sdtContent><w:p><w:r><w:t>Locked</w:t></w:r></w:p></w:sdtContent>
                    </w:sdt>
                </w:body>
            </w:document>"#
    );
    let custom = r#"<ns:order xmlns:ns="urn:test"><ns:customer>Alice</ns:customer></ns:order>"#;
    let mut pkg = pkg_with_custom_xml(&doc, custom, store_id);

    // Initial CustomXML -> SDT pull sync refreshes both unlocked and locked display values.
    sync_sdts_from_custom_xml(&mut pkg).expect("initial sync");
    let controls = list_document_content_controls(&pkg);
    assert_eq!(controls.len(), 3);
    assert_eq!(controls[0].current_value, "Alice");
    assert_eq!(controls[1].current_value, "Alice");
    let sdt1 = controls[0].sdt_id;
    let sdt3_locked = controls[2].sdt_id;

    let mut store = TreeDocumentStore::new(pkg);

    // Editing content-locked bound SDT must still be rejected.
    let locked_err = store
        .transact([TreeDocOp::SetContentControlValue {
            sdt_id: sdt3_locked,
            value: ContentControlValue::Text("Forbidden".to_owned()),
        }])
        .expect_err("contentLocked bound SDT must remain locked");
    assert!(matches!(locked_err, StoreRejection::ContentControlLocked));

    // Setting SDT 1 writes back to CustomXML and refreshes sibling SDT 2.
    store
        .transact([TreeDocOp::SetContentControlValue {
            sdt_id: sdt1,
            value: ContentControlValue::Text("Bob".to_owned()),
        }])
        .expect("set bound sdt1");
    let controls = list_document_content_controls(store.package());
    assert_eq!(controls[0].current_value, "Bob");
    assert_eq!(controls[1].current_value, "Bob");
    let custom_part_id = PartId::new("customXml/item1.xml").unwrap();
    let custom_part = store
        .package()
        .part(&custom_part_id)
        .expect("customXml part");
    let custom_xml_str =
        String::from_utf8(crate::serialize_ooxml_part(custom_part).unwrap()).unwrap();
    assert!(custom_xml_str.contains(">Bob<"));

    // Undo reverts both SDTs and CustomXML to Alice; redo restores Bob.
    store.undo().expect("undo bound edit");
    let controls = list_document_content_controls(store.package());
    assert_eq!(controls[0].current_value, "Alice");
    assert_eq!(controls[1].current_value, "Alice");
    let custom_part = store.package().part(&custom_part_id).unwrap();
    assert!(
        String::from_utf8(crate::serialize_ooxml_part(custom_part).unwrap())
            .unwrap()
            .contains(">Alice<")
    );
    store.redo().expect("redo bound edit");
    assert_eq!(
        list_document_content_controls(store.package())[1].current_value,
        "Bob"
    );

    // Direct text insertion inside SDT 1 paragraph triggers two-way sync too.
    let sdt1_elem = find_element_in_part(store.package().main_part(), sdt1).unwrap();
    let sdt1_para = sdt1_elem
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.kind == NodeKind::ContentControlContent)
        .unwrap()
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.kind == NodeKind::Paragraph)
        .unwrap()
        .id;
    store
        .transact([TreeDocOp::InsertText {
            paragraph_id: sdt1_para,
            offset: 3,
            text: "!".to_owned(),
        }])
        .expect("insert text inside bound sdt");
    let controls = list_document_content_controls(store.package());
    assert_eq!(controls[0].current_value, "Bob!");
    assert_eq!(controls[1].current_value, "Bob!");

    // Programmatic CustomXML mutation syncs back to all bound SDTs.
    let mut raw_pkg = store.snapshot();
    update_custom_xml_node_and_sync(
        &mut raw_pkg,
        Some(store_id),
        "/ns:order/ns:customer",
        Some(prefix),
        "Carol",
    )
    .expect("update custom xml node and sync");
    let controls = list_document_content_controls(&raw_pkg);
    assert_eq!(controls[0].current_value, "Carol");
    assert_eq!(controls[1].current_value, "Carol");
}

#[test]
fn repeating_section_insert_duplicate_remove_reorder_and_gallery_sdts_round_trip() {
    use crate::namespaces::W15_NS;

    let store_id = "{AAAAAAAA-BBBB-CCCC-DDDD-EEEEEEEEEEEE}";
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:w15="{W15_NS}">
                <w:body>
                    <w:sdt>
                        <w:sdtPr>
                            <w:alias w:val="Line Items"/>
                            <w:dataBinding w:storeItemID="{store_id}" w:xpath="/invoice/items/item"/>
                            <w15:repeatingSection>
                                <w15:sectionTitle w15:val="Item"/>
                            </w15:repeatingSection>
                        </w:sdtPr>
                        <w:sdtContent>
                            <w:sdt>
                                <w:sdtPr><w15:repeatingSectionItem/></w:sdtPr>
                                <w:sdtContent>
                                    <w:p><w:r><w:t>Item 1</w:t></w:r></w:p>
                                </w:sdtContent>
                            </w:sdt>
                        </w:sdtContent>
                    </w:sdt>
                    <w:p><w:r><w:t>Tail</w:t></w:r></w:p>
                </w:body>
            </w:document>"#
    );
    let custom = r#"<invoice><items><item>First</item></items></invoice>"#;
    let pkg = pkg_with_custom_xml(&doc, custom, store_id);
    let mut store = TreeDocumentStore::new(pkg);

    let controls = list_document_content_controls(store.package());
    let section_id = controls
        .iter()
        .find(|c| matches!(c.kind, ContentControlKind::RepeatingSection { .. }))
        .expect("repeatingSection")
        .sdt_id;
    let first_item_id = controls
        .iter()
        .find(|c| matches!(c.kind, ContentControlKind::RepeatingSectionItem))
        .expect("repeatingSectionItem")
        .sdt_id;

    // Insert a second repeating section item (clones template + customXml item).
    store
        .transact([TreeDocOp::InsertRepeatingSectionItem {
            repeating_section_id: section_id,
            index: None,
        }])
        .expect("insert repeating section item");
    let items_after_insert: Vec<_> = list_document_content_controls(store.package())
        .into_iter()
        .filter(|c| matches!(c.kind, ContentControlKind::RepeatingSectionItem))
        .collect();
    assert_eq!(items_after_insert.len(), 2);

    // Duplicate item 0 before itself -> 3 items total.
    store
        .transact([TreeDocOp::DuplicateRepeatingSectionItem {
            item_sdt_id: first_item_id,
            insert_after: false,
        }])
        .expect("duplicate repeating section item");
    let items_after_dup: Vec<_> = list_document_content_controls(store.package())
        .into_iter()
        .filter(|c| matches!(c.kind, ContentControlKind::RepeatingSectionItem))
        .collect();
    assert_eq!(items_after_dup.len(), 3);

    // Reorder item 0 to index 2.
    store
        .transact([TreeDocOp::ReorderRepeatingSectionItem {
            item_sdt_id: items_after_dup[0].sdt_id,
            target_index: 2,
        }])
        .expect("reorder item");
    let items_after_reorder: Vec<_> = list_document_content_controls(store.package())
        .into_iter()
        .filter(|c| matches!(c.kind, ContentControlKind::RepeatingSectionItem))
        .collect();
    assert_eq!(items_after_reorder.len(), 3);

    // Remove middle item -> 2 items remain.
    store
        .transact([TreeDocOp::RemoveRepeatingSectionItem {
            item_sdt_id: items_after_reorder[1].sdt_id,
        }])
        .expect("remove item");
    let items_after_remove: Vec<_> = list_document_content_controls(store.package())
        .into_iter()
        .filter(|c| matches!(c.kind, ContentControlKind::RepeatingSectionItem))
        .collect();
    assert_eq!(items_after_remove.len(), 2);

    // Undo remove -> 3 items restored cleanly.
    store.undo().expect("undo remove");
    let items_after_undo: Vec<_> = list_document_content_controls(store.package())
        .into_iter()
        .filter(|c| matches!(c.kind, ContentControlKind::RepeatingSectionItem))
        .collect();
    assert_eq!(items_after_undo.len(), 3);

    // Insert all gallery / structure SDT kinds on the tail paragraph and verify classification.
    let tail_para = crate::ops::section::find_body(store.package().main_part())
        .unwrap()
        .children
        .iter()
        .filter_map(crate::tree::OoxmlNode::as_element)
        .rfind(|e| e.kind == NodeKind::Paragraph)
        .unwrap()
        .id;
    for kind in [
        ContentControlKind::Group,
        ContentControlKind::Equation,
        ContentControlKind::Citation,
        ContentControlKind::Bibliography,
        ContentControlKind::DocPartObj {
            gallery: Some("Headers".to_owned()),
            category: Some("Built-In".to_owned()),
            unique: true,
        },
        ContentControlKind::DocPartList {
            gallery: Some("Cover Pages".to_owned()),
            category: None,
            unique: false,
        },
    ] {
        store
            .transact([TreeDocOp::InsertContentControl {
                anchor_id: tail_para,
                range: None,
                kind,
                alias: None,
                tag: None,
                lock: None,
                placeholder: None,
                tab_index: None,
                required: false,
                validation: None,
                insert_after: true,
            }])
            .expect("insert gallery SDT");
    }
    let all_kinds: Vec<_> = list_document_content_controls(store.package())
        .into_iter()
        .map(|c| c.kind)
        .collect();
    // Form-eligible gallery SDTs appear in list_document_content_controls;
    // non-form gallery SDTs (Group, Equation, Citation, Bibliography) are filtered out of form enumeration
    // while still preserved cleanly in canonical XML + layout.
    assert!(
        all_kinds
            .iter()
            .any(|k| matches!(k, ContentControlKind::DocPartObj { .. }))
    );
    assert!(
        all_kinds
            .iter()
            .any(|k| matches!(k, ContentControlKind::DocPartList { .. }))
    );
    let doc_xml =
        String::from_utf8(crate::serialize_ooxml_part(store.package().main_part()).unwrap())
            .unwrap();
    assert!(doc_xml.contains("<w:group/>") || doc_xml.contains("<w:group "));
    assert!(doc_xml.contains("<w:equation/>") || doc_xml.contains("<w:equation "));
    assert!(doc_xml.contains("<w:citation/>") || doc_xml.contains("<w:citation "));
    assert!(doc_xml.contains("<w:bibliography/>") || doc_xml.contains("<w:bibliography "));
    assert!(doc_xml.contains("<w:docPartObj>"));
    assert!(doc_xml.contains("<w:docPartList>"));

    // Re-serialize and validate D9 parity.
    let zip = store
        .package()
        .to_bytes()
        .expect("serialize repeating + gallery package");
    let (reopened, _) = OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT).expect("reopen");
    assert_eq!(
        canonical_ooxml_fingerprint(store.package().main_part()),
        canonical_ooxml_fingerprint(reopened.main_part())
    );
}

#[test]
fn unbound_child_sdt_and_paragraph_inside_bound_repeating_section_stay_editable() {
    use rocx_contracts::PartId;

    use crate::namespaces::W15_NS;
    use crate::tree::OoxmlNode;

    let store_id = "{99999999-1111-2222-3333-444444444444}";
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:w15="{W15_NS}">
                <w:body>
                    <w:sdt>
                        <w:sdtPr>
                            <w:dataBinding w:storeItemID="{store_id}" w:xpath="/invoice/items/item"/>
                            <w15:repeatingSection><w15:sectionTitle w15:val="Row"/></w15:repeatingSection>
                        </w:sdtPr>
                        <w:sdtContent>
                            <w:sdt>
                                <w:sdtPr><w15:repeatingSectionItem/></w:sdtPr>
                                <w:sdtContent>
                                    <w:p>
                                        <w:r><w:t>Prefix </w:t></w:r>
                                        <w:sdt>
                                            <w:sdtPr><w:alias w:val="ChildLabel"/><w:text/></w:sdtPr>
                                            <w:sdtContent><w:r><w:t>Unbound</w:t></w:r></w:sdtContent>
                                        </w:sdt>
                                    </w:p>
                                </w:sdtContent>
                            </w:sdt>
                        </w:sdtContent>
                    </w:sdt>
                </w:body>
            </w:document>"#
    );
    let custom = r#"<invoice><items><item><name>KeepMe</name></item></items></invoice>"#;
    let pkg = pkg_with_custom_xml(&doc, custom, store_id);
    let mut store = TreeDocumentStore::new(pkg);

    let controls = list_document_content_controls(store.package());
    let section_id = controls
        .iter()
        .find(|c| matches!(c.kind, ContentControlKind::RepeatingSection { .. }))
        .unwrap()
        .sdt_id;
    let child_sdt_id = controls
        .iter()
        .find(|c| c.alias.as_deref() == Some("ChildLabel"))
        .unwrap()
        .sdt_id;

    // Unbound child SDT inside data-bound repeatingSection stays editable and leaves parent XML intact.
    store
        .transact([TreeDocOp::SetContentControlValue {
            sdt_id: child_sdt_id,
            value: ContentControlValue::Text("EditedChild".to_owned()),
        }])
        .expect("edit unbound child SDT inside data-bound repeatingSection");

    // Paragraph text insert inside data-bound repeatingSectionItem must not overwrite <item>.
    let child_para = find_element_in_part(store.package().main_part(), controls[1].sdt_id)
        .unwrap()
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.kind == NodeKind::ContentControlContent)
        .unwrap()
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.kind == NodeKind::Paragraph)
        .unwrap()
        .id;
    store
        .transact([TreeDocOp::InsertText {
            paragraph_id: child_para,
            offset: 0,
            text: "Lead: ".to_owned(),
        }])
        .expect("insert text inside repeatingSectionItem paragraph");

    let custom_part = store
        .package()
        .part(&PartId::new("customXml/item1.xml").unwrap())
        .unwrap();
    let custom_xml = String::from_utf8(crate::serialize_ooxml_part(custom_part).unwrap()).unwrap();
    assert!(custom_xml.contains("<name>KeepMe</name>"));

    // Two consecutive repeatingSection mutations keep PartIndex valid for subsequent edits.
    store
        .transact([
            TreeDocOp::InsertRepeatingSectionItem {
                repeating_section_id: section_id,
                index: None,
            },
            TreeDocOp::InsertRepeatingSectionItem {
                repeating_section_id: section_id,
                index: None,
            },
        ])
        .expect("consecutive repeating section inserts in one batch rebuild PartIndex");
    let after_items: Vec<_> = list_document_content_controls(store.package())
        .into_iter()
        .filter(|c| matches!(c.kind, ContentControlKind::RepeatingSectionItem))
        .collect();
    assert_eq!(after_items.len(), 3);
    store
        .transact([TreeDocOp::DuplicateRepeatingSectionItem {
            item_sdt_id: after_items[1].sdt_id,
            insert_after: true,
        }])
        .expect("duplicate newly indexed repeating item");

    // Inline insertion of RepeatingSection / RepeatingSectionItem must be rejected.
    for bad_kind in [
        ContentControlKind::RepeatingSection {
            section_title: None,
            allow_insert_delete: true,
        },
        ContentControlKind::RepeatingSectionItem,
    ] {
        let err = store
            .transact([TreeDocOp::InsertContentControl {
                anchor_id: child_para,
                range: Some((0, 0)),
                kind: bad_kind,
                alias: None,
                tag: None,
                lock: None,
                placeholder: None,
                tab_index: None,
                required: false,
                validation: None,
                insert_after: true,
            }])
            .expect_err("inline repeatingSection must reject");
        assert!(matches!(err, StoreRejection::InvalidOperation(_)));
    }
}
