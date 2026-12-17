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

mod paragraph_languagetool;
#[cfg(test)]
use self::paragraph_languagetool::parse_languagetool_matches;
use self::paragraph_languagetool::{
    build_http_post_request, connect_with_timeout, parse_http_response_meta, read_http_body,
    read_http_headers, resolve_target_addrs,
};
pub use self::paragraph_languagetool::{
    check_paragraph_with_languagetool, validate_languagetool_endpoint,
};

#[derive(Debug, Clone, Copy)]
struct ResponseMeta {
    content_length: Option<usize>,
    is_chunked: bool,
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

#[cfg(test)]
mod tests;
