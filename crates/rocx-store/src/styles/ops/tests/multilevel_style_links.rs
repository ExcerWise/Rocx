use super::*;

#[test]
fn multilevel_style_links_update_existing_and_reject_kind_mismatch() {
    let mut pkg = build_rich_package();
    let mut heading = StyleDefinition::new(StyleKind::Paragraph, "CorpHeading", "Corp Heading");
    heading.based_on = Some("Normal".to_owned());
    super::super::apply_style_op(&mut pkg, StyleOp::CreateStyle(heading))
        .expect("create CorpHeading");

    // 1. Update existing paragraph style `CorpHeading` -> preserves style props while linking (numId, ilvl).
    super::super::upsert_paragraph_style_num_links(&mut pkg, &[("CorpHeading".to_owned(), 2)], "9")
        .expect("update existing paragraph style link");
    assert_eq!(
        super::super::resolve_style_num_pr(&pkg, "CorpHeading"),
        Some(("9".to_owned(), 2))
    );

    // 2. Create and then update existing <w:style w:type="numbering">.
    super::super::upsert_numbering_style_link(&mut pkg, "MyNumStyle", "First Name", "1")
        .expect("create numbering style");
    super::super::upsert_numbering_style_link(&mut pkg, "MyNumStyle", "Updated Name", "9")
        .expect("update existing numbering style");
    let updated = get_style(&pkg, "MyNumStyle").expect("MyNumStyle exists");
    assert_eq!(updated.kind, StyleKind::Numbering);
    assert_eq!(updated.name, "Updated Name");
    assert_eq!(
        super::super::resolve_style_num_pr(&pkg, "MyNumStyle"),
        Some(("9".to_owned(), 0))
    );

    // 3. Kind mismatch: attempting numbering style link on existing paragraph style rejects.
    assert!(matches!(
        super::super::upsert_numbering_style_link(&mut pkg, "CorpHeading", "Bad", "9"),
        Err(StoreRejection::InvalidArgs(_))
    ));

    // 4. Kind mismatch: attempting paragraph style link on existing numbering style rejects.
    assert!(matches!(
        super::super::upsert_paragraph_style_num_links(
            &mut pkg,
            &[("MyNumStyle".to_owned(), 0)],
            "9"
        ),
        Err(StoreRejection::InvalidArgs(_))
    ));
}

#[test]
fn style_tabs_num_pr_frame_pr_and_shortcut_round_trip() {
    let mut pkg = build_rich_package();
    let mut style = StyleDefinition::new(StyleKind::Paragraph, "CustomList", "Custom List");
    style.based_on = Some("Normal".to_owned());
    style.p_tabs = vec![
        crate::ops::TabStopWrite {
            position_twips: 720,
            alignment: crate::ops::TabAlignment::Left,
            leader: crate::ops::TabLeader::Dot,
        },
        crate::ops::TabStopWrite {
            position_twips: 8640,
            alignment: crate::ops::TabAlignment::Right,
            leader: crate::ops::TabLeader::None,
        },
    ];
    style.p_num_pr = Some(crate::styles::StyleNumPr {
        ilvl: 1,
        num_id: "0".to_owned(),
    });
    style.p_pr.push(crate::ops::OoxmlProperty::with_attrs(
        "framePr",
        [
            ("w", "2880"),
            ("h", "1440"),
            ("hRule", "atLeast"),
            ("wrap", "around"),
            ("hAnchor", "text"),
            ("vAnchor", "text"),
        ],
    ));

    super::super::apply_style_op(&mut pkg, StyleOp::CreateStyle(style)).expect("create CustomList");
    let loaded = get_style(&pkg, "CustomList").expect("CustomList exists");
    assert_eq!(loaded.p_tabs.len(), 2);
    assert_eq!(
        loaded.p_num_pr,
        Some(crate::styles::StyleNumPr {
            ilvl: 1,
            num_id: "0".to_owned(),
        })
    );
    assert!(loaded.p_pr.iter().any(|p| p.local_name == "framePr"));

    let invalid_frame = crate::ops::OoxmlProperty::with_attrs("framePr", [("wrap", "bogusWrap")]);
    assert!(super::super::validate_frame_pr_property(&invalid_frame).is_err());

    let kcm_primary = 0x024C;
    super::super::apply_style_op(
        &mut pkg,
        StyleOp::SetStyleShortcut {
            style_id: "CustomList".to_owned(),
            kcm_primary: Some(kcm_primary),
        },
    )
    .expect("set style shortcut");
    let shortcuts = crate::customizations::read_style_shortcuts(&pkg);
    assert!(
        shortcuts
            .iter()
            .any(|s| s.style_id == "CustomList" && s.kcm_primary == kcm_primary)
    );

    super::super::apply_style_op(
        &mut pkg,
        StyleOp::RenameStyle {
            style_id: "CustomList".to_owned(),
            new_name: "Renamed List".to_owned(),
            new_style_id: Some("RenamedList".to_owned()),
        },
    )
    .expect("rename style migrates shortcut");
    let after_rename = crate::customizations::read_style_shortcuts(&pkg);
    assert!(!after_rename.iter().any(|s| s.style_id == "CustomList"));
    assert!(
        after_rename
            .iter()
            .any(|s| s.style_id == "RenamedList" && s.kcm_primary == kcm_primary)
    );

    super::super::apply_style_op(
        &mut pkg,
        StyleOp::DeleteStyle {
            style_id: "RenamedList".to_owned(),
        },
    )
    .expect("delete style removes shortcut");
    assert!(
        !crate::customizations::read_style_shortcuts(&pkg)
            .iter()
            .any(|s| s.style_id == "RenamedList")
    );
}

#[test]
fn set_doc_defaults_language_updates_rpr_default() {
    let mut pkg = build_rich_package();
    super::super::apply_style_op(
        &mut pkg,
        StyleOp::SetDocDefaultsLanguage {
            lang: Some(Some("de-DE".to_owned())),
            east_asia: None,
            bidi: Some(Some("ar-SA".to_owned())),
        },
    )
    .expect("set docDefaults lang");
    let styles_part = pkg
        .part(&PartId::new("word/styles.xml").expect("styles PartId"))
        .expect("styles part exists");
    let doc_defaults = styles_part
        .root
        .children
        .iter()
        .filter_map(|n| n.as_element())
        .find(|e| e.is_wml("docDefaults"))
        .expect("docDefaults exists");
    let rpr_default = doc_defaults
        .children
        .iter()
        .filter_map(|n| n.as_element())
        .find(|e| e.is_wml("rPrDefault"))
        .expect("rPrDefault exists");
    let rpr = rpr_default
        .children
        .iter()
        .filter_map(|n| n.as_element())
        .find(|e| e.is_wml("rPr"))
        .expect("rPr exists");
    let lang = rpr
        .children
        .iter()
        .filter_map(|n| n.as_element())
        .find(|e| e.is_wml("lang"))
        .expect("w:lang in docDefaults");
    assert_eq!(lang.wml_attr("val"), Some("de-DE"));
    assert_eq!(lang.wml_attr("bidi"), Some("ar-SA"));
    assert_d9_roundtrip(&pkg);
}

#[test]
fn latent_styles_read_write_upsert_remove_and_round_trip() {
    let mut pkg = OoxmlPackage::new_blank();
    assert!(read_latent_styles(&pkg).is_none());

    let spec = LatentStylesSpec {
        def_locked_state: Some(false),
        def_ui_priority: Some(99),
        def_semi_hidden: Some(false),
        def_unhide_when_used: Some(false),
        def_q_format: Some(false),
        count: Some(376),
        exceptions: vec![
            LatentStyleException {
                name: "Normal".to_owned(),
                locked: Some(false),
                ui_priority: Some(0),
                semi_hidden: Some(false),
                unhide_when_used: Some(false),
                q_format: Some(true),
            },
            LatentStyleException {
                name: "heading 1".to_owned(),
                locked: Some(false),
                ui_priority: Some(9),
                semi_hidden: Some(false),
                unhide_when_used: Some(false),
                q_format: Some(true),
            },
        ],
    };
    write_latent_styles(&mut pkg, &spec).expect("write latentStyles");
    assert_eq!(read_latent_styles(&pkg), Some(spec.clone()));

    upsert_latent_style_exception(
        &mut pkg,
        LatentStyleException {
            name: "Subtitle".to_owned(),
            locked: None,
            ui_priority: Some(11),
            semi_hidden: Some(false),
            unhide_when_used: Some(false),
            q_format: Some(true),
        },
    )
    .expect("upsert Subtitle");
    assert_eq!(
        read_latent_styles(&pkg).expect("latent").exceptions.len(),
        3
    );
    assert!(remove_latent_style_exception(&mut pkg, "Subtitle").expect("remove"));
    assert!(!remove_latent_style_exception(&mut pkg, "Missing").expect("missing"));
    assert_eq!(read_latent_styles(&pkg), Some(spec));

    // Verify schema order inside word/styles.xml: docDefaults -> latentStyles -> style
    let sp = styles_part(&pkg).expect("styles part");
    let names: Vec<&str> = sp
        .root
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .map(|e| e.local_name.as_ref())
        .collect();
    let ls_pos = names.iter().position(|&n| n == "latentStyles").unwrap();
    if let Some(style_pos) = names.iter().position(|&n| n == "style") {
        assert!(ls_pos < style_pos);
    }
    assert_d9_roundtrip(&pkg);
}
