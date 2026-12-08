use std::fs;
use std::path::{Path, PathBuf};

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

/// Parsed options for `cargo xtask fidelity`.
#[derive(Debug, Clone, PartialEq)]
pub struct FidelityOptions {
    pub inputs: Vec<PathBuf>,
    pub output_dir: PathBuf,
    pub engines: Vec<EngineKind>,
    pub auto_engines: bool,
    pub modes: Vec<TestMode>,
    pub dpi: u32,
    pub baseline_path: PathBuf,
    pub baseline_explicit: bool,
    pub update_baseline: bool,
    pub filter: Option<String>,
    pub limit: Option<usize>,
    pub rocx_cli: Option<PathBuf>,
    pub schema_check: bool,
    pub save_all_diffs: bool,
    pub timeout_secs: u64,
    pub ssim_tolerance: f64,
    pub ssim_floor: f64,
    pub help: bool,
}

impl Default for FidelityOptions {
    fn default() -> Self {
        Self {
            inputs: vec![PathBuf::from("fixtures/fidelity")],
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
            limit: None,
            rocx_cli: None,
            schema_check: true,
            save_all_diffs: false,
            timeout_secs: 60,
            ssim_tolerance: 0.005,
            ssim_floor: 0.98,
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
  --input <path>            Fixture file or directory (repeatable; default: fixtures/fidelity)
  --output <dir>            Report output directory (default: target/fidelity-report)
  --engines <csv|auto>      Reference engines: word,libreoffice,eurooffice or auto (default: auto)
  --modes <csv>             Modes: noop,dirty,parity (default: noop,dirty)
  --dpi <72..=300>          PDF rasterization DPI (default: 150)
  --baseline <path>         Baseline JSON path (default: fixtures/fidelity/baseline.json)
  --update-baseline         Write/update baseline JSON from this run
  --filter <substr>         Only run fixtures whose relative path contains <substr>
  --limit <n>               Run at most <n> discovered fixtures
  --rocx-cli <path>         Explicit path to rocx-cli executable
  --no-schema-check         Skip OOXML/ODF schema validation
  --save-all-diffs          Save side-by-side diff PNGs even for passing cases
  --timeout-secs <n>        Per-process engine timeout in seconds (default: 60)
  --ssim-tolerance <f>      Allowed SSIM drop below baseline (default: 0.005)
  --ssim-floor <f>          Minimum SSIM required when no baseline exists (default: 0.98)
  --help | -h               Show this help text";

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
            other => {
                return Err(format!("unknown fidelity argument `{other}`"));
            }
        }
    }

    if !explicit_inputs.is_empty() {
        opts.inputs = explicit_inputs;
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
    let parsed: f64 = val
        .parse()
        .map_err(|_| format!("invalid {flag} value `{val}`"))?;
    if !parsed.is_finite() || !(0.0..=1.0).contains(&parsed) {
        return Err(format!("{flag} `{val}` must be within 0.0..=1.0"));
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
    if ext_lower != "docx" && ext_lower != "odt" {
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
