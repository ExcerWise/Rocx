use super::*;

// Review Focus #5:
#[test]
fn rejects_circular_style_based_on_chain() {
    let mut store = TreePackageStore::new(OoxmlPackage::new_blank());

    let mut style_a = StyleDefinition::new(StyleKind::Paragraph, "StyleA", "Style A");
    style_a.based_on = Some("Normal".to_owned());
    store
        .apply_style_op(StyleOp::CreateStyle(style_a))
        .expect("create StyleA");

    let mut style_b = StyleDefinition::new(StyleKind::Paragraph, "StyleB", "Style B");
    style_b.based_on = Some("StyleA".to_owned());
    store
        .apply_style_op(StyleOp::CreateStyle(style_b))
        .expect("create StyleB");

    let before_pkg = store.package().clone();
    let rev_before = store.revision();

    // Cycle A -> B -> A must fail atomically with CircularStyleBase.
    let err = store
        .apply_style_op(StyleOp::ModifyStyle {
            style_id: "StyleA".to_owned(),
            patch: StylePatch {
                based_on: Some(Some("StyleB".to_owned())),
                ..Default::default()
            },
        })
        .expect_err("circular basedOn A -> B -> A must fail");
    assert_eq!(err, StoreRejection::CircularStyleBase);
    assert_eq!(store.revision(), rev_before);
    assert_eq!(store.package(), &before_pkg);

    // Self-cycle A -> A must also fail atomically with CircularStyleBase.
    let self_err = store
        .apply_style_op(StyleOp::ModifyStyle {
            style_id: "StyleA".to_owned(),
            patch: StylePatch {
                based_on: Some(Some("StyleA".to_owned())),
                ..Default::default()
            },
        })
        .expect_err("self-cycle A -> A must fail");
    assert_eq!(self_err, StoreRejection::CircularStyleBase);
    assert_eq!(store.revision(), rev_before);
    assert_eq!(store.package(), &before_pkg);

    // Verify resolve_style_chain caps at 32 even on deep chains.
    for i in 0..40 {
        let mut s = StyleDefinition::new(
            StyleKind::Paragraph,
            format!("Deep{i}"),
            format!("Deep {i}"),
        );
        s.based_on = Some(if i == 0 {
            "Normal".to_owned()
        } else {
            format!("Deep{}", i - 1)
        });
        store
            .apply_style_op(StyleOp::CreateStyle(s))
            .expect("create deep style");
    }
    let chain = resolve_style_chain(store.package(), "Deep39");
    assert_eq!(chain.len(), 32);
    assert_eq!(chain[0].style_id, "Deep39");
    assert_eq!(chain[31].style_id, "Deep8");
}

#[test]
fn creates_modifies_renames_deletes_table_styles_and_preserves_unknown_children() {
    let mut store = TreePackageStore::new(build_rich_package());

    // 1) CreateStyle "CorpHeading" (Paragraph, basedOn Normal, quick_style=true, p_pr + r_pr).
    let mut heading = StyleDefinition::new(StyleKind::Paragraph, "CorpHeading", "Corp Heading");
    heading.based_on = Some("Normal".to_owned());
    heading.quick_style = true;
    heading.p_pr = vec![OoxmlProperty::flag("keepNext")];
    heading.r_pr = vec![
        OoxmlProperty::with_attrs("rFonts", [("ascii", "Georgia"), ("hAnsi", "Georgia")]),
        OoxmlProperty::val("sz", "32"),
    ];
    let create_change = store
        .apply_style_op(StyleOp::CreateStyle(heading))
        .expect("create CorpHeading");
    assert_eq!(create_change.impact, ImpactClass::Global);

    // Inject `<w:personal/>` into CorpHeading to verify preservation.
    store = TreePackageStore::new(inject_personal_into_style(store.package(), "CorpHeading"));

    // 2) ModifyStyle updates r_pr font/color while preserving <w:personal/> verbatim in CT_Style order.
    store
        .apply_style_op(StyleOp::ModifyStyle {
            style_id: "CorpHeading".to_owned(),
            patch: StylePatch {
                r_pr: Some(vec![
                    OoxmlProperty::with_attrs(
                        "rFonts",
                        [("ascii", "Calibri"), ("hAnsi", "Calibri")],
                    ),
                    OoxmlProperty::val("color", "1F4E79"),
                ]),
                ..Default::default()
            },
        })
        .expect("modify CorpHeading r_pr");

    let styles_id = PartId::new("word/styles.xml").unwrap();
    let styles_part = store.package().part(&styles_id).unwrap();
    let corp_elem = styles_part
        .root
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("style") && e.wml_attr("styleId") == Some("CorpHeading"))
        .expect("CorpHeading element");
    let child_names: Vec<&str> = corp_elem
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .map(|e| e.local_name.as_ref())
        .collect();
    let personal_idx = child_names
        .iter()
        .position(|&n| n == "personal")
        .expect("<w:personal/> must be preserved verbatim");
    let ppr_idx = child_names.iter().position(|&n| n == "pPr").unwrap();
    let rpr_idx = child_names.iter().position(|&n| n == "rPr").unwrap();
    assert!(personal_idx < ppr_idx && ppr_idx < rpr_idx);

    // 3) RenameStyle updates <w:name> and re-keys style_id across styles, body, hdr, ftr, notes, numbering.
    let mut child_para = StyleDefinition::new(StyleKind::Paragraph, "CorpSub", "Corp Sub");
    child_para.based_on = Some("CorpHeading".to_owned());
    child_para.next = Some("CorpHeading".to_owned());
    store
        .apply_style_op(StyleOp::CreateStyle(child_para))
        .expect("create CorpSub");

    store
        .apply_style_op(StyleOp::RenameStyle {
            style_id: "CorpHeading".to_owned(),
            new_name: "Enterprise Heading".to_owned(),
            new_style_id: Some("EnterpriseHeading".to_owned()),
        })
        .expect("rename CorpHeading -> EnterpriseHeading");

    assert!(get_style(store.package(), "CorpHeading").is_none());
    let renamed = get_style(store.package(), "EnterpriseHeading").expect("renamed style");
    assert_eq!(renamed.name, "Enterprise Heading");
    let sub = get_style(store.package(), "CorpSub").unwrap();
    assert_eq!(sub.based_on.as_deref(), Some("EnterpriseHeading"));
    assert_eq!(sub.next.as_deref(), Some("EnterpriseHeading"));
    assert_parts_rekeyed(store.package(), "CorpHeading", "EnterpriseHeading");

    // 4) DeleteStyle refuses Normal (BuiltInStyleProtected); deleting custom parent re-parents child to grandparent.
    let del_normal = store
        .apply_style_op(StyleOp::DeleteStyle {
            style_id: "Normal".to_owned(),
        })
        .expect_err("cannot delete Normal");
    assert_eq!(del_normal, StoreRejection::BuiltInStyleProtected);

    store
        .apply_style_op(StyleOp::DeleteStyle {
            style_id: "EnterpriseHeading".to_owned(),
        })
        .expect("delete custom parent EnterpriseHeading");
    assert!(get_style(store.package(), "EnterpriseHeading").is_none());
    let reparented = get_style(store.package(), "CorpSub").unwrap();
    assert_eq!(reparented.based_on.as_deref(), Some("Normal"));
    assert_eq!(reparented.next, None);

    // 5) ModifyTableStyle adds/updates conditional <w:tblStylePr w:type="firstRow"> shading/bold in schema order.
    store
        .apply_style_op(StyleOp::ModifyTableStyle {
            style_id: "CorpTable".to_owned(),
            patch: TableStylePatch {
                region: Some(TableStyleRegion::FirstRow),
                cell_fill_hex: Some(Some("4472C4".to_owned())),
                cell_vertical_align: Some(Some(TableCellVerticalAlignment::Center)),
                r_pr: Some(vec![OoxmlProperty::flag("b")]),
                tc_borders: Some(vec![TableBorderWrite::new(
                    TableBorderEdge::Bottom,
                    "single",
                )]),
                ..Default::default()
            },
        })
        .expect("modify CorpTable firstRow");

    let tbl_style = get_style(store.package(), "CorpTable").expect("CorpTable");
    assert_eq!(tbl_style.tbl_style_pr.len(), 1);
    let first_row = &tbl_style.tbl_style_pr[0];
    assert_eq!(first_row.region, TableStyleRegion::FirstRow);
    assert!(first_row.r_pr.iter().any(|p| p.local_name == "b"));
    assert!(first_row.tc_pr.iter().any(|p| {
        p.local_name == "shd" && p.attributes.get("fill").map(String::as_str) == Some("4472C4")
    }));
    assert_d9_roundtrip(store.package());

    // 6) Undo reverts every style op cleanly and redo reapplies cleanly.
    while store.can_undo() {
        assert!(store.undo().is_some());
    }
    assert!(get_style(store.package(), "CorpHeading").is_some());
    assert!(get_style(store.package(), "CorpSub").is_none());
    assert_d9_roundtrip(store.package());

    while store.can_redo() {
        assert!(store.redo().is_some());
    }
    assert!(get_style(store.package(), "EnterpriseHeading").is_none());
    assert_eq!(
        get_style(store.package(), "CorpSub")
            .unwrap()
            .based_on
            .as_deref(),
        Some("Normal")
    );
    assert_eq!(
        get_style(store.package(), "CorpTable")
            .unwrap()
            .tbl_style_pr
            .len(),
        1
    );
    assert_d9_roundtrip(store.package());
}

#[test]
fn imports_styles_from_template_with_transitive_dependencies_and_doc_defaults() {
    let mut tpl_store = TreePackageStore::new(OoxmlPackage::new_blank_template());

    let mut parent = StyleDefinition::new(StyleKind::Paragraph, "ParentStyle", "Parent Style");
    parent.based_on = Some("Normal".to_owned());
    parent.r_pr = vec![OoxmlProperty::val("color", "2E74B5")];
    tpl_store
        .apply_style_op(StyleOp::CreateStyle(parent))
        .expect("create ParentStyle");

    let mut linked_char = StyleDefinition::new(StyleKind::Character, "ChildChar", "Child Char");
    linked_char.r_pr = vec![OoxmlProperty::flag("i")];
    tpl_store
        .apply_style_op(StyleOp::CreateStyle(linked_char))
        .expect("create ChildChar");

    let mut next_style = StyleDefinition::new(StyleKind::Paragraph, "FollowStyle", "Follow Style");
    next_style.based_on = Some("Normal".to_owned());
    tpl_store
        .apply_style_op(StyleOp::CreateStyle(next_style))
        .expect("create FollowStyle");

    let mut child = StyleDefinition::new(StyleKind::Paragraph, "ChildStyle", "Child Style");
    child.based_on = Some("ParentStyle".to_owned());
    child.link = Some("ChildChar".to_owned());
    child.next = Some("FollowStyle".to_owned());
    child.r_pr = vec![OoxmlProperty::flag("b")];
    tpl_store
        .apply_style_op(StyleOp::CreateStyle(child))
        .expect("create ChildStyle");

    // Customize template docDefaults to sz=24 so we can verify include_doc_defaults.
    let mut template = tpl_store.package().clone();
    let styles_id = PartId::new("word/styles.xml").unwrap();
    let mut tpl_styles = template.part(&styles_id).unwrap().clone();
    let mut alloc = NodeIdAllocator::from_part(&tpl_styles);
    let builder = WmlBuilder::for_part(&tpl_styles);
    let sz = builder.generic_wml(
        alloc.alloc(),
        "sz",
        vec![builder.attr("val", "24")],
        Vec::new(),
    );
    let rpr = builder.elem(
        alloc.alloc(),
        NodeKind::RunProperties,
        "rPr",
        Vec::new(),
        vec![OoxmlNode::Element(sz)],
    );
    let rpr_default = builder.generic_wml(
        alloc.alloc(),
        "rPrDefault",
        Vec::new(),
        vec![OoxmlNode::Element(rpr)],
    );
    let doc_defaults = builder.generic_wml(
        alloc.alloc(),
        "docDefaults",
        Vec::new(),
        vec![OoxmlNode::Element(rpr_default)],
    );
    let next_children: Vec<OoxmlNode> = tpl_styles
        .root
        .children
        .iter()
        .map(|c| {
            if c.as_element().is_some_and(|e| e.is_wml("docDefaults")) {
                OoxmlNode::Element(doc_defaults.clone())
            } else {
                c.clone()
            }
        })
        .collect();
    tpl_styles.root = tpl_styles.root.with_children(next_children);
    ensure_part(&mut template, tpl_styles).unwrap();

    // Target has an existing custom style "KeepMe" and an existing "ParentStyle" with old color.
    let mut target_store = TreePackageStore::new(OoxmlPackage::new_blank());
    let mut keep_me = StyleDefinition::new(StyleKind::Paragraph, "KeepMe", "Keep Me");
    keep_me.based_on = Some("Normal".to_owned());
    target_store
        .apply_style_op(StyleOp::CreateStyle(keep_me))
        .expect("create KeepMe");
    let mut old_parent = StyleDefinition::new(StyleKind::Paragraph, "ParentStyle", "Old Parent");
    old_parent.r_pr = vec![OoxmlProperty::val("color", "000000")];
    target_store
        .apply_style_op(StyleOp::CreateStyle(old_parent))
        .expect("create OldParent");

    // Direct import_styles_from_template with overwrite_existing = false:
    let mut direct_pkg = target_store.package().clone();
    let report = import_styles_from_template(
        &mut direct_pkg,
        &template,
        Some(&["ChildStyle".to_owned()]),
        true,
        false,
    )
    .expect("direct import");
    assert!(report.imported_doc_defaults);
    assert!(report.imported_style_ids.contains(&"ChildStyle".to_owned()));
    assert!(report.imported_style_ids.contains(&"ChildChar".to_owned()));
    assert!(
        report
            .imported_style_ids
            .contains(&"FollowStyle".to_owned())
    );
    assert!(report.skipped_style_ids.contains(&"ParentStyle".to_owned()));
    assert_eq!(
        get_style(&direct_pkg, "ParentStyle").unwrap().name,
        "Old Parent"
    );
    assert!(get_style(&direct_pkg, "KeepMe").is_some());
    assert_d9_roundtrip(&direct_pkg);

    // TreePackageStore::apply_style_op with overwrite_existing = true + undo/redo:
    let change = target_store
        .apply_style_op(StyleOp::ImportStylesFromTemplate {
            source: template,
            style_ids: Some(vec!["ChildStyle".to_owned()]),
            include_doc_defaults: true,
            overwrite_existing: true,
        })
        .expect("store import overwrite");
    assert_eq!(change.impact, ImpactClass::Global);
    assert_eq!(
        get_style(target_store.package(), "ParentStyle")
            .unwrap()
            .name,
        "Parent Style"
    );
    assert!(get_style(target_store.package(), "KeepMe").is_some());
    assert!(get_style(target_store.package(), "ChildStyle").is_some());
    assert_d9_roundtrip(target_store.package());

    // Undo reverts import cleanly.
    assert!(target_store.undo().is_some());
    assert_eq!(
        get_style(target_store.package(), "ParentStyle")
            .unwrap()
            .name,
        "Old Parent"
    );
    assert!(get_style(target_store.package(), "ChildStyle").is_none());
    assert_d9_roundtrip(target_store.package());

    // Redo restores import cleanly.
    assert!(target_store.redo().is_some());
    assert_eq!(
        get_style(target_store.package(), "ParentStyle")
            .unwrap()
            .name,
        "Parent Style"
    );
    assert!(get_style(target_store.package(), "ChildStyle").is_some());
    assert_d9_roundtrip(target_store.package());
}

#[test]
fn creates_styles_part_when_missing_and_enforces_protection_and_tracking_guards() {
    // 1) Creating a style on a styles-less package provisions word/styles.xml, rels, and content types.
    let mut store = TreePackageStore::new(build_styles_less_package());
    assert!(list_styles(store.package()).is_empty());
    store
        .apply_style_op(StyleOp::CreateStyle(StyleDefinition::new(
            StyleKind::Paragraph,
            "CustomBody",
            "Custom Body",
        )))
        .expect("create style on styles-less package");
    let styles_id = PartId::new("word/styles.xml").unwrap();
    assert!(store.package().part(&styles_id).is_some());
    assert_eq!(
        store.package().content_types().resolve("word/styles.xml"),
        Some(CONTENT_TYPE_STYLES)
    );
    assert_d9_roundtrip(store.package());

    // 2) Undo removes the newly created styles.xml cleanly.
    assert!(store.undo().is_some());
    assert!(store.package().part(&styles_id).is_none());
    assert_d9_roundtrip(store.package());

    // 3) Protection & trackRevisions guard refusal.
    let mut protected_store = TreePackageStore::new(OoxmlPackage::new_blank());
    protected_store
        .apply_lifecycle_op(
            &crate::ops::LifecycleOp::SetDocumentProtection {
                edit: crate::revision_view::DocumentProtectionEdit::ReadOnly,
                enforced: true,
                formatting_restrictions: None,
            },
            TransactionOptions::interactive(),
        )
        .expect("set readOnly");
    let err = protected_store
        .apply_style_op(StyleOp::CreateStyle(StyleDefinition::new(
            StyleKind::Paragraph,
            "Blocked",
            "Blocked",
        )))
        .expect_err("readOnly must block style edit");
    assert_eq!(err, StoreRejection::DocumentProtected);

    // Tracked revisions active.
    let mut tracked_pkg = OoxmlPackage::new_blank();
    let tracked_elem = WmlBuilder::for_bindings(&[]).generic_wml(
        rocx_contracts::NodeId(1),
        "trackRevisions",
        Vec::new(),
        Vec::new(),
    );
    crate::package_edit::upsert_settings_element(
        &mut tracked_pkg,
        "trackRevisions",
        Some((*tracked_elem).clone()),
    )
    .unwrap();
    let mut tracked_store = TreePackageStore::new(tracked_pkg);
    let tracked_err = tracked_store
        .apply_style_op(StyleOp::CreateStyle(StyleDefinition::new(
            StyleKind::Paragraph,
            "BlockedTracked",
            "Blocked Tracked",
        )))
        .expect_err("trackRevisions must refuse style edit");
    assert_eq!(tracked_err, StoreRejection::TrackedChangesUnsupported);

    // Verify ModifyTableStyle refuses non-table styles cleanly.
    let mut store2 = TreePackageStore::new(OoxmlPackage::new_blank());
    let non_tbl_err = store2
        .apply_style_op(StyleOp::ModifyTableStyle {
            style_id: "Normal".to_owned(),
            patch: TableStylePatch::default(),
        })
        .expect_err("ModifyTableStyle on paragraph style must fail");
    assert!(matches!(non_tbl_err, StoreRejection::InvalidOperation(_)));

    let _ = (
        StoryScope::Body,
        TreeDocOp::DeleteBookmark {
            name: String::new(),
        },
    );
}

#[test]
fn imports_and_edits_styles_in_default_namespace_styles_xml_with_d9_and_undo_redo() {
    let ct = format!(
        r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}">
                <Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/>
                <Default Extension="xml" ContentType="application/xml"/>
                <Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/>
                <Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/>
            </Types>"#
    );
    let root_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/></Relationships>"#
    );
    let default_ns_doc = format!(
        r#"<document xmlns="{WML_NS}"><body xmlns:w="{WML_NS}"><p><pPr><pStyle w:val="TargetLocal"/></pPr><r><t>Default NS</t></r></p></body></document>"#
    );
    let empty_default_ns_styles = format!(r#"<styles xmlns="{WML_NS}"/>"#);
    let target_bytes_empty = write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), default_ns_doc.as_bytes()),
        (
            "word/styles.xml".to_owned(),
            empty_default_ns_styles.as_bytes(),
        ),
    ])
    .expect("zip empty default-ns target");
    let (empty_target_pkg, _) =
        OoxmlPackage::from_bytes(&target_bytes_empty, &ResourceLimits::DEFAULT)
            .expect("open empty target");

    let default_ns_styles = format!(
        r#"<styles xmlns="{WML_NS}">
                <style xmlns:w="{WML_NS}" w:type="paragraph" w:default="1" w:styleId="Normal"><name w:val="Normal"/></style>
                <style xmlns:w="{WML_NS}" w:type="paragraph" w:customStyle="1" w:styleId="TargetLocal"><name w:val="Target Local"/><pPr><jc w:val="left"/></pPr></style>
            </styles>"#
    );
    let target_bytes = write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), default_ns_doc.as_bytes()),
        ("word/styles.xml".to_owned(), default_ns_styles.as_bytes()),
    ])
    .expect("zip default-ns target");
    let (target_pkg, _) =
        OoxmlPackage::from_bytes(&target_bytes, &ResourceLimits::DEFAULT).expect("open target");

    let mut tpl_store = TreePackageStore::new(OoxmlPackage::new_blank_template());
    let mut tpl_style =
        StyleDefinition::new(StyleKind::Paragraph, "TemplateHeading", "Template Heading");
    tpl_style.based_on = Some("Normal".to_owned());
    tpl_style.r_pr = vec![OoxmlProperty::flag("b"), OoxmlProperty::val("sz", "28")];
    tpl_store
        .apply_style_op(StyleOp::CreateStyle(tpl_style))
        .expect("create TemplateHeading");

    // 1) Direct import_styles_from_template into empty default-ns <styles xmlns="..."/> (including docDefaults).
    let mut direct = empty_target_pkg;
    let report = import_styles_from_template(
        &mut direct,
        tpl_store.package(),
        Some(&["TemplateHeading".to_owned()]),
        true,
        false,
    )
    .expect("direct import into empty default-ns styles.xml must succeed");
    assert!(report.imported_doc_defaults);
    assert!(
        report
            .imported_style_ids
            .contains(&"TemplateHeading".to_owned())
    );
    assert!(get_style(&direct, "TemplateHeading").is_some());
    assert_d9_roundtrip(&direct);

    // 2) TreePackageStore import + Create/Modify/Rename/ModifyTableStyle/Delete + undo/redo.
    let mut store = TreePackageStore::new(target_pkg);
    store
        .apply_style_op(StyleOp::ImportStylesFromTemplate {
            source: tpl_store.package().clone(),
            style_ids: Some(vec!["TemplateHeading".to_owned()]),
            include_doc_defaults: true,
            overwrite_existing: false,
        })
        .expect("store import into default-ns styles.xml");
    assert!(get_style(store.package(), "TemplateHeading").is_some());

    store
        .apply_style_op(StyleOp::ModifyStyle {
            style_id: "TargetLocal".to_owned(),
            patch: StylePatch {
                r_pr: Some(vec![OoxmlProperty::val("color", "003366")]),
                ..Default::default()
            },
        })
        .expect("modify style in default-ns styles.xml");

    store
        .apply_style_op(StyleOp::RenameStyle {
            style_id: "TargetLocal".to_owned(),
            new_name: "Target Renamed".to_owned(),
            new_style_id: Some("TargetRenamed".to_owned()),
        })
        .expect("rename style in default-ns package");

    let tbl_def = StyleDefinition::new(StyleKind::Table, "DefaultNsTable", "Default NS Table");
    store
        .apply_style_op(StyleOp::CreateStyle(tbl_def))
        .expect("create table style in default-ns styles.xml");
    store
        .apply_style_op(StyleOp::ModifyTableStyle {
            style_id: "DefaultNsTable".to_owned(),
            patch: TableStylePatch {
                region: Some(TableStyleRegion::FirstRow),
                cell_fill_hex: Some(Some("D9E1F2".to_owned())),
                r_pr: Some(vec![OoxmlProperty::flag("b")]),
                ..Default::default()
            },
        })
        .expect("modify table style in default-ns styles.xml");
    assert_d9_roundtrip(store.package());

    while store.can_undo() {
        assert!(store.undo().is_some());
    }
    assert!(get_style(store.package(), "TemplateHeading").is_none());
    assert!(get_style(store.package(), "TargetLocal").is_some());
    assert_d9_roundtrip(store.package());

    while store.can_redo() {
        assert!(store.redo().is_some());
    }
    assert!(get_style(store.package(), "TemplateHeading").is_some());
    assert!(get_style(store.package(), "TargetRenamed").is_some());
    assert_eq!(
        get_style(store.package(), "DefaultNsTable")
            .unwrap()
            .tbl_style_pr
            .len(),
        1
    );
    assert_d9_roundtrip(store.package());
}

#[test]
fn imports_25000_node_acyclic_based_on_chain_without_stack_overflow() {
    use std::fmt::Write as _;

    const CHAIN_LEN: usize = 25_000;
    let mut styles_xml = String::with_capacity(CHAIN_LEN * 110 + 256);
    let _ = write!(styles_xml, r#"<w:styles xmlns:w="{WML_NS}">"#);
    // Emit leaf-first (Style24999 -> ... -> Style0) so DFS hits the full 25,000 chain depth.
    for idx in (0..CHAIN_LEN).rev() {
        if idx == 0 {
            let _ = write!(
                styles_xml,
                r#"<w:style w:type="paragraph" w:customStyle="1" w:styleId="Style0"><w:name w:val="Style0"/></w:style>"#
            );
        } else {
            let _ = write!(
                styles_xml,
                r#"<w:style w:type="paragraph" w:customStyle="1" w:styleId="Style{idx}"><w:name w:val="Style{idx}"/><w:basedOn w:val="Style{}"/></w:style>"#,
                idx - 1
            );
        }
    }
    styles_xml.push_str("</w:styles>");

    let ct = format!(
        r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/></Types>"#,
        crate::opc::CONTENT_TYPE_TEMPLATE_MAIN
    );
    let root_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/></Relationships>"#
    );
    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p><w:r><w:t>Template</w:t></w:r></w:p></w:body></w:document>"#
    );
    let bytes = write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), doc_xml.as_bytes()),
        ("word/styles.xml".to_owned(), styles_xml.as_bytes()),
    ])
    .expect("zip 25k styles template");
    let (template, warnings) =
        OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).expect("open 25k template");
    assert!(warnings.is_empty(), "unexpected warnings: {warnings:?}");

    let mut target_selected = OoxmlPackage::new_blank();
    let selected_report = import_styles_from_template(
        &mut target_selected,
        &template,
        Some(&["Style24999".to_owned()]),
        false,
        false,
    )
    .expect("import 25k-deep basedOn chain by leaf id");
    assert_eq!(selected_report.imported_style_ids.len(), CHAIN_LEN);
    assert_eq!(selected_report.imported_style_ids[0], "Style0");
    assert_eq!(
        selected_report.imported_style_ids[CHAIN_LEN - 1],
        "Style24999"
    );
    assert_eq!(
        get_style(&target_selected, "Style24999")
            .expect("Style24999 imported")
            .based_on
            .as_deref(),
        Some("Style24998")
    );

    let mut target_all = OoxmlPackage::new_blank();
    let all_report = import_styles_from_template(&mut target_all, &template, None, false, true)
        .expect("import all 25k styles");
    assert_eq!(all_report.imported_style_ids.len(), CHAIN_LEN);
    assert_eq!(all_report.imported_style_ids[0], "Style0");
    assert_eq!(all_report.imported_style_ids[CHAIN_LEN - 1], "Style24999");

    // Also exercise attached-template update path + D9 round-trip over the 25k chain.
    let temp_dir = std::env::temp_dir().join(format!(
        "docx_store_25k_styles_{}_{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    std::fs::create_dir_all(&temp_dir).expect("create temp template dir");
    let dotx_path = temp_dir.join("deep.dotx");
    std::fs::write(&dotx_path, &bytes).expect("write temp dotx");

    let mut doc_pkg = OoxmlPackage::new_blank();
    let settings_id = crate::package_edit::ensure_settings_part(&mut doc_pkg).unwrap();
    let uri_target = {
        let s = dotx_path.to_string_lossy().replace('\\', "/");
        if s.starts_with('/') {
            format!("file://{s}")
        } else {
            format!("file:///{s}")
        }
    };
    let rel_id = crate::package_edit::add_relationship(
        &mut doc_pkg,
        Some(&settings_id),
        crate::opc::REL_TYPE_ATTACHED_TEMPLATE,
        &uri_target,
        crate::opc::TargetMode::External,
    )
    .unwrap();
    let mut alloc = NodeIdAllocator::new();
    let attached_elem = crate::tree::OoxmlElement {
        id: alloc.alloc(),
        kind: NodeKind::Generic,
        prefix_tag: crate::namespaces::PrefixTag::W,
        namespace: crate::namespaces::XmlNamespace::Wml,
        local_name: std::sync::Arc::from("attachedTemplate"),
        meta: crate::tree::ElementMeta::from_parts(None, std::sync::Arc::from([])),
        attributes: Box::new([crate::tree::OoxmlAttribute::new(
            crate::namespaces::XmlNamespace::Rels,
            "id",
            Some(std::sync::Arc::from("r")),
            rel_id,
        )]),
        children: Box::new([]),
    };
    crate::package_edit::upsert_settings_element(
        &mut doc_pkg,
        "attachedTemplate",
        Some(attached_elem),
    )
    .unwrap();
    let update_elem = crate::tree::OoxmlElement {
        id: alloc.alloc(),
        kind: NodeKind::Generic,
        prefix_tag: crate::namespaces::PrefixTag::W,
        namespace: crate::namespaces::XmlNamespace::Wml,
        local_name: std::sync::Arc::from("updateStylesOnOpen"),
        meta: None,
        attributes: Box::new([]),
        children: Box::new([]),
    };
    crate::package_edit::upsert_settings_element(
        &mut doc_pkg,
        "updateStylesOnOpen",
        Some(update_elem),
    )
    .unwrap();

    let outcome = crate::templates::apply_attached_template_on_open(
        &mut doc_pkg,
        &temp_dir,
        &ResourceLimits::DEFAULT,
        false,
    )
    .expect("apply_attached_template_on_open 25k styles");
    let _ = std::fs::remove_dir_all(&temp_dir);

    assert!(matches!(
        outcome,
        crate::templates::TemplateUpdateOutcome::UpdatedFromTemplate { ref report, .. }
            if report.imported_style_ids.len() == CHAIN_LEN
    ));
    assert_d9_roundtrip(&doc_pkg);
}

#[test]
fn paragraph_style_redact_flag_roundtrips_and_validates() {
    let mut store = TreePackageStore::new(OoxmlPackage::new_blank());

    // Untouched blank package must not declare xmlns:rocx on styles.xml.
    let styles_part_id =
        crate::package_edit::styles_part_id(store.package()).expect("blank styles part");
    let raw_styles = crate::serialize::serialize_ooxml_element(
        &store
            .package()
            .parts
            .get(&styles_part_id)
            .expect("styles")
            .root,
    )
    .expect("serialize untouched styles");
    assert!(
        !raw_styles.contains(crate::namespaces::ROCX_EXT_NS),
        "untouched styles.xml must not emit ROCX_EXT_NS: {raw_styles}"
    );

    // Non-paragraph styles must reject redact flag on create.
    let mut bad_char = StyleDefinition::new(StyleKind::Character, "BadChar", "Bad Char");
    bad_char.redact = Some(true);
    assert!(
        store
            .apply_style_op(StyleOp::CreateStyle(bad_char))
            .is_err(),
        "character style must reject redact flag"
    );

    let mut bad_tbl = StyleDefinition::new(StyleKind::Table, "BadTbl", "Bad Table");
    bad_tbl.redact = Some(true);
    assert!(
        store.apply_style_op(StyleOp::CreateStyle(bad_tbl)).is_err(),
        "table style must reject redact flag"
    );

    // Create paragraph style with redact: Some(true) and verify DOCX round-trip.
    let mut secret = StyleDefinition::new(StyleKind::Paragraph, "SecretPara", "Secret Paragraph");
    secret.based_on = Some("Normal".to_owned());
    secret.redact = Some(true);
    store
        .apply_style_op(StyleOp::CreateStyle(secret))
        .expect("create SecretPara with redact");

    let styles_xml = crate::serialize::serialize_ooxml_element(
        &store
            .package()
            .parts
            .get(&styles_part_id)
            .expect("styles")
            .root,
    )
    .expect("serialize styles with rocx:redact");
    assert!(styles_xml.contains(crate::namespaces::ROCX_EXT_NS));
    assert!(styles_xml.contains("mc:Ignorable="));
    assert!(styles_xml.contains("rocx"));

    // Modifying another p_pr property with redact: None must preserve <rocx:redact/>.
    store
        .apply_style_op(StyleOp::ModifyStyle {
            style_id: "SecretPara".to_owned(),
            patch: StylePatch {
                p_pr: Some(vec![crate::ops::OoxmlProperty::flag("keepNext")]),
                ..Default::default()
            },
        })
        .expect("modify p_pr without touching redact");
    assert_eq!(
        get_style(store.package(), "SecretPara")
            .expect("SecretPara after p_pr edit")
            .redact,
        Some(true)
    );

    let saved = store.package().to_bytes().expect("save docx");
    let (reopened, warnings) =
        OoxmlPackage::from_bytes(&saved, &ResourceLimits::DEFAULT).expect("reopen docx");
    assert!(warnings.is_empty(), "unexpected warnings: {warnings:?}");
    assert_eq!(
        get_style(&reopened, "SecretPara")
            .expect("SecretPara after roundtrip")
            .redact,
        Some(true)
    );

    // Reject setting redact on existing non-paragraph style.
    let char_style = StyleDefinition::new(StyleKind::Character, "PlainChar", "Plain Char");
    store
        .apply_style_op(StyleOp::CreateStyle(char_style))
        .expect("create PlainChar");
    assert!(
        store
            .apply_style_op(StyleOp::ModifyStyle {
                style_id: "PlainChar".to_owned(),
                patch: StylePatch {
                    redact: Some(Some(true)),
                    ..Default::default()
                },
            })
            .is_err(),
        "modifying character style with redact must fail"
    );

    // Modify to explicit false override and verify round-trip.
    store
        .apply_style_op(StyleOp::ModifyStyle {
            style_id: "SecretPara".to_owned(),
            patch: StylePatch {
                redact: Some(Some(false)),
                ..Default::default()
            },
        })
        .expect("set redact=false");
    let saved_false = store.package().to_bytes().expect("save docx false");
    let (reopened_false, _) =
        OoxmlPackage::from_bytes(&saved_false, &ResourceLimits::DEFAULT).expect("reopen false");
    assert_eq!(
        get_style(&reopened_false, "SecretPara")
            .expect("SecretPara false")
            .redact,
        Some(false)
    );

    // Template import preserves xmlns:rocx, xmlns:mc, and mc:Ignorable.
    let mut target = OoxmlPackage::new_blank();
    let report = import_styles_from_template(
        &mut target,
        &reopened,
        Some(&["SecretPara".to_owned()]),
        false,
        false,
    )
    .expect("import SecretPara from template");
    assert!(
        report
            .imported_style_ids
            .iter()
            .any(|id| id == "SecretPara")
    );
    assert_eq!(
        get_style(&target, "SecretPara")
            .expect("imported SecretPara")
            .redact,
        Some(true)
    );
    let target_styles_id = crate::package_edit::styles_part_id(&target).expect("target styles");
    let target_styles_xml = crate::serialize::serialize_ooxml_element(
        &target
            .parts
            .get(&target_styles_id)
            .expect("target styles")
            .root,
    )
    .expect("serialize target styles");
    assert!(target_styles_xml.contains(crate::namespaces::ROCX_EXT_NS));
    assert!(target_styles_xml.contains("mc:Ignorable"));

    // Modify to Some(None) removes the explicit flag.
    store
        .apply_style_op(StyleOp::ModifyStyle {
            style_id: "SecretPara".to_owned(),
            patch: StylePatch {
                redact: Some(None),
                ..Default::default()
            },
        })
        .expect("clear redact");
    assert_eq!(
        get_style(store.package(), "SecretPara")
            .expect("SecretPara cleared")
            .redact,
        None
    );
    assert_d9_roundtrip(store.package());
}
