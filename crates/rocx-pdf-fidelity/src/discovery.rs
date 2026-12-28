//! Streaming manifest discovery, SHA-256 deduplication, and deterministic stratified sampling.

use std::collections::{BTreeMap, HashSet};
use std::fs::{self, File};
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::args::PdfFidelityOptions;

/// File-size bucket used for stratified sampling and reporting.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SizeBucket {
    Xs,
    Sm,
    Md,
    Lg,
}

impl SizeBucket {
    /// All buckets in ascending size order.
    pub const ALL: [Self; 4] = [Self::Xs, Self::Sm, Self::Md, Self::Lg];

    /// Stable short tag used in reports and `--size-buckets`.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Xs => "xs",
            Self::Sm => "sm",
            Self::Md => "md",
            Self::Lg => "lg",
        }
    }

    /// Maps byte length to a size bucket.
    #[must_use]
    pub const fn from_bytes(bytes: u64) -> Self {
        if bytes < 100 * 1024 {
            Self::Xs
        } else if bytes < 1024 * 1024 {
            Self::Sm
        } else if bytes < 10 * 1024 * 1024 {
            Self::Md
        } else {
            Self::Lg
        }
    }

    /// Parses a bucket name from CLI flags.
    pub fn parse(raw: &str) -> Result<Self, String> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "xs" | "xs_lt_100k" => Ok(Self::Xs),
            "sm" | "sm_100k_1m" => Ok(Self::Sm),
            "md" | "md_1m_10m" => Ok(Self::Md),
            "lg" | "lg_ge_10m" => Ok(Self::Lg),
            other => Err(format!(
                "unknown size bucket `{other}`; expected one of: xs, sm, md, lg"
            )),
        }
    }
}

/// Discovered PDF input entry ready for evaluation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscoveredPdf {
    pub id: String,
    pub path: PathBuf,
    pub sha256: Option<String>,
    pub size_bytes: u64,
    pub size_bucket: SizeBucket,
    pub country_code: Option<String>,
}

/// Discovery summary counts reported before execution begins.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct DiscoveryStats {
    pub manifest_rows: usize,
    pub missing_files: usize,
    pub duplicates_skipped: usize,
    pub selected: usize,
}

#[derive(Debug, Deserialize)]
struct ManifestRow {
    local_path: String,
    #[serde(default)]
    size_bytes: u64,
    #[serde(default)]
    sha256: Option<String>,
    #[serde(default)]
    country_code: Option<String>,
}

/// Discovers PDFs from `--manifest` and/or `--input` paths, applying filters and sampling.
pub fn discover_pdfs(
    opts: &PdfFidelityOptions,
) -> Result<(Vec<DiscoveredPdf>, DiscoveryStats), String> {
    let mut stats = DiscoveryStats::default();
    let mut found = Vec::new();

    if let Some(manifest) = &opts.manifest {
        let root = opts
            .corpus_root
            .clone()
            .or_else(|| manifest.parent().map(Path::to_path_buf))
            .unwrap_or_else(|| PathBuf::from("."));
        load_manifest_pdfs(manifest, &root, opts, &mut found, &mut stats)?;
    }

    if !opts.inputs.is_empty() {
        discover_input_paths(&opts.inputs, opts, &mut found)?;
    }

    if opts.manifest.is_none() && opts.inputs.is_empty() {
        return Err("no input specified; pass --input <path> and/or --manifest <path>".to_owned());
    }

    apply_post_filters(&mut found, opts);
    if let Some(sample_n) = opts.sample {
        found = sample_stratified(found, sample_n, &opts.seed);
    }
    if opts.offset > 0 {
        if opts.offset >= found.len() {
            found.clear();
        } else {
            found.drain(..opts.offset);
        }
    }
    if let Some(limit) = opts.limit {
        found.truncate(limit);
    }

    stats.selected = found.len();
    Ok((found, stats))
}

fn load_manifest_pdfs(
    manifest_path: &Path,
    corpus_root: &Path,
    opts: &PdfFidelityOptions,
    out: &mut Vec<DiscoveredPdf>,
    stats: &mut DiscoveryStats,
) -> Result<(), String> {
    let file = File::open(manifest_path)
        .map_err(|err| format!("open manifest `{}`: {err}", manifest_path.display()))?;
    let reader = BufReader::new(file);
    let mut seen_hashes: HashSet<String> = HashSet::new();
    let filter_lower = opts.filter.as_deref().map(str::to_ascii_lowercase);

    for line_res in reader.lines() {
        let line = line_res
            .map_err(|err| format!("read manifest `{}`: {err}", manifest_path.display()))?;
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        stats.manifest_rows += 1;
        let Ok(row) = serde_json::from_str::<ManifestRow>(trimmed) else {
            continue;
        };
        let Some(entry) = accept_manifest_row(
            row,
            corpus_root,
            opts,
            filter_lower.as_deref(),
            &mut seen_hashes,
            stats,
        ) else {
            continue;
        };
        out.push(entry);
    }
    Ok(())
}

fn accept_manifest_row(
    row: ManifestRow,
    corpus_root: &Path,
    opts: &PdfFidelityOptions,
    filter_lower: Option<&str>,
    seen_hashes: &mut HashSet<String>,
    stats: &mut DiscoveryStats,
) -> Option<DiscoveredPdf> {
    let rel = row.local_path.replace('\\', "/");
    if !rel.to_ascii_lowercase().ends_with(".pdf") {
        return None;
    }
    if let Some(needle) = filter_lower
        && !rel.to_ascii_lowercase().contains(needle)
    {
        return None;
    }
    let country = row
        .country_code
        .as_deref()
        .map(|s| s.trim().to_ascii_uppercase())
        .filter(|s| !s.is_empty());
    if let Some(allowed) = &opts.countries
        && !country
            .as_deref()
            .is_some_and(|c| allowed.iter().any(|a| a == c))
    {
        return None;
    }
    let bucket = SizeBucket::from_bytes(row.size_bytes);
    if let Some(allowed) = &opts.size_buckets
        && !allowed.contains(&bucket)
    {
        return None;
    }
    let sha = row
        .sha256
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty());
    if opts.dedupe
        && let Some(ref digest) = sha
        && !seen_hashes.insert(digest.clone())
    {
        stats.duplicates_skipped += 1;
        return None;
    }
    let Some(resolved) = resolve_manifest_path(corpus_root, &rel, row.size_bytes) else {
        stats.missing_files += 1;
        return None;
    };
    let size_bytes = if row.size_bytes > 0 {
        row.size_bytes
    } else {
        fs::metadata(&resolved).map_or(0, |m| m.len())
    };
    Some(DiscoveredPdf {
        id: rel,
        path: resolved,
        sha256: sha,
        size_bytes,
        size_bucket: SizeBucket::from_bytes(size_bytes),
        country_code: country,
    })
}

/// Resolves `rel` directly under `root`, falling back to flattened `<CC>/<filename>`.
pub(crate) fn resolve_manifest_path(root: &Path, rel: &str, expected_len: u64) -> Option<PathBuf> {
    let direct = root.join(rel);
    if matches_file(&direct, expected_len) {
        return Some(direct);
    }
    let mut parts = rel.split('/');
    let country = parts.next()?;
    let leaf = parts.next_back()?;
    let flattened = root.join(country).join(leaf);
    if matches_file(&flattened, expected_len) {
        return Some(flattened);
    }
    None
}

fn matches_file(path: &Path, expected_len: u64) -> bool {
    let Ok(meta) = fs::metadata(path) else {
        return false;
    };
    meta.is_file() && (expected_len == 0 || meta.len() == expected_len)
}

fn discover_input_paths(
    inputs: &[PathBuf],
    opts: &PdfFidelityOptions,
    out: &mut Vec<DiscoveredPdf>,
) -> Result<(), String> {
    let mut found = Vec::new();
    for input in inputs {
        if !input.exists() {
            return Err(format!("input path does not exist: {}", input.display()));
        }
        if input.is_file() {
            maybe_push_pdf(input, input.parent().unwrap_or(input), &mut found);
        } else if input.is_dir() {
            collect_dir_pdfs(input, input, &mut found)?;
        }
    }
    found.sort_by(|a, b| a.id.cmp(&b.id).then_with(|| a.path.cmp(&b.path)));
    found.dedup_by(|a, b| a.path == b.path);

    if let Some(allowed) = &opts.size_buckets {
        found.retain(|p| allowed.contains(&p.size_bucket));
    }
    if let Some(needle) = opts.filter.as_deref() {
        let lower = needle.to_ascii_lowercase();
        found.retain(|p| p.id.to_ascii_lowercase().contains(&lower));
    }
    out.extend(found);
    Ok(())
}

fn collect_dir_pdfs(root: &Path, dir: &Path, out: &mut Vec<DiscoveredPdf>) -> Result<(), String> {
    let entries =
        fs::read_dir(dir).map_err(|err| format!("read directory `{}`: {err}", dir.display()))?;
    let mut paths = Vec::new();
    for entry in entries {
        paths.push(
            entry
                .map_err(|err| format!("directory entry error: {err}"))?
                .path(),
        );
    }
    paths.sort();
    for path in paths {
        if path.is_dir() {
            collect_dir_pdfs(root, &path, out)?;
        } else if path.is_file() {
            maybe_push_pdf(&path, root, out);
        }
    }
    Ok(())
}

fn maybe_push_pdf(path: &Path, root: &Path, out: &mut Vec<DiscoveredPdf>) {
    let is_pdf = path
        .extension()
        .and_then(|s| s.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("pdf"));
    if !is_pdf {
        return;
    }
    let size_bytes = fs::metadata(path).map_or(0, |m| m.len());
    let rel = path.strip_prefix(root).unwrap_or(path);
    let id = rel.to_string_lossy().replace('\\', "/");
    let country_code = id
        .split('/')
        .next()
        .filter(|s| s.len() == 2 && s.bytes().all(|b| b.is_ascii_uppercase()))
        .map(str::to_owned);
    out.push(DiscoveredPdf {
        id,
        path: path.to_path_buf(),
        sha256: None,
        size_bytes,
        size_bucket: SizeBucket::from_bytes(size_bytes),
        country_code,
    });
}

fn apply_post_filters(found: &mut Vec<DiscoveredPdf>, opts: &PdfFidelityOptions) {
    if let Some(allowed) = &opts.countries {
        found.retain(|p| {
            p.country_code
                .as_deref()
                .is_some_and(|c| allowed.iter().any(|a| a == c))
        });
    }
}

/// Deterministically selects up to `target` PDFs using round-robin across `(country, size_bucket)`.
#[must_use]
pub fn sample_stratified(
    candidates: Vec<DiscoveredPdf>,
    target: usize,
    seed: &str,
) -> Vec<DiscoveredPdf> {
    if candidates.len() <= target {
        return candidates;
    }
    let mut strata: BTreeMap<(String, SizeBucket), Vec<DiscoveredPdf>> = BTreeMap::new();
    for item in candidates {
        let country = item.country_code.clone().unwrap_or_else(|| "UN".to_owned());
        strata
            .entry((country, item.size_bucket))
            .or_default()
            .push(item);
    }
    for items in strata.values_mut() {
        items.sort_by_key(|item| {
            let key = item.sha256.as_deref().unwrap_or(item.id.as_str());
            rank_hash(seed, key)
        });
    }

    let keys: Vec<(String, SizeBucket)> = strata.keys().cloned().collect();
    let mut cursors: BTreeMap<(String, SizeBucket), usize> = BTreeMap::new();
    let mut picked = Vec::with_capacity(target);
    while picked.len() < target {
        let mut progressed = false;
        for key in &keys {
            if picked.len() >= target {
                break;
            }
            let Some(items) = strata.get(key) else {
                continue;
            };
            let cursor = cursors.entry(key.clone()).or_insert(0);
            if *cursor < items.len() {
                picked.push(items[*cursor].clone());
                *cursor += 1;
                progressed = true;
            }
        }
        if !progressed {
            break;
        }
    }
    picked.sort_by(|a, b| a.id.cmp(&b.id));
    picked
}

fn rank_hash(seed: &str, key: &str) -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update(seed.as_bytes());
    hasher.update(b":");
    hasher.update(key.as_bytes());
    hasher.finalize().into()
}

#[cfg(test)]
mod tests;
