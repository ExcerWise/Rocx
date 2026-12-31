//! Deterministic, SHA-256-deduplicated stratified corpus manifest builder.

use std::collections::{BTreeMap, HashSet};
use std::fs::{self, File};
use std::io::{BufRead, BufReader, BufWriter, Read, Write};
use std::path::{Path, PathBuf};

use serde::Deserialize;
use sha2::{Digest, Sha256};

use super::args::ManifestArgs;
use super::types::{BenchFormat, ManifestEntry, ManifestMeta, SizeBucket};

#[derive(Debug, Clone)]
pub(super) struct Candidate {
    pub(super) format: BenchFormat,
    pub(super) size_bytes: u64,
    pub(super) size_bucket: SizeBucket,
    pub(super) sha256: String,
    pub(super) collection: String,
    pub(super) region: Option<String>,
    pub(super) rel_path: String,
    pub(super) abs_path: PathBuf,
    pub(super) verified_hash: bool,
}

#[derive(Debug, Deserialize)]
struct UniversityIndexRow {
    local_path: String,
    size_bytes: u64,
    sha256: String,
    #[serde(default)]
    country_code: Option<String>,
}

/// Builds and persists a frozen stratified manifest and its metadata JSON.
pub fn build_manifest(args: &ManifestArgs) -> Result<ManifestMeta, String> {
    let candidates = collect_all_candidates(&args.corpus_root)?;
    let selected = select_stratified(candidates, args.per_format, &args.seed)?;

    fs::create_dir_all(&args.out_dir)
        .map_err(|err| format!("create manifest dir {}: {err}", args.out_dir.display()))?;
    let manifest_path = args.out_dir.join(format!("{}-manifest.jsonl", args.name));
    let meta_path = args.out_dir.join(format!("{}-meta.json", args.name));

    let manifest_sha256 = write_manifest_jsonl(&manifest_path, &selected)?;
    let meta = build_meta(&selected, args, manifest_sha256);
    let meta_json = serde_json::to_string_pretty(&meta)
        .map_err(|err| format!("serialize manifest meta: {err}"))?;
    fs::write(&meta_path, meta_json)
        .map_err(|err| format!("write manifest meta {}: {err}", meta_path.display()))?;

    println!(
        "manifest: wrote {} entries ({}) -> {}",
        meta.total_files,
        meta.manifest_sha256,
        manifest_path.display()
    );
    Ok(meta)
}

/// Reads a frozen `manifest.jsonl` into memory.
pub fn load_manifest(path: &Path) -> Result<Vec<ManifestEntry>, String> {
    let file =
        File::open(path).map_err(|err| format!("open manifest {}: {err}", path.display()))?;
    let reader = BufReader::new(file);
    let mut entries = Vec::new();
    for (idx, line_res) in reader.lines().enumerate() {
        let line = line_res.map_err(|err| format!("read manifest line {}: {err}", idx + 1))?;
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let entry: ManifestEntry = serde_json::from_str(trimmed)
            .map_err(|err| format!("parse manifest line {}: {err}", idx + 1))?;
        entries.push(entry);
    }
    Ok(entries)
}

/// Computes SHA-256 hex digest of a file using streaming reads.
pub fn sha256_file_hex(path: &Path) -> Result<String, String> {
    let mut file = File::open(path).map_err(|err| format!("open {}: {err}", path.display()))?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 65_536];
    loop {
        let n = file
            .read(&mut buf)
            .map_err(|err| format!("read {}: {err}", path.display()))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(const_hex::encode(hasher.finalize()))
}

fn collect_all_candidates(corpus_root: &Path) -> Result<Vec<Candidate>, String> {
    let mut all = Vec::new();
    for collection in ["test-corpus", "bugs", "fidelity"] {
        let dir = corpus_root.join(collection);
        if dir.is_dir() {
            walk_hashed_collection(corpus_root, &dir, collection, &mut all)?;
        }
    }
    let uni_dir = corpus_root.join("universities");
    let uni_index = uni_dir.join("manifest.jsonl");
    if uni_index.is_file() {
        load_university_candidates(corpus_root, &uni_dir, &uni_index, &mut all)?;
    } else if uni_dir.is_dir() {
        walk_hashed_collection(corpus_root, &uni_dir, "universities", &mut all)?;
    }
    Ok(all)
}

fn walk_hashed_collection(
    corpus_root: &Path,
    start_dir: &Path,
    collection: &str,
    out: &mut Vec<Candidate>,
) -> Result<(), String> {
    let mut stack = vec![start_dir.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let entries =
            fs::read_dir(&dir).map_err(|err| format!("read_dir {}: {err}", dir.display()))?;
        for entry_res in entries {
            let entry = entry_res.map_err(|err| format!("dir entry {}: {err}", dir.display()))?;
            let path = entry.path();
            let ft = entry
                .file_type()
                .map_err(|err| format!("file_type {}: {err}", path.display()))?;
            if ft.is_symlink() {
                continue;
            }
            if ft.is_dir() {
                stack.push(path);
                continue;
            }
            if !ft.is_file() {
                continue;
            }
            let Some(format) = path
                .extension()
                .and_then(|s| s.to_str())
                .and_then(BenchFormat::from_extension)
            else {
                continue;
            };
            let meta = entry
                .metadata()
                .map_err(|err| format!("metadata {}: {err}", path.display()))?;
            let size_bytes = meta.len();
            if size_bytes == 0 {
                continue;
            }
            let sha256 = sha256_file_hex(&path)?;
            let rel_path = path
                .strip_prefix(corpus_root)
                .unwrap_or(&path)
                .to_string_lossy()
                .replace('\\', "/");
            out.push(Candidate {
                format,
                size_bytes,
                size_bucket: SizeBucket::from_bytes(size_bytes),
                sha256,
                collection: collection.to_owned(),
                region: None,
                rel_path,
                abs_path: path,
                verified_hash: true,
            });
        }
    }
    Ok(())
}

fn load_university_candidates(
    corpus_root: &Path,
    uni_dir: &Path,
    index_path: &Path,
    out: &mut Vec<Candidate>,
) -> Result<(), String> {
    let file = File::open(index_path)
        .map_err(|err| format!("open university index {}: {err}", index_path.display()))?;
    let reader = BufReader::new(file);
    for line_res in reader.lines() {
        let Ok(line) = line_res else {
            break;
        };
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Ok(row) = serde_json::from_str::<UniversityIndexRow>(trimmed) else {
            continue;
        };
        if row.size_bytes == 0 || row.sha256.len() != 64 {
            continue;
        }
        let rel_sub = row.local_path.replace('\\', "/");
        let Some(abs_path) = resolve_university_path(uni_dir, &rel_sub, row.size_bytes) else {
            continue;
        };
        let Some(format) = abs_path
            .extension()
            .and_then(|s| s.to_str())
            .and_then(BenchFormat::from_extension)
        else {
            continue;
        };
        let rel_path = abs_path
            .strip_prefix(corpus_root)
            .unwrap_or(&abs_path)
            .to_string_lossy()
            .replace('\\', "/");
        out.push(Candidate {
            format,
            size_bytes: row.size_bytes,
            size_bucket: SizeBucket::from_bytes(row.size_bytes),
            sha256: row.sha256.to_ascii_lowercase(),
            collection: "universities".to_owned(),
            region: row.country_code,
            rel_path,
            abs_path,
            verified_hash: false,
        });
    }
    Ok(())
}

pub(super) fn resolve_university_path(
    uni_dir: &Path,
    rel_sub: &str,
    expected_len: u64,
) -> Option<PathBuf> {
    let direct = uni_dir.join(rel_sub);
    if let Ok(meta) = fs::metadata(&direct)
        && meta.is_file()
        && meta.len() == expected_len
    {
        return Some(direct);
    }
    // University folders may be flattened from `<CC>/<domain>/<file>` to `<CC>/<file>`.
    let mut parts = rel_sub.split('/');
    let country = parts.next()?;
    let file_name = parts.next_back()?;
    let flattened = uni_dir.join(country).join(file_name);
    if let Ok(meta) = fs::metadata(&flattened)
        && meta.is_file()
        && meta.len() == expected_len
    {
        return Some(flattened);
    }
    None
}

/// Deterministically selects up to `per_format` SHA-256-unique entries per format.
pub(super) fn select_stratified(
    candidates: Vec<Candidate>,
    per_format: usize,
    seed: &str,
) -> Result<Vec<ManifestEntry>, String> {
    let mut selected = Vec::with_capacity(per_format.saturating_mul(BenchFormat::ALL.len()));
    let mut seen_hashes = HashSet::new();

    for format in BenchFormat::ALL {
        let mut pool: Vec<Candidate> = candidates
            .iter()
            .filter(|c| c.format == format)
            .cloned()
            .collect();
        let chosen = pick_for_format(format, &mut pool, per_format, seed, &mut seen_hashes)?;
        selected.extend(chosen);
    }

    selected.sort_by(|a, b| (a.format, &a.file_id).cmp(&(b.format, &b.file_id)));
    Ok(selected)
}

fn pick_for_format(
    format: BenchFormat,
    pool: &mut [Candidate],
    quota: usize,
    seed: &str,
    seen_hashes: &mut HashSet<String>,
) -> Result<Vec<ManifestEntry>, String> {
    let mut picked: Vec<ManifestEntry> = Vec::with_capacity(quota);

    let priority_order: &[&str] = match format {
        BenchFormat::Doc => &["test-corpus", "universities"],
        BenchFormat::Docx => &["test-corpus", "bugs", "fidelity", "universities"],
        BenchFormat::Pdf => &["fidelity", "test-corpus"],
    };

    for collection in priority_order {
        let remaining = quota.saturating_sub(picked.len());
        if remaining == 0 {
            break;
        }
        let take_cap = if format == BenchFormat::Docx && *collection == "fidelity" {
            remaining.min(1_500)
        } else {
            remaining
        };
        let mut group: Vec<Candidate> = pool
            .iter()
            .filter(|c| c.collection == *collection)
            .cloned()
            .collect();
        take_stratified_from_group(&mut group, take_cap, seed, seen_hashes, &mut picked)?;
    }

    Ok(picked)
}

fn take_stratified_from_group(
    group: &mut [Candidate],
    take_cap: usize,
    seed: &str,
    seen_hashes: &mut HashSet<String>,
    out: &mut Vec<ManifestEntry>,
) -> Result<(), String> {
    let mut buckets: BTreeMap<SizeBucket, Vec<Candidate>> = BTreeMap::new();
    for item in group.iter().cloned() {
        buckets.entry(item.size_bucket).or_default().push(item);
    }
    for items in buckets.values_mut() {
        items.sort_by_key(|c| rank_key(seed, &c.sha256));
    }

    // Round-robin across non-empty size buckets so rare large files are always represented.
    let mut cursor: BTreeMap<SizeBucket, usize> = BTreeMap::new();
    let mut taken = 0usize;
    loop {
        if taken >= take_cap {
            break;
        }
        let mut progressed = false;
        for bucket in SizeBucket::ALL {
            if taken >= take_cap {
                break;
            }
            let Some(items) = buckets.get(&bucket) else {
                continue;
            };
            let idx = cursor.entry(bucket).or_insert(0);
            while *idx < items.len() {
                let candidate = &items[*idx];
                *idx += 1;
                if !seen_hashes.insert(candidate.sha256.clone()) {
                    continue;
                }
                let final_hash = if candidate.verified_hash {
                    candidate.sha256.clone()
                } else {
                    match sha256_file_hex(&candidate.abs_path) {
                        Ok(h) => h,
                        Err(_) => continue,
                    }
                };
                if !candidate.verified_hash
                    && final_hash != candidate.sha256
                    && !seen_hashes.insert(final_hash.clone())
                {
                    continue;
                }
                out.push(make_manifest_entry(candidate, final_hash));
                taken += 1;
                progressed = true;
                break;
            }
        }
        if !progressed {
            break;
        }
    }
    Ok(())
}

fn make_manifest_entry(candidate: &Candidate, final_hash: String) -> ManifestEntry {
    let prefix = &final_hash[..16];
    ManifestEntry {
        file_id: format!("{}-{}", candidate.format.as_str(), prefix),
        format: candidate.format,
        size_bytes: candidate.size_bytes,
        size_bucket: candidate.size_bucket,
        sha256: final_hash,
        collection: candidate.collection.clone(),
        region: candidate.region.clone(),
        rel_path: candidate.rel_path.clone(),
    }
}

fn rank_key(seed: &str, sha256: &str) -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update(seed.as_bytes());
    hasher.update(b":");
    hasher.update(sha256.as_bytes());
    hasher.finalize().into()
}

fn write_manifest_jsonl(path: &Path, entries: &[ManifestEntry]) -> Result<String, String> {
    let file =
        File::create(path).map_err(|err| format!("create manifest {}: {err}", path.display()))?;
    let mut writer = BufWriter::new(file);
    let mut hasher = Sha256::new();
    for entry in entries {
        let line = serde_json::to_string(entry)
            .map_err(|err| format!("serialize manifest entry: {err}"))?;
        hasher.update(line.as_bytes());
        hasher.update(b"\n");
        writeln!(writer, "{line}")
            .map_err(|err| format!("write manifest {}: {err}", path.display()))?;
    }
    writer
        .flush()
        .map_err(|err| format!("flush manifest {}: {err}", path.display()))?;
    Ok(const_hex::encode(hasher.finalize()))
}

fn build_meta(
    entries: &[ManifestEntry],
    args: &ManifestArgs,
    manifest_sha256: String,
) -> ManifestMeta {
    let mut by_format: BTreeMap<String, usize> = BTreeMap::new();
    let mut by_collection: BTreeMap<String, usize> = BTreeMap::new();
    let mut by_format_and_bucket: BTreeMap<String, BTreeMap<String, usize>> = BTreeMap::new();

    for entry in entries {
        let fmt = entry.format.as_str().to_owned();
        *by_format.entry(fmt.clone()).or_insert(0) += 1;
        *by_collection.entry(entry.collection.clone()).or_insert(0) += 1;
        *by_format_and_bucket
            .entry(fmt)
            .or_default()
            .entry(entry.size_bucket.as_str().to_owned())
            .or_insert(0) += 1;
    }

    ManifestMeta {
        created_utc: super::aggregate::now_utc_iso8601(),
        seed: args.seed.clone(),
        per_format_quota: args.per_format,
        total_files: entries.len(),
        manifest_sha256,
        by_format,
        by_collection,
        by_format_and_bucket,
    }
}
