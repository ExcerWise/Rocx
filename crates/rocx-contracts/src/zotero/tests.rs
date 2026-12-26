use serde_json::json;

use super::*;

#[test]
fn zotero_config_default_and_validation() {
    let cfg = ZoteroConfig::default();

    assert!(!cfg.enabled);
    assert_eq!(cfg.mode, ZoteroConnectionMode::Local);
    assert_eq!(cfg.local_endpoint, ZOTERO_DEFAULT_LOCAL_ENDPOINT);
    assert_eq!(cfg.timeout_ms, ZOTERO_DEFAULT_TIMEOUT_MS);
    assert!(cfg.auto_refresh_on_insert);
    assert!(cfg.validate().is_ok());

    let mut bad_timeout = cfg.clone();
    bad_timeout.timeout_ms = 100;
    assert!(bad_timeout.validate().is_err());

    let mut bad_scheme = cfg.clone();
    bad_scheme.local_endpoint = "https://127.0.0.1:23119".to_owned();
    assert!(bad_scheme.validate().is_err());

    let mut bad_host = cfg.clone();
    bad_host.local_endpoint = "http:///api".to_owned();
    assert!(bad_host.validate().is_err());

    let mut bad_space = cfg.clone();
    bad_space.local_endpoint = "http://127.0.0.1:23119/bad path".to_owned();
    assert!(bad_space.validate().is_err());

    let mut bad_uid = cfg;
    bad_uid.web_user_id = "abc123".to_owned();
    assert!(bad_uid.validate().is_err());
}

#[test]
fn zotero_enums_round_trip() {
    for mode in ZoteroConnectionMode::ALL {
        assert_eq!(ZoteroConnectionMode::parse_str(mode.as_str()), Some(mode));
    }

    assert_eq!(ZoteroConnectionMode::parse_str("invalid"), None);
    assert_eq!(
        ZoteroNoteType::from_pref_value("0"),
        ZoteroNoteType::Footnotes
    );
    assert_eq!(
        ZoteroNoteType::from_pref_value("1"),
        ZoteroNoteType::Endnotes
    );
    assert_eq!(
        ZoteroNoteType::from_pref_value("endnotes"),
        ZoteroNoteType::Endnotes
    );

    for label in ZoteroLocatorLabel::ALL {
        assert_eq!(
            ZoteroLocatorLabel::from_csl_str(label.as_csl_str()),
            Some(label)
        );
    }

    assert_eq!(ZoteroLocatorLabel::from_csl_str("unknown"), None);
}

#[test]
fn zotero_serde_defaults_and_privacy_compat() {
    let cfg: ZoteroConfig = serde_json::from_str("{}").unwrap();

    assert_eq!(cfg, ZoteroConfig::default());

    let prefs: ZoteroDocumentPrefs = serde_json::from_str("{}").unwrap();

    assert_eq!(prefs.data_version, 3);
    assert_eq!(prefs.field_type, "Field");
    assert_eq!(prefs.style_id, ZOTERO_DEFAULT_STYLE_ID);

    let cluster = ZoteroCitationCluster {
        citation_id: "abc123".to_owned(),
        note_index: 0,
        formatted_citation: "(Smith, 2024)".to_owned(),
        plain_citation: "(Smith, 2024)".to_owned(),
        unsorted: false,
        citation_items: vec![ZoteroCitationItem {
            id: json!(42),
            uris: vec!["http://zotero.org/users/1/items/KEY12345".to_owned()],
            item_data: json!({"type": "book", "title": "Test"}),
            locator: Some("12-15".to_owned()),
            label: Some(ZoteroLocatorLabel::Page),
            prefix: Some("see ".to_owned()),
            suffix: None,
            suppress_author: false,
        }],
        schema: ZOTERO_CSL_CITATION_SCHEMA.to_owned(),
    };
    let encoded = serde_json::to_string(&cluster).unwrap();
    let decoded: ZoteroCitationCluster = serde_json::from_str(&encoded).unwrap();

    assert_eq!(decoded, cluster);
    assert_eq!(ZoteroStyledRun::plain("hi").text, "hi");
    assert_eq!(
        ZoteroStyledParagraph::default().style_id.as_deref(),
        Some("Bibliography")
    );
}
