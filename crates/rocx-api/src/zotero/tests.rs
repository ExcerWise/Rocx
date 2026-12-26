use serde_json::json;

use crate::{ApiConfig, DocxClient};

#[test]
fn zotero_helpers_report_blank_and_cited_documents() {
    let mut client = DocxClient::new_blank(ApiConfig::default()).expect("blank client");
    let empty_summary = client.zotero_document_summary().expect("empty summary");
    assert!(!empty_summary.has_prefs);
    assert_eq!(empty_summary.citation_count, 0);
    assert!(!empty_summary.has_bibliography);
    assert!(client.zotero_document_citations().unwrap().is_empty());

    client
        .execute_json(
            "zotero.insertCitation",
            json!({
                "items": [{
                    "id": 1,
                    "uris": ["http://zotero.org/users/0/items/APIKEY1"],
                    "itemData": {
                        "id": "APIKEY1",
                        "type": "book",
                        "title": "API Test Book",
                        "author": [{"family": "Turing", "given": "Alan"}],
                        "issued": {"date-parts": [[1950]]}
                    }
                }]
            }),
        )
        .expect("insert citation");

    let cited_summary = client.zotero_document_summary().expect("cited summary");
    assert!(cited_summary.has_prefs);
    assert_eq!(cited_summary.citation_count, 1);
    assert!(cited_summary.style_id.is_some());
    assert_eq!(client.zotero_document_citations().unwrap().len(), 1);
    assert_eq!(client.zotero_refresh(true).unwrap(), 1);
    assert!(client.zotero_unlink_citations().unwrap());
    assert_eq!(
        client.zotero_document_summary().unwrap().citation_count,
        0
    );
}
