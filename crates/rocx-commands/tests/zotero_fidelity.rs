//! Synthetic Word+Zotero `.docx` and LibreOffice `.odt` round-trip fidelity integration tests.

use rocx_commands::policy::SessionPolicy;
use rocx_commands::{CommandRequest, EditorSession, SessionConfig};
use rocx_contracts::{CommandId, ResourceLimits, ZoteroConnectionState};
use rocx_io::{
    ExportContext, ExportOptions, ImportOptions, export_document_to_odt, import_odt_to_package,
};
use rocx_store::{
    OoxmlPackage, read_custom_properties, read_zotero_document_prefs, scan_zotero_bibliographies,
    scan_zotero_citations,
};
use serde_json::{Value, json};

fn blank_session() -> EditorSession {
    EditorSession::new_blank(SessionConfig::default()).expect("blank session")
}

fn exec(session: &mut EditorSession, cmd: &str, params: Value) -> Value {
    let id = CommandId::new(cmd).expect("valid command id");
    session
        .execute_command(CommandRequest::new(id, params))
        .unwrap_or_else(|e| panic!("command `{cmd}` failed: {e}"))
        .data
}

#[test]
fn apa_multi_item_cluster_ieee_reordering_and_save_reopen_docx() {
    let mut session = blank_session();

    // 1. APA multi-item cluster with prefix, locator, suffix, suppress-author, italic title, DOI
    let cluster_payload = json!({
        "items": [
            {
                "id": 1,
                "uris": ["http://zotero.org/users/0/items/ALPHA20"],
                "prefix": "see ",
                "locator": "12-15",
                "label": "page",
                "suffix": " for details",
                "suppressAuthor": true,
                "itemData": {
                    "id": "ALPHA20",
                    "type": "article-journal",
                    "title": "Alpha Foundations",
                    "container-title": "Journal of Systems",
                    "DOI": "10.1000/alpha",
                    "author": [{"family": "Alpha", "given": "Alice"}],
                    "issued": {"date-parts": [[2020]]}
                }
            },
            {
                "id": 2,
                "uris": ["http://zotero.org/users/0/items/BETA24"],
                "itemData": {
                    "id": "BETA24",
                    "type": "book",
                    "title": "Beta Practice",
                    "author": [{"family": "Beta", "given": "Bob"}],
                    "issued": {"date-parts": [[2024]]}
                }
            }
        ]
    });
    let ins = exec(&mut session, "zotero.insertCitation", cluster_payload);
    assert!(ins["formatted"].as_str().unwrap().contains("2020"));

    // Save & reopen .docx bytes
    let docx_bytes = session.package().to_bytes().expect("serialize docx");
    let (reopened_pkg, _) =
        OoxmlPackage::from_bytes(&docx_bytes, &ResourceLimits::DEFAULT).expect("reopen docx");
    let reopened_cits = scan_zotero_citations(&reopened_pkg);
    assert_eq!(reopened_cits.len(), 1);
    assert_eq!(reopened_cits[0].cluster.citation_items.len(), 2);
    assert!(reopened_cits[0].cluster.citation_items[0].suppress_author);
    assert_eq!(
        reopened_cits[0].cluster.citation_items[0].prefix.as_deref(),
        Some("see ")
    );
    assert_eq!(
        reopened_cits[0].cluster.citation_items[0]
            .locator
            .as_deref(),
        Some("12-15")
    );
    assert_eq!(
        reopened_cits[0].cluster.citation_items[0].suffix.as_deref(),
        Some(" for details")
    );

    // 2. IEEE numeric reordering after inserting a second citation and switching style
    exec(
        &mut session,
        "zotero.insertCitation",
        json!({
            "items": [{
                "id": 3,
                "uris": ["http://zotero.org/users/0/items/GAMMA25"],
                "itemData": {
                    "id": "GAMMA25",
                    "type": "book",
                    "title": "Gamma Methods",
                    "author": [{"family": "Gamma", "given": "Carol"}],
                    "issued": {"date-parts": [[2025]]}
                }
            }]
        }),
    );
    let bib = exec(&mut session, "zotero.insertBibliography", json!({}));
    assert_eq!(bib["entryCount"], 3);
    assert_eq!(scan_zotero_bibliographies(session.package()).len(), 1);

    exec(
        &mut session,
        "zotero.setDocumentPrefs",
        json!({ "styleId": "http://www.zotero.org/styles/ieee", "reformat": true }),
    );
    let listed = exec(&mut session, "zotero.listDocumentCitations", json!({}));
    assert_eq!(listed["citationCount"], 2);
    let first_plain = listed["citations"][0]["cluster"]["plainCitation"]
        .as_str()
        .unwrap();
    let second_plain = listed["citations"][1]["cluster"]["plainCitation"]
        .as_str()
        .unwrap();
    assert!(
        first_plain.contains("[1, pp. 12-15, 2]"),
        "got {first_plain}"
    );
    assert!(second_plain.contains("[3]"), "got {second_plain}");
}

#[test]
fn chicago_footnote_note_style_and_offline_coauthor_refresh() {
    let mut session = blank_session();
    exec(
        &mut session,
        "zotero.setDocumentPrefs",
        json!({
            "styleId": "http://www.zotero.org/styles/chicago-note-bibliography",
            "noteType": "footnotes",
            "reformat": false
        }),
    );
    session.set_policy(SessionPolicy {
        block_external_network: true,
        ..SessionPolicy::default()
    });
    exec(
        &mut session,
        "zotero.configure",
        json!({ "enabled": true, "mode": "webApi", "webUserId": "101" }),
    );
    let status = exec(&mut session, "zotero.status", json!({}));
    let state: ZoteroConnectionState =
        serde_json::from_value(status["state"].clone()).expect("state");
    assert_eq!(state, ZoteroConnectionState::BlockedByPolicy);

    // Note style inserts footnote citation cleanly even offline/blocked
    exec(
        &mut session,
        "zotero.insertCitation",
        json!({
            "items": [{
                "id": 1,
                "uris": ["http://zotero.org/users/101/items/CHIC1"],
                "itemData": {
                    "id": "CHIC1",
                    "type": "book",
                    "title": "Chicago Manual",
                    "author": [{"family": "Turabian", "given": "Kate"}],
                    "issued": {"date-parts": [[2018]]}
                }
            }]
        }),
    );
    let cits = scan_zotero_citations(session.package());
    assert_eq!(cits.len(), 1);
    assert_eq!(
        cits[0].story,
        rocx_store::StoryScope::NotesPart {
            note_kind: rocx_store::NoteKind::Footnote
        }
    );
    assert_eq!(cits[0].cluster.note_index, 1);

    // Offline co-author refresh succeeds using embedded itemData
    let ref_out = exec(
        &mut session,
        "zotero.refresh",
        json!({ "offlineOnly": true }),
    );
    assert_eq!(ref_out["updatedCount"], 1);
}

#[test]
fn chunked_prefs_privacy_scrub_unlink_undo_and_odt_round_trip() {
    let mut session = blank_session();
    let long_style = format!("http://www.zotero.org/styles/{}", "a".repeat(260));
    exec(
        &mut session,
        "zotero.setDocumentPrefs",
        json!({ "styleId": long_style, "locale": "en-US", "reformat": false }),
    );
    exec(
        &mut session,
        "zotero.insertCitation",
        json!({
            "items": [{
                "id": 1,
                "uris": ["http://zotero.org/users/0/items/ODT1"],
                "itemData": {
                    "id": "ODT1",
                    "type": "book",
                    "title": "ODT Fidelity",
                    "author": [{"family": "Knuth", "given": "Donald"}],
                    "issued": {"date-parts": [[1997]]}
                }
            }]
        }),
    );

    // Chunked ZOTERO_PREF_1..N (> 255 UTF-16 code units)
    let pref_props: Vec<_> = read_custom_properties(session.package())
        .into_iter()
        .filter(|p| rocx_store::is_zotero_pref_property_name(&p.name))
        .collect();
    assert!(pref_props.len() >= 2, "expected chunked ZOTERO_PREF_1..N");

    // Privacy scrub with preserveZoteroPrefs: true keeps ZOTERO_PREF_*
    exec(
        &mut session,
        "privacy.stripMetadata",
        json!({ "stripCustomProperties": true, "preserveZoteroPrefs": true }),
    );
    assert!(read_zotero_document_prefs(session.package()).is_some());

    // ODT round-trip preserves Zotero prefs and citation
    let odt = export_document_to_odt(
        &ExportContext {
            package: session.package(),
            layout: None,
            fonts: None,
        },
        &ExportOptions::default(),
    )
    .expect("export odt");
    let re_pkg = import_odt_to_package(&odt.bytes, &ImportOptions::default()).expect("import odt");
    assert_eq!(scan_zotero_citations(&re_pkg.package).len(), 1);
    assert!(read_zotero_document_prefs(&re_pkg.package).is_some());

    // Unlink removes live fields and prefs; edit.undo restores them
    let unlinked = exec(&mut session, "zotero.unlinkCitations", json!({}));
    assert_eq!(unlinked["unlinked"], true);
    assert!(scan_zotero_citations(session.package()).is_empty());
    assert!(read_zotero_document_prefs(session.package()).is_none());

    exec(&mut session, "edit.undo", json!({}));
    exec(&mut session, "edit.undo", json!({}));
    assert_eq!(scan_zotero_citations(session.package()).len(), 1);
    assert!(read_zotero_document_prefs(session.package()).is_some());

    // Re-unlink so subsequent privacy scrub tests a clean state
    exec(&mut session, "zotero.unlinkCitations", json!({}));
    assert!(scan_zotero_citations(session.package()).is_empty());

    // Privacy scrub with preserveZoteroPrefs: false strips newly added ZOTERO_PREF_*
    exec(
        &mut session,
        "zotero.setDocumentPrefs",
        json!({ "styleId": "http://www.zotero.org/styles/apa", "reformat": false }),
    );
    assert!(read_zotero_document_prefs(session.package()).is_some());
    exec(
        &mut session,
        "privacy.stripMetadata",
        json!({ "stripCustomProperties": true, "preserveZoteroPrefs": false }),
    );
    assert!(read_zotero_document_prefs(session.package()).is_none());
}
