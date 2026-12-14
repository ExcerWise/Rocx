#![forbid(unsafe_code)]

//! GitHub Releases update checks, bounded HTTPS downloads, SHA-256 verification, and installer launch.

use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::io::{BufReader, Read, Write};
use std::path::{Component, Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

use flate2::read::GzDecoder;
use rocx_app_core::profile::{ensure_dir_no_symlink, reject_if_symlink};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use thiserror::Error;
use ureq::tls::{RootCerts, TlsConfig, TlsProvider};

/// GitHub Releases API endpoint queried for published Community releases.
pub const GITHUB_RELEASES_API_URL: &str =
    "https://api.github.com/repos/ExcerWise/Rocx/releases?per_page=30";

/// Public GitHub Releases page used as a fallback link.
pub const GITHUB_RELEASES_WEB_URL: &str = "https://github.com/ExcerWise/Rocx/releases";

/// Maximum JSON response size accepted from GitHub Releases API (`2 MiB`).
pub const MAX_RELEASES_JSON_BYTES: usize = 2 * 1024 * 1024;
/// Maximum size accepted for `SHA256SUMS.txt` (`256 KiB`).
pub const MAX_CHECKSUMS_BYTES: usize = 256 * 1024;
/// Maximum installer download size (`256 MiB`).
pub const MAX_UPDATE_DOWNLOAD_BYTES: u64 = 256 * 1024 * 1024;
/// Maximum HTTPS redirects followed when downloading release assets.
pub const MAX_REDIRECTS: usize = 5;
/// Maximum sanitized release notes character count shown in the UI.
pub const MAX_RELEASE_NOTES_CHARS: usize = 4096;
/// Maximum tar archive entries allowed when extracting Linux update bundles.
pub const MAX_TAR_ENTRIES: usize = 64;
/// Maximum uncompressed total byte size allowed when extracting Linux update bundles (`512 MiB`).
pub const MAX_TAR_EXTRACTED_BYTES: u64 = 512 * 1024 * 1024;

const API_CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const API_READ_TIMEOUT: Duration = Duration::from_secs(15);
const API_GLOBAL_TIMEOUT: Duration = Duration::from_secs(30);
const DOWNLOAD_READ_TIMEOUT: Duration = Duration::from_secs(30);
const DOWNLOAD_GLOBAL_TIMEOUT: Duration = Duration::from_secs(300);
const DOWNLOAD_CHUNK_BYTES: usize = 64 * 1024;

const ALLOWED_DOWNLOAD_HOSTS: &[&str] = &[
    "github.com",
    "objects.githubusercontent.com",
    "release-assets.githubusercontent.com",
    "github-releases.githubusercontent.com",
];

/// Desktop OS family targeted by GitHub Release tags and installer assets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TargetOs {
    /// Microsoft Windows (`.exe` self-contained setup).
    Windows,
    /// Apple macOS (`.dmg` disk image).
    Macos,
    /// Linux (`.tar.gz` containing `rocx-installer` and `payload.zip`).
    Linux,
}

impl TargetOs {
    /// Returns the OS matching the current build target, or `None` on unsupported platforms.
    #[must_use]
    pub const fn current() -> Option<Self> {
        if cfg!(target_os = "windows") {
            Some(Self::Windows)
        } else if cfg!(target_os = "macos") {
            Some(Self::Macos)
        } else if cfg!(target_os = "linux") {
            Some(Self::Linux)
        } else {
            None
        }
    }

    const fn tag_suffix(self) -> &'static str {
        match self {
            Self::Windows => "windows",
            Self::Macos => "macos",
            Self::Linux => "linux",
        }
    }
}

/// Strict three-part numeric semantic version (`major.minor.patch`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SemVer {
    /// Major version component.
    pub major: u64,
    /// Minor version component.
    pub minor: u64,
    /// Patch version component.
    pub patch: u64,
}

impl SemVer {
    /// Parses a strict `major.minor.patch` version (with optional leading `v`).
    #[must_use]
    pub fn parse_strict(raw: &str) -> Option<Self> {
        let trimmed = raw.trim();
        let core = trimmed.strip_prefix('v').unwrap_or(trimmed);
        let mut parts = core.split('.');
        let major = parse_numeric_part(parts.next()?)?;
        let minor = parse_numeric_part(parts.next()?)?;
        let patch = parse_numeric_part(parts.next()?)?;
        if parts.next().is_some() {
            return None;
        }
        Some(Self {
            major,
            minor,
            patch,
        })
    }
}

impl fmt::Display for SemVer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}.{}", self.major, self.minor, self.patch)
    }
}

fn parse_numeric_part(part: &str) -> Option<u64> {
    if part.is_empty() || !part.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    part.parse::<u64>().ok()
}

/// Errors returned while checking for, downloading, verifying, or launching updates.
#[derive(Debug, Error)]
pub enum UpdateError {
    /// URL failed HTTPS or allowlisted-host validation.
    #[error("untrusted update URL: {0}")]
    UntrustedUrl(String),
    /// Network or HTTP failure from GitHub Releases or asset CDN.
    #[error("network request failed: {0}")]
    Http(String),
    /// Payload exceeded configured maximum byte limits.
    #[error("download exceeded size limit: {0}")]
    SizeLimit(String),
    /// GitHub API JSON or checksum manifest could not be parsed.
    #[error("invalid update metadata: {0}")]
    Parse(String),
    /// Missing or mismatched SHA-256 digest for downloaded installer asset.
    #[error("integrity verification failed: {0}")]
    IntegrityMismatch(String),
    /// User cancelled an active download.
    #[error("download cancelled")]
    Cancelled,
    /// Local filesystem I/O failure.
    #[error("filesystem error: {0}")]
    Io(#[from] std::io::Error),
    /// Current OS or architecture is unsupported for automatic updates.
    #[error("automatic updates are not supported on this platform")]
    UnsupportedPlatform,
    /// Spawning the verified native installer failed.
    #[error("failed to launch installer: {0}")]
    LaunchFailed(String),
}

/// Raw GitHub Release JSON subset deserialized from GitHub's Releases REST API.
#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
pub struct GitHubRelease {
    /// Git tag name (for example `"v0.2.5-windows"`).
    pub tag_name: String,
    /// Human-readable release title.
    #[serde(default)]
    pub name: Option<String>,
    /// Markdown release notes body.
    #[serde(default)]
    pub body: Option<String>,
    /// Web URL for the release page.
    #[serde(default)]
    pub html_url: String,
    /// Whether the release is an unpublished draft.
    #[serde(default)]
    pub draft: bool,
    /// Whether the release is marked as a pre-release.
    #[serde(default)]
    pub prerelease: bool,
    /// ISO-8601 publication timestamp.
    #[serde(default)]
    pub published_at: Option<String>,
    /// Attached downloadable release assets.
    #[serde(default)]
    pub assets: Vec<GitHubAsset>,
}

/// Raw asset JSON entry attached to a [`GitHubRelease`].
#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
pub struct GitHubAsset {
    /// Asset filename (for example `"rocx-0.2.5-x86_64-setup.exe"`).
    pub name: String,
    /// Direct browser download URL.
    pub browser_download_url: String,
    /// Size in bytes reported by GitHub.
    #[serde(default)]
    pub size: u64,
    /// Optional GitHub-provided digest string (`"sha256:<hex>"`).
    #[serde(default)]
    pub digest: Option<String>,
}

/// Normalized release asset metadata retained for UI and download verification.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReleaseAsset {
    /// Asset filename.
    pub name: String,
    /// Validated HTTPS download URL.
    pub download_url: String,
    /// Declared size in bytes.
    pub size_bytes: u64,
    /// Optional digest string from GitHub API.
    pub digest: Option<String>,
}

/// Metadata describing a newer published Community release.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AvailableUpdate {
    /// Normalized semantic version (`"0.2.5"`).
    pub version: String,
    /// Release tag on GitHub (`"v0.2.5-windows"`).
    pub tag_name: String,
    /// Display title.
    pub title: String,
    /// Sanitized release notes.
    pub notes: String,
    /// Validated GitHub release page URL.
    pub html_url: String,
    /// Optional publication timestamp.
    pub published_at: Option<String>,
    /// Matching platform installer asset, if present.
    pub installer_asset: Option<ReleaseAsset>,
    /// Accompanying `SHA256SUMS.txt` asset, if present.
    pub checksums_asset: Option<ReleaseAsset>,
}

/// Outcome returned by checking GitHub Releases against the running version.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdateCheckOutcome {
    /// Running version is at or ahead of the latest published release.
    UpToDate {
        /// Currently running version string.
        current_version: String,
    },
    /// A newer published release is available.
    Available(Box<AvailableUpdate>),
}

/// Shared atomic progress and cancellation handle for an active installer download.
#[derive(Debug, Clone)]
pub struct DownloadProgress {
    /// Bytes written to disk so far.
    pub downloaded_bytes: Arc<AtomicU64>,
    /// Expected total bytes (`0` if unknown).
    pub total_bytes: Arc<AtomicU64>,
    /// Set to `true` to abort streaming cleanly.
    pub cancelled: Arc<AtomicBool>,
}

impl Default for DownloadProgress {
    fn default() -> Self {
        Self::new(0)
    }
}

impl DownloadProgress {
    /// Creates a new progress handle initialized with `expected_total_bytes`.
    #[must_use]
    pub fn new(expected_total_bytes: u64) -> Self {
        Self {
            downloaded_bytes: Arc::new(AtomicU64::new(0)),
            total_bytes: Arc::new(AtomicU64::new(expected_total_bytes)),
            cancelled: Arc::new(AtomicBool::new(false)),
        }
    }

    /// Reads `(downloaded_bytes, total_bytes)`.
    #[must_use]
    pub fn snapshot(&self) -> (u64, u64) {
        (
            self.downloaded_bytes.load(Ordering::Relaxed),
            self.total_bytes.load(Ordering::Relaxed),
        )
    }

    /// Marks the download as cancelled.
    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::Relaxed);
    }

    /// Returns `true` if cancellation was requested.
    #[must_use]
    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Relaxed)
    }
}

/// Abstract HTTPS client for update checks and streamed asset downloads (mockable in tests).
pub trait UpdateHttpClient: Send + Sync {
    /// Downloads a bounded response body into memory.
    fn get_bytes(&self, url: &str, max_bytes: usize, is_api: bool) -> Result<Vec<u8>, UpdateError>;

    /// Streams `url` to `dest_part`, updating `progress` and returning the SHA-256 hex digest.
    fn download_to_file(
        &self,
        url: &str,
        dest_part: &Path,
        max_bytes: u64,
        progress: &DownloadProgress,
    ) -> Result<String, UpdateError>;
}

/// Production `ureq` HTTPS client configured with `rustls` and platform certificate verification.
pub struct UreqUpdateClient {
    api_agent: ureq::Agent,
    download_agent: ureq::Agent,
}

impl Default for UreqUpdateClient {
    fn default() -> Self {
        Self::new()
    }
}

impl UreqUpdateClient {
    /// Builds a hardened [`UreqUpdateClient`] with strict timeouts and manual redirect validation.
    #[must_use]
    pub fn new() -> Self {
        let _ = rustls::crypto::ring::default_provider().install_default();
        let tls_config = TlsConfig::builder()
            .provider(TlsProvider::Rustls)
            .root_certs(RootCerts::PlatformVerifier)
            .build();
        let api_agent: ureq::Agent = ureq::Agent::config_builder()
            .tls_config(tls_config.clone())
            .timeout_connect(Some(API_CONNECT_TIMEOUT))
            .timeout_per_read(Some(API_READ_TIMEOUT))
            .timeout_global(Some(API_GLOBAL_TIMEOUT))
            .max_redirects(0)
            .http_status_as_error(false)
            .build()
            .into();
        let download_agent: ureq::Agent = ureq::Agent::config_builder()
            .tls_config(tls_config)
            .timeout_connect(Some(API_CONNECT_TIMEOUT))
            .timeout_per_read(Some(DOWNLOAD_READ_TIMEOUT))
            .timeout_global(Some(DOWNLOAD_GLOBAL_TIMEOUT))
            .max_redirects(0)
            .http_status_as_error(false)
            .build()
            .into();
        Self {
            api_agent,
            download_agent,
        }
    }

    fn call_with_redirects(
        &self,
        initial_url: &str,
        is_api: bool,
    ) -> Result<ureq::http::Response<ureq::Body>, UpdateError> {
        validate_request_url(initial_url, is_api)?;
        let mut current = initial_url.to_owned();
        for _ in 0..=MAX_REDIRECTS {
            let response = self.send_single_get(&current, is_api)?;
            let status = response.status().as_u16();
            if is_redirect_status(status) {
                if is_api {
                    return Err(UpdateError::UntrustedUrl(
                        "unexpected redirect from GitHub API".to_owned(),
                    ));
                }
                let loc = response
                    .headers()
                    .get("location")
                    .and_then(|v| v.to_str().ok())
                    .ok_or_else(|| {
                        UpdateError::Http(format!("redirect {status} missing Location header"))
                    })?;
                validate_download_url(loc)?;
                current = loc.to_owned();
                continue;
            }
            if !(200..300).contains(&status) {
                return Err(format_http_status_error(status));
            }
            return Ok(response);
        }
        Err(UpdateError::Http(format!(
            "exceeded redirect limit ({MAX_REDIRECTS})"
        )))
    }

    fn send_single_get(
        &self,
        url: &str,
        is_api: bool,
    ) -> Result<ureq::http::Response<ureq::Body>, UpdateError> {
        let agent = if is_api {
            &self.api_agent
        } else {
            &self.download_agent
        };
        let mut req = agent
            .get(url)
            .header("User-Agent", concat!("Rocx/", env!("CARGO_PKG_VERSION")));
        if is_api {
            req = req
                .header("Accept", "application/vnd.github+json")
                .header("X-GitHub-Api-Version", "2022-11-28");
        }
        req.call()
            .map_err(|err| UpdateError::Http(err.to_string()))
    }
}

impl UpdateHttpClient for UreqUpdateClient {
    fn get_bytes(&self, url: &str, max_bytes: usize, is_api: bool) -> Result<Vec<u8>, UpdateError> {
        let mut response = self.call_with_redirects(url, is_api)?;
        let cap = u64::try_from(max_bytes.saturating_add(1)).unwrap_or(u64::MAX);
        let mut out = Vec::new();
        response
            .body_mut()
            .as_reader()
            .take(cap)
            .read_to_end(&mut out)
            .map_err(|err| UpdateError::Http(err.to_string()))?;
        if out.len() > max_bytes {
            return Err(UpdateError::SizeLimit(format!(
                "response from `{url}` exceeded {max_bytes} bytes"
            )));
        }
        Ok(out)
    }

    fn download_to_file(
        &self,
        url: &str,
        dest_part: &Path,
        max_bytes: u64,
        progress: &DownloadProgress,
    ) -> Result<String, UpdateError> {
        reject_if_symlink(dest_part)
            .map_err(|err| UpdateError::Io(std::io::Error::other(err.to_string())))?;
        let mut response = self.call_with_redirects(url, false)?;
        if let Some(len_hdr) = response
            .headers()
            .get("content-length")
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.parse::<u64>().ok())
        {
            if len_hdr > max_bytes {
                return Err(UpdateError::SizeLimit(format!(
                    "content-length {len_hdr} exceeds {max_bytes} bytes"
                )));
            }
            if len_hdr > 0 {
                progress.total_bytes.store(len_hdr, Ordering::Relaxed);
            }
        }
        let mut file = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .open(dest_part)?;
        let res = stream_body_with_hash(
            response.body_mut().as_reader(),
            &mut file,
            max_bytes,
            progress,
        );
        if res.is_err() {
            drop(file);
            let _ = fs::remove_file(dest_part);
        }
        res
    }
}

fn stream_body_with_hash<R: Read>(
    mut reader: R,
    file: &mut File,
    max_bytes: u64,
    progress: &DownloadProgress,
) -> Result<String, UpdateError> {
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; DOWNLOAD_CHUNK_BYTES];
    let mut total_written = 0u64;
    loop {
        if progress.is_cancelled() {
            return Err(UpdateError::Cancelled);
        }
        let read = reader
            .read(&mut buf)
            .map_err(|err| UpdateError::Http(err.to_string()))?;
        if read == 0 {
            break;
        }
        let next_total = total_written.saturating_add(read as u64);
        if next_total > max_bytes {
            return Err(UpdateError::SizeLimit(format!(
                "downloaded payload exceeded {max_bytes} bytes"
            )));
        }
        file.write_all(&buf[..read])?;
        hasher.update(&buf[..read]);
        total_written = next_total;
        progress
            .downloaded_bytes
            .store(total_written, Ordering::Relaxed);
    }
    file.flush()?;
    Ok(hex::encode(hasher.finalize()))
}

const fn is_redirect_status(status: u16) -> bool {
    matches!(status, 301 | 302 | 303 | 307 | 308)
}

fn format_http_status_error(status: u16) -> UpdateError {
    if status == 403 || status == 429 {
        UpdateError::Http(format!(
            "GitHub API rate limit or access denied (HTTP {status})"
        ))
    } else {
        UpdateError::Http(format!("HTTP {status}"))
    }
}

fn validate_request_url(url: &str, is_api: bool) -> Result<(), UpdateError> {
    if is_api {
        validate_api_url(url)
    } else {
        validate_download_url(url)
    }
}

fn parse_https_host_and_path(url: &str) -> Result<(String, &str), UpdateError> {
    if url.is_empty() || url.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Err(UpdateError::UntrustedUrl(
            "empty or malformed URL".to_owned(),
        ));
    }
    let rest = url
        .strip_prefix("https://")
        .ok_or_else(|| UpdateError::UntrustedUrl("only https:// URLs are allowed".to_owned()))?;
    let split_idx = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = &rest[..split_idx];
    let path = &rest[split_idx..];
    if authority.is_empty()
        || authority.contains('@')
        || authority.contains('\\')
        || authority.starts_with('[')
    {
        return Err(UpdateError::UntrustedUrl(format!(
            "invalid URL authority in `{url}`"
        )));
    }
    let host = match authority.split_once(':') {
        Some((h, port)) => {
            if port.is_empty() || !port.bytes().all(|b| b.is_ascii_digit()) {
                return Err(UpdateError::UntrustedUrl(format!(
                    "invalid port in `{url}`"
                )));
            }
            h
        }
        None => authority,
    };
    if host.is_empty() || !host.is_ascii() {
        return Err(UpdateError::UntrustedUrl(format!(
            "invalid host in `{url}`"
        )));
    }
    Ok((host.to_ascii_lowercase(), path))
}

/// Validates that `url` targets the official GitHub Releases API over HTTPS.
pub fn validate_api_url(url: &str) -> Result<(), UpdateError> {
    let (host, path) = parse_https_host_and_path(url)?;
    if host != "api.github.com" {
        return Err(UpdateError::UntrustedUrl(format!(
            "API host `{host}` is not allowlisted"
        )));
    }
    if !path.to_ascii_lowercase().starts_with("/repos/excerwise/rocx/releases") {
        return Err(UpdateError::UntrustedUrl(format!(
            "API path `{path}` is outside ExcerWise/Rocx releases"
        )));
    }
    Ok(())
}

/// Validates that `url` targets GitHub or an allowlisted GitHub Releases CDN host over HTTPS.
pub fn validate_download_url(url: &str) -> Result<(), UpdateError> {
    let (host, path) = parse_https_host_and_path(url)?;
    if !ALLOWED_DOWNLOAD_HOSTS.contains(&host.as_str()) {
        return Err(UpdateError::UntrustedUrl(format!(
            "download host `{host}` is not allowlisted"
        )));
    }
    if host == "github.com" && !path.to_ascii_lowercase().starts_with("/excerwise/rocx/releases/") {
        return Err(UpdateError::UntrustedUrl(format!(
            "github.com path `{path}` is outside ExcerWise/Rocx releases"
        )));
    }
    Ok(())
}

/// Validates a browser release URL, falling back to [`GITHUB_RELEASES_WEB_URL`] if untrusted.
#[must_use]
pub fn validate_release_page_url(raw: &str) -> String {
    let trimmed = raw.trim();
    if let Ok((host, path)) = parse_https_host_and_path(trimmed)
        && host == "github.com"
        && path.to_ascii_lowercase().starts_with("/excerwise/rocx/releases")
    {
        return trimmed.to_owned();
    }
    GITHUB_RELEASES_WEB_URL.to_owned()
}

/// Parses a GitHub release `tag_name` if it applies to `os` (`vX.Y.Z-<os>` or unified `vX.Y.Z`).
#[must_use]
pub fn parse_release_tag_for_os(tag: &str, os: TargetOs) -> Option<SemVer> {
    let trimmed = tag.trim();
    let suffix = format!("-{}", os.tag_suffix());
    if let Some(base) = trimmed.strip_suffix(&suffix) {
        return SemVer::parse_strict(base);
    }
    if trimmed.contains('-') {
        return None;
    }
    SemVer::parse_strict(trimmed)
}

/// Returns the expected release installer asset filename for `(version, os, arch)`.
#[must_use]
pub fn expected_installer_asset_name(version: &str, os: TargetOs, arch: &str) -> String {
    match os {
        TargetOs::Windows => format!("rocx-{version}-{arch}-setup.exe"),
        TargetOs::Macos => format!("Rocx-{version}-{arch}.dmg"),
        TargetOs::Linux => format!("rocx-{version}-{arch}.tar.gz"),
    }
}

/// Sanitizes and bounds release notes text for safe UI rendering.
#[must_use]
pub fn sanitize_release_notes(raw: Option<&str>) -> String {
    let Some(raw) = raw else {
        return String::new();
    };
    let normalized = raw.replace("\r\n", "\n").replace('\r', "\n");
    let mut out = String::new();
    for ch in normalized.chars() {
        if out.chars().count() >= MAX_RELEASE_NOTES_CHARS {
            out.push('…');
            break;
        }
        if ch == '\n' || ch == '\t' || !ch.is_control() {
            out.push(ch);
        }
    }
    out.trim().to_owned()
}

/// Selects the highest published release strictly newer than `current_version` for `(os, arch)`.
pub fn select_latest_update(
    current_version: &str,
    releases: &[GitHubRelease],
    os: TargetOs,
    arch: &str,
) -> Result<UpdateCheckOutcome, UpdateError> {
    let current = SemVer::parse_strict(current_version).ok_or_else(|| {
        UpdateError::Parse(format!("invalid current version `{current_version}`"))
    })?;
    let mut best: Option<(SemVer, &GitHubRelease)> = None;
    for release in releases {
        if release.draft || release.prerelease {
            continue;
        }
        let Some(ver) = parse_release_tag_for_os(&release.tag_name, os) else {
            continue;
        };
        if ver <= current {
            continue;
        }
        if best.is_none_or(|(best_ver, _)| ver > best_ver) {
            best = Some((ver, release));
        }
    }
    let Some((version, release)) = best else {
        return Ok(UpdateCheckOutcome::UpToDate {
            current_version: current.to_string(),
        });
    };
    Ok(UpdateCheckOutcome::Available(Box::new(
        build_available_update(version, release, os, arch),
    )))
}

fn build_available_update(
    version: SemVer,
    release: &GitHubRelease,
    os: TargetOs,
    arch: &str,
) -> AvailableUpdate {
    let ver_str = version.to_string();
    let expected_name = expected_installer_asset_name(&ver_str, os, arch);
    let installer_asset = find_valid_asset(&release.assets, &expected_name);
    let checksums_asset = find_valid_asset(&release.assets, "SHA256SUMS.txt");
    let title = release
        .name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map_or_else(|| format!("Rocx {ver_str}"), ToOwned::to_owned);
    AvailableUpdate {
        version: ver_str,
        tag_name: release.tag_name.clone(),
        title,
        notes: sanitize_release_notes(release.body.as_deref()),
        html_url: validate_release_page_url(&release.html_url),
        published_at: release.published_at.clone(),
        installer_asset,
        checksums_asset,
    }
}

fn find_valid_asset(assets: &[GitHubAsset], target_name: &str) -> Option<ReleaseAsset> {
    let asset = assets.iter().find(|a| a.name == target_name)?;
    if !is_safe_flat_filename(&asset.name) {
        return None;
    }
    validate_download_url(&asset.browser_download_url).ok()?;
    Some(ReleaseAsset {
        name: asset.name.clone(),
        download_url: asset.browser_download_url.clone(),
        size_bytes: asset.size,
        digest: asset.digest.clone(),
    })
}

/// Returns `true` when `name` is a single safe filename without path separators or traversal.
#[must_use]
pub fn is_safe_flat_filename(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 255
        && name != "."
        && name != ".."
        && !name.contains('/')
        && !name.contains('\\')
        && !name.contains("..")
        && !name.chars().any(char::is_control)
}

/// Checks GitHub Releases using `client` and compares against `current_version`.
pub fn check_for_updates(
    client: &dyn UpdateHttpClient,
    current_version: &str,
    os: TargetOs,
    arch: &str,
) -> Result<UpdateCheckOutcome, UpdateError> {
    let raw = client.get_bytes(GITHUB_RELEASES_API_URL, MAX_RELEASES_JSON_BYTES, true)?;
    let releases: Vec<GitHubRelease> = serde_json::from_slice(&raw)
        .map_err(|err| UpdateError::Parse(format!("failed to decode GitHub releases JSON: {err}")))?;
    select_latest_update(current_version, &releases, os, arch)
}

/// Returns `Some(update)` when an automatic startup notification should be shown.
#[must_use]
pub fn should_notify_startup_update<'a>(
    outcome: &'a UpdateCheckOutcome,
    dismissed_version: Option<&str>,
) -> Option<&'a AvailableUpdate> {
    let UpdateCheckOutcome::Available(update) = outcome else {
        return None;
    };
    if let Some(dismissed) = dismissed_version
        && let (Some(avail_ver), Some(skip_ver)) = (
            SemVer::parse_strict(&update.version),
            SemVer::parse_strict(dismissed),
        )
        && avail_ver == skip_ver
    {
        return None;
    }
    Some(update)
}

/// Resolves the expected 64-character lowercase SHA-256 hex digest from `SHA256SUMS.txt` or `asset.digest`.
#[must_use]
pub fn find_expected_sha256(
    checksums_text: Option<&str>,
    asset_name: &str,
    asset_digest: Option<&str>,
) -> Option<String> {
    if let Some(text) = checksums_text
        && let Some(found) = parse_sha256sums_for_file(text, asset_name)
    {
        return Some(found);
    }
    let raw_digest = asset_digest?.trim();
    let hex_part = raw_digest
        .strip_prefix("sha256:")
        .or_else(|| raw_digest.strip_prefix("SHA256:"))
        .unwrap_or(raw_digest);
    normalize_sha256_hex(hex_part)
}

fn parse_sha256sums_for_file(text: &str, target_name: &str) -> Option<String> {
    for line in text.lines() {
        let line = line.trim_end_matches('\r').trim();
        if line.is_empty() {
            continue;
        }
        let Some((digest_raw, rest)) = line.split_once(char::is_whitespace) else {
            continue;
        };
        let file_name = rest.trim_start().trim_start_matches('*');
        if file_name == target_name
            && let Some(hex_digest) = normalize_sha256_hex(digest_raw)
        {
            return Some(hex_digest);
        }
    }
    None
}

fn normalize_sha256_hex(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.len() == 64 && trimmed.bytes().all(|b| b.is_ascii_hexdigit()) {
        Some(trimmed.to_ascii_lowercase())
    } else {
        None
    }
}

/// Downloads and verifies the update installer into `updates_dir/<version>/<asset>`, reusing cached verified files.
pub fn download_and_verify_update(
    client: &dyn UpdateHttpClient,
    updates_dir: &Path,
    update: &AvailableUpdate,
    progress: &DownloadProgress,
) -> Result<PathBuf, UpdateError> {
    let asset = update
        .installer_asset
        .as_ref()
        .ok_or(UpdateError::UnsupportedPlatform)?;
    if !is_safe_flat_filename(&asset.name) {
        return Err(UpdateError::Parse(format!(
            "unsafe installer filename `{}`",
            asset.name
        )));
    }
    let version = SemVer::parse_strict(&update.version)
        .ok_or_else(|| UpdateError::Parse(format!("invalid version `{}`", update.version)))?
        .to_string();

    let checksums_text = fetch_optional_checksums_text(client, update.checksums_asset.as_ref())?;
    let expected_sha = find_expected_sha256(
        checksums_text.as_deref(),
        &asset.name,
        asset.digest.as_deref(),
    )
    .ok_or_else(|| {
        UpdateError::IntegrityMismatch(format!(
            "missing SHA-256 digest for `{}`",
            asset.name
        ))
    })?;

    ensure_dir_no_symlink(updates_dir)
        .map_err(|err| UpdateError::Io(std::io::Error::other(err.to_string())))?;
    cleanup_stale_version_dirs(updates_dir, &version);

    let version_dir = updates_dir.join(&version);
    ensure_dir_no_symlink(&version_dir)
        .map_err(|err| UpdateError::Io(std::io::Error::other(err.to_string())))?;

    let final_path = version_dir.join(&asset.name);
    reject_if_symlink(&final_path)
        .map_err(|err| UpdateError::Io(std::io::Error::other(err.to_string())))?;
    if final_path.is_file() && sha256_file_matches(&final_path, &expected_sha) {
        return Ok(final_path);
    }

    let part_path = version_dir.join(format!("{}.part", asset.name));
    if part_path.exists() {
        let _ = fs::remove_file(&part_path);
    }
    let actual_sha = client.download_to_file(
        &asset.download_url,
        &part_path,
        MAX_UPDATE_DOWNLOAD_BYTES,
        progress,
    )?;
    if !actual_sha.eq_ignore_ascii_case(&expected_sha) {
        let _ = fs::remove_file(&part_path);
        return Err(UpdateError::IntegrityMismatch(format!(
            "expected SHA-256 {expected_sha}, got {actual_sha}"
        )));
    }
    if final_path.exists() {
        let _ = fs::remove_file(&final_path);
    }
    fs::rename(&part_path, &final_path)?;
    Ok(final_path)
}

fn fetch_optional_checksums_text(
    client: &dyn UpdateHttpClient,
    checksums_asset: Option<&ReleaseAsset>,
) -> Result<Option<String>, UpdateError> {
    let Some(asset) = checksums_asset else {
        return Ok(None);
    };
    let bytes = client.get_bytes(&asset.download_url, MAX_CHECKSUMS_BYTES, false)?;
    let text = String::from_utf8(bytes)
        .map_err(|err| UpdateError::Parse(format!("SHA256SUMS.txt is not valid UTF-8: {err}")))?;
    Ok(Some(text))
}

fn sha256_file_matches(path: &Path, expected_hex: &str) -> bool {
    let Ok(file) = File::open(path) else {
        return false;
    };
    let mut reader = BufReader::new(file);
    let mut hasher = Sha256::new();
    let mut buf = [0u8; DOWNLOAD_CHUNK_BYTES];
    loop {
        let Ok(n) = reader.read(&mut buf) else {
            return false;
        };
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    hex::encode(hasher.finalize()).eq_ignore_ascii_case(expected_hex)
}

fn cleanup_stale_version_dirs(updates_dir: &Path, keep_version: &str) {
    let Ok(entries) = fs::read_dir(updates_dir) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        if name.to_string_lossy() == keep_version {
            continue;
        }
        let path = entry.path();
        if fs::symlink_metadata(&path).is_ok_and(|m| m.is_dir()) {
            let _ = fs::remove_dir_all(&path);
        }
    }
}

/// Safely extracts a Linux `rocx-<ver>-<arch>.tar.gz` bundle into `dest_dir`, returning `rocx-installer`.
pub fn extract_linux_tarball_safe(
    tar_gz_path: &Path,
    dest_dir: &Path,
) -> Result<PathBuf, UpdateError> {
    ensure_dir_no_symlink(dest_dir)
        .map_err(|err| UpdateError::Io(std::io::Error::other(err.to_string())))?;
    let file = File::open(tar_gz_path)?;
    let mut decoder = GzDecoder::new(BufReader::new(file));
    extract_tar_stream_safe(&mut decoder, dest_dir)?;

    let installer_path = dest_dir.join("rocx-installer");
    let payload_path = dest_dir.join("payload.zip");
    if !installer_path.is_file() || !payload_path.is_file() {
        return Err(UpdateError::Parse(
            "Linux update archive missing `rocx-installer` or `payload.zip`".to_owned(),
        ));
    }
    set_executable_permissions(&installer_path)?;
    Ok(installer_path)
}

fn extract_tar_stream_safe<R: Read>(reader: &mut R, dest_dir: &Path) -> Result<(), UpdateError> {
    let mut entry_count = 0usize;
    let mut total_bytes = 0u64;
    loop {
        let mut hdr = [0u8; 512];
        if !read_tar_header_block(reader, &mut hdr)? {
            break;
        }
        if hdr.iter().all(|&b| b == 0) {
            break;
        }
        entry_count += 1;
        if entry_count > MAX_TAR_ENTRIES {
            return Err(UpdateError::SizeLimit(format!(
                "tar archive exceeds {MAX_TAR_ENTRIES} entries"
            )));
        }
        verify_tar_checksum(&hdr)?;
        let typeflag = hdr[156];
        let size = parse_tar_octal(&hdr[124..136])?;
        let rel_path = parse_tar_relative_path(&hdr)?;
        if typeflag == b'5' {
            ensure_tar_subdirs(dest_dir, &rel_path)?;
            continue;
        }
        if typeflag != b'0' && typeflag != 0 {
            return Err(UpdateError::Parse(format!(
                "unsupported tar entry kind `{typeflag}`"
            )));
        }
        total_bytes = total_bytes.saturating_add(size);
        if total_bytes > MAX_TAR_EXTRACTED_BYTES {
            return Err(UpdateError::SizeLimit(format!(
                "tar uncompressed size exceeds {MAX_TAR_EXTRACTED_BYTES} bytes"
            )));
        }
        write_tar_regular_file(reader, dest_dir, &rel_path, size)?;
    }
    Ok(())
}

fn read_tar_header_block<R: Read>(reader: &mut R, buf: &mut [u8; 512]) -> Result<bool, UpdateError> {
    let mut read_total = 0usize;
    while read_total < buf.len() {
        let n = reader
            .read(&mut buf[read_total..])
            .map_err(|err| UpdateError::Parse(format!("failed reading tar header: {err}")))?;
        if n == 0 {
            if read_total == 0 {
                return Ok(false);
            }
            return Err(UpdateError::Parse("truncated tar header block".to_owned()));
        }
        read_total += n;
    }
    Ok(true)
}

fn verify_tar_checksum(hdr: &[u8; 512]) -> Result<(), UpdateError> {
    let expected = parse_tar_octal(&hdr[148..156])?;
    let actual: u64 = hdr
        .iter()
        .enumerate()
        .map(|(i, &b)| {
            if (148..156).contains(&i) {
                u64::from(b' ')
            } else {
                u64::from(b)
            }
        })
        .sum();
    if actual != expected {
        return Err(UpdateError::Parse("tar header checksum mismatch".to_owned()));
    }
    Ok(())
}

fn parse_tar_octal(field: &[u8]) -> Result<u64, UpdateError> {
    let end = field.iter().position(|&b| b == 0).unwrap_or(field.len());
    let text = std::str::from_utf8(&field[..end])
        .map_err(|_| UpdateError::Parse("non-UTF8 tar octal field".to_owned()))?
        .trim();
    if text.is_empty() {
        return Ok(0);
    }
    u64::from_str_radix(text, 8)
        .map_err(|_| UpdateError::Parse(format!("invalid tar octal value `{text}`")))
}

fn parse_tar_cstr(field: &[u8]) -> Result<&str, UpdateError> {
    let end = field.iter().position(|&b| b == 0).unwrap_or(field.len());
    std::str::from_utf8(&field[..end])
        .map_err(|_| UpdateError::Parse("non-UTF8 tar path field".to_owned()))
}

fn parse_tar_relative_path(hdr: &[u8; 512]) -> Result<PathBuf, UpdateError> {
    let name = parse_tar_cstr(&hdr[0..100])?;
    let prefix = parse_tar_cstr(&hdr[345..500])?;
    let combined = if prefix.is_empty() {
        name.to_owned()
    } else {
        format!("{prefix}/{name}")
    };
    validate_safe_tar_path(&combined)
}

fn validate_safe_tar_path(raw: &str) -> Result<PathBuf, UpdateError> {
    if raw.is_empty() || raw.contains('\0') || raw.contains('\\') || raw.starts_with('/') {
        return Err(UpdateError::Parse(format!("unsafe tar path `{raw}`")));
    }
    let mut clean = PathBuf::new();
    for comp in Path::new(raw).components() {
        match comp {
            Component::Normal(seg) => clean.push(seg),
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(UpdateError::Parse(format!(
                    "path traversal in tar entry `{raw}`"
                )));
            }
        }
    }
    if clean.as_os_str().is_empty() {
        return Err(UpdateError::Parse("empty tar entry path".to_owned()));
    }
    Ok(clean)
}

fn ensure_tar_subdirs(dest_dir: &Path, rel_dir: &Path) -> Result<(), UpdateError> {
    let mut cur = dest_dir.to_path_buf();
    for comp in rel_dir.components() {
        cur.push(comp);
        ensure_dir_no_symlink(&cur)
            .map_err(|err| UpdateError::Io(std::io::Error::other(err.to_string())))?;
    }
    Ok(())
}

fn write_tar_regular_file<R: Read>(
    reader: &mut R,
    dest_dir: &Path,
    rel_path: &Path,
    size: u64,
) -> Result<(), UpdateError> {
    if let Some(parent) = rel_path.parent()
        && !parent.as_os_str().is_empty()
    {
        ensure_tar_subdirs(dest_dir, parent)?;
    }
    let out_path = dest_dir.join(rel_path);
    reject_if_symlink(&out_path)
        .map_err(|err| UpdateError::Io(std::io::Error::other(err.to_string())))?;
    let mut out = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .open(&out_path)?;

    let mut remaining = size;
    let mut buf = [0u8; 8192];
    while remaining > 0 {
        let want = usize::try_from(remaining.min(buf.len() as u64)).unwrap_or(buf.len());
        let n = reader
            .read(&mut buf[..want])
            .map_err(|err| UpdateError::Parse(format!("failed reading tar payload: {err}")))?;
        if n == 0 {
            return Err(UpdateError::Parse("truncated tar file payload".to_owned()));
        }
        out.write_all(&buf[..n])?;
        remaining -= n as u64;
    }
    out.flush()?;

    let rem = size % 512;
    if rem != 0 {
        let pad = usize::try_from(512 - rem).unwrap_or(0);
        let mut pad_buf = [0u8; 512];
        reader
            .read_exact(&mut pad_buf[..pad])
            .map_err(|err| UpdateError::Parse(format!("truncated tar padding: {err}")))?;
    }
    Ok(())
}

fn set_executable_permissions(path: &Path) -> Result<(), UpdateError> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let mut perms = fs::metadata(path)?.permissions();
        perms.set_mode(0o755);
        fs::set_permissions(path, perms)?;
    }
    #[cfg(not(unix))]
    {
        let _ = path;
    }
    Ok(())
}

/// Launches the verified native installer UI (`.exe`, `.dmg`, or extracted Linux `rocx-installer`).
pub fn launch_downloaded_update(installer_path: &Path) -> Result<(), UpdateError> {
    if cfg!(target_os = "windows") {
        Command::new(installer_path)
            .spawn()
            .map_err(|err| UpdateError::LaunchFailed(err.to_string()))?;
        Ok(())
    } else if cfg!(target_os = "macos") {
        Command::new("open")
            .arg(installer_path)
            .spawn()
            .map_err(|err| UpdateError::LaunchFailed(err.to_string()))?;
        Ok(())
    } else if cfg!(target_os = "linux") {
        let parent = installer_path
            .parent()
            .ok_or_else(|| UpdateError::LaunchFailed("missing update parent dir".to_owned()))?;
        let extracted_dir = parent.join("extracted");
        if extracted_dir.exists() {
            let _ = fs::remove_dir_all(&extracted_dir);
        }
        let bin = extract_linux_tarball_safe(installer_path, &extracted_dir)?;
        Command::new(&bin)
            .current_dir(&extracted_dir)
            .spawn()
            .map_err(|err| UpdateError::LaunchFailed(err.to_string()))?;
        Ok(())
    } else {
        Err(UpdateError::UnsupportedPlatform)
    }
}

/// Formats a byte count into a human-readable string (`B`, `KB`, `MB`).
#[must_use]
pub fn format_byte_size(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = 1024.0 * 1024.0;
    let b = bytes as f64;
    if b >= MB {
        format!("{:.1} MB", b / MB)
    } else if b >= KB {
        format!("{:.0} KB", b / KB)
    } else {
        format!("{bytes} B")
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::io::Write as _;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{SystemTime, UNIX_EPOCH};

    use flate2::Compression;
    use flate2::write::GzEncoder;
    use sha2::{Digest, Sha256};

    use super::{
        AvailableUpdate, DownloadProgress, GITHUB_RELEASES_API_URL, GITHUB_RELEASES_WEB_URL,
        GitHubAsset, GitHubRelease, SemVer, TargetOs, UpdateCheckOutcome, UpdateError,
        UpdateHttpClient, check_for_updates, download_and_verify_update,
        expected_installer_asset_name, extract_linux_tarball_safe, find_expected_sha256,
        format_byte_size, is_safe_flat_filename, parse_release_tag_for_os, sanitize_release_notes,
        select_latest_update, should_notify_startup_update, validate_api_url,
        validate_download_url, validate_release_page_url,
    };

    static TEST_SEQ: AtomicU64 = AtomicU64::new(1);

    struct TempDirGuard(PathBuf);

    impl TempDirGuard {
        fn new(label: &str) -> Self {
            let seq = TEST_SEQ.fetch_add(1, Ordering::Relaxed);
            let nanos = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0, |d| d.as_nanos());
            let dir = std::env::temp_dir().join(format!(
                "rocx-updater-test-{label}-{}-{nanos}-{seq}",
                std::process::id()
            ));
            std::fs::create_dir_all(&dir).expect("create temp test dir");
            Self(dir)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TempDirGuard {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    struct MockHttpClient {
        bytes_by_url: BTreeMap<String, Vec<u8>>,
        err_by_url: BTreeMap<String, String>,
    }

    impl MockHttpClient {
        fn new() -> Self {
            Self {
                bytes_by_url: BTreeMap::new(),
                err_by_url: BTreeMap::new(),
            }
        }

        fn insert(&mut self, url: &str, bytes: &[u8]) {
            self.bytes_by_url.insert(url.to_owned(), bytes.to_vec());
        }
    }

    impl UpdateHttpClient for MockHttpClient {
        fn get_bytes(
            &self,
            url: &str,
            max_bytes: usize,
            is_api: bool,
        ) -> Result<Vec<u8>, UpdateError> {
            if is_api {
                validate_api_url(url)?;
            } else {
                validate_download_url(url)?;
            }
            if let Some(msg) = self.err_by_url.get(url) {
                return Err(UpdateError::Http(msg.clone()));
            }
            let data = self
                .bytes_by_url
                .get(url)
                .ok_or_else(|| UpdateError::Http(format!("missing mock URL {url}")))?;
            if data.len() > max_bytes {
                return Err(UpdateError::SizeLimit(format!(
                    "exceeded {max_bytes} bytes"
                )));
            }
            Ok(data.clone())
        }

        fn download_to_file(
            &self,
            url: &str,
            dest_part: &Path,
            max_bytes: u64,
            progress: &DownloadProgress,
        ) -> Result<String, UpdateError> {
            validate_download_url(url)?;
            if progress.is_cancelled() {
                return Err(UpdateError::Cancelled);
            }
            let data = self
                .bytes_by_url
                .get(url)
                .ok_or_else(|| UpdateError::Http(format!("missing mock URL {url}")))?;
            if data.len() as u64 > max_bytes {
                return Err(UpdateError::SizeLimit(format!(
                    "exceeded {max_bytes} bytes"
                )));
            }
            progress
                .total_bytes
                .store(data.len() as u64, Ordering::Relaxed);
            std::fs::write(dest_part, data)?;
            progress
                .downloaded_bytes
                .store(data.len() as u64, Ordering::Relaxed);
            if progress.is_cancelled() {
                let _ = std::fs::remove_file(dest_part);
                return Err(UpdateError::Cancelled);
            }
            Ok(hex::encode(Sha256::digest(data)))
        }
    }

    fn build_ustar_entry(path: &str, typeflag: u8, data: &[u8]) -> Vec<u8> {
        let mut hdr = [0u8; 512];
        let name_bytes = path.as_bytes();
        hdr[..name_bytes.len().min(100)].copy_from_slice(&name_bytes[..name_bytes.len().min(100)]);
        hdr[100..108].copy_from_slice(b"0000755\0");
        hdr[108..116].copy_from_slice(b"0000000\0");
        hdr[116..124].copy_from_slice(b"0000000\0");
        let size_str = format!("{:011o}\0", data.len());
        hdr[124..136].copy_from_slice(size_str.as_bytes());
        hdr[136..148].copy_from_slice(b"00000000000\0");
        hdr[148..156].fill(b' ');
        hdr[156] = typeflag;
        hdr[257..263].copy_from_slice(b"ustar\0");
        hdr[263..265].copy_from_slice(b"00");
        let sum: u32 = hdr.iter().map(|&b| u32::from(b)).sum();
        let chk = format!("{sum:06o}\0 ");
        hdr[148..156].copy_from_slice(chk.as_bytes());

        let mut out = hdr.to_vec();
        if !data.is_empty() {
            out.extend_from_slice(data);
            let rem = data.len() % 512;
            if rem != 0 {
                out.resize(out.len() + (512 - rem), 0);
            }
        }
        out
    }

    fn build_tar_gz(entries: &[(&str, u8, &[u8])]) -> Vec<u8> {
        let mut tar = Vec::new();
        for (path, kind, data) in entries {
            tar.extend_from_slice(&build_ustar_entry(path, *kind, data));
        }
        tar.resize(tar.len() + 1024, 0);
        let mut enc = GzEncoder::new(Vec::new(), Compression::default());
        enc.write_all(&tar).expect("write tar");
        enc.finish().expect("finish gzip")
    }

    #[test]
    fn semver_and_tag_parsing_handles_os_and_unified_tags() {
        assert_eq!(
            SemVer::parse_strict("v0.2.5"),
            Some(SemVer {
                major: 0,
                minor: 2,
                patch: 5
            })
        );
        assert!(SemVer::parse_strict("0.10.0") > SemVer::parse_strict("0.2.9"));
        assert_eq!(SemVer::parse_strict("0.2"), None);
        assert_eq!(SemVer::parse_strict("0.2.5-beta"), None);
        assert_eq!(SemVer::parse_strict("0.2.a"), None);

        assert_eq!(
            parse_release_tag_for_os("v0.2.5-windows", TargetOs::Windows),
            Some(SemVer {
                major: 0,
                minor: 2,
                patch: 5
            })
        );
        assert_eq!(
            parse_release_tag_for_os("v0.2.5-macos", TargetOs::Windows),
            None
        );
        assert_eq!(
            parse_release_tag_for_os("v0.2.5-android", TargetOs::Linux),
            None
        );
        assert_eq!(
            parse_release_tag_for_os("v0.3.0", TargetOs::Macos),
            Some(SemVer {
                major: 0,
                minor: 3,
                patch: 0
            })
        );
        assert_eq!(
            expected_installer_asset_name("0.2.5", TargetOs::Windows, "x86_64"),
            "rocx-0.2.5-x86_64-setup.exe"
        );
        assert_eq!(
            expected_installer_asset_name("0.2.5", TargetOs::Macos, "aarch64"),
            "Rocx-0.2.5-aarch64.dmg"
        );
        assert_eq!(
            expected_installer_asset_name("0.2.5", TargetOs::Linux, "x86_64"),
            "rocx-0.2.5-x86_64.tar.gz"
        );
    }

    #[test]
    fn url_validation_rejects_untrusted_hosts_and_schemes() {
        assert!(validate_api_url(GITHUB_RELEASES_API_URL).is_ok());
        assert!(validate_api_url("http://api.github.com/repos/ExcerWise/Rocx/releases").is_err());
        assert!(validate_api_url("https://evil.example.com/repos/ExcerWise/Rocx/releases").is_err());
        assert!(validate_api_url("https://api.github.com/repos/other/repo/releases").is_err());

        assert!(
            validate_download_url(
                "https://github.com/ExcerWise/Rocx/releases/download/v0.2.5-windows/rocx-0.2.5-x86_64-setup.exe"
            )
            .is_ok()
        );
        assert!(
            validate_download_url("https://objects.githubusercontent.com/github-production/abc")
                .is_ok()
        );
        assert!(
            validate_download_url(
                "https://release-assets.githubusercontent.com/github-production/abc"
            )
            .is_ok()
        );
        assert!(validate_download_url("https://user@github.com/ExcerWise/Rocx/releases/").is_err());
        assert!(validate_download_url("https://github.com/Other/Repo/releases/download/x").is_err());
        assert!(validate_download_url("https://evil.com/rocx.exe").is_err());

        assert_eq!(
            validate_release_page_url("https://github.com/ExcerWise/Rocx/releases/tag/v0.2.5-windows"),
            "https://github.com/ExcerWise/Rocx/releases/tag/v0.2.5-windows"
        );
        assert_eq!(
            validate_release_page_url("https://evil.example.com/phish"),
            GITHUB_RELEASES_WEB_URL
        );
    }

    #[test]
    fn release_selection_skips_drafts_prereleases_and_picks_newest_matching_os() {
        let releases = vec![
            GitHubRelease {
                tag_name: "v0.9.0-windows".to_owned(),
                name: Some("Draft".to_owned()),
                body: None,
                html_url: "https://github.com/ExcerWise/Rocx/releases/tag/v0.9.0-windows"
                    .to_owned(),
                draft: true,
                prerelease: false,
                published_at: None,
                assets: vec![],
            },
            GitHubRelease {
                tag_name: "v0.8.0-windows".to_owned(),
                name: Some("Preview".to_owned()),
                body: None,
                html_url: "https://github.com/ExcerWise/Rocx/releases/tag/v0.8.0-windows"
                    .to_owned(),
                draft: false,
                prerelease: true,
                published_at: None,
                assets: vec![],
            },
            GitHubRelease {
                tag_name: "v0.4.0-linux".to_owned(),
                name: Some("Linux Only".to_owned()),
                body: None,
                html_url: "https://github.com/ExcerWise/Rocx/releases/tag/v0.4.0-linux".to_owned(),
                draft: false,
                prerelease: false,
                published_at: None,
                assets: vec![],
            },
            GitHubRelease {
                tag_name: "v0.2.5-windows".to_owned(),
                name: Some("Rocx v0.2.5 (Windows)".to_owned()),
                body: Some("Line 1\r\n\x07Line 2".to_owned()),
                html_url: "https://github.com/ExcerWise/Rocx/releases/tag/v0.2.5-windows"
                    .to_owned(),
                draft: false,
                prerelease: false,
                published_at: Some("2026-12-10T10:00:00Z".to_owned()),
                assets: vec![
                    GitHubAsset {
                        name: "rocx-0.2.5-x86_64-setup.exe".to_owned(),
                        browser_download_url: "https://github.com/ExcerWise/Rocx/releases/download/v0.2.5-windows/rocx-0.2.5-x86_64-setup.exe".to_owned(),
                        size: 12345,
                        digest: None,
                    },
                    GitHubAsset {
                        name: "SHA256SUMS.txt".to_owned(),
                        browser_download_url: "https://github.com/ExcerWise/Rocx/releases/download/v0.2.5-windows/SHA256SUMS.txt".to_owned(),
                        size: 128,
                        digest: None,
                    },
                ],
            },
        ];

        let outcome =
            select_latest_update("0.2.4", &releases, TargetOs::Windows, "x86_64").expect("select");
        let UpdateCheckOutcome::Available(update) = outcome else {
            panic!("expected available update");
        };
        let update = *update;
        assert_eq!(update.version, "0.2.5");
        assert_eq!(update.notes, "Line 1\nLine 2");
        assert_eq!(
            update.installer_asset.as_ref().map(|a| a.name.as_str()),
            Some("rocx-0.2.5-x86_64-setup.exe")
        );
        assert_eq!(
            update.checksums_asset.as_ref().map(|a| a.name.as_str()),
            Some("SHA256SUMS.txt")
        );

        let same =
            select_latest_update("0.2.5", &releases, TargetOs::Windows, "x86_64").expect("same");
        assert_eq!(
            same,
            UpdateCheckOutcome::UpToDate {
                current_version: "0.2.5".to_owned()
            }
        );

        assert!(
            should_notify_startup_update(&UpdateCheckOutcome::Available(Box::new(update.clone())), Some("0.2.5"))
                .is_none()
        );
        assert!(
            should_notify_startup_update(&UpdateCheckOutcome::Available(Box::new(update.clone())), Some("0.2.4"))
                .is_some()
        );
        assert!(
            should_notify_startup_update(&UpdateCheckOutcome::Available(Box::new(update)), None)
                .is_some()
        );
    }

    #[test]
    fn checksum_parsing_and_download_verification_work_end_to_end() {
        let payload = b"FAKE-INSTALLER-PAYLOAD";
        let sha = hex::encode(Sha256::digest(payload));
        let sums = format!(
            "{}  rocx-0.2.5-x86_64-portable.zip\n{sha}  rocx-0.2.5-x86_64-setup.exe\r\n",
            "0".repeat(64)
        );
        assert_eq!(
            find_expected_sha256(Some(&sums), "rocx-0.2.5-x86_64-setup.exe", None).as_deref(),
            Some(sha.as_str())
        );
        assert_eq!(
            find_expected_sha256(None, "rocx-0.2.5-x86_64-setup.exe", Some(&format!("sha256:{sha}"))).as_deref(),
            Some(sha.as_str())
        );
        assert_eq!(
            find_expected_sha256(None, "rocx-0.2.5-x86_64-setup.exe", None),
            None
        );

        let installer_url = "https://github.com/ExcerWise/Rocx/releases/download/v0.2.5-windows/rocx-0.2.5-x86_64-setup.exe";
        let sums_url = "https://github.com/ExcerWise/Rocx/releases/download/v0.2.5-windows/SHA256SUMS.txt";
        let json_body = serde_json::json!([
            {
                "tag_name": "v0.2.5-windows",
                "name": "Rocx v0.2.5 (Windows)",
                "body": "Fixes and improvements.",
                "html_url": "https://github.com/ExcerWise/Rocx/releases/tag/v0.2.5-windows",
                "draft": false,
                "prerelease": false,
                "assets": [
                    {
                        "name": "rocx-0.2.5-x86_64-setup.exe",
                        "browser_download_url": installer_url,
                        "size": payload.len()
                    },
                    {
                        "name": "SHA256SUMS.txt",
                        "browser_download_url": sums_url,
                        "size": sums.len()
                    }
                ]
            }
        ])
        .to_string();

        let mut client = MockHttpClient::new();
        client.insert(GITHUB_RELEASES_API_URL, json_body.as_bytes());
        client.insert(sums_url, sums.as_bytes());
        client.insert(installer_url, payload);

        let outcome = check_for_updates(&client, "0.2.4", TargetOs::Windows, "x86_64")
            .expect("check succeeds");
        let UpdateCheckOutcome::Available(update) = outcome else {
            panic!("expected available");
        };
        let update = *update;

        let temp = TempDirGuard::new("verify_download");
        let stale_dir = temp.path().join("0.2.3");
        std::fs::create_dir_all(&stale_dir).expect("mkdir stale");
        let progress = DownloadProgress::new(payload.len() as u64);
        let downloaded_path =
            download_and_verify_update(&client, temp.path(), &update, &progress)
                .expect("download & verify");
        assert!(downloaded_path.is_file());
        assert!(!stale_dir.exists(), "older version cache should be pruned");
        assert_eq!(progress.snapshot(), (payload.len() as u64, payload.len() as u64));

        // Corrupt mock payload and verify mismatch rejects and deletes .part file.
        let temp_bad = TempDirGuard::new("bad_sha");
        let mut bad_client = MockHttpClient::new();
        bad_client.insert(sums_url, sums.as_bytes());
        bad_client.insert(installer_url, b"CORRUPTED");
        let bad_progress = DownloadProgress::default();
        let err = download_and_verify_update(&bad_client, temp_bad.path(), &update, &bad_progress)
            .expect_err("checksum mismatch must fail");
        assert!(matches!(err, UpdateError::IntegrityMismatch(_)));
        assert!(!temp_bad.path().join("0.2.5").join("rocx-0.2.5-x86_64-setup.exe").exists());
        assert!(!temp_bad.path().join("0.2.5").join("rocx-0.2.5-x86_64-setup.exe.part").exists());

        // Missing digest fails closed.
        let mut no_digest_update: AvailableUpdate = update.clone();
        no_digest_update.checksums_asset = None;
        if let Some(ref mut a) = no_digest_update.installer_asset {
            a.digest = None;
        }
        assert!(matches!(
            download_and_verify_update(&client, temp_bad.path(), &no_digest_update, &DownloadProgress::default()),
            Err(UpdateError::IntegrityMismatch(_))
        ));

        // Cancellation fails with UpdateError::Cancelled.
        let cancel_progress = DownloadProgress::default();
        cancel_progress.cancel();
        assert!(matches!(
            download_and_verify_update(&client, temp_bad.path(), &update, &cancel_progress),
            Err(UpdateError::Cancelled)
        ));
    }

    #[test]
    fn linux_tar_extraction_extracts_valid_bundle_and_rejects_traversal_and_symlinks() {
        let temp = TempDirGuard::new("linux_tar");
        let valid_tar = build_tar_gz(&[
            ("./rocx-installer", b'0', b"INSTALLER-BIN"),
            ("./payload.zip", b'0', b"PK\x03\x04ZIP"),
            ("./install.sh", b'0', b"#!/bin/sh\n"),
        ]);
        let valid_tgz = temp.path().join("rocx-0.2.5-x86_64.tar.gz");
        std::fs::write(&valid_tgz, &valid_tar).expect("write valid tgz");
        let out_dir = temp.path().join("extracted");
        let bin = extract_linux_tarball_safe(&valid_tgz, &out_dir).expect("extract valid");
        assert_eq!(bin, out_dir.join("rocx-installer"));
        assert!(out_dir.join("payload.zip").is_file());

        let traversal_tar = build_tar_gz(&[("../evil", b'0', b"oops")]);
        let bad_tgz = temp.path().join("traversal.tar.gz");
        std::fs::write(&bad_tgz, &traversal_tar).expect("write bad tgz");
        assert!(matches!(
            extract_linux_tarball_safe(&bad_tgz, &temp.path().join("out1")),
            Err(UpdateError::Parse(_))
        ));

        let symlink_tar = build_tar_gz(&[("./link", b'2', b"")]);
        let sym_tgz = temp.path().join("symlink.tar.gz");
        std::fs::write(&sym_tgz, &symlink_tar).expect("write sym tgz");
        assert!(matches!(
            extract_linux_tarball_safe(&sym_tgz, &temp.path().join("out2")),
            Err(UpdateError::Parse(_))
        ));
    }

    #[test]
    fn helpers_sanitize_notes_filenames_and_sizes() {
        assert!(is_safe_flat_filename("rocx-0.2.5-x86_64-setup.exe"));
        assert!(!is_safe_flat_filename("../bad"));
        assert!(!is_safe_flat_filename("dir/file"));
        assert!(!is_safe_flat_filename(""));

        let long_notes = "a".repeat(5000);
        let sanitized = sanitize_release_notes(Some(&long_notes));
        assert!(sanitized.ends_with('…'));
        assert!(sanitized.chars().count() <= 4097);

        assert_eq!(format_byte_size(512), "512 B");
        assert_eq!(format_byte_size(2048), "2 KB");
        assert_eq!(format_byte_size(3 * 1024 * 1024), "3.0 MB");
    }
}
