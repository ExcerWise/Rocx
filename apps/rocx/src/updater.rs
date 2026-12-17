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

mod download_verify;
pub use self::download_verify::{
    check_for_updates, download_and_verify_update, expected_installer_asset_name,
    extract_linux_tarball_safe, find_expected_sha256, format_byte_size, is_safe_flat_filename,
    launch_downloaded_update, parse_release_tag_for_os, sanitize_release_notes,
    select_latest_update, should_notify_startup_update, validate_api_url, validate_download_url,
    validate_release_page_url,
};
use self::download_verify::{
    format_http_status_error, is_redirect_status, parse_numeric_part, stream_body_with_hash,
    validate_request_url,
};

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
        req.call().map_err(|err| UpdateError::Http(err.to_string()))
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

#[cfg(test)]
mod tests;
