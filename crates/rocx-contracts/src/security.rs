use std::path::Path;

use serde::{Deserialize, Serialize};

const ALLOWED_URL_SCHEMES: &[&str] = &["http://", "https://", "mailto:", "tel:", "ftp://"];

/// 8-budget `office_oxide`-inspired resource and anti-amplification limits.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResourceLimits {
    /// Maximum uncompressed byte size for a single OPC part (`256 MiB`).
    pub max_part_bytes: usize,
    /// Maximum aggregate uncompressed byte size across an entire package (`512 MiB`).
    pub max_package_bytes: usize,
    /// Maximum number of ZIP entries permitted in a single package (`10_000`).
    pub max_package_entries: usize,
    /// Minimum uncompressed size before the compression-ratio guard applies (`64 KiB`).
    pub inflate_ratio_floor_bytes: usize,
    /// Maximum allowed uncompressed-to-compressed inflation ratio (`100`).
    pub max_inflate_ratio: usize,
    /// Maximum working-memory budget for decoded trees and caches (`512 MiB`).
    pub max_memory_bytes: usize,
    /// Maximum aggregate character count permitted across document text (`50_000_000`).
    pub max_text_chars: usize,
    /// Maximum XML element nesting depth (`256`).
    pub max_xml_depth: usize,
    /// Maximum total XML nodes permitted per part/package (`2_000_000`).
    pub max_xml_nodes: usize,
    /// Maximum nesting depth for embedded packages (`4`).
    pub max_embedded_depth: usize,
    /// Maximum number of embedded packages permitted (`32`).
    pub max_embedded_packages: usize,
    /// Maximum import warnings retained per document (`1_000`).
    pub max_warnings: usize,
    /// Maximum Markdown AST elements accepted on import (`200_000`).
    pub max_markdown_elements: usize,
    /// Maximum Markdown list items accepted on import (`50_000`).
    pub max_markdown_list_items: usize,
    /// Maximum Markdown table cells accepted on import (`100_000`).
    pub max_markdown_table_cells: usize,
    /// Maximum line length for the loopback control protocol (`1 MiB`).
    pub max_control_line_bytes: usize,
}

impl ResourceLimits {
    /// Default conservative limits enforced across `Rocx`.
    pub const DEFAULT: Self = Self {
        max_part_bytes: 256 * 1024 * 1024,
        max_package_bytes: 512 * 1024 * 1024,
        max_package_entries: 10_000,
        inflate_ratio_floor_bytes: 64 * 1024,
        max_inflate_ratio: 100,
        max_memory_bytes: 512 * 1024 * 1024,
        max_text_chars: 50_000_000,
        max_xml_depth: 256,
        max_xml_nodes: 2_000_000,
        max_embedded_depth: 4,
        max_embedded_packages: 32,
        max_warnings: 1_000,
        max_markdown_elements: 200_000,
        max_markdown_list_items: 50_000,
        max_markdown_table_cells: 100_000,
        max_control_line_bytes: 1024 * 1024,
    };

    /// Elevated limits used for explicit user-confirmed oversized-document retries (`max_xml_nodes = 5_000_000`).
    pub const ELEVATED: Self = Self {
        max_xml_nodes: 5_000_000,
        ..Self::DEFAULT
    };
}

impl Default for ResourceLimits {
    fn default() -> Self {
        Self::DEFAULT
    }
}

fn strip_ascii_prefix_ignore_case<'a>(input: &'a str, prefix: &str) -> Option<&'a str> {
    let head = input.get(..prefix.len())?;
    if head.eq_ignore_ascii_case(prefix) {
        Some(&input[prefix.len()..])
    } else {
        None
    }
}

/// Sanitizes a hyperlink target URL at the trust boundary.
///
/// Strips `\t`, `\r`, and `\n`, trims outer whitespace, rejects any remaining control
/// characters, and accepts only allowlisted schemes (`http://`, `https://`, `mailto:`,
/// `tel:`, `ftp://`).
#[must_use]
pub fn sanitize_hyperlink_url(raw: &str) -> Option<String> {
    let stripped: String = raw
        .chars()
        .filter(|&c| !matches!(c, '\t' | '\r' | '\n'))
        .collect();
    let trimmed = stripped.trim();
    if trimmed.is_empty() || trimmed.chars().any(char::is_control) {
        return None;
    }

    for &scheme in ALLOWED_URL_SCHEMES {
        if let Some(rest) = strip_ascii_prefix_ignore_case(trimmed, scheme) {
            if rest.is_empty() {
                return None;
            }
            if scheme.ends_with("://") && (rest.starts_with('/') || rest.starts_with('\\')) {
                return None;
            }
            return Some(format!("{scheme}{rest}"));
        }
    }

    None
}

/// Trust classification for an OOXML `<w:attachedTemplate>` target.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum TemplateTargetPolicy {
    /// Local `.dotx` strictly inside the trusted application templates directory.
    AllowAutoUpdate,
    /// Local `.dotx` outside the trusted directory; requires explicit user confirmation.
    PromptUserLocal,
    /// UNC or non-local `file://host/...` share path; blocked to prevent SMB NTLM leaks.
    BlockUnc,
    /// Remote HTTP(S)/FTP target; blocked from automatic download.
    BlockRemote,
    /// Empty, malformed, disallowed scheme, or non-`.dotx` target.
    Invalid,
}

fn strip_ascii_controls_and_trim(raw: &str) -> String {
    let stripped: String = raw.chars().filter(|c| !c.is_ascii_control()).collect();
    stripped.trim().to_owned()
}

fn is_windows_drive_prefix(s: &str) -> bool {
    let bytes = s.as_bytes();
    bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':'
}

fn extract_uri_scheme(s: &str) -> Option<&str> {
    let first_sep = s.find(['/', '\\']);
    let colon_idx = s.find(':')?;
    if let Some(sep_idx) = first_sep
        && colon_idx > sep_idx
    {
        return None;
    }
    if colon_idx == 1 && is_windows_drive_prefix(s) {
        return None;
    }
    let scheme = &s[..colon_idx];
    if scheme.is_empty() {
        return None;
    }
    Some(scheme)
}

fn strip_leading_slash_for_windows_drive(path: &str) -> String {
    let bytes = path.as_bytes();
    if bytes.len() >= 3
        && (bytes[0] == b'/' || bytes[0] == b'\\')
        && bytes[1].is_ascii_alphabetic()
        && bytes[2] == b':'
        && (bytes.len() == 3 || bytes[3] == b'/' || bytes[3] == b'\\')
    {
        return path[1..].to_owned();
    }
    path.to_owned()
}

fn starts_with_double_separator(s: &str) -> bool {
    matches!(s.as_bytes(), [b'/' | b'\\', b'/' | b'\\', ..])
}

fn hex_nibble(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

fn percent_decode_utf8(input: &str) -> Result<String, TemplateTargetPolicy> {
    let bytes = input.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut idx = 0;

    while idx < bytes.len() {
        if bytes[idx] == b'%' {
            let hi = bytes.get(idx + 1).copied().and_then(hex_nibble);
            let lo = bytes.get(idx + 2).copied().and_then(hex_nibble);
            let (Some(hi), Some(lo)) = (hi, lo) else {
                return Err(TemplateTargetPolicy::Invalid);
            };
            decoded.push((hi << 4) | lo);
            idx += 3;
        } else {
            decoded.push(bytes[idx]);
            idx += 1;
        }
    }

    let text = String::from_utf8(decoded).map_err(|_| TemplateTargetPolicy::Invalid)?;
    if text.chars().any(char::is_control) {
        return Err(TemplateTargetPolicy::Invalid);
    }
    Ok(text)
}

fn parse_file_uri_to_local_path(after_colon: &str) -> Result<String, TemplateTargetPolicy> {
    if let Some(after_slashes) = after_colon.strip_prefix("//") {
        let (raw_host, raw_rest) = match after_slashes.find(['/', '\\']) {
            Some(idx) => (&after_slashes[..idx], &after_slashes[idx..]),
            None => (after_slashes, ""),
        };
        let host = percent_decode_utf8(raw_host)?;
        if host.contains('/') || host.contains('\\') {
            return Err(TemplateTargetPolicy::Invalid);
        }
        if !host.is_empty() && !host.eq_ignore_ascii_case("localhost") {
            return Err(TemplateTargetPolicy::BlockUnc);
        }
        if raw_rest.is_empty() {
            return Err(TemplateTargetPolicy::Invalid);
        }
        if starts_with_double_separator(raw_rest) {
            return Err(TemplateTargetPolicy::BlockUnc);
        }
        let rest = percent_decode_utf8(raw_rest)?;
        if starts_with_double_separator(&rest) {
            return Err(TemplateTargetPolicy::BlockUnc);
        }
        return Ok(strip_leading_slash_for_windows_drive(&rest));
    }

    if starts_with_double_separator(after_colon) {
        return Err(TemplateTargetPolicy::BlockUnc);
    }

    if after_colon.starts_with('/') || after_colon.starts_with('\\') {
        let decoded = percent_decode_utf8(after_colon)?;
        if starts_with_double_separator(&decoded) {
            return Err(TemplateTargetPolicy::BlockUnc);
        }
        return Ok(strip_leading_slash_for_windows_drive(&decoded));
    }

    Err(TemplateTargetPolicy::Invalid)
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct NormalizedPath {
    drive: Option<char>,
    is_absolute: bool,
    segments: Vec<String>,
}

impl NormalizedPath {
    fn parse(raw: &str) -> Self {
        let (drive, rest) = if is_windows_drive_prefix(raw)
            && (raw.len() == 2 || matches!(raw.as_bytes()[2], b'/' | b'\\'))
        {
            (
                Some((raw.as_bytes()[0] as char).to_ascii_lowercase()),
                &raw[2..],
            )
        } else {
            (None, raw)
        };

        let is_absolute = rest.starts_with('/') || rest.starts_with('\\');
        let mut segments = Vec::new();
        for seg in rest.split(['/', '\\']) {
            if seg.is_empty() || seg == "." {
                continue;
            }
            if seg == ".." {
                if let Some(last) = segments.last()
                    && last != ".."
                {
                    segments.pop();
                } else if !is_absolute {
                    segments.push("..".to_owned());
                }
                continue;
            }
            segments.push(seg.to_owned());
        }

        Self {
            drive,
            is_absolute,
            segments,
        }
    }

    fn has_dotx_extension(&self) -> bool {
        let Some(last) = self.segments.last() else {
            return false;
        };
        if last == ".." {
            return false;
        }
        last.rsplit_once('.')
            .is_some_and(|(stem, ext)| !stem.is_empty() && ext.eq_ignore_ascii_case("dotx"))
    }

    fn is_strictly_inside(&self, dir: &Self) -> bool {
        if !self.is_absolute || !dir.is_absolute || self.drive != dir.drive {
            return false;
        }
        if self.segments.len() <= dir.segments.len() {
            return false;
        }
        let case_insensitive = self.drive.is_some();
        self.segments.iter().zip(dir.segments.iter()).all(|(a, b)| {
            if case_insensitive {
                a.eq_ignore_ascii_case(b)
            } else {
                a == b
            }
        })
    }
}

/// Classifies an OOXML `<w:attachedTemplate>` target relative to `trusted_templates_dir`.
///
/// Strips ASCII control characters first, blocks UNC (`\\`, `//`, `file://host/...`) and
/// remote (`http://`, `https://`, `ftp://`) targets, lexically normalizes `..` segments
/// without touching the filesystem, and permits automatic updates only for `.dotx` files
/// strictly inside `trusted_templates_dir`.
#[must_use]
pub fn classify_attached_template_target(
    target: &str,
    trusted_templates_dir: &Path,
) -> TemplateTargetPolicy {
    let cleaned = strip_ascii_controls_and_trim(target);
    if cleaned.is_empty() || cleaned.chars().any(char::is_control) {
        return TemplateTargetPolicy::Invalid;
    }

    if starts_with_double_separator(&cleaned) {
        return TemplateTargetPolicy::BlockUnc;
    }

    let local_path = if let Some(scheme) = extract_uri_scheme(&cleaned) {
        if scheme.eq_ignore_ascii_case("http")
            || scheme.eq_ignore_ascii_case("https")
            || scheme.eq_ignore_ascii_case("ftp")
        {
            return TemplateTargetPolicy::BlockRemote;
        }
        if scheme.eq_ignore_ascii_case("smb") || scheme.eq_ignore_ascii_case("nfs") {
            return TemplateTargetPolicy::BlockUnc;
        }
        if scheme.eq_ignore_ascii_case("file") {
            match parse_file_uri_to_local_path(&cleaned[scheme.len() + 1..]) {
                Ok(path) => path,
                Err(policy) => return policy,
            }
        } else {
            return TemplateTargetPolicy::Invalid;
        }
    } else {
        cleaned
    };

    let target_norm = NormalizedPath::parse(&local_path);
    if !target_norm.has_dotx_extension() {
        return TemplateTargetPolicy::Invalid;
    }

    let trusted_norm = NormalizedPath::parse(&trusted_templates_dir.to_string_lossy());
    if target_norm.is_strictly_inside(&trusted_norm) {
        TemplateTargetPolicy::AllowAutoUpdate
    } else {
        TemplateTargetPolicy::PromptUserLocal
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::{
        ResourceLimits, TemplateTargetPolicy, classify_attached_template_target,
        sanitize_hyperlink_url,
    };

    #[test]
    fn resource_limits_match_eight_budget_defaults() {
        let limits = ResourceLimits::default();
        assert_eq!(limits.max_part_bytes, 256 * 1024 * 1024);
        assert_eq!(limits.max_package_bytes, 512 * 1024 * 1024);
        assert_eq!(limits.max_package_entries, 10_000);
        assert_eq!(limits.inflate_ratio_floor_bytes, 64 * 1024);
        assert_eq!(limits.max_inflate_ratio, 100);
        assert_eq!(limits.max_memory_bytes, 512 * 1024 * 1024);
        assert_eq!(limits.max_text_chars, 50_000_000);
        assert_eq!(limits.max_xml_depth, 256);
        assert_eq!(limits.max_xml_nodes, 2_000_000);
        assert_eq!(limits.max_embedded_depth, 4);
        assert_eq!(limits.max_embedded_packages, 32);
        assert_eq!(limits.max_warnings, 1_000);
        assert_eq!(limits.max_markdown_elements, 200_000);
        assert_eq!(limits.max_markdown_list_items, 50_000);
        assert_eq!(limits.max_markdown_table_cells, 100_000);
        assert_eq!(limits.max_control_line_bytes, 1024 * 1024);

        let elevated = ResourceLimits::ELEVATED;
        assert_eq!(ResourceLimits::DEFAULT.max_xml_nodes, 2_000_000);
        assert_eq!(elevated.max_xml_nodes, 5_000_000);
        assert_eq!(elevated.max_package_bytes, ResourceLimits::DEFAULT.max_package_bytes);
    }

    #[test]
    fn sanitizes_allowlisted_hyperlinks_and_rejects_hostile_uris() {
        assert_eq!(
            sanitize_hyperlink_url("https://example.com/a\tb\nc"),
            Some("https://example.com/abc".into())
        );
        assert_eq!(
            sanitize_hyperlink_url("  HTTPS://example.com/doc\r\n "),
            Some("https://example.com/doc".into())
        );
        assert_eq!(
            sanitize_hyperlink_url("mailto:user@example.com"),
            Some("mailto:user@example.com".into())
        );
        assert_eq!(
            sanitize_hyperlink_url("tel:+15550100"),
            Some("tel:+15550100".into())
        );
        assert_eq!(
            sanitize_hyperlink_url("ftp://files.example.com/a.docx"),
            Some("ftp://files.example.com/a.docx".into())
        );
        assert_eq!(sanitize_hyperlink_url("java\tscript:alert(1)"), None);
        assert_eq!(sanitize_hyperlink_url("vbscript:msgbox(1)"), None);
        assert_eq!(sanitize_hyperlink_url("file:///C:/Windows/win.ini"), None);
        assert_eq!(sanitize_hyperlink_url("data:text/html,<h1>x</h1>"), None);
        assert_eq!(sanitize_hyperlink_url("https://"), None);
        assert_eq!(sanitize_hyperlink_url("https:///evil"), None);
        assert_eq!(sanitize_hyperlink_url("https://example.com/\x00"), None);
    }

    #[test]
    fn blocks_unc_and_remote_attached_template_targets() {
        let trusted = Path::new(r"C:\Users\demo\AppData\Roaming\Rocx\Templates");
        assert_eq!(
            classify_attached_template_target(r"\\evil-smb\share\normal.dotx", trusted),
            TemplateTargetPolicy::BlockUnc
        );
        assert_eq!(
            classify_attached_template_target("//evil-smb/share/normal.dotx", trusted),
            TemplateTargetPolicy::BlockUnc
        );
        assert_eq!(
            classify_attached_template_target("file://evil-smb/share/normal.dotx", trusted),
            TemplateTargetPolicy::BlockUnc
        );
        assert_eq!(
            classify_attached_template_target("file:////evil-smb/share/normal.dotx", trusted),
            TemplateTargetPolicy::BlockUnc
        );
        assert_eq!(
            classify_attached_template_target("https://evil.example/a.dotx", trusted),
            TemplateTargetPolicy::BlockRemote
        );
        assert_eq!(
            classify_attached_template_target("ht\ttps://evil.example/a.dotx", trusted),
            TemplateTargetPolicy::BlockRemote
        );
    }

    #[test]
    fn classifies_local_and_traversal_template_targets() {
        let trusted = Path::new(r"C:\Users\demo\AppData\Roaming\Rocx\Templates");
        assert_eq!(
            classify_attached_template_target(
                r"C:\Users\demo\AppData\Roaming\Rocx\Templates\Memo.dotx",
                trusted
            ),
            TemplateTargetPolicy::AllowAutoUpdate
        );
        assert_eq!(
            classify_attached_template_target(
                "file:///C:/Users/demo/AppData/Roaming/Rocx/Templates/Memo.DOTX",
                trusted
            ),
            TemplateTargetPolicy::AllowAutoUpdate
        );
        assert_eq!(
            classify_attached_template_target(
                "file://localhost/C:/Users/demo/AppData/Roaming/Rocx/Templates/Sub/../Memo.dotx",
                trusted
            ),
            TemplateTargetPolicy::AllowAutoUpdate
        );
        assert_eq!(
            classify_attached_template_target(
                r"C:\Users\demo\AppData\Roaming\Rocx\Templates\..\escape.dotx",
                trusted
            ),
            TemplateTargetPolicy::PromptUserLocal
        );
        assert_eq!(
            classify_attached_template_target(
                r"C:\Users\demo\AppData\Roaming\Rocx\Templates.dotx",
                trusted
            ),
            TemplateTargetPolicy::PromptUserLocal
        );
        assert_eq!(
            classify_attached_template_target(r"C:\Users\demo\Desktop\Other.dotx", trusted),
            TemplateTargetPolicy::PromptUserLocal
        );
        assert_eq!(
            classify_attached_template_target(
                r"C:\Users\demo\AppData\Roaming\Rocx\Templates\NotTemplate.docx",
                trusted
            ),
            TemplateTargetPolicy::Invalid
        );
        assert_eq!(
            classify_attached_template_target("javascript:alert(1)", trusted),
            TemplateTargetPolicy::Invalid
        );
    }

    #[test]
    fn classifies_posix_template_targets() {
        let posix_trusted = Path::new("/Users/demo/Library/Application Support/Rocx/Templates");
        assert_eq!(
            classify_attached_template_target(
                "file:///Users/demo/Library/Application Support/Rocx/Templates/Memo.dotx",
                posix_trusted
            ),
            TemplateTargetPolicy::AllowAutoUpdate
        );
        assert_eq!(
            classify_attached_template_target(
                "file://localhost/Users/demo/Library/Application Support/Rocx/Templates/../Other.dotx",
                posix_trusted
            ),
            TemplateTargetPolicy::PromptUserLocal
        );
        assert_eq!(
            classify_attached_template_target(
                "file:///Users/demo/Library/Application%20Support/Rocx/Templates/Memo.dotx",
                posix_trusted
            ),
            TemplateTargetPolicy::AllowAutoUpdate
        );
    }

    #[test]
    fn blocks_mixed_separator_unc_template_targets() {
        let trusted = Path::new(r"C:\Users\demo\AppData\Roaming\Rocx\Templates");
        for target in [
            r"/\evil-smb\share\normal.dotx",
            r"\/evil-smb\share\normal.dotx",
            r"file:///\\evil-smb\share\normal.dotx",
            r"file:///\evil-smb\share\normal.dotx",
            r"file://\\evil-smb/share/normal.dotx",
            r"file:/\evil-smb/share/normal.dotx",
            r"file:\/evil-smb/share/normal.dotx",
            r"file:\\evil-smb\share\normal.dotx",
            r"file://localhost/\evil-smb\share\normal.dotx",
        ] {
            assert_eq!(
                classify_attached_template_target(target, trusted),
                TemplateTargetPolicy::BlockUnc,
                "expected BlockUnc for {target}"
            );
        }
    }

    #[test]
    fn handles_percent_encoded_file_uri_targets() {
        let trusted = Path::new(r"C:\Users\demo\AppData\Roaming\Rocx\Templates");
        assert_eq!(
            classify_attached_template_target(
                "file:///C:/Users/demo/AppData/Roaming/Rocx/Templates/%2e%2e/escape.dotx",
                trusted
            ),
            TemplateTargetPolicy::PromptUserLocal
        );
        assert_eq!(
            classify_attached_template_target(
                "file:///C:/Users/demo/AppData/Roaming/Rocx/Templates/%2e%2e%5cescape.dotx",
                trusted
            ),
            TemplateTargetPolicy::PromptUserLocal
        );
        assert_eq!(
            classify_attached_template_target(
                "file:///C:/Users/demo/AppData/Roaming/Rocx/Templates/..%2fescape.dotx",
                trusted
            ),
            TemplateTargetPolicy::PromptUserLocal
        );
        assert_eq!(
            classify_attached_template_target("file://%65vil-smb/share/a.dotx", trusted),
            TemplateTargetPolicy::BlockUnc
        );
        assert_eq!(
            classify_attached_template_target("file:///%5c%5cevil-smb/share/a.dotx", trusted),
            TemplateTargetPolicy::BlockUnc
        );
        for invalid in [
            "file://localhost%2fevil/share/a.dotx",
            "file://evil%5csmb/share/a.dotx",
            "file:///C:/Users/demo/AppData/Roaming/Rocx/Templates/%ZZ.dotx",
            "file:///C:/Users/demo/AppData/Roaming/Rocx/Templates/a%2.dotx",
            "file:///C:/Users/demo/AppData/Roaming/Rocx/Templates/a%00.dotx",
            "file:///C:/Users/demo/AppData/Roaming/Rocx/Templates/%ff.dotx",
        ] {
            assert_eq!(
                classify_attached_template_target(invalid, trusted),
                TemplateTargetPolicy::Invalid,
                "expected Invalid for {invalid}"
            );
        }
    }
}
