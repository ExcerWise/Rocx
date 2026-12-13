use std::collections::BTreeMap;
use std::io::{Cursor, Read};

use rocx_contracts::ResourceLimits;
use rocx_store::{
    OoxmlPackage, canonical_ooxml_hash, diff_semantic_digests, semantic_digest,
    validate_package_invariants,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use zip::ZipArchive;

/// ZIP archive part-retention report comparing original and roundtripped bytes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct ZipRetentionReport {
    pub original_part_count: usize,
    pub roundtrip_part_count: usize,
    pub missing_parts: Vec<String>,
    pub added_parts: Vec<String>,
    pub changed_media_parts: Vec<String>,
    pub lost_extension_parts: Vec<String>,
}

/// OOXML store structural & semantic-digest comparison report.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct OoxmlStructuralReport {
    pub invariants_ok: bool,
    pub invariant_error: Option<String>,
    pub semantic_diff_count: usize,
    pub first_semantic_diff: Option<String>,
    pub main_part_canonical_equal: Option<bool>,
}

/// Combined structural report for one roundtrip artifact.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct StructuralComparison {
    pub retention: ZipRetentionReport,
    pub ooxml: Option<OoxmlStructuralReport>,
}

/// Compares ZIP entries and OOXML semantic/canonical trees between `orig_bytes` and `rt_bytes`.
pub fn compare_structure(
    ext: &str,
    orig_bytes: &[u8],
    rt_bytes: &[u8],
) -> Result<StructuralComparison, String> {
    let retention = compare_zip_parts(orig_bytes, rt_bytes)?;
    let ooxml = if matches!(ext, "docx" | "dotx") {
        Some(compare_ooxml_structure(orig_bytes, rt_bytes))
    } else {
        None
    };

    Ok(StructuralComparison { retention, ooxml })
}

/// Compares ZIP part names and SHA-256 digests between original and roundtripped containers.
pub fn compare_zip_parts(orig_bytes: &[u8], rt_bytes: &[u8]) -> Result<ZipRetentionReport, String> {
    let orig_map = hash_zip_entries(orig_bytes)?;
    let rt_map = hash_zip_entries(rt_bytes)?;

    let mut missing_parts = Vec::new();
    let mut added_parts = Vec::new();
    let mut changed_media_parts = Vec::new();
    let mut lost_extension_parts = Vec::new();

    for (name, orig_hash) in &orig_map {
        match rt_map.get(name) {
            None => {
                missing_parts.push(name.clone());
                if is_extension_part(name) {
                    lost_extension_parts.push(name.clone());
                }
            }
            Some(rt_hash) => {
                if is_media_part(name) && orig_hash != rt_hash {
                    changed_media_parts.push(name.clone());
                }
            }
        }
    }

    for name in rt_map.keys() {
        if !orig_map.contains_key(name) {
            added_parts.push(name.clone());
        }
    }

    Ok(ZipRetentionReport {
        original_part_count: orig_map.len(),
        roundtrip_part_count: rt_map.len(),
        missing_parts,
        added_parts,
        changed_media_parts,
        lost_extension_parts,
    })
}

fn hash_zip_entries(bytes: &[u8]) -> Result<BTreeMap<String, [u8; 32]>, String> {
    let mut archive =
        ZipArchive::new(Cursor::new(bytes)).map_err(|err| format!("open zip failed: {err}"))?;
    let mut map = BTreeMap::new();
    for idx in 0..archive.len() {
        let mut entry = archive
            .by_index(idx)
            .map_err(|err| format!("read zip entry {idx}: {err}"))?;
        if entry.is_dir() {
            continue;
        }
        let name = entry
            .name()
            .map_err(|err| format!("read zip entry name {idx}: {err}"))?
            .replace('\\', "/");
        let mut buf = Vec::new();
        entry
            .read_to_end(&mut buf)
            .map_err(|err| format!("read zip bytes `{name}`: {err}"))?;
        let digest: [u8; 32] = Sha256::digest(&buf).into();
        map.insert(name, digest);
    }
    Ok(map)
}

fn is_media_part(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.starts_with("word/media/") || lower.starts_with("pictures/")
}

fn is_extension_part(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.starts_with("customxml/")
        || lower.starts_with("word/charts/")
        || lower.starts_with("word/diagrams/")
        || lower.starts_with("word/embeddings/")
        || lower.starts_with("word/fonts/")
        || lower.starts_with("word/activex/")
        || lower == "word/vbaproject.bin"
}

/// Evaluates `rocx-store` invariants, `semantic_digest`, and `canonical_ooxml_hash` on `.docx`.
pub fn compare_ooxml_structure(orig_bytes: &[u8], rt_bytes: &[u8]) -> OoxmlStructuralReport {
    let limits = ResourceLimits::default();
    let orig_pkg = match OoxmlPackage::from_bytes(orig_bytes, &limits) {
        Ok((pkg, _)) => pkg,
        Err(err) => {
            return OoxmlStructuralReport {
                invariants_ok: false,
                invariant_error: Some(format!("original load failed: {err}")),
                ..OoxmlStructuralReport::default()
            };
        }
    };
    let rt_pkg = match OoxmlPackage::from_bytes(rt_bytes, &limits) {
        Ok((pkg, _)) => pkg,
        Err(err) => {
            return OoxmlStructuralReport {
                invariants_ok: false,
                invariant_error: Some(format!("roundtrip load failed: {err}")),
                ..OoxmlStructuralReport::default()
            };
        }
    };

    let invariants_res = validate_package_invariants(&rt_pkg);
    let (invariants_ok, invariant_error) = match invariants_res {
        Ok(()) => (true, None),
        Err(err) => (false, Some(err.to_string())),
    };

    let diffs = diff_semantic_digests(&semantic_digest(&orig_pkg), &semantic_digest(&rt_pkg));
    let first_semantic_diff = diffs
        .first()
        .map(|d| format!("{}: {} -> {}", d.path, d.before, d.after));

    let main_id = orig_pkg.main_part_id();
    let main_part_canonical_equal = match (orig_pkg.part(main_id), rt_pkg.part(rt_pkg.main_part_id()))
    {
        (Some(a), Some(b)) => Some(canonical_ooxml_hash(a) == canonical_ooxml_hash(b)),
        _ => None,
    };

    OoxmlStructuralReport {
        invariants_ok,
        invariant_error,
        semantic_diff_count: diffs.len(),
        first_semantic_diff,
        main_part_canonical_equal,
    }
}
