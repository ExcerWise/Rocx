use super::*;

#[test]
fn postal_control_round_trip() {
    use rocx_contracts::{FormValidationRule, PostalCountry};
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let doc = format!(r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p/></w:body></w:document>"#);
    let mut store = TreeDocumentStore::new(pkg_with_settings(&doc, &settings));
    let anchor_id = store.index().paragraphs()[0];
    for (rule, raw, expected) in [
        (
            FormValidationRule::PostalCode(PostalCountry::PT),
            "1000001",
            "1000-001",
        ),
        (
            FormValidationRule::PostalCode(PostalCountry::NL),
            "1012ab",
            "1012 AB",
        ),
        (FormValidationRule::ZipCode, "1012ab", "1012ab"),
    ] {
        let sdt_id = store
            .transact([TreeDocOp::InsertContentControl {
                anchor_id,
                range: None,
                kind: ContentControlKind::PlainText,
                alias: None,
                tag: None,
                lock: None,
                insert_after: true,
                placeholder: None,
                tab_index: None,
                required: true,
                validation: Some(rule.clone()),
            }])
            .unwrap()
            .created_nodes[0];
        store
            .transact([TreeDocOp::SetContentControlValue {
                sdt_id,
                value: ContentControlValue::Text(raw.into()),
            }])
            .unwrap();
        let control = crate::ops::sdt::list_document_content_controls(store.package())
            .into_iter()
            .find(|c| c.sdt_id == sdt_id)
            .unwrap();
        assert_eq!(control.validation, Some(rule));
        assert_eq!(control.current_value, expected);
        assert_eq!(control.validation_error, None);
    }
}

#[test]
fn content_control_all_seven_kinds_validation_and_table_order_round_trip() {
    use std::time::Instant;

    use rocx_contracts::FormValidationRule;

    use crate::ops::sdt::{list_document_content_controls, validate_form_field_value};
    use crate::package_edit::validate_package_invariants;

    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p><w:r><w:t>Body controls</w:t></w:r></w:p>
                <w:tbl>
                    <w:tr>
                        <w:tc><w:p><w:r><w:t>CellA</w:t></w:r></w:p></w:tc>
                        <w:tc><w:p><w:r><w:t>CellB</w:t></w:r></w:p></w:tc>
                    </w:tr>
                </w:tbl>
                <w:p><w:r><w:t>Media slot</w:t></w:r></w:p>
            </w:body></w:document>"#
    );
    let mut store = TreeDocumentStore::new(pkg_with_settings(&doc, &settings));
    let paras = store.index().paragraphs().to_vec();
    let p_body = paras[0];
    let p_cell_a = paras[1];
    let p_cell_b = paras[2];
    let p_media = paras[3];

    // 1) PlainText (tabIndex 30) in body
    let plain_id = store
        .transact([TreeDocOp::InsertContentControl {
            anchor_id: p_body,
            range: Some((0, 0)),
            kind: ContentControlKind::PlainText,
            alias: Some("Email".to_owned()),
            tag: Some("email".to_owned()),
            lock: None,
            insert_after: true,
            placeholder: Some("name@example.com".to_owned()),
            tab_index: Some(30),
            required: true,
            validation: Some(FormValidationRule::Email),
        }])
        .expect("insert plain SDT")
        .created_nodes[0];

    // 2) RichText (no tabIndex) in body
    let rich_id = store
        .transact([TreeDocOp::InsertContentControl {
            anchor_id: p_body,
            range: None,
            kind: ContentControlKind::RichText,
            alias: Some("Notes".to_owned()),
            tag: None,
            lock: None,
            insert_after: true,
            placeholder: Some("Enter notes".to_owned()),
            tab_index: None,
            required: false,
            validation: None,
        }])
        .expect("insert block rich SDT")
        .created_nodes[0];

    // 3) Checkbox (tabIndex 10) inside table cell A
    let chk_id = store
        .transact([TreeDocOp::InsertContentControl {
            anchor_id: p_cell_a,
            range: Some((0, 0)),
            kind: ContentControlKind::Checkbox { checked: false },
            alias: Some("Agree".to_owned()),
            tag: Some("agree".to_owned()),
            lock: None,
            insert_after: true,
            placeholder: None,
            tab_index: Some(10),
            required: true,
            validation: None,
        }])
        .expect("insert table checkbox")
        .created_nodes[0];

    // 4) Dropdown + 5) ComboBox (tabIndex 5, 20) inside table cell B
    let dd_id = store
        .transact([TreeDocOp::InsertContentControl {
            anchor_id: p_cell_b,
            range: Some((0, 0)),
            kind: ContentControlKind::Dropdown {
                items: vec![ContentControlListItem {
                    display_text: "Gold".to_owned(),
                    value: "gold".to_owned(),
                }],
                combo_box: false,
            },
            alias: Some("Tier".to_owned()),
            tag: Some("tier".to_owned()),
            lock: None,
            insert_after: true,
            placeholder: None,
            tab_index: Some(5),
            required: false,
            validation: None,
        }])
        .expect("insert table dropdown")
        .created_nodes[0];

    let combo_id = store
        .transact([TreeDocOp::InsertContentControl {
            anchor_id: p_cell_b,
            range: None,
            kind: ContentControlKind::Dropdown {
                items: vec![ContentControlListItem {
                    display_text: "US".to_owned(),
                    value: "US".to_owned(),
                }],
                combo_box: true,
            },
            alias: Some("Region".to_owned()),
            tag: Some("region".to_owned()),
            lock: None,
            insert_after: true,
            placeholder: Some("Pick or type".to_owned()),
            tab_index: Some(20),
            required: false,
            validation: None,
        }])
        .expect("insert table comboBox")
        .created_nodes[0];

    // 6) Date (tabIndex 15) + 7) Picture (tabIndex 25)
    let date_id = store
        .transact([TreeDocOp::InsertContentControl {
            anchor_id: p_media,
            range: Some((0, 0)),
            kind: ContentControlKind::Date {
                format: Some("yyyy-MM-dd".to_owned()),
                locale: Some("en-US".to_owned()),
            },
            alias: Some("StartDate".to_owned()),
            tag: Some("startDate".to_owned()),
            lock: None,
            insert_after: true,
            placeholder: Some("yyyy-MM-dd".to_owned()),
            tab_index: Some(15),
            required: false,
            validation: None,
        }])
        .expect("insert date SDT")
        .created_nodes[0];

    let pic_id = store
        .transact([TreeDocOp::InsertContentControl {
            anchor_id: p_media,
            range: None,
            kind: ContentControlKind::Picture,
            alias: Some("Photo".to_owned()),
            tag: Some("photo".to_owned()),
            lock: None,
            insert_after: true,
            placeholder: Some("Insert image".to_owned()),
            tab_index: Some(25),
            required: false,
            validation: None,
        }])
        .expect("insert picture SDT")
        .created_nodes[0];

    // Update Picture SDT with valid 1x1 PNG.
    let png: Vec<u8> = vec![
        0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44,
        0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1F,
        0x15, 0xC4, 0x89, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9C, 0x63, 0x00,
        0x01, 0x00, 0x00, 0x05, 0x00, 0x01, 0x0D, 0x0A, 0x2D, 0xB4, 0x00, 0x00, 0x00, 0x00, 0x49,
        0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
    ];
    store
        .transact([TreeDocOp::SetContentControlValue {
            sdt_id: pic_id,
            value: ContentControlValue::Picture {
                image_bytes: png,
                content_type: "image/png".to_owned(),
                alt_text: Some("Avatar".to_owned()),
            },
        }])
        .expect("set picture SDT value");

    // Verify ordering by explicit tabIndex (5, 10, 15, 20, 25, 30), then None (rich_id).
    let controls = list_document_content_controls(store.package());
    let ordered_ids: Vec<_> = controls.iter().map(|c| c.sdt_id).collect();
    assert_eq!(
        ordered_ids,
        vec![dd_id, chk_id, date_id, combo_id, pic_id, plain_id, rich_id]
    );
    assert!(
        controls
            .iter()
            .find(|c| c.sdt_id == chk_id)
            .unwrap()
            .in_table_cell
    );
    assert!(
        controls
            .iter()
            .find(|c| c.sdt_id == dd_id)
            .unwrap()
            .in_table_cell
    );
    assert!(
        controls
            .iter()
            .find(|c| c.sdt_id == combo_id)
            .unwrap()
            .in_table_cell
    );

    // Linear-time validator checks & ReDoS guard.
    assert!(validate_form_field_value(&FormValidationRule::Email, true, "a@b.com").is_ok());
    assert!(validate_form_field_value(&FormValidationRule::Email, true, "bad").is_err());
    assert!(
        validate_form_field_value(&FormValidationRule::Phone, true, "+1 (555) 123-4567").is_ok()
    );
    assert!(validate_form_field_value(&FormValidationRule::Phone, true, "abc").is_err());
    assert!(validate_form_field_value(&FormValidationRule::ZipCode, true, "12345-6789").is_ok());
    assert!(validate_form_field_value(&FormValidationRule::ZipCode, true, "xx").is_err());
    assert!(
        validate_form_field_value(
            &FormValidationRule::NumberRange {
                min: Some(1.0),
                max: Some(10.0)
            },
            true,
            "5.5"
        )
        .is_ok()
    );
    assert!(
        validate_form_field_value(
            &FormValidationRule::NumberRange {
                min: Some(1.0),
                max: Some(10.0)
            },
            true,
            "12"
        )
        .is_err()
    );

    let redos_rule = FormValidationRule::Regex {
        pattern: "^(a+)+$".to_owned(),
        message: Some("Bad format".to_owned()),
    };
    let evil = format!("{}!", "a".repeat(2040));
    let start = Instant::now();
    assert!(validate_form_field_value(&redos_rule, true, &evil).is_err());
    assert!(start.elapsed().as_millis() < 200);

    // Locked SDTs reject edits; signature SDTs rejected.
    store
        .transact([TreeDocOp::SetContentControlProperties {
            sdt_id: plain_id,
            alias: None,
            tag: None,
            lock: Some(ContentControlLock::ContentLocked),
            placeholder: None,
            tab_index: None,
            required: None,
            validation: None,
            kind: None,
        }])
        .expect("lock plain SDT");
    assert_eq!(
        store.transact([TreeDocOp::SetContentControlValue {
            sdt_id: plain_id,
            value: ContentControlValue::Text("x@y.com".to_owned()),
        }]),
        Err(StoreRejection::ContentControlLocked)
    );

    let sig_doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:sdt>
                    <w:sdtPr><w:docPartObj><w:docPartGallery w:val="Signature Line"/></w:docPartObj></w:sdtPr>
                    <w:sdtContent><w:p><w:r><w:t>Sign</w:t></w:r></w:p></w:sdtContent>
                </w:sdt>
            </w:body></w:document>"#
    );
    let mut sig_store = TreeDocumentStore::new(pkg_with_settings(&sig_doc, &settings));
    let sig_sdt = sig_store.package().main_part().root.children[0]
        .as_element()
        .unwrap()
        .children[0]
        .as_element()
        .unwrap()
        .id;
    assert!(matches!(
        sig_store.transact([TreeDocOp::SetContentControlValue {
            sdt_id: sig_sdt,
            value: ContentControlValue::Text("Forged".to_owned()),
        }]),
        Err(StoreRejection::InvalidOperation(_))
    ));

    validate_package_invariants(store.package()).expect("invariants pass");
    assert_d9_parity(store.package());
}

#[test]
fn content_control_edge_cases_placeholder_picture_gc_validation_and_signatures() {
    use rocx_contracts::FormValidationRule;

    use crate::ops::sdt::{
        extract_sdt_display_text, list_document_content_controls, parse_sdt_form_props,
    };
    use crate::package_edit::validate_package_invariants;

    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p><w:r><w:t></w:t></w:r></w:p>
                <w:p><w:r><w:t>Filled</w:t></w:r></w:p>
                <w:p><w:r><w:t></w:t></w:r></w:p>
            </w:body></w:document>"#
    );
    let mut store = TreeDocumentStore::new(pkg_with_settings(&doc, &settings));
    let p_empty = store.index().paragraphs()[0];
    let p_filled = store.index().paragraphs()[1];
    let p_pic = store.index().paragraphs()[2];

    let empty_sdt = store
        .transact([TreeDocOp::InsertContentControl {
            anchor_id: p_empty,
            range: Some((0, 0)),
            kind: ContentControlKind::PlainText,
            alias: Some("EmptyField".to_owned()),
            tag: None,
            lock: None,
            placeholder: None,
            tab_index: None,
            required: false,
            validation: None,
            insert_after: true,
        }])
        .expect("insert empty sdt")
        .created_nodes[0];

    // Setting placeholder on empty control activates showingPlcHdr & populates display.
    store
        .transact([TreeDocOp::SetContentControlProperties {
            sdt_id: empty_sdt,
            alias: None,
            tag: None,
            lock: None,
            placeholder: Some(Some("Type here".to_owned())),
            tab_index: Some(Some(5)),
            required: Some(true),
            validation: Some(Some(FormValidationRule::Email)),
            kind: None,
        }])
        .expect("set placeholder on empty sdt");
    let list = list_document_content_controls(store.package());
    assert_eq!(list.len(), 1);
    assert!(list[0].showing_placeholder);
    assert_eq!(list[0].placeholder.as_deref(), Some("Type here"));
    assert_eq!(list[0].current_value, "");
    assert!(list[0].validation_error.is_some());

    // Clearing placeholder clears showingPlcHdr and stale placeholder text.
    store
        .transact([TreeDocOp::SetContentControlProperties {
            sdt_id: empty_sdt,
            alias: None,
            tag: None,
            lock: None,
            placeholder: Some(None),
            tab_index: None,
            required: None,
            validation: None,
            kind: None,
        }])
        .expect("clear placeholder");
    let cleared_el = find_element_in_part(store.package().main_part(), empty_sdt).unwrap();
    assert!(!parse_sdt_form_props(cleared_el).showing_placeholder);
    assert!(extract_sdt_display_text(cleared_el).is_empty());

    // Setting placeholder on already-populated control keeps user content untouched.
    let filled_sdt = store
        .transact([TreeDocOp::InsertContentControl {
            anchor_id: p_filled,
            range: Some((0, 6)),
            kind: ContentControlKind::PlainText,
            alias: Some("Filled".to_owned()),
            tag: None,
            lock: None,
            placeholder: None,
            tab_index: None,
            required: false,
            validation: None,
            insert_after: true,
        }])
        .expect("insert filled sdt")
        .created_nodes[0];
    store
        .transact([TreeDocOp::SetContentControlProperties {
            sdt_id: filled_sdt,
            alias: None,
            tag: None,
            lock: None,
            placeholder: Some(Some("Unused hint".to_owned())),
            tab_index: None,
            required: None,
            validation: None,
            kind: None,
        }])
        .expect("set placeholder on filled");
    let filled_el = find_element_in_part(store.package().main_part(), filled_sdt).unwrap();
    assert!(!parse_sdt_form_props(filled_el).showing_placeholder);
    assert_eq!(extract_sdt_display_text(filled_el), "Filled");

    // Picture SDT: set valid 1x1 PNG then remove control -> orphaned media GC'd.
    let pic_sdt = store
        .transact([TreeDocOp::InsertContentControl {
            anchor_id: p_pic,
            range: Some((0, 0)),
            kind: ContentControlKind::Picture,
            alias: Some("Avatar".to_owned()),
            tag: None,
            lock: None,
            placeholder: None,
            tab_index: None,
            required: false,
            validation: None,
            insert_after: true,
        }])
        .expect("insert pic sdt")
        .created_nodes[0];
    let png: Vec<u8> = vec![
        0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44,
        0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1F,
        0x15, 0xC4, 0x89, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9C, 0x63, 0x00,
        0x01, 0x00, 0x00, 0x05, 0x00, 0x01, 0x0D, 0x0A, 0x2D, 0xB4, 0x00, 0x00, 0x00, 0x00, 0x49,
        0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
    ];
    store
        .transact([TreeDocOp::SetContentControlValue {
            sdt_id: pic_sdt,
            value: ContentControlValue::Picture {
                image_bytes: png,
                content_type: "image/png".to_owned(),
                alt_text: Some("Avatar".to_owned()),
            },
        }])
        .expect("set pic");
    assert!(
        store
            .package()
            .raw_parts()
            .keys()
            .any(|id| id.as_str().starts_with("word/media/"))
    );
    store
        .transact([TreeDocOp::RemoveContentControl {
            sdt_id: pic_sdt,
            keep_content: false,
        }])
        .expect("remove pic sdt");
    assert!(
        !store
            .package()
            .raw_parts()
            .keys()
            .any(|id| id.as_str().starts_with("word/media/"))
    );
    validate_package_invariants(store.package()).expect("final invariants pass");
}

#[test]
fn content_control_validation_rules_and_signature_rejection() {
    use rocx_contracts::FormValidationRule;

    use crate::ops::sdt::{
        list_document_content_controls, reject_if_signature_control_kind, validate_form_field_value,
    };

    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p><w:r><w:t></w:t></w:r></w:p>
            </w:body></w:document>"#
    );
    let mut store = TreeDocumentStore::new(pkg_with_settings(&doc, &settings));
    let p_empty = store.index().paragraphs()[0];

    // FormValidationRule edge cases & ReDoS/bounds enforcement.
    assert!(
        validate_form_field_value(&FormValidationRule::Phone, true, "+1 (555) 123-4567").is_ok()
    );
    assert!(validate_form_field_value(&FormValidationRule::Phone, true, "abc").is_err());
    assert!(validate_form_field_value(&FormValidationRule::ZipCode, true, "10001-1234").is_ok());
    assert!(validate_form_field_value(&FormValidationRule::ZipCode, true, "BAD").is_err());
    assert!(
        validate_form_field_value(
            &FormValidationRule::NumberRange {
                min: Some(-5.5),
                max: Some(10.0)
            },
            true,
            "-5.5"
        )
        .is_ok()
    );
    assert!(
        validate_form_field_value(
            &FormValidationRule::NumberRange {
                min: Some(0.0),
                max: Some(10.0)
            },
            true,
            "NaN"
        )
        .is_err()
    );
    assert!(
        validate_form_field_value(&FormValidationRule::Email, true, &"a".repeat(2049)).is_err()
    );
    let bad_pat_rule = FormValidationRule::Regex {
        pattern: "a".repeat(257),
        message: None,
    };
    assert!(matches!(
        store.transact([TreeDocOp::InsertContentControl {
            anchor_id: p_empty,
            range: None,
            kind: ContentControlKind::PlainText,
            alias: None,
            tag: None,
            lock: None,
            placeholder: None,
            tab_index: None,
            required: false,
            validation: Some(bad_pat_rule),
            insert_after: true,
        }]),
        Err(StoreRejection::InvalidArgs(_))
    ));

    // Signature control rejection across ops & listing.
    assert!(matches!(
        reject_if_signature_control_kind("signatureLine"),
        Err(StoreRejection::InvalidOperation(_))
    ));
    let sig_doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:sdt>
                    <w:sdtPr><w:docPartObj><w:docPartGallery w:val="Signature Line"/></w:docPartObj></w:sdtPr>
                    <w:sdtContent><w:p><w:r><w:t>Sign</w:t></w:r></w:p></w:sdtContent>
                </w:sdt>
            </w:body></w:document>"#
    );
    let mut sig_store = TreeDocumentStore::new(pkg_with_settings(&sig_doc, &settings));
    assert!(list_document_content_controls(sig_store.package()).is_empty());
    let sig_sdt = sig_store.package().main_part().root.children[0]
        .as_element()
        .unwrap()
        .children[0]
        .as_element()
        .unwrap()
        .id;
    assert!(matches!(
        sig_store.transact([TreeDocOp::SetContentControlProperties {
            sdt_id: sig_sdt,
            alias: Some(Some("X".to_owned())),
            tag: None,
            lock: None,
            placeholder: None,
            tab_index: None,
            required: None,
            validation: None,
            kind: None,
        }]),
        Err(StoreRejection::InvalidOperation(_))
    ));
    assert!(matches!(
        sig_store.transact([TreeDocOp::RemoveContentControl {
            sdt_id: sig_sdt,
            keep_content: false,
        }]),
        Err(StoreRejection::InvalidOperation(_))
    ));
}
