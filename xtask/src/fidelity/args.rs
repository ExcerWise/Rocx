use std::collections::BTreeSet;
use std::fs;
use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};

/// Default manifest path for `--suite smoke`.
pub const SMOKE_SUITE_MANIFEST: &str = "fixtures/fidelity/smoke-suite.json";
/// Default parity baseline path used with `--suite smoke --modes parity`.
pub const PARITY_BASELINE_PATH: &str = "fixtures/fidelity/parity-baseline.json";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SuiteManifest {
    pub version: u32,
    pub fixtures: Vec<String>,
}

/// External reference engine supported by the fidelity harness.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum EngineKind {
    Word,
    LibreOffice,
    EuroOffice,
}

impl EngineKind {
    /// Stable lowercase identifier used in reports and baseline keys.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Word => "word",
            Self::LibreOffice => "libreoffice",
            Self::EuroOffice => "eurooffice",
        }
    }

    /// Parses an engine name from CLI flags.
    pub fn parse(raw: &str) -> Result<Self, String> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "word" | "msword" => Ok(Self::Word),
            "libreoffice" | "lo" | "soffice" => Ok(Self::LibreOffice),
            "eurooffice" | "euro-office" | "eo" | "x2t" => Ok(Self::EuroOffice),
            other => Err(format!(
                "unknown engine `{other}`; expected one of: word, libreoffice, eurooffice"
            )),
        }
    }
}

/// Roundtrip / comparison mode executed for each fixture and engine.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum TestMode {
    Noop,
    Dirty,
    Parity,
}

impl TestMode {
    /// Stable lowercase identifier used in reports and baseline keys.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Noop => "noop",
            Self::Dirty => "dirty",
            Self::Parity => "parity",
        }
    }

    /// Parses a test mode from CLI flags.
    pub fn parse(raw: &str) -> Result<Self, String> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "noop" => Ok(Self::Noop),
            "dirty" => Ok(Self::Dirty),
            "parity" => Ok(Self::Parity),
            other => Err(format!(
                "unknown mode `{other}`; expected one of: noop, dirty, parity"
            )),
        }
    }
}

/// Fixture suite preset for `--suite`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FixtureSuite {
    Core,
    Smoke,
    All,
}

impl FixtureSuite {
    /// Parses a suite preset name from CLI flags.
    pub fn parse(raw: &str) -> Result<Self, String> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "core" => Ok(Self::Core),
            "smoke" => Ok(Self::Smoke),
            "all" => Ok(Self::All),
            other => Err(format!(
                "unknown suite `{other}`; expected one of: core, smoke, all"
            )),
        }
    }
}

/// Parsed options for `cargo xtask fidelity`.
#[derive(Debug, Clone, PartialEq)]
pub struct FidelityOptions {
    pub inputs: Vec<PathBuf>,
    pub inputs_explicit: bool,
    pub suite: Option<FixtureSuite>,
    pub output_dir: PathBuf,
    pub engines: Vec<EngineKind>,
    pub auto_engines: bool,
    pub modes: Vec<TestMode>,
    pub dpi: u32,
    pub baseline_path: PathBuf,
    pub baseline_explicit: bool,
    pub update_baseline: bool,
    pub filter: Option<String>,
    pub extensions: Option<Vec<String>>,
    pub offset: usize,
    pub limit: Option<usize>,
    pub clean_work: bool,
    pub resume: bool,
    pub max_diff_images: Option<usize>,
    pub rocx_cli: Option<PathBuf>,
    pub schema_check: bool,
    pub save_all_diffs: bool,
    pub timeout_secs: u64,
    pub ssim_tolerance: f64,
    pub ssim_floor: f64,
    pub text_floor: f64,
    pub worst_tile_ssim_floor: f64,
    pub max_pixel_diff_pct: f64,
    pub max_x_shift_pt: f64,
    pub ignore_page_size_mismatch: bool,
    pub strict_floors: bool,
    pub help: bool,
}

impl Default for FidelityOptions {
    fn default() -> Self {
        Self {
            inputs: vec![PathBuf::from("fixtures/fidelity"), PathBuf::from("testdata")],
            inputs_explicit: false,
            suite: None,
            output_dir: PathBuf::from("target/fidelity-report"),
            engines: vec![
                EngineKind::Word,
                EngineKind::LibreOffice,
                EngineKind::EuroOffice,
            ],
            auto_engines: true,
            modes: vec![TestMode::Noop, TestMode::Dirty],
            dpi: 150,
            baseline_path: PathBuf::from("fixtures/fidelity/baseline.json"),
            baseline_explicit: false,
            update_baseline: false,
            filter: None,
            extensions: None,
            offset: 0,
            limit: None,
            clean_work: false,
            resume: false,
            max_diff_images: None,
            rocx_cli: None,
            schema_check: true,
            save_all_diffs: false,
            timeout_secs: 60,
            ssim_tolerance: 0.005,
            ssim_floor: 0.98,
            text_floor: 0.95,
            worst_tile_ssim_floor: 0.70,
            max_pixel_diff_pct: 15.0,
            max_x_shift_pt: 6.0,
            ignore_page_size_mismatch: false,
            strict_floors: false,
            help: false,
        }
    }
}

/// Usage help text for `cargo xtask fidelity`.
pub const FIDELITY_HELP: &str = "\
cargo xtask fidelity - External-oracle roundtrip document fidelity harness

USAGE:
  cargo run -p xtask -- fidelity [OPTIONS]

OPTIONS:
  --input <path>                Fixture file or directory (repeatable; default: fixtures/fidelity, testdata when present)
  --suite <core|smoke|all>      Select named fixture suite preset (core, smoke, all)
  --output <dir>                Report output directory (default: target/fidelity-report)
  --engines <csv|auto>          Reference engines: word,libreoffice,eurooffice or auto (default: auto)
  --modes <csv>                 Modes: noop,dirty,parity (default: noop,dirty)
  --dpi <72..=300>              PDF rasterization DPI (default: 150)
  --baseline <path>             Baseline JSON path (default: fixtures/fidelity/baseline.json; smoke parity defaults to parity-baseline.json)
  --update-baseline             Write/update baseline JSON from this run
  --filter <substr>             Only run fixtures whose relative path contains <substr>
  --ext <csv>                   Filter by file extension(s): docx,dotx,doc,odt
  --offset <n>                  Skip the first <n> discovered fixtures before --limit (default: 0)
  --limit <n>                   Run at most <n> discovered fixtures
  --clean-work                  Remove per-fixture work directory after completing each fixture
  --resume                      Resume from <output>/results.jsonl, skipping completed case keys
  --max-diff-images <n>         Cap total side-by-side diff PNGs saved in this run
  --rocx-cli <path>             Explicit path to rocx-cli executable
  --no-schema-check             Skip OOXML/ODF schema validation
  --save-all-diffs              Save side-by-side diff PNGs even for passing cases
  --timeout-secs <n>            Per-process engine timeout in seconds (default: 60)
  --ssim-tolerance <f>          Allowed SSIM drop below baseline (default: 0.005)
  --ssim-floor <f>              Minimum SSIM required when no baseline exists (default: 0.98)
  --text-floor <f>              Minimum extracted text similarity required (default: 0.95)
  --worst-tile-ssim-floor <f>   Minimum non-uniform 64x64 tile SSIM required (default: 0.70)
  --max-pixel-diff-pct <f>      Maximum changed-pixel percentage allowed (default: 15.0)
  --max-x-shift-pt <f>          Maximum unique-line horizontal shift in points (default: 6.0)
  --ignore-page-size-mismatch   Do not fail on +/-2 pt page dimension/orientation mismatches
  --strict-floors               Enforce fresh absolute floors even when a baseline entry exists
  --help | -h                   Show this help text";

/// Parses CLI arguments following `fidelity`.
pub fn parse_fidelity_args<'a>(
    args: impl IntoIterator<Item = &'a str>,
) -> Result<FidelityOptions, String> {
    let mut opts = FidelityOptions::default();
    let mut explicit_inputs: Vec<PathBuf> = Vec::new();
    let mut iter = args.into_iter();

    while let Some(arg) = iter.next() {
        match arg {
            "--help" | "-h" => {
                opts.help = true;
                return Ok(opts);
            }
            "--input" => {
                let val = next_flag_value(&mut iter, "--input")?;
                explicit_inputs.push(PathBuf::from(val));
            }
            "--suite" => {
                let val = next_flag_value(&mut iter, "--suite")?;
                opts.suite = Some(FixtureSuite::parse(val)?);
            }
            "--output" => {
                opts.output_dir = PathBuf::from(next_flag_value(&mut iter, "--output")?);
            }
            "--engines" => {
                let val = next_flag_value(&mut iter, "--engines")?;
                parse_engines_flag(val, &mut opts)?;
            }
            "--modes" => {
                let val = next_flag_value(&mut iter, "--modes")?;
                opts.modes = parse_modes_flag(val)?;
            }
            "--dpi" => {
                let val = next_flag_value(&mut iter, "--dpi")?;
                let dpi: u32 = val
                    .parse()
                    .map_err(|_| format!("invalid --dpi value `{val}`"))?;
                if !(72..=300).contains(&dpi) {
                    return Err(format!("--dpi {dpi} must be within 72..=300"));
                }
                opts.dpi = dpi;
            }
            "--baseline" => {
                opts.baseline_path = PathBuf::from(next_flag_value(&mut iter, "--baseline")?);
                opts.baseline_explicit = true;
            }
            "--update-baseline" => opts.update_baseline = true,
            "--filter" => {
                opts.filter = Some(next_flag_value(&mut iter, "--filter")?.to_owned());
            }
            "--ext" => {
                let val = next_flag_value(&mut iter, "--ext")?;
                opts.extensions = Some(parse_extensions_flag(val)?);
            }
            "--offset" => {
                let val = next_flag_value(&mut iter, "--offset")?;
                let offset: usize = val
                    .parse()
                    .map_err(|_| format!("invalid --offset value `{val}`"))?;
                opts.offset = offset;
            }
            "--limit" => {
                let val = next_flag_value(&mut iter, "--limit")?;
                let limit: usize = val
                    .parse()
                    .map_err(|_| format!("invalid --limit value `{val}`"))?;
                if limit == 0 {
                    return Err("--limit must be at least 1".to_owned());
                }
                opts.limit = Some(limit);
            }
            "--clean-work" => opts.clean_work = true,
            "--resume" => opts.resume = true,
            "--max-diff-images" => {
                let val = next_flag_value(&mut iter, "--max-diff-images")?;
                let cap: usize = val
                    .parse()
                    .map_err(|_| format!("invalid --max-diff-images value `{val}`"))?;
                opts.max_diff_images = Some(cap);
            }
            "--rocx-cli" => {
                opts.rocx_cli = Some(PathBuf::from(next_flag_value(&mut iter, "--rocx-cli")?));
            }
            "--no-schema-check" => opts.schema_check = false,
            "--save-all-diffs" => opts.save_all_diffs = true,
            "--timeout-secs" => {
                let val = next_flag_value(&mut iter, "--timeout-secs")?;
                let secs: u64 = val
                    .parse()
                    .map_err(|_| format!("invalid --timeout-secs value `{val}`"))?;
                if secs == 0 {
                    return Err("--timeout-secs must be at least 1".to_owned());
                }
                opts.timeout_secs = secs;
            }
            "--ssim-tolerance" => {
                let val = next_flag_value(&mut iter, "--ssim-tolerance")?;
                let tol = parse_unit_float(val, "--ssim-tolerance")?;
                opts.ssim_tolerance = tol;
            }
            "--ssim-floor" => {
                let val = next_flag_value(&mut iter, "--ssim-floor")?;
                let floor = parse_unit_float(val, "--ssim-floor")?;
                opts.ssim_floor = floor;
            }
            "--text-floor" => {
                let val = next_flag_value(&mut iter, "--text-floor")?;
                opts.text_floor = parse_unit_float(val, "--text-floor")?;
            }
            "--worst-tile-ssim-floor" => {
                let val = next_flag_value(&mut iter, "--worst-tile-ssim-floor")?;
                opts.worst_tile_ssim_floor = parse_unit_float(val, "--worst-tile-ssim-floor")?;
            }
            "--max-pixel-diff-pct" => {
                let val = next_flag_value(&mut iter, "--max-pixel-diff-pct")?;
                opts.max_pixel_diff_pct =
                    parse_ranged_float(val, "--max-pixel-diff-pct", 0.0, 100.0)?;
            }
            "--max-x-shift-pt" => {
                let val = next_flag_value(&mut iter, "--max-x-shift-pt")?;
                opts.max_x_shift_pt = parse_nonneg_float(val, "--max-x-shift-pt")?;
            }
            "--ignore-page-size-mismatch" => opts.ignore_page_size_mismatch = true,
            "--strict-floors" => opts.strict_floors = true,
            other => {
                return Err(format!("unknown fidelity argument `{other}`"));
            }
        }
    }

    if !explicit_inputs.is_empty() {
        opts.inputs = explicit_inputs;
        opts.inputs_explicit = true;
    }

    if opts.suite == Some(FixtureSuite::Smoke)
        && !opts.baseline_explicit
        && opts.modes == vec![TestMode::Parity]
    {
        opts.baseline_path = PathBuf::from(PARITY_BASELINE_PATH);
    }

    Ok(opts)
}

fn next_flag_value<'a>(
    iter: &mut impl Iterator<Item = &'a str>,
    flag: &str,
) -> Result<&'a str, String> {
    iter.next()
        .ok_or_else(|| format!("missing value for `{flag}`"))
}

fn parse_unit_float(val: &str, flag: &str) -> Result<f64, String> {
    parse_ranged_float(val, flag, 0.0, 1.0)
}

fn parse_ranged_float(val: &str, flag: &str, min: f64, max: f64) -> Result<f64, String> {
    let parsed: f64 = val
        .parse()
        .map_err(|_| format!("invalid {flag} value `{val}`"))?;
    if !parsed.is_finite() || !(min..=max).contains(&parsed) {
        return Err(format!("{flag} `{val}` must be within {min}..={max}"));
    }
    Ok(parsed)
}

fn parse_nonneg_float(val: &str, flag: &str) -> Result<f64, String> {
    let parsed: f64 = val
        .parse()
        .map_err(|_| format!("invalid {flag} value `{val}`"))?;
    if !parsed.is_finite() || parsed < 0.0 {
        return Err(format!("{flag} `{val}` must be finite and >= 0.0"));
    }
    Ok(parsed)
}

fn parse_engines_flag(raw: &str, opts: &mut FidelityOptions) -> Result<(), String> {
    if raw.trim().eq_ignore_ascii_case("auto") {
        opts.auto_engines = true;
        opts.engines = vec![
            EngineKind::Word,
            EngineKind::LibreOffice,
            EngineKind::EuroOffice,
        ];
        return Ok(());
    }

    let mut out = Vec::new();
    for part in raw.split(',') {
        if part.trim().is_empty() {
            continue;
        }
        let kind = EngineKind::parse(part)?;
        if !out.contains(&kind) {
            out.push(kind);
        }
    }
    if out.is_empty() {
        return Err("--engines cannot be empty".to_owned());
    }
    opts.auto_engines = false;
    opts.engines = out;
    Ok(())
}

fn parse_extensions_flag(raw: &str) -> Result<Vec<String>, String> {
    let mut out = Vec::new();
    for part in raw.split(',') {
        let ext = part.trim().trim_start_matches('.').to_ascii_lowercase();
        if ext.is_empty() {
            continue;
        }
        if !matches!(ext.as_str(), "docx" | "dotx" | "doc" | "odt") {
            return Err(format!(
                "unknown extension `{ext}`; expected one of: docx, dotx, doc, odt"
            ));
        }
        if !out.contains(&ext) {
            out.push(ext);
        }
    }
    if out.is_empty() {
        return Err("--ext cannot be empty".to_owned());
    }
    Ok(out)
}

fn parse_modes_flag(raw: &str) -> Result<Vec<TestMode>, String> {
    let mut out = Vec::new();
    for part in raw.split(',') {
        if part.trim().is_empty() {
            continue;
        }
        let mode = TestMode::parse(part)?;
        if !out.contains(&mode) {
            out.push(mode);
        }
    }
    if out.is_empty() {
        return Err("--modes cannot be empty".to_owned());
    }
    Ok(out)
}

/// Discovered input fixture paired with a stable display/baseline identifier.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscoveredFixture {
    pub id: String,
    pub path: PathBuf,
    pub extension: String,
}

/// Discovers fixtures according to `opts`, skipping absent default directories when `--input`
/// was not explicitly specified.
pub fn discover_fixtures_for_options(
    opts: &FidelityOptions,
) -> Result<Vec<DiscoveredFixture>, String> {
    if opts.inputs_explicit {
        let mut found = discover_fixtures(&opts.inputs, opts.filter.as_deref(), None)?;
        apply_selection(&mut found, opts.extensions.as_deref(), None, opts.offset, opts.limit);
        return Ok(found);
    }

    match opts.suite {
        Some(FixtureSuite::Smoke) => {
            let mut found = load_suite_manifest(Path::new(SMOKE_SUITE_MANIFEST), Path::new("."))?;
            apply_selection(
                &mut found,
                opts.extensions.as_deref(),
                opts.filter.as_deref(),
                opts.offset,
                opts.limit,
            );
            return Ok(found);
        }
        Some(FixtureSuite::Core) => {
            let mut found = discover_core_fixtures(
                Path::new("fixtures/fidelity"),
                opts.filter.as_deref(),
                None,
            )?;
            apply_selection(&mut found, opts.extensions.as_deref(), None, opts.offset, opts.limit);
            return Ok(found);
        }
        Some(FixtureSuite::All) | None => {}
    }

    let existing: Vec<PathBuf> = opts
        .inputs
        .iter()
        .filter(|path| path.exists())
        .cloned()
        .collect();
    if existing.is_empty() {
        let joined = opts
            .inputs
            .iter()
            .map(|p| p.display().to_string())
            .collect::<Vec<_>>()
            .join(", ");
        return Err(format!("none of the default fixture inputs exist: {joined}"));
    }

    let mut found = discover_fixtures(&existing, opts.filter.as_deref(), None)?;
    apply_selection(&mut found, opts.extensions.as_deref(), None, opts.offset, opts.limit);
    Ok(found)
}

/// Loads a curated JSON suite manifest, enforcing safe repo-relative `.docx`/`.odt` paths.
pub fn load_suite_manifest(
    manifest_path: &Path,
    repo_root: &Path,
) -> Result<Vec<DiscoveredFixture>, String> {
    let bytes = fs::read(manifest_path)
        .map_err(|err| format!("read suite manifest `{}`: {err}", manifest_path.display()))?;
    let manifest: SuiteManifest = serde_json::from_slice(&bytes)
        .map_err(|err| format!("parse suite manifest `{}`: {err}", manifest_path.display()))?;
    if manifest.version != 1 {
        return Err(format!(
            "unsupported suite manifest version {} in `{}` (expected 1)",
            manifest.version,
            manifest_path.display()
        ));
    }

    let mut seen: BTreeSet<String> = BTreeSet::new();
    let mut out = Vec::with_capacity(manifest.fixtures.len());
    for raw_rel in &manifest.fixtures {
        let normalized = validate_manifest_rel_path(raw_rel)?;
        if !seen.insert(normalized.clone()) {
            continue;
        }
        let full_path = repo_root.join(&normalized);
        if !full_path.is_file() {
            return Err(format!(
                "suite manifest `{}` references missing fixture `{}`",
                manifest_path.display(),
                full_path.display()
            ));
        }
        let ext = full_path
            .extension()
            .and_then(|s| s.to_str())
            .map(str::to_ascii_lowercase)
            .filter(|e| matches!(e.as_str(), "docx" | "dotx" | "doc" | "odt"))
            .ok_or_else(|| {
                format!(
                    "suite manifest fixture `{normalized}` must end with .docx, .dotx, .doc, or .odt"
                )
            })?;
        out.push(DiscoveredFixture {
            id: normalized,
            path: full_path,
            extension: ext,
        });
    }
    Ok(out)
}

fn validate_manifest_rel_path(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("suite manifest contains empty fixture path".to_owned());
    }
    let normalized = trimmed.replace('\\', "/");
    if normalized.starts_with('/') || normalized.contains(':') {
        return Err(format!(
            "suite manifest fixture `{trimmed}` must be a repo-relative path"
        ));
    }
    for comp in Path::new(&normalized).components() {
        match comp {
            Component::Normal(_) => {}
            _ => {
                return Err(format!(
                    "suite manifest fixture `{trimmed}` contains disallowed path component"
                ));
            }
        }
    }
    Ok(normalized)
}

/// Discovers only the core numbered `01-*..08-*` baseline fixtures in `dir`.
pub fn discover_core_fixtures(
    dir: &Path,
    filter: Option<&str>,
    limit: Option<usize>,
) -> Result<Vec<DiscoveredFixture>, String> {
    let mut found = discover_fixtures(std::slice::from_ref(&dir.to_path_buf()), None, None)?;
    found.retain(|f| {
        !f.id.contains('/')
            && matches!(
                f.id.as_bytes(),
                [b'0', b'1'..=b'8', b'-', ..]
            )
    });
    apply_filter_and_limit(&mut found, filter, limit);
    Ok(found)
}

fn apply_selection(
    found: &mut Vec<DiscoveredFixture>,
    extensions: Option<&[String]>,
    filter: Option<&str>,
    offset: usize,
    limit: Option<usize>,
) {
    if let Some(exts) = extensions {
        found.retain(|f| exts.iter().any(|e| e == &f.extension));
    }
    apply_filter_and_limit(found, filter, None);
    if offset > 0 {
        if offset >= found.len() {
            found.clear();
        } else {
            found.drain(..offset);
        }
    }
    if let Some(max) = limit {
        found.truncate(max);
    }
}

fn apply_filter_and_limit(
    found: &mut Vec<DiscoveredFixture>,
    filter: Option<&str>,
    limit: Option<usize>,
) {
    if let Some(substr) = filter {
        let needle = substr.to_ascii_lowercase();
        found.retain(|f| f.id.to_ascii_lowercase().contains(&needle));
    }
    if let Some(max) = limit {
        found.truncate(max);
    }
}

/// Recursively collects `.docx` and `.odt` files from `inputs` in sorted deterministic order.
pub fn discover_fixtures(
    inputs: &[PathBuf],
    filter: Option<&str>,
    limit: Option<usize>,
) -> Result<Vec<DiscoveredFixture>, String> {
    let mut found = Vec::new();
    for input in inputs {
        if !input.exists() {
            return Err(format!("fixture input does not exist: {}", input.display()));
        }
        if input.is_file() {
            maybe_push_fixture(input, input.parent().unwrap_or(input), &mut found);
        } else if input.is_dir() {
            collect_dir_fixtures(input, input, &mut found)?;
        }
    }

    found.sort_by(|a, b| a.id.cmp(&b.id).then_with(|| a.path.cmp(&b.path)));
    found.dedup_by(|a, b| a.path == b.path);

    if let Some(substr) = filter {
        let needle = substr.to_ascii_lowercase();
        found.retain(|f| f.id.to_ascii_lowercase().contains(&needle));
    }

    if let Some(max) = limit {
        found.truncate(max);
    }

    Ok(found)
}

fn collect_dir_fixtures(
    root: &Path,
    dir: &Path,
    out: &mut Vec<DiscoveredFixture>,
) -> Result<(), String> {
    let entries = fs::read_dir(dir)
        .map_err(|err| format!("failed to read fixture dir `{}`: {err}", dir.display()))?;
    let mut paths: Vec<PathBuf> = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|err| format!("directory entry error: {err}"))?;
        paths.push(entry.path());
    }
    paths.sort();

    for path in paths {
        if path.is_dir() {
            collect_dir_fixtures(root, &path, out)?;
        } else if path.is_file() {
            maybe_push_fixture(&path, root, out);
        }
    }
    Ok(())
}

fn maybe_push_fixture(path: &Path, root: &Path, out: &mut Vec<DiscoveredFixture>) {
    let Some(ext) = path.extension().and_then(|s| s.to_str()) else {
        return;
    };
    let ext_lower = ext.to_ascii_lowercase();
    if !matches!(ext_lower.as_str(), "docx" | "dotx" | "doc" | "odt") {
        return;
    }
    if let Some(name) = path.file_name().and_then(|s| s.to_str())
        && name.starts_with("~$")
    {
        return;
    }

    let rel = path.strip_prefix(root).unwrap_or(path);
    let id = rel.to_string_lossy().replace('\\', "/");
    out.push(DiscoveredFixture {
        id,
        path: path.to_path_buf(),
        extension: ext_lower,
    });
}
