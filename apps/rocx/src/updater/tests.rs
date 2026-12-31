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
    UpdateHttpClient, check_for_updates, download_and_verify_update, expected_installer_asset_name,
    extract_linux_tarball_safe, find_expected_sha256, format_byte_size, is_safe_flat_filename,
    parse_release_tag_for_os, sanitize_release_notes, select_latest_update,
    should_notify_startup_update, validate_api_url, validate_download_url,
    validate_release_page_url,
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
    fn get_bytes(&self, url: &str, max_bytes: usize, is_api: bool) -> Result<Vec<u8>, UpdateError> {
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
        Ok(const_hex::encode(Sha256::digest(data)))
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
        validate_download_url("https://release-assets.githubusercontent.com/github-production/abc")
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
fn windows_prerelease_follows_published_windows_prereleases() {
    let mut client = MockHttpClient::new();
    let body = serde_json::json!([
        {"tag_name": "v0.3.1-windows", "prerelease": true},
        {"tag_name": "v0.3.0-windows", "prerelease": true},
        {"tag_name": "v0.3.2-windows", "prerelease": true, "draft": true},
        {"tag_name": "v0.3.3-linux", "prerelease": true}
    ]);
    client.insert(GITHUB_RELEASES_API_URL, body.to_string().as_bytes());
    let outcome = check_for_updates(&client, "0.3.0", TargetOs::Windows, "x86_64").unwrap();
    let UpdateCheckOutcome::Available(update) = outcome else {
        panic!("expected Windows update");
    };
    assert_eq!(update.version, "0.3.1");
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

    let same = select_latest_update("0.2.5", &releases, TargetOs::Windows, "x86_64").expect("same");
    assert_eq!(
        same,
        UpdateCheckOutcome::UpToDate {
            current_version: "0.2.5".to_owned()
        }
    );

    assert!(
        should_notify_startup_update(
            &UpdateCheckOutcome::Available(Box::new(update.clone())),
            Some("0.2.5")
        )
        .is_none()
    );
    assert!(
        should_notify_startup_update(
            &UpdateCheckOutcome::Available(Box::new(update.clone())),
            Some("0.2.4")
        )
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
    let sha = const_hex::encode(Sha256::digest(payload));
    let sums = format!(
        "{}  rocx-0.2.5-x86_64-portable.zip\n{sha}  rocx-0.2.5-x86_64-setup.exe\r\n",
        "0".repeat(64)
    );
    assert_eq!(
        find_expected_sha256(Some(&sums), "rocx-0.2.5-x86_64-setup.exe", None).as_deref(),
        Some(sha.as_str())
    );
    assert_eq!(
        find_expected_sha256(
            None,
            "rocx-0.2.5-x86_64-setup.exe",
            Some(&format!("sha256:{sha}"))
        )
        .as_deref(),
        Some(sha.as_str())
    );
    assert_eq!(
        find_expected_sha256(None, "rocx-0.2.5-x86_64-setup.exe", None),
        None
    );

    let installer_url = "https://github.com/ExcerWise/Rocx/releases/download/v0.2.5-windows/rocx-0.2.5-x86_64-setup.exe";
    let sums_url =
        "https://github.com/ExcerWise/Rocx/releases/download/v0.2.5-windows/SHA256SUMS.txt";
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

    let outcome =
        check_for_updates(&client, "0.2.4", TargetOs::Windows, "x86_64").expect("check succeeds");
    let UpdateCheckOutcome::Available(update) = outcome else {
        panic!("expected available");
    };
    let update = *update;

    let temp = TempDirGuard::new("verify_download");
    let stale_dir = temp.path().join("0.2.3");
    std::fs::create_dir_all(&stale_dir).expect("mkdir stale");
    let progress = DownloadProgress::new(payload.len() as u64);
    let downloaded_path = download_and_verify_update(&client, temp.path(), &update, &progress)
        .expect("download & verify");
    assert!(downloaded_path.is_file());
    assert!(!stale_dir.exists(), "older version cache should be pruned");
    assert_eq!(
        progress.snapshot(),
        (payload.len() as u64, payload.len() as u64)
    );

    // Corrupt mock payload and verify mismatch rejects and deletes .part file.
    let temp_bad = TempDirGuard::new("bad_sha");
    let mut bad_client = MockHttpClient::new();
    bad_client.insert(sums_url, sums.as_bytes());
    bad_client.insert(installer_url, b"CORRUPTED");
    let bad_progress = DownloadProgress::default();
    let err = download_and_verify_update(&bad_client, temp_bad.path(), &update, &bad_progress)
        .expect_err("checksum mismatch must fail");
    assert!(matches!(err, UpdateError::IntegrityMismatch(_)));
    assert!(
        !temp_bad
            .path()
            .join("0.2.5")
            .join("rocx-0.2.5-x86_64-setup.exe")
            .exists()
    );
    assert!(
        !temp_bad
            .path()
            .join("0.2.5")
            .join("rocx-0.2.5-x86_64-setup.exe.part")
            .exists()
    );

    // Missing digest fails closed.
    let mut no_digest_update: AvailableUpdate = update.clone();
    no_digest_update.checksums_asset = None;
    if let Some(ref mut a) = no_digest_update.installer_asset {
        a.digest = None;
    }
    assert!(matches!(
        download_and_verify_update(
            &client,
            temp_bad.path(),
            &no_digest_update,
            &DownloadProgress::default()
        ),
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
    assert_eq!(sanitize_release_notes(None), "");
    assert_eq!(
        sanitize_release_notes(Some("  line1\r\nline2\rline3\x07\tkeep  ")),
        "line1\nline2\nline3\tkeep"
    );
}

#[test]
fn url_validation_rejects_path_traversal_encoded_escapes_and_prefix_spoofing() {
    for bad_api in [
        "https://api.github.com/repos/ExcerWise/Rocx/releases-evil",
        "https://api.github.com/repos/ExcerWise/Rocx/releases/../../other/repo/releases",
        "https://api.github.com/repos/ExcerWise/Rocx/releases/%2e%2e/other",
        "https://api.github.com/repos/ExcerWise/Rocx/releases\\..\\other",
        "https://api.github.com:notaport/repos/ExcerWise/Rocx/releases",
        "https://[::1]/repos/ExcerWise/Rocx/releases",
        "",
    ] {
        assert!(
            matches!(validate_api_url(bad_api), Err(UpdateError::UntrustedUrl(_))),
            "expected API URL rejection for `{bad_api}`"
        );
    }

    for bad_dl in [
        "https://github.com/ExcerWise/Rocx/releases/../../attacker/repo/releases/download/v1/x.exe",
        "https://github.com/ExcerWise/Rocx/releases/download/%2E%2E/evil.exe",
        "https://github.com/ExcerWise/Rocx/releases/download/a%2fb.exe",
        "https://github.com/ExcerWise/Rocx/releases/download/a%5cb.exe",
        "https://github.com/ExcerWise/Rocx/releases/./download/v1/x.exe",
        "https://objects.githubusercontent.com/bucket/../other",
    ] {
        assert!(
            matches!(
                validate_download_url(bad_dl),
                Err(UpdateError::UntrustedUrl(_))
            ),
            "expected download URL rejection for `{bad_dl}`"
        );
    }

    assert_eq!(
        validate_release_page_url("https://github.com/ExcerWise/Rocx/releases-evil"),
        GITHUB_RELEASES_WEB_URL
    );
    assert_eq!(
        validate_release_page_url("https://github.com/ExcerWise/Rocx/releases/../../evil"),
        GITHUB_RELEASES_WEB_URL
    );
    assert_eq!(
        validate_release_page_url("https://github.com/ExcerWise/Rocx/releases?page=2"),
        "https://github.com/ExcerWise/Rocx/releases?page=2"
    );
}

#[test]
fn stream_body_http_helpers_and_client_validation_cover_edge_paths() {
    use super::download_verify::{
        format_http_status_error, is_redirect_status, stream_body_with_hash, validate_request_url,
    };
    use super::{UreqUpdateClient, launch_downloaded_update};

    assert!(TargetOs::current().is_some());
    assert!(is_redirect_status(302) && is_redirect_status(308) && !is_redirect_status(200));
    assert!(format_http_status_error(403).to_string().contains("403"));
    assert!(format_http_status_error(429).to_string().contains("429"));
    assert!(format_http_status_error(500).to_string().contains("500"));
    assert!(validate_request_url(GITHUB_RELEASES_API_URL, true).is_ok());
    assert!(validate_request_url("https://evil.invalid/x", false).is_err());

    let temp = TempDirGuard::new("stream_body");
    let out_path = temp.path().join("payload.bin");
    let progress = DownloadProgress::new(10);
    let mut f = std::fs::File::create(&out_path).expect("create file");
    let digest = stream_body_with_hash(&b"0123456789"[..], &mut f, 10, &progress).expect("stream");
    assert_eq!(digest, const_hex::encode(Sha256::digest(b"0123456789")));
    assert_eq!(progress.snapshot(), (10, 10));

    let mut f_limit = std::fs::File::create(temp.path().join("over.bin")).expect("create");
    assert!(matches!(
        stream_body_with_hash(
            &b"0123456789X"[..],
            &mut f_limit,
            10,
            &DownloadProgress::default()
        ),
        Err(UpdateError::SizeLimit(_))
    ));

    let cancelled = DownloadProgress::default();
    cancelled.cancel();
    let mut f_cancel = std::fs::File::create(temp.path().join("cancel.bin")).expect("create");
    assert!(matches!(
        stream_body_with_hash(&b"hello"[..], &mut f_cancel, 10, &cancelled),
        Err(UpdateError::Cancelled)
    ));

    let client = UreqUpdateClient::default();
    assert!(matches!(
        client.get_bytes(
            "http://api.github.com/repos/ExcerWise/Rocx/releases",
            1024,
            true
        ),
        Err(UpdateError::UntrustedUrl(_))
    ));
    assert!(matches!(
        client.download_to_file(
            "http://evil.invalid/x.exe",
            &temp.path().join("x.part"),
            1024,
            &DownloadProgress::default(),
        ),
        Err(UpdateError::UntrustedUrl(_))
    ));
    #[cfg(windows)]
    assert!(matches!(
        launch_downloaded_update(&temp.path().join("does-not-exist-installer.exe")),
        Err(UpdateError::LaunchFailed(_))
    ));
    #[cfg(target_os = "linux")]
    assert!(
        launch_downloaded_update(&temp.path().join("does-not-exist-installer.tar.gz")).is_err()
    );
}

#[test]
fn linux_tar_extraction_covers_subdirs_and_corrupt_archive_errors() {
    let temp = TempDirGuard::new("linux_tar_edges");
    let with_dir = build_tar_gz(&[
        ("sub/", b'5', b""),
        ("sub/readme.txt", b'0', b"ok"),
        ("rocx-installer", b'0', b"BIN"),
        ("payload.zip", b'0', b"ZIP"),
    ]);
    let ok_tgz = temp.path().join("ok.tar.gz");
    std::fs::write(&ok_tgz, &with_dir).expect("write ok");
    let dest = temp.path().join("out_ok");
    let bin = extract_linux_tarball_safe(&ok_tgz, &dest).expect("extract with subdir");
    assert_eq!(bin, dest.join("rocx-installer"));
    assert!(dest.join("sub").join("readme.txt").is_file());

    // Missing required payload.zip fails closed.
    let missing_payload = build_tar_gz(&[("rocx-installer", b'0', b"BIN")]);
    let mp_tgz = temp.path().join("missing_payload.tar.gz");
    std::fs::write(&mp_tgz, &missing_payload).expect("write");
    assert!(matches!(
        extract_linux_tarball_safe(&mp_tgz, &temp.path().join("out_mp")),
        Err(UpdateError::Parse(_))
    ));

    // Corrupt tar header checksum fails closed.
    let mut raw_entry = build_ustar_entry("rocx-installer", b'0', b"BIN");
    raw_entry[0] ^= 0xFF;
    let mut enc = GzEncoder::new(Vec::new(), Compression::default());
    enc.write_all(&raw_entry).expect("write corrupt");
    let corrupt_tgz = temp.path().join("corrupt.tar.gz");
    std::fs::write(&corrupt_tgz, enc.finish().expect("finish")).expect("write");
    assert!(matches!(
        extract_linux_tarball_safe(&corrupt_tgz, &temp.path().join("out_corrupt")),
        Err(UpdateError::Parse(_))
    ));

    // Truncated tar header fails closed.
    let mut enc2 = GzEncoder::new(Vec::new(), Compression::default());
    enc2.write_all(&[1u8; 100]).expect("write trunc");
    let trunc_tgz = temp.path().join("trunc.tar.gz");
    std::fs::write(&trunc_tgz, enc2.finish().expect("finish")).expect("write");
    assert!(matches!(
        extract_linux_tarball_safe(&trunc_tgz, &temp.path().join("out_trunc")),
        Err(UpdateError::Parse(_))
    ));
}
