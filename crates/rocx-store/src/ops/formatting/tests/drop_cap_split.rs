use super::*;

#[test]
fn drop_cap_split_update_and_remove_roundtrip_word_frame_pr_atomically() {
    use crate::{
        TreeDocumentStore, project_final_paragraph_text, read_drop_cap_spec,
        validate_package_invariants,
    };
    use rocx_contracts::{DropCapMode, DropCapSpec};

    let xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:document xmlns:w="{WML_NS}">
  <w:body>
    <w:p><w:r><w:t>Lorem ipsum dolor</w:t></w:r></w:p>
    <w:p><w:r><w:t>e&#x0301;clair</w:t></w:r></w:p>
    <w:p><w:r><w:t>&#x1F469;&#x200D;&#x1F52C;Science</w:t></w:r></w:p>
    <w:p/>
    <w:tbl>
      <w:tblGrid><w:gridCol w:w="2400"/></w:tblGrid>
      <w:tr><w:tc><w:p/></w:tc></w:tr>
    </w:tbl>
  </w:body>
</w:document>"#
    );
    let mut store = TreeDocumentStore::new(make_pkg(&xml));
    let orig_paras = store.index().paragraphs().to_vec();
    let p_plain = orig_paras[0];
    let p_accent = orig_paras[1];
    let p_emoji = orig_paras[2];
    let p_empty = orig_paras[3];
    let p_cell_empty = orig_paras[4];

    // 1. Apply Dropped drop cap onto plain paragraph.
    let spec_drop = DropCapSpec {
        mode: DropCapMode::Dropped,
        lines: 3,
        distance_twips: 144,
        char_count: 1,
        font_family: Some("Georgia".to_owned()),
    };
    let change = store
        .transact([TreeDocOp::SetDropCap {
            paragraph_id: p_plain,
            spec: spec_drop.clone(),
        }])
        .expect("apply drop cap on plain paragraph");
    assert_eq!(change.created_nodes.len(), 1);
    validate_package_invariants(store.package()).expect("valid package after apply");

    let frame_id = change.created_nodes[0];
    let paras_after = store.index().paragraphs().to_vec();
    assert_eq!(paras_after[0], frame_id);
    assert_eq!(paras_after[1], p_plain);

    let frame_el =
        find_element_in_part(store.package().main_part(), frame_id).expect("frame element");
    let body_el = find_element_in_part(store.package().main_part(), p_plain).expect("body element");
    assert_eq!(project_final_paragraph_text(frame_el), "L");
    assert_eq!(project_final_paragraph_text(body_el), "orem ipsum dolor");
    assert_eq!(read_drop_cap_spec(frame_el), Some(spec_drop.clone()));

    let xml_after =
        String::from_utf8(crate::serialize_ooxml_part(store.package().main_part()).unwrap())
            .unwrap();
    assert!(
        xml_after.contains(r#"w:dropCap="drop""#)
            && xml_after.contains(r#"w:lines="3""#)
            && xml_after.contains(r#"w:hSpace="144""#)
            && xml_after.contains(r#"w:wrap="around""#)
            && xml_after.contains(r#"w:vAnchor="text""#)
            && xml_after.contains(r#"w:hAnchor="text""#),
        "expected ECMA-376 framePr dropCap XML, got: {xml_after}"
    );

    // 2. Update char_count & mode on existing drop cap (targeting either frame or body).
    let spec_margin = DropCapSpec {
        mode: DropCapMode::InMargin,
        lines: 4,
        distance_twips: 72,
        char_count: 3,
        font_family: None,
    };
    store
        .transact([TreeDocOp::SetDropCap {
            paragraph_id: p_plain,
            spec: spec_margin.clone(),
        }])
        .expect("update drop cap to InMargin 3 chars");
    validate_package_invariants(store.package()).expect("valid package after update");

    let frame_updated =
        find_element_in_part(store.package().main_part(), frame_id).expect("updated frame");
    let body_updated =
        find_element_in_part(store.package().main_part(), p_plain).expect("updated body");
    assert_eq!(project_final_paragraph_text(frame_updated), "Lor");
    assert_eq!(project_final_paragraph_text(body_updated), "em ipsum dolor");
    assert_eq!(read_drop_cap_spec(frame_updated), Some(spec_margin.clone()));

    // 3. Remove drop cap atomically (merges runs back and deletes frame paragraph).
    let remove_change = store
        .transact([TreeDocOp::SetDropCap {
            paragraph_id: frame_id,
            spec: DropCapSpec::default(),
        }])
        .expect("remove drop cap");
    assert_eq!(remove_change.deleted_nodes, vec![frame_id]);
    validate_package_invariants(store.package()).expect("valid package after remove");
    assert_eq!(store.index().paragraphs().len(), orig_paras.len());
    let restored =
        find_element_in_part(store.package().main_part(), p_plain).expect("restored body");
    assert_eq!(project_final_paragraph_text(restored), "Lorem ipsum dolor");

    // Undo remove restores the 3-char InMargin drop cap; undo update restores 1-char Dropped;
    // undo apply restores original; redo re-applies cleanly.
    assert!(store.undo().is_some());
    assert_eq!(
        project_final_paragraph_text(
            find_element_in_part(store.package().main_part(), frame_id).unwrap()
        ),
        "Lor"
    );
    assert!(store.redo().is_some());
    assert_eq!(
        project_final_paragraph_text(
            find_element_in_part(store.package().main_part(), p_plain).unwrap()
        ),
        "Lorem ipsum dolor"
    );

    // 4. Multi-codepoint accented letter and ZWJ emoji grapheme cluster splitting.
    let ch_acc = store
        .transact([TreeDocOp::SetDropCap {
            paragraph_id: p_accent,
            spec: DropCapSpec {
                mode: DropCapMode::Dropped,
                lines: 2,
                distance_twips: 0,
                char_count: 1,
                font_family: None,
            },
        }])
        .expect("accented grapheme drop cap");
    let f_acc = find_element_in_part(store.package().main_part(), ch_acc.created_nodes[0]).unwrap();
    let b_acc = find_element_in_part(store.package().main_part(), p_accent).unwrap();
    assert_eq!(project_final_paragraph_text(f_acc), "e\u{0301}");
    assert_eq!(project_final_paragraph_text(b_acc), "clair");

    let ch_em = store
        .transact([TreeDocOp::SetDropCap {
            paragraph_id: p_emoji,
            spec: DropCapSpec {
                mode: DropCapMode::Dropped,
                lines: 2,
                distance_twips: 0,
                char_count: 1,
                font_family: None,
            },
        }])
        .expect("emoji grapheme drop cap");
    let f_em = find_element_in_part(store.package().main_part(), ch_em.created_nodes[0]).unwrap();
    let b_em = find_element_in_part(store.package().main_part(), p_emoji).unwrap();
    assert_eq!(
        project_final_paragraph_text(f_em),
        "\u{1F469}\u{200D}\u{1F52C}"
    );
    assert_eq!(project_final_paragraph_text(b_em), "Science");

    // 5. Reject empty body paragraph and empty table-cell paragraph cleanly.
    assert!(
        store
            .transact([TreeDocOp::SetDropCap {
                paragraph_id: p_empty,
                spec: spec_drop.clone(),
            }])
            .is_err()
    );
    assert!(
        store
            .transact([TreeDocOp::SetDropCap {
                paragraph_id: p_cell_empty,
                spec: spec_drop,
            }])
            .is_err()
    );
    validate_package_invariants(store.package()).expect("final package valid");
}

#[test]
fn drop_cap_rejects_locked_sdt_revisions_and_handles_standalone() {
    use crate::{
        TreeDocumentStore, project_final_paragraph_text, read_drop_cap_spec,
        validate_package_invariants,
    };
    use rocx_contracts::{DropCapMode, DropCapSpec};

    let xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:document xmlns:w="{WML_NS}">
  <w:body>
    <w:p><w:r><w:t>Hello</w:t></w:r></w:p>
    <w:sdt><w:sdtPr><w:lock w:val="sdtContentLocked"/></w:sdtPr><w:sdtContent><w:p><w:r><w:t>Locked</w:t></w:r></w:p></w:sdtContent></w:sdt>
    <w:p><w:ins w:id="1" w:author="A"><w:r><w:t>Tracked</w:t></w:r></w:ins></w:p>
  </w:body>
</w:document>"#
    );
    let mut store = TreeDocumentStore::new(make_pkg(&xml));
    let paras = store.index().paragraphs().to_vec();
    let p_short = paras[0];
    let p_locked = paras[1];
    let p_rev = paras[2];

    // Char count covering entire short paragraph converts in-place into standalone drop cap.
    let standalone_spec = DropCapSpec {
        mode: DropCapMode::Dropped,
        lines: 2,
        distance_twips: 72,
        char_count: 5,
        font_family: None,
    };
    store
        .transact([TreeDocOp::SetDropCap {
            paragraph_id: p_short,
            spec: standalone_spec.clone(),
        }])
        .expect("standalone drop cap");
    let p_short_el = find_element_in_part(store.package().main_part(), p_short).unwrap();
    assert_eq!(read_drop_cap_spec(p_short_el), Some(standalone_spec));

    // Reducing standalone char_count splits out a following body paragraph, then Mode::None clears.
    store
        .transact([TreeDocOp::SetDropCap {
            paragraph_id: p_short,
            spec: DropCapSpec {
                mode: DropCapMode::InMargin,
                lines: 3,
                distance_twips: 0,
                char_count: 1,
                font_family: Some("Times New Roman".to_owned()),
            },
        }])
        .expect("split standalone drop cap");
    let split_paras = store.index().paragraphs().to_vec();
    assert_eq!(split_paras.len(), paras.len() + 1);
    store
        .transact([TreeDocOp::SetDropCap {
            paragraph_id: p_short,
            spec: DropCapSpec::default(),
        }])
        .expect("merge back standalone drop cap");
    assert_eq!(store.index().paragraphs().len(), paras.len());
    let restored = find_element_in_part(store.package().main_part(), split_paras[1]).unwrap();
    assert_eq!(project_final_paragraph_text(restored), "Hello");

    // Reject locked SDT and tracked changes.
    assert!(matches!(
        store.transact([TreeDocOp::SetDropCap {
            paragraph_id: p_locked,
            spec: DropCapSpec {
                mode: DropCapMode::Dropped,
                ..DropCapSpec::default()
            },
        }]),
        Err(StoreRejection::ContentControlLocked)
    ));
    assert!(matches!(
        store.transact([TreeDocOp::SetDropCap {
            paragraph_id: p_rev,
            spec: DropCapSpec {
                mode: DropCapMode::Dropped,
                ..DropCapSpec::default()
            },
        }]),
        Err(StoreRejection::TrackedChangesUnsupported)
    ));
    validate_package_invariants(store.package()).expect("final package valid");
}

#[test]
fn drop_cap_pairing_skips_range_and_proof_markers_between_frame_and_body() {
    use crate::{
        TreeDocumentStore, project_final_paragraph_text, read_drop_cap_spec,
        validate_package_invariants,
    };
    use rocx_contracts::{DropCapMode, DropCapSpec};

    let xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:document xmlns:w="{WML_NS}">
  <w:body>
    <w:p>
      <w:pPr><w:framePr w:dropCap="drop" w:lines="3" w:hSpace="0" w:wrap="around" w:vAnchor="text" w:hAnchor="text"/></w:pPr>
      <w:r><w:rPr><w:rFonts w:ascii="Georgia" w:hAnsi="Georgia" w:cs="Georgia"/></w:rPr><w:t>L</w:t></w:r>
    </w:p>
    <w:bookmarkStart w:id="0" w:name="_GoBack"/>
    <w:bookmarkEnd w:id="0"/>
    <w:proofErr w:type="spellStart"/>
    <w:p><w:r><w:t>orem ipsum</w:t></w:r></w:p>
    <w:proofErr w:type="spellEnd"/>
  </w:body>
</w:document>"#
    );
    let mut store = TreeDocumentStore::new(make_pkg(&xml));
    let paras = store.index().paragraphs().to_vec();
    assert_eq!(paras.len(), 2);
    let frame_id = paras[0];
    let body_id = paras[1];

    // Update targeting body_id must pair across intervening markers (not create a 3rd para).
    store
        .transact([TreeDocOp::SetDropCap {
            paragraph_id: body_id,
            spec: DropCapSpec {
                mode: DropCapMode::InMargin,
                lines: 4,
                distance_twips: 72,
                char_count: 3,
                font_family: None,
            },
        }])
        .expect("update paired drop cap across markers");
    assert_eq!(store.index().paragraphs().len(), 2);
    let frame_el = find_element_in_part(store.package().main_part(), frame_id).unwrap();
    let body_el = find_element_in_part(store.package().main_part(), body_id).unwrap();
    assert_eq!(project_final_paragraph_text(frame_el), "Lor");
    assert_eq!(project_final_paragraph_text(body_el), "em ipsum");
    assert_eq!(
        read_drop_cap_spec(frame_el).map(|s| s.mode),
        Some(DropCapMode::InMargin)
    );

    // Removing targeting body_id must merge frame back into body and delete frame_id.
    let rm = store
        .transact([TreeDocOp::SetDropCap {
            paragraph_id: body_id,
            spec: DropCapSpec::default(),
        }])
        .expect("remove paired drop cap across markers");
    assert_eq!(rm.deleted_nodes, vec![frame_id]);
    assert_eq!(store.index().paragraphs().len(), 1);
    let merged = find_element_in_part(store.package().main_part(), body_id).unwrap();
    assert_eq!(project_final_paragraph_text(merged), "Lorem ipsum");
    validate_package_invariants(store.package()).expect("valid package");
}

#[test]
fn drop_cap_shrink_and_remove_strip_frame_font_override_from_restored_body_chars() {
    use crate::{TreeDocumentStore, project_final_paragraph_text, validate_package_invariants};
    use rocx_contracts::{DropCapMode, DropCapSpec};

    let xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:document xmlns:w="{WML_NS}">
  <w:body>
    <w:p><w:r><w:t>Lorem ipsum</w:t></w:r></w:p>
    <w:p><w:r><w:rPr><w:rFonts w:ascii="Calibri" w:hAnsi="Calibri" w:cs="Calibri"/></w:rPr><w:t>Calibri text</w:t></w:r></w:p>
  </w:body>
</w:document>"#
    );
    let mut store = TreeDocumentStore::new(make_pkg(&xml));
    let paras = store.index().paragraphs().to_vec();
    let p_plain = paras[0];
    let p_calibri = paras[1];

    let has_rfonts = |para: &crate::OoxmlElement, family: &str| -> bool {
        para.children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .filter(|e| e.is_wml("r"))
            .any(|r| {
                r.children
                    .iter()
                    .filter_map(OoxmlNode::as_element)
                    .filter(|e| e.is_wml("rPr"))
                    .any(|rpr| {
                        rpr.children
                            .iter()
                            .filter_map(OoxmlNode::as_element)
                            .any(|rf| rf.is_wml("rFonts") && rf.wml_attr("ascii") == Some(family))
                    })
            })
    };

    // 1. 3-char Georgia drop cap on unstyled paragraph -> shrink to 1 char.
    store
        .transact([TreeDocOp::SetDropCap {
            paragraph_id: p_plain,
            spec: DropCapSpec {
                mode: DropCapMode::Dropped,
                lines: 3,
                distance_twips: 0,
                char_count: 3,
                font_family: Some("Georgia".to_owned()),
            },
        }])
        .expect("apply 3-char Georgia drop cap");
    store
        .transact([TreeDocOp::SetDropCap {
            paragraph_id: p_plain,
            spec: DropCapSpec {
                mode: DropCapMode::Dropped,
                lines: 3,
                distance_twips: 0,
                char_count: 1,
                font_family: Some("Georgia".to_owned()),
            },
        }])
        .expect("shrink drop cap to 1 char");
    let body_after_shrink = find_element_in_part(store.package().main_part(), p_plain).unwrap();
    assert_eq!(
        project_final_paragraph_text(body_after_shrink),
        "orem ipsum"
    );
    assert!(
        !has_rfonts(body_after_shrink, "Georgia"),
        "restored body characters 'or' must not retain Georgia rFonts after shrinking drop cap"
    );

    // Removing drop cap must also strip Georgia from restored 'L'.
    store
        .transact([TreeDocOp::SetDropCap {
            paragraph_id: p_plain,
            spec: DropCapSpec::default(),
        }])
        .expect("remove drop cap");
    let body_after_remove = find_element_in_part(store.package().main_part(), p_plain).unwrap();
    assert_eq!(
        project_final_paragraph_text(body_after_remove),
        "Lorem ipsum"
    );
    assert!(
        !has_rfonts(body_after_remove, "Georgia"),
        "restored 'L' must not retain Georgia rFonts after removing drop cap"
    );

    // 2. Paragraph whose normal body runs use Calibri -> Georgia drop cap -> shrink & remove restores Calibri.
    store
        .transact([TreeDocOp::SetDropCap {
            paragraph_id: p_calibri,
            spec: DropCapSpec {
                mode: DropCapMode::Dropped,
                lines: 3,
                distance_twips: 0,
                char_count: 3,
                font_family: Some("Georgia".to_owned()),
            },
        }])
        .expect("apply 3-char Georgia drop cap on Calibri para");
    store
        .transact([TreeDocOp::SetDropCap {
            paragraph_id: p_calibri,
            spec: DropCapSpec {
                mode: DropCapMode::Dropped,
                lines: 3,
                distance_twips: 0,
                char_count: 1,
                font_family: Some("Georgia".to_owned()),
            },
        }])
        .expect("shrink Calibri drop cap to 1 char");
    let calibri_shrunk = find_element_in_part(store.package().main_part(), p_calibri).unwrap();
    assert!(!has_rfonts(calibri_shrunk, "Georgia"));
    assert!(has_rfonts(calibri_shrunk, "Calibri"));
    validate_package_invariants(store.package()).expect("valid package");
}

#[test]
fn clear_paragraph_mark_typography_strips_w14_and_font_vars_preserving_ppr() {
    use crate::namespaces::{MC_NS, ROCX_EXT_NS, W14_NS};
    use crate::{
        TreeDocumentStore, read_rpr_opentype, read_rpr_variations, validate_package_invariants,
    };
    use rocx_contracts::OpenTypeFeatureSettings;

    let xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:document xmlns:w="{WML_NS}" xmlns:mc="{MC_NS}" xmlns:w14="{W14_NS}" xmlns:rocx="{ROCX_EXT_NS}" mc:Ignorable="w14 rocx">
  <w:body>
    <w:p>
      <w:pPr>
        <w:jc w:val="center"/>
        <w:rPr>
          <w:b/>
          <w:w w:val="120"/>
          <w14:ligatures w14:val="standard"/>
          <rocx:fontVars><rocx:axis tag="wght" val="650"/></rocx:fontVars>
        </w:rPr>
      </w:pPr>
    </w:p>
  </w:body>
</w:document>"#
    );
    let mut store = TreeDocumentStore::new(make_pkg(&xml));
    let p0 = store.index().paragraphs()[0];
    store
        .transact([
            TreeDocOp::SetParagraphMarkProperties {
                paragraph_id: p0,
                properties: Vec::new(),
            },
            TreeDocOp::ClearParagraphMarkTypography { paragraph_id: p0 },
        ])
        .expect("clear paragraph mark props and typography");
    let p0_el = find_element_in_part(store.package().main_part(), p0).unwrap();
    let ppr = p0_el
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("pPr"))
        .expect("pPr preserved for w:jc");
    assert!(
        ppr.children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .any(|e| e.is_wml("jc"))
    );
    let mark_rpr = ppr
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("rPr"));
    assert!(
        mark_rpr.is_none_or(|el| {
            read_rpr_opentype(el) == OpenTypeFeatureSettings::default()
                && read_rpr_variations(el).is_empty()
                && el.children.is_empty()
        }),
        "expected empty mark rPr stripped, got: {mark_rpr:?}"
    );
    validate_package_invariants(store.package()).expect("valid package");
}

#[test]
fn set_document_language_matches_per_paragraph_and_enforces_locks_and_scales_linearly() {
    use crate::{TreeDocumentStore, validate_package_invariants};

    let doc_head = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:document xmlns:w="{WML_NS}" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">"#
    );
    let xml = format!(
            "{doc_head}<w:body>
    <w:p><w:r><w:t>Hello</w:t></w:r><w:hyperlink r:id=\"rId1\"><w:r><w:t>Link</w:t></w:r></w:hyperlink></w:p>
    <w:p/>
    <w:tbl><w:tr><w:tc><w:p><w:r><w:rPr><w:lang w:val=\"de-DE\" w:bidi=\"ar-SA\"/><w:noProof/></w:rPr><w:t>Cell</w:t></w:r></w:p></w:tc></w:tr></w:tbl>
  </w:body></w:document>"
        );
    let mut store_doc = TreeDocumentStore::new(make_pkg(&xml));
    let mut store_ref = TreeDocumentStore::new(make_pkg(&xml));

    let per_para_ops: Vec<TreeDocOp> = store_ref
        .index()
        .paragraphs()
        .iter()
        .filter_map(|&pid| {
            let p = find_element_in_part(store_ref.package().main_part(), pid)?;
            let len = crate::ops::text::paragraph_utf16_len(p);
            (len > 0).then(|| TreeDocOp::SetRunLanguage {
                paragraph_id: pid,
                start: 0,
                end: len,
                lang: Some(Some("en-GB".to_owned())),
                east_asia: None,
                bidi: Some(None),
                no_proof: Some(false),
            })
        })
        .collect();
    store_ref.transact(per_para_ops).expect("per-para ops");

    let change = store_doc
        .transact([TreeDocOp::SetDocumentLanguage {
            lang: Some(Some("en-GB".to_owned())),
            east_asia: None,
            bidi: Some(None),
            no_proof: Some(false),
        }])
        .expect("single-pass set document language");
    assert_eq!(change.dirty_nodes.len(), 2);
    assert_eq!(
        String::from_utf8(crate::serialize_ooxml_part(store_doc.package().main_part()).unwrap())
            .unwrap(),
        String::from_utf8(crate::serialize_ooxml_part(store_ref.package().main_part()).unwrap())
            .unwrap()
    );

    let locked_xml = format!(
            "{doc_head}<w:body>
    <w:sdt><w:sdtPr><w:lock w:val=\"sdtContentLocked\"/></w:sdtPr><w:sdtContent><w:p><w:r><w:t>Locked</w:t></w:r></w:p></w:sdtContent></w:sdt>
  </w:body></w:document>"
        );
    let mut locked_store = TreeDocumentStore::new(make_pkg(&locked_xml));
    assert!(matches!(
        locked_store.transact([TreeDocOp::SetDocumentLanguage {
            lang: Some(Some("en-GB".to_owned())),
            east_asia: None,
            bidi: None,
            no_proof: None,
        }]),
        Err(crate::StoreRejection::ContentControlLocked)
    ));

    let mut many_body = String::new();
    for idx in 0..2000 {
        many_body.push_str(&format!("<w:p><w:r><w:t>Paragraph {idx}</w:t></w:r></w:p>"));
    }
    let many_xml = format!("{doc_head}<w:body>{many_body}</w:body></w:document>");
    let mut many_store = TreeDocumentStore::new(make_pkg(&many_xml));
    let start = std::time::Instant::now();
    let bulk_change = many_store
        .transact([TreeDocOp::SetDocumentLanguage {
            lang: Some(Some("en-GB".to_owned())),
            east_asia: None,
            bidi: None,
            no_proof: None,
        }])
        .expect("bulk 2000 para set document language");
    assert_eq!(bulk_change.dirty_nodes.len(), 2000);
    assert!(
        start.elapsed() < std::time::Duration::from_secs(2),
        "expected linear SetDocumentLanguage on 2000 paragraphs, took {:?}",
        start.elapsed()
    );
    validate_package_invariants(many_store.package()).expect("valid 2000-para package");
}

#[test]
fn set_emphasis_mark_and_undo_preserve_schema_order() {
    use crate::validate_package_invariants;
    let doc_head = format!(r#"<w:document xmlns:w="{WML_NS}">"#);
    let xml = format!(
        "{doc_head}<w:body><w:p><w:r><w:rPr><w:b/><w:sz w:val=\"24\"/></w:rPr><w:t>漢字テスト</w:t></w:r></w:p></w:body></w:document>"
    );
    let mut store = TreeDocumentStore::new(make_pkg(&xml));
    let pid = store.index().paragraphs()[0];
    store
        .transact([TreeDocOp::SetEmphasisMark {
            paragraph_id: pid,
            start: 0,
            end: 2,
            mark: rocx_contracts::EmphasisMark::Dot,
        }])
        .expect("apply dot emphasis mark");
    let after_dot =
        String::from_utf8(crate::serialize_ooxml_part(store.package().main_part()).unwrap())
            .unwrap();
    assert!(after_dot.contains(r#"<w:em w:val="dot"/>"#));
    validate_package_invariants(store.package()).expect("valid after dot");

    store
        .transact([TreeDocOp::SetEmphasisMark {
            paragraph_id: pid,
            start: 0,
            end: 2,
            mark: rocx_contracts::EmphasisMark::UnderDot,
        }])
        .expect("replace with underDot");
    let after_under =
        String::from_utf8(crate::serialize_ooxml_part(store.package().main_part()).unwrap())
            .unwrap();
    assert!(after_under.contains(r#"<w:em w:val="underDot"/>"#));
    assert!(!after_under.contains(r#"w:val="dot""#));

    store
        .transact([TreeDocOp::SetEmphasisMark {
            paragraph_id: pid,
            start: 0,
            end: 2,
            mark: rocx_contracts::EmphasisMark::None,
        }])
        .expect("clear emphasis mark");
    let after_none =
        String::from_utf8(crate::serialize_ooxml_part(store.package().main_part()).unwrap())
            .unwrap();
    assert!(!after_none.contains("<w:em"));
    validate_package_invariants(store.package()).expect("valid after none");

    assert!(store.undo().is_some());
    let undone_xml =
        String::from_utf8(crate::serialize_ooxml_part(store.package().main_part()).unwrap())
            .unwrap();
    assert!(undone_xml.contains(r#"<w:em w:val="underDot"/>"#));
    assert!(store.redo().is_some());
    let redone_xml =
        String::from_utf8(crate::serialize_ooxml_part(store.package().main_part()).unwrap())
            .unwrap();
    assert!(!redone_xml.contains("<w:em"));
}

#[test]
fn insert_update_remove_ruby_and_undo_roundtrip() {
    use crate::{NodeKind, validate_package_invariants};
    let doc_head = format!(r#"<w:document xmlns:w="{WML_NS}">"#);
    let xml = format!(
        "{doc_head}<w:body><w:p><w:r><w:t>東京タワー</w:t></w:r></w:p></w:body></w:document>"
    );
    let mut store = TreeDocumentStore::new(make_pkg(&xml));
    let pid = store.index().paragraphs()[0];

    let change = store
        .transact([TreeDocOp::InsertRuby {
            paragraph_id: pid,
            start: 0,
            end: 2,
            spec: rocx_contracts::RubySpec {
                rt_text: "とうきょう".to_owned(),
                base_text: None,
                align: rocx_contracts::RubyAlign::DistributeSpace,
                hps: 10,
                hps_raise: 18,
                hps_base_text: 20,
                lid: "ja-JP".to_owned(),
            },
        }])
        .expect("insert ruby from selection");
    validate_package_invariants(store.package()).expect("valid after insert ruby");
    let inserted_xml =
        String::from_utf8(crate::serialize_ooxml_part(store.package().main_part()).unwrap())
            .unwrap();
    assert!(inserted_xml.contains("<w:ruby>"));
    assert!(inserted_xml.contains("とうきょう"));
    assert!(inserted_xml.contains("東京"));
    let ruby_node_id = *change
        .created_nodes
        .iter()
        .find(|nid| {
            find_element_in_part(store.package().main_part(), **nid)
                .is_some_and(|e| e.kind == NodeKind::Ruby)
        })
        .expect("created ruby NodeId");

    store
        .transact([TreeDocOp::UpdateRuby {
            paragraph_id: pid,
            ruby_node_id,
            spec: rocx_contracts::RubySpec {
                rt_text: "トウキョウ".to_owned(),
                base_text: None,
                align: rocx_contracts::RubyAlign::Center,
                hps: 12,
                hps_raise: 20,
                hps_base_text: 22,
                lid: "ja-JP".to_owned(),
            },
        }])
        .expect("update ruby");
    validate_package_invariants(store.package()).expect("valid after update ruby");
    let updated_xml =
        String::from_utf8(crate::serialize_ooxml_part(store.package().main_part()).unwrap())
            .unwrap();
    assert!(updated_xml.contains(r#"<w:rubyAlign w:val="center"/>"#));
    assert!(updated_xml.contains("トウキョウ"));
    assert!(updated_xml.contains("東京"));

    store
        .transact([TreeDocOp::RemoveRuby {
            paragraph_id: pid,
            ruby_node_id,
        }])
        .expect("remove ruby");
    validate_package_invariants(store.package()).expect("valid after remove ruby");
    let removed_xml =
        String::from_utf8(crate::serialize_ooxml_part(store.package().main_part()).unwrap())
            .unwrap();
    assert!(!removed_xml.contains("<w:ruby>"));
    assert!(removed_xml.contains("東京"));
    assert!(removed_xml.contains("タワー"));

    assert!(store.undo().is_some());
    let after_undo_remove =
        String::from_utf8(crate::serialize_ooxml_part(store.package().main_part()).unwrap())
            .unwrap();
    assert!(after_undo_remove.contains("<w:ruby>"));
    assert!(store.redo().is_some());
    let after_redo_remove =
        String::from_utf8(crate::serialize_ooxml_part(store.package().main_part()).unwrap())
            .unwrap();
    assert!(!after_redo_remove.contains("<w:ruby>"));
}

#[test]
fn remove_ruby_with_surrounding_run_content_allocates_unique_node_ids() {
    use crate::{NodeKind, validate_package_invariants};
    let xml = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p><w:r><w:rPr><w:b/></w:rPr><w:t>a</w:t><w:ruby><w:rubyPr><w:rubyAlign w:val="center"/><w:hps w:val="10"/><w:hpsRaise w:val="18"/><w:hpsBaseText w:val="20"/><w:lid w:val="ja-JP"/></w:rubyPr><w:rt><w:r><w:t>rt</w:t></w:r></w:rt><w:rubyBase><w:r><w:t>base</w:t></w:r></w:rubyBase></w:ruby><w:t>b</w:t></w:r></w:p></w:body></w:document>"#
    );
    let mut store = TreeDocumentStore::new(make_pkg(&xml));
    let pid = store.index().paragraphs()[0];
    let para = find_element_in_part(store.package().main_part(), pid).unwrap();
    let run = para.children[0].as_element().unwrap();
    let ruby_node_id = run
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.kind == NodeKind::Ruby)
        .expect("ruby element")
        .id;

    store
        .transact([TreeDocOp::RemoveRuby {
            paragraph_id: pid,
            ruby_node_id,
        }])
        .expect("remove ruby with surrounding run content must not duplicate NodeIds");
    validate_package_invariants(store.package()).expect("valid package after split unwrap");
    let after_xml =
        String::from_utf8(crate::serialize_ooxml_part(store.package().main_part()).unwrap())
            .unwrap();
    assert!(!after_xml.contains("<w:ruby>"));
    assert!(after_xml.contains(">a<"));
    assert!(after_xml.contains(">base<"));
    assert!(after_xml.contains(">b<"));
    assert_eq!(after_xml.matches("<w:b/>").count(), 2);

    assert!(store.undo().is_some());
    validate_package_invariants(store.package()).expect("valid after undo");
    assert!(store.redo().is_some());
    validate_package_invariants(store.package()).expect("valid after redo");
}
