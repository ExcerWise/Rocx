use rocx_contracts::{
    CustomPropertyType, DocumentCustomProperty, MAX_ZOTERO_FIELD_JSON_BYTES, PrivacyScrubOptions,
    ZoteroBibOptions, ZoteroCitationCluster, ZoteroCitationItem, ZoteroDocumentPrefs,
    ZoteroLocatorLabel, ZoteroStyledParagraph, ZoteroStyledRun,
};
use serde_json::json;

use super::*;
use crate::ops::fields::zotero::{
    find_zotero_citation_at_cursor, format_zotero_bibl_instruction,
    format_zotero_citation_instruction, is_allowed_zotero_addin_instruction,
    parse_zotero_bibl_instruction, parse_zotero_citation_instruction, scan_zotero_bibliographies,
    scan_zotero_citations,
};
use crate::ops::lifecycle::{LifecycleOp, apply_lifecycle_op, read_custom_properties};
use crate::ops::privacy::{apply_scrub_privacy_metadata, audit_privacy_metadata};

fn sample_cluster(id: &str, title: &str) -> ZoteroCitationCluster {
    ZoteroCitationCluster {
        citation_id: id.to_owned(),
        note_index: 0,
        formatted_citation: "(Knuth, 1997)".to_owned(),
        plain_citation: "(Knuth, 1997)".to_owned(),
        unsorted: false,
        citation_items: vec![ZoteroCitationItem {
            id: json!(1),
            uris: vec!["http://zotero.org/users/1/items/KNUTH97".to_owned()],
            item_data: json!({
                "id": "KNUTH97",
                "type": "book",
                "title": title,
                "author": [{"family": "Knuth", "given": "Donald"}],
                "issued": {"date-parts": [[1997]]}
            }),
            locator: Some("42".to_owned()),
            label: Some(ZoteroLocatorLabel::Page),
            prefix: Some("see ".to_owned()),
            suffix: None,
            suppress_author: false,
        }],
        schema: rocx_contracts::ZOTERO_CSL_CITATION_SCHEMA.to_owned(),
    }
}

#[test]
fn addin_allowlist_permits_only_bounded_zotero_payloads() {
    let cluster = sample_cluster("c1", "The Art of Computer Programming");
    let item_instr = format_zotero_citation_instruction(&cluster).unwrap();
    let bib_instr = format_zotero_bibl_instruction(&ZoteroBibOptions::default()).unwrap();

    assert!(is_allowed_field_instruction(&item_instr));
    assert!(is_allowed_field_instruction(&bib_instr));
    assert!(is_allowed_zotero_addin_instruction(&item_instr));
    assert!(is_allowed_zotero_addin_instruction(&bib_instr));

    assert!(!is_allowed_field_instruction("ADDIN OTHER_PLUGIN foo"));
    assert!(!is_allowed_field_instruction(
        "ADDIN ZOTERO_ITEM CSL_CITATION not-json"
    ));
    assert!(!is_allowed_field_instruction(
        "ADDIN ZOTERO_ITEM CSL_CITATION [1,2,3]"
    ));
    assert!(!is_allowed_field_instruction(
        "ADDIN ZOTERO_BIBL {} MISSING_SUFFIX"
    ));

    let huge = format!(
        r#"ADDIN ZOTERO_ITEM CSL_CITATION {{"pad":"{}"}}"#,
        "x".repeat(MAX_ZOTERO_FIELD_JSON_BYTES + 10)
    );
    assert!(!is_allowed_field_instruction(&huge));

    let parsed = parse_zotero_citation_instruction(&item_instr).unwrap();
    assert_eq!(parsed.citation_id, "c1");
    assert_eq!(parsed.citation_items.len(), 1);
    assert_eq!(parsed.citation_items[0].locator.as_deref(), Some("42"));
    assert_eq!(
        parsed.citation_items[0].label,
        Some(ZoteroLocatorLabel::Page)
    );
    assert_eq!(parsed.citation_items[0].prefix.as_deref(), Some("see "));

    let parsed_bib = parse_zotero_bibl_instruction(&bib_instr).unwrap();
    assert!(parsed_bib.uncited.is_empty());
}

#[test]
fn zotero_citation_and_bibliography_insert_update_unlink_round_trip() {
    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p><w:r><w:t xml:space="preserve">Hello </w:t></w:r></w:p><w:sectPr/></w:body></w:document>"#
    );
    let pkg = pkg_from_doc_xml(&doc_xml);
    let mut store = TreeDocumentStore::new(pkg);
    let para_id = store.index().paragraphs()[0];
    let cluster = sample_cluster("citA", "TAOCP");
    let instr = format_zotero_citation_instruction(&cluster).unwrap();

    store
        .transact([TreeDocOp::InsertZoteroCitation {
            paragraph_id: para_id,
            offset: 6,
            instruction: instr,
            runs: vec![
                ZoteroStyledRun::plain("(see "),
                ZoteroStyledRun {
                    text: "Knuth".to_owned(),
                    italic: true,
                    ..ZoteroStyledRun::default()
                },
                ZoteroStyledRun::plain(", 1997, p. 42)"),
            ],
        }])
        .unwrap();

    let scanned = scan_zotero_citations(store.package());
    assert_eq!(scanned.len(), 1);
    assert_eq!(scanned[0].cluster.citation_id, "citA");

    let at_cursor =
        find_zotero_citation_at_cursor(store.package().main_part(), store.index(), para_id, 8);
    assert!(at_cursor.is_some());

    // Update citation with bold + hyperlink URL
    let begin_id = scanned[0].begin_fld_char_id;
    store
        .transact([TreeDocOp::UpdateZoteroCitation {
            begin_fld_char_id: begin_id,
            instruction: None,
            runs: vec![ZoteroStyledRun {
                text: "[1]".to_owned(),
                bold: true,
                hyperlink_url: Some("https://doi.org/10.1000/test".to_owned()),
                ..ZoteroStyledRun::default()
            }],
        }])
        .unwrap();

    // Ensure xml:space="preserve" survives XML serialization
    let bytes = store.package().to_bytes().unwrap();
    let (reopened, _) = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).unwrap();
    let re_scanned = scan_zotero_citations(&reopened);
    assert_eq!(re_scanned.len(), 1);

    // Insert bare multi-paragraph Zotero bibliography
    let bib_instr = format_zotero_bibl_instruction(&ZoteroBibOptions::default()).unwrap();
    store
        .transact([TreeDocOp::InsertZoteroBibliography {
            insert_after_paragraph_id: Some(para_id),
            instruction: bib_instr,
            paragraphs: vec![
                ZoteroStyledParagraph {
                    runs: vec![
                        ZoteroStyledRun::plain("Knuth, D. (1997). "),
                        ZoteroStyledRun {
                            text: "TAOCP".to_owned(),
                            italic: true,
                            ..ZoteroStyledRun::default()
                        },
                        ZoteroStyledRun::plain("."),
                    ],
                    style_id: Some("Bibliography".to_owned()),
                    hanging_indent_twips: Some(720),
                },
                ZoteroStyledParagraph {
                    runs: vec![ZoteroStyledRun::plain("Second entry.")],
                    style_id: Some("Bibliography".to_owned()),
                    hanging_indent_twips: Some(720),
                },
            ],
        }])
        .unwrap();

    let bibs = scan_zotero_bibliographies(store.package());
    assert_eq!(bibs.len(), 1);
    assert_eq!(bibs[0].end_para_idx - bibs[0].start_para_idx, 1);

    // Replace bibliography span with 1 entry
    let bib_begin = bibs[0].begin_fld_char_id;
    store
        .transact([TreeDocOp::ReplaceZoteroBibliography {
            begin_fld_char_id: bib_begin,
            instruction: None,
            paragraphs: vec![ZoteroStyledParagraph {
                runs: vec![ZoteroStyledRun::plain("Replaced entry.")],
                style_id: Some("Bibliography".to_owned()),
                hanging_indent_twips: Some(720),
            }],
        }])
        .unwrap();

    let bibs_after = scan_zotero_bibliographies(store.package());
    assert_eq!(bibs_after.len(), 1);
    assert_eq!(bibs_after[0].start_para_idx, bibs_after[0].end_para_idx);

    assert_d9_parity(store.package());

    // Unlink converts fields to plain formatted text
    store.transact([TreeDocOp::UnlinkZoteroFields]).unwrap();
    assert!(scan_zotero_citations(store.package()).is_empty());
    assert!(scan_zotero_bibliographies(store.package()).is_empty());
    let updated_para = find_element_in_part(store.package().main_part(), para_id).unwrap();
    assert!(project_final_paragraph_text(updated_para).contains("[1]"));
}

#[test]
fn privacy_audit_and_scrub_respect_zotero_prefs() {
    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p><w:r><w:t>Doc</w:t></w:r></w:p><w:sectPr/></w:body></w:document>"#
    );
    let mut pkg = pkg_from_doc_xml(&doc_xml);
    apply_lifecycle_op(
        &mut pkg,
        &LifecycleOp::SetCustomProperties(vec![DocumentCustomProperty {
            name: "AuthorNote".to_owned(),
            prop_type: CustomPropertyType::Text,
            value: "secret".to_owned(),
        }]),
    )
    .unwrap();
    apply_lifecycle_op(
        &mut pkg,
        &LifecycleOp::SetZoteroDocumentPrefs(Some(ZoteroDocumentPrefs {
            session_id: "Z1".to_owned(),
            ..ZoteroDocumentPrefs::default()
        })),
    )
    .unwrap();

    let audit = audit_privacy_metadata(&pkg);
    assert!(audit.zotero_pref_count >= 2);

    let scrub = PrivacyScrubOptions {
        strip_custom_properties: true,
        preserve_zotero_prefs: true,
        ..PrivacyScrubOptions::default()
    };
    let report = apply_scrub_privacy_metadata(&mut pkg, &scrub).unwrap();
    assert_eq!(report.removed_custom_properties, 1);
    let remaining = read_custom_properties(&pkg);
    assert_eq!(remaining.len(), audit.zotero_pref_count);
    assert!(remaining.iter().all(|p| p.name.starts_with("ZOTERO_PREF_")));
}
