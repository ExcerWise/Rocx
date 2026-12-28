//! CLI argument parsing and option defaults for `rocx-pdf-fidelity`.

use std::path::PathBuf;

use rocx_fidelity_core::engines::EngineKind;

use crate::discovery::SizeBucket;

/// Individual PDF fidelity test mode executed by the standalone harness.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum PdfTestMode {
    VisualParity,
    FirstImportText,
    TextRoundtrip,
    DocxSchema,
    DocxInterop,
    TraitsTelemetry,
    SandboxStress,
}

impl PdfTestMode {
    /// All seven PDF fidelity modes in deterministic order.
    pub const ALL: [Self; 7] = [
        Self::SandboxStress,
        Self::TraitsTelemetry,
        Self::FirstImportText,
        Self::VisualParity,
        Self::TextRoundtrip,
        Self::DocxSchema,
        Self::DocxInterop,
    ];

    /// All modes that require zero external Office engines (safe to run alongside DOCX Word runs).
    pub const FAST: [Self; 6] = [
        Self::SandboxStress,
        Self::TraitsTelemetry,
        Self::FirstImportText,
        Self::VisualParity,
        Self::TextRoundtrip,
        Self::DocxSchema,
    ];

    /// Stable lowercase identifier used in reports, baselines, and CLI flags.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::VisualParity => "visual-parity",
            Self::FirstImportText => "first-import-text",
            Self::TextRoundtrip => "text-roundtrip",
            Self::DocxSchema => "docx-schema",
            Self::DocxInterop => "docx-interop",
            Self::TraitsTelemetry => "traits-telemetry",
            Self::SandboxStress => "sandbox-stress",
        }
    }

    /// Parses one mode token from `--modes`.
    pub fn parse(raw: &str) -> Result<Self, String> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "visual-parity" | "visual" => Ok(Self::VisualParity),
            "first-import-text" | "first-import" => Ok(Self::FirstImportText),
            "text-roundtrip" | "roundtrip" => Ok(Self::TextRoundtrip),
            "docx-schema" | "schema" => Ok(Self::DocxSchema),
            "docx-interop" | "interop" => Ok(Self::DocxInterop),
            "traits-telemetry" | "traits" | "telemetry" => Ok(Self::TraitsTelemetry),
            "sandbox-stress" | "sandbox" | "stress" => Ok(Self::SandboxStress),
            other => Err(format!(
                "unknown pdf fidelity mode `{other}`; expected one of: \
                 visual-parity, first-import-text, text-roundtrip, docx-schema, \
                 docx-interop, traits-telemetry, sandbox-stress, fast, all"
            )),
        }
    }
}

/// Complete configuration for a `rocx-pdf-fidelity` run.
#[derive(Debug, Clone, PartialEq)]
pub struct PdfFidelityOptions {
    pub inputs: Vec<PathBuf>,
    pub manifest: Option<PathBuf>,
    pub corpus_root: Option<PathBuf>,
    pub dedupe: bool,
    pub sample: Option<usize>,
    pub seed: String,
    pub countries: Option<Vec<String>>,
    pub size_buckets: Option<Vec<SizeBucket>>,
    pub filter: Option<String>,
    pub offset: usize,
    pub limit: Option<usize>,
    pub modes: Vec<PdfTestMode>,
    pub engines: Vec<EngineKind>,
    pub auto_engines: bool,
    pub output_dir: PathBuf,
    pub baseline_path: PathBuf,
    pub baseline_explicit: bool,
    pub update_baseline: bool,
    pub strict_floors: bool,
    pub workers: usize,
    pub worker_exe: Option<PathBuf>,
    pub in_process: bool,
    pub bundled_fonts_only: bool,
    pub schema_check: bool,
    pub clean_work: bool,
    pub resume: bool,
    pub max_diff_images: Option<usize>,
    pub save_all_diffs: bool,
    pub dpi: u32,
    pub timeout_secs: u64,
    pub ssim_floor: f64,
    pub ssim_tolerance: f64,
    pub worst_tile_ssim_floor: f64,
    pub max_pixel_diff_pct: f64,
    pub text_floor: f64,
    pub first_import_text_floor: f64,
    pub max_x_shift_pt: f64,
    pub ignore_page_size_mismatch: bool,
    pub help: bool,
}

impl Default for PdfFidelityOptions {
    fn default() -> Self {
        let cores = std::thread::available_parallelism()
            .map(std::num::NonZeroUsize::get)
            .unwrap_or(2);
        Self {
            inputs: Vec::new(),
            manifest: None,
            corpus_root: None,
            dedupe: true,
            sample: None,
            seed: "rocx-pdf-fidelity-v1".to_owned(),
            countries: None,
            size_buckets: None,
            filter: None,
            offset: 0,
            limit: None,
            modes: PdfTestMode::FAST.to_vec(),
            // Exclude Word COM by default so parallel runs with `xtask fidelity --engines word` never collide.
            engines: vec![EngineKind::LibreOffice, EngineKind::EuroOffice],
            auto_engines: true,
            output_dir: PathBuf::from("target/pdf-fidelity-report"),
            baseline_path: PathBuf::from("fixtures/fidelity/pdf-baseline.json"),
            baseline_explicit: false,
            update_baseline: false,
            strict_floors: false,
            workers: (cores / 2).clamp(1, 8),
            worker_exe: None,
            in_process: false,
            bundled_fonts_only: false,
            schema_check: true,
            clean_work: false,
            resume: false,
            max_diff_images: None,
            save_all_diffs: false,
            dpi: 150,
            timeout_secs: 60,
            ssim_floor: 0.90,
            ssim_tolerance: 0.005,
            worst_tile_ssim_floor: 0.60,
            max_pixel_diff_pct: 25.0,
            text_floor: 0.95,
            first_import_text_floor: 0.92,
            max_x_shift_pt: 8.0,
            ignore_page_size_mismatch: false,
            help: false,
        }
    }
}

/// Usage help text for `rocx-pdf-fidelity`.
pub const PDF_FIDELITY_HELP: &str = "\
rocx-pdf-fidelity - Standalone PDF fidelity, trait audit, DOCX interop & sandbox stress harness

USAGE:
  rocx-pdf-fidelity [OPTIONS]

INPUT & SAMPLING:
  --input <path>                   PDF file or directory to scan recursively (repeatable)
  --manifest <path>                Streaming JSONL manifest (e.g. E:\\rocx-data\\manifest.jsonl)
  --corpus-root <dir>              Root dir resolving manifest local_path (default: manifest parent)
  --dedupe / --no-dedupe           Deduplicate manifest entries by sha256 (default: --dedupe)
  --sample <n>                     Deterministic stratified sample across (country, size_bucket)
  --seed <str>                     Seed for stratified sampling (default: rocx-pdf-fidelity-v1)
  --countries <csv>                Filter manifest entries by country_code (e.g. AD,AE,BR,BG)
  --size-buckets <csv>             Filter by size bucket: xs,sm,md,lg
  --filter <substr>                Keep PDFs whose id/relative path contains <substr>
  --offset <n>                     Skip first <n> discovered PDFs before --limit
  --limit <n>                      Run at most <n> discovered PDFs

MODES & ENGINES:
  --modes <csv|fast|all>           Modes: visual-parity,first-import-text,text-roundtrip,
                                   docx-schema,docx-interop,traits-telemetry,sandbox-stress
                                   (default: fast = all modes except docx-interop)
  --engines <csv|auto|none>        Engines for docx-interop: libreoffice,eurooffice,word
                                   (default: libreoffice,eurooffice; excludes Word COM for
                                   safe parallel runs alongside xtask fidelity --engines word)

EXECUTION & REPORTS:
  --output <dir>                   Report directory (default: target/pdf-fidelity-report)
  --baseline <path>                Ratchet baseline JSON (default: fixtures/fidelity/pdf-baseline.json)
  --update-baseline                Write/update baseline JSON from this run
  --strict-floors                  Enforce absolute thresholds even when baseline exists
  --workers <n>                    Worker threads (default: half cores, clamped 1..=8)
  --worker-exe <path>              Explicit rocx-sandbox-worker binary path
  --in-process                     Import PDFs in-process instead of OS-sandboxed worker
  --bundled-fonts-only             Use bundled fonts only (deterministic font resolution)
  --no-schema-check                Skip OoxmlValidator in docx-schema mode
  --clean-work                     Remove per-fixture work dir after completing each fixture
  --resume                         Resume from <output>/results.jsonl skipping completed keys
  --max-diff-images <n>            Cap total 3-panel diff PNGs written in this run
  --save-all-diffs                 Write diff PNGs even for passing cases
  --dpi <72..=300>                 PDF rasterization DPI (default: 150)
  --timeout-secs <n>               Per-stage timeout in seconds (default: 60)

THRESHOLDS:
  --ssim-floor <f>                 Minimum SSIM for fresh pass (default: 0.90)
  --ssim-tolerance <f>             Allowed SSIM drop below baseline (default: 0.005)
  --worst-tile-ssim-floor <f>      Minimum non-uniform 64x64 tile SSIM (default: 0.60)
  --max-pixel-diff-pct <f>         Maximum changed-pixel % (default: 25.0)
  --text-floor <f>                 Minimum page text Dice similarity (default: 0.95)
  --first-import-text-floor <f>    Minimum original-vs-import Dice similarity (default: 0.92)
  --max-x-shift-pt <f>             Maximum horizontal line drift in pt (default: 8.0)
  --ignore-page-size-mismatch      Do not fail on +/-2 pt page dimension mismatches
  --help | -h                      Show this help text";

/// Parses CLI arguments into [`PdfFidelityOptions`].
pub fn parse_pdf_fidelity_args<'a>(
    args: impl IntoIterator<Item = &'a str>,
) -> Result<PdfFidelityOptions, String> {
    let mut opts = PdfFidelityOptions::default();
    let mut iter = args.into_iter();
    while let Some(arg) = iter.next() {
        if !apply_input_or_mode_flag(arg, &mut iter, &mut opts)?
            && !apply_exec_or_threshold_flag(arg, &mut iter, &mut opts)?
        {
            return Err(format!("unknown pdf fidelity argument `{arg}`"));
        }
    }
    Ok(opts)
}

fn apply_input_or_mode_flag<'a>(
    arg: &str,
    iter: &mut impl Iterator<Item = &'a str>,
    opts: &mut PdfFidelityOptions,
) -> Result<bool, String> {
    match arg {
        "--help" | "-h" => opts.help = true,
        "--input" => opts.inputs.push(PathBuf::from(next_val(iter, arg)?)),
        "--manifest" => opts.manifest = Some(PathBuf::from(next_val(iter, arg)?)),
        "--corpus-root" => opts.corpus_root = Some(PathBuf::from(next_val(iter, arg)?)),
        "--dedupe" => opts.dedupe = true,
        "--no-dedupe" => opts.dedupe = false,
        "--sample" => opts.sample = Some(parse_positive_usize(next_val(iter, arg)?, arg)?),
        "--seed" => opts.seed = next_val(iter, arg)?.to_owned(),
        "--countries" => opts.countries = Some(parse_countries(next_val(iter, arg)?)?),
        "--size-buckets" => opts.size_buckets = Some(parse_size_buckets(next_val(iter, arg)?)?),
        "--filter" => opts.filter = Some(next_val(iter, arg)?.to_owned()),
        "--offset" => opts.offset = parse_usize(next_val(iter, arg)?, arg)?,
        "--limit" => opts.limit = Some(parse_positive_usize(next_val(iter, arg)?, arg)?),
        "--modes" => opts.modes = parse_modes(next_val(iter, arg)?)?,
        "--engines" => parse_engines(next_val(iter, arg)?, opts)?,
        _ => return Ok(false),
    }
    Ok(true)
}

fn apply_exec_or_threshold_flag<'a>(
    arg: &str,
    iter: &mut impl Iterator<Item = &'a str>,
    opts: &mut PdfFidelityOptions,
) -> Result<bool, String> {
    match arg {
        "--output" => opts.output_dir = PathBuf::from(next_val(iter, arg)?),
        "--baseline" => {
            opts.baseline_path = PathBuf::from(next_val(iter, arg)?);
            opts.baseline_explicit = true;
        }
        "--update-baseline" => opts.update_baseline = true,
        "--strict-floors" => opts.strict_floors = true,
        "--workers" => opts.workers = parse_positive_usize(next_val(iter, arg)?, arg)?,
        "--worker-exe" => opts.worker_exe = Some(PathBuf::from(next_val(iter, arg)?)),
        "--in-process" => opts.in_process = true,
        "--bundled-fonts-only" => opts.bundled_fonts_only = true,
        "--no-schema-check" => opts.schema_check = false,
        "--clean-work" => opts.clean_work = true,
        "--resume" => opts.resume = true,
        "--max-diff-images" => {
            opts.max_diff_images = Some(parse_usize(next_val(iter, arg)?, arg)?);
        }
        "--save-all-diffs" => opts.save_all_diffs = true,
        "--dpi" => {
            let dpi: u32 = next_val(iter, arg)?
                .parse()
                .map_err(|_| format!("invalid `{arg}` value"))?;
            if !(72..=300).contains(&dpi) {
                return Err(format!("--dpi {dpi} must be within 72..=300"));
            }
            opts.dpi = dpi;
        }
        "--timeout-secs" => {
            opts.timeout_secs = parse_positive_usize(next_val(iter, arg)?, arg)? as u64;
        }
        "--ssim-floor" => opts.ssim_floor = parse_ranged(next_val(iter, arg)?, arg, 0.0, 1.0)?,
        "--ssim-tolerance" => {
            opts.ssim_tolerance = parse_ranged(next_val(iter, arg)?, arg, 0.0, 1.0)?;
        }
        "--worst-tile-ssim-floor" => {
            opts.worst_tile_ssim_floor = parse_ranged(next_val(iter, arg)?, arg, 0.0, 1.0)?;
        }
        "--max-pixel-diff-pct" => {
            opts.max_pixel_diff_pct = parse_ranged(next_val(iter, arg)?, arg, 0.0, 100.0)?;
        }
        "--text-floor" => opts.text_floor = parse_ranged(next_val(iter, arg)?, arg, 0.0, 1.0)?,
        "--first-import-text-floor" => {
            opts.first_import_text_floor = parse_ranged(next_val(iter, arg)?, arg, 0.0, 1.0)?;
        }
        "--max-x-shift-pt" => {
            let val = parse_ranged(next_val(iter, arg)?, arg, 0.0, f64::MAX)?;
            opts.max_x_shift_pt = val;
        }
        "--ignore-page-size-mismatch" => opts.ignore_page_size_mismatch = true,
        _ => return Ok(false),
    }
    Ok(true)
}

fn next_val<'a>(iter: &mut impl Iterator<Item = &'a str>, flag: &str) -> Result<&'a str, String> {
    iter.next()
        .ok_or_else(|| format!("missing value for `{flag}`"))
}

fn parse_usize(raw: &str, flag: &str) -> Result<usize, String> {
    raw.parse::<usize>()
        .map_err(|_| format!("invalid {flag} value `{raw}`"))
}

fn parse_positive_usize(raw: &str, flag: &str) -> Result<usize, String> {
    let val = parse_usize(raw, flag)?;
    if val == 0 {
        return Err(format!("{flag} must be at least 1"));
    }
    Ok(val)
}

fn parse_ranged(raw: &str, flag: &str, min: f64, max: f64) -> Result<f64, String> {
    let val = raw
        .parse::<f64>()
        .map_err(|_| format!("invalid {flag} value `{raw}`"))?;
    if !val.is_finite() || !(min..=max).contains(&val) {
        return Err(format!("{flag} `{raw}` must be within {min}..={max}"));
    }
    Ok(val)
}

fn parse_modes(raw: &str) -> Result<Vec<PdfTestMode>, String> {
    let mut out = Vec::new();
    for token in raw.split(',') {
        let trimmed = token.trim().to_ascii_lowercase();
        if trimmed.is_empty() {
            continue;
        }
        match trimmed.as_str() {
            "all" => {
                for m in PdfTestMode::ALL {
                    if !out.contains(&m) {
                        out.push(m);
                    }
                }
            }
            "fast" => {
                for m in PdfTestMode::FAST {
                    if !out.contains(&m) {
                        out.push(m);
                    }
                }
            }
            other => {
                let mode = PdfTestMode::parse(other)?;
                if !out.contains(&mode) {
                    out.push(mode);
                }
            }
        }
    }
    if out.is_empty() {
        return Err("--modes cannot be empty".to_owned());
    }
    Ok(out)
}

fn parse_engines(raw: &str, opts: &mut PdfFidelityOptions) -> Result<(), String> {
    let lower = raw.trim().to_ascii_lowercase();
    if lower == "none" {
        opts.engines.clear();
        opts.auto_engines = false;
        return Ok(());
    }
    if lower == "auto" {
        opts.engines = vec![
            EngineKind::Word,
            EngineKind::LibreOffice,
            EngineKind::EuroOffice,
        ];
        opts.auto_engines = true;
        return Ok(());
    }
    let mut out = Vec::new();
    for token in raw.split(',') {
        if token.trim().is_empty() {
            continue;
        }
        let kind = EngineKind::parse(token)?;
        if !out.contains(&kind) {
            out.push(kind);
        }
    }
    if out.is_empty() {
        return Err("--engines cannot be empty".to_owned());
    }
    opts.engines = out;
    opts.auto_engines = false;
    Ok(())
}

fn parse_countries(raw: &str) -> Result<Vec<String>, String> {
    let mut out = Vec::new();
    for part in raw.split(',') {
        let code = part.trim().to_ascii_uppercase();
        if !code.is_empty() && !out.contains(&code) {
            out.push(code);
        }
    }
    if out.is_empty() {
        return Err("--countries cannot be empty".to_owned());
    }
    Ok(out)
}

fn parse_size_buckets(raw: &str) -> Result<Vec<SizeBucket>, String> {
    let mut out = Vec::new();
    for part in raw.split(',') {
        let token = part.trim();
        if token.is_empty() {
            continue;
        }
        let bucket = SizeBucket::parse(token)?;
        if !out.contains(&bucket) {
            out.push(bucket);
        }
    }
    if out.is_empty() {
        return Err("--size-buckets cannot be empty".to_owned());
    }
    Ok(out)
}

#[cfg(test)]
mod tests;
