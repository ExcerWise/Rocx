use std::fmt;
use std::path::Path;
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::errors::EngineError;
use crate::ids::PartId;

const OLE2_MAGIC_PREFIX: [u8; 8] = [0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1];

/// Opaque UTF-8 credential wrapper that redacts `Debug` output and zeros its backing buffer on drop.
#[derive(Clone, PartialEq, Eq)]
pub struct SecretCredential {
    bytes: Vec<u8>,
}

impl SecretCredential {
    /// Wraps a UTF-8 credential string.
    #[must_use]
    pub fn new(secret: impl Into<String>) -> Self {
        Self {
            bytes: secret.into().into_bytes(),
        }
    }

    /// Returns the credential as a UTF-8 string slice.
    #[must_use]
    pub fn as_str(&self) -> &str {
        std::str::from_utf8(&self.bytes).unwrap_or("")
    }

    /// Returns `true` when the credential is empty.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.bytes.is_empty()
    }

    fn zeroize_in_place(&mut self) {
        self.bytes.fill(0);
        std::hint::black_box(self.bytes.as_slice());
    }
}

impl fmt::Debug for SecretCredential {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SecretCredential(<redacted>)")
    }
}

impl Drop for SecretCredential {
    fn drop(&mut self) {
        self.zeroize_in_place();
    }
}

/// OOXML `AG_Password` XML attribute tuple read from or generated for
/// `<w:documentProtection>` or `<w:writeProtection>`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ProtectionPasswordTuple {
    /// Hash algorithm name (`w:algorithmName`, e.g. `"SHA-512"`).
    pub algorithm_name: Option<String>,
    /// Cryptographic provider type (`w:cryptProviderType`, e.g. `"rsaAES"`).
    pub crypt_provider_type: Option<String>,
    /// Cryptographic algorithm class (`w:cryptAlgorithmClass`, e.g. `"hash"`).
    pub crypt_algorithm_class: Option<String>,
    /// Cryptographic algorithm type (`w:cryptAlgorithmType`, e.g. `"typeAny"`).
    pub crypt_algorithm_type: Option<String>,
    /// Cryptographic algorithm numeric identifier (`w:cryptAlgorithmSid`).
    pub crypt_algorithm_sid: Option<u32>,
    /// Hash iteration count (`w:spinCount` or legacy `w:cryptSpinCount`).
    pub spin_count: Option<u32>,
    /// Base64-encoded hash value (`w:hashValue`).
    pub hash_b64: Option<String>,
    /// Base64-encoded salt value (`w:saltValue`).
    pub salt_b64: Option<String>,
    /// Legacy hash value (`w:hash`).
    pub legacy_hash: Option<String>,
    /// Legacy salt value (`w:salt`).
    pub legacy_salt: Option<String>,
}

impl ProtectionPasswordTuple {
    /// Returns `true` when no password hash or algorithm attributes are populated.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.algorithm_name.is_none()
            && self.crypt_provider_type.is_none()
            && self.crypt_algorithm_class.is_none()
            && self.crypt_algorithm_type.is_none()
            && self.crypt_algorithm_sid.is_none()
            && self.spin_count.is_none()
            && self.hash_b64.is_none()
            && self.salt_b64.is_none()
            && self.legacy_hash.is_none()
            && self.legacy_salt.is_none()
    }
}

/// Verification outcome for OPC digital signatures in an OOXML package (`1` byte).
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum SignatureVerificationState {
    /// Package contains no digital signatures.
    #[default]
    Unsigned = 0,
    /// All inspected signatures verified cleanly.
    Valid = 1,
    /// One or more signatures failed verification or were invalidated.
    Invalid = 2,
    /// Signatures are present, but verification is unsupported in this edition.
    Unsupported = 3,
}

/// Crypto-free summary returned when inspecting or verifying `_xmlsignatures/*` parts.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct OoxmlSignatureSummary {
    /// Detected OPC signature part paths (e.g. `_xmlsignatures/sig1.xml`).
    pub signature_parts: Vec<PartId>,
    /// Overall signature verification status.
    pub state: SignatureVerificationState,
    /// Optional signer display label extracted from signature metadata.
    pub signer_label: Option<String>,
    /// Optional human-readable diagnostic or verification detail.
    pub detail: Option<String>,
}

/// Signing parameters passed to [`OoxmlSignatureProvider::sign_package`].
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct OoxmlSigningRequest {
    /// Optional signer identity, certificate alias, or thumbprint selector.
    pub signer_id: Option<String>,
    /// Optional Signature Line setup identifier (`setupId`) being signed.
    pub signature_line_id: Option<String>,
    /// Optional commitment purpose or signing comment.
    pub comment: Option<String>,
    /// Whether to counter-sign existing signatures instead of replacing.
    pub counter_sign: bool,
}

/// Crypto-free extension trait for detecting, decrypting, and encrypting OOXML containers.
///
/// Community builds provide [`CommunityCryptoProvider`], which detects OLE2 containers and
/// fails closed with [`EngineError::EncryptedDocumentUnsupported`].
pub trait OoxmlCryptoProvider: Send + Sync {
    /// Returns `true` when this provider implements container encryption and decryption.
    fn is_supported(&self) -> bool {
        true
    }

    /// Returns `true` when `bytes` is an encrypted OOXML container (OLE2 or encrypted ZIP).
    fn is_encrypted_container(&self, bytes: &[u8]) -> bool;

    /// Decrypts an encrypted OOXML container into plain ZIP package bytes under `limits`.
    fn decrypt_package(
        &self,
        bytes: &[u8],
        credential: &SecretCredential,
        limits: &ResourceLimits,
    ) -> Result<Vec<u8>, EngineError>;

    /// Encrypts plain OOXML ZIP package bytes into an encrypted container under `limits`.
    fn encrypt_package(
        &self,
        package_bytes: &[u8],
        credential: &SecretCredential,
        limits: &ResourceLimits,
    ) -> Result<Vec<u8>, EngineError>;
}

/// Crypto-free extension trait for verifying and generating OOXML `AG_Password` protection hashes.
///
/// Community builds provide [`CommunityPasswordVerifier`], which always leaves passwords
/// unverified (`Ok(false)`) and rejects generation with [`EngineError::EncryptedDocumentUnsupported`].
pub trait ProtectionPasswordVerifier: Send + Sync {
    /// Returns `true` when this verifier implements `AG_Password` verification and generation.
    fn is_supported(&self) -> bool {
        true
    }

    /// Verifies `credential` against an `AG_Password` tuple read from settings.
    fn verify_password(
        &self,
        tuple: &ProtectionPasswordTuple,
        credential: &SecretCredential,
    ) -> Result<bool, EngineError>;

    /// Generates an `AG_Password` tuple for `<w:documentProtection>` or `<w:writeProtection>`.
    fn generate_password(
        &self,
        credential: &SecretCredential,
    ) -> Result<ProtectionPasswordTuple, EngineError>;
}

/// Crypto-free extension trait for OPC XML digital signatures and Signature Line SDT authoring.
///
/// Community builds provide [`CommunitySignatureProvider`], which fails closed with
/// [`EngineError::DigitalSignatureUnsupported`].
pub trait OoxmlSignatureProvider: Send + Sync {
    /// Returns `true` when this provider implements OPC digital signatures and Signature Line SDTs.
    fn is_supported(&self) -> bool {
        true
    }

    /// Inspects `_xmlsignatures/*` signature parts and metadata in `package_bytes`.
    fn inspect_signatures(
        &self,
        package_bytes: &[u8],
        limits: &ResourceLimits,
    ) -> Result<OoxmlSignatureSummary, EngineError>;

    /// Cryptographically verifies OPC digital signatures in `package_bytes`.
    fn verify_signatures(
        &self,
        package_bytes: &[u8],
        limits: &ResourceLimits,
    ) -> Result<OoxmlSignatureSummary, EngineError>;

    /// Signs or counter-signs serialized OPC `package_bytes`.
    fn sign_package(
        &self,
        package_bytes: &[u8],
        request: &OoxmlSigningRequest,
        credential: Option<&SecretCredential>,
        limits: &ResourceLimits,
    ) -> Result<Vec<u8>, EngineError>;

    /// Checks whether authoring or modifying Signature Line SDTs is authorized in this edition.
    fn authorize_signature_line_sdt(&self) -> Result<(), EngineError>;
}

/// Fail-closed Community default [`OoxmlCryptoProvider`].
#[derive(Debug, Clone, Copy, Default)]
pub struct CommunityCryptoProvider;

impl OoxmlCryptoProvider for CommunityCryptoProvider {
    fn is_supported(&self) -> bool {
        false
    }

    fn is_encrypted_container(&self, bytes: &[u8]) -> bool {
        bytes.starts_with(&OLE2_MAGIC_PREFIX)
    }

    fn decrypt_package(
        &self,
        _bytes: &[u8],
        _credential: &SecretCredential,
        _limits: &ResourceLimits,
    ) -> Result<Vec<u8>, EngineError> {
        Err(EngineError::EncryptedDocumentUnsupported)
    }

    fn encrypt_package(
        &self,
        _package_bytes: &[u8],
        _credential: &SecretCredential,
        _limits: &ResourceLimits,
    ) -> Result<Vec<u8>, EngineError> {
        Err(EngineError::EncryptedDocumentUnsupported)
    }
}

/// Fail-closed Community default [`ProtectionPasswordVerifier`].
#[derive(Debug, Clone, Copy, Default)]
pub struct CommunityPasswordVerifier;

impl ProtectionPasswordVerifier for CommunityPasswordVerifier {
    fn is_supported(&self) -> bool {
        false
    }

    fn verify_password(
        &self,
        _tuple: &ProtectionPasswordTuple,
        _credential: &SecretCredential,
    ) -> Result<bool, EngineError> {
        Ok(false)
    }

    fn generate_password(
        &self,
        _credential: &SecretCredential,
    ) -> Result<ProtectionPasswordTuple, EngineError> {
        Err(EngineError::EncryptedDocumentUnsupported)
    }
}

/// Fail-closed Community default [`OoxmlSignatureProvider`].
#[derive(Debug, Clone, Copy, Default)]
pub struct CommunitySignatureProvider;

impl OoxmlSignatureProvider for CommunitySignatureProvider {
    fn is_supported(&self) -> bool {
        false
    }

    fn inspect_signatures(
        &self,
        _package_bytes: &[u8],
        _limits: &ResourceLimits,
    ) -> Result<OoxmlSignatureSummary, EngineError> {
        Err(EngineError::DigitalSignatureUnsupported)
    }

    fn verify_signatures(
        &self,
        _package_bytes: &[u8],
        _limits: &ResourceLimits,
    ) -> Result<OoxmlSignatureSummary, EngineError> {
        Err(EngineError::DigitalSignatureUnsupported)
    }

    fn sign_package(
        &self,
        _package_bytes: &[u8],
        _request: &OoxmlSigningRequest,
        _credential: Option<&SecretCredential>,
        _limits: &ResourceLimits,
    ) -> Result<Vec<u8>, EngineError> {
        Err(EngineError::DigitalSignatureUnsupported)
    }

    fn authorize_signature_line_sdt(&self) -> Result<(), EngineError> {
        Err(EngineError::DigitalSignatureUnsupported)
    }
}

/// Bundled optional open-core security extension providers, defaulting to fail-closed Community
/// implementations.
#[derive(Clone)]
pub struct SecurityProviders {
    /// OOXML container encryption/decryption provider.
    pub crypto: Arc<dyn OoxmlCryptoProvider>,
    /// OOXML `AG_Password` protection password verifier/generator.
    pub password_verifier: Arc<dyn ProtectionPasswordVerifier>,
    /// OOXML OPC digital signature and Signature Line SDT provider.
    pub signature: Arc<dyn OoxmlSignatureProvider>,
}

/// Type alias highlighting the fail-closed Community [`SecurityProviders`] default.
pub type CommunitySecurityProviders = SecurityProviders;

impl SecurityProviders {
    /// Creates fail-closed Community security providers.
    #[must_use]
    pub fn community() -> Self {
        Self {
            crypto: Arc::new(CommunityCryptoProvider),
            password_verifier: Arc::new(CommunityPasswordVerifier),
            signature: Arc::new(CommunitySignatureProvider),
        }
    }

    /// Replaces the container encryption/decryption provider.
    #[must_use]
    pub fn with_crypto(mut self, crypto: Arc<dyn OoxmlCryptoProvider>) -> Self {
        self.crypto = crypto;
        self
    }

    /// Replaces the protection password verifier/generator.
    #[must_use]
    pub fn with_password_verifier(
        mut self,
        password_verifier: Arc<dyn ProtectionPasswordVerifier>,
    ) -> Self {
        self.password_verifier = password_verifier;
        self
    }

    /// Replaces the digital signature provider.
    #[must_use]
    pub fn with_signature(mut self, signature: Arc<dyn OoxmlSignatureProvider>) -> Self {
        self.signature = signature;
        self
    }

    /// Returns the active [`OoxmlCryptoProvider`].
    #[must_use]
    pub fn crypto(&self) -> &dyn OoxmlCryptoProvider {
        self.crypto.as_ref()
    }

    /// Returns the active [`ProtectionPasswordVerifier`].
    #[must_use]
    pub fn password_verifier(&self) -> &dyn ProtectionPasswordVerifier {
        self.password_verifier.as_ref()
    }

    /// Returns the active [`OoxmlSignatureProvider`].
    #[must_use]
    pub fn signature(&self) -> &dyn OoxmlSignatureProvider {
        self.signature.as_ref()
    }
}

impl Default for SecurityProviders {
    fn default() -> Self {
        Self::community()
    }
}

impl fmt::Debug for SecurityProviders {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SecurityProviders")
            .field("crypto_supported", &self.crypto.is_supported())
            .field(
                "password_verifier_supported",
                &self.password_verifier.is_supported(),
            )
            .field("signature_supported", &self.signature.is_supported())
            .finish()
    }
}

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

    #[test]
    fn secret_credential_redacts_debug_and_zeroizes_on_drop() {
        use super::SecretCredential;

        let mut cred = SecretCredential::new("S3cr3t-P@ssphrase!");
        assert_eq!(cred.as_str(), "S3cr3t-P@ssphrase!");
        assert!(!cred.is_empty());
        assert!(SecretCredential::new("").is_empty());

        let dbg = format!("{cred:?}");
        assert_eq!(dbg, "SecretCredential(<redacted>)");
        assert!(!dbg.contains("S3cr3t"));

        cred.zeroize_in_place();
        assert!(cred.bytes.iter().all(|&b| b == 0));
        assert!(cred.as_str().chars().all(|c| c == '\0'));
    }

    #[test]
    fn community_security_providers_fail_closed() {
        use super::{
            CommunitySecurityProviders, OoxmlSigningRequest, ProtectionPasswordTuple,
            SecretCredential, SecurityProviders,
        };
        use crate::errors::EngineError;

        let providers = CommunitySecurityProviders::default();
        assert!(!providers.crypto().is_supported());
        assert!(!providers.password_verifier().is_supported());
        assert!(!providers.signature().is_supported());

        let dbg = format!("{providers:?}");
        assert!(dbg.contains("crypto_supported: false"));

        let cred = SecretCredential::new("pw");
        let limits = ResourceLimits::DEFAULT;
        let ole2 = [0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1, 0x00, 0x00];
        assert!(providers.crypto().is_encrypted_container(&ole2));
        assert!(!providers.crypto().is_encrypted_container(b"PK\x03\x04"));
        assert_eq!(
            providers.crypto().decrypt_package(&ole2, &cred, &limits),
            Err(EngineError::EncryptedDocumentUnsupported)
        );
        assert_eq!(
            providers.crypto().encrypt_package(b"zip", &cred, &limits),
            Err(EngineError::EncryptedDocumentUnsupported)
        );

        let tuple = ProtectionPasswordTuple {
            algorithm_name: Some("SHA-512".to_owned()),
            hash_b64: Some("AAAA".to_owned()),
            ..ProtectionPasswordTuple::default()
        };
        assert!(!tuple.is_empty());
        assert!(ProtectionPasswordTuple::default().is_empty());
        assert_eq!(
            providers.password_verifier().verify_password(&tuple, &cred),
            Ok(false)
        );
        assert_eq!(
            providers.password_verifier().generate_password(&cred),
            Err(EngineError::EncryptedDocumentUnsupported)
        );

        assert_eq!(
            providers.signature().inspect_signatures(b"zip", &limits),
            Err(EngineError::DigitalSignatureUnsupported)
        );
        assert_eq!(
            providers.signature().verify_signatures(b"zip", &limits),
            Err(EngineError::DigitalSignatureUnsupported)
        );
        assert_eq!(
            providers.signature().sign_package(
                b"zip",
                &OoxmlSigningRequest::default(),
                Some(&cred),
                &limits,
            ),
            Err(EngineError::DigitalSignatureUnsupported)
        );
        assert_eq!(
            providers.signature().authorize_signature_line_sdt(),
            Err(EngineError::DigitalSignatureUnsupported)
        );
        assert!(!SecurityProviders::community().crypto().is_supported());
    }
}
