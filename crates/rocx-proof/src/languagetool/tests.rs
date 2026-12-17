use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;

use rocx_contracts::{LanguageToolConfig, NodeId};

use super::{
    LanguageToolTransport, LoopbackHttpTransport, check_paragraph_with_languagetool,
    validate_languagetool_endpoint,
};
use crate::{
    MAX_LT_MATCHES_PER_PARAGRAPH, MAX_LT_REQUEST_BYTES, MAX_LT_RESPONSE_BYTES,
    MAX_SUGGESTIONS_PER_WORD, ProofCategory, ProofEngine, ProofError, ProofRunInput, ProofSeverity,
    hash_paragraph_runs,
};

fn reserve_unreachable_port() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind ephemeral port");
    let port = listener.local_addr().expect("local addr").port();
    drop(listener);
    port
}

struct CountingRejectTransport(Arc<AtomicUsize>);

impl LanguageToolTransport for CountingRejectTransport {
    fn post_check(
        &self,
        _cfg: &LanguageToolConfig,
        _form_body: &str,
    ) -> Result<Vec<u8>, ProofError> {
        self.0.fetch_add(1, Ordering::SeqCst);
        Err(ProofError::LanguageTool(
            "should not have been called".to_owned(),
        ))
    }
}

#[test]
fn languagetool_endpoint_blocks_ssrf_unless_explicitly_allowed() {
    let base = LanguageToolConfig::default();

    let v4 = validate_languagetool_endpoint(&base).expect("loopback 127.0.0.1:8081 allowed");
    assert_eq!(v4.host, "127.0.0.1");
    assert_eq!(v4.port, 8081);
    assert_eq!(v4.path, "/v2/check");
    assert!(v4.is_loopback);

    let v6 = validate_languagetool_endpoint(&LanguageToolConfig {
        endpoint: "http://[::1]:8081/v2/check#frag".to_owned(),
        ..base.clone()
    })
    .expect("loopback [::1]:8081 allowed");
    assert_eq!(v6.host, "::1");
    assert_eq!(v6.port, 8081);
    assert_eq!(v6.path, "/v2/check");
    assert!(v6.is_loopback);

    let localhost = validate_languagetool_endpoint(&LanguageToolConfig {
        endpoint: "http://LOCALHOST?check=1".to_owned(),
        ..base.clone()
    })
    .expect("localhost default port allowed");
    assert_eq!(localhost.host, "localhost");
    assert_eq!(localhost.port, 80);
    assert_eq!(localhost.path, "/?check=1");
    assert!(localhost.is_loopback);

    assert_blocked_endpoints(
        &base,
        false,
        &[
            "http://169.254.169.254/latest",
            "http://example.com/v2/check",
            "http://0.0.0.0:8081",
            "http://[::]:8081",
            "http:///v2/check",
            "http://:8081/v2/check",
            "file:///etc/passwd",
            "https://127.0.0.1:8081/v2/check",
            "http://user@127.0.0.1",
            "http://127.0.0.1/a\r\nEvil: 1",
            "http://127.0.0.1\\@evil.com/v2/check",
            "http://127.0.0.1:0/v2/check",
            "http://127.0.0.1:99999/v2/check",
            "http://127.0.0.1:/v2/check",
            "http://::1:8081/v2/check",
            "http://[::1:8081/v2/check",
            "http://[::1]junk/v2/check",
            "http://[::gggg]:8081/v2/check",
            "http://[127.0.0.1]/v2/check",
            "http://localhost./v2/check",
            "http://2130706433:8081/v2/check",
        ],
    );

    let remote_ok = validate_languagetool_endpoint(&LanguageToolConfig {
        enabled: true,
        endpoint: "http://example.com/v2/check".to_owned(),
        allow_remote: true,
        ..base.clone()
    })
    .expect("explicit allow_remote permits http:// remote host");
    assert_eq!(remote_ok.host, "example.com");
    assert_eq!(remote_ok.port, 80);
    assert_eq!(remote_ok.path, "/v2/check");
    assert!(!remote_ok.is_loopback);

    assert_blocked_endpoints(
        &base,
        true,
        &[
            "https://example.com/v2/check",
            "file:///etc/passwd",
            "http://example.com/a\r\nEvil: 1",
            "http://0.0.0.0:8081",
            "http://[::]:8081",
            "http://user@example.com/v2/check",
        ],
    );
}

fn assert_blocked_endpoints(base: &LanguageToolConfig, allow_remote: bool, urls: &[&str]) {
    for &blocked in urls {
        let cfg = LanguageToolConfig {
            enabled: true,
            endpoint: blocked.to_owned(),
            allow_remote,
            ..base.clone()
        };
        assert!(
            validate_languagetool_endpoint(&cfg).is_err(),
            "expected rejection for `{blocked}` (allow_remote={allow_remote})"
        );
    }
}

fn spawn_single_response_server(
    expected_requests: usize,
    response: Vec<u8>,
    verify_request: impl Fn(&str) + Send + 'static,
) -> (u16, thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind mock LT server");
    let port = listener.local_addr().expect("mock LT addr").port();
    let handle = thread::spawn(move || {
        for _ in 0..expected_requests {
            let (mut stream, _) = listener.accept().expect("accept LT client");
            let mut req_buf = [0u8; 8192];
            let n = stream.read(&mut req_buf).expect("read HTTP request");
            let req = String::from_utf8_lossy(&req_buf[..n]);
            verify_request(&req);
            let _ = stream.write_all(&response);
        }
    });
    (port, handle)
}

fn test_disabled_and_skip_paths() {
    let calls = Arc::new(AtomicUsize::new(0));
    let disabled_report = check_paragraph_with_languagetool(
        &CountingRejectTransport(Arc::clone(&calls)),
        &LanguageToolConfig::default(),
        NodeId(1),
        &[ProofRunInput {
            text: "😀 Teh book",
            lang: Some("en-US"),
            no_proof: false,
        }],
    )
    .expect("disabled config succeeds immediately");
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    assert_eq!(disabled_report.checked_paragraphs, 0);
    assert!(disabled_report.spans.is_empty());

    let enabled_cfg = LanguageToolConfig {
        enabled: true,
        ..LanguageToolConfig::default()
    };
    let noproof_skip = check_paragraph_with_languagetool(
        &CountingRejectTransport(Arc::clone(&calls)),
        &enabled_cfg,
        NodeId(2),
        &[ProofRunInput {
            text: "Teh",
            lang: Some("en-US"),
            no_proof: true,
        }],
    )
    .expect("all no_proof skips cleanly");
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    assert_eq!(noproof_skip.checked_paragraphs, 0);

    let huge_text = "a".repeat(MAX_LT_REQUEST_BYTES + 1);
    let huge_skip = check_paragraph_with_languagetool(
        &CountingRejectTransport(Arc::clone(&calls)),
        &enabled_cfg,
        NodeId(3),
        &[ProofRunInput {
            text: &huge_text,
            lang: Some("en-US"),
            no_proof: false,
        }],
    )
    .expect("oversized paragraph skips cleanly");
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    assert_eq!(huge_skip.checked_paragraphs, 0);
    assert!(huge_skip.degraded_reason.is_some());
}

fn test_surrogate_mapping_and_overlay(transport: &LoopbackHttpTransport) {
    let replacements: Vec<String> = (0..12)
        .map(|i| {
            let val = if i == 0 {
                "The".to_owned()
            } else {
                format!("Alt{i}")
            };
            format!("{{\"value\":\"{val}\"}}")
        })
        .collect();
    let json = format!(
        "{{\"matches\":[{{\"message\":\"Possible spelling mistake found.\",\"offset\":2,\"length\":3,\"replacements\":[{}],\"rule\":{{\"id\":\"MORFOLOGIK_RULE_EN_US\",\"issueType\":\"misspelling\"}}}},{{\"message\":\"Style suggestion.\",\"offset\":6,\"length\":4,\"replacements\":[{{\"value\":\"novel\"}}],\"rule\":{{\"id\":\"WORD_STYLE\",\"issueType\":\"style\"}}}}]}}",
        replacements.join(",")
    );
    let resp = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        json.len(),
        json
    );
    let (port, handle) = spawn_single_response_server(1, resp.into_bytes(), |req| {
        assert!(req.starts_with("POST /v2/check HTTP/1.1\r\n"));
        assert!(req.contains("Connection: close\r\n"));
        assert!(req.contains("language=en-US"));
    });

    let cfg = LanguageToolConfig {
        enabled: true,
        endpoint: format!("http://127.0.0.1:{port}/v2/check"),
        allow_remote: false,
        timeout_ms: 2_000,
    };
    let runs = [ProofRunInput {
        text: "😀 Teh book",
        lang: Some("en-US"),
        no_proof: false,
    }];
    let report = check_paragraph_with_languagetool(transport, &cfg, NodeId(10), &runs)
        .expect("LT check succeeds");
    handle.join().expect("join mock server");

    assert_eq!(report.checked_paragraphs, 1);
    assert_eq!(report.match_count, 2);
    assert!(report.degraded_reason.is_none());
    assert_eq!(report.spans[0].utf16_start, 3);
    assert_eq!(report.spans[0].utf16_end, 6);
    assert_eq!(report.spans[0].category, ProofCategory::Spelling);
    assert_eq!(report.spans[0].severity, ProofSeverity::Error);
    assert_eq!(report.spans[0].suggestions.len(), MAX_SUGGESTIONS_PER_WORD);
    assert_eq!(report.spans[0].suggestions[0], "The");
    assert_eq!(report.spans[1].utf16_start, 7);
    assert_eq!(report.spans[1].utf16_end, 11);
    assert_eq!(report.spans[1].category, ProofCategory::Style);
    assert_eq!(report.spans[1].severity, ProofSeverity::Suggestion);

    let mut engine = ProofEngine::empty();
    let hash = hash_paragraph_runs(&runs);
    engine.set_languagetool_overlay(NodeId(10), hash, report.spans);
    let merged = engine
        .check_paragraph(NodeId(10), &runs)
        .expect("check paragraph with overlay");
    assert_eq!(merged.len(), 2);

    let edited_runs = [ProofRunInput {
        text: "😀 The book",
        lang: Some("en-US"),
        no_proof: false,
    }];
    let after_edit = engine
        .check_paragraph(NodeId(10), &edited_runs)
        .expect("edited paragraph evicts stale overlay");
    assert!(after_edit.is_empty());
    assert!(
        engine
            .check_paragraph(NodeId(10), &runs)
            .expect("evicted overlay stays absent")
            .is_empty()
    );
}

fn test_chunked_and_noproof_suppression(transport: &LoopbackHttpTransport) {
    let mut matches = vec![
            "{\"message\":\"Ignored noProof match\",\"offset\":2,\"length\":3,\"replacements\":[{\"value\":\"The\"}],\"rule\":{\"id\":\"NP\",\"issueType\":\"misspelling\"}}".to_owned(),
        ];
    for _ in 0..120 {
        matches.push(
                "{\"message\":\"Grammar note\",\"offset\":6,\"length\":4,\"replacements\":[{\"value\":\"books\"}],\"rule\":{\"id\":\"GRAM\",\"issueType\":\"grammar\"}}".to_owned(),
            );
    }
    let body = format!("{{\"matches\":[{}]}}", matches.join(","));
    let mid = body.len() / 2;
    let part1 = &body[..mid];
    let part2 = &body[mid..];
    let chunked = format!(
        "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n{:x}\r\n{}\r\n{:x}\r\n{}\r\n0\r\n\r\n",
        part1.len(),
        part1,
        part2.len(),
        part2
    );
    let (chunk_port, chunk_handle) = spawn_single_response_server(1, chunked.into_bytes(), |_| {});
    let chunk_cfg = LanguageToolConfig {
        enabled: true,
        endpoint: format!("http://127.0.0.1:{chunk_port}/v2/check"),
        allow_remote: false,
        timeout_ms: 2_000,
    };
    let noproof_runs = [
        ProofRunInput {
            text: "😀 ",
            lang: Some("en-US"),
            no_proof: false,
        },
        ProofRunInput {
            text: "Teh",
            lang: Some("en-US"),
            no_proof: true,
        },
        ProofRunInput {
            text: " book",
            lang: Some("en-US"),
            no_proof: false,
        },
    ];
    let chunk_report =
        check_paragraph_with_languagetool(transport, &chunk_cfg, NodeId(11), &noproof_runs)
            .expect("chunked LT check succeeds");
    chunk_handle.join().expect("join chunk server");
    assert!(chunk_report.spans.iter().all(|s| s.utf16_start != 3));
    assert_eq!(chunk_report.spans.len(), MAX_LT_MATCHES_PER_PARAGRAPH);
    assert_eq!(chunk_report.spans[0].category, ProofCategory::Grammar);
    assert_eq!(chunk_report.spans[0].severity, ProofSeverity::Warning);
}

fn test_oversized_and_unreachable_degradation(transport: &LoopbackHttpTransport) {
    let runs = [ProofRunInput {
        text: "😀 Teh book",
        lang: Some("en-US"),
        no_proof: false,
    }];
    let header = format!(
        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        MAX_LT_RESPONSE_BYTES + 1
    );
    let (big_port, big_handle) = spawn_single_response_server(2, header.into_bytes(), |_| {});
    let big_cfg = LanguageToolConfig {
        enabled: true,
        endpoint: format!("http://127.0.0.1:{big_port}/v2/check"),
        allow_remote: false,
        timeout_ms: 2_000,
    };
    assert!(matches!(
        transport.post_check(&big_cfg, "language=en-US&text=hello"),
        Err(ProofError::ResourceLimitExceeded(_))
    ));
    let big_report = check_paragraph_with_languagetool(transport, &big_cfg, NodeId(12), &runs)
        .expect("oversized response degrades cleanly");
    big_handle.join().expect("join big server");
    assert_eq!(big_report.checked_paragraphs, 0);
    assert!(big_report.spans.is_empty());
    assert!(big_report.degraded_reason.is_some());

    let closed_port = reserve_unreachable_port();
    let dead_cfg = LanguageToolConfig {
        enabled: true,
        endpoint: format!("http://127.0.0.1:{closed_port}/v2/check"),
        allow_remote: false,
        timeout_ms: 500,
    };
    assert!(
        transport
            .post_check(&dead_cfg, "language=en-US&text=hello")
            .is_err()
    );
    let dead_report = check_paragraph_with_languagetool(transport, &dead_cfg, NodeId(13), &runs)
        .expect("unreachable port degrades cleanly");
    assert_eq!(dead_report.checked_paragraphs, 0);
    assert!(dead_report.spans.is_empty());
    assert!(dead_report.degraded_reason.is_some());
}

#[test]
fn languagetool_mock_tcp_and_surrogate_offset_mapping_and_overlay_invalidation() {
    let transport = LoopbackHttpTransport;
    test_disabled_and_skip_paths();
    test_surrogate_mapping_and_overlay(&transport);
    test_chunked_and_noproof_suppression(&transport);
    test_oversized_and_unreachable_degradation(&transport);
}

#[test]
fn languagetool_http_framing_redirects_and_limits_fail_cleanly() {
    let transport = LoopbackHttpTransport;

    // Oversized request body blocked before TCP connect.
    let huge_body = "x".repeat(MAX_LT_REQUEST_BYTES + 1);
    assert!(matches!(
        transport.post_check(&LanguageToolConfig::default(), &huge_body),
        Err(ProofError::ResourceLimitExceeded(_))
    ));

    // 302 redirect is never followed.
    let (redir_port, redir_handle) = spawn_single_response_server(
            1,
            b"HTTP/1.1 302 Found\r\nLocation: http://169.254.169.254/latest\r\nConnection: close\r\n\r\n".to_vec(),
            |_| {},
        );
    let redir_cfg = LanguageToolConfig {
        enabled: true,
        endpoint: format!("http://127.0.0.1:{redir_port}/v2/check"),
        allow_remote: false,
        timeout_ms: 2_000,
    };
    let err = transport
        .post_check(&redir_cfg, "language=en-US&text=hi")
        .expect_err("redirect blocked");
    redir_handle.join().expect("join redir server");
    assert!(err.to_string().contains("redirect"));

    // Unframed EOF body exceeding MAX_LT_RESPONSE_BYTES is rejected.
    let mut eof_payload = b"HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n".to_vec();
    eof_payload.resize(eof_payload.len() + MAX_LT_RESPONSE_BYTES + 16, b'a');
    let (eof_port, eof_handle) = spawn_single_response_server(1, eof_payload, |_| {});
    let eof_cfg = LanguageToolConfig {
        enabled: true,
        endpoint: format!("http://127.0.0.1:{eof_port}/v2/check"),
        allow_remote: false,
        timeout_ms: 2_000,
    };
    let eof_err = transport
        .post_check(&eof_cfg, "language=en-US&text=hi")
        .expect_err("oversized EOF response rejected");
    eof_handle.join().expect("join eof server");
    assert!(matches!(eof_err, ProofError::ResourceLimitExceeded(_)));

    // Chunked body exceeding MAX_LT_RESPONSE_BYTES is rejected.
    let oversized_chunk = "a".repeat(MAX_LT_RESPONSE_BYTES + 1);
    let chunked_overflow = format!(
        "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n{:x}\r\n{}\r\n0\r\n\r\n",
        oversized_chunk.len(),
        oversized_chunk
    );
    let (co_port, co_handle) =
        spawn_single_response_server(1, chunked_overflow.into_bytes(), |_| {});
    let co_cfg = LanguageToolConfig {
        enabled: true,
        endpoint: format!("http://127.0.0.1:{co_port}/v2/check"),
        allow_remote: false,
        timeout_ms: 2_000,
    };
    let co_err = transport
        .post_check(&co_cfg, "language=en-US&text=hi")
        .expect_err("oversized chunked body rejected");
    co_handle.join().expect("join co server");
    assert!(matches!(co_err, ProofError::ResourceLimitExceeded(_)));

    // Ambiguous Content-Length + Transfer-Encoding: chunked rejected.
    let (amb_port, amb_handle) = spawn_single_response_server(
        1,
        b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nTransfer-Encoding: chunked\r\n\r\n{}".to_vec(),
        |_| {},
    );
    let amb_cfg = LanguageToolConfig {
        enabled: true,
        endpoint: format!("http://127.0.0.1:{amb_port}/v2/check"),
        allow_remote: false,
        timeout_ms: 2_000,
    };
    assert!(
        transport
            .post_check(&amb_cfg, "language=en-US&text=hi")
            .is_err()
    );
    amb_handle.join().expect("join amb server");
}

#[test]
fn languagetool_json_escapes_mixed_language_and_edge_cases() {
    struct MockJsonTransport(Vec<u8>, Arc<AtomicUsize>);
    impl LanguageToolTransport for MockJsonTransport {
        fn post_check(
            &self,
            _cfg: &LanguageToolConfig,
            form_body: &str,
        ) -> Result<Vec<u8>, ProofError> {
            if self.1.fetch_add(1, Ordering::SeqCst) == 0 {
                assert!(form_body.contains("language=auto"));
                assert!(form_body.contains("text=%F0%9F%98%80+hi"));
            }
            Ok(self.0.clone())
        }
    }

    let cfg = LanguageToolConfig {
        enabled: true,
        ..LanguageToolConfig::default()
    };
    let runs = [
        ProofRunInput {
            text: "😀 ",
            lang: Some("en-US"),
            no_proof: false,
        },
        ProofRunInput {
            text: "hi",
            lang: Some("fr-FR"),
            no_proof: false,
        },
    ];

    let json_payload = br#"{
            "software": {"name": "LT", "premium": false, "apiVersion": 1, "extra": null},
            "matches": [
                {
                    "message": "",
                    "shortMessage": "Line\nBreak\t\"\\/\b\f\r \uD83D\uDE00",
                    "offset": 2,
                    "length": 2,
                    "replacements": [{"value": "bonjour"}],
                    "rule": {"id": "", "issueType": "typographical"}
                },
                {
                    "message": "Out of bounds ignored",
                    "offset": 50,
                    "length": 3,
                    "replacements": [],
                    "rule": {"id": "OOB", "issueType": "grammar"}
                }
            ]
        }"#
    .to_vec();

    let report = check_paragraph_with_languagetool(
        &MockJsonTransport(json_payload, Arc::new(AtomicUsize::new(0))),
        &cfg,
        NodeId(77),
        &runs,
    )
    .expect("JSON escape + mixed lang succeeds");
    assert_eq!(report.checked_paragraphs, 1);
    assert_eq!(report.match_count, 1);
    assert_eq!(report.spans[0].code, "languagetool.unknown");
    assert_eq!(report.spans[0].category, ProofCategory::Style);
    assert_eq!(report.spans[0].utf16_start, 3);
    assert_eq!(report.spans[0].utf16_end, 5);
    assert!(report.spans[0].message.contains("😀"));

    // Malformed JSON and excessive nesting degrade cleanly.
    let bad_json = check_paragraph_with_languagetool(
        &MockJsonTransport(b"{not valid".to_vec(), Arc::new(AtomicUsize::new(1))),
        &cfg,
        NodeId(78),
        &runs,
    )
    .expect("bad JSON degrades cleanly");
    assert_eq!(bad_json.checked_paragraphs, 0);
    assert!(bad_json.degraded_reason.is_some());

    let deep_json = format!("{}{}", "[".repeat(40), "]".repeat(40));
    let deep_report = check_paragraph_with_languagetool(
        &MockJsonTransport(deep_json.into_bytes(), Arc::new(AtomicUsize::new(1))),
        &cfg,
        NodeId(79),
        &runs,
    )
    .expect("deeply nested JSON degrades cleanly");
    assert_eq!(deep_report.checked_paragraphs, 0);
    assert!(deep_report.degraded_reason.is_some());

    // SSRF error from check_paragraph_with_languagetool still fails hard with Err.
    let ssrf_cfg = LanguageToolConfig {
        enabled: true,
        endpoint: "http://169.254.169.254/latest".to_owned(),
        allow_remote: false,
        timeout_ms: 3_000,
    };
    assert!(
        check_paragraph_with_languagetool(&LoopbackHttpTransport, &ssrf_cfg, NodeId(80), &runs)
            .is_err()
    );
}

#[test]
fn languagetool_http_errors_and_json_edge_cases_handled_safely() {
    let transport = LoopbackHttpTransport;

    // Truncated Content-Length body fails cleanly.
    let (trunc_port, trunc_handle) = spawn_single_response_server(
        1,
        b"HTTP/1.1 200 OK\r\nContent-Length: 50\r\nConnection: close\r\n\r\nshort".to_vec(),
        |_| {},
    );
    let trunc_cfg = LanguageToolConfig {
        enabled: true,
        endpoint: format!("http://localhost:{trunc_port}/v2/check"),
        allow_remote: false,
        timeout_ms: 2_000,
    };
    assert!(
        transport
            .post_check(&trunc_cfg, "language=en-US&text=hi")
            .is_err()
    );
    trunc_handle.join().expect("join trunc server");

    // HTTP 500 fails cleanly in transport.
    let (err_port, err_handle) = spawn_single_response_server(
        1,
        b"HTTP/1.1 500 Internal Server Error\r\nContent-Length: 0\r\n\r\n".to_vec(),
        |_| {},
    );
    let err_cfg = LanguageToolConfig {
        enabled: true,
        endpoint: format!("http://127.0.0.1:{err_port}/v2/check"),
        allow_remote: false,
        timeout_ms: 2_000,
    };
    assert!(
        transport
            .post_check(&err_cfg, "language=en-US&text=hi")
            .is_err()
    );
    err_handle.join().expect("join 500 server");

    // Oversized HTTP headers (> 16 KiB) fail with ResourceLimitExceeded.
    let huge_headers = format!(
        "HTTP/1.1 200 OK\r\nX-Pad: {}\r\n\r\n",
        "a".repeat(super::MAX_HTTP_HEADER_BYTES + 128)
    );
    let (hdr_port, hdr_handle) = spawn_single_response_server(1, huge_headers.into_bytes(), |_| {});
    let hdr_cfg = LanguageToolConfig {
        enabled: true,
        endpoint: format!("http://127.0.0.1:{hdr_port}/v2/check"),
        allow_remote: false,
        timeout_ms: 2_000,
    };
    assert!(matches!(
        transport.post_check(&hdr_cfg, "language=en-US&text=hi"),
        Err(ProofError::ResourceLimitExceeded(_))
    ));
    hdr_handle.join().expect("join hdr server");

    // Zero-length match inside no_proof vs proofed run + invalid JSON edge cases.
    let runs = [
        ProofRunInput {
            text: "ok ",
            lang: Some("en-US"),
            no_proof: false,
        },
        ProofRunInput {
            text: "skip",
            lang: Some("en-US"),
            no_proof: true,
        },
    ];
    struct StaticTransport(&'static [u8]);
    impl LanguageToolTransport for StaticTransport {
        fn post_check(
            &self,
            _cfg: &LanguageToolConfig,
            _form_body: &str,
        ) -> Result<Vec<u8>, ProofError> {
            Ok(self.0.to_vec())
        }
    }
    let cfg = LanguageToolConfig {
        enabled: true,
        ..LanguageToolConfig::default()
    };
    let zero_len_json = br#"{"matches":[
            {"offset":3,"length":0,"rule":{"id":"SKIP_ZERO","issueType":"grammar"}},
            {"offset":1,"length":0,"rule":{"id":"KEEP_ZERO","issueType":"grammar"}}
        ]}"#;
    let report =
        check_paragraph_with_languagetool(&StaticTransport(zero_len_json), &cfg, NodeId(91), &runs)
            .expect("zero length match parsed");
    assert_eq!(report.spans.len(), 1);
    assert_eq!(report.spans[0].code, "languagetool.KEEP_ZERO");
    assert_eq!(report.spans[0].message, "LanguageTool suggestion");

    for invalid_json in [
        br#"{}"#.as_slice(),
        br#"[]"#.as_slice(),
        br#"{"matches":[{"offset":0,"length":1}]} trailing"#.as_slice(),
        br#"{"matches":[{"message":"\uD800","offset":0,"length":1}]}"#.as_slice(),
    ] {
        let deg = check_paragraph_with_languagetool(
            &StaticTransport(invalid_json),
            &cfg,
            NodeId(92),
            &runs,
        )
        .expect("invalid JSON degrades cleanly");
        assert_eq!(deg.checked_paragraphs, 0);
        assert!(deg.degraded_reason.is_some());
    }
}

#[test]
fn languagetool_json_unicode_and_escape_validation() {
    let valid = br#"{"matches":[{"message":"\u0041\u00e9\ud83d\ude00","offset":0,"length":1}]}"#;
    let parsed = super::parse_languagetool_matches(valid).expect("BMP & lowercase surrogate");
    assert_eq!(parsed[0].message, "A\u{00e9}😀");

    let invalid_cases: &[&[u8]] = &[
        br#"{"matches":[{"message":"\uDC00","offset":0,"length":1}]}"#,
        br#"{"matches":[{"message":"\uD83D\u0041","offset":0,"length":1}]}"#,
        br#"{"matches":[{"message":"\uD83Dx","offset":0,"length":1}]}"#,
        br#"{"matches":[{"message":"\u+041","offset":0,"length":1}]}"#,
        br#"{"matches":[{"message":"\uZZZZ","offset":0,"length":1}]}"#,
        br#"{"matches":[{"message":"\u12","offset":0,"length":1}]}"#,
        b"{\"matches\":[{\"message\":\"bad\nline\",\"offset\":0,\"length\":1}]}",
        b"{\"matches\":[{\"message\":\"bad\x01ctrl\",\"offset\":0,\"length\":1}]}",
        br#"{"matches":[{"message":"bad\x41","offset":0,"length":1}]}"#,
        br#"{"matches":[{"message":"unterminated"#,
        b"{\"matches\":[{\"message\":\"bad\xFFutf8\",\"offset\":0,\"length\":1}]}",
    ];
    for raw in invalid_cases {
        assert!(
            super::parse_languagetool_matches(raw).is_err(),
            "expected invalid JSON string/escape failure"
        );
    }
}

#[test]
fn languagetool_json_numbers_syntax_and_depth_boundaries() {
    let valid_nums = br#"{"score":-1.5e+2,"zero":0,"negZero":-0.25E-1,"matches":[]}"#;
    let root = super::JsonParser::new(valid_nums)
        .expect("utf8")
        .parse_root()
        .expect("valid RFC 8259 numbers");
    assert!(matches!(root, super::JsonValue::Object(_)));

    let invalid_inputs: &[&[u8]] = &[
        br#"{"x":01,"matches":[]}"#,
        br#"{"x":00,"matches":[]}"#,
        br#"{"x":-01,"matches":[]}"#,
        br#"{"x":00.5,"matches":[]}"#,
        br#"{"x":1.,"matches":[]}"#,
        br#"{"x":1e,"matches":[]}"#,
        br#"{"x":1e+,"matches":[]}"#,
        br#"{"x":-,"matches":[]}"#,
        br#"{"matches":[1,]}"#,
        br#"{"matches":[],"a":1,}"#,
    ];
    for raw in invalid_inputs {
        assert!(
            super::JsonParser::new(raw)
                .and_then(|mut p| p.parse_root())
                .is_err(),
            "expected invalid RFC 8259 syntax rejection for `{}`",
            String::from_utf8_lossy(raw)
        );
    }

    let depth_32_empty = format!("{}{}", "[".repeat(32), "]".repeat(32));
    assert!(
        super::JsonParser::new(depth_32_empty.as_bytes())
            .and_then(|mut p| p.parse_root())
            .is_ok()
    );
    let depth_32_val = format!("{}1{}", "[".repeat(32), "]".repeat(32));
    assert!(
        super::JsonParser::new(depth_32_val.as_bytes())
            .and_then(|mut p| p.parse_root())
            .is_ok()
    );
    let depth_33_empty = format!("{}{}", "[".repeat(33), "]".repeat(33));
    assert!(matches!(
        super::JsonParser::new(depth_33_empty.as_bytes()).and_then(|mut p| p.parse_root()),
        Err(ProofError::ResourceLimitExceeded(_))
    ));
    let depth_33_obj = format!(
        "{}{}",
        "{\"a\":".repeat(33),
        "null".to_owned() + &"}".repeat(33)
    );
    assert!(matches!(
        super::JsonParser::new(depth_33_obj.as_bytes()).and_then(|mut p| p.parse_root()),
        Err(ProofError::ResourceLimitExceeded(_))
    ));
}

#[test]
fn languagetool_json_large_payload_linear_time() {
    let large_msg = "ä😀a".repeat(70_000);
    let payload =
        format!("{{\"matches\":[{{\"message\":\"{large_msg}\",\"offset\":0,\"length\":1}}]}}");
    assert!(payload.len() > 400 * 1024 && payload.len() <= super::MAX_LT_RESPONSE_BYTES);
    let started = std::time::Instant::now();
    let parsed = super::parse_languagetool_matches(payload.as_bytes())
        .expect("large 400+ KiB UTF-8 JSON parses cleanly");
    let elapsed = started.elapsed();
    assert_eq!(parsed.len(), 1);
    assert_eq!(parsed[0].message.len(), large_msg.len());
    assert!(
        elapsed < std::time::Duration::from_secs(1),
        "expected linear-time parse, took {elapsed:?}"
    );
}
