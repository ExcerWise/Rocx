use std::collections::BTreeMap;

use rocx_contracts::{
    ZoteroBibOptions, ZoteroCitationCluster, ZoteroCitationItem, ZoteroConfig,
    ZoteroDocumentPrefs,
};
use serde_json::json;

use super::{RefreshSnapshot, build_refresh_payload, is_refresh_result_current};

#[test]
fn stale_generation_or_doc_id_mismatch_is_rejected() {
    assert!(is_refresh_result_current("doc-1", "doc-1", 4, 4));
    assert!(!is_refresh_result_current("doc-1", "doc-2", 4, 4));
    assert!(!is_refresh_result_current("doc-1", "doc-1", 3, 4));
}

#[test]
fn build_refresh_payload_applies_fresh_items_and_bibliography() {
    let cluster = ZoteroCitationCluster {
        citation_id: "c1".to_owned(),
        citation_items: vec![ZoteroCitationItem {
            id: json!(1),
            uris: vec!["http://zotero.org/users/0/items/KEY1".to_owned()],
            item_data: json!({
                "id": "KEY1",
                "type": "book",
                "title": "Old Title",
                "author": [{"family": "Smith", "given": "Ada"}],
                "issued": {"date-parts": [[2020]]}
            }),
            ..ZoteroCitationItem::default()
        }],
        ..ZoteroCitationCluster::default()
    };
    let mut fresh = BTreeMap::new();
    fresh.insert(
        "KEY1".to_owned(),
        json!({
            "id": "KEY1",
            "type": "book",
            "title": "Updated Title",
            "author": [{"family": "Smith", "given": "Ada"}],
            "issued": {"date-parts": [[2025]]}
        }),
    );

    let snap = RefreshSnapshot {
        doc_id: "doc-a".to_owned(),
        generation: 7,
        config: ZoteroConfig::default(),
        api_key: None,
        block_external_network: true,
        profile_dir: None,
        prefs: ZoteroDocumentPrefs {
            style_id: "http://www.zotero.org/styles/apa".to_owned(),
            locale: "en-US".to_owned(),
            ..ZoteroDocumentPrefs::default()
        },
        citations: vec![(101, cluster)],
        bib_options: Some(ZoteroBibOptions::default()),
        offline_only: true,
    };

    let commit = build_refresh_payload(snap, &fresh).expect("refresh payload");
    assert_eq!(commit.doc_id, "doc-a");
    assert_eq!(commit.generation, 7);
    assert_eq!(commit.updated_count, 2);
    assert_eq!(commit.payload["citations"][0]["beginFldCharId"], 101);
    assert!(
        commit.payload["citations"][0]["instruction"]
            .as_str()
            .unwrap()
            .contains("Updated Title")
    );
    assert!(commit.payload["bibliography"].is_array());
}
