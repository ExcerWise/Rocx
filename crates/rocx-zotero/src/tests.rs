use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use rocx_contracts::{
    SecretCredential, ZoteroCitationCluster, ZoteroCitationItem, ZoteroConfig,
    ZoteroConnectionMode, ZoteroConnectionState, ZoteroLocatorLabel,
};
use serde_json::json;

use crate::{
    CslStyleRegistry, ZoteroClient, ZoteroError, ZoteroHttpRequest, ZoteroHttpResponse,
    ZoteroLibraryScope, ZoteroSearchQuery, ZoteroTransport, csl_json_to_bib_source,
    format_document_citations, parse_html_bib_paragraphs, parse_html_styled_runs,
    runs_to_plain_text, style_id_to_slug, validate_request_target,
};

#[derive(Clone, Default)]
struct MockTransport {
    responses: Arc<Mutex<BTreeMap<String, Result<ZoteroHttpResponse, String>>>>,
    seen: Arc<Mutex<Vec<ZoteroHttpRequest>>>,
}

impl MockTransport {
    fn stub(&self, url_contains: &str, resp: Result<ZoteroHttpResponse, String>) {
        self.responses
            .lock()
            .unwrap()
            .insert(url_contains.to_owned(), resp);
    }

    fn seen_requests(&self) -> Vec<ZoteroHttpRequest> {
        self.seen.lock().unwrap().clone()
    }
}

impl ZoteroTransport for MockTransport {
    fn get(&self, req: &ZoteroHttpRequest) -> Result<ZoteroHttpResponse, ZoteroError> {
        validate_request_target(req)?;
        self.seen.lock().unwrap().push(req.clone());

        let guard = self.responses.lock().unwrap();

        for (needle, res) in guard.iter() {
            if req.url.contains(needle) {
                return match res {
                    Ok(r) => Ok(r.clone()),
                    Err(msg) => Err(ZoteroError::NotRunning(msg.clone())),
                };
            }
        }

        Err(ZoteroError::Http(format!("unstubbed URL: {}", req.url)))
    }
}

#[test]
fn ssrf_and_policy_guards_block_unsafe_targets() {
    let bad_local = ZoteroHttpRequest {
        url: "http://example.com:23119/api/users/0/items".to_owned(),
        headers: Vec::new(),
        timeout_ms: 5_000,
        max_bytes: 1024,
        is_local: true,
        allow_remote_local: false,
        block_external_network: false,
    };
    assert!(validate_request_target(&bad_local).is_err());

    let blocked_web = ZoteroHttpRequest {
        url: "https://api.zotero.org/users/123/items".to_owned(),
        headers: Vec::new(),
        timeout_ms: 5_000,
        max_bytes: 1024,
        is_local: false,
        allow_remote_local: false,
        block_external_network: true,
    };
    assert!(matches!(
        validate_request_target(&blocked_web),
        Err(ZoteroError::BlockedByPolicy(_))
    ));

    let wrong_host = ZoteroHttpRequest {
        url: "https://evil.example/users/123/items".to_owned(),
        headers: Vec::new(),
        timeout_ms: 5_000,
        max_bytes: 1024,
        is_local: false,
        allow_remote_local: false,
        block_external_network: false,
    };
    assert!(validate_request_target(&wrong_host).is_err());
}

#[test]
fn probe_status_distinguishes_disabled_local_api_and_connected() {
    let mock = MockTransport::default();
    mock.stub(
        "/connector/ping",
        Ok(ZoteroHttpResponse {
            status: 200,
            body: b"Zotero is running".to_vec(),
            server_version: Some("Zotero/7.0".to_owned()),
        }),
    );
    mock.stub(
        "/api/users/0/items/top",
        Ok(ZoteroHttpResponse {
            status: 403,
            body: Vec::new(),
            server_version: None,
        }),
    );

    let client = ZoteroClient::new(ZoteroConfig::default(), None, false, mock.clone());
    let status = client.probe_status();

    assert_eq!(status.state, ZoteroConnectionState::LocalApiDisabled);
    assert!(
        status
            .message
            .unwrap_or_default()
            .contains("Settings -> Advanced")
    );

    mock.stub(
        "/api/users/0/items/top",
        Ok(ZoteroHttpResponse {
            status: 200,
            body: b"[]".to_vec(),
            server_version: Some("7.0.15".to_owned()),
        }),
    );
    let ok_status = client.probe_status();

    assert_eq!(ok_status.state, ZoteroConnectionState::ConnectedLocal);
    assert_eq!(ok_status.server_version.as_deref(), Some("7.0.15"));
}

#[test]
fn search_collections_groups_and_batch_refresh() {
    let mock = MockTransport::default();
    mock.stub(
        "/api/users/0/items/top",
        Ok(ZoteroHttpResponse {
            status: 200,
            body: serde_json::to_vec(&json!([
                {
                    "key": "ABC12345",
                    "links": { "self": { "href": "https://api.zotero.org/users/99/items/ABC12345" } },
                    "csljson": {
                        "id": "ABC12345",
                        "type": "article-journal",
                        "title": "Rust Memory Safety",
                        "container-title": "Systems Journal",
                        "volume": "12",
                        "issue": "3",
                        "page": "10-25",
                        "DOI": "10.1000/rust",
                        "author": [{"family": "Doe", "given": "Jane"}],
                        "issued": {"date-parts": [[2025]]}
                    }
                }
            ]))
            .unwrap(),
            server_version: None,
        }),
    );
    mock.stub(
        "/api/users/0/collections",
        Ok(ZoteroHttpResponse {
            status: 200,
            body: serde_json::to_vec(&json!([
                { "key": "COL1", "data": { "name": "Thesis", "parentCollection": "" }, "meta": { "numItems": 5 } }
            ]))
            .unwrap(),
            server_version: None,
        }),
    );
    mock.stub(
        "/api/users/0/groups",
        Ok(ZoteroHttpResponse {
            status: 200,
            body: serde_json::to_vec(&json!([
                { "id": 77, "data": { "name": "Lab Group", "type": "Private" } }
            ]))
            .unwrap(),
            server_version: None,
        }),
    );
    mock.stub(
        "/api/users/0/items?itemKey=ABC12345",
        Ok(ZoteroHttpResponse {
            status: 200,
            body: serde_json::to_vec(&json!({
                "items": [
                    { "id": "ABC12345", "type": "article-journal", "title": "Updated Title" }
                ]
            }))
            .unwrap(),
            server_version: None,
        }),
    );

    let client = ZoteroClient::new(ZoteroConfig::default(), None, false, mock.clone());
    let items = client
        .search_items(&ZoteroSearchQuery {
            query: "Rust Memory".to_owned(),
            ..ZoteroSearchQuery::default()
        })
        .unwrap();

    assert_eq!(items.len(), 1);
    assert_eq!(items[0].key, "ABC12345");
    assert_eq!(items[0].year, "2025");
    assert_eq!(items[0].creators_display, "Doe, J.");

    let bib_source = csl_json_to_bib_source(&items[0].csl_json, "fallback").unwrap();
    assert_eq!(bib_source.tag, "ABC12345");
    assert_eq!(bib_source.year, "2025");

    let colls = client.list_collections(None).unwrap();
    assert_eq!(colls[0].name, "Thesis");

    let groups = client.list_groups().unwrap();
    assert_eq!(groups[0].id, "77");

    let fetched = client
        .fetch_items_by_keys(&ZoteroLibraryScope::MyLibrary, &["ABC12345".to_owned()])
        .unwrap();
    assert_eq!(fetched["ABC12345"]["title"], "Updated Title");

    let seen = mock.seen_requests();
    assert!(
        seen[0]
            .headers
            .iter()
            .any(|(k, v)| k == "Zotero-Allowed-Request" && v == "1")
    );
}

#[test]
fn web_api_sends_key_header_and_respects_policy_block() {
    let mock = MockTransport::default();
    mock.stub(
        "https://api.zotero.org/users/42/items/top",
        Ok(ZoteroHttpResponse {
            status: 200,
            body: b"[]".to_vec(),
            server_version: None,
        }),
    );
    let cfg = ZoteroConfig {
        enabled: true,
        mode: ZoteroConnectionMode::WebApi,
        web_user_id: "42".to_owned(),
        ..ZoteroConfig::default()
    };

    let blocked = ZoteroClient::new(
        cfg.clone(),
        Some(SecretCredential::new("secret-key")),
        true,
        mock.clone(),
    );
    assert_eq!(
        blocked.probe_status().state,
        ZoteroConnectionState::BlockedByPolicy
    );

    let allowed = ZoteroClient::new(
        cfg,
        Some(SecretCredential::new("secret-key")),
        false,
        mock.clone(),
    );
    assert_eq!(
        allowed.probe_status().state,
        ZoteroConnectionState::ConnectedWebApi
    );
    assert!(
        mock.seen_requests()[0]
            .headers
            .iter()
            .any(|(k, v)| k == "Zotero-API-Key" && v == "secret-key")
    );
}

#[test]
fn builtin_fallback_formats_clusters_ieee_and_bibliography() {
    let registry = CslStyleRegistry::new(None, None);
    let c1 = ZoteroCitationCluster {
        citation_id: "c1".to_owned(),
        citation_items: vec![ZoteroCitationItem {
            id: json!(1),
            uris: vec!["http://zotero.org/users/0/items/K1".to_owned()],
            item_data: json!({
                "id": "K1",
                "type": "book",
                "title": "Alpha Book",
                "author": [{"family": "Alpha", "given": "Alice"}],
                "issued": {"date-parts": [[2020]]},
                "publisher": "Acme Press"
            }),
            locator: Some("12".to_owned()),
            label: Some(ZoteroLocatorLabel::Page),
            prefix: Some("see ".to_owned()),
            ..ZoteroCitationItem::default()
        }],
        ..ZoteroCitationCluster::default()
    };
    let c2 = ZoteroCitationCluster {
        citation_id: "c2".to_owned(),
        citation_items: vec![ZoteroCitationItem {
            id: json!(2),
            uris: vec!["http://zotero.org/users/0/items/K2".to_owned()],
            item_data: json!({
                "id": "K2",
                "type": "article-journal",
                "title": "Beta Paper",
                "container-title": "Beta Journal",
                "author": [{"family": "Beta", "given": "Bob"}],
                "issued": {"date-parts": [[2024]]},
                "DOI": "10.1000/beta"
            }),
            ..ZoteroCitationItem::default()
        }],
        ..ZoteroCitationCluster::default()
    };

    let apa = registry.resolve_style("http://www.zotero.org/styles/apa", "en-US");
    let apa_out =
        format_document_citations(&[c1.clone(), c2.clone()], None, &apa, "en-US").unwrap();
    assert!(apa_out.cluster_plain[0].contains("see Alpha, 2020, p. 12"));
    assert_eq!(apa_out.bibliography.len(), 2);
    assert!(apa_out.bibliography[0].runs.iter().any(|r| r.italic));

    let ieee = registry.resolve_style("http://www.zotero.org/styles/ieee", "en-US");
    let ieee_out = format_document_citations(&[c2, c1], None, &ieee, "en-US").unwrap();
    assert_eq!(ieee_out.cluster_plain[0], "[1]");
    assert!(ieee_out.cluster_plain[1].starts_with("[2"));
}

#[test]
fn html_runs_parser_sanitizes_scripts_and_links() {
    let runs = parse_html_styled_runs(
        r#"<i>Journal</i> <script>alert(1)</script><b>2024</b> <a href="javascript:bad()">x</a> <a href="https://doi.org/10.1/a">DOI</a>"#,
    );
    let plain = runs_to_plain_text(&runs);

    assert!(!plain.contains("alert"));
    assert!(runs.iter().any(|r| r.italic && r.text == "Journal"));
    assert!(runs.iter().any(|r| r.bold && r.text == "2024"));
    assert!(
        runs.iter()
            .all(|r| r.hyperlink_url.as_deref() != Some("javascript:bad()"))
    );
    assert!(
        runs.iter()
            .any(|r| r.hyperlink_url.as_deref() == Some("https://doi.org/10.1/a"))
    );

    let bib_paras = parse_html_bib_paragraphs(
        r#"<div class="csl-entry">Smith (2024). <i>Title</i>.</div><div class="csl-entry">Jones (2023).</div>"#,
    );
    assert_eq!(bib_paras.len(), 2);
    assert_eq!(style_id_to_slug("http://www.zotero.org/styles/apa"), "apa");
}

#[test]
fn hayagriva_formats_inline_csl_in_text_and_note_styles() {
    let dir = std::env::temp_dir().join(format!("rocx_zotero_csl_test_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    let in_text_csl = r#"<?xml version="1.0" encoding="utf-8"?>
<style xmlns="http://purl.org/net/xbiblio/csl" class="in-text" version="1.0">
  <info>
    <title>Minimal Author Year</title>
    <id>http://www.zotero.org/styles/minimal-author-year</id>
  </info>
  <citation>
    <layout prefix="(" suffix=")" delimiter="; ">
      <group delimiter=", ">
        <names variable="author"><name form="short"/></names>
        <date variable="issued"><date-part name="year"/></date>
        <text variable="locator" prefix="p. "/>
      </group>
    </layout>
  </citation>
  <bibliography>
    <layout suffix=".">
      <group delimiter=". ">
        <names variable="author"><name name-as-sort-order="all"/></names>
        <text variable="title" font-style="italic"/>
        <text variable="container-title"/>
        <text variable="DOI" prefix="https://doi.org/"/>
      </group>
    </layout>
  </bibliography>
</style>"#;

    let note_csl = r#"<?xml version="1.0" encoding="utf-8"?>
<style xmlns="http://purl.org/net/xbiblio/csl" class="note" version="1.0">
  <info>
    <title>Minimal Note Style</title>
    <id>http://www.zotero.org/styles/minimal-note</id>
  </info>
  <citation>
    <layout suffix=".">
      <group delimiter=", ">
        <names variable="author"><name/></names>
        <text variable="title" font-style="italic"/>
        <text variable="locator" prefix="p. "/>
      </group>
    </layout>
  </citation>
  <bibliography>
    <layout suffix=".">
      <group delimiter=". ">
        <names variable="author"><name/></names>
        <text variable="title"/>
      </group>
    </layout>
  </bibliography>
</style>"#;

    let registry = CslStyleRegistry::new(None, Some(&dir));
    let imported_in_text = registry.import_csl_xml(in_text_csl).unwrap();
    let imported_note = registry.import_csl_xml(note_csl).unwrap();

    assert_eq!(
        imported_in_text.id,
        "http://www.zotero.org/styles/minimal-author-year"
    );
    assert_eq!(
        imported_note.id,
        "http://www.zotero.org/styles/minimal-note"
    );
    assert!(!imported_in_text.is_note_style);
    assert!(imported_note.is_note_style);

    let cluster = ZoteroCitationCluster {
        citation_id: "h1".to_owned(),
        citation_items: vec![ZoteroCitationItem {
            id: json!(1),
            uris: vec!["http://zotero.org/users/0/items/HAY1".to_owned()],
            locator: Some("18".to_owned()),
            label: Some(ZoteroLocatorLabel::Page),
            item_data: json!({
                "id": "HAY1",
                "type": "article-journal",
                "title": "Structured Citations",
                "container-title": "Journal of Docs",
                "volume": "4",
                "issue": "2",
                "page": "10-22",
                "DOI": "10.1234/docs.42",
                "author": [
                    {"family": "Lovelace", "given": "Ada"},
                    {"family": "Babbage", "given": "Charles"}
                ],
                "issued": {"date-parts": [[2025, 3, 15]]}
            }),
            ..ZoteroCitationItem::default()
        }],
        ..ZoteroCitationCluster::default()
    };

    let in_text_style = registry.resolve_style(&imported_in_text.id, "en-US");
    assert!(!in_text_style.is_note_style());
    let in_text_out = format_document_citations(
        std::slice::from_ref(&cluster),
        None,
        &in_text_style,
        "en-US",
    )
    .unwrap();
    assert!(in_text_out.cluster_plain[0].contains("Lovelace"));
    assert!(in_text_out.cluster_plain[0].contains("2025"));
    assert_eq!(in_text_out.bibliography.len(), 1);
    assert!(
        in_text_out.bibliography[0]
            .runs
            .iter()
            .any(|r| r.italic && r.text.contains("Structured Citations"))
    );

    let note_style = registry.resolve_style(&imported_note.id, "en-US");
    assert!(note_style.is_note_style());
    let note_out =
        format_document_citations(std::slice::from_ref(&cluster), None, &note_style, "en-US")
            .unwrap();
    assert!(note_out.cluster_plain[0].contains("Structured Citations"));

    assert!(
        registry
            .resolve_style(
                "http://www.zotero.org/styles/chicago-note-bibliography",
                "en-US"
            )
            .is_note_style()
    );
    assert!(
        !registry
            .resolve_style("http://www.zotero.org/styles/chicago-author-date", "en-US")
            .is_note_style()
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn transport_validation_and_loopback_ureq_paths() {
    use std::io::{Read, Write};
    use std::net::TcpListener;

    let base_req = |url: &str, is_local: bool| ZoteroHttpRequest {
        url: url.to_owned(),
        headers: vec![("Zotero-Allowed-Request".to_owned(), "1".to_owned())],
        timeout_ms: 2_000,
        max_bytes: 128,
        is_local,
        allow_remote_local: false,
        block_external_network: false,
    };

    assert!(validate_request_target(&base_req("http://[::1]:23119/connector/ping", true)).is_ok());
    assert!(
        validate_request_target(&base_req("http://localhost:23119/connector/ping", true)).is_ok()
    );
    assert!(
        validate_request_target(&base_req(
            "http://user@127.0.0.1:23119/connector/ping",
            true
        ))
        .is_err()
    );

    let mut allowed_remote = base_req("http://192.0.2.10:23119/connector/ping", true);
    assert!(validate_request_target(&allowed_remote).is_err());
    allowed_remote.allow_remote_local = true;
    assert!(validate_request_target(&allowed_remote).is_ok());
    allowed_remote.block_external_network = true;
    assert!(matches!(
        validate_request_target(&allowed_remote),
        Err(ZoteroError::BlockedByPolicy(_))
    ));

    assert!(validate_request_target(&base_req("https://www.zotero.org/styles/apa", false)).is_ok());
    assert!(
        validate_request_target(&base_req("https://api.zotero.org/users/1/items", false)).is_ok()
    );

    let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
    let addr = listener.local_addr().expect("local addr");
    let handle = std::thread::spawn(move || {
        for i in 0..2 {
            let (mut stream, _) = listener.accept().expect("accept");
            let mut buf = [0u8; 1024];
            let _ = stream.read(&mut buf);
            let body = if i == 0 {
                "Zotero is running".to_owned()
            } else {
                "x".repeat(256)
            };
            let resp = format!(
                "HTTP/1.1 200 OK\r\nZotero-Server-Version: 7.0.1\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(resp.as_bytes());
        }
    });

    let transport = crate::UreqZoteroTransport::new();
    let ok_resp = transport
        .get(&base_req(&format!("http://{addr}/connector/ping"), true))
        .expect("loopback ok");
    assert_eq!(ok_resp.status, 200);
    assert_eq!(ok_resp.server_version.as_deref(), Some("7.0.1"));
    assert_eq!(ok_resp.body, b"Zotero is running");

    let too_big = transport.get(&base_req(&format!("http://{addr}/big"), true));
    assert!(matches!(too_big, Err(ZoteroError::SizeLimit(_))));
    handle.join().expect("server thread");

    let closed_listener = TcpListener::bind("127.0.0.1:0").expect("bind closed");
    let closed_addr = closed_listener.local_addr().expect("closed addr");
    drop(closed_listener);
    let refused = transport.get(&base_req(
        &format!("http://{closed_addr}/connector/ping"),
        true,
    ));
    assert!(matches!(
        refused,
        Err(ZoteroError::NotRunning(_)) | Err(ZoteroError::Http(_))
    ));
}

#[test]
fn csl_json_year_creators_and_items_parsing() {
    use crate::{
        extract_csl_year, format_csl_creators_display, parse_zotero_items_response,
        zotero_data_to_csl_json,
    };

    assert_eq!(
        extract_csl_year(&json!({ "issued": { "date-parts": [[2021]] } })),
        "2021"
    );
    assert_eq!(
        extract_csl_year(&json!({ "issued": { "date-parts": [["1999"]] } })),
        "1999"
    );
    assert_eq!(
        extract_csl_year(&json!({ "issued": { "literal": "Spring 2017 ed." } })),
        "2017"
    );
    assert_eq!(extract_csl_year(&json!({})), "");

    assert_eq!(format_csl_creators_display(&json!({})), "");
    assert_eq!(
        format_csl_creators_display(&json!({ "author": [{ "literal": "W3C" }] })),
        "W3C"
    );
    assert_eq!(
        format_csl_creators_display(&json!({ "editor": [{ "family": "Solo" }] })),
        "Solo"
    );
    assert_eq!(
        format_csl_creators_display(&json!({ "author": [{ "given": "Cher" }] })),
        "Cher"
    );
    assert_eq!(
        format_csl_creators_display(&json!({
            "author": [
                { "family": "Ada", "given": "A" },
                { "family": "Bob", "given": "B" }
            ]
        })),
        "Ada, A. & Bob, B."
    );
    assert_eq!(
        format_csl_creators_display(&json!({
            "author": [
                { "family": "Ada", "given": "A" },
                { "family": "Bob", "given": "B" },
                { "family": "Cal", "given": "C" }
            ]
        })),
        "Ada, A. et al."
    );

    let items_obj = serde_json::to_vec(&json!({
        "items": [{
            "id": "OBJ1",
            "type": "book",
            "title": "Object Form",
            "publisher": "Press",
            "DOI": "10.1/obj"
        }]
    }))
    .unwrap();
    let parsed_obj = parse_zotero_items_response(&items_obj).unwrap();
    assert_eq!(parsed_obj.len(), 1);
    assert_eq!(parsed_obj[0].container_title, "Press");
    assert_eq!(parsed_obj[0].doi.as_deref(), Some("10.1/obj"));

    let raw_items = serde_json::to_vec(&json!([
        {
            "key": "ATT1",
            "csljson": { "id": "ATT1", "type": "attachment", "title": "PDF" },
            "data": { "key": "ATT1", "itemType": "attachment", "title": "PDF" }
        },
        {
            "key": "DATA1",
            "links": { "self": { "href": "https://api.zotero.org/users/9/items/DATA1" } },
            "data": {
                "key": "DATA1",
                "itemType": "journalArticle",
                "title": "Raw Data",
                "publicationTitle": "J. Test",
                "date": "May 2023",
                "creators": [
                    { "name": "OrgName" },
                    { "lastName": "Lovelace", "firstName": "Ada" }
                ]
            }
        }
    ]))
    .unwrap();
    let parsed_raw = parse_zotero_items_response(&raw_items).unwrap();
    assert_eq!(parsed_raw.len(), 1);
    assert_eq!(parsed_raw[0].uri, "http://zotero.org/users/9/items/DATA1");
    assert_eq!(parsed_raw[0].year, "2023");
    assert!(parse_zotero_items_response(b"{bad").is_err());
    assert!(parse_zotero_items_response(b"42").is_err());

    for ztype in [
        "journalArticle",
        "magazineArticle",
        "newspaperArticle",
        "book",
        "bookSection",
        "conferencePaper",
        "thesis",
        "report",
        "webpage",
        "patent",
        "case",
        "film",
        "interview",
        "computerProgram",
        "dataset",
        "unknownType",
    ] {
        let converted = zotero_data_to_csl_json(&json!({
            "key": "K1",
            "itemType": ztype,
            "date": "n.d.",
            "title": "T"
        }));
        assert!(converted.get("type").is_some());
    }
    assert_eq!(zotero_data_to_csl_json(&json!("not-an-object")), json!({}));
}

#[test]
fn csl_json_collections_groups_and_bib_source_mapping() {
    use crate::{parse_csljson_map, parse_zotero_collections, parse_zotero_groups};

    let cmap_arr = parse_csljson_map(br#"[{"id":"A1"},{"id":2}]"#).unwrap();
    assert_eq!(cmap_arr.len(), 2);
    assert!(parse_csljson_map(br#"{"nope":1}"#).is_err());

    let colls = parse_zotero_collections(
        br#"[{"key":"C1","data":{"name":"Papers","parentCollection":"P0"},"meta":{"numItems":7}},{"key":"","data":{"name":"Skip"}}]"#,
    )
    .unwrap();
    assert_eq!(colls.len(), 1);
    assert_eq!(colls[0].parent_key.as_deref(), Some("P0"));
    assert_eq!(colls[0].item_count, Some(7));
    assert!(parse_zotero_collections(b"bad").is_err());

    let groups = parse_zotero_groups(
        br#"[{"id":12,"data":{"name":"Lab","type":"Private"}},{"id":"34","data":{"name":"Open","type":"Public"}}]"#,
    )
    .unwrap();
    assert_eq!(groups.len(), 2);
    assert!(parse_zotero_groups(b"bad").is_err());

    for ctype in [
        "article-journal",
        "article-magazine",
        "book",
        "chapter",
        "paper-conference",
        "report",
        "webpage",
        "patent",
        "legal_case",
        "motion_picture",
        "interview",
        "software",
        "song",
        "graphic",
        "other",
    ] {
        let src = csl_json_to_bib_source(
            &json!({
                "id": "  ",
                "type": ctype,
                "title": "Line 1\nLine 2",
                "author": [{ "literal": "IEEE" }, { "family": "Knuth", "given": "Donald" }],
                "URL": "javascript:alert(1)"
            }),
            "fallback\"tag",
        )
        .unwrap();
        assert_eq!(src.tag, "fallbacktag");
        assert!(src.url.is_empty());
    }
    assert!(csl_json_to_bib_source(&json!([]), "fb").is_err());
}

#[test]
fn client_probe_auto_fallback_group_search_and_http_error_mapping() {
    let ok = |status: u16, body: &str| {
        Ok(ZoteroHttpResponse {
            status,
            body: body.as_bytes().to_vec(),
            server_version: Some("7.0".to_owned()),
        })
    };

    // Local error states
    let mock_ping_500 = MockTransport::default();
    mock_ping_500.stub("/connector/ping", ok(500, ""));
    let client_500 = ZoteroClient::new(ZoteroConfig::default(), None, false, mock_ping_500);
    assert_eq!(
        client_500.probe_status().state,
        ZoteroConnectionState::OfflineError
    );

    let mock_api_500 = MockTransport::default();
    mock_api_500.stub("/connector/ping", ok(200, "ok"));
    mock_api_500.stub("/api/users/0/items/top", ok(500, ""));
    let client_api_500 = ZoteroClient::new(ZoteroConfig::default(), None, false, mock_api_500);
    assert_eq!(
        client_api_500.probe_status().state,
        ZoteroConnectionState::OfflineError
    );

    let mock_down = MockTransport::default();
    mock_down.stub("/connector/ping", Err("Connection refused".to_owned()));
    let client_down = ZoteroClient::new(ZoteroConfig::default(), None, false, mock_down.clone());
    assert_eq!(
        client_down.probe_status().state,
        ZoteroConnectionState::ZoteroNotRunning
    );

    // Auto fallback to Web API when local is down and web_user_id is set
    mock_down.stub("api.zotero.org/users/77/items/top", ok(200, "[]"));
    let auto_cfg = ZoteroConfig {
        mode: ZoteroConnectionMode::Auto,
        web_user_id: "77".to_owned(),
        ..ZoteroConfig::default()
    };
    let auto_client = ZoteroClient::new(
        auto_cfg.clone(),
        Some(SecretCredential::new("k".to_owned())),
        false,
        mock_down.clone(),
    );
    assert_eq!(
        auto_client.probe_status().state,
        ZoteroConnectionState::ConnectedWebApi
    );

    let auto_blocked = ZoteroClient::new(auto_cfg, None, true, mock_down);
    assert_eq!(
        auto_blocked.probe_status().state,
        ZoteroConnectionState::ZoteroNotRunning
    );

    // Web API auth failure & bad user id
    let web_cfg = ZoteroConfig {
        mode: ZoteroConnectionMode::WebApi,
        web_user_id: "abc".to_owned(),
        ..ZoteroConfig::default()
    };
    let bad_uid = ZoteroClient::new(web_cfg, None, false, MockTransport::default());
    assert_eq!(
        bad_uid.probe_status().state,
        ZoteroConnectionState::WebApiAuthFailed
    );

    let mock_401 = MockTransport::default();
    mock_401.stub("api.zotero.org/users/9/items/top", ok(401, ""));
    let web_401_cfg = ZoteroConfig {
        mode: ZoteroConnectionMode::WebApi,
        web_user_id: "9".to_owned(),
        ..ZoteroConfig::default()
    };
    let c401 = ZoteroClient::new(web_401_cfg.clone(), None, false, mock_401);
    assert_eq!(
        c401.probe_status().state,
        ZoteroConnectionState::WebApiAuthFailed
    );
    assert!(matches!(
        c401.search_items(&ZoteroSearchQuery::default()),
        Err(ZoteroError::Unauthorized(_))
    ));

    // Group search, collection path, everything mode, invalid group id, 429, multi-batch fetch
    let mock_grp = MockTransport::default();
    mock_grp.stub("/groups/42/collections/C1/items/top", ok(429, ""));
    mock_grp.stub(
        "/groups/42/collections?limit=",
        ok(200, r#"[{"key":"C1","data":{"name":"Shared"}}]"#),
    );
    mock_grp.stub(
        "/groups/42/items",
        ok(200, r#"[{"id":"K1","type":"book","title":"T"}]"#),
    );
    let grp_client = ZoteroClient::new(ZoteroConfig::default(), None, false, mock_grp.clone());
    assert!(matches!(
        grp_client.search_items(&ZoteroSearchQuery {
            query: "a b".to_owned(),
            everything: true,
            collection_key: Some("C1".to_owned()),
            library: ZoteroLibraryScope::Group("42".to_owned()),
            start: 0,
            limit: 10,
        }),
        Err(ZoteroError::RateLimited)
    ));
    assert!(grp_client.list_collections(Some("bad")).is_err());
    assert_eq!(grp_client.list_collections(Some("42")).unwrap().len(), 1);
    assert!(
        grp_client
            .fetch_items_by_keys(&ZoteroLibraryScope::MyLibrary, &[])
            .unwrap()
            .is_empty()
    );
    let many_keys: Vec<String> = (0..55).map(|i| format!("K{i}")).collect();
    let fetched = grp_client
        .fetch_items_by_keys(&ZoteroLibraryScope::Group("42".to_owned()), &many_keys)
        .unwrap();
    assert_eq!(fetched.get("K1").unwrap()["title"], "T");
    assert_eq!(
        ZoteroClient::<MockTransport>::extract_item_key_from_uri(
            "http://zotero.org/users/0/items/AB12?v=1"
        )
        .as_deref(),
        Some("AB12")
    );
}

#[test]
fn html_runs_entities_tags_and_registry_hayagriva_coverage() {
    let runs = parse_html_styled_runs(
        "<strong>B</strong><em>I</em><u>U</u><sup>1</sup><sub>2</sub>\
         <span style=\"font-variant: small-caps;\">SC</span>\
         <a href='https://doi.org/10.1/x'>Link</a>\
         <style>body{color:red}</style>\
         &amp;&lt;&gt;&quot;&apos;&nbsp;&ndash;&mdash;&#8212;a b",
    );
    let text = runs_to_plain_text(&runs);
    assert!(text.contains("BIU12SCLink"));
    assert!(text.contains("&<>\"'\u{00A0}\u{2013}\u{2014}"));

    let fallback_bib = parse_html_bib_paragraphs("Plain <i>Italic</i> entry");
    assert_eq!(fallback_bib.len(), 1);
    assert_eq!(fallback_bib[0].style_id.as_deref(), Some("Bibliography"));

    let dir = std::env::temp_dir().join(format!("rocx-zotero-cov-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let z_styles = dir.join("zotero").join("styles");
    let p_styles = dir.join("profile").join("csl");
    std::fs::create_dir_all(&z_styles).unwrap();
    std::fs::create_dir_all(&p_styles).unwrap();
    let minimal_csl = r#"<?xml version="1.0" encoding="utf-8"?>
<style xmlns="http://purl.org/net/xbiblio/csl" class="in-text" version="1.0">
  <info><title>Local Custom</title><id>http://www.zotero.org/styles/local-custom</id></info>
  <citation><layout prefix="(" suffix=")"><text variable="title"/></layout></citation>
</style>"#;
    std::fs::write(z_styles.join("local-custom.csl"), minimal_csl).unwrap();

    let registry = CslStyleRegistry::new(Some(&dir.join("zotero")), Some(&dir.join("profile")));
    let listed = registry.list_available_styles();
    assert!(listed.iter().any(|d| d.id.ends_with("local-custom")));
    assert!(registry.import_csl_xml("<broken").is_err());

    for id in [
        "http://www.zotero.org/styles/apa",
        "http://www.zotero.org/styles/modern-language-association",
        "http://www.zotero.org/styles/chicago-author-date",
        "http://www.zotero.org/styles/chicago-note-bibliography",
        "http://www.zotero.org/styles/ieee",
        "http://www.zotero.org/styles/vancouver",
        "http://www.zotero.org/styles/harvard-cite-them-right",
        "http://www.zotero.org/styles/iso690-author-date-en",
        "http://www.zotero.org/styles/oscola",
    ] {
        let _ = registry.resolve_style(id, "en-US");
    }

    let items: Vec<ZoteroCitationItem> = [
        ("book", ZoteroLocatorLabel::Chapter),
        ("chapter", ZoteroLocatorLabel::Section),
        ("paper-conference", ZoteroLocatorLabel::Paragraph),
        ("thesis", ZoteroLocatorLabel::Volume),
        ("report", ZoteroLocatorLabel::Issue),
        ("webpage", ZoteroLocatorLabel::Figure),
        ("patent", ZoteroLocatorLabel::Page),
        ("legal_case", ZoteroLocatorLabel::Page),
        ("software", ZoteroLocatorLabel::Page),
    ]
    .into_iter()
    .enumerate()
    .map(|(i, (ty, lbl))| ZoteroCitationItem {
        id: json!(i + 1),
        uris: vec![format!("http://zotero.org/users/0/items/M{i}")],
        locator: Some(format!("{}", i + 1)),
        label: Some(lbl),
        item_data: json!({
            "id": format!("M{i}"),
            "type": ty,
            "title": format!("Work {i}"),
            "editor": [{ "family": "Ed", "given": "Eve" }],
            "issued": { "date-parts": [[2020 + i]] },
            "URL": "https://example.org/work"
        }),
        ..ZoteroCitationItem::default()
    })
    .collect();
    let cluster = ZoteroCitationCluster {
        citation_id: "multi".to_owned(),
        citation_items: items,
        ..ZoteroCitationCluster::default()
    };
    let custom = registry.resolve_style("http://www.zotero.org/styles/local-custom", "en-US");
    let custom_out =
        format_document_citations(std::slice::from_ref(&cluster), None, &custom, "en-US").unwrap();
    assert!(!custom_out.cluster_plain[0].is_empty());

    let apa = registry.resolve_style("http://www.zotero.org/styles/apa", "en-US");
    let apa_out =
        format_document_citations(std::slice::from_ref(&cluster), None, &apa, "en-US").unwrap();
    assert!(apa_out.cluster_plain[0].contains("ch. 1"));
    assert!(apa_out.cluster_plain[0].contains("fig. 6"));

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn csl_xml_prevalidator_rejects_excessive_attrs_and_xmlns() {
    let dir = std::env::temp_dir().join(format!("rocx-zotero-csl-sec-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let registry = CslStyleRegistry::new(None, Some(&dir));

    let many_attrs: String = (0..65).map(|i| format!(" a{i}=\"v\"")).collect();
    let bad_attrs_xml = format!(
        r#"<?xml version="1.0" encoding="utf-8"?>
<style xmlns="http://purl.org/net/xbiblio/csl" class="in-text" version="1.0"{many_attrs}>
  <info><title>Bad Attrs</title><id>http://www.zotero.org/styles/bad-attrs</id></info>
</style>"#
    );
    assert!(crate::csl::validate_csl_xml_bounds(&bad_attrs_xml).is_err());
    assert!(registry.import_csl_xml(&bad_attrs_xml).is_err());

    let many_xmlns: String = (0..17)
        .map(|i| format!(" xmlns:p{i}=\"http://example.org/p{i}\""))
        .collect();
    let bad_xmlns_xml = format!(
        r#"<?xml version="1.0" encoding="utf-8"?>
<style xmlns="http://purl.org/net/xbiblio/csl" class="in-text" version="1.0"{many_xmlns}>
  <info><title>Bad Xmlns</title><id>http://www.zotero.org/styles/bad-xmlns</id></info>
</style>"#
    );
    assert!(crate::csl::validate_csl_xml_bounds(&bad_xmlns_xml).is_err());
    assert!(registry.import_csl_xml(&bad_xmlns_xml).is_err());

    let valid_xml = r#"<?xml version="1.0" encoding="utf-8"?>
<style xmlns="http://purl.org/net/xbiblio/csl" class="in-text" version="1.0">
  <info><title>Valid Style</title><id>http://www.zotero.org/styles/valid-sec</id></info>
  <citation><layout><text variable="title"/></layout></citation>
</style>"#;
    assert!(crate::csl::validate_csl_xml_bounds(valid_xml).is_ok());
    assert!(registry.import_csl_xml(valid_xml).is_ok());

    let _ = std::fs::remove_dir_all(&dir);
}
