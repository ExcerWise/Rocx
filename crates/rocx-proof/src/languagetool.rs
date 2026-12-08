use std::collections::{BTreeMap, BTreeSet};
use std::io::{Read, Write};
use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr, TcpStream, ToSocketAddrs};
use std::time::Duration;

use rocx_contracts::{EngineError, LanguageToolConfig, NodeId};

use crate::ProofError;
use crate::language::{LanguageTag, ProofRunInput};
use crate::limits::{
    MAX_LT_MATCHES_PER_PARAGRAPH, MAX_LT_REQUEST_BYTES, MAX_LT_RESPONSE_BYTES,
    MAX_SUGGESTIONS_PER_WORD,
};
use crate::rules::{FlattenedParagraph, ProofCategory, ProofSeverity, ProofSpan};

const MAX_HTTP_HEADER_BYTES: usize = 16 * 1024;
const MAX_CHUNK_LINE_BYTES: usize = 4 * 1024;
const MAX_CHUNKED_OVERHEAD_BYTES: usize = 64 * 1024;
const MAX_JSON_DEPTH: usize = 32;

/// Validated HTTP endpoint parts produced by [`validate_languagetool_endpoint`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedEndpoint {
    /// Target host name or IP literal (without IPv6 brackets).
    pub host: String,
    /// Target TCP port (`80` when omitted).
    pub port: u16,
    /// Request path and optional query component beginning with `'/'`.
    pub path: String,
    /// True when `host` is an explicit loopback address (`127.0.0.1`, `localhost`, or `::1`).
    pub is_loopback: bool,
}

/// Transport abstraction for issuing LanguageTool `/v2/check` HTTP `POST` requests.
pub trait LanguageToolTransport: Send + Sync {
    /// Posts URL-encoded `form_body` to the configured endpoint and returns the raw HTTP body bytes.
    fn post_check(&self, cfg: &LanguageToolConfig, form_body: &str) -> Result<Vec<u8>, ProofError>;
}

/// Hardened synchronous HTTP/1.1 client over `std::net::TcpStream` with strict SSRF and size bounds.
#[derive(Debug, Clone, Copy, Default)]
pub struct LoopbackHttpTransport;

impl LanguageToolTransport for LoopbackHttpTransport {
    fn post_check(&self, cfg: &LanguageToolConfig, form_body: &str) -> Result<Vec<u8>, ProofError> {
        let endpoint = validate_languagetool_endpoint(cfg)?;
        if form_body.len() > MAX_LT_REQUEST_BYTES {
            return Err(ProofError::ResourceLimitExceeded(format!(
                "LanguageTool request body ({} bytes) exceeds MAX_LT_REQUEST_BYTES ({MAX_LT_REQUEST_BYTES})",
                form_body.len()
            )));
        }

        let timeout = Duration::from_millis(u64::from(cfg.timeout_ms));
        let addrs = resolve_target_addrs(&endpoint, cfg.allow_remote)?;
        let mut stream = connect_with_timeout(&addrs, timeout)?;
        stream.set_read_timeout(Some(timeout)).map_err(|err| {
            ProofError::LanguageTool(format!("failed to set read timeout: {err}"))
        })?;
        stream.set_write_timeout(Some(timeout)).map_err(|err| {
            ProofError::LanguageTool(format!("failed to set write timeout: {err}"))
        })?;

        let request = build_http_post_request(&endpoint, form_body);
        stream
            .write_all(request.as_bytes())
            .and_then(|()| stream.flush())
            .map_err(|err| {
                ProofError::LanguageTool(format!("failed to write HTTP request: {err}"))
            })?;

        let (raw, header_end) = read_http_headers(&mut stream)?;
        let meta = parse_http_response_meta(&raw[..header_end])?;
        read_http_body(&mut stream, &raw[header_end..], &meta)
    }
}

/// Summary and diagnostic spans produced by an optional LanguageTool check pass.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct LanguageToolCheckReport {
    /// Number of paragraphs actually dispatched to LanguageTool (`0` or `1`).
    pub checked_paragraphs: usize,
    /// Number of diagnostics retained after bounds and `w:noProof` filtering.
    pub match_count: usize,
    /// Human-readable reason when LanguageTool degraded or skipped checking.
    pub degraded_reason: Option<String>,
    /// Mapped diagnostics anchored to paragraph UTF-16 coordinates.
    pub spans: Vec<ProofSpan>,
}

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

fn degraded_report(reason: String) -> LanguageToolCheckReport {
    LanguageToolCheckReport {
        checked_paragraphs: 0,
        match_count: 0,
        degraded_reason: Some(reason),
        spans: Vec::new(),
    }
}

fn split_authority_and_path(rest: &str) -> Result<(&str, String), ProofError> {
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

fn parse_authority(authority: &str) -> Result<(String, u16), ProofError> {
    if authority.starts_with('[') {
        parse_ipv6_authority(authority)
    } else {
        parse_host_port_authority(authority)
    }
}

fn parse_ipv6_authority(authority: &str) -> Result<(String, u16), ProofError> {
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

fn parse_host_port_authority(authority: &str) -> Result<(String, u16), ProofError> {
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

fn is_valid_hostname(host: &str) -> bool {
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

fn parse_port(raw: &str) -> Result<u16, ProofError> {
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

fn resolve_target_addrs(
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

fn connect_with_timeout(addrs: &[SocketAddr], timeout: Duration) -> Result<TcpStream, ProofError> {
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

fn build_http_post_request(endpoint: &ParsedEndpoint, form_body: &str) -> String {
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

fn read_http_headers(stream: &mut TcpStream) -> Result<(Vec<u8>, usize), ProofError> {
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

#[derive(Debug, Clone, Copy)]
struct ResponseMeta {
    content_length: Option<usize>,
    is_chunked: bool,
}

fn parse_http_response_meta(header_bytes: &[u8]) -> Result<ResponseMeta, ProofError> {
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

fn validate_http_status_line(status_line: &str) -> Result<(), ProofError> {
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

fn parse_content_length(value: &str) -> Result<usize, ProofError> {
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

fn read_http_body(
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

fn read_fixed_body(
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

fn read_eof_body(stream: &mut TcpStream, initial: &[u8]) -> Result<Vec<u8>, ProofError> {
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

struct ChunkReader<'a> {
    stream: &'a mut TcpStream,
    buf: Vec<u8>,
    cursor: usize,
    total_raw: usize,
}

impl<'a> ChunkReader<'a> {
    fn new(stream: &'a mut TcpStream, initial: &[u8]) -> Result<Self, ProofError> {
        let total_raw = initial.len();
        if total_raw > MAX_LT_RESPONSE_BYTES + MAX_CHUNKED_OVERHEAD_BYTES {
            return Err(ProofError::ResourceLimitExceeded(format!(
                "chunked LanguageTool response exceeds MAX_LT_RESPONSE_BYTES ({MAX_LT_RESPONSE_BYTES})"
            )));
        }
        Ok(Self {
            stream,
            buf: initial.to_vec(),
            cursor: 0,
            total_raw,
        })
    }

    fn fill_more(&mut self) -> Result<bool, ProofError> {
        if self.cursor > 4096 {
            self.buf.drain(..self.cursor);
            self.cursor = 0;
        }
        let mut tmp = [0u8; 4096];
        let n = self.stream.read(&mut tmp).map_err(|err| {
            ProofError::LanguageTool(format!("failed reading chunked HTTP body: {err}"))
        })?;
        if n == 0 {
            return Ok(false);
        }
        self.total_raw = self.total_raw.saturating_add(n);
        if self.total_raw > MAX_LT_RESPONSE_BYTES + MAX_CHUNKED_OVERHEAD_BYTES {
            return Err(ProofError::ResourceLimitExceeded(format!(
                "chunked LanguageTool response exceeds MAX_LT_RESPONSE_BYTES ({MAX_LT_RESPONSE_BYTES})"
            )));
        }
        self.buf.extend_from_slice(&tmp[..n]);
        Ok(true)
    }

    fn read_crlf_line(&mut self) -> Result<String, ProofError> {
        loop {
            if let Some(rel) = self.buf[self.cursor..]
                .windows(2)
                .position(|w| w == b"\r\n")
            {
                let line = std::str::from_utf8(&self.buf[self.cursor..self.cursor + rel])
                    .map_err(|_| {
                        ProofError::LanguageTool("invalid UTF-8 in chunk header".to_owned())
                    })?
                    .to_owned();
                self.cursor += rel + 2;
                return Ok(line);
            }
            if self.buf.len() - self.cursor > MAX_CHUNK_LINE_BYTES {
                return Err(ProofError::ResourceLimitExceeded(
                    "HTTP chunk header line exceeds maximum length".to_owned(),
                ));
            }
            if !self.fill_more()? {
                return Err(ProofError::LanguageTool(
                    "unexpected EOF in chunked HTTP response".to_owned(),
                ));
            }
        }
    }

    fn read_chunk_data(&mut self, chunk_len: usize, out: &mut Vec<u8>) -> Result<(), ProofError> {
        let Some(new_total) = out.len().checked_add(chunk_len) else {
            return Err(ProofError::ResourceLimitExceeded(
                "chunk length overflow".to_owned(),
            ));
        };
        if new_total > MAX_LT_RESPONSE_BYTES {
            return Err(ProofError::ResourceLimitExceeded(format!(
                "chunked LanguageTool body exceeds MAX_LT_RESPONSE_BYTES ({MAX_LT_RESPONSE_BYTES})"
            )));
        }

        let mut remaining = chunk_len;
        while remaining > 0 {
            let avail = self.buf.len() - self.cursor;
            if avail == 0 {
                if !self.fill_more()? {
                    return Err(ProofError::LanguageTool(
                        "unexpected EOF inside HTTP chunk payload".to_owned(),
                    ));
                }
                continue;
            }
            let take = avail.min(remaining);
            out.extend_from_slice(&self.buf[self.cursor..self.cursor + take]);
            self.cursor += take;
            remaining -= take;
        }

        while self.buf.len() - self.cursor < 2 {
            if !self.fill_more()? {
                return Err(ProofError::LanguageTool(
                    "unexpected EOF waiting for HTTP chunk CRLF".to_owned(),
                ));
            }
        }
        if &self.buf[self.cursor..self.cursor + 2] != b"\r\n" {
            return Err(ProofError::LanguageTool(
                "missing CRLF delimiter after HTTP chunk payload".to_owned(),
            ));
        }
        self.cursor += 2;
        Ok(())
    }
}

fn read_chunked_body(stream: &mut TcpStream, initial: &[u8]) -> Result<Vec<u8>, ProofError> {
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

fn select_languagetool_language(runs: &[ProofRunInput<'_>]) -> Option<String> {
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

fn form_urlencode(input: &str) -> String {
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

#[derive(Debug)]
struct LtMatch {
    offset: usize,
    length: usize,
    message: String,
    replacements: Vec<String>,
    rule_id: String,
    issue_type: Option<String>,
}

#[derive(Debug)]
enum JsonValue {
    Null,
    Bool,
    Number(String),
    String(String),
    Array(Vec<JsonValue>),
    Object(BTreeMap<String, JsonValue>),
}

struct JsonParser<'a> {
    text: &'a str,
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> JsonParser<'a> {
    fn new(raw: &'a [u8]) -> Result<Self, ProofError> {
        let text = std::str::from_utf8(raw).map_err(|_| {
            ProofError::LanguageTool("invalid UTF-8 sequence in LanguageTool JSON".to_owned())
        })?;
        Ok(Self {
            text,
            bytes: text.as_bytes(),
            pos: 0,
        })
    }

    fn skip_ws(&mut self) {
        while let Some(&b) = self.bytes.get(self.pos) {
            if matches!(b, b' ' | b'\t' | b'\r' | b'\n') {
                self.pos += 1;
            } else {
                break;
            }
        }
    }

    fn parse_root(&mut self) -> Result<JsonValue, ProofError> {
        let value = self.parse_value(0)?;
        self.skip_ws();
        if self.pos != self.bytes.len() {
            return Err(ProofError::LanguageTool(
                "trailing characters after LanguageTool JSON payload".to_owned(),
            ));
        }
        Ok(value)
    }

    fn parse_value(&mut self, depth: usize) -> Result<JsonValue, ProofError> {
        if depth > MAX_JSON_DEPTH {
            return Err(ProofError::ResourceLimitExceeded(format!(
                "LanguageTool JSON nesting exceeds MAX_JSON_DEPTH ({MAX_JSON_DEPTH})"
            )));
        }
        self.skip_ws();
        let Some(&b) = self.bytes.get(self.pos) else {
            return Err(ProofError::LanguageTool(
                "unexpected EOF in LanguageTool JSON".to_owned(),
            ));
        };
        match b {
            b'{' => self.parse_object(depth + 1),
            b'[' => self.parse_array(depth + 1),
            b'"' => self.parse_string().map(JsonValue::String),
            b't' => self.expect_literal(b"true", JsonValue::Bool),
            b'f' => self.expect_literal(b"false", JsonValue::Bool),
            b'n' => self.expect_literal(b"null", JsonValue::Null),
            b'-' | b'0'..=b'9' => self.parse_number(),
            _ => Err(ProofError::LanguageTool(format!(
                "unexpected byte `{}` in LanguageTool JSON",
                char::from(b)
            ))),
        }
    }

    fn expect_literal(
        &mut self,
        literal: &[u8],
        value: JsonValue,
    ) -> Result<JsonValue, ProofError> {
        if self.bytes.get(self.pos..self.pos + literal.len()) == Some(literal) {
            self.pos += literal.len();
            Ok(value)
        } else {
            Err(ProofError::LanguageTool(
                "invalid JSON literal in LanguageTool response".to_owned(),
            ))
        }
    }

    fn parse_object(&mut self, depth: usize) -> Result<JsonValue, ProofError> {
        if depth > MAX_JSON_DEPTH {
            return Err(ProofError::ResourceLimitExceeded(format!(
                "LanguageTool JSON nesting exceeds MAX_JSON_DEPTH ({MAX_JSON_DEPTH})"
            )));
        }
        self.pos += 1;
        let mut map = BTreeMap::new();
        self.skip_ws();
        if self.bytes.get(self.pos) == Some(&b'}') {
            self.pos += 1;
            return Ok(JsonValue::Object(map));
        }
        loop {
            self.skip_ws();
            let key = self.parse_string()?;
            self.skip_ws();
            if self.bytes.get(self.pos) != Some(&b':') {
                return Err(ProofError::LanguageTool(
                    "expected `:` in LanguageTool JSON object".to_owned(),
                ));
            }
            self.pos += 1;
            let val = self.parse_value(depth)?;
            map.insert(key, val);
            self.skip_ws();
            match self.bytes.get(self.pos) {
                Some(&b',') => self.pos += 1,
                Some(&b'}') => {
                    self.pos += 1;
                    return Ok(JsonValue::Object(map));
                }
                _ => {
                    return Err(ProofError::LanguageTool(
                        "expected `,` or `}` in LanguageTool JSON object".to_owned(),
                    ));
                }
            }
        }
    }

    fn parse_array(&mut self, depth: usize) -> Result<JsonValue, ProofError> {
        if depth > MAX_JSON_DEPTH {
            return Err(ProofError::ResourceLimitExceeded(format!(
                "LanguageTool JSON nesting exceeds MAX_JSON_DEPTH ({MAX_JSON_DEPTH})"
            )));
        }
        self.pos += 1;
        let mut items = Vec::new();
        self.skip_ws();
        if self.bytes.get(self.pos) == Some(&b']') {
            self.pos += 1;
            return Ok(JsonValue::Array(items));
        }
        loop {
            items.push(self.parse_value(depth)?);
            self.skip_ws();
            match self.bytes.get(self.pos) {
                Some(&b',') => self.pos += 1,
                Some(&b']') => {
                    self.pos += 1;
                    return Ok(JsonValue::Array(items));
                }
                _ => {
                    return Err(ProofError::LanguageTool(
                        "expected `,` or `]` in LanguageTool JSON array".to_owned(),
                    ));
                }
            }
        }
    }

    fn parse_string(&mut self) -> Result<String, ProofError> {
        if self.bytes.get(self.pos) != Some(&b'"') {
            return Err(ProofError::LanguageTool(
                "expected JSON string in LanguageTool response".to_owned(),
            ));
        }
        self.pos += 1;
        let mut out = String::new();
        loop {
            let run_start = self.pos;
            while let Some(&b) = self.bytes.get(self.pos) {
                if b < 0x20 || b == b'"' || b == b'\\' {
                    break;
                }
                self.pos += 1;
            }
            if let Some(chunk) = self.text.get(run_start..self.pos) {
                out.push_str(chunk);
            }
            let Some(&b) = self.bytes.get(self.pos) else {
                return Err(ProofError::LanguageTool(
                    "unterminated JSON string in LanguageTool response".to_owned(),
                ));
            };
            if b == b'"' {
                self.pos += 1;
                return Ok(out);
            }
            if b < 0x20 {
                return Err(ProofError::LanguageTool(
                    "unescaped control byte in JSON string".to_owned(),
                ));
            }
            self.pos += 1;
            self.parse_escape(&mut out)?;
        }
    }

    fn parse_escape(&mut self, out: &mut String) -> Result<(), ProofError> {
        let Some(&esc) = self.bytes.get(self.pos) else {
            return Err(ProofError::LanguageTool(
                "unterminated escape sequence in JSON string".to_owned(),
            ));
        };
        self.pos += 1;
        let mapped = match esc {
            b'"' => '"',
            b'\\' => '\\',
            b'/' => '/',
            b'b' => '\u{0008}',
            b'f' => '\u{000C}',
            b'n' => '\n',
            b'r' => '\r',
            b't' => '\t',
            b'u' => return self.parse_unicode_escape(out),
            _ => {
                return Err(ProofError::LanguageTool(
                    "invalid escape character in JSON string".to_owned(),
                ));
            }
        };
        out.push(mapped);
        Ok(())
    }

    fn parse_unicode_escape(&mut self, out: &mut String) -> Result<(), ProofError> {
        let code = self.read_hex_u16()?;
        if (0xD800..=0xDBFF).contains(&code) {
            if self.bytes.get(self.pos..self.pos + 2) != Some(b"\\u") {
                return Err(ProofError::LanguageTool(
                    "lone high surrogate in JSON string".to_owned(),
                ));
            }
            self.pos += 2;
            let low = self.read_hex_u16()?;
            if !(0xDC00..=0xDFFF).contains(&low) {
                return Err(ProofError::LanguageTool(
                    "invalid low surrogate in JSON string".to_owned(),
                ));
            }
            let combined = 0x10000 + ((u32::from(code) - 0xD800) << 10) + (u32::from(low) - 0xDC00);
            let ch = char::from_u32(combined).ok_or_else(|| {
                ProofError::LanguageTool("invalid surrogate scalar in JSON string".to_owned())
            })?;
            out.push(ch);
            return Ok(());
        }
        let ch = char::from_u32(u32::from(code))
            .ok_or_else(|| ProofError::LanguageTool("lone surrogate in JSON string".to_owned()))?;
        out.push(ch);
        Ok(())
    }

    fn read_hex_u16(&mut self) -> Result<u16, ProofError> {
        let slice = self.bytes.get(self.pos..self.pos + 4).ok_or_else(|| {
            ProofError::LanguageTool("truncated \\uXXXX escape in JSON string".to_owned())
        })?;
        if !slice.iter().all(u8::is_ascii_hexdigit) {
            return Err(ProofError::LanguageTool(
                "invalid hex digit in \\uXXXX escape in JSON string".to_owned(),
            ));
        }
        let hex = self.text.get(self.pos..self.pos + 4).ok_or_else(|| {
            ProofError::LanguageTool("non-UTF8 \\uXXXX escape in JSON string".to_owned())
        })?;
        self.pos += 4;
        u16::from_str_radix(hex, 16).map_err(|_| {
            ProofError::LanguageTool(format!("invalid \\u{hex} escape in JSON string"))
        })
    }

    fn parse_number(&mut self) -> Result<JsonValue, ProofError> {
        let start = self.pos;
        if self.bytes.get(self.pos) == Some(&b'-') {
            self.pos += 1;
        }
        self.consume_int()?;
        if self.bytes.get(self.pos) == Some(&b'.') {
            self.pos += 1;
            self.consume_digits()?;
        }
        if matches!(self.bytes.get(self.pos), Some(b'e' | b'E')) {
            self.pos += 1;
            if matches!(self.bytes.get(self.pos), Some(b'+' | b'-')) {
                self.pos += 1;
            }
            self.consume_digits()?;
        }
        let num = self
            .text
            .get(start..self.pos)
            .ok_or_else(|| ProofError::LanguageTool("invalid JSON number".to_owned()))?;
        Ok(JsonValue::Number(num.to_owned()))
    }

    fn consume_int(&mut self) -> Result<(), ProofError> {
        match self.bytes.get(self.pos) {
            Some(&b'0') => {
                self.pos += 1;
                if self.bytes.get(self.pos).is_some_and(u8::is_ascii_digit) {
                    return Err(ProofError::LanguageTool(
                        "leading zero in JSON number".to_owned(),
                    ));
                }
                Ok(())
            }
            Some(b'1'..=b'9') => {
                self.pos += 1;
                while self.bytes.get(self.pos).is_some_and(u8::is_ascii_digit) {
                    self.pos += 1;
                }
                Ok(())
            }
            _ => Err(ProofError::LanguageTool(
                "expected digits in JSON number".to_owned(),
            )),
        }
    }

    fn consume_digits(&mut self) -> Result<(), ProofError> {
        let start = self.pos;
        while self.bytes.get(self.pos).is_some_and(u8::is_ascii_digit) {
            self.pos += 1;
        }
        if self.pos == start {
            return Err(ProofError::LanguageTool(
                "expected digits in JSON number".to_owned(),
            ));
        }
        Ok(())
    }
}

fn parse_languagetool_matches(body: &[u8]) -> Result<Vec<LtMatch>, ProofError> {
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

fn parse_single_lt_match(value: &JsonValue) -> Result<LtMatch, ProofError> {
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

fn parse_json_usize(val: Option<&JsonValue>, field: &str) -> Result<usize, ProofError> {
    let Some(JsonValue::Number(raw)) = val else {
        return Err(ProofError::LanguageTool(format!(
            "LanguageTool match missing integer field `{field}`"
        )));
    };
    raw.parse::<usize>().map_err(|_| {
        ProofError::LanguageTool(format!("LanguageTool match invalid `{field}`: `{raw}`"))
    })
}

fn json_string(val: Option<&JsonValue>) -> Option<&str> {
    match val {
        Some(JsonValue::String(s)) => Some(s.as_str()),
        _ => None,
    }
}

fn convert_matches_to_spans(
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

fn span_overlaps_no_proof(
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

fn build_scalar_offset_table(text: &str) -> Vec<(usize, u32)> {
    let mut table = Vec::with_capacity(text.chars().count() + 1);
    let mut utf16 = 0u32;
    for (byte_idx, ch) in text.char_indices() {
        table.push((byte_idx, utf16));
        utf16 = utf16.saturating_add(ch.len_utf16() as u32);
    }
    table.push((text.len(), utf16));
    table
}

fn map_issue_type(issue_type: Option<&str>) -> (ProofCategory, ProofSeverity) {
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

#[cfg(test)]
mod tests {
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
        MAX_SUGGESTIONS_PER_WORD, ProofCategory, ProofEngine, ProofError, ProofRunInput,
        ProofSeverity, hash_paragraph_runs,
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
        let (chunk_port, chunk_handle) =
            spawn_single_response_server(1, chunked.into_bytes(), |_| {});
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
        let dead_report =
            check_paragraph_with_languagetool(transport, &dead_cfg, NodeId(13), &runs)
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
            b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nTransfer-Encoding: chunked\r\n\r\n{}"
                .to_vec(),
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
        let (hdr_port, hdr_handle) =
            spawn_single_response_server(1, huge_headers.into_bytes(), |_| {});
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
        let report = check_paragraph_with_languagetool(
            &StaticTransport(zero_len_json),
            &cfg,
            NodeId(91),
            &runs,
        )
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
        let valid =
            br#"{"matches":[{"message":"\u0041\u00e9\ud83d\ude00","offset":0,"length":1}]}"#;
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
}
