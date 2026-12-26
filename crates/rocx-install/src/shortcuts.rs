#![forbid(unsafe_code)]

//! Cross-platform user Desktop and Start Menu / Applications shortcut creation with CLI arguments.

#[cfg(unix)]
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use crate::error::InstallError;

/// Maximum sanitized shortcut display name length in characters.
pub const MAX_SHORTCUT_NAME_CHARS: usize = 120;

/// Parameters describing one or more user-scoped application shortcuts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShortcutSpec {
    /// Display name for the shortcut (sanitized before constructing file paths).
    pub name: String,
    /// Target desktop executable path.
    pub target_exe: PathBuf,
    /// Explicit CLI arguments passed to `target_exe` (never shell-interpolated).
    pub arguments: Vec<String>,
    /// Working directory set on the shortcut.
    pub working_dir: PathBuf,
    /// Optional tooltip / comment string.
    pub description: String,
    /// Application User Model ID (Windows `.lnk` grouping).
    pub app_user_model_id: String,
    /// Create a shortcut on the current user's Desktop.
    pub create_desktop: bool,
    /// Create a shortcut in the current user's Start Menu / Applications directory.
    pub create_start_menu: bool,
    /// Optional subfolder inside Start Menu Programs / Applications (e.g. `"Rocx Pro"`).
    pub start_menu_subfolder: Option<String>,
}

/// Validates and sanitizes a shortcut display name for safe cross-platform filenames.
pub fn sanitize_shortcut_name(raw: &str) -> Result<String, InstallError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(InstallError::InvalidInput(
            "shortcut name cannot be empty".to_owned(),
        ));
    }
    if trimmed.chars().count() > MAX_SHORTCUT_NAME_CHARS {
        return Err(InstallError::InvalidInput(format!(
            "shortcut name exceeds {MAX_SHORTCUT_NAME_CHARS} characters"
        )));
    }
    if trimmed == "." || trimmed == ".." || trimmed.contains("..") {
        return Err(InstallError::InvalidInput(
            "shortcut name cannot contain path traversal segments".to_owned(),
        ));
    }
    if trimmed.chars().any(|c| {
        c.is_control() || matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|')
    }) {
        return Err(InstallError::InvalidInput(format!(
            "shortcut name `{trimmed}` contains invalid filename characters"
        )));
    }
    let sanitized = trimmed.trim_end_matches([' ', '.']);
    if sanitized.is_empty() {
        return Err(InstallError::InvalidInput(
            "shortcut name cannot be empty".to_owned(),
        ));
    }
    let stem = sanitized.split('.').next().unwrap_or("");
    if is_reserved_dos_name(stem) {
        return Err(InstallError::InvalidInput(format!(
            "shortcut name `{trimmed}` uses a reserved system filename"
        )));
    }
    Ok(sanitized.to_owned())
}

fn is_reserved_dos_name(stem: &str) -> bool {
    if stem.eq_ignore_ascii_case("CON")
        || stem.eq_ignore_ascii_case("PRN")
        || stem.eq_ignore_ascii_case("AUX")
        || stem.eq_ignore_ascii_case("NUL")
    {
        return true;
    }
    let b = stem.as_bytes();
    b.len() == 4
        && matches!(b[3], b'1'..=b'9')
        && (stem[..3].eq_ignore_ascii_case("COM") || stem[..3].eq_ignore_ascii_case("LPT"))
}

/// Quotes CLI arguments using standard Windows `CommandLineToArgvW` rules.
#[must_use]
pub fn format_windows_command_line_args(args: &[String]) -> String {
    let mut parts = Vec::with_capacity(args.len());
    for arg in args {
        if !arg.is_empty() && !arg.chars().any(|c| c == ' ' || c == '\t' || c == '"') {
            parts.push(arg.clone());
            continue;
        }
        let mut quoted = String::with_capacity(arg.len() + 2);
        quoted.push('"');
        let mut backslashes = 0usize;
        for ch in arg.chars() {
            match ch {
                '\\' => backslashes += 1,
                '"' => {
                    for _ in 0..(backslashes * 2 + 1) {
                        quoted.push('\\');
                    }
                    quoted.push('"');
                    backslashes = 0;
                }
                _ => {
                    for _ in 0..backslashes {
                        quoted.push('\\');
                    }
                    backslashes = 0;
                    quoted.push(ch);
                }
            }
        }
        for _ in 0..(backslashes * 2) {
            quoted.push('\\');
        }
        quoted.push('"');
        parts.push(quoted);
    }
    parts.join(" ")
}

/// Formats an executable path and CLI arguments for a Freedesktop `.desktop` `Exec=` line.
#[must_use]
pub fn format_desktop_exec(exe: &Path, args: &[String]) -> String {
    let mut out = escape_desktop_token(&exe.to_string_lossy());
    for arg in args {
        out.push(' ');
        out.push_str(&escape_desktop_token(arg));
    }
    out
}

fn escape_desktop_token(raw: &str) -> String {
    let mut escaped = String::with_capacity(raw.len() + 2);
    escaped.push('"');
    for ch in raw.chars() {
        match ch {
            '"' | '`' | '$' | '\\' => {
                escaped.push('\\');
                escaped.push(ch);
            }
            '%' => escaped.push_str("%%"),
            '\r' | '\n' | '\0' => escaped.push(' '),
            _ => escaped.push(ch),
        }
    }
    escaped.push('"');
    escaped
}

/// Creates user-scoped Desktop and/or Start Menu shortcuts for `spec` on the current platform.
pub fn create_app_shortcuts(spec: &ShortcutSpec) -> Result<Vec<PathBuf>, InstallError> {
    if !spec.create_desktop && !spec.create_start_menu {
        return Ok(Vec::new());
    }
    let clean_name = sanitize_shortcut_name(&spec.name)?;
    let subfolder = match spec.start_menu_subfolder.as_deref() {
        Some(raw) if !raw.trim().is_empty() => Some(sanitize_shortcut_name(raw)?),
        _ => None,
    };
    create_platform_shortcuts(spec, &clean_name, subfolder.as_deref())
}

#[cfg(target_os = "windows")]
fn create_platform_shortcuts(
    spec: &ShortcutSpec,
    clean_name: &str,
    subfolder: Option<&str>,
) -> Result<Vec<PathBuf>, InstallError> {
    use crate::platform::windows::windows_lnk::resolve_user_known_folder;
    use windows_sys::Win32::UI::Shell::{FOLDERID_Desktop, FOLDERID_Programs};
    let start_menu_base = resolve_user_known_folder(&FOLDERID_Programs).or_else(|| {
        std::env::var_os("APPDATA")
            .filter(|v| !v.is_empty())
            .map(|p| PathBuf::from(p).join(r"Microsoft\Windows\Start Menu\Programs"))
    });
    let desktop_base = resolve_user_known_folder(&FOLDERID_Desktop).or_else(|| {
        std::env::var_os("USERPROFILE")
            .filter(|v| !v.is_empty())
            .map(|p| PathBuf::from(p).join("Desktop"))
    });
    create_windows_shortcuts_in_dirs(spec, clean_name, subfolder, start_menu_base, desktop_base)
}

#[cfg(target_os = "windows")]
fn create_windows_shortcuts_in_dirs(
    spec: &ShortcutSpec,
    clean_name: &str,
    subfolder: Option<&str>,
    start_menu_base: Option<PathBuf>,
    desktop_base: Option<PathBuf>,
) -> Result<Vec<PathBuf>, InstallError> {
    use crate::platform::windows::windows_lnk::create_windows_lnk;
    let args_str = format_windows_command_line_args(&spec.arguments);
    let args_opt = (!args_str.is_empty()).then_some(args_str.as_str());
    let mut created = Vec::new();
    let file_name = format!("{clean_name}.lnk");

    if spec.create_start_menu {
        let base = start_menu_base
            .ok_or_else(|| InstallError::Platform("Start Menu folder unavailable".to_owned()))?;
        let dir = subfolder.map_or(base.clone(), |sub| base.join(sub));
        let lnk = dir.join(&file_name);
        create_windows_lnk(
            &lnk,
            &spec.target_exe,
            args_opt,
            &spec.working_dir,
            &spec.description,
            &spec.app_user_model_id,
        )?;
        created.push(lnk);
    }
    if spec.create_desktop {
        let desktop = desktop_base
            .ok_or_else(|| InstallError::Platform("Desktop folder unavailable".to_owned()))?;
        let lnk = desktop.join(&file_name);
        create_windows_lnk(
            &lnk,
            &spec.target_exe,
            args_opt,
            &spec.working_dir,
            &spec.description,
            &spec.app_user_model_id,
        )?;
        created.push(lnk);
    }
    Ok(created)
}

#[cfg(target_os = "linux")]
fn create_platform_shortcuts(
    spec: &ShortcutSpec,
    clean_name: &str,
    _subfolder: Option<&str>,
) -> Result<Vec<PathBuf>, InstallError> {
    use std::os::unix::fs::PermissionsExt as _;
    let home = std::env::var_os("HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .ok_or_else(|| InstallError::Platform("HOME unavailable".to_owned()))?;
    let slug: String = clean_name
        .to_ascii_lowercase()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    let filename = format!("{}-{slug}.desktop", spec.app_user_model_id);
    let mut entry = String::new();
    let _ = writeln!(entry, "[Desktop Entry]");
    let _ = writeln!(entry, "Type=Application");
    let _ = writeln!(entry, "Name={clean_name}");
    let _ = writeln!(entry, "Comment={}", spec.description);
    let _ = writeln!(
        entry,
        "Exec={}",
        format_desktop_exec(&spec.target_exe, &spec.arguments)
    );
    let _ = writeln!(entry, "Terminal=false");
    if let Some(stem) = spec.target_exe.file_stem().and_then(|s| s.to_str()) {
        let _ = writeln!(entry, "StartupWMClass={stem}");
    }
    let mut created = Vec::new();
    let mut targets = Vec::new();
    if spec.create_start_menu {
        targets.push(home.join(".local/share/applications").join(&filename));
    }
    if spec.create_desktop {
        targets.push(home.join("Desktop").join(&filename));
    }
    for path in targets {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(&path, entry.as_bytes())?;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755))?;
        created.push(path);
    }
    Ok(created)
}

#[cfg(target_os = "macos")]
fn create_platform_shortcuts(
    spec: &ShortcutSpec,
    clean_name: &str,
    subfolder: Option<&str>,
) -> Result<Vec<PathBuf>, InstallError> {
    use std::os::unix::fs::PermissionsExt as _;
    let home = std::env::var_os("HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .ok_or_else(|| InstallError::Platform("HOME unavailable".to_owned()))?;
    let mut script = String::from("#!/bin/sh\nexec");
    let _ = write!(
        script,
        " '{}'",
        spec.target_exe.to_string_lossy().replace('\'', "'\\''")
    );
    for arg in &spec.arguments {
        let _ = write!(script, " '{}'", arg.replace('\'', "'\\''"));
    }
    script.push_str(" >/dev/null 2>&1 &\n");

    let file_name = format!("{clean_name}.command");
    let mut targets = Vec::new();
    if spec.create_start_menu {
        let base = home.join("Applications");
        let dir = subfolder.map_or(base.clone(), |sub| base.join(sub));
        targets.push(dir.join(&file_name));
    }
    if spec.create_desktop {
        targets.push(home.join("Desktop").join(&file_name));
    }
    let mut created = Vec::new();
    for path in targets {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(&path, script.as_bytes())?;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755))?;
        created.push(path);
    }
    Ok(created)
}

#[cfg(not(any(target_os = "windows", target_os = "linux", target_os = "macos")))]
fn create_platform_shortcuts(
    _spec: &ShortcutSpec,
    _clean_name: &str,
    _subfolder: Option<&str>,
) -> Result<Vec<PathBuf>, InstallError> {
    Err(InstallError::Platform(
        "shortcut creation is unsupported on this platform".to_owned(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitizes_shortcut_names_and_rejects_unsafe_names() {
        assert_eq!(
            sanitize_shortcut_name("  Client Work  ").unwrap(),
            "Client Work"
        );
        assert!(sanitize_shortcut_name("").is_err());
        assert!(sanitize_shortcut_name("..").is_err());
        assert!(sanitize_shortcut_name("a/b").is_err());
        assert!(sanitize_shortcut_name(r"a\b").is_err());
        assert!(sanitize_shortcut_name("CON").is_err());
        assert!(sanitize_shortcut_name("nul.txt").is_err());
        assert!(sanitize_shortcut_name("LPT1").is_err());
        assert!(sanitize_shortcut_name("bad:name").is_err());
        assert!(sanitize_shortcut_name(". .").is_err());
        assert!(sanitize_shortcut_name(".").is_err());
        assert!(sanitize_shortcut_name(&"a".repeat(MAX_SHORTCUT_NAME_CHARS + 1)).is_err());
        assert_eq!(sanitize_shortcut_name("Work. ").unwrap(), "Work");
    }

    #[test]
    fn quotes_windows_args_and_desktop_exec() {
        let args = vec![
            "--workspace".to_owned(),
            r"C:\My Docs\client one.workspace".to_owned(),
            String::new(),
            r#"quote\"and\trail\"#.to_owned(),
        ];
        let win_quoted = format_windows_command_line_args(&args);
        assert!(win_quoted.starts_with(r#"--workspace "C:\My Docs\client one.workspace" """#));
        assert!(win_quoted.contains(r#"\\\"and\trail\\""#));
        let exec = format_desktop_exec(
            Path::new("/opt/Rocx Pro/rocx-pro"),
            &["100%$safe`x\nEvil=1\r\0".to_owned()],
        );
        assert!(exec.contains(r#""/opt/Rocx Pro/rocx-pro""#));
        assert!(exec.contains(r#"100%%\$safe\`x Evil=1  "#));
        assert!(!exec.contains('\n') && !exec.contains('\r') && !exec.contains('\0'));
    }

    #[test]
    fn no_op_when_no_shortcut_targets_selected() {
        let spec = ShortcutSpec {
            name: "Demo".to_owned(),
            target_exe: PathBuf::from("rocx-pro"),
            arguments: vec!["--workspace".to_owned(), "demo.workspace".to_owned()],
            working_dir: PathBuf::from("."),
            description: "Demo workspace".to_owned(),
            app_user_model_id: "dev.hefaistos68.rocx-pro".to_owned(),
            create_desktop: false,
            create_start_menu: false,
            start_menu_subfolder: None,
        };
        assert!(create_app_shortcuts(&spec).unwrap().is_empty());

        let mut bad_name = spec.clone();
        bad_name.create_desktop = true;
        bad_name.name = "CON".to_owned();
        assert!(create_app_shortcuts(&bad_name).is_err());

        let mut bad_sub = spec.clone();
        bad_sub.create_start_menu = true;
        bad_sub.start_menu_subfolder = Some("..".to_owned());
        assert!(create_app_shortcuts(&bad_sub).is_err());
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn windows_shortcuts_in_dirs_creates_lnk_files_and_errors_when_missing_dirs() {
        let root = std::env::temp_dir().join(format!("rocx-shortcut-dirs-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let start_dir = root.join("start");
        let desk_dir = root.join("desktop");
        let target = root.join("rocx.exe");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(&target, b"MZ").unwrap();

        let spec = ShortcutSpec {
            name: "Client Work".to_owned(),
            target_exe: target,
            arguments: vec!["--workspace".to_owned(), "a b.ws".to_owned()],
            working_dir: root.clone(),
            description: "Test shortcut".to_owned(),
            app_user_model_id: "dev.hefaistos68.rocx".to_owned(),
            create_desktop: true,
            create_start_menu: true,
            start_menu_subfolder: Some("Rocx".to_owned()),
        };

        assert!(
            create_windows_shortcuts_in_dirs(
                &spec,
                "Client Work",
                Some("Rocx"),
                None,
                Some(desk_dir.clone())
            )
            .is_err()
        );
        assert!(
            create_windows_shortcuts_in_dirs(
                &spec,
                "Client Work",
                Some("Rocx"),
                Some(start_dir.clone()),
                None
            )
            .is_err()
        );

        let created = create_windows_shortcuts_in_dirs(
            &spec,
            "Client Work",
            Some("Rocx"),
            Some(start_dir.clone()),
            Some(desk_dir.clone()),
        )
        .expect("create windows shortcuts in temp dirs");
        assert_eq!(created.len(), 2);
        assert!(start_dir.join("Rocx").join("Client Work.lnk").is_file());
        assert!(desk_dir.join("Client Work.lnk").is_file());
        let _ = std::fs::remove_dir_all(&root);
    }
}
