#![forbid(unsafe_code)]

//! Android build, deploy, and install automation for Rocx Free (`community` flavor, `dev.rocx.app`).

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

/// Android application ID for Rocx Free (`community` flavor).
pub const ROCX_FREE_APPLICATION_ID: &str = "dev.rocx.app";
/// Launcher activity component class name for Rocx Free.
pub const ROCX_FREE_MAIN_ACTIVITY: &str = "dev.rocx.MainActivity";
/// Minimum supported Android API level (Android 13).
pub const MIN_ANDROID_API_LEVEL: u32 = 33;
/// Native ABIs packaged by Rocx Android.
pub const SUPPORTED_ABIS: [&str; 2] = ["arm64-v8a", "x86_64"];

const AVD_BOOT_TIMEOUT_SECS: u64 = 180;
const AVD_POLL_INTERVAL_MS: u64 = 1_000;

/// Usage help text for `cargo run -p xtask -- android`.
pub const ANDROID_HELP: &str = "\
usage: cargo run -p xtask -- android [OPTIONS]

Build, deploy, install, and launch Rocx Free (community edition, dev.rocx.app)
on any connected virtual (AVD) or physical Android 13+ device.

OPTIONS:
  --variant <debug|release>      Build variant to deploy (default: debug)
  --debug                        Shorthand for --variant debug
  --release                      Shorthand for --variant release
  --device <serial>              Target a specific virtual or physical adb serial
  --all-devices                  Deploy to every online virtual and physical device
  --avd <name>                   Boot (if needed) and deploy to the named Android Virtual Device
  --list-devices                 List connected virtual/physical devices and available AVDs
  --rebuild-rust                 Rebuild Rust Android FFI (cargo-ndk + uniffi-bindgen)
  --reinstall                    Uninstall existing dev.rocx.app before installing
  --no-local-release-signing     Require ROCX_KEYSTORE_* env vars for release builds
  --build-only                   Assemble the APK without installing to a device
  --no-launch                    Install the APK without launching MainActivity
  -h, --help                     Show this help message";

/// Build variant for Rocx Free (`community` product flavor).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AndroidBuildVariant {
    Debug,
    Release,
}

impl AndroidBuildVariant {
    /// Returns the canonical variant label.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Debug => "debug",
            Self::Release => "release",
        }
    }

    /// Returns the Gradle assemble task for Rocx Free (`community` flavor).
    pub const fn assemble_task(self) -> &'static str {
        match self {
            Self::Debug => ":app:assembleCommunityDebug",
            Self::Release => ":app:assembleCommunityRelease",
        }
    }

    /// Returns the expected output APK path relative to `apps/rocx-android`.
    pub const fn apk_relative_path(self) -> &'static str {
        match self {
            Self::Debug => "app/build/outputs/apk/community/debug/app-community-debug.apk",
            Self::Release => "app/build/outputs/apk/community/release/app-community-release.apk",
        }
    }
}

/// Target device selection mode.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DeviceTarget {
    Auto,
    Serial(String),
    All,
    Avd(String),
}

/// Parsed CLI options for `cargo run -p xtask -- android`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AndroidDeployOptions {
    pub variant: AndroidBuildVariant,
    pub target: DeviceTarget,
    pub list_devices: bool,
    pub rebuild_rust: bool,
    pub reinstall: bool,
    pub local_release_signing: bool,
    pub build_only: bool,
    pub launch: bool,
}

impl Default for AndroidDeployOptions {
    fn default() -> Self {
        Self {
            variant: AndroidBuildVariant::Debug,
            target: DeviceTarget::Auto,
            list_devices: false,
            rebuild_rust: false,
            reinstall: false,
            local_release_signing: true,
            build_only: false,
            launch: true,
        }
    }
}

/// Classification of an ADB device.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeviceKind {
    Virtual,
    Physical,
}

impl DeviceKind {
    /// Returns a human-readable label.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Virtual => "virtual",
            Self::Physical => "physical",
        }
    }
}

/// Parsed entry from `adb devices -l`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdbDevice {
    pub serial: String,
    pub state: String,
    pub kind: DeviceKind,
    pub model: Option<String>,
    pub device_name: Option<String>,
    pub transport_id: Option<String>,
}

impl AdbDevice {
    /// Returns `true` when the device is ready to accept ADB commands.
    pub fn is_online(&self) -> bool {
        self.state == "device"
    }

    /// Returns a concise display label combining serial, kind, and model.
    pub fn display_label(&self) -> String {
        let model_part = self
            .model
            .as_deref()
            .map(|m| format!(" ({m})"))
            .unwrap_or_default();
        format!("{} [{}]{}", self.serial, self.kind.as_str(), model_part)
    }
}

/// Runtime compatibility properties queried from a connected Android device.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceSpecs {
    pub api_level: u32,
    pub abis: Vec<String>,
}

/// Resolved Android SDK command-line tools.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AndroidSdkTools {
    pub adb: PathBuf,
    pub emulator: Option<PathBuf>,
}

/// Planned Gradle build invocation for Rocx Free.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GradleBuildPlan {
    pub program: PathBuf,
    pub args: Vec<String>,
    pub apk_path: PathBuf,
    pub uses_local_release_signing: bool,
    pub builds_rust: bool,
}

/// Parses `cargo run -p xtask -- android` arguments.
pub fn parse_android_args<'a, I>(args: I) -> Result<AndroidDeployOptions, String>
where
    I: Iterator<Item = &'a str>,
{
    let mut opts = AndroidDeployOptions::default();
    let mut explicit_variant: Option<AndroidBuildVariant> = None;
    let mut iter = args;

    while let Some(arg) = iter.next() {
        match arg {
            "--help" | "-h" => return Err(ANDROID_HELP.to_owned()),
            "--debug" => set_variant(&mut explicit_variant, AndroidBuildVariant::Debug)?,
            "--release" => set_variant(&mut explicit_variant, AndroidBuildVariant::Release)?,
            "--variant" => {
                let raw = iter
                    .next()
                    .ok_or_else(|| "missing value for `--variant` (expected `debug` or `release`)".to_owned())?;
                set_variant(&mut explicit_variant, parse_variant_value(raw)?)?;
            }
            "--device" => {
                let raw = iter
                    .next()
                    .ok_or_else(|| "missing value for `--device`".to_owned())?;
                if raw.trim().is_empty() {
                    return Err("`--device` serial must not be empty".to_owned());
                }
                set_target(&mut opts.target, DeviceTarget::Serial(raw.trim().to_owned()))?;
            }
            "--all-devices" => set_target(&mut opts.target, DeviceTarget::All)?,
            "--avd" => {
                let raw = iter
                    .next()
                    .ok_or_else(|| "missing value for `--avd`".to_owned())?;
                if raw.trim().is_empty() {
                    return Err("`--avd` name must not be empty".to_owned());
                }
                set_target(&mut opts.target, DeviceTarget::Avd(raw.trim().to_owned()))?;
            }
            "--list-devices" => opts.list_devices = true,
            "--rebuild-rust" => opts.rebuild_rust = true,
            "--reinstall" => opts.reinstall = true,
            "--no-local-release-signing" => opts.local_release_signing = false,
            "--build-only" => opts.build_only = true,
            "--no-launch" => opts.launch = false,
            other => return Err(format!("unknown `android` argument `{other}`\n\n{ANDROID_HELP}")),
        }
    }

    if let Some(variant) = explicit_variant {
        opts.variant = variant;
    }

    Ok(opts)
}

fn parse_variant_value(raw: &str) -> Result<AndroidBuildVariant, String> {
    if raw.eq_ignore_ascii_case("debug") {
        Ok(AndroidBuildVariant::Debug)
    } else if raw.eq_ignore_ascii_case("release") {
        Ok(AndroidBuildVariant::Release)
    } else {
        Err(format!(
            "invalid `--variant` value `{raw}`; expected `debug` or `release`"
        ))
    }
}

fn set_variant(
    slot: &mut Option<AndroidBuildVariant>,
    variant: AndroidBuildVariant,
) -> Result<(), String> {
    if let Some(prev) = *slot
        && prev != variant
    {
        return Err(format!(
            "conflicting build variants: `{}` and `{}` cannot both be selected",
            prev.as_str(),
            variant.as_str()
        ));
    }
    *slot = Some(variant);
    Ok(())
}

fn set_target(slot: &mut DeviceTarget, target: DeviceTarget) -> Result<(), String> {
    if *slot != DeviceTarget::Auto && *slot != target {
        return Err(
            "conflicting device targets: specify at most one of `--device`, `--all-devices`, or `--avd`"
                .to_owned(),
        );
    }
    *slot = target;
    Ok(())
}

/// Parses `sdk.dir=...` from an Android `local.properties` file, handling Java property escapes.
pub fn parse_local_properties_sdk_dir(contents: &str) -> Option<PathBuf> {
    for raw_line in contents.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with('!') {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        if key.trim() == "sdk.dir" {
            let unescaped = unescape_java_property_value(value.trim());
            if !unescaped.is_empty() {
                return Some(PathBuf::from(unescaped));
            }
        }
    }
    None
}

fn unescape_java_property_value(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut chars = raw.chars();
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            if let Some(next) = chars.next() {
                out.push(next);
            } else {
                out.push('\\');
            }
        } else {
            out.push(ch);
        }
    }
    out
}

/// Resolves `adb` and `emulator` tool paths from an Android SDK root (falling back to `PATH`).
pub fn resolve_sdk_tools(sdk_root: Option<&Path>, is_windows: bool) -> AndroidSdkTools {
    let adb_name = if is_windows { "adb.exe" } else { "adb" };
    let emulator_name = if is_windows { "emulator.exe" } else { "emulator" };

    if let Some(root) = sdk_root {
        let candidate_adb = root.join("platform-tools").join(adb_name);
        let candidate_emulator = root.join("emulator").join(emulator_name);
        let adb = if candidate_adb.is_file() {
            candidate_adb
        } else {
            PathBuf::from(adb_name)
        };
        let emulator = candidate_emulator.is_file().then_some(candidate_emulator);
        return AndroidSdkTools { adb, emulator };
    }

    AndroidSdkTools {
        adb: PathBuf::from(adb_name),
        emulator: None,
    }
}

/// Discovers the Android SDK root from environment variables or `apps/rocx-android/local.properties`.
pub fn discover_sdk_root(android_project_dir: &Path) -> Option<PathBuf> {
    for var in ["ANDROID_SDK_ROOT", "ANDROID_HOME"] {
        if let Ok(val) = env::var(var) {
            let trimmed = val.trim();
            if !trimmed.is_empty() {
                let path = PathBuf::from(trimmed);
                if path.is_dir() {
                    return Some(path);
                }
            }
        }
    }

    let local_props = android_project_dir.join("local.properties");
    let contents = fs::read_to_string(local_props).ok()?;
    let sdk_dir = parse_local_properties_sdk_dir(&contents)?;
    sdk_dir.is_dir().then_some(sdk_dir)
}

/// Parses `adb devices -l` output into structured [`AdbDevice`] records.
pub fn parse_adb_devices_output(output: &str) -> Vec<AdbDevice> {
    let mut devices = Vec::new();
    for raw_line in output.lines() {
        let line = raw_line.trim();
        if line.is_empty()
            || line.starts_with("List of devices")
            || line.starts_with('*')
        {
            continue;
        }
        let mut parts = line.split_whitespace();
        let Some(serial) = parts.next() else {
            continue;
        };
        let Some(state) = parts.next() else {
            continue;
        };

        let mut model = None;
        let mut device_name = None;
        let mut transport_id = None;
        for token in parts {
            if let Some(val) = token.strip_prefix("model:") {
                model = Some(val.to_owned());
            } else if let Some(val) = token.strip_prefix("device:") {
                device_name = Some(val.to_owned());
            } else if let Some(val) = token.strip_prefix("transport_id:") {
                transport_id = Some(val.to_owned());
            }
        }

        let kind = if serial.starts_with("emulator-") {
            DeviceKind::Virtual
        } else {
            DeviceKind::Physical
        };

        devices.push(AdbDevice {
            serial: serial.to_owned(),
            state: state.to_owned(),
            kind,
            model,
            device_name,
            transport_id,
        });
    }
    devices
}

/// Parses `emulator -list-avds` output into AVD names.
pub fn parse_avd_list_output(output: &str) -> Vec<String> {
    output
        .lines()
        .map(str::trim)
        .filter(|line| {
            !line.is_empty()
                && !line.starts_with("INFO")
                && !line.starts_with("WARNING")
                && !line.starts_with("ERROR")
        })
        .map(ToOwned::to_owned)
        .collect()
}

/// Parses a comma-separated Android `ro.product.cpu.abilist` property into ordered ABIs.
pub fn parse_abi_list(raw: &str) -> Vec<String> {
    let mut abis = Vec::new();
    for entry in raw.split(',').map(str::trim).filter(|s| !s.is_empty()) {
        if !abis.iter().any(|existing| existing == entry) {
            abis.push(entry.to_owned());
        }
    }
    abis
}

/// Selects target online device(s) from the detected ADB device list.
pub fn select_target_devices(
    devices: &[AdbDevice],
    target: &DeviceTarget,
    env_serial: Option<&str>,
    available_avds: &[String],
) -> Result<Vec<AdbDevice>, String> {
    match target {
        DeviceTarget::Serial(serial) => select_explicit_serial(devices, serial),
        DeviceTarget::All => {
            let online: Vec<AdbDevice> =
                devices.iter().filter(|d| d.is_online()).cloned().collect();
            if online.is_empty() {
                return Err(format_no_devices_error(devices, available_avds));
            }
            Ok(online)
        }
        DeviceTarget::Auto => {
            if let Some(serial) = env_serial.map(str::trim).filter(|s| !s.is_empty()) {
                return select_explicit_serial(devices, serial);
            }
            let online: Vec<AdbDevice> =
                devices.iter().filter(|d| d.is_online()).cloned().collect();
            match online.len() {
                0 => Err(format_no_devices_error(devices, available_avds)),
                1 => Ok(online),
                _ => {
                    let list = online
                        .iter()
                        .map(|d| format!("  - {}", d.display_label()))
                        .collect::<Vec<_>>()
                        .join("\n");
                    Err(format!(
                        "multiple online Android devices detected:\n{list}\n\n\
                         Specify `--device <serial>` (or set ANDROID_SERIAL) or pass `--all-devices`."
                    ))
                }
            }
        }
        DeviceTarget::Avd(name) => Err(format!(
            "AVD `{name}` must be resolved to a running emulator serial before target selection"
        )),
    }
}

fn select_explicit_serial(devices: &[AdbDevice], serial: &str) -> Result<Vec<AdbDevice>, String> {
    if let Some(found) = devices.iter().find(|d| d.serial == serial) {
        if found.is_online() {
            return Ok(vec![found.clone()]);
        }
        return Err(format!(
            "Android device `{}` is in state `{}` (expected `device`). Check USB authorization or emulator health.",
            found.serial, found.state
        ));
    }

    let known = if devices.is_empty() {
        "(none)".to_owned()
    } else {
        devices
            .iter()
            .map(|d| format!("{} ({})", d.serial, d.state))
            .collect::<Vec<_>>()
            .join(", ")
    };
    Err(format!(
        "requested Android device `{serial}` was not found by adb. Detected devices: {known}"
    ))
}

fn format_no_devices_error(devices: &[AdbDevice], available_avds: &[String]) -> String {
    let mut msg = String::from("no online Android virtual or physical devices detected by adb.");
    if !devices.is_empty() {
        msg.push_str("\nDetected non-ready devices:");
        for dev in devices {
            msg.push_str(&format!("\n  - {} [state: {}]", dev.serial, dev.state));
        }
    }
    if !available_avds.is_empty() {
        msg.push_str("\nAvailable Android Virtual Devices (start with `--avd <name>`):");
        for avd in available_avds {
            msg.push_str(&format!("\n  - {avd}"));
        }
    } else {
        msg.push_str("\nConnect a physical Android 13+ device with USB debugging enabled or start an emulator.");
    }
    msg
}

/// Validates that a target device meets Rocx Android's API 33+ and ABI (`arm64-v8a`/`x86_64`) requirements.
pub fn validate_device_compatibility(serial: &str, specs: &DeviceSpecs) -> Result<String, String> {
    if specs.api_level < MIN_ANDROID_API_LEVEL {
        return Err(format!(
            "device `{serial}` runs Android API {} but Rocx requires Android 13+ (API {MIN_ANDROID_API_LEVEL}+)",
            specs.api_level
        ));
    }

    for abi in &specs.abis {
        if SUPPORTED_ABIS.contains(&abi.as_str()) {
            return Ok(abi.clone());
        }
    }

    Err(format!(
        "device `{serial}` reports unsupported ABIs [{}]; Rocx supports [{}]",
        specs.abis.join(", "),
        SUPPORTED_ABIS.join(", ")
    ))
}

/// Checks whether prebuilt community native libraries exist for all supported ABIs.
pub fn has_community_jni_libs(android_project_dir: &Path) -> bool {
    SUPPORTED_ABIS.iter().all(|abi| {
        android_project_dir
            .join("app")
            .join("src")
            .join("community")
            .join("jniLibs")
            .join(abi)
            .join("librocx_android.so")
            .is_file()
    })
}

/// Returns `true` when all four release keystore variables are configured.
pub fn has_release_signing_env<F>(lookup: F) -> bool
where
    F: Fn(&str) -> Option<String>,
{
    [
        "ROCX_KEYSTORE_PATH",
        "ROCX_KEYSTORE_PASSWORD",
        "ROCX_KEYSTORE_ALIAS",
        "ROCX_KEY_PASSWORD",
    ]
    .iter()
    .all(|key| lookup(key).is_some_and(|v| !v.trim().is_empty()))
}

/// Constructs the Gradle invocation plan for assembling Rocx Free (`community` flavor).
pub fn build_gradle_plan(
    android_project_dir: &Path,
    opts: &AndroidDeployOptions,
    has_jni_libs: bool,
    has_release_signing: bool,
    is_windows: bool,
) -> Result<GradleBuildPlan, String> {
    let wrapper_name = if is_windows { "gradlew.bat" } else { "gradlew" };
    let program = android_project_dir.join(wrapper_name);
    let mut args = vec![opts.variant.assemble_task().to_owned()];

    let builds_rust = opts.rebuild_rust || !has_jni_libs;
    if builds_rust {
        args.push("-PbuildRust=true".to_owned());
    }

    let mut uses_local_release_signing = false;
    if opts.variant == AndroidBuildVariant::Release && !has_release_signing {
        if opts.local_release_signing {
            args.push("-PlocalReleaseSigning=true".to_owned());
            uses_local_release_signing = true;
        } else {
            return Err(
                "release build cannot be installed without signing credentials: set ROCX_KEYSTORE_PATH, \
                 ROCX_KEYSTORE_PASSWORD, ROCX_KEYSTORE_ALIAS, and ROCX_KEY_PASSWORD or omit `--no-local-release-signing`"
                    .to_owned(),
            );
        }
    }

    let apk_path = android_project_dir.join(opts.variant.apk_relative_path());

    Ok(GradleBuildPlan {
        program,
        args,
        apk_path,
        uses_local_release_signing,
        builds_rust,
    })
}

/// Formats connected devices and available AVDs for `--list-devices`.
pub fn format_device_table(devices: &[AdbDevice], avds: &[String]) -> String {
    let mut out = String::from("Connected Android devices (adb):\n");
    if devices.is_empty() {
        out.push_str("  (none)\n");
    } else {
        for dev in devices {
            out.push_str(&format!(
                "  - {}  [state: {}]\n",
                dev.display_label(),
                dev.state
            ));
        }
    }

    out.push_str("\nAvailable Android Virtual Devices (AVDs):\n");
    if avds.is_empty() {
        out.push_str("  (none)\n");
    } else {
        for avd in avds {
            out.push_str(&format!("  - {avd}\n"));
        }
    }

    out
}

/// Entry point for `cargo run -p xtask -- android`.
pub fn run_android_cli<'a, I>(args: I) -> Result<(), String>
where
    I: Iterator<Item = &'a str>,
{
    let opts = parse_android_args(args)?;
    let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let repo_root = manifest_dir
        .parent()
        .ok_or_else(|| "cannot resolve workspace root".to_owned())?;
    run_android_in_repo(repo_root, &opts)
}

/// Executes Android build/deploy workflow rooted at `repo_root`.
pub fn run_android_in_repo(repo_root: &Path, opts: &AndroidDeployOptions) -> Result<(), String> {
    let android_dir = repo_root.join("apps").join("rocx-android");
    if !android_dir.is_dir() {
        return Err(format!(
            "Android project directory not found: {}",
            android_dir.display()
        ));
    }

    let sdk_root = discover_sdk_root(&android_dir);
    let tools = resolve_sdk_tools(sdk_root.as_deref(), cfg!(windows));

    if opts.list_devices {
        let devices = list_adb_devices(&tools.adb)?;
        let avds = list_avds(tools.emulator.as_deref());
        print!("{}", format_device_table(&devices, &avds));
        return Ok(());
    }

    let has_jni = has_community_jni_libs(&android_dir);
    let has_release_signing = has_release_signing_env(|k| env::var(k).ok());
    let plan = build_gradle_plan(
        &android_dir,
        opts,
        has_jni,
        has_release_signing,
        cfg!(windows),
    )?;

    if opts.build_only {
        execute_gradle_plan(&android_dir, &plan)?;
        println!(
            "android: built Rocx Free ({}) APK at {}",
            opts.variant.as_str(),
            plan.apk_path.display()
        );
        return Ok(());
    }

    let targets = resolve_or_boot_targets(&tools, &opts.target)?;
    for target in &targets {
        let specs = query_device_specs(&tools.adb, &target.serial)?;
        let matched_abi = validate_device_compatibility(&target.serial, &specs)?;
        println!(
            "android: verified target {} (API {}, ABI {})",
            target.display_label(),
            specs.api_level,
            matched_abi
        );
    }

    execute_gradle_plan(&android_dir, &plan)?;

    for target in &targets {
        deploy_apk_to_device(&tools.adb, target, &plan.apk_path, opts)?;
    }

    Ok(())
}

fn resolve_or_boot_targets(
    tools: &AndroidSdkTools,
    target: &DeviceTarget,
) -> Result<Vec<AdbDevice>, String> {
    if let DeviceTarget::Avd(avd_name) = target {
        let device = ensure_avd_running(tools, avd_name)?;
        return Ok(vec![device]);
    }

    let devices = list_adb_devices(&tools.adb)?;
    let avds = list_avds(tools.emulator.as_deref());
    let env_serial = env::var("ANDROID_SERIAL").ok();
    select_target_devices(&devices, target, env_serial.as_deref(), &avds)
}

fn list_adb_devices(adb: &Path) -> Result<Vec<AdbDevice>, String> {
    let output = Command::new(adb)
        .args(["devices", "-l"])
        .output()
        .map_err(|e| format!("failed to run `{}`: {e}", adb.display()))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!("`adb devices -l` failed: {stderr}"));
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    Ok(parse_adb_devices_output(&stdout))
}

fn list_avds(emulator: Option<&Path>) -> Vec<String> {
    let Some(emu) = emulator else {
        return Vec::new();
    };
    let Ok(output) = Command::new(emu).arg("-list-avds").output() else {
        return Vec::new();
    };
    if !output.status.success() {
        return Vec::new();
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    parse_avd_list_output(&stdout)
}

fn find_running_avd_device(adb: &Path, avd_name: &str) -> Result<Option<AdbDevice>, String> {
    let devices = list_adb_devices(adb)?;
    for dev in devices
        .into_iter()
        .filter(|d| d.kind == DeviceKind::Virtual && d.is_online())
    {
        if query_emulator_avd_name(adb, &dev.serial).as_deref() == Some(avd_name) {
            return Ok(Some(dev));
        }
    }
    Ok(None)
}

fn query_emulator_avd_name(adb: &Path, serial: &str) -> Option<String> {
    let output = Command::new(adb)
        .args(["-s", serial, "emu", "avd", "name"])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    stdout
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty() && *line != "OK")
        .map(ToOwned::to_owned)
}

fn ensure_avd_running(tools: &AndroidSdkTools, avd_name: &str) -> Result<AdbDevice, String> {
    if let Some(existing) = find_running_avd_device(&tools.adb, avd_name)? {
        println!(
            "android: reusing running AVD `{avd_name}` on {}",
            existing.serial
        );
        return Ok(existing);
    }

    let emulator = tools.emulator.as_deref().ok_or_else(|| {
        "Android SDK `emulator` binary not found; set ANDROID_SDK_ROOT/ANDROID_HOME or configure apps/rocx-android/local.properties"
            .to_owned()
    })?;

    let avds = list_avds(Some(emulator));
    if !avds.is_empty() && !avds.iter().any(|name| name == avd_name) {
        return Err(format!(
            "AVD `{avd_name}` not found. Available AVDs: {}",
            avds.join(", ")
        ));
    }

    println!("android: starting AVD `{avd_name}`...");
    Command::new(emulator)
        .args(["-avd", avd_name])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("failed to launch `{}`: {e}", emulator.display()))?;

    wait_for_avd_boot(&tools.adb, avd_name, Duration::from_secs(AVD_BOOT_TIMEOUT_SECS))
}

fn wait_for_avd_boot(adb: &Path, avd_name: &str, timeout: Duration) -> Result<AdbDevice, String> {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        if let Some(device) = find_running_avd_device(adb, avd_name)?
            && is_device_boot_completed(adb, &device.serial)
        {
            return Ok(device);
        }
        thread::sleep(Duration::from_millis(AVD_POLL_INTERVAL_MS));
    }
    Err(format!(
        "timed out waiting for AVD `{avd_name}` to finish booting after {}s",
        timeout.as_secs()
    ))
}

fn is_device_boot_completed(adb: &Path, serial: &str) -> bool {
    get_device_prop(adb, serial, "sys.boot_completed")
        .map(|v| v.trim() == "1")
        .unwrap_or(false)
}

fn get_device_prop(adb: &Path, serial: &str, prop: &str) -> Result<String, String> {
    let output = Command::new(adb)
        .args(["-s", serial, "shell", "getprop", prop])
        .output()
        .map_err(|e| format!("failed to query `{prop}` on `{serial}`: {e}"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!("`adb getprop {prop}` failed on `{serial}`: {stderr}"));
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned())
}

fn query_device_specs(adb: &Path, serial: &str) -> Result<DeviceSpecs, String> {
    let api_raw = get_device_prop(adb, serial, "ro.build.version.sdk")?;
    let api_level = api_raw.parse::<u32>().map_err(|e| {
        format!("could not parse Android API level `{api_raw}` on `{serial}`: {e}")
    })?;

    let abilist_raw = get_device_prop(adb, serial, "ro.product.cpu.abilist")?;
    let mut abis = parse_abi_list(&abilist_raw);
    if abis.is_empty() {
        let primary = get_device_prop(adb, serial, "ro.product.cpu.abi")?;
        abis = parse_abi_list(&primary);
    }

    Ok(DeviceSpecs { api_level, abis })
}

fn execute_gradle_plan(android_dir: &Path, plan: &GradleBuildPlan) -> Result<(), String> {
    if !plan.program.is_file() {
        return Err(format!(
            "Gradle wrapper not found at {}",
            plan.program.display()
        ));
    }

    if plan.builds_rust {
        println!("android: building Rust FFI native libraries (cargo-ndk + uniffi-bindgen)...");
    }
    if plan.uses_local_release_signing {
        println!(
            "android: ROCX_KEYSTORE_* not set; signing local release APK with debug keystore (-PlocalReleaseSigning=true)"
        );
    }
    println!(
        "android: running {} {}",
        plan.program.display(),
        plan.args.join(" ")
    );

    let status = Command::new(&plan.program)
        .current_dir(android_dir)
        .args(&plan.args)
        .status()
        .map_err(|e| format!("failed to execute `{}`: {e}", plan.program.display()))?;
    if !status.success() {
        return Err(format!(
            "Gradle build failed with status {}",
            status
                .code()
                .map_or_else(|| "signal".to_owned(), |c| c.to_string())
        ));
    }

    if !plan.apk_path.is_file() {
        return Err(format!(
            "Gradle succeeded but expected APK was not found at {}",
            plan.apk_path.display()
        ));
    }
    Ok(())
}

fn deploy_apk_to_device(
    adb: &Path,
    device: &AdbDevice,
    apk_path: &Path,
    opts: &AndroidDeployOptions,
) -> Result<(), String> {
    if opts.reinstall {
        println!(
            "android: uninstalling existing {ROCX_FREE_APPLICATION_ID} from {}...",
            device.display_label()
        );
        let _ = Command::new(adb)
            .args(["-s", &device.serial, "uninstall", ROCX_FREE_APPLICATION_ID])
            .status();
    }

    println!(
        "android: installing Rocx Free ({}) on {}...",
        opts.variant.as_str(),
        device.display_label()
    );
    let install_output = Command::new(adb)
        .args([
            "-s",
            &device.serial,
            "install",
            "-r",
            "-d",
            &apk_path.to_string_lossy(),
        ])
        .output()
        .map_err(|e| format!("failed to run `adb install`: {e}"))?;

    if !install_output.status.success() {
        let stderr = String::from_utf8_lossy(&install_output.stderr);
        let stdout = String::from_utf8_lossy(&install_output.stdout);
        let combined = format!("{stdout}\n{stderr}");
        if combined.contains("INSTALL_FAILED_UPDATE_INCOMPATIBLE") {
            return Err(format!(
                "install failed on {} due to signature mismatch (INSTALL_FAILED_UPDATE_INCOMPATIBLE). \
                 Re-run with `--reinstall` to replace the existing installation.",
                device.display_label()
            ));
        }
        return Err(format!(
            "adb install failed on {}:\n{}",
            device.display_label(),
            combined.trim()
        ));
    }

    if opts.launch {
        let component = format!("{ROCX_FREE_APPLICATION_ID}/{ROCX_FREE_MAIN_ACTIVITY}");
        println!(
            "android: launching {component} on {}...",
            device.display_label()
        );
        let launch_output = Command::new(adb)
            .args(["-s", &device.serial, "shell", "am", "start", "-n", &component])
            .output()
            .map_err(|e| format!("failed to launch activity via adb: {e}"))?;
        if !launch_output.status.success() {
            let stderr = String::from_utf8_lossy(&launch_output.stderr);
            return Err(format!(
                "failed to launch {component} on {}: {}",
                device.display_label(),
                stderr.trim()
            ));
        }
    }

    println!(
        "android: deployed Rocx Free ({}) to {}",
        opts.variant.as_str(),
        device.display_label()
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::{Path, PathBuf};

    use super::{
        ANDROID_HELP, AdbDevice, AndroidBuildVariant, AndroidDeployOptions, DeviceKind,
        DeviceSpecs, DeviceTarget, build_gradle_plan, format_device_table, has_community_jni_libs,
        has_release_signing_env, parse_abi_list, parse_adb_devices_output, parse_android_args,
        parse_avd_list_output, parse_local_properties_sdk_dir, resolve_sdk_tools,
        select_target_devices, validate_device_compatibility,
    };

    fn make_temp_dir(label: &str) -> PathBuf {
        let unique = format!(
            "rocx-xtask-android-{label}-{}",
            std::process::id()
        );
        let dir = std::env::temp_dir().join(unique);
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create temp dir");
        dir
    }

    #[test]
    fn parse_args_defaults_to_debug_auto_launch_and_local_signing() {
        let opts = parse_android_args(std::iter::empty()).expect("default args");
        assert_eq!(opts, AndroidDeployOptions::default());
        assert_eq!(opts.variant, AndroidBuildVariant::Debug);
        assert_eq!(opts.target, DeviceTarget::Auto);
        assert!(opts.local_release_signing);
        assert!(opts.launch);
        assert!(!opts.build_only);
    }

    #[test]
    fn parse_args_supports_release_device_and_flags() {
        let opts = parse_android_args(
            [
                "--release",
                "--device",
                "R5CT12345AB",
                "--rebuild-rust",
                "--reinstall",
                "--no-launch",
                "--no-local-release-signing",
            ]
            .into_iter(),
        )
        .expect("parse release options");

        assert_eq!(opts.variant, AndroidBuildVariant::Release);
        assert_eq!(opts.target, DeviceTarget::Serial("R5CT12345AB".to_owned()));
        assert!(opts.rebuild_rust);
        assert!(opts.reinstall);
        assert!(!opts.launch);
        assert!(!opts.local_release_signing);
    }

    #[test]
    fn parse_args_supports_variant_flag_avd_and_build_only() {
        let opts = parse_android_args(
            [
                "--variant",
                "Release",
                "--avd",
                "Pixel_Tablet_API33",
                "--build-only",
            ]
            .into_iter(),
        )
        .expect("parse avd options");

        assert_eq!(opts.variant, AndroidBuildVariant::Release);
        assert_eq!(
            opts.target,
            DeviceTarget::Avd("Pixel_Tablet_API33".to_owned())
        );
        assert!(opts.build_only);
    }

    #[test]
    fn parse_args_rejects_conflicting_variants_and_targets() {
        let err = parse_android_args(["--debug", "--release"].into_iter())
            .expect_err("conflicting variants must fail");
        assert!(err.contains("conflicting build variants"));

        let err = parse_android_args(["--device", "emu-1", "--all-devices"].into_iter())
            .expect_err("conflicting targets must fail");
        assert!(err.contains("conflicting device targets"));

        let err = parse_android_args(["--avd", "Pixel_Tablet_API33", "--device", "abc"].into_iter())
            .expect_err("avd + device must fail");
        assert!(err.contains("conflicting device targets"));

        let err = parse_android_args(["--variant", "beta"].into_iter())
            .expect_err("invalid variant must fail");
        assert!(err.contains("invalid `--variant`"));

        let err = parse_android_args(["--device", "   "].into_iter())
            .expect_err("empty device serial must fail");
        assert!(err.contains("must not be empty"));

        let err = parse_android_args(["--avd", ""].into_iter())
            .expect_err("empty avd must fail");
        assert!(err.contains("must not be empty"));

        let err = parse_android_args(["--unknown"].into_iter())
            .expect_err("unknown arg must fail");
        assert!(err.contains("unknown `android` argument"));

        let help = parse_android_args(["--help"].into_iter()).expect_err("help returns usage");
        assert_eq!(help, ANDROID_HELP);
    }

    #[test]
    fn parse_local_properties_unescapes_windows_and_unix_paths() {
        let windows_props = "\
# Auto-generated by Android Studio
sdk.dir=C\\:\\\\Users\\\\andreas\\\\AppData\\\\Local\\\\Android\\\\Sdk
";
        assert_eq!(
            parse_local_properties_sdk_dir(windows_props),
            Some(PathBuf::from(r"C:\Users\andreas\AppData\Local\Android\Sdk"))
        );

        let unix_props = "sdk.dir=/Users/dev/Library/Android/sdk\n";
        assert_eq!(
            parse_local_properties_sdk_dir(unix_props),
            Some(PathBuf::from("/Users/dev/Library/Android/sdk"))
        );

        assert_eq!(parse_local_properties_sdk_dir("# comment only\n"), None);
    }

    #[test]
    fn resolve_sdk_tools_prefers_sdk_binaries_and_falls_back_to_path() {
        let temp = make_temp_dir("sdk-tools");
        let platform_tools = temp.join("platform-tools");
        let emulator_dir = temp.join("emulator");
        fs::create_dir_all(&platform_tools).expect("create platform-tools");
        fs::create_dir_all(&emulator_dir).expect("create emulator");
        fs::write(platform_tools.join("adb.exe"), b"").expect("write adb.exe");
        fs::write(emulator_dir.join("emulator.exe"), b"").expect("write emulator.exe");

        let resolved = resolve_sdk_tools(Some(&temp), true);
        assert_eq!(resolved.adb, platform_tools.join("adb.exe"));
        assert_eq!(resolved.emulator, Some(emulator_dir.join("emulator.exe")));

        let fallback = resolve_sdk_tools(None, false);
        assert_eq!(fallback.adb, PathBuf::from("adb"));
        assert_eq!(fallback.emulator, None);

        let _ = fs::remove_dir_all(&temp);
    }

    #[test]
    fn parse_adb_devices_classifies_virtual_physical_and_states() {
        let sample = "\
* daemon not running; starting now at tcp:5037
* daemon started successfully
List of devices attached
emulator-5554          device product:sdk_gphone64_x86_64 model:Pixel_Tablet device:emu64xa transport_id:1
R5CT99999AA            device usb:1-2 product:gts9wifixx model:SM_X710 device:gts9wifi transport_id:2
192.168.1.50:5555      unauthorized transport_id:3
emulator-5556          offline transport_id:4
";
        let devices = parse_adb_devices_output(sample);
        assert_eq!(devices.len(), 4);

        assert_eq!(devices[0].serial, "emulator-5554");
        assert_eq!(devices[0].kind, DeviceKind::Virtual);
        assert!(devices[0].is_online());
        assert_eq!(devices[0].model.as_deref(), Some("Pixel_Tablet"));

        assert_eq!(devices[1].serial, "R5CT99999AA");
        assert_eq!(devices[1].kind, DeviceKind::Physical);
        assert!(devices[1].is_online());
        assert_eq!(devices[1].model.as_deref(), Some("SM_X710"));

        assert_eq!(devices[2].serial, "192.168.1.50:5555");
        assert_eq!(devices[2].kind, DeviceKind::Physical);
        assert!(!devices[2].is_online());

        assert_eq!(devices[3].serial, "emulator-5556");
        assert_eq!(devices[3].kind, DeviceKind::Virtual);
        assert!(!devices[3].is_online());
    }

    #[test]
    fn parse_avd_list_filters_noise_and_blank_lines() {
        let sample = "\nINFO | Storing crashdata\nMedium_Tablet\nPixel_Tablet_API33\nWARNING | old image\n";
        assert_eq!(
            parse_avd_list_output(sample),
            vec!["Medium_Tablet".to_owned(), "Pixel_Tablet_API33".to_owned()]
        );
    }

    #[test]
    fn select_target_devices_handles_auto_explicit_all_env_and_errors() {
        let emu = AdbDevice {
            serial: "emulator-5554".to_owned(),
            state: "device".to_owned(),
            kind: DeviceKind::Virtual,
            model: Some("Pixel_Tablet".to_owned()),
            device_name: None,
            transport_id: Some("1".to_owned()),
        };
        let tablet = AdbDevice {
            serial: "R5CT99999AA".to_owned(),
            state: "device".to_owned(),
            kind: DeviceKind::Physical,
            model: Some("SM_X710".to_owned()),
            device_name: None,
            transport_id: Some("2".to_owned()),
        };
        let unauth = AdbDevice {
            serial: "UNAUTH1".to_owned(),
            state: "unauthorized".to_owned(),
            kind: DeviceKind::Physical,
            model: None,
            device_name: None,
            transport_id: None,
        };
        let avds = vec!["Pixel_Tablet_API33".to_owned()];

        let sole = select_target_devices(&[emu.clone()], &DeviceTarget::Auto, None, &avds)
            .expect("single device auto-selected");
        assert_eq!(sole, vec![emu.clone()]);

        let multi_err = select_target_devices(
            &[emu.clone(), tablet.clone()],
            &DeviceTarget::Auto,
            None,
            &avds,
        )
        .expect_err("multiple devices without selection must error");
        assert!(multi_err.contains("--device <serial>"));

        let env_selected = select_target_devices(
            &[emu.clone(), tablet.clone()],
            &DeviceTarget::Auto,
            Some("R5CT99999AA"),
            &avds,
        )
        .expect("ANDROID_SERIAL selects matching device");
        assert_eq!(env_selected, vec![tablet.clone()]);

        let all = select_target_devices(
            &[emu.clone(), tablet.clone(), unauth.clone()],
            &DeviceTarget::All,
            None,
            &avds,
        )
        .expect("--all-devices returns only online devices");
        assert_eq!(all, vec![emu.clone(), tablet.clone()]);

        let unauth_err = select_target_devices(
            &[unauth.clone()],
            &DeviceTarget::Serial("UNAUTH1".to_owned()),
            None,
            &avds,
        )
        .expect_err("unauthorized explicit device fails");
        assert!(unauth_err.contains("unauthorized"));

        let none_err = select_target_devices(&[], &DeviceTarget::Auto, None, &avds)
            .expect_err("zero devices fails with avd hint");
        assert!(none_err.contains("Pixel_Tablet_API33"));
    }

    #[test]
    fn validate_device_compatibility_enforces_api_33_and_supported_abis() {
        let ok_arm = DeviceSpecs {
            api_level: 34,
            abis: parse_abi_list("arm64-v8a,armeabi-v7a,armeabi"),
        };
        assert_eq!(
            validate_device_compatibility("R5CT1", &ok_arm).expect("arm64 API 34 supported"),
            "arm64-v8a"
        );

        let ok_x86 = DeviceSpecs {
            api_level: 33,
            abis: parse_abi_list("x86_64,x86"),
        };
        assert_eq!(
            validate_device_compatibility("emulator-5554", &ok_x86).expect("x86_64 API 33 supported"),
            "x86_64"
        );

        let old_api = DeviceSpecs {
            api_level: 32,
            abis: parse_abi_list("arm64-v8a"),
        };
        let err = validate_device_compatibility("old-tablet", &old_api)
            .expect_err("API 32 must be rejected");
        assert!(err.contains("API 33+"));

        let arm32_only = DeviceSpecs {
            api_level: 33,
            abis: parse_abi_list("armeabi-v7a,armeabi"),
        };
        let err = validate_device_compatibility("arm32-device", &arm32_only)
            .expect_err("32-bit ABI must be rejected");
        assert!(err.contains("unsupported ABIs"));
    }

    #[test]
    fn build_gradle_plan_handles_debug_release_signing_and_missing_jni_libs() {
        let android_dir = Path::new("/repo/apps/rocx-android");

        let debug_plan = build_gradle_plan(
            android_dir,
            &AndroidDeployOptions::default(),
            true,
            false,
            true,
        )
        .expect("debug build plan");
        assert_eq!(debug_plan.program, android_dir.join("gradlew.bat"));
        assert_eq!(debug_plan.args, vec![":app:assembleCommunityDebug"]);
        assert!(!debug_plan.builds_rust);
        assert!(!debug_plan.uses_local_release_signing);

        let release_local_plan = build_gradle_plan(
            android_dir,
            &AndroidDeployOptions {
                variant: AndroidBuildVariant::Release,
                ..AndroidDeployOptions::default()
            },
            false,
            false,
            false,
        )
        .expect("release local signing build plan");
        assert_eq!(release_local_plan.program, android_dir.join("gradlew"));
        assert_eq!(
            release_local_plan.args,
            vec![
                ":app:assembleCommunityRelease",
                "-PbuildRust=true",
                "-PlocalReleaseSigning=true",
            ]
        );
        assert!(release_local_plan.builds_rust);
        assert!(release_local_plan.uses_local_release_signing);

        let release_real_keystore_plan = build_gradle_plan(
            android_dir,
            &AndroidDeployOptions {
                variant: AndroidBuildVariant::Release,
                ..AndroidDeployOptions::default()
            },
            true,
            true,
            false,
        )
        .expect("release real keystore plan");
        assert_eq!(
            release_real_keystore_plan.args,
            vec![":app:assembleCommunityRelease"]
        );
        assert!(!release_real_keystore_plan.uses_local_release_signing);

        let unsigned_err = build_gradle_plan(
            android_dir,
            &AndroidDeployOptions {
                variant: AndroidBuildVariant::Release,
                local_release_signing: false,
                ..AndroidDeployOptions::default()
            },
            true,
            false,
            false,
        )
        .expect_err("unsigned release without local signing must fail");
        assert!(unsigned_err.contains("ROCX_KEYSTORE_PATH"));
    }

    #[test]
    fn jni_libs_and_release_signing_env_detection_cover_partial_and_complete_states() {
        let temp = make_temp_dir("jni-check");
        assert!(!has_community_jni_libs(&temp));

        let arm_dir = temp.join("app/src/community/jniLibs/arm64-v8a");
        let x86_dir = temp.join("app/src/community/jniLibs/x86_64");
        fs::create_dir_all(&arm_dir).expect("create arm64 dir");
        fs::write(arm_dir.join("librocx_android.so"), b"elf").expect("write arm64 so");
        assert!(!has_community_jni_libs(&temp));

        fs::create_dir_all(&x86_dir).expect("create x86_64 dir");
        fs::write(x86_dir.join("librocx_android.so"), b"elf").expect("write x86_64 so");
        assert!(has_community_jni_libs(&temp));

        let _ = fs::remove_dir_all(&temp);

        assert!(!has_release_signing_env(|k| {
            (k != "ROCX_KEY_PASSWORD").then(|| "value".to_owned())
        }));
        assert!(has_release_signing_env(|_| Some("configured".to_owned())));
    }

    #[test]
    fn format_device_table_renders_devices_and_avds() {
        let rendered = format_device_table(
            &[AdbDevice {
                serial: "emulator-5554".to_owned(),
                state: "device".to_owned(),
                kind: DeviceKind::Virtual,
                model: Some("Pixel_Tablet".to_owned()),
                device_name: None,
                transport_id: None,
            }],
            &["Pixel_Tablet_API33".to_owned()],
        );
        assert!(rendered.contains("emulator-5554 [virtual] (Pixel_Tablet)"));
        assert!(rendered.contains("Pixel_Tablet_API33"));
    }
}
