use super::{
    ALLOWED_DOWNLOAD_HOSTS, AvailableUpdate, BufReader, Command, Component, DOWNLOAD_CHUNK_BYTES,
    Digest, DownloadProgress, File, GITHUB_RELEASES_API_URL, GITHUB_RELEASES_WEB_URL, GitHubAsset,
    GitHubRelease, GzDecoder, MAX_CHECKSUMS_BYTES, MAX_RELEASE_NOTES_CHARS,
    MAX_RELEASES_JSON_BYTES, MAX_TAR_ENTRIES, MAX_TAR_EXTRACTED_BYTES, MAX_UPDATE_DOWNLOAD_BYTES,
    OpenOptions, Ordering, Path, PathBuf, Read, ReleaseAsset, SemVer, Sha256, TargetOs,
    UpdateCheckOutcome, UpdateError, UpdateHttpClient, Write, ensure_dir_no_symlink, fs,
    reject_if_symlink,
};

pub(super) fn parse_numeric_part(part: &str) -> Option<u64> {
    if part.is_empty() || !part.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    part.parse::<u64>().ok()
}

pub(super) fn stream_body_with_hash<R: Read>(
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
    Ok(const_hex::encode(hasher.finalize()))
}

pub(super) const fn is_redirect_status(status: u16) -> bool {
    matches!(status, 301 | 302 | 303 | 307 | 308)
}

pub(super) fn format_http_status_error(status: u16) -> UpdateError {
    if status == 403 || status == 429 {
        UpdateError::Http(format!(
            "GitHub API rate limit or access denied (HTTP {status})"
        ))
    } else {
        UpdateError::Http(format!("HTTP {status}"))
    }
}

pub(super) fn validate_request_url(url: &str, is_api: bool) -> Result<(), UpdateError> {
    if is_api {
        validate_api_url(url)
    } else {
        validate_download_url(url)
    }
}

fn contains_encoded_path_escape(path_only: &str) -> bool {
    let bytes = path_only.as_bytes();
    bytes.windows(3).any(|w| {
        w.eq_ignore_ascii_case(b"%2e")
            || w.eq_ignore_ascii_case(b"%2f")
            || w.eq_ignore_ascii_case(b"%5c")
    })
}

fn path_starts_with_boundary(path: &str, prefix: &str) -> bool {
    path.get(..prefix.len())
        .is_some_and(|head| head.eq_ignore_ascii_case(prefix))
        && matches!(
            path.as_bytes().get(prefix.len()),
            None | Some(b'/' | b'?' | b'#')
        )
}

pub(super) fn parse_https_host_and_path(url: &str) -> Result<(String, &str), UpdateError> {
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
    let path_only = path.split(['?', '#']).next().unwrap_or("");
    if path_only.contains('\\')
        || path_only.split('/').any(|seg| seg == ".." || seg == ".")
        || contains_encoded_path_escape(path_only)
    {
        return Err(UpdateError::UntrustedUrl(format!(
            "path traversal disallowed in `{url}`"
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
    if !path_starts_with_boundary(path, "/repos/excerwise/rocx/releases") {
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
    if host == "github.com"
        && !path
            .get(.."/excerwise/rocx/releases/".len())
            .is_some_and(|head| head.eq_ignore_ascii_case("/excerwise/rocx/releases/"))
    {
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
        && path_starts_with_boundary(path, "/excerwise/rocx/releases")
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
    let mut out = String::with_capacity(raw.len().min(MAX_RELEASE_NOTES_CHARS + 4));
    let mut chars = raw.chars().peekable();
    let mut char_count = 0usize;
    while let Some(raw_ch) = chars.next() {
        let ch = if raw_ch == '\r' {
            if chars.peek() == Some(&'\n') {
                chars.next();
            }
            '\n'
        } else {
            raw_ch
        };
        if !(ch == '\n' || ch == '\t' || !ch.is_control()) {
            continue;
        }
        if char_count >= MAX_RELEASE_NOTES_CHARS {
            out.push('…');
            break;
        }
        out.push(ch);
        char_count += 1;
    }
    let trimmed = out.trim();
    if trimmed.len() == out.len() {
        out
    } else {
        trimmed.to_owned()
    }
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
    // Platform tags carry no channel suffix. Follow prereleases only when
    // GitHub identifies the running platform build as a published prerelease.
    let include_prereleases = releases.iter().any(|release| {
        !release.draft
            && release.prerelease
            && parse_release_tag_for_os(&release.tag_name, os) == Some(current)
    });
    let mut best: Option<(SemVer, &GitHubRelease)> = None;
    for release in releases {
        if release.draft || (release.prerelease && !include_prereleases) {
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

pub(super) fn build_available_update(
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

pub(super) fn find_valid_asset(assets: &[GitHubAsset], target_name: &str) -> Option<ReleaseAsset> {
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
    let releases: Vec<GitHubRelease> = serde_json::from_slice(&raw).map_err(|err| {
        UpdateError::Parse(format!("failed to decode GitHub releases JSON: {err}"))
    })?;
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

pub(super) fn parse_sha256sums_for_file(text: &str, target_name: &str) -> Option<String> {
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

pub(super) fn normalize_sha256_hex(raw: &str) -> Option<String> {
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
        UpdateError::IntegrityMismatch(format!("missing SHA-256 digest for `{}`", asset.name))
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

pub(super) fn fetch_optional_checksums_text(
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

pub(super) fn sha256_file_matches(path: &Path, expected_hex: &str) -> bool {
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
    const_hex::encode(hasher.finalize()).eq_ignore_ascii_case(expected_hex)
}

pub(super) fn cleanup_stale_version_dirs(updates_dir: &Path, keep_version: &str) {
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

pub(super) fn extract_tar_stream_safe<R: Read>(
    reader: &mut R,
    dest_dir: &Path,
) -> Result<(), UpdateError> {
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

pub(super) fn read_tar_header_block<R: Read>(
    reader: &mut R,
    buf: &mut [u8; 512],
) -> Result<bool, UpdateError> {
    let mut read_total = 0usize;
    while read_total < buf.len() {
        let n = reader
            .read(&mut buf[read_total..])
            .map_err(|err| UpdateError::Parse(format!("failed reading archive header: {err}")))?;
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

pub(super) fn verify_tar_checksum(hdr: &[u8; 512]) -> Result<(), UpdateError> {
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
        return Err(UpdateError::Parse(
            "tar header checksum mismatch".to_owned(),
        ));
    }
    Ok(())
}

pub(super) fn parse_tar_octal(field: &[u8]) -> Result<u64, UpdateError> {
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

pub(super) fn parse_tar_cstr(field: &[u8]) -> Result<&str, UpdateError> {
    let end = field.iter().position(|&b| b == 0).unwrap_or(field.len());
    std::str::from_utf8(&field[..end])
        .map_err(|_| UpdateError::Parse("non-UTF8 tar path field".to_owned()))
}

pub(super) fn parse_tar_relative_path(hdr: &[u8; 512]) -> Result<PathBuf, UpdateError> {
    let name = parse_tar_cstr(&hdr[0..100])?;
    let prefix = parse_tar_cstr(&hdr[345..500])?;
    let combined = if prefix.is_empty() {
        name.to_owned()
    } else {
        format!("{prefix}/{name}")
    };
    validate_safe_tar_path(&combined)
}

pub(super) fn validate_safe_tar_path(raw: &str) -> Result<PathBuf, UpdateError> {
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

pub(super) fn ensure_tar_subdirs(dest_dir: &Path, rel_dir: &Path) -> Result<(), UpdateError> {
    let mut cur = dest_dir.to_path_buf();
    for comp in rel_dir.components() {
        cur.push(comp);
        ensure_dir_no_symlink(&cur)
            .map_err(|err| UpdateError::Io(std::io::Error::other(err.to_string())))?;
    }
    Ok(())
}

pub(super) fn write_tar_regular_file<R: Read>(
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
            .map_err(|err| UpdateError::Parse(format!("failed reading archive payload: {err}")))?;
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

pub(super) fn set_executable_permissions(path: &Path) -> Result<(), UpdateError> {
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
