//! Shared serializable data model for the Microsoft Word vs. Rocx comparative benchmark.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// Target input format included in the comparative benchmark.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum BenchFormat {
    Doc,
    Docx,
    Pdf,
}

impl BenchFormat {
    pub const ALL: [Self; 3] = [Self::Doc, Self::Docx, Self::Pdf];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Doc => "doc",
            Self::Docx => "docx",
            Self::Pdf => "pdf",
        }
    }

    pub fn from_extension(ext: &str) -> Option<Self> {
        match ext.trim_start_matches('.').to_ascii_lowercase().as_str() {
            "doc" => Some(Self::Doc),
            "docx" => Some(Self::Docx),
            "pdf" => Some(Self::Pdf),
            _ => None,
        }
    }
}

/// File-size stratification bucket.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SizeBucket {
    XsLt100k,
    Sm100k1m,
    Md1m10m,
    LgGe10m,
}

impl SizeBucket {
    pub const ALL: [Self; 4] = [
        Self::XsLt100k,
        Self::Sm100k1m,
        Self::Md1m10m,
        Self::LgGe10m,
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::XsLt100k => "xs_lt_100k",
            Self::Sm100k1m => "sm_100k_1m",
            Self::Md1m10m => "md_1m_10m",
            Self::LgGe10m => "lg_ge_10m",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::XsLt100k => "< 100 KB",
            Self::Sm100k1m => "100 KB - 1 MB",
            Self::Md1m10m => "1 MB - 10 MB",
            Self::LgGe10m => ">= 10 MB",
        }
    }

    pub const fn from_bytes(bytes: u64) -> Self {
        if bytes < 100 * 1024 {
            Self::XsLt100k
        } else if bytes < 1024 * 1024 {
            Self::Sm100k1m
        } else if bytes < 10 * 1024 * 1024 {
            Self::Md1m10m
        } else {
            Self::LgGe10m
        }
    }
}

/// Benchmarked engine identifier.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum BenchEngine {
    Word,
    Rocx,
}

impl BenchEngine {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Word => "word",
            Self::Rocx => "rocx",
        }
    }
}

/// Normalized per-file outcome classification.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OutcomeCode {
    Ok,
    Encrypted,
    UnsupportedOrCorrupt,
    LimitExceeded,
    ModalBlocked,
    Timeout,
    CrashOrError,
}

impl OutcomeCode {
    pub fn from_word_outcome(raw: &str) -> Self {
        match raw {
            "ok" => Self::Ok,
            "encrypted" => Self::Encrypted,
            "unsupported_or_corrupt" => Self::UnsupportedOrCorrupt,
            "modal_blocked" => Self::ModalBlocked,
            _ => Self::CrashOrError,
        }
    }
}

/// Benchmark stage name.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BenchStage {
    Open,
    SaveDocx,
    ExportPdf,
}

impl BenchStage {
    pub const ALL: [Self; 3] = [Self::Open, Self::SaveDocx, Self::ExportPdf];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::SaveDocx => "save_docx",
            Self::ExportPdf => "export_pdf",
        }
    }
}

/// One frozen document entry inside `manifest.jsonl`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ManifestEntry {
    pub file_id: String,
    pub format: BenchFormat,
    pub size_bytes: u64,
    pub size_bucket: SizeBucket,
    pub sha256: String,
    pub collection: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub region: Option<String>,
    pub rel_path: String,
}

/// Frozen manifest metadata persisted beside `manifest.jsonl`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ManifestMeta {
    pub created_utc: String,
    pub seed: String,
    pub per_format_quota: usize,
    pub total_files: usize,
    pub manifest_sha256: String,
    pub by_format: BTreeMap<String, usize>,
    pub by_collection: BTreeMap<String, usize>,
    pub by_format_and_bucket: BTreeMap<String, BTreeMap<String, usize>>,
}

/// One completed `(file_id, engine)` benchmark result line in `results.jsonl`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BenchResultRecord {
    pub file_id: String,
    pub format: BenchFormat,
    pub size_bytes: u64,
    pub size_bucket: SizeBucket,
    pub engine: BenchEngine,
    pub block_index: usize,
    pub outcome: OutcomeCode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub open_ms: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub paginate_ms: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub save_docx_ms: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub export_pdf_ms: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub close_ms: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recycle_ms: Option<f64>,
    #[serde(default)]
    pub recycled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_docx_bytes: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_pdf_bytes: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_pages: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub word_page_count: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub working_set_bytes: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub peak_working_set_bytes: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub engine_version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dialog_title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error_detail: Option<String>,
}

/// Summary distribution statistics for a latency series in milliseconds.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LatencyStats {
    pub count: usize,
    pub min_ms: f64,
    pub p10_ms: f64,
    pub p25_ms: f64,
    pub p50_ms: f64,
    pub p75_ms: f64,
    pub p90_ms: f64,
    pub p95_ms: f64,
    pub p99_ms: f64,
    pub max_ms: f64,
    pub mean_ms: f64,
    pub trimmed_mean_5pct_ms: f64,
    pub total_ms: f64,
}

/// One logarithmic latency histogram bucket.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HistogramBin {
    pub label: String,
    pub min_ms: f64,
    pub max_ms: f64,
    pub rocx_count: usize,
    pub word_count: usize,
}

/// Paired comparison metrics for one `(format, stage)` slice.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PairedStageSummary {
    pub format: String,
    pub stage: String,
    pub paired_count: usize,
    pub total_input_bytes: u64,
    pub word_only_ok: usize,
    pub rocx_only_ok: usize,
    pub rocx: LatencyStats,
    pub word: LatencyStats,
    pub median_speedup: f64,
    pub geometric_mean_speedup: f64,
    pub p50_ratio_speedup: f64,
    pub p95_ratio_speedup: f64,
    pub rocx_faster_pct: f64,
    pub rocx_files_per_sec: f64,
    pub word_files_per_sec: f64,
    pub rocx_mb_per_sec: f64,
    pub word_mb_per_sec: f64,
    pub histogram: Vec<HistogramBin>,
}

/// Size-bucket breakdown for one `(format, stage, size_bucket)` slice.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SizeBucketSummary {
    pub format: String,
    pub stage: String,
    pub bucket: String,
    pub label: String,
    pub paired_count: usize,
    pub rocx_p50_ms: f64,
    pub word_p50_ms: f64,
    pub rocx_p95_ms: f64,
    pub word_p95_ms: f64,
    pub median_speedup: f64,
    pub rocx_faster_pct: f64,
}

/// Outcome count breakdown for one engine and format scope.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OutcomeSummary {
    pub total: usize,
    pub ok: usize,
    pub encrypted: usize,
    pub unsupported_or_corrupt: usize,
    pub limit_exceeded: usize,
    pub modal_blocked: usize,
    pub timeout: usize,
    pub crash_or_error: usize,
}

/// PDF output page-count agreement summary across paired PDF exports.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PageAgreementSummary {
    pub compared: usize,
    pub exact_match: usize,
    pub within_one_page: usize,
    pub exact_match_pct: f64,
    pub within_one_page_pct: f64,
    pub by_format: BTreeMap<String, PageAgreementBucket>,
}

/// Per-format PDF page-count agreement figures.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PageAgreementBucket {
    pub compared: usize,
    pub exact_match: usize,
    pub within_one_page: usize,
    pub exact_match_pct: f64,
}

/// Working-set memory summary for one engine (in MiB).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MemorySummary {
    pub samples: usize,
    pub p50_mb: f64,
    pub p95_mb: f64,
    pub max_mb: f64,
}

/// Installed disk footprint item.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FootprintEntry {
    pub label: String,
    pub size_mb: f64,
}

/// Secondary multi-core batch throughput measurement for Rocx.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ParallelBatchSummary {
    pub workers: usize,
    pub total_files: usize,
    pub succeeded: usize,
    pub wall_seconds: f64,
    pub files_per_sec: f64,
    pub mb_per_sec: f64,
}

/// Lazy-pagination calibration note measured on the dry-run sample.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CalibrationNote {
    pub sample_files: usize,
    pub word_open_p50_ms: f64,
    pub word_open_plus_paginate_p50_ms: f64,
    pub rocx_open_p50_ms: f64,
    pub rocx_open_plus_layout_p50_ms: f64,
}

/// Benchmark host environment metadata.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EnvironmentMeta {
    pub captured_utc: String,
    pub os: String,
    pub cpu: String,
    pub logical_cores: usize,
    pub ram_gb: f64,
    pub rocx_version: String,
    pub word_version: String,
    pub manifest_sha256: String,
    pub block_size: usize,
    pub total_manifest_files: usize,
    pub paired_all_ok_files: usize,
}

/// Full local + site-exportable aggregate benchmark payload.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BenchmarkReport {
    pub schema_version: u32,
    pub environment: EnvironmentMeta,
    pub paired_stages: Vec<PairedStageSummary>,
    pub size_buckets: Vec<SizeBucketSummary>,
    pub outcomes: BTreeMap<String, BTreeMap<String, OutcomeSummary>>,
    pub page_agreement: PageAgreementSummary,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub word_peak_memory: Option<MemorySummary>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rocx_peak_memory: Option<MemorySummary>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub footprint: Vec<FootprintEntry>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parallel_batch: Option<ParallelBatchSummary>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub calibration: Option<CalibrationNote>,
}
