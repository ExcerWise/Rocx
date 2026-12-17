use super::{
    BTreeSet, ChunkReader, Duration, EngineError, FlattenedParagraph, Ipv4Addr, Ipv6Addr,
    JsonParser, JsonValue, LanguageTag, LanguageToolCheckReport, LanguageToolConfig,
    LanguageToolTransport, LtMatch, MAX_HTTP_HEADER_BYTES, MAX_LT_MATCHES_PER_PARAGRAPH,
    MAX_LT_REQUEST_BYTES, MAX_LT_RESPONSE_BYTES, MAX_SUGGESTIONS_PER_WORD, NodeId, ParsedEndpoint,
    ProofCategory, ProofError, ProofRunInput, ProofSeverity, ProofSpan, Read, ResponseMeta,
    SocketAddr, TcpStream, ToSocketAddrs,
};

/// Validates a [`LanguageToolConfig`] endpoint URL against SSRF, scheme, control-char, and host rules.
pub fn validate_languagetool_endpoint(
    cfg: &LanguageToolConfig,
) -> Result<ParsedEndpoint, ProofError> {
    cfg.validate()?;
    let rest = cfg.endpoint.strip_prefix("http://").ok_or_else(|| {
        ProofError::Contract(EngineError::SecurityViolation(
            "LanguageTool endpoint must use the http:// scheme".to_owned(),
        ))
    })?;
    if rest.contains('\\') {
        return Err(ProofError::Contract(EngineError::SecurityViolation(
            "LanguageTool endpoint must not contain backslashes".to_owned(),
        )));
    }

    let (authority, path) = split_authority_and_path(rest)?;
    let (host, port) = parse_authority(authority)?;
    let is_loopback = matches!(host.as_str(), "127.0.0.1" | "localhost" | "::1");
    if !is_loopback && !cfg.allow_remote {
        return Err(ProofError::Contract(EngineError::SecurityViolation(
            format!("LanguageTool remote host `{host}` blocked because allow_remote is false"),
        )));
    }

    Ok(ParsedEndpoint {
        host,
        port,
        path,
        is_loopback,
    })
}

/// Checks a single paragraph via the configured LanguageTool transport.
///
/// Returns an empty report immediately when disabled or when all runs have `w:noProof`.
/// Propagates endpoint SSRF/contract errors as `Err`, while network, timeout, oversized-response,
/// or JSON parsing errors degrade cleanly into [`LanguageToolCheckReport::degraded_reason`].
pub fn check_paragraph_with_languagetool(
    transport: &dyn LanguageToolTransport,
    cfg: &LanguageToolConfig,
    paragraph_id: NodeId,
    runs: &[ProofRunInput<'_>],
) -> Result<LanguageToolCheckReport, ProofError> {
    if !cfg.enabled {
        return Ok(LanguageToolCheckReport::default());
    }
    validate_languagetool_endpoint(cfg)?;

    let Some(language) = select_languagetool_language(runs) else {
        return Ok(LanguageToolCheckReport::default());
    };

    let flattened = FlattenedParagraph::from_runs(runs);
    if flattened.text.chars().count() > MAX_LT_REQUEST_BYTES {
        return Ok(degraded_report(format!(
            "paragraph exceeds MAX_LT_REQUEST_BYTES ({MAX_LT_REQUEST_BYTES})"
        )));
    }

    let form_body = format!(
        "language={}&text={}",
        form_urlencode(&language),
        form_urlencode(&flattened.text)
    );
    if form_body.len() > MAX_LT_REQUEST_BYTES {
        return Ok(degraded_report(format!(
            "encoded LanguageTool request ({} bytes) exceeds MAX_LT_REQUEST_BYTES ({MAX_LT_REQUEST_BYTES})",
            form_body.len()
        )));
    }

    let response_bytes = match transport.post_check(cfg, &form_body) {
        Ok(bytes) => bytes,
        Err(ProofError::Contract(inner)) => return Err(ProofError::Contract(inner)),
        Err(err) => return Ok(degraded_report(err.to_string())),
    };

    let matches = match parse_languagetool_matches(&response_bytes) {
        Ok(parsed) => parsed,
        Err(err) => return Ok(degraded_report(err.to_string())),
    };

    let spans = convert_matches_to_spans(paragraph_id, &flattened, matches);
    Ok(LanguageToolCheckReport {
        checked_paragraphs: 1,
        match_count: spans.len(),
        degraded_reason: None,
        spans,
    })
}

pub(super) fn degraded_report(reason: String) -> LanguageToolCheckReport {
    LanguageToolCheckReport {
        checked_paragraphs: 0,
        match_count: 0,
        degraded_reason: Some(reason),
        spans: Vec::new(),
    }
}

pub(super) fn split_authority_and_path(rest: &str) -> Result<(&str, String), ProofError> {
    let (authority, tail) = match rest.find(['/', '?', '#']) {
        Some(idx) => (&rest[..idx], &rest[idx..]),
        None => (rest, ""),
    };
    if authority.is_empty() {
        return Err(ProofError::Contract(EngineError::SecurityViolation(
            "LanguageTool endpoint must include a host".to_owned(),
        )));
    }
    if authority.contains('@') {
        return Err(ProofError::Contract(EngineError::SecurityViolation(
            "LanguageTool endpoint must not embed userinfo (@)".to_owned(),
        )));
    }
    let clean_tail = tail.split_once('#').map_or(tail, |(before, _)| before);
    let path = if clean_tail.is_empty() {
        "/".to_owned()
    } else if clean_tail.starts_with('?') {
        format!("/{clean_tail}")
    } else {
        clean_tail.to_owned()
    };
    Ok((authority, path))
}

pub(super) fn parse_authority(authority: &str) -> Result<(String, u16), ProofError> {
    if authority.starts_with('[') {
        parse_ipv6_authority(authority)
    } else {
        parse_host_port_authority(authority)
    }
}

pub(super) fn parse_ipv6_authority(authority: &str) -> Result<(String, u16), ProofError> {
    let Some(close_idx) = authority.find(']') else {
        return Err(ProofError::Contract(EngineError::SecurityViolation(
            "unclosed IPv6 literal in LanguageTool endpoint".to_owned(),
        )));
    };
    let raw_ip = &authority[1..close_idx];
    let addr: Ipv6Addr = raw_ip.parse().map_err(|_| {
        ProofError::Contract(EngineError::SecurityViolation(
            "invalid IPv6 host in LanguageTool endpoint".to_owned(),
        ))
    })?;
    if addr.is_unspecified() || addr.to_ipv4_mapped().is_some_and(|v4| v4.is_unspecified()) {
        return Err(ProofError::Contract(EngineError::SecurityViolation(
            "unspecified IPv6 address (::) is not permitted".to_owned(),
        )));
    }

    let after = &authority[close_idx + 1..];
    let port = if after.is_empty() {
        80
    } else if let Some(port_str) = after.strip_prefix(':') {
        parse_port(port_str)?
    } else {
        return Err(ProofError::Contract(EngineError::SecurityViolation(
            "unexpected characters after IPv6 host in LanguageTool endpoint".to_owned(),
        )));
    };

    let host = if addr.is_loopback() {
        "::1".to_owned()
    } else {
        addr.to_string()
    };
    Ok((host, port))
}

pub(super) fn parse_host_port_authority(authority: &str) -> Result<(String, u16), ProofError> {
    if authority.contains(['[', ']']) {
        return Err(ProofError::Contract(EngineError::SecurityViolation(
            "malformed bracket in LanguageTool host".to_owned(),
        )));
    }
    let (raw_host, port) = match authority.split_once(':') {
        Some((host_part, port_part)) => {
            if port_part.contains(':') {
                return Err(ProofError::Contract(EngineError::SecurityViolation(
                    "IPv6 host in LanguageTool endpoint must be bracketed".to_owned(),
                )));
            }
            (host_part, parse_port(port_part)?)
        }
        None => (authority, 80),
    };

    let host = raw_host.to_ascii_lowercase();
    if !is_valid_hostname(&host) {
        return Err(ProofError::Contract(EngineError::SecurityViolation(
            format!("invalid LanguageTool host `{raw_host}`"),
        )));
    }
    if host == "0.0.0.0" || host.parse::<Ipv4Addr>().is_ok_and(|ip| ip.is_unspecified()) {
        return Err(ProofError::Contract(EngineError::SecurityViolation(
            "unspecified IPv4 address (0.0.0.0) is not permitted".to_owned(),
        )));
    }
    Ok((host, port))
}

pub(super) fn is_valid_hostname(host: &str) -> bool {
    !host.is_empty()
        && host.is_ascii()
        && !host.starts_with(['.', '-'])
        && !host.ends_with(['.', '-'])
        && !host.contains("..")
        && !host.bytes().all(|b| b.is_ascii_digit())
        && host
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-')
}

pub(super) fn parse_port(raw: &str) -> Result<u16, ProofError> {
    if raw.is_empty() || !raw.bytes().all(|b| b.is_ascii_digit()) {
        return Err(ProofError::Contract(EngineError::SecurityViolation(
            format!("invalid port `{raw}` in LanguageTool endpoint"),
        )));
    }
    let port = raw.parse::<u16>().map_err(|_| {
        ProofError::Contract(EngineError::SecurityViolation(format!(
            "port `{raw}` out of range in LanguageTool endpoint"
        )))
    })?;
    if port == 0 {
        return Err(ProofError::Contract(EngineError::SecurityViolation(
            "port 0 is not permitted in LanguageTool endpoint".to_owned(),
        )));
    }
    Ok(port)
}

pub(super) fn resolve_target_addrs(
    endpoint: &ParsedEndpoint,
    allow_remote: bool,
) -> Result<Vec<SocketAddr>, ProofError> {
    let addrs: Vec<SocketAddr> = (endpoint.host.as_str(), endpoint.port)
        .to_socket_addrs()
        .map_err(|err| {
            ProofError::LanguageTool(format!(
                "failed to resolve LanguageTool host `{}`: {err}",
                endpoint.host
            ))
        })?
        .collect();
    if addrs.is_empty() {
        return Err(ProofError::LanguageTool(format!(
            "LanguageTool host `{}` resolved to zero addresses",
            endpoint.host
        )));
    }
    if !allow_remote && addrs.iter().any(|addr| !addr.ip().is_loopback()) {
        return Err(ProofError::Contract(EngineError::SecurityViolation(
            format!(
                "LanguageTool host `{}` resolved to a non-loopback address while allow_remote is false",
                endpoint.host
            ),
        )));
    }
    Ok(addrs)
}

pub(super) fn connect_with_timeout(
    addrs: &[SocketAddr],
    timeout: Duration,
) -> Result<TcpStream, ProofError> {
    let mut last_err = None;
    for addr in addrs {
        match TcpStream::connect_timeout(addr, timeout) {
            Ok(stream) => return Ok(stream),
            Err(err) => last_err = Some(err),
        }
    }
    let detail = last_err.map_or_else(|| "no addresses available".to_owned(), |e| e.to_string());
    Err(ProofError::LanguageTool(format!(
        "failed to connect to LanguageTool server: {detail}"
    )))
}

pub(super) fn build_http_post_request(endpoint: &ParsedEndpoint, form_body: &str) -> String {
    let host_only = if endpoint.host.contains(':') {
        format!("[{}]", endpoint.host)
    } else {
        endpoint.host.clone()
    };
    let host_header = if endpoint.port == 80 {
        host_only
    } else {
        format!("{host_only}:{}", endpoint.port)
    };
    format!(
        "POST {path} HTTP/1.1\r\nHost: {host_header}\r\nContent-Type: application/x-www-form-urlencoded; charset=utf-8\r\nContent-Length: {len}\r\nAccept: application/json\r\nConnection: close\r\n\r\n{form_body}",
        path = endpoint.path,
        len = form_body.len(),
    )
}

pub(super) fn read_http_headers(stream: &mut TcpStream) -> Result<(Vec<u8>, usize), ProofError> {
    let mut buf = Vec::with_capacity(1024);
    let mut chunk = [0u8; 4096];
    loop {
        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            let header_end = pos + 4;
            if header_end > MAX_HTTP_HEADER_BYTES {
                return Err(ProofError::ResourceLimitExceeded(format!(
                    "LanguageTool HTTP response headers exceed {MAX_HTTP_HEADER_BYTES} bytes"
                )));
            }
            return Ok((buf, header_end));
        }
        if buf.len() >= MAX_HTTP_HEADER_BYTES {
            return Err(ProofError::ResourceLimitExceeded(format!(
                "LanguageTool HTTP response headers exceed {MAX_HTTP_HEADER_BYTES} bytes"
            )));
        }
        let read_bytes = stream.read(&mut chunk).map_err(|err| {
            ProofError::LanguageTool(format!("failed reading LanguageTool HTTP headers: {err}"))
        })?;
        if read_bytes == 0 {
            return Err(ProofError::LanguageTool(
                "unexpected EOF while reading LanguageTool HTTP headers".to_owned(),
            ));
        }
        buf.extend_from_slice(&chunk[..read_bytes]);
    }
}

pub(super) fn parse_http_response_meta(header_bytes: &[u8]) -> Result<ResponseMeta, ProofError> {
    let header_str = std::str::from_utf8(header_bytes).map_err(|_| {
        ProofError::LanguageTool("HTTP response headers are not valid UTF-8".to_owned())
    })?;
    let mut lines = header_str.split("\r\n");
    let status_line = lines.next().unwrap_or("");
    validate_http_status_line(status_line)?;

    let mut content_length: Option<usize> = None;
    let mut is_chunked = false;
    for line in lines {
        if line.is_empty() {
            break;
        }
        let Some((name, value)) = line.split_once(':') else {
            continue;
        };
        let name = name.trim();
        let value = value.trim();
        if name.eq_ignore_ascii_case("content-length") {
            let parsed = parse_content_length(value)?;
            if content_length.is_some_and(|prev| prev != parsed) {
                return Err(ProofError::LanguageTool(
                    "conflicting Content-Length headers in HTTP response".to_owned(),
                ));
            }
            content_length = Some(parsed);
        } else if name.eq_ignore_ascii_case("transfer-encoding")
            && value
                .split(',')
                .any(|token| token.trim().eq_ignore_ascii_case("chunked"))
        {
            is_chunked = true;
        }
    }
    if is_chunked && content_length.is_some() {
        return Err(ProofError::LanguageTool(
            "ambiguous HTTP response with both Transfer-Encoding and Content-Length".to_owned(),
        ));
    }
    Ok(ResponseMeta {
        content_length,
        is_chunked,
    })
}

pub(super) fn validate_http_status_line(status_line: &str) -> Result<(), ProofError> {
    let mut parts = status_line.split_whitespace();
    let Some(version) = parts.next() else {
        return Err(ProofError::LanguageTool(
            "missing HTTP status line in LanguageTool response".to_owned(),
        ));
    };
    if !matches!(version, "HTTP/1.1" | "HTTP/1.0") {
        return Err(ProofError::LanguageTool(format!(
            "unsupported HTTP response version `{version}`"
        )));
    }
    let Some(code_str) = parts.next() else {
        return Err(ProofError::LanguageTool(
            "missing HTTP status code in LanguageTool response".to_owned(),
        ));
    };
    let status: u16 = code_str
        .parse()
        .map_err(|_| ProofError::LanguageTool(format!("invalid HTTP status code `{code_str}`")))?;
    if (300..=399).contains(&status) {
        return Err(ProofError::LanguageTool(format!(
            "LanguageTool HTTP redirect ({status}) blocked"
        )));
    }
    if status != 200 {
        return Err(ProofError::LanguageTool(format!(
            "LanguageTool returned HTTP {status}"
        )));
    }
    Ok(())
}

pub(super) fn parse_content_length(value: &str) -> Result<usize, ProofError> {
    if value.is_empty() || !value.bytes().all(|b| b.is_ascii_digit()) {
        return Err(ProofError::LanguageTool(format!(
            "invalid Content-Length `{value}`"
        )));
    }
    let len = value.parse::<usize>().map_err(|_| {
        ProofError::ResourceLimitExceeded("Content-Length overflows usize".to_owned())
    })?;
    if len > MAX_LT_RESPONSE_BYTES {
        return Err(ProofError::ResourceLimitExceeded(format!(
            "LanguageTool Content-Length ({len} bytes) exceeds MAX_LT_RESPONSE_BYTES ({MAX_LT_RESPONSE_BYTES})"
        )));
    }
    Ok(len)
}

pub(super) fn read_http_body(
    stream: &mut TcpStream,
    initial: &[u8],
    meta: &ResponseMeta,
) -> Result<Vec<u8>, ProofError> {
    if meta.is_chunked {
        read_chunked_body(stream, initial)
    } else if let Some(expected_len) = meta.content_length {
        read_fixed_body(stream, initial, expected_len)
    } else {
        read_eof_body(stream, initial)
    }
}

pub(super) fn read_fixed_body(
    stream: &mut TcpStream,
    initial: &[u8],
    expected_len: usize,
) -> Result<Vec<u8>, ProofError> {
    let take = initial.len().min(expected_len);
    let mut body = Vec::with_capacity(expected_len);
    body.extend_from_slice(&initial[..take]);
    let mut buf = [0u8; 8192];
    while body.len() < expected_len {
        let remaining = expected_len - body.len();
        let max_read = remaining.min(buf.len());
        let n = stream.read(&mut buf[..max_read]).map_err(|err| {
            ProofError::LanguageTool(format!("failed reading HTTP response body: {err}"))
        })?;
        if n == 0 {
            return Err(ProofError::LanguageTool(
                "truncated HTTP response body before Content-Length".to_owned(),
            ));
        }
        body.extend_from_slice(&buf[..n]);
    }
    Ok(body)
}

pub(super) fn read_eof_body(stream: &mut TcpStream, initial: &[u8]) -> Result<Vec<u8>, ProofError> {
    if initial.len() > MAX_LT_RESPONSE_BYTES {
        return Err(ProofError::ResourceLimitExceeded(format!(
            "LanguageTool response exceeds MAX_LT_RESPONSE_BYTES ({MAX_LT_RESPONSE_BYTES})"
        )));
    }
    let mut body = initial.to_vec();
    let mut buf = [0u8; 8192];
    loop {
        let n = stream.read(&mut buf).map_err(|err| {
            ProofError::LanguageTool(format!("failed reading HTTP response body: {err}"))
        })?;
        if n == 0 {
            break;
        }
        if body.len().saturating_add(n) > MAX_LT_RESPONSE_BYTES {
            return Err(ProofError::ResourceLimitExceeded(format!(
                "LanguageTool response exceeds MAX_LT_RESPONSE_BYTES ({MAX_LT_RESPONSE_BYTES})"
            )));
        }
        body.extend_from_slice(&buf[..n]);
    }
    Ok(body)
}

pub(super) fn read_chunked_body(
    stream: &mut TcpStream,
    initial: &[u8],
) -> Result<Vec<u8>, ProofError> {
    let mut reader = ChunkReader::new(stream, initial)?;
    let mut decoded = Vec::new();
    loop {
        let line = reader.read_crlf_line()?;
        let hex = line
            .split_once(';')
            .map_or(line.as_str(), |(h, _)| h)
            .trim();
        if hex.is_empty() {
            return Err(ProofError::LanguageTool(
                "empty HTTP chunk size line".to_owned(),
            ));
        }
        let chunk_len = usize::from_str_radix(hex, 16)
            .map_err(|_| ProofError::LanguageTool(format!("invalid HTTP chunk size `{hex}`")))?;
        if chunk_len == 0 {
            while !reader.read_crlf_line()?.is_empty() {}
            return Ok(decoded);
        }
        reader.read_chunk_data(chunk_len, &mut decoded)?;
    }
}

pub(super) fn select_languagetool_language(runs: &[ProofRunInput<'_>]) -> Option<String> {
    let mut tags = BTreeSet::new();
    for run in runs {
        if !run.no_proof && !run.text.is_empty() {
            tags.insert(LanguageTag::from_ooxml(run.lang).as_str().to_owned());
        }
    }
    match tags.len() {
        0 => None,
        1 => tags.into_iter().next(),
        _ => Some("auto".to_owned()),
    }
}

pub(super) fn form_urlencode(input: &str) -> String {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut out = String::with_capacity(input.len());
    for byte in input.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'*') {
            out.push(char::from(byte));
        } else if byte == b' ' {
            out.push('+');
        } else {
            out.push('%');
            out.push(char::from(HEX[usize::from(byte >> 4)]));
            out.push(char::from(HEX[usize::from(byte & 0x0F)]));
        }
    }
    out
}

pub(super) fn parse_languagetool_matches(body: &[u8]) -> Result<Vec<LtMatch>, ProofError> {
    let root = JsonParser::new(body)?.parse_root()?;
    let JsonValue::Object(root_map) = root else {
        return Err(ProofError::LanguageTool(
            "LanguageTool JSON root must be an object".to_owned(),
        ));
    };
    let Some(JsonValue::Array(raw_matches)) = root_map.get("matches") else {
        return Err(ProofError::LanguageTool(
            "LanguageTool JSON response missing `matches` array".to_owned(),
        ));
    };

    let mut out = Vec::with_capacity(raw_matches.len());
    for raw_match in raw_matches {
        out.push(parse_single_lt_match(raw_match)?);
    }
    Ok(out)
}

pub(super) fn parse_single_lt_match(value: &JsonValue) -> Result<LtMatch, ProofError> {
    let JsonValue::Object(map) = value else {
        return Err(ProofError::LanguageTool(
            "LanguageTool match entry must be an object".to_owned(),
        ));
    };
    let offset = parse_json_usize(map.get("offset"), "offset")?;
    let length = parse_json_usize(map.get("length"), "length")?;
    let message = match (
        json_string(map.get("message")),
        json_string(map.get("shortMessage")),
    ) {
        (Some(msg), _) if !msg.is_empty() => msg.to_owned(),
        (_, Some(short)) if !short.is_empty() => short.to_owned(),
        _ => "LanguageTool suggestion".to_owned(),
    };

    let mut replacements = Vec::new();
    if let Some(JsonValue::Array(items)) = map.get("replacements") {
        for item in items.iter().take(MAX_SUGGESTIONS_PER_WORD) {
            if let JsonValue::Object(rep_obj) = item
                && let Some(val) = json_string(rep_obj.get("value"))
            {
                replacements.push(val.to_owned());
            }
        }
    }

    let (rule_id, issue_type) = match map.get("rule") {
        Some(JsonValue::Object(rule_obj)) => (
            json_string(rule_obj.get("id"))
                .unwrap_or_default()
                .to_owned(),
            json_string(rule_obj.get("issueType")).map(str::to_owned),
        ),
        _ => (String::new(), None),
    };

    Ok(LtMatch {
        offset,
        length,
        message,
        replacements,
        rule_id,
        issue_type,
    })
}

pub(super) fn parse_json_usize(val: Option<&JsonValue>, field: &str) -> Result<usize, ProofError> {
    let Some(JsonValue::Number(raw)) = val else {
        return Err(ProofError::LanguageTool(format!(
            "LanguageTool match missing integer field `{field}`"
        )));
    };
    raw.parse::<usize>().map_err(|_| {
        ProofError::LanguageTool(format!("LanguageTool match invalid `{field}`: `{raw}`"))
    })
}

pub(super) fn json_string(val: Option<&JsonValue>) -> Option<&str> {
    match val {
        Some(JsonValue::String(s)) => Some(s.as_str()),
        _ => None,
    }
}

pub(super) fn convert_matches_to_spans(
    paragraph_id: NodeId,
    flattened: &FlattenedParagraph,
    matches: Vec<LtMatch>,
) -> Vec<ProofSpan> {
    let scalar_offsets = build_scalar_offset_table(&flattened.text);
    let mut spans = Vec::new();
    for m in matches {
        if spans.len() >= MAX_LT_MATCHES_PER_PARAGRAPH {
            break;
        }
        let Some(end_scalar) = m.offset.checked_add(m.length) else {
            continue;
        };
        let Some(&(byte_start, utf16_start)) = scalar_offsets.get(m.offset) else {
            continue;
        };
        let Some(&(byte_end, utf16_end)) = scalar_offsets.get(end_scalar) else {
            continue;
        };
        if span_overlaps_no_proof(flattened, byte_start, byte_end) {
            continue;
        }

        let (category, severity) = map_issue_type(m.issue_type.as_deref());
        let trimmed_rule = m.rule_id.trim();
        let code = if trimmed_rule.is_empty() {
            "languagetool.unknown".to_owned()
        } else if trimmed_rule.starts_with("languagetool.") {
            trimmed_rule.to_owned()
        } else {
            format!("languagetool.{trimmed_rule}")
        };
        spans.push(ProofSpan {
            paragraph_id,
            utf16_start,
            utf16_end,
            category,
            severity,
            code,
            message: m.message,
            suggestions: m.replacements,
            compliance: None,
        });
    }
    spans.sort_by_key(|span| {
        (
            span.utf16_start,
            span.utf16_end,
            span.category,
            span.severity,
        )
    });
    spans
}

pub(super) fn span_overlaps_no_proof(
    flattened: &FlattenedParagraph,
    byte_start: usize,
    byte_end: usize,
) -> bool {
    if byte_start < byte_end {
        return flattened.overlaps_no_proof(byte_start..byte_end);
    }
    flattened
        .runs
        .iter()
        .any(|meta| meta.no_proof && meta.range.start <= byte_start && byte_start < meta.range.end)
}

pub(super) fn build_scalar_offset_table(text: &str) -> Vec<(usize, u32)> {
    let mut table = Vec::with_capacity(text.chars().count() + 1);
    let mut utf16 = 0u32;
    for (byte_idx, ch) in text.char_indices() {
        table.push((byte_idx, utf16));
        utf16 = utf16.saturating_add(ch.len_utf16() as u32);
    }
    table.push((text.len(), utf16));
    table
}

pub(super) fn map_issue_type(issue_type: Option<&str>) -> (ProofCategory, ProofSeverity) {
    match issue_type.map(str::trim) {
        Some(t) if t.eq_ignore_ascii_case("misspelling") => {
            (ProofCategory::Spelling, ProofSeverity::Error)
        }
        Some(t)
            if t.eq_ignore_ascii_case("style")
                || t.eq_ignore_ascii_case("typographical")
                || t.eq_ignore_ascii_case("whitespace")
                || t.eq_ignore_ascii_case("register")
                || t.eq_ignore_ascii_case("redundancy") =>
        {
            (ProofCategory::Style, ProofSeverity::Suggestion)
        }
        _ => (ProofCategory::Grammar, ProofSeverity::Warning),
    }
}
