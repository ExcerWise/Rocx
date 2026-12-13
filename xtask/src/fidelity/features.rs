use std::collections::{BTreeMap, BTreeSet};
use std::fs::File;
use std::io::{Read, Seek};
use std::path::Path;

use serde::{Deserialize, Serialize};
use zip::ZipArchive;

use super::baseline::{CaseResult, CaseVerdict};

const MAX_SCANNED_ZIP_ENTRIES: usize = 256;
const MAX_PART_BYTES: u64 = 2 * 1024 * 1024;

const XML_FEATURE_MARKERS: &[(&str, &str)] = &[
    ("c:chart", "chart"),
    ("<w:framePr", "framePr"),
    ("<w:tblpPr", "floatingTable"),
    ("<w:pgBorders", "pageBorders"),
    ("<w:background", "pageBackground"),
    ("wpg:wgp", "groupShape"),
    ("<w:object", "oleObject"),
    ("<w:gutterAtTop", "gutterAtTop"),
    ("<w:sdt", "sdt"),
    ("<w:bidi", "bidi"),
    ("<w:rtl", "bidi"),
    ("m:oMath", "oMath"),
    ("wps:txbx", "textbox"),
    ("v:textbox", "textbox"),
];

/// Aggregated fidelity pass/fail statistics grouped by OOXML feature tag.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FeatureClusterSummary {
    pub feature: String,
    pub total: usize,
    pub passed: usize,
    pub failed: usize,
    pub regressed: usize,
    pub skipped: usize,
    pub pass_rate_pct: f64,
    pub mean_min_ssim: f64,
}

/// Scans a `.docx` archive on disk and returns sorted OOXML feature tags.
///
/// Unreadable, non-ZIP, or non-DOCX files return an empty list without failing the case.
pub fn detect_docx_features(path: &Path) -> Vec<String> {
    let is_ooxml = path
        .extension()
        .and_then(|s| s.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("docx") || ext.eq_ignore_ascii_case("dotx"));
    if !is_ooxml {
        return Vec::new();
    }
    let Ok(file) = File::open(path) else {
        return Vec::new();
    };
    detect_docx_features_from_reader(file)
}

/// Scans an in-memory `.docx` buffer and returns sorted OOXML feature tags.
#[cfg(test)]
pub fn detect_docx_features_from_bytes(bytes: &[u8]) -> Vec<String> {
    detect_docx_features_from_reader(std::io::Cursor::new(bytes))
}

fn detect_docx_features_from_reader<R: Read + Seek>(reader: R) -> Vec<String> {
    let Ok(mut archive) = ZipArchive::new(reader) else {
        return Vec::new();
    };

    let mut tags: BTreeSet<&'static str> = BTreeSet::new();
    let entry_count = archive.len().min(MAX_SCANNED_ZIP_ENTRIES);

    for idx in 0..entry_count {
        let Ok(entry) = archive.by_index(idx) else {
            continue;
        };
        if entry.is_dir() {
            continue;
        }
        let Ok(raw_name) = entry.name() else {
            continue;
        };
        let lower = raw_name.to_ascii_lowercase();
        record_entry_name_features(&lower, &mut tags);

        if lower.starts_with("word/") && lower.ends_with(".xml") {
            let mut buf = Vec::new();
            let mut limited = entry.take(MAX_PART_BYTES);
            if limited.read_to_end(&mut buf).is_ok() {
                let xml = String::from_utf8_lossy(&buf);
                scan_xml_features(&xml, &mut tags);
            }
        }
    }

    tags.into_iter().map(str::to_owned).collect()
}

fn record_entry_name_features(lower_name: &str, tags: &mut BTreeSet<&'static str>) {
    if lower_name.starts_with("word/charts/") {
        tags.insert("chart");
    }
    if lower_name == "word/comments.xml" {
        tags.insert("comments");
    }
    if lower_name == "word/footnotes.xml" || lower_name == "word/endnotes.xml" {
        tags.insert("footnotesEndnotes");
    }
    if lower_name.ends_with(".wmf") || lower_name.ends_with(".emf") {
        tags.insert("wmfEmf");
    }
}

fn scan_xml_features(xml: &str, tags: &mut BTreeSet<&'static str>) {
    for &(needle, tag) in XML_FEATURE_MARKERS {
        if xml.contains(needle) {
            tags.insert(tag);
        }
    }
    if has_non_solid_shading(xml) {
        tags.insert("shadingPattern");
    }
}

fn has_non_solid_shading(xml: &str) -> bool {
    let mut rest = xml;
    while let Some(pos) = rest.find("<w:shd") {
        let after = &rest[pos + "<w:shd".len()..];
        let tag_end = after.find('>').unwrap_or(after.len());
        let tag_attrs = &after[..tag_end];
        if let Some(val) = extract_attr_value(tag_attrs, "w:val")
            && !matches!(val, "clear" | "nil" | "solid")
        {
            return true;
        }
        rest = &after[tag_end..];
    }
    false
}

fn extract_attr_value<'a>(attrs: &'a str, name: &str) -> Option<&'a str> {
    for quote in ['"', '\''] {
        let pat = format!("{name}={quote}");
        if let Some(start) = attrs.find(&pat) {
            let val_start = &attrs[start + pat.len()..];
            if let Some(end) = val_start.find(quote) {
                return Some(&val_start[..end]);
            }
        }
    }
    None
}

#[derive(Default)]
struct ClusterAccum {
    total: usize,
    passed: usize,
    failed: usize,
    regressed: usize,
    skipped: usize,
    ssim_sum: f64,
    ssim_count: usize,
}

/// Groups case outcomes by detected OOXML feature tag, ranked by failures descending.
pub fn aggregate_feature_clusters(cases: &[CaseResult]) -> Vec<FeatureClusterSummary> {
    let mut buckets: BTreeMap<&str, ClusterAccum> = BTreeMap::new();

    for case in cases {
        for feature in &case.features {
            let acc = buckets.entry(feature.as_str()).or_default();
            acc.total += 1;
            match case.verdict {
                CaseVerdict::Pass => acc.passed += 1,
                CaseVerdict::Fail => acc.failed += 1,
                CaseVerdict::Regressed => acc.regressed += 1,
                CaseVerdict::Skipped => acc.skipped += 1,
            }
            if let Some(vis) = &case.visual {
                acc.ssim_sum += vis.min_ssim;
                acc.ssim_count += 1;
            }
        }
    }

    let mut out: Vec<FeatureClusterSummary> = buckets
        .into_iter()
        .map(|(feature, acc)| {
            let evaluated = acc.total.saturating_sub(acc.skipped);
            let pass_rate_pct = if evaluated == 0 {
                0.0
            } else {
                (acc.passed as f64) * 100.0 / (evaluated as f64)
            };
            let mean_min_ssim = if acc.ssim_count == 0 {
                0.0
            } else {
                acc.ssim_sum / (acc.ssim_count as f64)
            };
            FeatureClusterSummary {
                feature: feature.to_owned(),
                total: acc.total,
                passed: acc.passed,
                failed: acc.failed,
                regressed: acc.regressed,
                skipped: acc.skipped,
                pass_rate_pct,
                mean_min_ssim,
            }
        })
        .collect();

    out.sort_by(|a, b| {
        (b.failed + b.regressed)
            .cmp(&(a.failed + a.regressed))
            .then_with(|| b.total.cmp(&a.total))
            .then_with(|| a.feature.cmp(&b.feature))
    });
    out
}
