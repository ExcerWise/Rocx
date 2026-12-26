use rocx_contracts::ZoteroConnectionState;
use serde_json::json;

use super::*;
use crate::policy::SessionPolicy;

#[test]
fn zotero_insert_edit_bib_refresh_unlink_and_ooxml_bridge() {
    let mut session = blank_session();
    let sample_item = json!({
        "id": 1,
        "uris": ["http://zotero.org/users/0/items/KNUTH97"],
        "itemData": {
            "id": "KNUTH97",
            "type": "book",
            "title": "The Art of Computer Programming",
            "author": [{"family": "Knuth", "given": "Donald"}],
            "issued": {"date-parts": [[1997]]},
            "publisher": "Addison-Wesley"
        }
    });

    // Insert citation
    let ins = exec(
        &mut session,
        "zotero.insertCitation",
        json!({ "items": [sample_item] }),
    )
    .unwrap();
    assert!(ins.changed);
    assert!(ins.data["formatted"].as_str().unwrap().contains("Knuth"));

    // List document citations
    let listed = exec(&mut session, "zotero.listDocumentCitations", json!({})).unwrap();
    assert_eq!(listed.data["citationCount"], 1);
    let begin_id = listed.data["citations"][0]["beginFldCharId"]
        .as_u64()
        .unwrap();

    // Edit citation with locator
    let edited = exec(
        &mut session,
        "zotero.editCitation",
        json!({
            "beginFldCharId": begin_id,
            "items": [{
                "id": 1,
                "uris": ["http://zotero.org/users/0/items/KNUTH97"],
                "locator": "42",
                "label": "page",
                "itemData": {
                    "id": "KNUTH97",
                    "type": "book",
                    "title": "The Art of Computer Programming",
                    "author": [{"family": "Knuth", "given": "Donald"}],
                    "issued": {"date-parts": [[1997]]}
                }
            }]
        }),
    )
    .unwrap();
    assert!(edited.data["formatted"].as_str().unwrap().contains("p. 42"));

    // Insert bibliography
    let bib = exec(&mut session, "zotero.insertBibliography", json!({})).unwrap();
    assert_eq!(bib.data["entryCount"], 1);

    // Switch style to IEEE and confirm refresh reformats to [1]
    let prefs = exec(
        &mut session,
        "zotero.setDocumentPrefs",
        json!({ "styleId": "http://www.zotero.org/styles/ieee", "reformat": true }),
    )
    .unwrap();
    assert_eq!(prefs.data["reformatted"], 2);

    let after_ieee = exec(&mut session, "zotero.listDocumentCitations", json!({})).unwrap();
    assert_eq!(
        after_ieee.data["citations"][0]["cluster"]["plainCitation"],
        "[1, p. 42]"
    );

    // Bridge to native OOXML <b:Sources>
    let bridge = exec(
        &mut session,
        "zotero.importToOoxmlSources",
        json!({
            "items": [{
                "id": "KNUTH97",
                "type": "book",
                "title": "TAOCP",
                "author": [{"family": "Knuth", "given": "Donald"}],
                "issued": {"date-parts": [[1997]]}
            }]
        }),
    )
    .unwrap();
    assert_eq!(bridge.data["importedTags"][0], "KNUTH97");

    // Offline refresh
    let refreshed = exec(
        &mut session,
        "zotero.refresh",
        json!({ "offlineOnly": true }),
    )
    .unwrap();
    assert_eq!(refreshed.data["updatedCount"], 2);

    // Unlink strips Zotero fields and prefs
    let unlinked = exec(&mut session, "zotero.unlinkCitations", json!({})).unwrap();
    assert_eq!(unlinked.data["unlinked"], true);

    let final_list = exec(&mut session, "zotero.listDocumentCitations", json!({})).unwrap();
    assert_eq!(final_list.data["citationCount"], 0);
    assert_eq!(final_list.data["hasBibliography"], false);
    assert!(final_list.data["prefs"].is_null());
}

#[test]
fn zotero_policy_blocks_web_api_status_and_search() {
    let mut session = blank_session();
    let mut cfg = session.zotero_config().clone();
    cfg.enabled = true;
    cfg.mode = rocx_contracts::ZoteroConnectionMode::WebApi;
    cfg.web_user_id = "123".to_owned();
    session.set_zotero_config(cfg);
    session.set_policy(SessionPolicy {
        block_external_network: true,
        ..SessionPolicy::default()
    });

    let status = exec(&mut session, "zotero.status", json!({})).unwrap();
    let state: ZoteroConnectionState =
        serde_json::from_value(status.data["state"].clone()).unwrap();
    assert_eq!(state, ZoteroConnectionState::BlockedByPolicy);

    let err = exec(
        &mut session,
        "zotero.search",
        json!({ "query": "test", "includeDocumentCache": false }),
    );
    assert!(err.is_err());
}

#[test]
fn zotero_slots_are_registered_in_ribbon_and_classic() {
    let ribbon_refs = crate::slots::RIBBON_TABS
        .iter()
        .find(|t| t.id == "references")
        .expect("references tab");
    let zgroup = ribbon_refs
        .groups
        .iter()
        .find(|g| g.id == "references.zotero")
        .expect("references.zotero group");
    assert!(zgroup.slots.contains(&"zotero.addEditCitation"));
    assert!(zgroup.slots.contains(&"zotero.insertBibliography"));
    assert!(zgroup.slots.contains(&"zotero.refresh"));
    assert!(zgroup.slots.contains(&"zotero.documentPrefs"));
    assert!(zgroup.slots.contains(&"zotero.unlinkCitations"));
    assert!(zgroup.slots.contains(&"zotero.togglePane"));
}

#[test]
fn zotero_configure_validates_and_never_echoes_api_key() {
    let mut session = blank_session();
    let res = exec(
        &mut session,
        "zotero.configure",
        json!({
            "enabled": true,
            "mode": "webApi",
            "webUserId": "9988",
            "apiKey": "super-secret-zotero-key"
        }),
    )
    .unwrap();
    assert_eq!(res.data["enabled"], true);
    assert_eq!(res.data["hasApiKey"], true);
    assert!(!res.data.to_string().contains("super-secret-zotero-key"));
    assert_eq!(
        session.zotero_api_key().unwrap().as_str(),
        "super-secret-zotero-key"
    );

    let bad = exec(
        &mut session,
        "zotero.configure",
        json!({ "localEndpoint": "ftp://invalid.example" }),
    );
    assert!(bad.is_err());

    let cleared = exec(
        &mut session,
        "zotero.configure",
        json!({ "clearApiKey": true }),
    )
    .unwrap();
    assert_eq!(cleared.data["hasApiKey"], false);
    assert!(session.zotero_api_key().is_none());
}
