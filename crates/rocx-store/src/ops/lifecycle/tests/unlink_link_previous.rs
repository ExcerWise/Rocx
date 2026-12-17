use super::*;

#[test]
fn unlink_link_previous_undo_history_and_picture_watermark_gc() {
    let mut store = TreePackageStore::new(two_section_pkg(false, false));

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
            &LifecycleOp::UnlinkFromPrevious {
                section_index: 1,
                kind: HeaderFooterKind::Header,
                hf_type: HeaderFooterType::Default,
            },
            TransactionOptions::interactive(),
        )
        .expect("unlink sec1 header");

    let main_id = store.package().main_part_id().clone();
    let header_rels: Vec<_> = store
        .package()
        .relationships()
        .for_owner(Some(&main_id))
        .iter()
        .filter(|r| r.rel_type == REL_TYPE_HEADER)
        .map(|r| r.id.clone())
        .collect();
    assert_eq!(header_rels.len(), 2);

    let sec1_scope = StoryScope::HeaderFooter {
        rel_id: header_rels[1].clone(),
    };
    let sec1_p0 = store
        .story_store(sec1_scope.clone())
        .unwrap()
        .index()
        .paragraphs()[0];
    store
        .transact_story(
            sec1_scope.clone(),
            [TreeDocOp::InsertText {
                paragraph_id: sec1_p0,
                offset: 0,
                text: "Sec1Hdr".to_owned(),
            }],
            TransactionOptions::interactive(),
        )
        .expect("edit unlinked header");

    // Link back to previous: deletes sec1 header part & rel cleanly.
    let hdr2_part = PartId::new("word/header2.xml").unwrap();
    store
        .apply_lifecycle_op(
            &LifecycleOp::LinkToPrevious {
                section_index: 1,
                kind: HeaderFooterKind::Header,
                hf_type: HeaderFooterType::Default,
            },
            TransactionOptions::interactive(),
        )
        .expect("link sec1 header back to previous");
    assert!(store.package().part(&hdr2_part).is_none());
    assert!(store.open_story(&sec1_scope).is_none());

    // Multi-step Undo across deleted story store restores header2 AND lets Story undo pop "Sec1Hdr"!
    assert!(store.undo().is_some());
    assert!(store.package().part(&hdr2_part).is_some());
    assert!(store.undo().is_some());
    assert!(store.redo().is_some());
    assert!(store.redo().is_some());
    assert!(store.package().part(&hdr2_part).is_none());

    // Set picture watermark on section 0, then replace with None to verify media GC.
    let tiny_png: Vec<u8> = vec![
        0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, b'I', b'H', b'D',
        b'R',
    ];
    // Out-of-bounds scale_pct must reject cleanly.
    assert!(matches!(
        store.apply_lifecycle_op(
            &LifecycleOp::SetWatermark {
                spec: WatermarkSpec::Picture {
                    image_bytes: tiny_png.clone(),
                    content_type: "image/png".to_owned(),
                    washout: true,
                    scale_pct: Some(5),
                },
                section_index: Some(0),
            },
            TransactionOptions::interactive(),
        ),
        Err(StoreRejection::InvalidArgs(_))
    ));

    store
        .apply_lifecycle_op(
            &LifecycleOp::SetWatermark {
                spec: WatermarkSpec::Picture {
                    image_bytes: tiny_png,
                    content_type: "image/png".to_owned(),
                    washout: true,
                    scale_pct: Some(50),
                },
                section_index: Some(0),
            },
            TransactionOptions::interactive(),
        )
        .expect("set picture watermark");
    let media_part = PartId::new("word/media/image1.png").unwrap();
    let hdr1_part = PartId::new("word/header1.xml").unwrap();
    assert!(store.package().raw_part(&media_part).is_some());
    assert!(
        store
            .package()
            .relationships()
            .for_owner(Some(&hdr1_part))
            .iter()
            .any(|r| r.rel_type == REL_TYPE_IMAGE)
    );

    let saved_pic = store.snapshot().to_bytes().expect("save pic watermark");
    let (reopened_pic, warnings) =
        OoxmlPackage::from_bytes(&saved_pic, &ResourceLimits::DEFAULT).expect("reopen");
    assert!(warnings.is_empty());
    assert_eq!(
        canonical_ooxml_fingerprint(store.package().main_part()),
        canonical_ooxml_fingerprint(reopened_pic.main_part())
    );
    assert!(
        diff_semantic_digests(
            &semantic_digest(store.package()),
            &semantic_digest(&reopened_pic)
        )
        .is_empty()
    );

    // Clear watermark -> GCs orphaned media part and image rel.
    store
        .apply_lifecycle_op(
            &LifecycleOp::SetWatermark {
                spec: WatermarkSpec::None,
                section_index: Some(0),
            },
            TransactionOptions::interactive(),
        )
        .expect("clear watermark");
    assert!(store.package().raw_part(&media_part).is_none());
    assert!(
        store
            .package()
            .relationships()
            .for_owner(Some(&hdr1_part))
            .iter()
            .all(|r| r.rel_type != REL_TYPE_IMAGE)
    );
}

#[test]
fn forms_protection_and_note_properties_work_across_sections_and_settings() {
    let mut store = TreePackageStore::new(two_section_pkg(true, true));
    let sec0_p = store.body().index().paragraphs()[0];
    let sec1_p = store.body().index().paragraphs()[2];

    // Protected section 0 blocks Table/Hyperlink/Bookmark ops AND package lifecycle ops.
    assert_eq!(
        store.transact_story(
            StoryScope::Body,
            [TreeDocOp::InsertTable {
                anchor_block_id: sec0_p,
                insert_after: true,
                rows: 2,
                cols: 2,
                column_widths_twips: None,
                style_id: None,
            }],
            TransactionOptions::interactive(),
        ),
        Err(StoreRejection::DocumentProtected)
    );
    assert_eq!(
        store.transact_story(
            StoryScope::Body,
            [TreeDocOp::InsertHyperlink {
                paragraph_id: sec0_p,
                start: 0,
                end: 4,
                url: Some("https://example.com".to_owned()),
                anchor: None,
                tooltip: None,
            }],
            TransactionOptions::interactive(),
        ),
        Err(StoreRejection::DocumentProtected)
    );
    assert_eq!(
        store.transact_story(
            StoryScope::Body,
            [TreeDocOp::InsertBookmark {
                paragraph_id: sec0_p,
                start: 0,
                end: 4,
                name: "BlockedMark".to_owned(),
            }],
            TransactionOptions::interactive(),
        ),
        Err(StoreRejection::DocumentProtected)
    );
    assert_eq!(
        store.apply_lifecycle_op(
            &LifecycleOp::CreateHeaderFooter {
                section_index: 0,
                kind: HeaderFooterKind::Header,
                hf_type: HeaderFooterType::Default,
            },
            TransactionOptions::interactive(),
        ),
        Err(StoreRejection::DocumentProtected)
    );

    // Unprotected section 1 (<w:formProt w:val="0"/>) allows table, link, and bookmark ops.
    store
        .transact_story(
            StoryScope::Body,
            [
                TreeDocOp::InsertBookmark {
                    paragraph_id: sec1_p,
                    start: 0,
                    end: 4,
                    name: "AllowedMark".to_owned(),
                },
                TreeDocOp::InsertHyperlink {
                    paragraph_id: sec1_p,
                    start: 0,
                    end: 4,
                    url: Some("https://allowed.example".to_owned()),
                    anchor: None,
                    tooltip: None,
                },
                TreeDocOp::InsertTable {
                    anchor_block_id: sec1_p,
                    insert_after: true,
                    rows: 2,
                    cols: 2,
                    column_widths_twips: None,
                    style_id: None,
                },
            ],
            TransactionOptions::interactive(),
        )
        .expect("unprotected forms section permits edits");

    // Unprotect document even while enforced, then verify section-level and settings-level SetNoteProperties.
    store
        .apply_lifecycle_op(
            &LifecycleOp::SetDocumentProtection {
                edit: DocumentProtectionEdit::None,
                enforced: false,
                formatting_restrictions: None,
            },
            TransactionOptions::interactive(),
        )
        .expect("unprotect");

    store
        .apply_lifecycle_op(
            &LifecycleOp::SetNoteProperties {
                note_kind: NoteKind::Footnote,
                section_index: Some(0),
                position: Some(NotePosition::BeneathText),
                number_format: Some(NoteNumberFormat::LowerLetter),
                start_at: Some(2),
                restart: Some(NoteRestartRule::EachPage),
            },
            TransactionOptions::interactive(),
        )
        .expect("set section footnotePr");
    store
        .apply_lifecycle_op(
            &LifecycleOp::SetNoteProperties {
                note_kind: NoteKind::Footnote,
                section_index: None,
                position: Some(NotePosition::PageBottom),
                number_format: Some(NoteNumberFormat::Decimal),
                start_at: Some(1),
                restart: Some(NoteRestartRule::Continuous),
            },
            TransactionOptions::interactive(),
        )
        .expect("set settings footnotePr");

    let sid = settings_part_id(store.package()).unwrap();
    assert!(
        store
            .package()
            .part(&sid)
            .unwrap()
            .root
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .any(|e| e.is_wml("footnotePr"))
    );

    let saved = store.snapshot().to_bytes().expect("save");
    let (reopened, warnings) =
        OoxmlPackage::from_bytes(&saved, &ResourceLimits::DEFAULT).expect("reopen");
    assert!(warnings.is_empty());
    assert_eq!(
        canonical_ooxml_fingerprint(store.package().main_part()),
        canonical_ooxml_fingerprint(reopened.main_part())
    );
    assert!(
        diff_semantic_digests(
            &semantic_digest(store.package()),
            &semantic_digest(&reopened)
        )
        .is_empty()
    );
}

#[test]
fn unlink_from_previous_preserves_non_contiguous_and_custom_rel_ids() {
    let ct = format!(
        r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Default Extension="png" ContentType="image/png"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/><Override PartName="/word/header1.xml" ContentType="{CONTENT_TYPE_HEADER}"/></Types>"#
    );
    let root_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/><Relationship Id="rId3" Type="{REL_TYPE_HEADER}" Target="header1.xml"/></Relationships>"#
    );
    let hdr_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId2" Type="{REL_TYPE_IMAGE}" Target="media/image1.png"/><Relationship Id="rIdImg1" Type="{REL_TYPE_HYPERLINK}" Target="https://custom-rid.example" TargetMode="External"/></Relationships>"#
    );
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style></w:styles>"#
    );
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let hdr1_xml = format!(
        r#"<w:hdr xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}" xmlns:v="{VML_NS}"><w:p><w:r><w:pict><v:shape id="LogoShape" style="width:10pt;height:10pt"><v:imagedata r:id="rId2"/></v:shape></w:pict></w:r><w:hyperlink r:id="rIdImg1"><w:r><w:t>Site</w:t></w:r></w:hyperlink></w:p></w:hdr>"#
    );
    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}"><w:body>
                <w:p><w:r><w:t>Sec0</w:t></w:r></w:p>
                <w:p><w:pPr><w:sectPr><w:headerReference w:type="default" r:id="rId3"/></w:sectPr></w:pPr></w:p>
                <w:p><w:r><w:t>Sec1</w:t></w:r></w:p>
                <w:sectPr/>
            </w:body></w:document>"#
    );
    let tiny_png: Vec<u8> = vec![
        0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, b'I', b'H', b'D',
        b'R',
    ];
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
        ("word/document.xml".to_owned(), doc_xml.as_bytes()),
        ("word/styles.xml".to_owned(), styles.as_bytes()),
        ("word/settings.xml".to_owned(), settings.as_bytes()),
        ("word/header1.xml".to_owned(), hdr1_xml.as_bytes()),
        ("word/media/image1.png".to_owned(), &tiny_png),
    ])
    .expect("zip");
    let (pkg, _) = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).expect("open");
    let mut store = TreePackageStore::new(pkg);

    store
        .apply_lifecycle_op(
            &LifecycleOp::UnlinkFromPrevious {
                section_index: 1,
                kind: HeaderFooterKind::Header,
                hf_type: HeaderFooterType::Default,
            },
            TransactionOptions::interactive(),
        )
        .expect("unlink header with non-contiguous/custom rIds");

    let hdr2_id = PartId::new("word/header2.xml").unwrap();
    let hdr2_rels = store.package().relationships().for_owner(Some(&hdr2_id));
    let rel_img = hdr2_rels
        .iter()
        .find(|r| r.id == "rId2")
        .expect("rId2 must be preserved");
    assert_eq!(rel_img.rel_type, REL_TYPE_IMAGE);
    assert_eq!(
        rel_img.resolved_target.as_ref().map(PartId::as_str),
        Some("word/media/image1.png")
    );

    let rel_link = hdr2_rels
        .iter()
        .find(|r| r.id == "rIdImg1")
        .expect("rIdImg1 must be preserved");
    assert_eq!(rel_link.rel_type, REL_TYPE_HYPERLINK);
    assert_eq!(rel_link.raw_target, "https://custom-rid.example");
    assert_eq!(rel_link.target_mode, TargetMode::External);

    // Verify a new hyperlink inserted in the unlinked header allocates a fresh non-colliding rId.
    let hdr2_scope = StoryScope::HeaderFooter {
        rel_id: store
            .package()
            .relationships()
            .for_owner(Some(store.package().main_part_id()))
            .iter()
            .find(|r| r.raw_target == "header2.xml")
            .unwrap()
            .id
            .clone(),
    };
    let hdr2_p0 = store
        .story_store(hdr2_scope.clone())
        .unwrap()
        .index()
        .paragraphs()[0];
    store
        .transact_story(
            hdr2_scope,
            [
                TreeDocOp::InsertText {
                    paragraph_id: hdr2_p0,
                    offset: 4,
                    text: " More".to_owned(),
                },
                TreeDocOp::InsertHyperlink {
                    paragraph_id: hdr2_p0,
                    start: 5,
                    end: 9,
                    url: Some("https://extra.example".to_owned()),
                    anchor: None,
                    tooltip: None,
                },
            ],
            TransactionOptions::interactive(),
        )
        .expect("add non-colliding hyperlink in unlinked header");

    let saved = store.snapshot().to_bytes().expect("save");
    let (reopened, warnings) =
        OoxmlPackage::from_bytes(&saved, &ResourceLimits::DEFAULT).expect("reopen");
    assert!(warnings.is_empty());
    assert_eq!(
        canonical_ooxml_fingerprint(store.package().main_part()),
        canonical_ooxml_fingerprint(reopened.main_part())
    );
    assert!(
        diff_semantic_digests(
            &semantic_digest(store.package()),
            &semantic_digest(&reopened)
        )
        .is_empty()
    );
}

#[test]
fn apply_theme_updates_theme1_xml_preserving_unknown_nodes_and_undoes() {
    let mut store = TreePackageStore::new(OoxmlPackage::new_blank());
    let colors = super::super::ThemeColorSchemeSpec {
        name: "Facet".to_owned(),
        dk1: "000000".to_owned(),
        lt1: "FFFFFF".to_owned(),
        dk2: "2C3C43".to_owned(),
        lt2: "ECECEC".to_owned(),
        accent1: "90C226".to_owned(),
        accent2: "54A021".to_owned(),
        accent3: "E6B91E".to_owned(),
        accent4: "E76618".to_owned(),
        accent5: "C42F1A".to_owned(),
        accent6: "918655".to_owned(),
        hlink: "99CA3C".to_owned(),
        fol_hlink: "B9D181".to_owned(),
    };
    let fonts = super::super::ThemeFontSchemeSpec {
        name: "Facet".to_owned(),
        major_latin: "Trebuchet MS".to_owned(),
        minor_latin: "Trebuchet MS".to_owned(),
        major_east_asia: None,
        minor_east_asia: None,
        major_cs: None,
        minor_cs: None,
    };
    store
        .apply_lifecycle_op(
            &LifecycleOp::ApplyTheme {
                name: Some("Facet".to_owned()),
                colors: Some(Box::new(colors)),
                fonts: Some(Box::new(fonts)),
            },
            TransactionOptions::interactive(),
        )
        .expect("apply theme on blank package");
    crate::package_edit::validate_package_invariants(store.package())
        .expect("package invariants valid after theme creation");
    let theme_id = PartId::new("word/theme/theme1.xml").unwrap();
    assert!(store.package().part(&theme_id).is_some());
    assert!(store.undo().is_some());
    assert!(store.package().part(&theme_id).is_none());
    assert!(store.redo().is_some());
    assert!(store.package().part(&theme_id).is_some());
}

#[test]
fn apply_theme_preserves_unknown_xml_nodes_and_rejects_invalid_inputs() {
    let theme_id = PartId::new("word/theme/theme1.xml").unwrap();
    let mut rich_store = build_rich_existing_theme_store();

    let ion_colors = super::super::ThemeColorSchemeSpec {
        name: "Ion".to_owned(),
        dk1: "000000".to_owned(),
        lt1: "FFFFFF".to_owned(),
        dk2: "3B3838".to_owned(),
        lt2: "E7E6E6".to_owned(),
        accent1: "b01513".to_owned(),
        accent2: "EA6312".to_owned(),
        accent3: "E6B729".to_owned(),
        accent4: "6AAC90".to_owned(),
        accent5: "54849A".to_owned(),
        accent6: "9E5E9B".to_owned(),
        hlink: "58C1BA".to_owned(),
        fol_hlink: "90A8B1".to_owned(),
    };
    rich_store
        .apply_lifecycle_op(
            &LifecycleOp::ApplyTheme {
                name: None,
                colors: Some(Box::new(ion_colors.clone())),
                fonts: None,
            },
            TransactionOptions::interactive(),
        )
        .expect("colors-only apply");
    let serialized_after_clr = String::from_utf8(
        crate::serialize_ooxml_part(rich_store.package().part(&theme_id).unwrap()).unwrap(),
    )
    .unwrap();
    assert!(serialized_after_clr.contains(r#"name="Existing""#));
    assert!(serialized_after_clr.contains(r#"val="B01513""#));
    assert!(serialized_after_clr.contains(r#"<a:fontScheme name="ExistingFont">"#));
    assert!(serialized_after_clr.contains(r#"<a:fmtScheme name="KeepFmt">"#));
    assert!(serialized_after_clr.contains(r#"<a:objectDefaults/>"#));
    assert!(serialized_after_clr.contains(r#"<a:extraClrSchemeLst>"#));
    assert!(serialized_after_clr.contains(r#"<a:extLst>"#));
    assert!(serialized_after_clr.contains(r#"script="Jpan""#));

    rich_store
        .apply_lifecycle_op(
            &LifecycleOp::ApplyTheme {
                name: None,
                colors: None,
                fonts: Some(Box::new(super::super::ThemeFontSchemeSpec {
                    name: "Organic".to_owned(),
                    major_latin: "Garamond".to_owned(),
                    minor_latin: "Garamond".to_owned(),
                    major_east_asia: None,
                    minor_east_asia: None,
                    major_cs: None,
                    minor_cs: None,
                })),
            },
            TransactionOptions::interactive(),
        )
        .expect("fonts-only apply");
    let serialized_after_font = String::from_utf8(
        crate::serialize_ooxml_part(rich_store.package().part(&theme_id).unwrap()).unwrap(),
    )
    .unwrap();
    assert!(serialized_after_font.contains(r#"<a:clrScheme name="Ion">"#));
    assert!(serialized_after_font.contains(r#"<a:fontScheme name="Organic">"#));
    assert!(serialized_after_font.contains(r#"typeface="Garamond""#));
    assert!(serialized_after_font.contains(r#"script="Jpan""#));
    assert!(serialized_after_font.contains(r#"<a:fmtScheme name="KeepFmt">"#));

    let saved = rich_store.snapshot().to_bytes().expect("save");
    let (reopened, warnings) =
        OoxmlPackage::from_bytes(&saved, &ResourceLimits::DEFAULT).expect("reopen");
    assert!(warnings.is_empty());
    crate::package_edit::validate_package_invariants(&reopened).expect("reopened valid");
    assert!(
        diff_semantic_digests(
            &semantic_digest(rich_store.package()),
            &semantic_digest(&reopened)
        )
        .is_empty()
    );

    assert!(matches!(
        rich_store.apply_lifecycle_op(
            &LifecycleOp::ApplyTheme {
                name: None,
                colors: None,
                fonts: None,
            },
            TransactionOptions::interactive(),
        ),
        Err(StoreRejection::InvalidArgs(_))
    ));
    let mut bad_colors = ion_colors;
    bad_colors.accent1 = "GGGGGG".to_owned();
    assert!(matches!(
        rich_store.apply_lifecycle_op(
            &LifecycleOp::ApplyTheme {
                name: None,
                colors: Some(Box::new(bad_colors)),
                fonts: None,
            },
            TransactionOptions::interactive(),
        ),
        Err(StoreRejection::InvalidArgs(_))
    ));
    assert!(matches!(
        rich_store.apply_lifecycle_op(
            &LifecycleOp::ApplyTheme {
                name: None,
                colors: None,
                fonts: Some(Box::new(super::super::ThemeFontSchemeSpec {
                    name: "Bad".to_owned(),
                    major_latin: " ".to_owned(),
                    minor_latin: "Calibri".to_owned(),
                    major_east_asia: None,
                    minor_east_asia: None,
                    major_cs: None,
                    minor_cs: None,
                })),
            },
            TransactionOptions::interactive(),
        ),
        Err(StoreRejection::InvalidArgs(_))
    ));
    rich_store
        .apply_lifecycle_op(
            &LifecycleOp::SetDocumentProtection {
                edit: crate::revision_view::DocumentProtectionEdit::ReadOnly,
                enforced: true,
                formatting_restrictions: None,
            },
            TransactionOptions::interactive(),
        )
        .unwrap();
    assert!(matches!(
        rich_store.apply_lifecycle_op(
            &LifecycleOp::ApplyTheme {
                name: Some("Blocked".to_owned()),
                colors: None,
                fonts: None,
            },
            TransactionOptions::interactive(),
        ),
        Err(StoreRejection::DocumentProtected)
    ));
}
